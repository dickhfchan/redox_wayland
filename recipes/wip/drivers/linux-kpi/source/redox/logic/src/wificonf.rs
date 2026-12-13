//! /etc/wl-kpid/wifi.conf: which network to join.
//!
//! ```text
//! # comments and blank lines are ignored
//! ssid=Home Network
//! psk=correct horse battery staple     (omit for an open network)
//! ```
//! Values run to the end of the line, so spaces are kept; a trailing '\r'
//! is removed.

#[derive(Debug, PartialEq, Eq)]
pub struct WifiConf {
    pub ssid: String,
    pub psk: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ConfError {
    MissingSsid,
    BadSsid,
    BadPsk,
    UnknownKey(usize),
    NoEquals(usize),
}

/// SSIDs are 1..=32 bytes; WPA passphrases 8..=63 characters
const SSID_MAX: usize = 32;
const PSK_MIN: usize = 8;
const PSK_MAX: usize = 63;

pub fn parse(text: &str) -> Result<WifiConf, ConfError> {
    let mut ssid = None;
    let mut psk = None;
    for (i, raw) in text.lines().enumerate() {
        let line = raw.trim_end_matches('\r').trim_start();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = line.split_once('=').ok_or(ConfError::NoEquals(i + 1))?;
        match key.trim() {
            "ssid" => ssid = Some(value.to_string()),
            "psk" => psk = Some(value.to_string()),
            _ => return Err(ConfError::UnknownKey(i + 1)),
        }
    }
    let ssid = ssid.ok_or(ConfError::MissingSsid)?;
    if ssid.is_empty() || ssid.len() > SSID_MAX {
        return Err(ConfError::BadSsid);
    }
    if let Some(p) = &psk {
        if p.len() < PSK_MIN || p.len() > PSK_MAX {
            return Err(ConfError::BadPsk);
        }
    }
    Ok(WifiConf { ssid, psk })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn psk_network() {
        let c = parse("# home\nssid=Home Network\npsk=correct horse battery\n").unwrap();
        assert_eq!(c.ssid, "Home Network");
        assert_eq!(c.psk.as_deref(), Some("correct horse battery"));
    }

    #[test]
    fn open_network_and_crlf() {
        let c = parse("\r\n  ssid=cafe\r\n").unwrap();
        assert_eq!(c, WifiConf { ssid: "cafe".into(), psk: None });
    }

    #[test]
    fn errors_name_the_line() {
        assert_eq!(parse(""), Err(ConfError::MissingSsid));
        assert_eq!(parse("psk=12345678"), Err(ConfError::MissingSsid));
        assert_eq!(parse("ssid=a\nchannel=6"), Err(ConfError::UnknownKey(2)));
        assert_eq!(parse("ssid"), Err(ConfError::NoEquals(1)));
    }

    #[test]
    fn validates_lengths() {
        assert_eq!(parse("ssid="), Err(ConfError::BadSsid));
        assert_eq!(parse(&format!("ssid={}", "x".repeat(33))), Err(ConfError::BadSsid));
        assert_eq!(parse("ssid=a\npsk=short"), Err(ConfError::BadPsk));
        assert_eq!(parse(&format!("ssid=a\npsk={}", "p".repeat(64))), Err(ConfError::BadPsk));
        assert!(parse(&format!("ssid={}\npsk={}", "x".repeat(32), "p".repeat(63))).is_ok());
    }
}
