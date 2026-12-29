//! The local HTTPS page, pairing, and one channel per phone that carries signalling, control and, when
//! WebRTC cannot connect, the media itself.
//!
//! The channel is two plain HTTPS requests rather than a WebSocket: iOS Safari may refuse wss: on a
//! self-signed certificate even after the user accepted it for the page. `/api/down` answers with a
//! response that never ends; `/api/up` takes what the phone sends, one request at a time. Both carry
//! frames: a kind byte (0 JSON text, 1 binary), a big-endian u32 length, the payload.
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use axum::body::{Body, Bytes, to_bytes};
use axum::extract::{ConnectInfo, DefaultBodyLimit, Request, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::middleware::{Next, from_fn_with_state};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc};

use crate::{Engine, net, peer};

const MAX_BODY: usize = 8 * 1024;
/// A 4K key frame over the TLS path, with whatever queued up behind it.
const MAX_UPLOAD: usize = 6 * 1024 * 1024;
const MAX_TEXT: usize = 64 * 1024;
const BODY_WITHIN: Duration = Duration::from_secs(5);
const UPLOAD_WITHIN: Duration = Duration::from_secs(15);
const PING_EVERY: Duration = Duration::from_secs(2);

pub fn router(engine: Arc<Engine>) -> Router {
    let page = |mime: &'static str, body: &'static str| get(move || async move { ([(header::CONTENT_TYPE, mime)], body) });
    Router::new()
        .route("/", page("text/html; charset=utf-8", include_str!("../phone/index.html")))
        .route("/app.js", page("text/javascript; charset=utf-8", include_str!("../phone/app.js")))
        .route("/worklets.js", page("text/javascript; charset=utf-8", include_str!("../phone/worklets.js")))
        .route("/style.css", page("text/css; charset=utf-8", include_str!("../phone/style.css")))
        .route("/api/pair", post(pair))
        .route("/api/down", post(down))
        .route("/api/up", post(up))
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .layer(from_fn_with_state(engine.clone(), guard))
        .with_state(engine)
}

/// The address in `Host`, which is ours as the phone sees it. Names are refused, so a hostile web page
/// cannot reach us through a DNS name it points at this PC.
fn host_ip(headers: &HeaderMap) -> Option<Ipv4Addr> {
    let host = headers.get(header::HOST)?.to_str().ok()?;
    let name = host.rsplit_once(':').map_or(host, |(h, _)| h);
    if name == "localhost" { Some(Ipv4Addr::LOCALHOST) } else { name.parse().ok() }
}

fn refuse(code: StatusCode, why: &str) -> Response {
    (code, Json(json!({ "error": why }))).into_response()
}

async fn guard(State(engine): State<Arc<Engine>>, ConnectInfo(peer): ConnectInfo<SocketAddr>, req: Request, next: Next) -> Response {
    let ours = |ip: Ipv4Addr| ip.is_loopback() || net::adapters().iter().any(|a| a.ip == ip);
    let mut res = if !net::is_local(peer.ip()) {
        engine.rejected("address outside the local network");
        refuse(StatusCode::FORBIDDEN, "local-only")
    } else if !host_ip(req.headers()).is_some_and(ours) {
        refuse(StatusCode::MISDIRECTED_REQUEST, "bad-host")
    } else if req.uri().path() == "/api/up" {
        next.run(req).await // checks the session first, then reads with limits of its own
    } else {
        // Read here with a time limit: a stranger must not hold connections open with half a request.
        let (head, body) = req.into_parts();
        match tokio::time::timeout(BODY_WITHIN, to_bytes(body, MAX_BODY)).await {
            Ok(Ok(b)) => next.run(Request::from_parts(head, Body::from(b))).await,
            Ok(Err(_)) => refuse(StatusCode::PAYLOAD_TOO_LARGE, "too-large"),
            Err(_) => refuse(StatusCode::REQUEST_TIMEOUT, "too-slow"),
        }
    };
    let h = res.headers_mut();
    for (k, v) in [
        (
            "content-security-policy",
            "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data:; media-src 'self' blob: mediastream:; \
             worker-src 'self'; connect-src 'self'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'",
        ),
        ("cache-control", "no-store"),
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
        ("cross-origin-opener-policy", "same-origin"),
        ("cross-origin-resource-policy", "same-origin"),
        ("permissions-policy", "camera=(self), microphone=(self), geolocation=()"),
    ] {
        h.insert(k, HeaderValue::from_static(v));
    }
    res
}

#[derive(Deserialize)]
struct PairRequest {
    token: String,
    device: String,
}

/// Printable and short: it is shown on the PC, next to the Allow button.
fn device_name(raw: &str) -> String {
    let s: String = raw.chars().filter(|c| c.is_alphanumeric() || " .,-_()".contains(*c)).take(40).collect();
    if s.trim().is_empty() { "Unknown phone".into() } else { s.trim().into() }
}

