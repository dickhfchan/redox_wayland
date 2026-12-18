/*
 * Copyright 2007-8 Advanced Micro Devices, Inc.
 * Copyright 2008 Red Hat Inc.
 *
 * Permission is hereby granted, free of charge, to any person obtaining a
 * copy of this software and associated documentation files (the "Software"),
 * to deal in the Software without restriction, including without limitation
 * the rights to use, copy, modify, merge, publish, distribute, sublicense,
 * and/or sell copies of the Software, and to permit persons to whom the
 * Software is furnished to do so, subject to the following conditions:
 *
 * The above copyright notice and this permission notice shall be included in
 * all copies or substantial portions of the Software.
 *
 * THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
 * IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
 * FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.  IN NO EVENT SHALL
 * THE COPYRIGHT HOLDER(S) OR AUTHOR(S) BE LIABLE FOR ANY CLAIM, DAMAGES OR
 * OTHER LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE,
 * ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR
 * OTHER DEALINGS IN THE SOFTWARE.
 */
//! GPIO_I2C_Info and GPIO_Pin_LUT.
//!
//! Ported from Linux amdgpu_atombios.c (MIT, notice above):
//! `amdgpu_atombios_gpio_i2c_num_entries`,
//! `amdgpu_atombios_get_bus_rec_for_i2c_gpio`,
//! `amdgpu_atombios_lookup_i2c_gpio`, `amdgpu_atombios_i2c_init`,
//! `amdgpu_atombios_lookup_gpio` and
//! `amdgpu_atombios_get_hpd_info_from_gpio` (with dce_v6_0's
//! DC_GPIO_HPD_A). Layouts from atombios.h. Shift counts >= 32 from the
//! VBIOS give a zero mask (undefined behaviour in C).
use alloc::vec::Vec;

use super::GPIO_PIN_LUT;
use crate::atom::{data, VbiosImage};
use crate::bytes::{slice, u16_at, u8_at};
use crate::display::regs::DC_GPIO_HPD_A;
use crate::ParseError;

/// sizeof(ATOM_GPIO_I2C_ASSIGMENT).
const I2C_ENTRY_LEN: usize = 27;
/// sizeof(ATOM_GPIO_PIN_ASSIGNMENT).
const PIN_ENTRY_LEN: usize = 4;
/// AMDGPU_MAX_I2C_BUS.
pub const MAX_I2C_BUS: usize = 16;
const HEADER_LEN: usize = 4;

/// `struct amdgpu_i2c_bus_rec`: the GPIO registers of a DDC / I2C line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)]
pub struct I2cBus {
    /// sucI2cId.ucAccess.
    pub i2c_id: u8,
    /// bfHW_Capable.
    pub hw_capable: bool,
    /// ucAccess == 0xA0: the MM I2C engine.
    pub mm_i2c: bool,
    pub mask_clk_reg: u32,
    pub en_clk_reg: u32,
    pub y_clk_reg: u32,
    pub a_clk_reg: u32,
    pub mask_data_reg: u32,
    pub en_data_reg: u32,
    pub y_data_reg: u32,
    pub a_data_reg: u32,
    pub mask_clk_mask: u32,
    pub en_clk_mask: u32,
    pub y_clk_mask: u32,
    pub a_clk_mask: u32,
    pub mask_data_mask: u32,
    pub en_data_mask: u32,
    pub y_data_mask: u32,
    pub a_data_mask: u32,
}

/// An ATOM_GPIO_PIN_ASSIGNMENT.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GpioPin {
    /// ucGPIO_ID.
    pub id: u8,
    /// usGpioPin_AIndex: the register.
    pub reg: u32,
    /// ucGpioPinBitShift.
    pub shift: u8,
    /// `1 << shift` (0 if the shift is out of range).
    pub mask: u32,
}

fn bit(shift: u8) -> u32 {
    1u32.checked_shl(u32::from(shift)).unwrap_or(0)
}

