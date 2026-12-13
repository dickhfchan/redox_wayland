//! driver-network adapter: frames from the network stack go to wl's
//! ndo_start_xmit; frames wl received wait in the platform's RX queue
use std::ffi::c_void;
use std::time::Duration;

use driver_network::NetworkAdapter;
use syscall::{Error, Result, EIO, ENETDOWN};

/// kpi_net_xmit results (include/kpi/driver.h)
const XMIT_BUSY: i32 = -16;
const XMIT_DOWN: i32 = -100;

use crate::{ffi, plat};

/// How long a send waits for wl to restart a stopped transmit queue
const XMIT_RETRIES: u32 = 200;
const XMIT_RETRY_WAIT: Duration = Duration::from_micros(250);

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
        for _ in 0..XMIT_RETRIES {
            // SAFETY: netdev is wl's registered device; buf is valid for the call
            match unsafe { ffi::kpi_net_xmit(self.netdev, buf.as_ptr().cast(), buf.len()) } {
                0 => return Ok(buf.len()),
                XMIT_DOWN => return Err(Error::new(ENETDOWN)),
                XMIT_BUSY => std::thread::sleep(XMIT_RETRY_WAIT),
                other => {
                    log::warn!("transmit failed: {other}");
                    return Err(Error::new(EIO));
                }
            }
        }
        log::warn!("transmit queue stayed stopped; frame dropped");
        Err(Error::new(EIO))
    }
}
