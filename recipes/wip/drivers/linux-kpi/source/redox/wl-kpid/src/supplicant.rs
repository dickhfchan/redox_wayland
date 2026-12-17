//! The host side of WPA2-PSK for wl, as wpa_supplicant is on Linux: EAPOL
//! frames from the AP (diverted by plat.rs) go through the handshake in
//! wl_kpid_logic::wpa; its answers go out through wl's transmit path and
//! the keys it derives are installed with WLC_SET_KEY.
use std::ffi::c_void;
use std::fs::File;
use std::io::Read;
use std::time::Duration;

use driver_network::NetworkAdapter;
use wl_kpid_logic::wpa::eapol;
use wl_kpid_logic::wpa::handshake::{Action, Keys, Supplicant};

use crate::adapter::WlAdapter;
use crate::ffi;
use crate::plat::fmt_mac;

/// Room for an association request's IEs (wl keeps at most 512 bytes)
const ASSOC_IES_MAX: usize = 512;
/// wl may queue message 4 for its transmit task: give it time to leave in
/// the clear before the pairwise key turns encryption on
const MSG4_TX_SETTLE: Duration = Duration::from_millis(50);

pub struct Session {
    netdev: *mut c_void,
    own: [u8; 6],
    pmk: [u8; 32],
    /// /scheme/rand, opened before the daemon left its namespace
    rand: File,
    /// The handshake with the AP wl is associated to (its BSSID); None
    /// until that AP's first frame, or after keys failed to install
    sup: Option<([u8; 6], Supplicant)>,
}

impl Session {
    pub fn new(netdev: *mut c_void, own: [u8; 6], pmk: [u8; 32], rand: File) -> Self {
        Self { netdev, own, pmk, rand, sup: None }
    }

    /// Forgets the last handshake: call before each association
    pub fn reset(&mut self) {
        self.sup = None;
    }

    pub fn is_keyed(&self) -> bool {
        self.sup.as_ref().is_some_and(|(_, sup)| sup.is_keyed())
    }

    /// Handles one received Ethernet frame carrying EAPOL
    pub fn on_frame(&mut self, frame: &[u8]) {
        let Some((ap, pdu)) = eapol::from_ethernet(frame) else { return };
        let mut nonce = [0u8; 32];
        if let Err(err) = self.rand.read_exact(&mut nonce) {
            log::error!("no random nonce ({err}): EAPOL frame ignored");
            return;
        }
        let Some(sup) = self.supplicant_for(ap) else { return };
        match sup.handle(pdu, nonce) {
            Ok(Action::Reply(answer)) => self.send(&ap, &answer),
            Ok(Action::ReplyAndInstall { frame: answer, keys }) => {
                self.send(&ap, &answer);
                if !self.install(&ap, &keys) {
                    self.sup = None; // not keyed: the next join starts over
                }
            }
            Err(err) => log::warn!("EAPOL-Key from {} rejected: {err:?}", fmt_mac(&ap)),
        }
    }

    /// The handshake with `ap` if wl is associated to it; started on its
    /// first frame (the RSN element we must repeat is known only after
    /// association) and started again when wl roams to another AP
    fn supplicant_for(&mut self, ap: [u8; 6]) -> Option<&mut Supplicant> {
        let bssid = self.associated_bssid();
        if bssid != Some(ap) {
            log::warn!("EAPOL frame from {}, not our AP: dropped", fmt_mac(&ap));
            return None;
        }
        if self.sup.as_ref().is_none_or(|(bound, _)| *bound != ap) {
            let rsn_ie = self.assoc_rsn_ie()?;
            log::info!("WPA2 handshake with {}", fmt_mac(&ap));
            self.sup = Some((ap, Supplicant::new(self.pmk, self.own, ap, rsn_ie)));
        }
        self.sup.as_mut().map(|(_, sup)| sup)
    }

    fn associated_bssid(&self) -> Option<[u8; 6]> {
        let mut st = ffi::KpiWlStatus::default();
        // SAFETY: netdev is wl's registered device; st outlives the call
        unsafe { ffi::kpi_wl_status(self.netdev, &mut st) };
        (st.associated != 0).then_some(st.bssid)
    }

    fn assoc_rsn_ie(&self) -> Option<Vec<u8>> {
        let mut ies = vec![0u8; ASSOC_IES_MAX];
        // SAFETY: netdev is wl's registered device; ies has ASSOC_IES_MAX bytes
        let n = unsafe { ffi::kpi_wl_assoc_req_ies(self.netdev, ies.as_mut_ptr(), ies.len()) };
        if n < 0 {
            log::error!("association IEs: error {n}");
            return None;
        }
        let ie = eapol::find_rsn_ie(&ies[..n as usize]).map(<[u8]>::to_vec);
        if ie.is_none() {
            log::error!("association request carried no RSN element");
        }
        ie
    }

    fn send(&self, ap: &[u8; 6], pdu: &[u8]) {
        let frame = eapol::ethernet(ap, &self.own, pdu);
        if let Err(err) = WlAdapter::new(self.netdev, self.own).write_packet(&frame) {
            log::warn!("EAPOL frame not sent: {err}");
        }
    }

    /// Installs the keys; false if wl refused one
    fn install(&self, ap: &[u8; 6], keys: &Keys) -> bool {
        let mut ok = true;
        if let Some(tk) = &keys.pairwise {
            wl_kpid_logic::pacing::sleep(MSG4_TX_SETTLE);
            // SAFETY: netdev is wl's device; key and address outlive the call
            let ret = unsafe { ffi::kpi_wl_set_key(self.netdev, 0, tk.as_ptr(), tk.len(), ap.as_ptr(), std::ptr::null()) };
            ok &= log_install("pairwise key", ret);
        }
        if let Some(g) = &keys.group {
            // SAFETY: as above; rsc is 6 bytes
            let ret = unsafe {
                ffi::kpi_wl_set_key(self.netdev, g.index.into(), g.key.as_ptr(), g.key.len(), std::ptr::null(), g.rsc.as_ptr())
            };
            ok &= log_install(&format!("group key {} ({:?})", g.index, g.cipher), ret);
        }
        ok
    }
}

fn log_install(what: &str, ret: i32) -> bool {
    if ret == 0 {
        log::info!("{what} installed");
    } else {
        log::error!("{what}: WLC_SET_KEY error {ret}");
    }
    ret == 0
}
