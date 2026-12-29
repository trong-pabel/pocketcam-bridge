//! One WebRTC connection to the phone: camera and microphone in, PC audio out. No STUN, TURN or
//! signalling server; the only candidate is the address the phone already reached us on.
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

use bytes::Bytes;
use str0m::change::SdpOffer;
use str0m::format::Codec;
use str0m::media::{Frequency, KeyframeRequestKind, MediaKind, MediaTime, Mid};
use str0m::net::{Protocol, Receive};
use str0m::rtp::{Extension, ExtensionMap};
use str0m::{Candidate, Event, IceConnectionState, Input, Output, Rtc, RtcConfig};
use tokio::net::UdpSocket;
use tokio::sync::mpsc;

use crate::Engine;

const MAX_VIDEO_KBPS: u32 = 40_000;
const KEY_REQUEST_EVERY: Duration = Duration::from_millis(400);

pub struct Accepted {
    pub answer: String,
    rtc: Rtc,
    sock: UdpSocket,
    local: SocketAddr,
}

/// Whether WebRTC could reach the phone at `ip`. An iPhone that is itself the hotspot offers only its
/// mobile address (found by OmniCam); then the TLS path is used at once instead of after a timeout.
pub fn offer_reaches(sdp: &str, ip: &str) -> bool {
    let mut offered = sdp.lines().filter_map(|l| l.strip_prefix("a=candidate:")?.split(' ').nth(4));
    // No candidates at all, or hidden behind .local names: no telling, so try.
    let mut any = false;
    offered.any(|a| {
        any = true;
        a == ip || a.ends_with(".local")
    }) || !any
}

/// `.local` names cannot be looked up here, and need not be: the phone's own checks reveal its address.
fn without_mdns(sdp: &str) -> String {
    sdp.lines().filter(|l| !(l.starts_with("a=candidate:") && l.contains(".local "))).flat_map(|l| [l, "\r\n"]).collect()
}

/// What str0m's API has no setting for. Browsers take these from our answer:
/// - Opus in stereo with loss protection;
/// - an H.264 level that allows 1080p60 and 4K (at the default 3.1, iPhones cap 1080p at 13 fps);
/// - an upper limit for the video bitrate, as OmniCam sets it.
fn tune_answer(sdp: &str) -> String {
    let opus: Vec<&str> = sdp
        .lines()
        .filter_map(|l| l.strip_prefix("a=rtpmap:")?.split_once(' '))
        .filter(|(_, c)| c.to_ascii_lowercase().starts_with("opus/"))
        .map(|(pt, _)| pt)
        .collect();
    let mut out = String::with_capacity(sdp.len() + 512);
    let mut video = false;
    for line in sdp.lines() {
        if line.starts_with("m=") {
            video = line.starts_with("m=video");
        }
        match line.strip_prefix("a=fmtp:").and_then(|l| l.split_once(' ')) {
            Some((pt, _)) if opus.contains(&pt) => {
                out += &format!("a=fmtp:{pt} minptime=10;useinbandfec=1;stereo=1;sprop-stereo=1;maxaveragebitrate=128000");
            }
            Some((pt, params)) if params.contains("profile-level-id=") => {
                let p: Vec<String> = params
                    .split(';')
                    .map(str::trim)
                    .filter(|p| !p.starts_with("level-asymmetry-allowed"))
                    .map(|p| match p.strip_prefix("profile-level-id=") {
                        Some(id) if id.len() == 6 && id.is_ascii() => format!("profile-level-id={}34", &id[..4]),
                        _ => p.to_string(),
                    })
                    .collect();
                out += &format!("a=fmtp:{pt} level-asymmetry-allowed=1;{}", p.join(";"));
            }
            _ => out += line,
        }
        out += "\r\n";
        if video && line.starts_with("c=") {
            out += &format!("b=AS:{MAX_VIDEO_KBPS}\r\n");
        }
    }
    out
}

pub fn accept(offer: &str, local: Ipv4Addr) -> Result<Accepted, String> {
    let offer = SdpOffer::from_sdp_string(&without_mdns(offer)).map_err(|e| format!("offer: {e}"))?;
    // Without the video-orientation extension Safari turns the picture itself, so upright stays upright.
    let mut ext = ExtensionMap::empty();
    ext.set(2, Extension::AbsoluteSendTime);
    ext.set(3, Extension::TransportSequenceNumber);
    ext.set(4, Extension::RtpMid);
    let mut cfg = RtcConfig::new()
        .set_crypto_provider(Arc::new(str0m::crypto::from_feature_flags()))
        .clear_codecs()
        .enable_opus(true, false)
        .enable_h264(true)
        .set_extension_map(ext)
        .set_stats_interval(Some(Duration::from_secs(1)));
    // Constrained High, what iPhones offer first; str0m's defaults only have plain High.
    cfg.codec_config().add_h264(98.into(), Some(99.into()), true, 0x640c1f);
    let mut rtc = cfg.build(Instant::now());

    let raw = socket2::Socket::new(socket2::Domain::IPV4, socket2::Type::DGRAM, None).map_err(|e| e.to_string())?;
    // A key frame arrives as one burst of packets.
    let _ = raw.set_recv_buffer_size(2 << 20);
    raw.set_nonblocking(true).map_err(|e| e.to_string())?;
    raw.bind(&SocketAddr::from((local, 0)).into()).map_err(|e| format!("udp: {e}"))?;
    let sock = UdpSocket::from_std(raw.into()).map_err(|e| e.to_string())?;
    let local = sock.local_addr().map_err(|e| e.to_string())?;
    rtc.add_local_candidate(Candidate::host(local, "udp").map_err(|e| e.to_string())?);
    let answer = rtc.sdp_api().accept_offer(offer).map_err(|e| format!("offer: {e}"))?;
    Ok(Accepted { answer: tune_answer(&answer.to_sdp_string()), rtc, sock, local })
}

