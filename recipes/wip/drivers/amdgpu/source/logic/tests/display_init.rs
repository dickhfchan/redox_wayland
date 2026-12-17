//! The display hardware init M1a runs before its first AUX transaction
//! (`dce_v6_0_hw_init` pieces): order, arguments and failures.
#![allow(clippy::indexing_slicing)]
use std::collections::HashMap;

use amdgpu_logic::display::atom_args::cmd;
use amdgpu_logic::display::dp::aux::{AuxChannel, AuxError, AuxMsg, AuxReply};
use amdgpu_logic::display::modeset::init::{
    set_display_clock, transmitter_init, vga_render_off, InitOutput,
};
use amdgpu_logic::display::modeset::{DisplayHw, ModesetError};
use amdgpu_logic::display::regs::VGA_RENDER_CONTROL;

#[derive(Default)]
struct Hw {
    revs: HashMap<usize, u8>,
    regs: HashMap<u32, u32>,
    tables: Vec<(usize, Vec<u8>)>,
    fail: bool,
}

impl AuxChannel for Hw {
    fn transfer(&mut self, _: &AuxMsg, _: &[u8], _: &mut [u8]) -> Result<AuxReply, AuxError> {
        panic!("init must not use AUX");
    }
    fn delay_us(&mut self, _: u32) {}
}

impl DisplayHw for Hw {
    fn table_rev(&mut self, index: usize) -> Option<(u8, u8)> {
        self.revs.get(&index).map(|&c| (1, c))
    }
    fn run_table(&mut self, index: usize, args: &[u8]) -> Result<Vec<u8>, ModesetError> {
        self.tables.push((index, args.to_vec()));
        if self.fail {
            return Err(ModesetError::Table("fake"));
        }
        Ok(args.to_vec())
    }
    fn rreg(&mut self, reg: u32) -> u32 {
        self.regs.get(&reg).copied().unwrap_or(0)
    }
    fn wreg(&mut self, reg: u32, value: u32) {
        self.regs.insert(reg, value);
    }
}

/// The Mac Pro's path 3, the one with the monitor: UNIPHY2 link B, HPD 4.
const PATH3: InitOutput = InitOutput {
    encoder_object_id: 0x2221,
    connector_object_id: 19,
    hpd: Some(3),
    dp_extclk: false,
};

#[test]
fn vga_renderer_is_switched_off() {
    let mut hw = Hw::default();
    hw.regs.insert(VGA_RENDER_CONTROL, 0x0003_0005);
    vga_render_off(&mut hw);
    assert_eq!(hw.regs[&VGA_RENDER_CONTROL], 0x0000_0005);
}

#[test]
fn transmitter_init_has_no_link_yet() {
    let mut hw = Hw::default();
    hw.revs.insert(cmd::UNIPHY_TRANSMITTER_CONTROL, 5);
    transmitter_init(&mut hw, &PATH3).unwrap();
    // v1.5: symbol clock 0, PHY 5, INIT (7), 0 lanes, DP connector, DP mode,
    // coherent | HPD 4 << 4, DIG 5, lane set 0 (Linux has no link at hw_init)
    assert_eq!(
        hw.tables,
        [(
            cmd::UNIPHY_TRANSMITTER_CONTROL,
            vec![0, 0, 5, 7, 0, 19, 0, 0x42, 1 << 5, 0, 0, 0]
        )]
    );
}

#[test]
fn display_clock_goes_through_set_pixel_clock() {
    let mut hw = Hw::default();
    hw.revs.insert(cmd::SET_PIXEL_CLOCK, 6);
    set_display_clock(&mut hw, 60_000).unwrap();
    let (index, args) = &hw.tables[0];
    assert_eq!(*index, cmd::SET_PIXEL_CLOCK);
    assert_eq!(args[..4], 60_000u32.to_le_bytes());
}

#[test]
fn init_failures_are_reported() {
    let mut hw = Hw::default();
    assert!(matches!(
        transmitter_init(&mut hw, &PATH3),
        Err(ModesetError::MissingTable(_))
    ));
    assert!(matches!(
        set_display_clock(&mut hw, 60_000),
        Err(ModesetError::MissingTable(_))
    ));
    hw.revs.insert(cmd::UNIPHY_TRANSMITTER_CONTROL, 5);
    let vga = InitOutput {
        encoder_object_id: 0x2115,
        ..PATH3
    };
    assert!(matches!(
        transmitter_init(&mut hw, &vga),
        Err(ModesetError::BadOutput(_))
    ));
    assert!(hw.tables.is_empty());
    hw.fail = true;
    assert_eq!(
        transmitter_init(&mut hw, &PATH3),
        Err(ModesetError::Table("transmitter INIT"))
    );
}
