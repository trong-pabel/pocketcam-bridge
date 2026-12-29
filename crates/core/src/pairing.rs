//! Who may connect: a short-lived pairing token (in the QR code), a person's approval on the PC, then a
//! session secret that lives in memory only. The sliding-window budget follows OmniCam's pairing-guard.
use std::collections::HashMap;
use std::net::IpAddr;
use std::time::{Duration, Instant};

use base64::Engine as _;
use subtle::ConstantTimeEq;

pub const TOKEN_TTL: Duration = Duration::from_secs(5 * 60);
pub const SESSION_TTL: Duration = Duration::from_secs(12 * 60 * 60);

fn secret() -> String {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).expect("the system random generator works");
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}

fn same(a: &str, b: &str) -> bool {
    a.as_bytes().ct_eq(b.as_bytes()).into()
}

pub struct Pairing {
    token: String,
    token_born: Instant,
    session: Option<(String, Instant)>,
}

impl Pairing {
    pub fn new(now: Instant) -> Self {
        Self { token: secret(), token_born: now, session: None }
    }

    /// The token to show, replaced once it has expired, and how long it is still good for.
    pub fn token(&mut self, now: Instant) -> (&str, Duration) {
        if now.duration_since(self.token_born) >= TOKEN_TTL {
            self.renew_token(now);
        }
        (&self.token, TOKEN_TTL - now.duration_since(self.token_born))
    }

    pub fn renew_token(&mut self, now: Instant) {
        self.token = secret();
        self.token_born = now;
    }

    pub fn token_valid(&self, given: &str, now: Instant) -> bool {
        same(given, &self.token) && now.duration_since(self.token_born) < TOKEN_TTL
    }

    /// Spends the token and opens a session. The previous phone's session ends here.
    pub fn open_session(&mut self, now: Instant) -> String {
        self.renew_token(now);
        let s = secret();
        self.session = Some((s.clone(), now));
        s
    }

    pub fn session_valid(&self, given: &str, now: Instant) -> bool {
        self.session.as_ref().is_some_and(|(s, born)| same(given, s) && now.duration_since(*born) < SESSION_TTL)
    }

    pub fn end_session(&mut self) {
        self.session = None;
    }
}

/// At most `burst` attempts per `window` for each address.
pub struct Budget {
    burst: usize,
    window: Duration,
    seen: HashMap<IpAddr, Vec<Instant>>,
}

impl Budget {
    pub fn new(burst: usize, window: Duration) -> Self {
        Self { burst, window, seen: HashMap::new() }
    }

    pub fn allow(&mut self, ip: IpAddr, now: Instant) -> bool {
        let window = self.window;
        let fresh = |t: &Instant| now.duration_since(*t) < window;
        if self.seen.len() > 64 {
            self.seen.retain(|_, v| v.iter().any(fresh));
        }
        let list = self.seen.entry(ip).or_default();
        list.retain(fresh);
        if list.len() >= self.burst {
            return false;
        }
        list.push(now);
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens_expire_and_work_once() {
        let t0 = Instant::now();
        let mut p = Pairing::new(t0);
        let token = p.token(t0).0.to_owned();
        assert!(token.len() >= 43);
        assert!(p.token_valid(&token, t0));
        assert!(!p.token_valid("", t0) && !p.token_valid(&token[1..], t0));
        assert!(!p.token_valid(&token, t0 + TOKEN_TTL), "expired");
        let s = p.open_session(t0);
        assert!(!p.token_valid(&token, t0), "spent");
        assert!(p.session_valid(&s, t0) && !p.session_valid(&token, t0));
        assert!(!p.session_valid(&s, t0 + SESSION_TTL));
        let s2 = p.open_session(t0);
        assert!(!p.session_valid(&s, t0) && p.session_valid(&s2, t0), "one phone at a time");
        p.end_session();
        assert!(!p.session_valid(&s2, t0));
    }

    #[test]
    fn showing_an_expired_token_replaces_it() {
        let t0 = Instant::now();
        let mut p = Pairing::new(t0);
        let a = p.token(t0).0.to_owned();
        let (b, left) = p.token(t0 + TOKEN_TTL);
        assert!(a != b && left == TOKEN_TTL);
    }

    #[test]
    fn budget_is_per_address_and_refills() {
        let t0 = Instant::now();
        let mut b = Budget::new(2, Duration::from_secs(60));
        let (x, y) = ("10.0.0.1".parse().unwrap(), "10.0.0.2".parse().unwrap());
        assert!(b.allow(x, t0) && b.allow(x, t0) && !b.allow(x, t0));
        assert!(b.allow(y, t0));
        assert!(b.allow(x, t0 + Duration::from_secs(61)));
    }
}
