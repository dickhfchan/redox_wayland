//! A fake DisplayPort sink behind an [`AuxChannel`]: DPCD memory, an EDID
//! EEPROM on I2C 0x50 (segment pointer 0x30), scripted DEFERs, timeouts
//! and short replies, and a link model for training: a lane recovers its
//! clock once the drive's swing reaches `need_swing`, and equalises once
//! its pre-emphasis reaches `need_pre`; until then the sink asks for them.
#![allow(dead_code, clippy::indexing_slicing)]
use std::collections::{HashMap, VecDeque};

use amdgpu_logic::display::dp::aux::{reply, request, AuxChannel, AuxError, AuxMsg, AuxReply};

/// What the sink does with the next transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    Timeout,
    NativeDefer,
    NativeNack,
    I2cDefer,
    I2cNack,
    /// Answer a read with at most this many bytes.
    Short(usize),
}

#[derive(Debug, Default)]
pub struct Sink {
    pub dpcd: HashMap<u32, u8>,
    pub edid: Vec<u8>,
    pub edid_offset: usize,
    pub segment: u8,
    pub faults: VecDeque<Fault>,
    pub log: Vec<(AuxMsg, Vec<u8>)>,
    pub delays: Vec<u32>,
    /// Swing level (0..=3) the lanes need for clock recovery.
    pub need_swing: u8,
    /// Pre-emphasis level (0..=3) the lanes need for equalisation.
    pub need_pre: u8,
    /// Never report interlane alignment.
    pub never_align: bool,
    /// Bytes written to TRAINING_PATTERN_SET, in order.
    pub patterns: Vec<u8>,
}

impl Sink {
    /// A DP 1.2 sink: HBR2, 4 lanes, enhanced framing, TPS3, down-spread.
    pub fn dp12() -> Self {
        let mut s = Self::default();
        let caps = [
            0x12, 0x14, 0xC4, 0x01, 0x01, 0x00, 0x01, 0x80, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00,
            0x00,
        ];
        for (i, b) in caps.iter().enumerate() {
            s.dpcd.insert(i as u32, *b);
        }
        s
    }

    pub fn with_edid(mut self, edid: Vec<u8>) -> Self {
        self.edid = edid;
        self
    }

    pub fn reg(&self, a: u32) -> u8 {
        self.dpcd.get(&a).copied().unwrap_or(0)
    }

    /// Native requests only, as (request, address, data).
    pub fn native_writes(&self) -> Vec<(u32, Vec<u8>)> {
        self.log
            .iter()
            .filter(|(m, _)| m.request == request::NATIVE_WRITE)
            .map(|(m, d)| (m.address, d.clone()))
            .collect()
    }

    fn lane_set(&self, lane: u32) -> (u8, u8) {
        let v = self.reg(0x103 + lane);
        (v & 3, (v >> 3) & 3)
    }

    /// Recompute 0x202..0x207 from the pattern and the drive.
    fn update_status(&mut self) {
        let lanes = u32::from(self.reg(0x101) & 0x1F).clamp(1, 4);
        let tp = self.reg(0x102) & 3;
        let mut lane_bits = [0u8; 4];
        let mut req = [0u8; 4];
        for l in 0..lanes {
            let (v, p) = self.lane_set(l);
            let cr = tp != 0 && v >= self.need_swing;
            let eq = (tp == 2 || tp == 3) && cr && p >= self.need_pre;
            lane_bits[l as usize] = u8::from(cr) | if eq { 0x6 } else { 0 };
            let want_v = v.max(self.need_swing.min(3));
            let want_p = if tp == 1 {
                p
            } else {
                p.max(self.need_pre.min(3))
            };
            req[l as usize] = want_v | want_p << 2;
        }
        let aligned = !self.never_align && (0..lanes).all(|l| lane_bits[l as usize] & 7 == 7);
        self.dpcd.insert(0x202, lane_bits[0] | lane_bits[1] << 4);
        self.dpcd.insert(0x203, lane_bits[2] | lane_bits[3] << 4);
        self.dpcd.insert(0x204, u8::from(aligned));
        self.dpcd.insert(0x206, req[0] | req[1] << 4);
        self.dpcd.insert(0x207, req[2] | req[3] << 4);
    }

    fn native(&mut self, msg: &AuxMsg, data: &[u8], buf: &mut [u8]) -> usize {
        if msg.request == request::NATIVE_WRITE {
            for (i, b) in data.iter().enumerate() {
                self.dpcd.insert(msg.address + i as u32, *b);
            }
            if (msg.address..msg.address + data.len() as u32).contains(&0x102) {
                self.patterns.push(self.reg(0x102));
            }
            msg.size
        } else {
            self.update_status();
            for (i, b) in buf.iter_mut().take(msg.size).enumerate() {
                *b = self.reg(msg.address + i as u32);
            }
            msg.size
        }
    }

    fn i2c(&mut self, msg: &AuxMsg, data: &[u8], buf: &mut [u8]) -> Result<usize, u8> {
        match (msg.address, msg.is_write()) {
            (0x30, true) => {
                if let Some(&s) = data.first() {
                    self.segment = s;
                }
                Ok(data.len())
            }
            (0x50, true) => {
                if let Some(&o) = data.first() {
                    self.edid_offset = usize::from(self.segment) * 256 + usize::from(o);
                }
                Ok(data.len())
            }
            (0x50, false) => {
                let n = msg.size.min(buf.len());
                for b in buf.iter_mut().take(n) {
                    *b = self.edid.get(self.edid_offset).copied().unwrap_or(0xFF);
                    self.edid_offset += 1;
                }
                if msg.request & request::I2C_MOT == 0 {
                    self.segment = 0;
                }
                Ok(n)
            }
            _ => Err(reply::I2C_NACK),
        }
    }
}

impl AuxChannel for Sink {
    fn transfer(
        &mut self,
        msg: &AuxMsg,
        data: &[u8],
        buf: &mut [u8],
    ) -> Result<AuxReply, AuxError> {
        self.log.push((*msg, data.to_vec()));
        let fault = self.faults.pop_front();
        let ok = |len| Ok(AuxReply { reply: 0, len });
        match fault {
            Some(Fault::Timeout) => return Err(AuxError::Timeout),
            Some(Fault::NativeDefer) => {
                return Ok(AuxReply {
                    reply: reply::NATIVE_DEFER,
                    len: 0,
                })
            }
            Some(Fault::NativeNack) => {
                return Ok(AuxReply {
                    reply: reply::NATIVE_NACK,
                    len: 0,
                })
            }
            Some(Fault::I2cDefer) => {
                return Ok(AuxReply {
                    reply: reply::I2C_DEFER,
                    len: 0,
                })
            }
            Some(Fault::I2cNack) => {
                return Ok(AuxReply {
                    reply: reply::I2C_NACK,
                    len: 0,
                })
            }
            _ => {}
        }
        let short = |n: usize| match fault {
            Some(Fault::Short(k)) => n.min(k),
            _ => n,
        };
        if msg.is_i2c() {
            let mut tmp = vec![0u8; msg.size];
            let want = short(msg.size);
            let m = AuxMsg { size: want, ..*msg };
            match self.i2c(&m, data, &mut tmp[..want]) {
                Ok(n) => {
                    let k = n.min(buf.len());
                    buf[..k].copy_from_slice(&tmp[..k]);
                    ok(n)
                }
                Err(r) => Ok(AuxReply { reply: r, len: 0 }),
            }
        } else {
            let n = self.native(msg, data, buf);
            ok(short(n))
        }
    }

    fn delay_us(&mut self, us: u32) {
        self.delays.push(us);
    }
}
