//! driver-network adapter: frames from the network stack go to wl's
//! ndo_start_xmit; frames wl received wait in the platform's RX queue
use std::ffi::c_void;
use std::time::Duration;

use driver_network::NetworkAdapter;
use wl_kpid_logic::pacing;
use syscall::{Error, Result, EIO, ENETDOWN};

/// kpi_net_xmit results (include/kpi/driver.h)
const XMIT_BUSY: i32 = -16;
const XMIT_DOWN: i32 = -100;

use crate::{ffi, plat};

/// How long a send waits for wl to restart a stopped transmit queue. The
/// retries yield instead of sleeping: the main thread once never woke from
/// a 250 us sleep here (wl_kpid_logic::pacing), and then read no frames
const XMIT_BUDGET: Duration = Duration::from_millis(50);

pub struct WlAdapter {
    netdev: *mut c_void,
    mac: [u8; 6],
}

impl WlAdapter {
    pub fn new(netdev: *mut c_void, mac: [u8; 6]) -> Self {
        Self { netdev, mac }
    }
}

impl NetworkAdapter for WlAdapter {
    fn mac_address(&mut self) -> [u8; 6] {
        self.mac
    }

    fn available_for_read(&mut self) -> usize {
        plat::rx_pending()
    }

    fn read_packet(&mut self, buf: &mut [u8]) -> Result<Option<usize>> {
        Ok(plat::rx_pop(buf))
    }

    fn write_packet(&mut self, buf: &[u8]) -> Result<usize> {
        let sent = pacing::retry_for(
            XMIT_BUDGET,
            || {
                // SAFETY: netdev is wl's registered device; buf is valid for the call
                match unsafe { ffi::kpi_net_xmit(self.netdev, buf.as_ptr().cast(), buf.len()) } {
                    0 => Some(Ok(buf.len())),
                    XMIT_DOWN => Some(Err(Error::new(ENETDOWN))),
                    XMIT_BUSY => None,
                    other => {
                        log::warn!("transmit failed: {other}");
                        Some(Err(Error::new(EIO)))
                    }
                }
            },
            std::thread::yield_now,
        );
        match sent {
            Some(Ok(n)) => {
                crate::stats::bump(&crate::stats::TX);
                crate::stats::tx_frame(n);
                Ok(n)
            }
            Some(Err(err)) => Err(err),
            None => {
                log::warn!("transmit queue stayed stopped; frame dropped");
                Err(Error::new(EIO))
            }
        }
    }
}
