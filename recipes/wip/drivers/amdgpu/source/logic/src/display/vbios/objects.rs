/*
 * Copyright 2007-8 Advanced Micro Devices, Inc.
 * Copyright 2008 Red Hat Inc.
 * Copyright 2006-2007 Advanced Micro Devices, Inc.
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
//! Object_Header: display paths, connectors, encoders, routers.
//!
//! Ported from Linux `amdgpu_atombios_get_connector_info_from_object_table`
//! and `amdgpu_atombios_has_dce_engine_info` (amdgpu_atombios.c, MIT,
//! notice above), layouts from atombios.h and ObjectID.h. Offsets in the
//! table are relative to the Object_Header table, which (as in real
//! VBIOSes) does not cover its sub-tables: reads are bounds-checked
//! against the whole image. Deviations, all on malformed data: a path
//! with more than [`MAX_PATH_OBJECTS`] graphic objects is skipped, a
//! record list stops after [`MAX_RECORDS`] records, a router mux state
//! index outside its record gives no mux, and truncated data is an error.
use alloc::vec::Vec;

use super::connector::{connector_type, ConnectorType};
use super::gpio::{hpd_from_gpio, lookup_gpio, lookup_i2c, I2cBus};
use crate::atom::{data, VbiosImage};
use crate::bytes::{u16_at, u8_at};
use crate::ParseError;

/// Graphic objects per path we accept (real paths have 1..3).
pub const MAX_PATH_OBJECTS: usize = 16;
/// Records per object we walk.
pub const MAX_RECORDS: usize = 64;
const ATOM_DEVICE_TV1: u16 = 0x0004;
const ATOM_DEVICE_CV: u16 = 0x0100;
const MAX_RECORD_TYPE: u8 = 22;
const RECORD_I2C: u8 = 1;
const RECORD_HPD_INT: u8 = 2;
const RECORD_ROUTER_DDC_PATH: u8 = 14;
const RECORD_ROUTER_CD_PATH: u8 = 15;
const RECORD_ENCODER_CAP: u8 = 20;
const OBJECT_TYPE_ENCODER: u16 = 2;
const OBJECT_TYPE_ROUTER: u16 = 4;

/// An encoder on a path, with its ATOM_ENCODER_CAP_RECORD caps.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Encoder {
    /// Full object ID (type, enum, id).
    pub object_id: u16,
    /// usEncoderCap (bit 0: HBR2 capable), 0 if no record.
    pub caps: u16,
}

/// A hot-plug detect pin.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hpd {
    /// HPD pin, 0-based (AMDGPU_HPD_1 = 0).
    pub pin: u8,
    /// ucPlugged_PinState.
    pub plugged_state: u8,
}

/// A router mux setting.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mux {
    /// ucMuxType.
    pub mux_type: u8,
    /// ucMuxControlPin.
    pub control_pin: u8,
    /// ucMuxState for this connector.
    pub state: u8,
}

/// `struct amdgpu_router`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Router {
    /// Router object ID.
    pub router_id: u16,
    /// The router's I2C bus.
    pub i2c: Option<I2cBus>,
    /// 7-bit I2C address.
    pub i2c_addr: u8,
    /// DDC path select.
    pub ddc_mux: Option<Mux>,
    /// Clock/data path select.
    pub cd_mux: Option<Mux>,
}

/// A display path that Linux turns into a connector.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DisplayPath {
    /// usDeviceTag (ATOM_DEVICE_*_SUPPORT bit).
    pub device_tag: u16,
    /// usConnObjectId (full object ID).
    pub connector_id: u16,
    /// DRM connector type.
    pub connector_type: ConnectorType,
    /// Encoders on the path.
    pub encoders: Vec<Encoder>,
    /// DDC bus.
    pub ddc: Option<I2cBus>,
    /// HPD pin.
    pub hpd: Option<Hpd>,
    /// Router, if the path has one.
    pub router: Option<Router>,
}

impl DisplayPath {
    /// CONNECTOR_OBJECT_ID_* (the low byte of the object ID).
    pub fn connector_object_id(&self) -> u8 {
        self.connector_id.to_le_bytes()[0]
    }
}

/// The image and the Object_Header table offset.
struct Ctx<'a, 'b> {
    vb: &'b VbiosImage<'a>,
    img: &'a [u8],
    base: usize,
}

/// ATOM_OBJECT_TABLE: count, then 8-byte (id, src/dst, record) entries.
struct Objects {
    at: usize,
    count: usize,
}

impl Ctx<'_, '_> {
    fn u8(&self, rel: usize) -> Result<u8, ParseError> {
        u8_at(self.img, self.base + rel, "Object_Header")
    }

    fn u16(&self, rel: usize) -> Result<u16, ParseError> {
        u16_at(self.img, self.base + rel, "Object_Header")
    }

    fn objects(&self, header_field: usize) -> Result<Objects, ParseError> {
        let at = usize::from(self.u16(header_field)?);
        Ok(Objects {
            at,
            count: usize::from(self.u8(at)?),
        })
    }

    /// (object id, src/dst offset, record offset) of entry `k`.
    fn object(&self, t: &Objects, k: usize) -> Result<(u16, usize, usize), ParseError> {
        let e = t.at + 4 + 8 * k;
        Ok((
            self.u16(e)?,
            usize::from(self.u16(e + 2)?),
            usize::from(self.u16(e + 4)?),
        ))
    }

    /// The record list at `rel`: (type, offset of the record).
    fn records(&self, mut rel: usize) -> Result<Vec<(u8, usize)>, ParseError> {
        let mut out = Vec::new();
        while out.len() < MAX_RECORDS {
            let (ty, size) = (self.u8(rel)?, self.u8(rel + 1)?);
            if size == 0 || ty == 0 || ty > MAX_RECORD_TYPE {
                break;
            }
            out.push((ty, rel));
            rel += usize::from(size);
        }
        Ok(out)
    }
}

fn header_ok(vb: &VbiosImage<'_>) -> Result<Option<usize>, ParseError> {
    match vb.data_table(data::OBJECT_HEADER)? {
        Some(t) if t.header.content_revision >= 2 => Ok(Some(t.offset)),
        _ => Ok(None),
    }
}

/// Whether the VBIOS describes any display path
/// (`amdgpu_atombios_has_dce_engine_info`).
pub fn has_dce_engine(vb: &VbiosImage<'_>) -> Result<bool, ParseError> {
    let Some(base) = header_ok(vb)? else {
        return Ok(false);
    };
    let c = Ctx {
        vb,
        img: vb.data,
        base,
    };
    let paths = usize::from(c.u16(14)?);
    Ok(c.u8(paths)? != 0)
}

/// The connectors Linux would create, one per usable display path.
pub fn display_paths(vb: &VbiosImage<'_>) -> Result<Vec<DisplayPath>, ParseError> {
    let Some(base) = header_ok(vb)? else {
        return Ok(Vec::new());
    };
    let c = Ctx {
        vb,
        img: vb.data,
        base,
    };
    let device_support = c.u16(4)?;
    let table = usize::from(c.u16(14)?);
    let count = c.u8(table)?;
    let mut out = Vec::new();
    let mut at = table + 4;
    for _ in 0..count {
        let tag = c.u16(at)?;
        let size = usize::from(c.u16(at + 2)?);
        if device_support & tag != 0 {
            out.extend(path(&c, at, tag, size)?);
        }
        at += size;
    }
    Ok(out)
}

fn path(
    c: &Ctx<'_, '_>,
    at: usize,
    tag: u16,
    size: usize,
) -> Result<Option<DisplayPath>, ParseError> {
    let conn = c.u16(at + 4)?;
    let ctype = connector_type(conn.to_le_bytes()[0]);
    let n = size.saturating_sub(8) / 2;
    if tag == ATOM_DEVICE_TV1
        || tag == ATOM_DEVICE_CV
        || ctype == ConnectorType::Unknown
        || n > MAX_PATH_OBJECTS
    {
        return Ok(None);
    }
    let mut p = DisplayPath {
        device_tag: tag,
        connector_id: conn,
        connector_type: ctype,
        encoders: Vec::new(),
        ddc: None,
        hpd: None,
        router: None,
    };
    for j in 0..n {
        let id = c.u16(at + 8 + 2 * j)?;
        match (id & 0x7000) >> 12 {
            OBJECT_TYPE_ENCODER => p.encoders.extend(encoders(c, id)?),
            OBJECT_TYPE_ROUTER => p.router = routers(c, id, conn)?.or(p.router),
            _ => {}
        }
    }
    if tag & (ATOM_DEVICE_TV1 | ATOM_DEVICE_CV) == 0 {
        connector_records(c, conn, &mut p)?;
    }
    Ok(Some(p))
}

/// Every encoder object with ID `id`, with its caps.
fn encoders(c: &Ctx<'_, '_>, id: u16) -> Result<Vec<Encoder>, ParseError> {
    let t = c.objects(10)?;
    let mut out = Vec::new();
    for k in 0..t.count {
        let (obj, _, rec) = c.object(&t, k)?;
        if obj != id {
            continue;
        }
        let mut caps = 0;
        for (ty, r) in c.records(rec)? {
            if ty == RECORD_ENCODER_CAP {
                caps = c.u16(r + 2)?;
            }
        }
        out.push(Encoder {
            object_id: obj,
            caps,
        });
    }
    Ok(out)
}

/// Index of `conn` among a router's destinations (count if absent).
fn router_enum(c: &Ctx<'_, '_>, src_dst: usize, conn: u16) -> Result<usize, ParseError> {
    let nsrc = usize::from(c.u8(src_dst)?);
    let ndst_at = src_dst + 1 + 2 * nsrc;
    let ndst = usize::from(c.u8(ndst_at)?);
    for e in 0..ndst {
        if c.u16(ndst_at + 1 + 2 * e)? == conn {
            return Ok(e);
        }
    }
    Ok(ndst)
}

fn mux(c: &Ctx<'_, '_>, r: usize, enum_id: usize) -> Result<Option<Mux>, ParseError> {
    let size = usize::from(c.u8(r + 1)?);
    if 4 + enum_id >= size {
        return Ok(None);
    }
    Ok(Some(Mux {
        mux_type: c.u8(r + 2)?,
        control_pin: c.u8(r + 3)?,
        state: c.u8(r + 4 + enum_id)?,
    }))
}

/// The last router object with ID `id`, as seen from connector `conn`.
fn routers(c: &Ctx<'_, '_>, id: u16, conn: u16) -> Result<Option<Router>, ParseError> {
    let t = c.objects(8)?;
    let mut found = None;
    for k in 0..t.count {
        let (obj, src_dst, rec) = c.object(&t, k)?;
        if obj != id {
            continue;
        }
        let enum_id = router_enum(c, src_dst, conn)?;
        let mut r = Router {
            router_id: obj,
            i2c: None,
            i2c_addr: 0,
            ddc_mux: None,
            cd_mux: None,
        };
        for (ty, at) in c.records(rec)? {
            match ty {
                RECORD_I2C => {
                    r.i2c = lookup_i2c(c.vb, c.u8(at + 2)?)?;
                    r.i2c_addr = c.u8(at + 3)? >> 1;
                }
                RECORD_ROUTER_DDC_PATH => r.ddc_mux = mux(c, at, enum_id)?,
                RECORD_ROUTER_CD_PATH => r.cd_mux = mux(c, at, enum_id)?,
                _ => {}
            }
        }
        found = Some(r);
    }
    Ok(found)
}

/// DDC and HPD from the first connector object matching `conn`.
fn connector_records(c: &Ctx<'_, '_>, conn: u16, p: &mut DisplayPath) -> Result<(), ParseError> {
    let t = c.objects(6)?;
    for k in 0..t.count {
        let (obj, _, rec) = c.object(&t, k)?;
        if obj != conn {
            continue;
        }
        for (ty, at) in c.records(rec)? {
            match ty {
                RECORD_I2C => p.ddc = lookup_i2c(c.vb, c.u8(at + 2)?)?,
                RECORD_HPD_INT => {
                    let gpio = lookup_gpio(c.vb, c.u8(at + 2)?)?;
                    let plugged_state = c.u8(at + 3)?;
                    p.hpd = gpio
                        .as_ref()
                        .and_then(hpd_from_gpio)
                        .map(|pin| Hpd { pin, plugged_state });
                }
                _ => {}
            }
        }
        break;
    }
    Ok(())
}
