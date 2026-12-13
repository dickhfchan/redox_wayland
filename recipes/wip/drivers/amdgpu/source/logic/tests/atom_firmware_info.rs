//! FirmwareInfo, ASIC_Init parameters, VBIOS scratch sizing and
//! `Interpreter::asic_init` (M0b/M0c).
#![allow(clippy::indexing_slicing)]
mod common;

use amdgpu_logic::atom::{
    command, data, AsicInitParams, ExecError, FirmwareInfo, FirmwareVramUsage, Interpreter,
    VbiosImage, DEFAULT_SCRATCH_BYTES, MAX_SCRATCH_BYTES,
};
use amdgpu_logic::ParseError;
use common::asm::{Asm, Image, Opd};
use common::host::FakeHost;
use common::{put_u16, put_u32, vbios, MASTER_DATA_OFFSET};

/// FirmwareInfo body (after the 4-byte header), v1.4-style, 96 bytes.
fn fw_body(sclk: u32, mclk: u32) -> Vec<u8> {
    let mut b = vec![0u8; 96];
    // offsets below are table offsets minus the 4-byte header
    put_u32(&mut b, 0, 0x0F01_0203); // ulFirmwareRevision @4
    put_u32(&mut b, 4, sclk); // ulDefaultEngineClock @8
    put_u32(&mut b, 8, mclk); // ulDefaultMemoryClock @12
    put_u32(&mut b, 28, 120_000); // ulMaxPixelClockPLL_Output @32
    put_u16(&mut b, 70, 2_000); // usMinPixelClockPLL_Input @74
    put_u16(&mut b, 72, 5_000); // usMaxPixelClockPLL_Input @76
    put_u16(&mut b, 76, 0x0004); // usFirmwareCapability @80
    put_u16(&mut b, 78, 2_700); // usReferenceClock @82 (27 MHz)
    b
}

fn image_with_fw(sclk: u32, mclk: u32) -> Image {
    let mut img = Image::new();
    img.data_table(data::FIRMWARE_INFO, 1, 4, &fw_body(sclk, mclk));
    img
}

#[test]
fn parses_firmware_info_fields() {
    let img = image_with_fw(30_000, 120_000);
    let info = VbiosImage::parse(&img.bytes)
        .unwrap()
        .firmware_info()
        .unwrap()
        .expect("present");
    assert_eq!(
        info,
        FirmwareInfo {
            format_revision: 1,
            content_revision: 4,
            firmware_revision: 0x0F01_0203,
            default_engine_clock: 30_000,
            default_memory_clock: 120_000,
            max_pixel_clock_pll_output: 120_000,
            min_pixel_clock_pll_input: 2_000,
            max_pixel_clock_pll_input: 5_000,
            firmware_capability: 4,
            reference_clock: 2_700,
        }
    );
}

#[test]
fn short_firmware_info_is_rejected() {
    // The base fixture's FirmwareInfo is only 0x40 bytes long.
    let bytes = vbios();
    let err = VbiosImage::parse(&bytes)
        .unwrap()
        .firmware_info()
        .unwrap_err();
    assert_eq!(
        err,
        ParseError::TooShort {
            need: 84,
            have: 0x40
        }
    );
}

#[test]
fn absent_firmware_info_is_none() {
    let mut bytes = vbios();
    put_u16(
        &mut bytes,
        MASTER_DATA_OFFSET + 4 + 2 * data::FIRMWARE_INFO,
        0,
    );
    assert_eq!(VbiosImage::parse(&bytes).unwrap().firmware_info(), Ok(None));
}

#[test]
fn asic_init_parameters_need_both_clocks() {
    let mut info = FirmwareInfo::parse(
        &VbiosImage::parse(&image_with_fw(30_000, 120_000).bytes)
            .unwrap()
            .data_table(data::FIRMWARE_INFO)
            .unwrap()
            .unwrap(),
    )
    .unwrap();
    let p = AsicInitParams::from_firmware_info(&info).unwrap();
    let ps = p.parameter_space();
    assert_eq!(ps.len(), 16);
    assert_eq!(&ps[..3], &[30_000, 120_000, 0]);
    info.default_memory_clock = 0;
    assert_eq!(AsicInitParams::from_firmware_info(&info), None);
}

