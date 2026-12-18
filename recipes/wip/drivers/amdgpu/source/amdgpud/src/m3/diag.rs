//! What the PCI function and the IH say about interrupt delivery, logged
//! when an interrupt the GPU raised did not reach the driver.
use amdgpu_logic::ih::regs;
use pcid_interface::PciFunctionHandle;

use super::GpuMem;
use crate::mmio::Mmio;

/// PCI capability ID of MSI.
const CAP_MSI: u32 = 0x05;
/// Capabilities to walk at most (the list is in a 256-byte space).
const MAX_CAPS: usize = 48;

fn config(pcid: &mut PciFunctionHandle, offset: u16) -> u32 {
    // SAFETY: reading a configuration register has no side effect on the
    // ones read here (command/status, capability list, MSI).
    unsafe { pcid.read_config(offset & !3) }
}

/// Command/status and the MSI capability as the guest sees them.
pub fn pci_state(pcid: &mut PciFunctionHandle) -> String {
    let cs = config(pcid, 0x04);
    let (command, status) = (cs & 0xFFFF, cs >> 16);
    let mut out = format!(
        "PCI command {command:#06x} (bus master {}, INTx disable {}), status {status:#06x} (INTx pending {})",
        command >> 2 & 1,
        command >> 10 & 1,
        status >> 3 & 1
    );
    let mut at = (config(pcid, 0x34) & 0xFC) as u16;
    for _ in 0..MAX_CAPS {
        if at == 0 {
            break;
        }
        let head = config(pcid, at);
        if head & 0xFF == CAP_MSI {
            let control = head >> 16;
            let wide = control >> 7 & 1 == 1;
            let data = config(pcid, at + if wide { 12 } else { 8 }) & 0xFFFF;
            out += &format!(
                "; MSI cap at {at:#x}: control {control:#06x} (enable {}, 64-bit {wide}), address {:#x}:{:#010x}, data {data:#06x}",
                control & 1,
                if wide { config(pcid, at + 8) } else { 0 },
                config(pcid, at + 4)
            );
            return out;
        }
        at = (head >> 8 & 0xFC) as u16;
    }
    out + "; no MSI capability found"
}

/// Log the PCI and IH state after an interrupt went missing.
pub fn missing_interrupt(mmio: &mut Mmio, pcid: &mut PciFunctionHandle, mem: &GpuMem) {
    log::error!("amdgpud: M3 irq-diag: {}", pci_state(pcid));
    log::error!(
        "amdgpud: M3 irq-diag: IH_CNTL {:#010x}, IH_RB_CNTL {:#010x}, IH_RB_RPTR {:#x}, IH_RB_WPTR {:#x}, writeback wptr {:#x}, INTERRUPT_CNTL {:#010x}",
        mmio.rreg(regs::IH_CNTL),
        mmio.rreg(regs::IH_RB_CNTL),
        mmio.rreg(regs::IH_RB_RPTR),
        mmio.rreg(regs::IH_RB_WPTR),
        mem.wptr(),
        mmio.rreg(regs::INTERRUPT_CNTL)
    );
}
