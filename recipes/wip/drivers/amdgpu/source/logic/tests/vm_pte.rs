//! SI PTE/PDE encoding (M2): amdgpu_vm.h flag bits, gmc_v6_0_get_vm_pte /
//! get_vm_pde, amdgpu_gmc_set_pte_pde and amdgpu_ttm_tt_pte_flags.
use amdgpu_logic::vm::pte::{
    self, bo_pte_flags, decode, encode_pde, encode_pte, mapping_pte_flags, Domain,
};
use amdgpu_logic::vm::VmError;

#[test]
fn flag_bits_match_amdgpu_vm_h() {
    assert_eq!(pte::VALID, 1 << 0);
    assert_eq!(pte::SYSTEM, 1 << 1);
    assert_eq!(pte::SNOOPED, 1 << 2);
    assert_eq!(pte::EXECUTABLE, 1 << 4);
    assert_eq!(pte::READABLE, 1 << 5);
    assert_eq!(pte::WRITEABLE, 1 << 6);
    assert_eq!(pte::frag(9), 9 << 7);
    assert_eq!(pte::frag(0x3F), 0x1F << 7, "fragment field is 5 bits");
    assert_eq!(pte::PRT, 1 << 51);
    assert_eq!(pte::ADDR_MASK, 0x0000_00FF_FFFF_F000);
}

#[test]
fn pte_holds_address_and_flags() {
    let v = encode_pte(0x1234_5000, pte::VALID | pte::READABLE | pte::WRITEABLE).unwrap();
    assert_eq!(v, 0x1234_5061);
    let v = encode_pte(0xFF_FFFF_F000, pte::VALID | pte::SYSTEM | pte::SNOOPED).unwrap();
    assert_eq!(v, 0xFF_FFFF_F007);
}

#[test]
fn si_strips_executable_and_prt() {
    let v = encode_pte(0x2000, pte::VALID | pte::EXECUTABLE | pte::PRT).unwrap();
    assert_eq!(v, 0x2001);
}

#[test]
fn pte_rejects_bad_addresses_and_unknown_flags() {
    assert_eq!(encode_pte(0x1001, pte::VALID), Err(VmError::Misaligned));
    assert_eq!(
        encode_pte(1 << 40, pte::VALID),
        Err(VmError::AddressTooHigh)
    );
    assert_eq!(encode_pte(0x1000, 1 << 12), Err(VmError::BadFlags));
    assert_eq!(encode_pte(0x1000, 1 << 40), Err(VmError::BadFlags));
}

#[test]
fn pde_is_page_table_address_plus_valid() {
    assert_eq!(encode_pde(0xF4_0020_0000), Ok(0xF4_0020_0001));
    assert_eq!(encode_pde(0xF4_0020_0800), Err(VmError::Misaligned));
    assert_eq!(encode_pde(0x100_0000_0000), Err(VmError::AddressTooHigh));
}

#[test]
fn decode_splits_an_entry() {
    let d = decode(0xF4_0000_1000 | pte::frag(9) | 0x67);
    assert_eq!(d.addr, 0xF4_0000_1000);
    assert!(d.valid && d.system && d.snooped && d.readable && d.writable);
    assert_eq!(d.fragment, 9);
    let d = decode(0);
    assert!(!d.valid && !d.readable);
}

#[test]
fn bo_flags_follow_the_placement() {
    let rw = pte::VALID | pte::READABLE | pte::WRITEABLE;
    assert_eq!(bo_pte_flags(Domain::Vram, false), rw);
    assert_eq!(
        bo_pte_flags(Domain::Gtt { cached: true }, false),
        rw | pte::SYSTEM | pte::SNOOPED
    );
    assert_eq!(
        bo_pte_flags(Domain::Gtt { cached: false }, false),
        rw | pte::SYSTEM
    );
    assert_eq!(bo_pte_flags(Domain::Vram, true), pte::VALID | pte::READABLE);
}

#[test]
fn mapping_flags_filter_read_and_write() {
    let bo = bo_pte_flags(Domain::Gtt { cached: true }, false);
    // AMDGPU_VM_PAGE_READABLE = 2, WRITEABLE = 4, EXECUTABLE = 8.
    assert_eq!(mapping_pte_flags(bo, 2), bo & !pte::WRITEABLE);
    assert_eq!(mapping_pte_flags(bo, 2 | 4 | 8), bo);
    assert_eq!(
        mapping_pte_flags(bo, 0),
        bo & !(pte::READABLE | pte::WRITEABLE)
    );
}
