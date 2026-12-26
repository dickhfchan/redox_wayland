//! The registration (usque's config.json) and the certificate made from its key.

use std::net::Ipv4Addr;
use std::path::Path;
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use base64::{engine::general_purpose::STANDARD, Engine};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivateSec1KeyDer};
use rustls::sign::SigningKey;
use rustls::SignatureScheme;

pub struct Config {
    pub endpoint: Ipv4Addr,
    /// The endpoint's public key (SubjectPublicKeyInfo): the only one that is trusted
    pub endpoint_key: Vec<u8>,
    pub address: Ipv4Addr,
    private_key: Vec<u8>,
}

impl Config {
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|why| format!("no registration ({}: {why})", path.display()))?;
        Self::parse(&text)
    }

    /// The errors name what is wrong, but never quote it: these are keys
    pub fn parse(text: &str) -> Result<Self, String> {
        let json: serde_json::Value =
            serde_json::from_str(text).map_err(|_| "the registration is not JSON".to_string())?;
        let field = |name: &str| {
            json[name]
                .as_str()
                .filter(|value| !value.is_empty())
                .ok_or(format!("the registration has no {name}"))
        };
        let address = |name: &str| {
            field(name)?
                .parse()
                .map_err(|_| format!("the registration's {name} is no IPv4 address"))
        };
        let decode = |name: &str, text: &str| {
            STANDARD
                .decode(text)
                .map_err(|_| format!("the registration's {name} is not base64"))
        };
        let pem: String = field("endpoint_pub_key")?
            .lines()
            .filter(|line| !line.starts_with("-----"))
            .map(str::trim)
            .collect();
        Ok(Self {
            endpoint: address("endpoint_v4")?,
            endpoint_key: decode("endpoint_pub_key", &pem)?,
            address: address("ipv4")?,
            private_key: decode("private_key", field("private_key")?)?,
        })
    }

    pub fn signing_key(&self) -> Result<Arc<dyn SigningKey>, String> {
        let key = PrivateKeyDer::Sec1(PrivateSec1KeyDer::from(self.private_key.clone()));
        rustls::crypto::ring::sign::any_ecdsa_type(&key)
            .map_err(|_| "the registration's private_key cannot be used".into())
    }
}

fn der(tag: u8, parts: &[&[u8]]) -> Vec<u8> {
    let len: usize = parts.iter().map(|part| part.len()).sum();
    let mut out = vec![tag];
    match len {
        0..=127 => out.push(len as u8),
        128..=255 => out.extend([0x81, len as u8]),
        _ => out.extend([0x82, (len >> 8) as u8, len as u8]),
    }
    parts.iter().for_each(|part| out.extend_from_slice(part));
    out
}

/// "YYMMDDHHMMSSZ"
fn utc_time(seconds: i64) -> String {
    let (days, time) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    // Howard Hinnant's days to civil date
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{:02}{month:02}{day:02}{:02}{:02}{:02}Z",
        year % 100,
        time / 3_600,
        time / 60 % 60,
        time % 60
    )
}

/// A certificate for the key, signed with itself. WARP looks only at the key; it is valid for a
/// day around now.
pub fn certificate(key: &dyn SigningKey) -> Result<CertificateDer<'static>, String> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |time| time.as_secs() as i64);
    let public = key.public_key().ok_or("the key has no public part")?;
    let ecdsa_sha256 = der(
        0x30,
        &[&der(0x06, &[&[0x2a, 0x86, 0x48, 0xce, 0x3d, 0x04, 0x03, 0x02]])],
    );
    let nobody = der(0x30, &[]);
    let validity = der(
        0x30,
        &[
            &der(0x17, &[utc_time(now - 86_400).as_bytes()]),
            &der(0x17, &[utc_time(now + 86_400).as_bytes()]),
        ],
    );
    let body = der(
        0x30,
        &[
            &der(0xa0, &[&der(0x02, &[&[2]])]),
            &der(0x02, &[&[1]]),
            &ecdsa_sha256,
            &nobody,
            &validity,
            &nobody,
            public.as_ref(),
        ],
    );
    let signature = key
        .choose_scheme(&[SignatureScheme::ECDSA_NISTP256_SHA256])
        .ok_or("the key is not of the kind that WARP takes (P-256)")?
        .sign(&body)
        .map_err(|_| "the certificate could not be signed")?;
    let certificate = der(0x30, &[&body, &ecdsa_sha256, &der(0x03, &[&[0], &signature])]);
    Ok(CertificateDer::from(certificate))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(utc_time(0), "700101000000Z");
        assert_eq!(utc_time(951_782_400), "000229000000Z");
        assert_eq!(utc_time(1_798_243_199), "261225235959Z");
    }

    #[test]
    fn errors_do_not_quote_the_registration() {
        let text = r#"{"private_key":"!secret!","endpoint_v4":"1.2.3.4","ipv4":"172.16.0.2",
            "endpoint_pub_key":"-----BEGIN PUBLIC KEY-----\nAAAA\n-----END PUBLIC KEY-----\n"}"#;
        let error = Config::parse(text).err().unwrap();
        assert_eq!(error, "the registration's private_key is not base64");
        assert!(Config::parse("{}").err().unwrap().contains("endpoint_pub_key"));
    }
}
