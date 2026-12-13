//! The supplicant side of the WPA2-PSK 4-way handshake and group key
//! handshake (IEEE 802.11-2020 12.7.6, 12.7.7), CCMP only. Feed it each
//! EAPOL-Key frame from the AP; it answers with the frame to send back and,
//! when the keys are ready, the keys to install.
//!
//! Replay counters of MIC-checked frames must increase. A repeated message
//! 3 or group message 1 is answered but its keys are not installed again
//! (that would reset the nonces/replay windows: the KRACK attacks).

use super::crypto::{self, Ptk};
use super::eapol::{self, info, EapolError, Gtk, KeyFrame, KeyFrameOut};

/// CCMP keys are 16 bytes; TKIP keys 32 (key, then Tx and Rx MIC keys)
const CCMP_KEY_LEN: usize = 16;
const TKIP_KEY_LEN: usize = 32;

/// What to do with a handled frame
#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    /// Send this EAPOL PDU to the AP
    Reply(Vec<u8>),
    /// Send this EAPOL PDU, then install the keys
    ReplyAndInstall { frame: Vec<u8>, keys: Keys },
}

/// Keys to hand to the driver
#[derive(Debug, PartialEq, Eq)]
pub struct Keys {
    pub pairwise: Option<[u8; 16]>,
    pub group: Option<GroupKey>,
}

/// The group cipher: CCMP, or TKIP on WPA/WPA2 mixed-mode networks (the
/// pairwise cipher is always CCMP)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupCipher {
    Ccmp,
    Tkip,
}

#[derive(Clone, PartialEq, Eq)]
pub struct GroupKey {
    pub cipher: GroupCipher,
    pub index: u8,
    pub key: Vec<u8>,
    /// Receive sequence counter (the first 6 bytes of the frame's RSC)
    pub rsc: [u8; 6],
}