#[test]
fn scratch_size_follows_vram_usage_by_firmware() {
    let usage = |start_address, size_kb| {
        Some(FirmwareVramUsage {
            start_address,
            size_kb,
        })
    };
    assert_eq!(
        FirmwareVramUsage::scratch_bytes(None),
        DEFAULT_SCRATCH_BYTES
    );
    assert_eq!(
        FirmwareVramUsage::scratch_bytes(usage(0x1000, 64)),
        64 * 1024
    );
    assert_eq!(
        FirmwareVramUsage::scratch_bytes(usage(0x1000, 0)),
        DEFAULT_SCRATCH_BYTES
    );
    let sriov = 2 << 30;
    assert_eq!(
        FirmwareVramUsage::scratch_bytes(usage(sriov, 64)),
        DEFAULT_SCRATCH_BYTES
    );
    assert_eq!(
        FirmwareVramUsage::scratch_bytes(usage(0, u16::MAX)),
        MAX_SCRATCH_BYTES
    );
}

#[test]
fn interpreter_sizes_scratch_from_the_vbios() {
    let mut img = Image::new();
    let mut body = vec![0u8; 8];
    put_u32(&mut body, 0, 0x00FF_0000);
    put_u16(&mut body, 4, 1); // 1 KiB
    img.data_table(data::VRAM_USAGE_BY_FIRMWARE, 1, 1, &body);
    let vb = VbiosImage::parse(&img.bytes).unwrap();
    assert_eq!(
        vb.firmware_vram_usage().unwrap(),
        Some(FirmwareVramUsage {
            start_address: 0x00FF_0000,
            size_kb: 1
        })
    );
    assert_eq!(Interpreter::new(vb).scratch().len(), 256);
    let plain = Image::new();
    let vb = VbiosImage::parse(&plain.bytes).unwrap();
    assert_eq!(
        Interpreter::new(vb).scratch().len(),
        DEFAULT_SCRATCH_BYTES / 4
    );
}

fn asic_init_code() -> Vec<u8> {
    Asm::new()
        .mov(Opd::Reg(0x100), Opd::Ps(0))
        .mov(Opd::Reg(0x101), Opd::Ps(1))
        .eot()
        .finish()
}

#[test]
fn asic_init_runs_table_zero_with_boot_clocks() {
    let mut img = image_with_fw(30_000, 120_000);
    img.command_table(command::ASIC_INIT, 0, 8, &asic_init_code());
    let vb = VbiosImage::parse(&img.bytes).unwrap();
    let mut host = FakeHost::new();
    Interpreter::new(vb).asic_init(&mut host).unwrap();
    assert_eq!(host.reg_writes(), vec![(0x100, 30_000), (0x101, 120_000)]);
}

#[test]
fn asic_init_refuses_without_clocks_or_table() {
    let mut img = image_with_fw(0, 120_000);
    img.command_table(command::ASIC_INIT, 0, 8, &asic_init_code());
    let vb = VbiosImage::parse(&img.bytes).unwrap();
    let mut host = FakeHost::new();
    assert_eq!(
        Interpreter::new(vb).asic_init(&mut host),
        Err(ExecError::NoBootClocks)
    );
    assert!(host.log.is_empty());

    let mut img = image_with_fw(1, 1);
    put_u16(&mut img.bytes, common::MASTER_CMD_OFFSET + 4, 0);
    let vb = VbiosImage::parse(&img.bytes).unwrap();
    assert_eq!(
        Interpreter::new(vb).asic_init(&mut host),
        Err(ExecError::MissingTable { index: 0 })
    );

    let mut bytes = vbios();
    put_u16(
        &mut bytes,
        MASTER_DATA_OFFSET + 4 + 2 * data::FIRMWARE_INFO,
        0,
    );
    let vb = VbiosImage::parse(&bytes).unwrap();
    assert_eq!(
        Interpreter::new(vb).asic_init(&mut host),
        Err(ExecError::NoFirmwareInfo)
    );
}