async fn pair(State(engine): State<Arc<Engine>>, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap, Json(r): Json<PairRequest>) -> Response {
    if !same_origin(&headers) {
        return refuse(StatusCode::FORBIDDEN, "bad-origin");
    }
    let now = Instant::now();
    if !engine.budget.lock().unwrap().allow(peer.ip(), now) {
        engine.rejected("too many attempts");
        return refuse(StatusCode::TOO_MANY_REQUESTS, "busy");
    }
    if !engine.pairing.lock().unwrap().token_valid(&r.token, now) {
        engine.rejected("invalid or expired pairing code");
        return refuse(StatusCode::FORBIDDEN, "bad-token");
    }
    match engine.approve(&device_name(&r.device), peer.ip()).await {
        Ok(true) => {
            // Checked again: two phones may have scanned the same code, and a code works once.
            let mut p = engine.pairing.lock().unwrap();
            if !p.token_valid(&r.token, Instant::now()) {
                return refuse(StatusCode::FORBIDDEN, "bad-token");
            }
            Json(json!({ "session": p.open_session(Instant::now()) })).into_response()
        }
        Ok(false) => refuse(StatusCode::FORBIDDEN, "declined"),
        Err(why) => refuse(StatusCode::TOO_MANY_REQUESTS, why),
    }
}

fn same_origin(h: &HeaderMap) -> bool {
    let (Some(o), Some(host)) = (h.get(header::ORIGIN), h.get(header::HOST)) else { return false };
    o.to_str().ok().and_then(|o| o.strip_prefix("https://")) == host.to_str().ok()
}

/// The session secret travels in a header, never in the address, so it cannot end up in a log or history.
fn authorised(engine: &Engine, headers: &HeaderMap, ip: IpAddr) -> Result<(), Response> {
    if !same_origin(headers) {
        return Err(refuse(StatusCode::FORBIDDEN, "bad-origin"));
    }
    let session = headers.get("x-session").and_then(|v| v.to_str().ok()).unwrap_or("");
    let now = Instant::now();
    if engine.pairing.lock().unwrap().session_valid(session, now) {
        return Ok(());
    }
    if engine.budget.lock().unwrap().allow(ip, now) {
        engine.rejected("invalid session");
    }
    Err(refuse(StatusCode::FORBIDDEN, "denied"))
}

fn frame(kind: u8, body: &[u8]) -> Bytes {
    [&[kind][..], &(body.len() as u32).to_be_bytes(), body].concat().into()
}

/// Splits an upload into its frames; None when it is malformed.
fn frames(mut b: Bytes) -> Option<Vec<(u8, Bytes)>> {
    let mut out = Vec::new();
    while !b.is_empty() {
        let head = b.split_to_checked(5)?;
        let len = u32::from_be_bytes(head[1..].try_into().expect("four bytes")) as usize;
        out.push((head[0], b.split_to_checked(len)?));
    }
    Some(out)
}

trait SplitChecked: Sized {
    fn split_to_checked(&mut self, n: usize) -> Option<Self>;
}
impl SplitChecked for Bytes {
    fn split_to_checked(&mut self, n: usize) -> Option<Self> {
        (n <= self.len()).then(|| self.split_to(n))
    }
}

/// Ends the phone's stay when its response is dropped, however that happens.
struct Stay(Arc<Engine>, u64);
impl Drop for Stay {
    fn drop(&mut self) {
        self.0.detach(self.1, false);
    }
}

async fn down(State(engine): State<Arc<Engine>>, ConnectInfo(peer): ConnectInfo<SocketAddr>, headers: HeaderMap, body: Bytes) -> Response {
    if let Err(no) = authorised(&engine, &headers, peer.ip()) {
        return no;
    }
    let hello: Value = serde_json::from_slice(&body).unwrap_or_default();
    let (ctl, ctl_rx) = mpsc::channel::<Value>(64);
    let (pcm, pcm_rx) = mpsc::channel::<Bytes>(25); // half a second
    let kick = Arc::new(Notify::new());
    let id = engine.attach(device_name(hello["device"].as_str().unwrap_or("")), peer.ip(), ctl, pcm, kick.clone());
    let mut tick = tokio::time::interval(PING_EVERY);
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let state = (Stay(engine, id), ctl_rx, pcm_rx, kick, tick, false);
    let stream = futures_util::stream::unfold(state, |(stay, mut ctl, mut pcm, kick, mut tick, over)| async move {
        if over {
            return None;
        }
        let mut over = false;
        let out = tokio::select! {
            biased;
            Some(v) = ctl.recv() => frame(0, v.to_string().as_bytes()),
            // After the last words, such as "bye".
            () = kick.notified() => { over = true; Bytes::new() }
            Some(b) = pcm.recv() => frame(1, &b),
            _ = tick.tick() => frame(0, json!({ "t": "ping", "at": stay.0.clock_ms() }).to_string().as_bytes()),
        };
        Some((Ok::<_, std::convert::Infallible>(out), (stay, ctl, pcm, kick, tick, over)))
    });
    ([(header::CONTENT_TYPE, "application/octet-stream".to_string()), (header::HeaderName::from_static("x-link"), id.to_string())], Body::from_stream(stream)).into_response()
}

