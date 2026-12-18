//! relibc's amdgpu ioctl marshalling (M5c1): the ioctl struct and what
//! its pointers reach, flattened into the wire format amdgpud decodes.
#![allow(clippy::indexing_slicing)]

use std::collections::BTreeMap;

use amdgpu_logic::marshal::{from_wire, to_wire, MarshalError, UserMem};
use amdgpu_logic::uapi::cs::{chunk, decode_cs, UserFence};

/// User memory: blocks at addresses.
#[derive(Default)]
struct Mem {
    blocks: BTreeMap<u64, Vec<u8>>,
}

impl Mem {
    fn put(&mut self, addr: u64, b: &[u8]) {
        self.blocks.insert(addr, b.to_vec());
    }
}

impl UserMem for Mem {
    fn read(&self, addr: u64, len: usize) -> Result<Vec<u8>, MarshalError> {
        if len == 0 {
            return Ok(Vec::new());
        }
        let b = self.blocks.get(&addr).ok_or(MarshalError::Fault)?;
        b.get(..len).map(<[u8]>::to_vec).ok_or(MarshalError::Fault)
    }

    fn write(&mut self, addr: u64, data: &[u8]) -> Result<(), MarshalError> {
        let b = self.blocks.get_mut(&addr).ok_or(MarshalError::Fault)?;
        b.get_mut(..data.len())
            .ok_or(MarshalError::Fault)?
            .copy_from_slice(data);
        Ok(())
    }
}