/// Decode one assignment; `None` if not valid (mask_clk_reg == 0).
fn bus_rec(e: &[u8]) -> Result<Option<I2cBus>, ParseError> {
    let reg = |i: usize| u16_at(e, 2 * i, "GPIO_I2C entry").map(u32::from);
    let sh = |i: usize| u8_at(e, 17 + i, "GPIO_I2C entry").map(bit);
    let id = u8_at(e, 16, "GPIO_I2C entry")?;
    let bus = I2cBus {
        i2c_id: id,
        hw_capable: id & 0x80 != 0,
        mm_i2c: id == 0xA0,
        mask_clk_reg: reg(0)?,
        en_clk_reg: reg(1)?,
        y_clk_reg: reg(2)?,
        a_clk_reg: reg(3)?,
        mask_data_reg: reg(4)?,
        en_data_reg: reg(5)?,
        y_data_reg: reg(6)?,
        a_data_reg: reg(7)?,
        mask_clk_mask: sh(0)?,
        en_clk_mask: sh(1)?,
        y_clk_mask: sh(2)?,
        a_clk_mask: sh(3)?,
        mask_data_mask: sh(4)?,
        en_data_mask: sh(5)?,
        y_data_mask: sh(6)?,
        a_data_mask: sh(7)?,
    };
    Ok((bus.mask_clk_reg != 0).then_some(bus))
}

/// The raw entries of GPIO_I2C_Info (at most [`MAX_I2C_BUS`]).
fn i2c_entries<'a>(vb: &VbiosImage<'a>) -> Result<Vec<&'a [u8]>, ParseError> {
    let Some(t) = vb.data_table(data::GPIO_I2C_INFO)? else {
        return Ok(Vec::new());
    };
    let n = (t.bytes.len().saturating_sub(HEADER_LEN) / I2C_ENTRY_LEN).min(MAX_I2C_BUS);
    (0..n)
        .map(|i| {
            slice(
                t.bytes,
                HEADER_LEN + i * I2C_ENTRY_LEN,
                I2C_ENTRY_LEN,
                "GPIO_I2C entry",
            )
        })
        .collect()
}

/// Every valid I2C bus (`amdgpu_atombios_i2c_init`).
pub fn i2c_buses(vb: &VbiosImage<'_>) -> Result<Vec<I2cBus>, ParseError> {
    let mut out = Vec::new();
    for e in i2c_entries(vb)? {
        out.extend(bus_rec(e)?);
    }
    Ok(out)
}

/// The bus whose ucAccess is `id` (`amdgpu_atombios_lookup_i2c_gpio`);
/// `None` if absent or not valid.
pub fn lookup_i2c(vb: &VbiosImage<'_>, id: u8) -> Result<Option<I2cBus>, ParseError> {
    for e in i2c_entries(vb)? {
        if u8_at(e, 16, "GPIO_I2C entry")? == id {
            return bus_rec(e);
        }
    }
    Ok(None)
}

/// GPIO `id` from GPIO_Pin_LUT (`amdgpu_atombios_lookup_gpio`).
pub fn lookup_gpio(vb: &VbiosImage<'_>, id: u8) -> Result<Option<GpioPin>, ParseError> {
    let Some(t) = vb.data_table(GPIO_PIN_LUT)? else {
        return Ok(None);
    };
    let n = t.bytes.len().saturating_sub(HEADER_LEN) / PIN_ENTRY_LEN;
    for i in 0..n {
        let e = slice(
            t.bytes,
            HEADER_LEN + i * PIN_ENTRY_LEN,
            PIN_ENTRY_LEN,
            "GPIO pin",
        )?;
        if u8_at(e, 3, "GPIO pin")? == id {
            let shift = u8_at(e, 2, "GPIO pin")?;
            let reg = u32::from(u16_at(e, 0, "GPIO pin")?);
            return Ok(Some(GpioPin {
                id,
                reg,
                shift,
                mask: bit(shift),
            }));
        }
    }
    Ok(None)
}

/// The HPD pin (0-based) a GPIO is, if it is one of DC_GPIO_HPD_A's
/// bits (`amdgpu_atombios_get_hpd_info_from_gpio`).
pub fn hpd_from_gpio(pin: &GpioPin) -> Option<u8> {
    if pin.reg != DC_GPIO_HPD_A {
        return None;
    }
    match pin.mask {
        0x0000_0001 => Some(0),
        0x0000_0100 => Some(1),
        0x0001_0000 => Some(2),
        0x0100_0000 => Some(3),
        0x0400_0000 => Some(4),
        0x1000_0000 => Some(5),
        _ => None,
    }
}
