//! The self-signed certificate behind the local HTTPS page. As in OmniCam, addresses accumulate, so a phone
//! that accepted the certificate once is not asked again each time the PC changes networks.
use std::net::{IpAddr, Ipv4Addr};
use std::path::Path;

use rcgen::{CertificateParams, DnType, ExtendedKeyUsagePurpose, KeyPair, KeyUsagePurpose, SanType};
use serde::{Deserialize, Serialize};
use time::{Duration, OffsetDateTime};

/// Under Apple's 825-day limit, so the certificate also works if someone chooses to trust it in iOS.
const DAYS: i64 = 800;
const MAX_IPS: usize = 32;

#[derive(Serialize, Deserialize, Clone)]
pub struct Tls {
    pub cert: String,
    pub key: String,
    ips: Vec<Ipv4Addr>,
    expires: i64,
}

pub fn load_or_create(path: &Path, current: &[Ipv4Addr]) -> Result<Tls, String> {
    let old: Option<Tls> = std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok());
    let now = OffsetDateTime::now_utc();
    if let Some(t) = &old
        && t.expires > (now + Duration::days(30)).unix_timestamp()
        && current.iter().all(|ip| t.ips.contains(ip))
    {
        return Ok(t.clone());
    }
    let mut ips = current.to_vec();
    for ip in old.into_iter().flat_map(|t| t.ips) {
        if !ips.contains(&ip) && ips.len() < MAX_IPS {
            ips.push(ip);
        }
    }
    let tls = create(ips, now).map_err(|e| format!("certificate: {e}"))?;
    let text = serde_json::to_vec(&tls).map_err(|e| e.to_string())?;
    std::fs::write(path, text).map_err(|e| format!("certificate not saved: {e}"))?;
    tracing::info!("cert: issued for {} addresses", tls.ips.len());
    Ok(tls)
}

fn create(ips: Vec<Ipv4Addr>, now: OffsetDateTime) -> Result<Tls, rcgen::Error> {
    let mut p = CertificateParams::new(vec!["localhost".to_string()])?;
    p.distinguished_name.push(DnType::CommonName, "PocketCam Bridge (this PC)");
    p.subject_alt_names.push(SanType::IpAddress(IpAddr::V4(Ipv4Addr::LOCALHOST)));
    p.subject_alt_names.extend(ips.iter().map(|ip| SanType::IpAddress(IpAddr::V4(*ip))));
    p.key_usages = vec![KeyUsagePurpose::DigitalSignature];
    p.extended_key_usages = vec![ExtendedKeyUsagePurpose::ServerAuth];
    p.not_before = now - Duration::days(1);
    p.not_after = now + Duration::days(DAYS);
    let key = KeyPair::generate()?;
    let cert = p.self_signed(&key)?;
    Ok(Tls { cert: cert.pem(), key: key.serialize_pem(), ips, expires: (now + Duration::days(DAYS)).unix_timestamp() })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reissued_only_for_new_addresses_and_keeps_old_ones() {
        let path = std::env::temp_dir().join(format!("replay-cert-{}.json", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let (a, b) = (Ipv4Addr::new(192, 168, 1, 2), Ipv4Addr::new(10, 0, 0, 2));
        let first = load_or_create(&path, &[a]).unwrap();
        assert_eq!(first.cert, load_or_create(&path, &[a]).unwrap().cert);
        let second = load_or_create(&path, &[b]).unwrap();
        assert_ne!(first.cert, second.cert);
        assert_eq!(second.cert, load_or_create(&path, &[a]).unwrap().cert, "the old address is still covered");
        std::fs::remove_file(&path).unwrap();
    }
}