fn le32(v: &[u32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

fn le64(v: u64) -> [u8; 8] {
    v.to_le_bytes()
}

#[test]
fn plain_structs_pass_through() {
    let mem = Mem::default();
    let mut arg = le32(&[1, 2, 3, 4]); // CTX: 16 bytes
    let wire = to_wire(0x42, &arg, &mem).unwrap();
    assert_eq!(wire, arg);
    let mut back = wire.clone();
    back[8] = 0x77;
    from_wire(0x42, &mut arg, &back, &mut Mem::default()).unwrap();
    assert_eq!(arg[8], 0x77);
}

#[test]
fn info_carries_the_answer_area() {
    let mut mem = Mem::default();
    mem.put(0x1000, &[0xEE; 16]);
    let mut arg = Vec::new();
    arg.extend(le64(0x1000)); // return_pointer
    arg.extend(le32(&[16, 0x16])); // return_size, query
    arg.extend([0u8; 16]);
    let wire = to_wire(0x45, &arg, &mem).unwrap();
    assert_eq!(wire.len(), 48);
    assert_eq!(&wire[..32], &arg[..]);
    // The user's bytes go along, so what the driver leaves stays as it was.
    assert_eq!(&wire[32..], &[0xEE; 16]);
    let mut back = wire.clone();
    back[32..36].copy_from_slice(&le32(&[0xABCD]));
    from_wire(0x45, &mut arg, &back, &mut mem).unwrap();
    assert_eq!(&mem.blocks[&0x1000][..4], &le32(&[0xABCD])[..]);
    assert_eq!(&mem.blocks[&0x1000][4..], &[0xEE; 12]);
}

#[test]
fn info_refusals() {
    let mem = Mem::default();
    let mut arg = Vec::new();
    arg.extend(le64(0x1000));
    arg.extend(le32(&[16, 0x16]));
    arg.extend([0u8; 16]);
    assert_eq!(to_wire(0x45, &arg, &mem), Err(MarshalError::Fault));
    arg[8..12].copy_from_slice(&le32(&[0x100_0001]));
    assert_eq!(to_wire(0x45, &arg, &mem), Err(MarshalError::TooBig));
    assert_eq!(to_wire(0x45, &arg[..31], &mem), Err(MarshalError::Invalid));
}

/// A CS as Mesa builds it: BO_HANDLES (list_in pointing at entries),
/// FENCE and IB chunks.
fn mesa_cs(mem: &mut Mem) -> Vec<u8> {
    // Entries: handle u32, priority u32.
    mem.put(0x5000, &le32(&[3, 0, 4, 0]));
    let mut list_in = le32(&[0, 0, 2, 8]);
    list_in.extend(le64(0x5000));
    mem.put(0x4000, &list_in);
    mem.put(0x4100, &le32(&[7, 0x40]));
    let ib = le32(&[0, 0, 0x10_0000, 0, 64, 0, 0, 0]);
    mem.put(0x4200, &ib);
    let mut c = Vec::new();
    for (i, (id, len, data)) in [
        (chunk::BO_HANDLES, 6u32, 0x4000u64),
        (chunk::FENCE, 2, 0x4100),
        (chunk::IB, 8, 0x4200),
    ]
    .into_iter()
    .enumerate()
    {
        let mut e = le32(&[id, len]);
        e.extend(le64(data));
        mem.put(0x3000 + 0x20 * i as u64, &e);
        c.extend(le64(0x3000 + 0x20 * i as u64));
    }
    mem.put(0x2000, &c);
    let mut arg = le32(&[1, 0, 3, 0]);
    arg.extend(le64(0x2000));
    arg
}

#[test]
fn cs_is_flattened_for_the_driver() {
    let mut mem = Mem::default();
    let arg = mesa_cs(&mut mem);
    let wire = to_wire(0x44, &arg, &mem).unwrap();
    let req = decode_cs(&wire).unwrap();
    assert_eq!(req.ctx_id, 1);
    assert_eq!(req.bo_handles, vec![3, 4]);
    assert_eq!(
        req.user_fence,
        Some(UserFence {
            handle: 7,
            offset: 0x40
        })
    );
    assert_eq!(req.ibs.len(), 1);
    assert_eq!(req.ibs[0].va_start, 0x10_0000);
    assert_eq!(req.ibs[0].ib_bytes, 64);
}

#[test]
fn cs_handle_comes_back() {
    let mut mem = Mem::default();
    let mut arg = mesa_cs(&mut mem);
    let mut wire = to_wire(0x44, &arg, &mem).unwrap();
    wire[..8].copy_from_slice(&le64(0x0001_2345_6789));
    from_wire(0x44, &mut arg, &wire, &mut mem).unwrap();
    assert_eq!(&arg[..8], &le64(0x0001_2345_6789));
    assert_eq!(&arg[8..12], &le32(&[3])[..]);
}

#[test]
fn cs_refusals() {
    let mut mem = Mem::default();
    let mut arg = mesa_cs(&mut mem);
    // A chunk pointer to nowhere.
    let mut bad = arg.clone();
    bad[16..24].copy_from_slice(&le64(0x9999));
    assert_eq!(to_wire(0x44, &bad, &mem), Err(MarshalError::Fault));
    // BO entries not a multiple of 4 bytes.
    let mut list_in = le32(&[0, 0, 1, 6]);
    list_in.extend(le64(0x5000));
    mem.put(0x4000, &list_in);
    assert_eq!(to_wire(0x44, &arg, &mem), Err(MarshalError::Invalid));
    // More than the wire may carry.
    let mut list_in = le32(&[0, 0, 0x100_0000, 8]);
    list_in.extend(le64(0x5000));
    mem.put(0x4000, &list_in);
    assert_eq!(to_wire(0x44, &arg, &mem), Err(MarshalError::TooBig));
    arg.truncate(20);
    assert_eq!(to_wire(0x44, &arg, &mem), Err(MarshalError::Invalid));
}

#[test]
fn gem_op_create_info_goes_to_the_pointer() {
    let mut mem = Mem::default();
    mem.put(0x6000, &[0u8; 32]);
    let mut arg = le32(&[5, 0]); // handle, GET_GEM_CREATE_INFO
    arg.extend(le64(0x6000));
    let wire = to_wire(0x50, &arg, &mem).unwrap();
    assert_eq!(wire.len(), 48);
    let mut back = wire.clone();
    back[16..24].copy_from_slice(&le64(0x10000));
    from_wire(0x50, &mut arg, &back, &mut mem).unwrap();
    assert_eq!(&mem.blocks[&0x6000][..8], &le64(0x10000));
    assert_eq!(&arg[8..16], &le64(0x6000)); // value stays the pointer
                                            // SET_PLACEMENT: 16 bytes as they are.
    let mut set = le32(&[5, 1]);
    set.extend(le64(4));
    assert_eq!(to_wire(0x50, &set, &mem).unwrap(), set);
}

#[test]
fn relibc_carries_this_very_file() {
    let here = include_str!("../src/marshal.rs");
    let patch = include_str!("../../../../../../core/relibc/redox-amdgpu-ioctl.patch");
    let added: String = patch
        .split("+++ b/src/header/sys_ioctl/redox/amdgpu_marshal.rs\n")
        .nth(1)
        .expect("the patch adds amdgpu_marshal.rs")
        .lines()
        .skip(1) // the hunk header
        .take_while(|l| l.starts_with('+'))
        .map(|l| format!("{}\n", &l[1..]))
        .collect();
    assert_eq!(added, here, "regenerate redox-amdgpu-ioctl.patch");
}

#[test]
fn syncobj_wait_carries_its_handles_and_answers_first_signaled() {
    let mut mem = Mem::default();
    mem.put(0x2000, &le32(&[7, 9, 11]));
    let mut arg = Vec::new();
    arg.extend(le64(0x2000)); // handles
    arg.extend(le64(u64::MAX >> 1)); // timeout_nsec
    arg.extend(le32(&[3, 1, 0, 0])); // count, flags (WAIT_ALL), first_signaled, pad
    arg.extend(le64(0)); // deadline_nsec
    let wire = to_wire(0xC3, &arg, &mem).unwrap();
    assert_eq!(wire.len(), 40 + 12);
    assert_eq!(&wire[..40], &arg[..]);
    assert_eq!(&wire[40..], &le32(&[7, 9, 11])[..]);
    let mut back = wire.clone();
    back[24..28].copy_from_slice(&le32(&[2]));
    from_wire(0xC3, &mut arg, &back, &mut mem).unwrap();
    assert_eq!(&arg[24..28], &le32(&[2])[..]);
    assert_eq!(arg.len(), 40);
}

#[test]
fn syncobj_reset_and_signal_carry_their_handles() {
    let mut mem = Mem::default();
    mem.put(0x3000, &le32(&[5, 6]));
    let mut arg = Vec::new();
    arg.extend(le64(0x3000));
    arg.extend(le32(&[2, 0]));
    for nr in [0xC4, 0xC5] {
        let wire = to_wire(nr, &arg, &mem).unwrap();
        assert_eq!(&wire[..16], &arg[..]);
        assert_eq!(&wire[16..], &le32(&[5, 6])[..]);
    }
    // No handles: no pointer is read.
    let mut none = Vec::new();
    none.extend(le64(0));
    none.extend(le32(&[0, 0]));
    assert_eq!(to_wire(0xC4, &none, &Mem::default()).unwrap(), none);
}

#[test]
fn syncobj_arrays_refuse_bad_shapes() {
    let mem = Mem::default();
    // Wrong struct sizes.
    assert_eq!(to_wire(0xC3, &[0; 32], &mem), Err(MarshalError::Invalid));
    assert_eq!(to_wire(0xC5, &[0; 24], &mem), Err(MarshalError::Invalid));
    // A pointer to nothing.
    let mut arg = Vec::new();
    arg.extend(le64(0x9000));
    arg.extend(le32(&[1, 0]));
    assert_eq!(to_wire(0xC4, &arg, &mem), Err(MarshalError::Fault));
    // More handles than a call carries.
    let mut big = Vec::new();
    big.extend(le64(0x9000));
    big.extend(le32(&[u32::MAX, 0]));
    assert_eq!(to_wire(0xC4, &big, &mem), Err(MarshalError::TooBig));
}
