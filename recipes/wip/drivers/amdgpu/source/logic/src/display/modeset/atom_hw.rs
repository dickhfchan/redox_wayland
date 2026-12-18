//! [`DisplayHw`] over the ATOM interpreter and an [`AtomHost`] (the
//! daemon's MMIO): tables through [`Interpreter::execute_table`], AUX
//! through [`AtomAux`], registers through the host.
use alloc::vec::Vec;

use super::{DisplayHw, ModesetError};
use crate::atom::{AtomHost, Interpreter, VbiosImage};
use crate::display::atom_args::{pack, PS_DWORDS};
use crate::display::dp::atom_aux::AtomAux;
use crate::display::dp::aux::{AuxChannel, AuxError, AuxMsg, AuxReply};

/// One connector's display hardware.
pub struct AtomDisplayHw<'i, 'a, H: AtomHost> {
    image: VbiosImage<'a>,
    interp: &'i mut Interpreter<'a>,
    host: &'i mut H,
    channel_id: u8,
    hpd: u8,
}

impl<'i, 'a, H: AtomHost> AtomDisplayHw<'i, 'a, H> {
    /// The hardware behind `interp` (built from `image`) and `host`, with
    /// the AUX channel `channel_id` and HPD pin `hpd` of the connector.
    pub fn new(
        image: VbiosImage<'a>,
        interp: &'i mut Interpreter<'a>,
        host: &'i mut H,
        channel_id: u8,
        hpd: u8,
    ) -> Self {
        Self {
            image,
            interp,
            host,
            channel_id,
            hpd,
        }
    }
}

impl<H: AtomHost> AuxChannel for AtomDisplayHw<'_, '_, H> {
    fn transfer(
        &mut self,
        msg: &AuxMsg,
        data: &[u8],
        buf: &mut [u8],
    ) -> Result<AuxReply, AuxError> {
        AtomAux::new(self.interp, self.host, self.channel_id, self.hpd).transfer(msg, data, buf)
    }

    fn delay_us(&mut self, us: u32) {
        self.host.udelay(us);
    }
}

impl<H: AtomHost> DisplayHw for AtomDisplayHw<'_, '_, H> {
    fn table_rev(&mut self, index: usize) -> Option<(u8, u8)> {
        let t = self.image.command_table(index).ok()??;
        Some((t.header.format_revision, t.header.content_revision))
    }

    fn run_table(&mut self, index: usize, args: &[u8]) -> Result<Vec<u8>, ModesetError> {
        let mut ps = pack(args);
        if ps.len() < PS_DWORDS {
            ps.resize(PS_DWORDS, 0);
        }
        self.interp
            .execute_table(self.host, index, &mut ps)
            .map_err(|_| ModesetError::Table("ATOM table"))?;
        Ok(ps.iter().flat_map(|w| w.to_le_bytes()).collect())
    }

    fn rreg(&mut self, reg: u32) -> u32 {
        self.host.reg_read(reg)
    }

    fn wreg(&mut self, reg: u32, value: u32) {
        self.host.reg_write(reg, value);
    }
}
