//! M3 HPD probe: may an HPD pin raise an interrupt on this card?
//!
//! Not a pass/fail step. On the Mac Pro's second D300 the pin reads
//! "nothing connected" and stayed silent with either polarity, so the
//! test interrupt comes from the DMA trap instead (`m3::dma`). The probe
//! logs what happens and always puts the pin back as it was found.
use std::time::Duration;

use amdgpu_logic::display::hpd::{disp_int_status, hpd_int_enable_write, hpd_regs, hpd_sense};
use amdgpu_logic::ih::selftest::{
    find_hotplug, fire_writes, polarity_attempts, rearm_writes, restore_writes, HpdPin,
};
use amdgpu_logic::ih::IhRing;

use super::{drain, log_entries, write_all, GpuMem};
use crate::irq::{Irq, Token};
use crate::mmio::Mmio;
use crate::steps::StepResult;

/// The pin probed.
const HPD_PIN: usize = 0;
/// How long one polarity gets to fire.
const FIRE_WAIT: Duration = Duration::from_millis(500);

/// Probe the pin, log the outcome, restore the pin. Never fails M3.
pub(super) fn probe(mmio: &mut Mmio, irq: &Irq, ring: &mut IhRing, mem: &GpuMem) {
    let orig = match read_pin(mmio) {
        Ok(p) => p,
        Err(e) => {
            log::warn!("amdgpud: M3 hpd-probe: cannot read pin {HPD_PIN}: {e}");
            return;
        }
    };
    log::info!(
        "amdgpud: M3 hpd-probe: pin {HPD_PIN}: CONTROL {:#x}, INT_CONTROL {:#x}, INT_STATUS {:#x} (sense {})",
        orig.control,
        orig.int_control,
        orig.int_status,
        u8::from(hpd_sense(orig.int_status))
    );
    let outcome = attempt(mmio, irq, ring, mem, &orig);
    if let Some(writes) = restore_writes(HPD_PIN, &orig) {
        write_all(mmio, &writes);
    }
    match outcome {
        Ok(msg) => log::info!("amdgpud: M3 hpd-probe: {msg}; pin restored"),
        Err(e) => log::warn!("amdgpud: M3 hpd-probe: {e}; pin restored (not an M3 failure)"),
    }
}

fn read_pin(mmio: &mut Mmio) -> StepResult<HpdPin> {
    let r = hpd_regs(HPD_PIN).ok_or("no such HPD pin")?;
    Ok(HpdPin {
        control: mmio.rreg(r.control),
        int_control: mmio.rreg(r.int_control),
        int_status: mmio.rreg(r.int_status),
    })
}

fn disp_int(mmio: &mut Mmio) -> u32 {
    disp_int_status(HPD_PIN).map_or(0, |s| mmio.rreg(s.reg))
}

/// Try each polarity; on a hit, find the IV and ack + re-arm as Linux does.
fn attempt(
    mmio: &mut Mmio,
    irq: &Irq,
    ring: &mut IhRing,
    mem: &GpuMem,
    orig: &HpdPin,
) -> StepResult<String> {
    let Some(token) = fire(mmio, irq, ring, mem, orig)? else {
        return Ok("no interrupt with either polarity (no connector on this pin?)".into());
    };
    let (raw, entries) = drain(mmio, ring, mem)?;
    log_entries("hpd-probe", &entries);
    let hits = find_hotplug(&entries, HPD_PIN as u8).hits;
    let now = read_pin(mmio)?;
    let writes = rearm_writes(HPD_PIN, now.int_control, hpd_sense(now.int_status))
        .ok_or("no such HPD pin")?;
    write_all(mmio, &writes);
    if let Some(t) = token {
        irq.ack(t)?;
    }
    Ok(format!(
        "fired: {hits} HPD IV(s), interrupt {}, wptr {raw:#x}",
        if token.is_some() { "yes" } else { "no" }
    ))
}

/// Fire with each polarity until an interrupt or an IV shows up.
/// `Ok(None)`: neither fired. `Ok(Some(token))`: one did (token if an
/// interrupt reached the driver).
fn fire(
    mmio: &mut Mmio,
    irq: &Irq,
    ring: &IhRing,
    mem: &GpuMem,
    orig: &HpdPin,
) -> StepResult<Option<Option<Token>>> {
    for polarity in polarity_attempts(orig) {
        let writes = fire_writes(HPD_PIN, orig, polarity).ok_or("no such HPD pin")?;
        write_all(mmio, &writes);
        let got = irq.wait(FIRE_WAIT);
        let now = read_pin(mmio)?;
        log::info!(
            "amdgpud: M3 hpd-probe: polarity {}: interrupt {}, wptr {:#x}, INT_STATUS {:#x}, \
             INT_CONTROL {:#x}, DISP_INTERRUPT_STATUS {:#x}",
            u8::from(polarity),
            got.map_or("none".into(), |(_, t)| format!(
                "after {} us",
                t.as_micros()
            )),
            mem.wptr(),
            now.int_status,
            now.int_control,
            disp_int(mmio)
        );
        if got.is_some() || ring.pending_entries(mem.wptr()) > 0 {
            return Ok(Some(got.map(|(t, _)| t)));
        }
        let off = hpd_int_enable_write(HPD_PIN, now.int_control, false).ok_or("no such HPD pin")?;
        mmio.wreg(off.reg, off.value);
    }
    Ok(None)
}
