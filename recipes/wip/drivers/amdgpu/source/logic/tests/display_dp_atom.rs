//! The ATOM AUX channel (M1a) through the interpreter: hand-assembled
//! ProcessAuxChannelTransaction / DPEncoderService stand-ins check that
//! the request lands in scratch byte 4, the reply is taken from byte 20,
//! and the parameter block carries channel, HPD, status and length.
#![allow(clippy::indexing_slicing)]
mod common;

use amdgpu_logic::atom::{Interpreter, VbiosImage};
use amdgpu_logic::display::atom_args::cmd;
use amdgpu_logic::display::dp::atom_aux::{aux_regs, status_names, AtomAux, MAX_FAILURES};
use amdgpu_logic::display::dp::aux::{request, AuxChannel, AuxError, AuxMsg};
use amdgpu_logic::display::dp::xfer::dpcd_readb;
use common::asm::{op, Align, Asm, Image, Opd};
use common::host::{Access, FakeHost};

const CHANNEL_REG: u16 = 0x100;
const HPD_REG: u16 = 0x101;

/// A table that records channel and HPD, echoes scratch dwords 1-2 into
/// the reply area (dwords 5-6) and answers `status` with `len` bytes.
fn echo_table(status: u8, len: u8) -> Vec<u8> {
    Asm::new()
        .op2(
            op::MOVE,
            Opd::Reg(CHANNEL_REG),
            Align::Byte0,
            Opd::Ps(1),
            Align::Byte0,
        )
        .op2(
            op::MOVE,
            Opd::Reg(HPD_REG),
            Align::Byte0,
            Opd::Ps(1),
            Align::Byte24,
        )
        .mov(Opd::Fb(5), Opd::Fb(1))
        .mov(Opd::Fb(6), Opd::Fb(2))
        .op2(
            op::MOVE,
            Opd::Ps(1),
            Align::Byte8,
            Opd::Imm(u32::from(status)),
            Align::Byte0,
        )
        .op2(
            op::MOVE,
            Opd::Ps(1),
            Align::Byte16,
            Opd::Imm(u32::from(len)),
            Align::Byte0,
        )
        .eot()
        .finish()
}

fn image(aux: Option<Vec<u8>>, sink_type: Option<u8>) -> Image {
    let mut img = Image::new();
    if let Some(code) = aux {
        img.command_table(cmd::PROCESS_AUX_CHANNEL_TRANSACTION, 0, 8, &code);
    }
    if let Some(t) = sink_type {
        let code = Asm::new()
            .op2(
                op::MOVE,
                Opd::Reg(CHANNEL_REG),
                Align::Byte0,
                Opd::Ps(0),
                Align::Byte16,
            )
            .op2(
                op::MOVE,
                Opd::Ps(1),
                Align::Byte0,
                Opd::Imm(u32::from(t)),
                Align::Byte0,
            )
            .eot()
            .finish();
        img.command_table(cmd::DP_ENCODER_SERVICE, 0, 8, &code);
    }
    img
}

fn native(request: u8, address: u32, size: usize) -> AuxMsg {
    AuxMsg {
        request,
        address,
        size,
    }
}

#[test]
fn request_and_reply_go_through_scratch() {
    let img = image(Some(echo_table(0x00, 8)), None);
    let vb = VbiosImage::parse(&img.bytes).unwrap();
    let mut vm = Interpreter::new(vb);
    let mut host = FakeHost::new();
    let mut aux = AtomAux::new(&mut vm, &mut host, 0x93, 2);

    let w = native(request::NATIVE_WRITE, 0x103, 4);
    let r = aux.transfer(&w, &[1, 2, 3, 4], &mut []).unwrap();
    assert_eq!((r.reply, r.len), (0, 4));

    // the read's 4-byte header overwrites dword 1 only; dword 2 keeps the
    // write's payload, and the echo returns both
    let mut buf = [0u8; 8];
    let r = aux
        .transfer(&native(request::NATIVE_READ, 0x202, 8), &[], &mut buf)
        .unwrap();
    assert_eq!((r.reply, r.len), (0, 8));
    assert_eq!(buf, [0x02, 0x02, 0x90, 0x47, 1, 2, 3, 4]);

    // the reply is cut to the size asked for
    let mut two = [0u8; 2];
    let r = aux
        .transfer(&native(request::NATIVE_READ, 0, 2), &[], &mut two)
        .unwrap();
    assert_eq!(r.len, 2);
    assert_eq!(two, [0x00, 0x00]);

    assert_eq!(vm.scratch()[1], 0x4190_0000);
    assert_eq!(host.reg(u32::from(CHANNEL_REG)), 0x93);
    assert_eq!(host.reg(u32::from(HPD_REG)), 2);
}

#[test]
fn reply_nibble_and_xfer_helpers() {
    // ack byte 0x20: native DEFER every time, so dpcd_readb gives up
    let img = image(Some(echo_table(0x20, 1)), None);
    let vb = VbiosImage::parse(&img.bytes).unwrap();
    let mut vm = Interpreter::new(vb);
    let mut host = FakeHost::new();
    let mut aux = AtomAux::new(&mut vm, &mut host, 0x90, 0);
    assert_eq!(dpcd_readb(&mut aux, 0), Err(AuxError::Retries));
    // delays reach the host between retries
    assert!(host.log.contains(&Access::Delay(500)));
}

