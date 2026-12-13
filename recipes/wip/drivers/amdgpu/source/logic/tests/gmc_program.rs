//! GMC v6 register programming as pure write lists (M2): gmc_v6_0_mc_program
//! and gmc_v6_0_gart_enable. Expected values were computed by hand from the
//! Linux code and gmc_6_0_d.h / gmc_6_0_sh_mask.h.
#![allow(clippy::indexing_slicing)]
use amdgpu_logic::gmc::program::{
    flush_tlb_write, gart_enable_writes, mc_program_writes, vm_context_base_reg, GartParams,
    ProgramError,
};
use amdgpu_logic::gmc::{mc_layout, vm_config, McInputs, McLayout, VmConfig, GART_SIZE_PITCAIRN};
use amdgpu_logic::RegWrite;

const MIB: u64 = 1 << 20;
const GIB: u64 = 1 << 30;

fn layout() -> McLayout {
    mc_layout(&McInputs {
        fb_location: 0xF47F_F400,
        vram_bytes: 2048 * MIB,
        aperture_bytes: 256 * MIB,
        gart_bytes: GART_SIZE_PITCAIRN,
    })
    .unwrap()
}

fn w(reg: u32, value: u32) -> RegWrite {
    RegWrite { reg, value }
}

fn params() -> GartParams {
    GartParams {
        table_addr: 0xF4_0010_0000,
        dummy_page_addr: 0x1234_5000,
        fault_enable_default: true,
    }
}

#[test]
fn mc_program_initialises_hdp_then_apertures() {
    let writes = mc_program_writes(&layout(), 0xF4_0090_0000).unwrap();
    assert_eq!(writes.len(), 32 * 5 + 1 + 6);
    // HDP: 32 groups of 5 registers, stride 6, from 0xb05.
    assert_eq!(writes[0], w(0xB05, 0));
    assert_eq!(writes[4], w(0xB09, 0));
    assert_eq!(writes[5], w(0xB0B, 0));
    assert_eq!(writes[159], w(0xB05 + 31 * 6 + 4, 0));
    assert_eq!(writes[160], w(0x1528, 0), "HDP_REG_COHERENCY_FLUSH_CNTL");
    assert_eq!(
        writes[161..],
        [
            w(0x080D, 0x0F40_0000), // SYSTEM_APERTURE_LOW = vram_start >> 12
            w(0x080E, 0x0F47_FFFF), // SYSTEM_APERTURE_HIGH = vram_end >> 12
            w(0x080F, 0x0F40_0900), // SYSTEM_APERTURE_DEFAULT = scratch >> 12
            w(0x080C, 0),           // AGP_BASE
            w(0x080A, 0),           // AGP_TOP = agp_end >> 22
            w(0x080B, 0x03FF_FFFF), // AGP_BOT = 0xFFFF_FFFF_FFFF >> 22
        ]
    );
}

#[test]
fn mc_program_rejects_a_misaligned_scratch_page() {
    let r = mc_program_writes(&layout(), 0xF4_0090_0010);
    assert_eq!(r.err(), Some(ProgramError::Misaligned));
}