/// Runs the connection until it fails. Returns why.
pub async fn run(a: Accepted, engine: Arc<Engine>, mut opus: mpsc::Receiver<(u64, Bytes)>) -> String {
    let Accepted { mut rtc, sock, local, .. } = a;
    let mut buf = vec![0u8; 2048];
    let (mut video, mut listen): (Option<Mid>, Option<Mid>) = (None, None);
    let mut key_asked = Instant::now() - KEY_REQUEST_EVERY;
    let mut opus_open = true;
    loop {
        let deadline = loop {
            match rtc.poll_output() {
                Ok(Output::Timeout(t)) => break t,
                Ok(Output::Transmit(t)) => {
                    // An unreachable phone shows up as an ICE failure, not here.
                    let _ = sock.send_to(&t.contents, t.destination).await;
                }
                Ok(Output::Event(e)) => match e {
                    Event::Connected => tracing::info!("webrtc: connected"),
                    Event::IceConnectionStateChange(IceConnectionState::Disconnected) => return "connection lost".into(),
                    Event::MediaAdded(m) => match m.kind {
                        MediaKind::Video => video = Some(m.mid),
                        MediaKind::Audio if m.direction.is_sending() => listen = Some(m.mid),
                        MediaKind::Audio => {}
                    },
                    Event::MediaData(d) if Some(d.mid) == video => {
                        let key = d.is_keyframe();
                        engine.video_unit(d.data, key, d.contiguous);
                    }
                    Event::MediaData(d) => engine.mic_opus(**d.seq_range.start(), &d.data),
                    Event::PeerStats(s) => {
                        let rtt = s.selected_candidate_pair.and_then(|p| p.current_round_trip_time).or(s.rtt);
                        engine.link_quality(rtt, s.ingress_loss_fraction.or(s.egress_loss_fraction));
                    }
                    _ => {}
                },
                Err(e) => return e.to_string(),
            }
        };
        if engine.video.stats.need_key.load(Relaxed)
            && key_asked.elapsed() >= KEY_REQUEST_EVERY
            && let Some(mut w) = video.and_then(|m| rtc.writer(m))
            && w.is_request_keyframe_possible(KeyframeRequestKind::Pli)
        {
            key_asked = Instant::now();
            if w.request_keyframe(None, KeyframeRequestKind::Pli).is_ok() {
                continue; // let it out
            }
        }
        let input = tokio::select! {
            r = sock.recv_from(&mut buf) => match r {
                Ok((n, source)) => match buf[..n].try_into() {
                    Ok(contents) => Input::Receive(Instant::now(), Receive { proto: Protocol::Udp, source, destination: local, contents }),
                    Err(_) => continue, // not WebRTC
                },
                // Windows reports a refused earlier send here; the socket is fine.
                Err(_) => { tokio::time::sleep(Duration::from_millis(5)).await; continue }
            },
            p = opus.recv(), if opus_open => {
                match p {
                    Some((t, data)) => {
                        if let Some(w) = listen.and_then(|m| rtc.writer(m)) {
                            let pt = w.payload_params().find(|p| p.spec().codec == Codec::Opus).map(|p| p.pt());
                            let Some(pt) = pt else { continue };
                            let _ = w.write(pt, Instant::now(), MediaTime::new(t, Frequency::FORTY_EIGHT_KHZ), data.to_vec());
                        }
                    }
                    None => opus_open = false,
                }
                continue;
            }
            () = tokio::time::sleep_until(deadline.into()) => Input::Timeout(Instant::now()),
        };
        if let Err(e) = rtc.handle_input(input) {
            return e.to_string();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidates_decide_between_webrtc_and_tls() {
        let c = |a: &str| format!("v=0\r\na=candidate:1 1 udp 2113937151 {a} 54400 typ host\r\n");
        assert!(offer_reaches(&c("192.168.1.7"), "192.168.1.7"));
        assert!(offer_reaches(&c("3f2a.local"), "192.168.1.7"));
        assert!(offer_reaches("v=0\r\n", "192.168.1.7"));
        assert!(!offer_reaches(&c("100.71.2.3"), "172.20.10.1"));
        assert_eq!(without_mdns(&c("3f2a.local")), "v=0\r\n");
    }

    #[test]
    fn the_answer_allows_hd_and_stereo() {
        let sdp = "v=0\r\nm=audio 9 UDP/TLS/RTP/SAVPF 111\r\nc=IN IP4 0.0.0.0\r\na=rtpmap:111 opus/48000/2\r\na=fmtp:111 minptime=10\r\n\
                   m=video 9 UDP/TLS/RTP/SAVPF 98 99\r\nc=IN IP4 0.0.0.0\r\na=fmtp:98 profile-level-id=640c1f;packetization-mode=1\r\na=fmtp:99 apt=98\r\n";
        let t = tune_answer(sdp);
        assert!(t.contains("a=fmtp:111 minptime=10;useinbandfec=1;stereo=1"));
        assert!(t.contains("a=fmtp:98 level-asymmetry-allowed=1;profile-level-id=640c34;packetization-mode=1\r\n"));
        assert!(t.contains("a=fmtp:99 apt=98\r\n"));
        assert_eq!(t.matches("b=AS:").count(), 1);
    }
}