#[test]
fn table_status_errors() {
    for (status, err) in [
        (1, AuxError::Timeout),
        (2, AuxError::Flags),
        (3, AuxError::Hardware),
    ] {
        let img = image(Some(echo_table(status, 0)), None);
        let vb = VbiosImage::parse(&img.bytes).unwrap();
        let mut vm = Interpreter::new(vb);
        let mut host = FakeHost::new();
        let mut aux = AtomAux::new(&mut vm, &mut host, 0x90, 0);
        let mut b = [0u8; 1];
        let got = aux.transfer(&native(request::NATIVE_READ, 0, 1), &[], &mut b);
        assert_eq!(got, Err(err));
    }
}

#[test]
fn missing_tables_and_bad_requests() {
    let img = image(None, None);
    let vb = VbiosImage::parse(&img.bytes).unwrap();
    let mut vm = Interpreter::new(vb);
    let mut host = FakeHost::new();
    let mut aux = AtomAux::new(&mut vm, &mut host, 0x90, 0);
    let mut b = [0u8; 1];
    assert_eq!(
        aux.transfer(&native(request::NATIVE_READ, 0, 1), &[], &mut b),
        Err(AuxError::Channel)
    );
    assert_eq!(
        aux.transfer(&native(request::NATIVE_READ, 0, 17), &[], &mut b),
        Err(AuxError::BadRequest)
    );
    assert_eq!(aux.sink_type(), Err(AuxError::Channel));
}

#[test]
fn sink_type_from_dp_encoder_service() {
    let img = image(None, Some(19));
    let vb = VbiosImage::parse(&img.bytes).unwrap();
    let mut vm = Interpreter::new(vb);
    let mut host = FakeHost::new();
    let mut aux = AtomAux::new(&mut vm, &mut host, 0x95, 1);
    assert_eq!(aux.sink_type(), Ok(19));
    aux.delay_us(7);
    // GET_SINK_TYPE passes the AUX channel in ucConfig (byte 2)
    assert_eq!(host.reg(u32::from(CHANNEL_REG)), 0x95);
    assert!(host.log.contains(&Access::Delay(7)));
}

#[test]
fn aux_registers_follow_the_channel() {
    // Blocks as the Mac Pro's VBIOS table addresses them.
    let r = aux_regs(0x91).unwrap();
    assert_eq!(
        (r.pad, r.control, r.sw_control, r.sw_status),
        (0x1950, 0x1894, 0x1895, 0x1898)
    );
    let control = |ch| aux_regs(ch).map(|r| r.control);
    assert_eq!(control(0x93), Some(0x18C0));
    assert_eq!(control(0x95), Some(0x18E8));
    assert_eq!(aux_regs(0x95).unwrap().pad, 0x1960);
    assert_eq!(aux_regs(0x96), None);
}

#[test]
fn distinct_failures_keep_the_raw_registers() {
    let img = image(Some(echo_table(2, 0)), None);
    let vb = VbiosImage::parse(&img.bytes).unwrap();
    let mut vm = Interpreter::new(vb);
    let mut host = FakeHost::new()
        .with_reg(0x1894, 0x0030_0101)
        .with_reg(0x1895, 0x0004_0000)
        .with_reg(0x1950, 0x0001_0000);
    host.script
        .insert(0x1898, [0x201, 0x201, 0x81].into_iter().collect());
    let mut aux = AtomAux::new(&mut vm, &mut host, 0x91, 3);
    let mut b = [0u8; 1];
    for _ in 0..3 {
        let m = native(request::NATIVE_READ, 0, 1);
        assert_eq!(aux.transfer(&m, &[], &mut b), Err(AuxError::Flags));
    }
    let f = aux.failures();
    assert_eq!(f.len(), 2);
    assert_eq!((f[0].sw_status, f[0].count), (0x201, 2));
    assert_eq!((f[1].sw_status, f[1].count), (0x81, 1));
    assert_eq!(
        (f[0].error, f[0].control, f[0].sw_control, f[0].pad),
        (AuxError::Flags, 0x0030_0101, 0x0004_0000, 0x0001_0000)
    );
    assert_eq!(status_names(0x201), ["DONE", "HPD_DISCON"]);
    assert_eq!(status_names(0x81), ["DONE", "RX_TIMEOUT"]);
}

#[test]
fn failure_records_are_bounded() {
    let img = image(Some(echo_table(2, 0)), None);
    let vb = VbiosImage::parse(&img.bytes).unwrap();
    let mut vm = Interpreter::new(vb);
    let mut host = FakeHost::new();
    host.script.insert(0x1898, (1..100).collect());
    let mut aux = AtomAux::new(&mut vm, &mut host, 0x91, 3);
    for _ in 0..50 {
        let m = native(request::NATIVE_READ, 0, 1);
        let _ = aux.transfer(&m, &[], &mut [0u8]);
    }
    assert_eq!(aux.failures().len(), MAX_FAILURES);
}