#[test]
fn gart_enable_matches_linux_for_the_mac_pro() {
    let vm = vm_config(64 * GIB);
    let writes = gart_enable_writes(&layout(), &vm, &params()).unwrap();
    let mut expect = vec![
        w(0x0819, 0x0000_055B), // MC_VM_MX_L1_TLB_CNTL
        w(0x0500, 0x000B_8603), // VM_L2_CNTL
        w(0x0501, 0x0000_0003), // VM_L2_CNTL2
        w(0x0502, 0x0014_8009), // VM_L2_CNTL3, fragment 9
        w(0x0557, 0),           // CONTEXT0 START = gart_start >> 12
        w(0x055F, 0x0003_FFFF), // CONTEXT0 END = gart_end >> 12
        w(0x054F, 0x0F40_0100), // CONTEXT0 BASE = table >> 12
        w(0x0546, 0x0001_2345), // CONTEXT0 fault default = dummy >> 12
        w(0x050C, 0),           // CONTEXT0_CNTL2
        w(0x0504, 0x0000_0011), // CONTEXT0_CNTL: enable, depth 0, range fault
        w(0x0575, 0),
        w(0x0576, 0),
        w(0x0577, 0),
        w(0x0558, 0),           // CONTEXT1 START
        w(0x0560, 0x03FF_FFFF), // CONTEXT1 END = max_pfn - 1
    ];
    for vmid in 1..16u32 {
        let reg = if vmid < 8 {
            0x054F + vmid
        } else {
            0x050E + vmid - 8
        };
        expect.push(w(reg, 0x0F40_0100));
    }
    expect.extend([
        w(0x0547, 0x0001_2345), // CONTEXT1 fault default
        w(0x050D, 4),           // CONTEXT1_CNTL2
        w(0x0505, 0x0100_0003), // enable, depth 1, block size 10 - 9
        w(0x0505, 0x0109_2493), // + the six *_FAULT_ENABLE_DEFAULT bits
        w(0x051E, 1),           // VM_INVALIDATE_REQUEST, vmid 0
    ]);
    assert_eq!(writes, expect);
}

#[test]
fn faults_can_be_left_disabled() {
    let vm = vm_config(64 * GIB);
    let p = GartParams {
        fault_enable_default: false,
        ..params()
    };
    let writes = gart_enable_writes(&layout(), &vm, &p).unwrap();
    let n = writes.len();
    assert_eq!(writes[n - 3], w(0x0505, 0x0100_0003));
    assert_eq!(writes[n - 2], w(0x0505, 0x0100_0003));
}

#[test]
fn gart_enable_validates_its_inputs() {
    let vm = vm_config(64 * GIB);
    let l = layout();
    let bad_table = GartParams {
        table_addr: 0xF4_0010_0800,
        ..params()
    };
    assert_eq!(
        gart_enable_writes(&l, &vm, &bad_table).err(),
        Some(ProgramError::Misaligned)
    );
    let far_dummy = GartParams {
        dummy_page_addr: 1 << 44,
        ..params()
    };
    assert_eq!(
        gart_enable_writes(&l, &vm, &far_dummy).err(),
        Some(ProgramError::AddressTooHigh)
    );
    let odd_vm = VmConfig {
        block_size: 8,
        ..vm
    };
    assert_eq!(
        gart_enable_writes(&l, &odd_vm, &params()).err(),
        Some(ProgramError::BadVmConfig)
    );
    let huge_vm = VmConfig {
        max_pfn: 1 << 33,
        ..vm
    };
    assert_eq!(
        gart_enable_writes(&l, &huge_vm, &params()).err(),
        Some(ProgramError::BadVmConfig)
    );
    let odd_vm = VmConfig { max_pfn: 0, ..vm };
    assert_eq!(
        gart_enable_writes(&l, &odd_vm, &params()).err(),
        Some(ProgramError::BadVmConfig)
    );
    let odd_vm = VmConfig {
        fragment_size: 32,
        ..vm
    };
    assert_eq!(
        gart_enable_writes(&l, &odd_vm, &params()).err(),
        Some(ProgramError::BadVmConfig)
    );
}

#[test]
fn per_vmid_registers() {
    assert_eq!(vm_context_base_reg(0), Some(0x054F));
    assert_eq!(vm_context_base_reg(7), Some(0x0556));
    assert_eq!(vm_context_base_reg(8), Some(0x050E));
    assert_eq!(vm_context_base_reg(15), Some(0x0515));
    assert_eq!(vm_context_base_reg(16), None);
    assert_eq!(flush_tlb_write(3), Some(w(0x051E, 1 << 3)));
    assert_eq!(flush_tlb_write(16), None);
}