impl std::fmt::Debug for GroupKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "GroupKey {{ {:?}, index: {}, rsc: {:?} }}", self.cipher, self.index, self.rsc)
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum HandshakeError {
    Frame(EapolError),
    /// Not WPA2-CCMP (e.g. TKIP's descriptor version 1, or a SHA-256 AKM)
    Unsupported(&'static str),
    BadMic,
    /// Replay counter not above the last MIC-checked one
    Replayed,
    /// A message out of order, or one this supplicant never expects
    Unexpected(&'static str),
    /// Encrypted key data that does not unwrap, or lacks the GTK
    BadKeyData,
}

impl From<EapolError> for HandshakeError {
    fn from(e: EapolError) -> Self {
        Self::Frame(e)
    }
}

struct Pending {
    anonce: [u8; 32],
    snonce: [u8; 32],
    ptk: Ptk,
}

pub struct Supplicant {
    pmk: [u8; 32],
    own: [u8; 6],
    ap: [u8; 6],
    rsn_ie: Vec<u8>,
    last_replay: Option<u64>,
    /// The handshake in progress (after message 1)
    pending: Option<Pending>,
    /// The PTK in use and the ANonce it came from (after message 3)
    installed: Option<([u8; 32], Ptk)>,
    gtk: Option<Gtk>,
}

impl Supplicant {
    /// `rsn_ie`: the RSN element our association request carried; message
    /// 2 must repeat it exactly
    pub fn new(pmk: [u8; 32], own: [u8; 6], ap: [u8; 6], rsn_ie: Vec<u8>) -> Self {
        Self { pmk, own, ap, rsn_ie, last_replay: None, pending: None, installed: None, gtk: None }
    }

    /// True once the pairwise and group keys are installed
    pub fn is_keyed(&self) -> bool {
        self.installed.is_some() && self.gtk.is_some()
    }

    /// Handles one EAPOL PDU from the AP. `fresh_nonce` must be 32 new
    /// random bytes; it becomes the SNonce if this is message 1.
    pub fn handle(&mut self, eapol: &[u8], fresh_nonce: [u8; 32]) -> Result<Action, HandshakeError> {
        let f = eapol::parse(eapol)?;
        if f.info & info::VERSION_MASK != info::VER_HMAC_SHA1_AES {
            return Err(HandshakeError::Unsupported("key descriptor version (WPA2-CCMP only)"));
        }
        const KIND: u16 = info::PAIRWISE | info::INSTALL | info::ACK | info::MIC | info::REQUEST | info::ERROR;
        let kind = f.info & KIND;
        if kind == info::PAIRWISE | info::ACK {
            return Ok(self.message_1(&f, fresh_nonce));
        }
        if self.last_replay.is_some_and(|last| f.replay <= last) {
            return Err(HandshakeError::Replayed);
        }
        match kind {
            k if k == info::PAIRWISE | info::INSTALL | info::ACK | info::MIC => self.message_3(eapol, &f),
            k if k == info::ACK | info::MIC => self.group_message_1(eapol, &f),
            _ => Err(HandshakeError::Unexpected("EAPOL-Key message type")),
        }
    }

    /// Message 1: derive the PTK from our SNonce, answer with message 2. A
    /// repeated message 1 (same ANonce) keeps the SNonce: the AP may already
    /// hold our first message 2.
    ///
    /// Message 1 carries no MIC, so its replay counter proves nothing: a
    /// lower one means the AP started over (it resets its counter when we
    /// reassociate), and the replay window starts over with it. A replayed
    /// message 1 cannot hurt: nothing is installed until a message 3 passes
    /// its MIC under the PTK of this message 1 and our fresh SNonce.
    fn message_1(&mut self, f: &KeyFrame<'_>, fresh: [u8; 32]) -> Action {
        if self.last_replay.is_some_and(|last| f.replay <= last) {
            self.last_replay = None;
            self.pending = None;
        }
        let snonce = match &self.pending {
            Some(p) if p.anonce == f.nonce => p.snonce,
            _ => fresh,
        };
        let ptk = crypto::ptk(&self.pmk, &self.ap, &self.own, &f.nonce, &snonce);
        let frame = signed(&ptk, KeyFrameOut {
            info: info::PAIRWISE | info::MIC,
            replay: f.replay,
            nonce: snonce,
            data: self.rsn_ie.clone(),
            ..Default::default()
        });
        self.pending = Some(Pending { anonce: f.nonce, snonce, ptk });
        Action::Reply(frame)
    }

    /// Message 3: check it, take the GTK, answer with message 4
    fn message_3(&mut self, eapol: &[u8], f: &KeyFrame<'_>) -> Result<Action, HandshakeError> {
        let retransmit = self.installed.as_ref().filter(|(anonce, _)| *anonce == f.nonce);
        let (anonce, ptk) = match (retransmit, &self.pending) {
            (Some(done), _) => done.clone(),
            (None, Some(p)) => (p.anonce, p.ptk.clone()),
            (None, None) => return Err(HandshakeError::Unexpected("message 3 before message 1")),
        };
        if anonce != f.nonce {
            return Err(HandshakeError::Unexpected("message 3 ANonce differs from message 1"));
        }
        check_mic(&ptk, eapol, f)?;
        self.last_replay = Some(f.replay);
        let gtk = decrypt_gtk(&ptk, f)?;
        let frame = signed(&ptk, KeyFrameOut {
            info: info::PAIRWISE | info::MIC | info::SECURE,
            replay: f.replay,
            ..Default::default()
        });
        if retransmit.is_some() {
            return Ok(Action::Reply(frame)); // keys already in use: never reinstall
        }
        // A PTK rekey repeats the GTK in use: reinstalling it would reset its
        // replay counter (KRACK, CVE-2017-13080)
        let group = (self.gtk.as_ref() != Some(&gtk)).then(|| group_key(&gtk, f));
        let keys = Keys { pairwise: Some(ptk.tk), group };
        self.pending = None;
        self.installed = Some((anonce, ptk));
        self.gtk = Some(gtk);
        Ok(Action::ReplyAndInstall { frame, keys })
    }

    /// Group message 1: a new GTK under the current PTK
    fn group_message_1(&mut self, eapol: &[u8], f: &KeyFrame<'_>) -> Result<Action, HandshakeError> {
        let Some((_, ptk)) = self.installed.clone() else {
            return Err(HandshakeError::Unexpected("group key before the pairwise handshake"));
        };
        check_mic(&ptk, eapol, f)?;
        self.last_replay = Some(f.replay);
        let gtk = decrypt_gtk(&ptk, f)?;
        let frame = signed(&ptk, KeyFrameOut {
            info: info::MIC | info::SECURE,
            replay: f.replay,
            ..Default::default()
        });
        if self.gtk.as_ref() == Some(&gtk) {
            return Ok(Action::Reply(frame));
        }
        let keys = Keys { pairwise: None, group: Some(group_key(&gtk, f)) };
        self.gtk = Some(gtk);
        Ok(Action::ReplyAndInstall { frame, keys })
    }
}

/// Builds `out` as a version-2 frame and fills in its MIC
fn signed(ptk: &Ptk, mut out: KeyFrameOut) -> Vec<u8> {
    out.info |= info::VER_HMAC_SHA1_AES;
    let mut bytes = eapol::build(&out);
    let mic = crypto::mic(&ptk.kck, &bytes);
    eapol::set_mic(&mut bytes, &mic);
    bytes
}

fn check_mic(ptk: &Ptk, eapol: &[u8], f: &KeyFrame<'_>) -> Result<(), HandshakeError> {
    // The MIC covers the EAPOL PDU only, not any Ethernet padding after it
    if crypto::mic_ok(&ptk.kck, &eapol::zero_mic(&eapol[..f.pdu_len]), &f.mic) {
        Ok(())
    } else {
        Err(HandshakeError::BadMic)
    }
}

fn decrypt_gtk(ptk: &Ptk, f: &KeyFrame<'_>) -> Result<Gtk, HandshakeError> {
    if f.info & info::ENCRYPTED == 0 {
        return Err(HandshakeError::BadKeyData);
    }
    let plain = crypto::aes_unwrap(&ptk.kek, f.data).ok_or(HandshakeError::BadKeyData)?;
    let gtk = eapol::find_gtk(&plain).ok_or(HandshakeError::BadKeyData)?;
    if gtk.index == 0 {
        return Err(HandshakeError::BadKeyData); // group keys use indices 1..3
    }
    group_cipher(&gtk)?;
    Ok(gtk)
}

fn group_cipher(gtk: &Gtk) -> Result<GroupCipher, HandshakeError> {
    match gtk.key.len() {
        CCMP_KEY_LEN => Ok(GroupCipher::Ccmp),
        TKIP_KEY_LEN => Ok(GroupCipher::Tkip),
        _ => Err(HandshakeError::Unsupported("group cipher (CCMP or TKIP only)")),
    }
}

fn group_key(gtk: &Gtk, f: &KeyFrame<'_>) -> GroupKey {
    GroupKey {
        cipher: group_cipher(gtk).expect("checked in decrypt_gtk"),
        index: gtk.index,
        key: gtk.key.clone(),
        rsc: f.rsc[..6].try_into().expect("6 bytes"),
    }
}

#[cfg(test)]
#[path = "handshake_tests.rs"]
mod tests;