async fn up(State(engine): State<Arc<Engine>>, ConnectInfo(peer): ConnectInfo<SocketAddr>, req: Request) -> Response {
    // Before the body is read: a stranger gets to send nothing.
    if let Err(no) = authorised(&engine, req.headers(), peer.ip()) {
        return no;
    }
    let id = req.headers().get("x-link").and_then(|v| v.to_str().ok()).and_then(|v| v.parse().ok()).unwrap_or(0);
    let Some(local) = host_ip(req.headers()) else { return refuse(StatusCode::BAD_REQUEST, "bad-host") };
    if !engine.heard(id) {
        return refuse(StatusCode::GONE, "closed");
    }
    let Ok(Ok(body)) = tokio::time::timeout(UPLOAD_WITHIN, to_bytes(req.into_body(), MAX_UPLOAD)).await else {
        return refuse(StatusCode::PAYLOAD_TOO_LARGE, "too-large");
    };
    let Some(parts) = frames(body) else { return refuse(StatusCode::BAD_REQUEST, "malformed") };
    for (kind, data) in parts {
        if kind == 1 {
            engine.link_media(id, &data);
            continue;
        }
        if data.len() > MAX_TEXT {
            continue;
        }
        let Ok(v) = serde_json::from_slice::<Value>(&data) else { continue };
        match v["t"].as_str().unwrap_or("") {
            "offer" => {
                if let Some(ctl) = engine.ctl(id) {
                    offer(&engine, id, &ctl, v["sdp"].as_str().unwrap_or(""), peer.ip(), local);
                }
            }
            "pong" => engine.socket_rtt(engine.clock_ms().saturating_sub(v["at"].as_u64().unwrap_or(0))),
            "bye" => engine.detach(id, true),
            _ => engine.phone_says(id, v).await,
        }
    }
    StatusCode::NO_CONTENT.into_response()
}

fn offer(engine: &Arc<Engine>, id: u64, ctl: &mpsc::Sender<Value>, sdp: &str, ip: IpAddr, local: Ipv4Addr) {
    if !peer::offer_reaches(sdp, &ip.to_canonical().to_string()) {
        tracing::info!("webrtc: the phone offers no reachable address, using the TLS path");
        let _ = ctl.try_send(json!({ "t": "useLink" }));
        return;
    }
    match peer::accept(sdp, local) {
        Ok(a) => {
            let _ = ctl.try_send(json!({ "t": "answer", "sdp": a.answer }));
            let (tx, rx) = mpsc::channel(20); // 200 ms
            let (e, c) = (engine.clone(), ctl.clone());
            let task = tokio::spawn(async move {
                let why = peer::run(a, e, rx).await;
                tracing::info!("webrtc: ended: {why}");
                let _ = c.try_send(json!({ "t": "rtcDown" }));
            });
            engine.rtc_started(id, tx, task.abort_handle());
        }
        Err(e) => {
            tracing::warn!("webrtc: {e}");
            let _ = ctl.try_send(json!({ "t": "useLink" }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_must_be_addresses_and_origins_must_match() {
        let h = |host: &str, origin: &str| {
            let mut m = HeaderMap::new();
            m.insert(header::HOST, host.parse().unwrap());
            m.insert(header::ORIGIN, origin.parse().unwrap());
            m
        };
        assert_eq!(host_ip(&h("192.168.1.2:28443", "x")), Some(Ipv4Addr::new(192, 168, 1, 2)));
        assert_eq!(host_ip(&h("evil.example:28443", "x")), None);
        assert!(same_origin(&h("192.168.1.2:28443", "https://192.168.1.2:28443")));
        assert!(!same_origin(&h("192.168.1.2:28443", "https://evil.example")));
        assert!(!same_origin(&h("192.168.1.2:28443", "http://192.168.1.2:28443")));
    }

    #[test]
    fn uploads_split_into_frames_or_are_refused() {
        let both = [frame(0, b"{}"), frame(1, b"abc")].concat();
        let f = frames(both.clone().into()).unwrap();
        assert_eq!((f[0].0, &f[0].1[..], f[1].0, &f[1].1[..]), (0, &b"{}"[..], 1, &b"abc"[..]));
        assert!(frames(Bytes::from(both[..both.len() - 1].to_vec())).is_none());
        assert!(frames(Bytes::from_static(&[1, 0xff, 0xff, 0xff, 0xff, 0])).is_none());
        assert!(frames(Bytes::from_static(&[1, 0])).is_none());
    }

    #[test]
    fn device_names_are_harmless() {
        assert_eq!(device_name("iPhone<script>\n"), "iPhonescript");
        assert_eq!(device_name("\u{202e}"), "Unknown phone");
        assert_eq!(device_name(&"x".repeat(500)).len(), 40);
    }
}
