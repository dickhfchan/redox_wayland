//! The C entry points of libwl-kpi.a (include/kpi/driver.h, kpi/wlctl.h)
use std::ffi::{c_char, c_int, c_void};

/// include/kpi/wlctl.h: struct kpi_wl_bss
#[repr(C)]
#[derive(Clone, Copy)]
pub struct KpiWlBss {
    pub bssid: [u8; 6],
    pub ssid: [u8; 33],
    pub rssi: i16,
    pub channel: u16,
    pub secure: u8,
}

/// include/kpi/wlctl.h: struct kpi_wl_status
#[repr(C)]
#[derive(Clone, Copy)]
pub struct KpiWlStatus {
    pub associated: c_int,
    pub bssid: [u8; 6],
    pub ssid: [u8; 33],
    pub rssi: c_int,
}

impl Default for KpiWlStatus {
    fn default() -> Self {
        Self { associated: 0, bssid: [0; 6], ssid: [0; 33], rssi: 0 }
    }
}

impl Default for KpiWlBss {
    fn default() -> Self {
        Self { bssid: [0; 6], ssid: [0; 33], rssi: 0, channel: 0, secure: 0 }
    }
}

/// A NUL-terminated SSID field as text
pub fn ssid_str(raw: &[u8; 33]) -> String {
    let n = raw.iter().position(|&b| b == 0).unwrap_or(raw.len());
    String::from_utf8_lossy(&raw[..n]).into_owned()
}

extern "C" {
    pub fn kpi_driver_start() -> c_int;
    pub fn kpi_net_open(netdev: *mut c_void) -> c_int;
    pub fn kpi_net_xmit(netdev: *mut c_void, frame: *const c_void, len: usize) -> c_int;
    pub fn kpi_wl_up(netdev: *mut c_void) -> c_int;
    pub fn kpi_wl_set_radio(netdev: *mut c_void, on: c_int) -> c_int;
    pub fn kpi_wl_scan(netdev: *mut c_void) -> c_int;
    pub fn kpi_wl_scan_results(netdev: *mut c_void, out: *mut KpiWlBss, max: c_int) -> c_int;
    pub fn kpi_wl_connect_wpa2_psk(netdev: *mut c_void, ssid: *const c_char) -> c_int;
    pub fn kpi_wl_connect_open(netdev: *mut c_void, ssid: *const c_char) -> c_int;
    pub fn kpi_wl_disconnect(netdev: *mut c_void) -> c_int;
    pub fn kpi_wl_join_result() -> c_int;
    pub fn kpi_softirq_take_max_delay_ns() -> u64;
    pub fn kpi_pci_take_polled_irqs() -> u64;
    pub fn kpi_wl_status(netdev: *mut c_void, st: *mut KpiWlStatus) -> c_int;
    pub fn kpi_wl_set_power_save(netdev: *mut c_void, on: c_int) -> c_int;
    pub fn kpi_wl_assoc_req_ies(netdev: *mut c_void, out: *mut u8, max: usize) -> c_int;
    pub fn kpi_wl_set_key(
        netdev: *mut c_void,
        index: c_int,
        key: *const u8,
        len: usize,
        ap: *const u8,
        rsc: *const u8,
    ) -> c_int;
}
