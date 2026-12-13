//! ATOM interpreter robustness: run it over many pseudo-random bytecode
//! images (seeded, reproducible) and require it to finish with Ok or Err,
//! never panic or hang (M0c). Run with `--release` and
//! `ATOM_FUZZ_ITERS=<n>` for a longer soak.
#![allow(clippy::indexing_slicing)]
mod common;

use amdgpu_logic::atom::{data, Interpreter, VbiosImage};
use common::asm::Image;
use common::host::FakeHost;
use common::{MASTER_CMD_OFFSET, MASTER_DATA_OFFSET};

/// xorshift64*: tiny, deterministic, good enough to spray bytes.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn byte(&mut self) -> u8 {
        self.next() as u8
    }

    /// Mostly valid opcodes (1..127), sometimes anything.
    fn opcode_biased(&mut self) -> u8 {
        if self.below(4) == 0 {
            self.byte()
        } else {
            1 + self.below(126) as u8
        }
    }
}

fn random_code(rng: &mut Rng) -> Vec<u8> {
    let len = 1 + rng.below(400);
    (0..len)
        .map(|i| {
            if i % 3 == 0 {
                rng.opcode_biased()
            } else {
                rng.byte()
            }
        })
        .collect()
}

/// A valid image header with random tables, random IIO methods and some
/// random corruption anywhere after the ROM header.
fn random_image(rng: &mut Rng) -> (Image, Vec<usize>) {
    let mut img = Image::new();
    let mut tables = Vec::new();
    for _ in 0..1 + rng.below(4) {
        let index = rng.below(81);
        let code = random_code(rng);
        img.command_table(index, rng.byte(), rng.byte(), &code);
        tables.push(index);
    }
    let iio: Vec<u8> = (0..rng.below(64)).map(|_| rng.below(11) as u8).collect();
    img.data_table(data::INDIRECT_IO_ACCESS, 1, 1, &iio);
    for _ in 0..rng.below(32) {
        let at = MASTER_CMD_OFFSET + rng.below(img.bytes.len() - MASTER_CMD_OFFSET);
        img.bytes[at] = rng.byte();
    }
    if rng.below(8) == 0 {
        // Occasionally point the master data table somewhere odd.
        let at = MASTER_DATA_OFFSET + 4 + 2 * rng.below(35);
        let v = rng.next() as u16;
        img.bytes[at..at + 2].copy_from_slice(&v.to_le_bytes());
    }
    if rng.below(4) == 0 {
        let keep = MASTER_DATA_OFFSET + rng.below(img.bytes.len() - MASTER_DATA_OFFSET);
        img.bytes.truncate(keep);
    }
    (img, tables)
}

fn iterations() -> usize {
    std::env::var("ATOM_FUZZ_ITERS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(3000)
}

#[test]
fn random_bytecode_never_panics_or_hangs() {
    let mut rng = Rng(0x5EED_A70B_1057_C0DE);
    let (mut ok, mut err) = (0usize, 0usize);
    for _ in 0..iterations() {
        let (img, tables) = random_image(&mut rng);
        let Ok(vb) = VbiosImage::parse(&img.bytes) else {
            continue;
        };
        let mut vm = Interpreter::new(vb);
        vm.set_instruction_budget(20_000);
        let mut host = FakeHost::new();
        for _ in 0..4 {
            let mut ps = vec![rng.next() as u32; rng.below(20)];
            // Mostly the tables just written, sometimes any index.
            let index = match rng.below(4) {
                0 => rng.below(90),
                _ => tables[rng.below(tables.len())],
            };
            match vm.execute_table(&mut host, index, &mut ps) {
                Ok(()) => ok += 1,
                Err(_) => err += 1,
            }
        }
        let _ = vm.asic_init(&mut host);
    }
    println!("fuzz: {ok} ok, {err} err");
    assert!(ok > 0 && err > 0, "fuzz should exercise both outcomes");
}

#[test]
fn fully_random_buffers_are_rejected_or_run_safely() {
    let mut rng = Rng(42);
    for _ in 0..iterations() {
        let mut bytes: Vec<u8> = (0..rng.below(0x2000)).map(|_| rng.byte()).collect();
        if bytes.len() > 0x60 && rng.below(2) == 0 {
            // Make it parse often enough to reach the interpreter.
            bytes[0] = 0x55;
            bytes[1] = 0xAA;
            let hdr = 0x50 + rng.below(bytes.len() - 0x58);
            bytes[0x48..0x4A].copy_from_slice(&(hdr as u16).to_le_bytes());
            bytes[hdr + 4..hdr + 8].copy_from_slice(b"ATOM");
        }
        let Ok(vb) = VbiosImage::parse(&bytes) else {
            continue;
        };
        let mut vm = Interpreter::new(vb);
        vm.set_instruction_budget(20_000);
        let _ = vm.execute_table(&mut FakeHost::new(), rng.below(81), &mut [0; 16]);
    }
}
