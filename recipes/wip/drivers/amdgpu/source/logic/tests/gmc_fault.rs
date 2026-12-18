//! VM protection faults on SI (`gmc_v6_0_process_interrupt` and
//! `gmc_v6_0_vm_decode_fault`): VM_CONTEXT1_PROTECTION_FAULT_STATUS
//! fields, the page address, and the clear bit in VM_CONTEXT1_CNTL2.
use amdgpu_logic::gmc::fault::{clear_value, decode_fault, VmFault};

#[test]
fn nothing_when_both_are_zero() {
    assert_eq!(decode_fault(0, 0), None);
}

#[test]
fn fields() {
    // PROTECTIONS 0x10 (bits 7:0), client 0x34 (19:12), write (24),
    // VMID 5 (28:25); address register is a page number.
    let status = 0x10 | (0x34 << 12) | (1 << 24) | (5 << 25);
    assert_eq!(
        decode_fault(status, 0x800),
        Some(VmFault {
            vmid: 5,
            client_id: 0x34,
            write: true,
            protections: 0x10,
            addr: 0x80_0000,
            status,
        })
    );
    let read = decode_fault(1 << 25, 0x123).unwrap();
    assert!(!read.write);
    assert_eq!(read.vmid, 1);
    assert_eq!(read.addr, 0x12_3000);
}

#[test]
fn an_address_without_status_is_still_a_fault() {
    let f = decode_fault(0, 0x10).unwrap();
    assert_eq!(f.addr, 0x1_0000);
    assert_eq!(f.vmid, 0);
}

#[test]
fn clear_sets_bit_0() {
    // WREG32_P(mmVM_CONTEXT1_CNTL2, 1, ~1).
    assert_eq!(clear_value(4), 5);
    assert_eq!(clear_value(5), 5);
    assert_eq!(clear_value(0xFFFF_FFFE), 0xFFFF_FFFF);
}
