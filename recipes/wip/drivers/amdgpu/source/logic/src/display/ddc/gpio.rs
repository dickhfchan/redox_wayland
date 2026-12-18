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
//! A DDC line's GPIO pins as [`I2cLines`].
//!
//! Ported from amdgpu_i2c.c (MIT, notice above): `amdgpu_i2c_pre_xfer`,
//! `_post_xfer`, `_get_clock`, `_get_data`, `_set_clock`, `_set_data`.
//! The output value of both pins is 0, so enabling a pin's output pulls
//! its line low and disabling it lets the pull-up raise it.
use super::I2cLines;
use crate::display::vbios::I2cBus;
use crate::step::RegIo;

/// DC_GPIO_DDCn_MASK: the pad carries AUX instead of DDC.
const AUX_PAD_MODE: u32 = 1 << 16;

/// The pins of `bus`, taken for software use until dropped.
pub struct GpioLines<'r, R: RegIo> {
    io: &'r mut R,
    bus: I2cBus,
}

impl<'r, R: RegIo> GpioLines<'r, R> {
    /// `amdgpu_i2c_pre_xfer`: pad to DDC mode, output values 0, both pins
    /// inputs, then masked for software.
    pub fn acquire(io: &'r mut R, bus: &I2cBus) -> Self {
        let b = *bus;
        if b.hw_capable {
            let v = io.rreg(b.mask_clk_reg) & !AUX_PAD_MODE;
            io.wreg(b.mask_clk_reg, v);
        }
        let mut lines = Self { io, bus: b };
        lines.update(b.a_clk_reg, b.a_clk_mask, false);
        lines.update(b.a_data_reg, b.a_data_mask, false);
        lines.update(b.en_clk_reg, b.en_clk_mask, false);
        lines.update(b.en_data_reg, b.en_data_mask, false);
        lines.update(b.mask_clk_reg, b.mask_clk_mask, true);
        lines.io.rreg(b.mask_clk_reg);
        lines.update(b.mask_data_reg, b.mask_data_mask, true);
        lines.io.rreg(b.mask_data_reg);
        lines
    }

    fn update(&mut self, reg: u32, mask: u32, set: bool) {
        let v = self.io.rreg(reg) & !mask;
        self.io.wreg(reg, if set { v | mask } else { v });
    }
}

impl<R: RegIo> Drop for GpioLines<'_, R> {
    /// `amdgpu_i2c_post_xfer`, after letting go of both lines.
    fn drop(&mut self) {
        let b = self.bus;
        self.update(b.en_clk_reg, b.en_clk_mask, false);
        self.update(b.en_data_reg, b.en_data_mask, false);
        self.update(b.mask_clk_reg, b.mask_clk_mask, false);
        self.io.rreg(b.mask_clk_reg);
        self.update(b.mask_data_reg, b.mask_data_mask, false);
        self.io.rreg(b.mask_data_reg);
    }
}

impl<R: RegIo> I2cLines for GpioLines<'_, R> {
    fn set_scl(&mut self, high: bool) {
        self.update(self.bus.en_clk_reg, self.bus.en_clk_mask, !high);
    }

    fn set_sda(&mut self, high: bool) {
        self.update(self.bus.en_data_reg, self.bus.en_data_mask, !high);
    }

    fn scl(&mut self) -> bool {
        self.io.rreg(self.bus.y_clk_reg) & self.bus.y_clk_mask != 0
    }

    fn sda(&mut self) -> bool {
        self.io.rreg(self.bus.y_data_reg) & self.bus.y_data_mask != 0
    }

    fn delay_us(&mut self, us: u32) {
        self.io.udelay(us);
    }
}
