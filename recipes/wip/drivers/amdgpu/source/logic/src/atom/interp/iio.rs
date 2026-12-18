//! Indirect IO ("IIO") methods: tiny register-access programs stored in the
//! IndirectIOAccess data table, run when a table selects an ATI port other
//! than 0 (atom.c `atom_index_iio`, `atom_iio_execute`).
//! Copyright 2008 Advanced Micro Devices, Inc.; MIT, see `mod.rs`.
use super::AtomHost;

/// atom.h ATOM_IIO_* opcodes.
mod op {
    pub const NOP: u8 = 0;
    pub const START: u8 = 1;
    pub const READ: u8 = 2;
    pub const WRITE: u8 = 3;
    pub const CLEAR: u8 = 4;
    pub const SET: u8 = 5;
    pub const MOVE_INDEX: u8 = 6;
    pub const MOVE_ATTR: u8 = 7;
    pub const MOVE_DATA: u8 = 8;
    pub const END: u8 = 9;
}

/// atom.c atom_iio_len: encoded length of each IIO opcode.
const LEN: [usize; 10] = [1, 2, 3, 3, 3, 3, 4, 4, 4, 3];
/// atom.h ATOM_DATA_IIO_PTR: master data table entry of IndirectIOAccess.
const DATA_IIO_PTR: usize = 0x32;

fn byte(bios: &[u8], at: usize) -> Option<u8> {
    bios.get(at).copied()
}

fn word(bios: &[u8], at: usize) -> Option<u16> {
    Some(u16::from(byte(bios, at)?) | u16::from(byte(bios, at.checked_add(1)?)?) << 8)
}

/// Index the well-formed IIO methods: start offset by method number (0 = none).
pub(super) fn index_methods(bios: &[u8], data_table: usize) -> [usize; 256] {
    let mut methods = [0; 256];
    let Some(table) = data_table
        .checked_add(DATA_IIO_PTR)
        .and_then(|at| word(bios, at))
    else {
        return methods;
    };
    let mut base = usize::from(table) + 4;
    while base + 1 < bios.len() && byte(bios, base) == Some(op::START) {
        let index = byte(bios, base + 1).map_or(0, usize::from);
        let start = base + 2;
        base += 2;
        while let Some(code) = byte(bios, base).filter(|&c| c != op::END) {
            // An unknown opcode has no known length: stop indexing (atom.c).
            let Some(len) = LEN.get(usize::from(code)) else {
                return methods;
            };
            base += len;
        }
        if base >= bios.len() {
            return methods;
        }
        if let Some(slot) = methods.get_mut(index) {
            *slot = start;
        }
        base += 3;
    }
    methods
}

/// A mask of the low `bits` bits (atom.c `0xFFFFFFFF >> (32 - bits)`).
fn low_bits(bits: u8) -> u32 {
    match bits {
        0 => 0,
        1..=31 => u32::MAX >> (32 - u32::from(bits)),
        _ => u32::MAX,
    }
}

fn shl(v: u32, by: u8) -> u32 {
    v.checked_shl(u32::from(by)).unwrap_or(0)
}

fn shr(v: u32, by: u8) -> u32 {
    v.checked_shr(u32::from(by)).unwrap_or(0)
}

/// `temp[dst_shift +: bits] = src[src_shift +: bits]`.
fn move_field(temp: u32, src: u32, bits: u8, src_shift: u8, dst_shift: u8) -> u32 {
    let m = low_bits(bits);
    (temp & !shl(m, dst_shift)) | shl(shr(src, src_shift) & m, dst_shift)
}

/// Run the method at `base` for register `index` (and `data` for writes);
/// returns the value read. Every step advances, so it always terminates.
pub(super) fn execute<H: AtomHost>(
    bios: &[u8],
    host: &mut H,
    mut base: usize,
    (index, data, io_attr): (u32, u32, u16),
) -> u32 {
    let mut temp = super::operand::GARBAGE;
    while base + 3 < bios.len() {
        let at = |o: usize| byte(bios, base + o).unwrap_or(0);
        let reg = u32::from(word(bios, base + 1).unwrap_or(0));
        match at(0) {
            op::NOP => base += 1,
            op::READ => {
                temp = host.reg_read(reg);
                base += 3;
            }
            op::WRITE => {
                host.reg_write(reg, temp);
                base += 3;
            }
            op::CLEAR => {
                temp &= !shl(low_bits(at(1)), at(2));
                base += 3;
            }
            op::SET => {
                temp |= shl(low_bits(at(1)), at(2));
                base += 3;
            }
            code @ (op::MOVE_INDEX | op::MOVE_DATA | op::MOVE_ATTR) => {
                let src = match code {
                    op::MOVE_INDEX => index,
                    op::MOVE_DATA => data,
                    _ => u32::from(io_attr),
                };
                temp = move_field(temp, src, at(1), at(2), at(3));
                base += 4;
            }
            op::END => return temp,
            _ => return 0,
        }
    }
    0
}
