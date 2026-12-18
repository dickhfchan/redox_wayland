//! A simulated open-drain I2C bus with an E-DDC EEPROM (0x50, segment
//! pointer at 0x30), driven edge by edge through [`I2cLines`].
#![allow(dead_code)]
use amdgpu_logic::display::ddc::I2cLines;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    Idle,
    Recv { n: u8, val: u8, addr: bool },
    AckOut { send: bool },
    Send { n: u8 },
    MasterAck { acked: bool },
}

/// The bus, its master-side lines and the slave.
pub struct Bus {
    m_scl: bool,
    m_sda: bool,
    s_sda: bool,
    phase: Phase,
    /// Address byte of the transaction in progress.
    target: u8,
    first_data: bool,
    offset: u8,
    segment: u8,
    cur: u8,
    /// EEPROM contents; `None`: nothing answers 0x50.
    pub edid: Option<Vec<u8>>,
    /// `scl()` reads low this many more times after a release.
    pub stretch: u32,
    /// Stretch the clock this long on every rising edge.
    pub stretch_each: u32,
    stretch_left: u32,
    /// Corrupt this many of the next bytes read.
    pub corrupt: u32,
    /// SDA is held low by a broken device.
    pub sda_stuck: bool,
    /// Address bytes seen, in order.
    pub addrs: Vec<u8>,
    /// STOP conditions seen.
    pub stops: u32,
    /// Microseconds waited.
    pub waited: u64,
}

impl Bus {
    pub fn new(edid: Option<Vec<u8>>) -> Self {
        Self {
            m_scl: true,
            m_sda: true,
            s_sda: true,
            phase: Phase::Idle,
            target: 0,
            first_data: false,
            offset: 0,
            segment: 0,
            cur: 0,
            edid,
            stretch: 0,
            stretch_each: 0,
            stretch_left: 0,
            corrupt: 0,
            sda_stuck: false,
            addrs: Vec::new(),
            stops: 0,
            waited: 0,
        }
    }

    fn sda_line(&self) -> bool {
        self.m_sda && self.s_sda && !self.sda_stuck
    }

    fn present(&self, addr7: u8) -> bool {
        self.edid.is_some() && (addr7 == 0x50 || addr7 == 0x30)
    }

    fn next_byte(&mut self) -> u8 {
        let at = usize::from(self.segment) * 256 + usize::from(self.offset);
        self.offset = self.offset.wrapping_add(1);
        let b = self
            .edid
            .as_ref()
            .and_then(|e| e.get(at).copied())
            .unwrap_or(0xFF);
        if self.corrupt > 0 {
            self.corrupt -= 1;
            return b ^ 0x55;
        }
        b
    }

    /// A byte arrived; whether the slave acknowledges it.
    fn received(&mut self, val: u8, addr: bool) -> (bool, bool) {
        if addr {
            self.addrs.push(val);
            self.target = val;
            self.first_data = true;
            let ok = self.present(val >> 1);
            return (ok, ok && val & 1 == 1);
        }
        match self.target >> 1 {
            0x30 => self.segment = val,
            _ if self.first_data => self.offset = val,
            _ => {}
        }
        self.first_data = false;
        (true, false)
    }

    fn scl_fell(&mut self) {
        self.phase = match self.phase {
            Phase::Recv { n: 8, val, addr } => {
                let (ack, send) = self.received(val, addr);
                self.s_sda = !ack;
                if ack {
                    Phase::AckOut { send }
                } else {
                    Phase::Idle
                }
            }
            Phase::AckOut { send: true } => self.load(),
            Phase::AckOut { send: false } => {
                self.s_sda = true;
                Phase::Recv {
                    n: 0,
                    val: 0,
                    addr: false,
                }
            }
            Phase::Send { n: 8 } => {
                self.s_sda = true;
                Phase::MasterAck { acked: false }
            }
            Phase::Send { n } => {
                self.s_sda = self.cur & (0x80 >> n) != 0;
                Phase::Send { n }
            }
            Phase::MasterAck { acked: true } => self.load(),
            Phase::MasterAck { acked: false } => Phase::Idle,
            p => p,
        };
    }

    fn load(&mut self) -> Phase {
        self.cur = self.next_byte();
        self.s_sda = self.cur & 0x80 != 0;
        Phase::Send { n: 0 }
    }

    fn scl_rose(&mut self) {
        let sda = self.sda_line();
        self.phase = match self.phase {
            Phase::Recv { n, val, addr } if n < 8 => Phase::Recv {
                n: n + 1,
                val: val << 1 | u8::from(sda),
                addr,
            },
            Phase::Send { n } => Phase::Send { n: n + 1 },
            Phase::MasterAck { .. } => Phase::MasterAck { acked: !sda },
            p => p,
        };
    }
}

impl I2cLines for Bus {
    fn set_scl(&mut self, high: bool) {
        if high == self.m_scl {
            return;
        }
        self.m_scl = high;
        if high {
            self.stretch_left = self.stretch + self.stretch_each;
            self.stretch = 0;
            self.scl_rose();
        } else {
            self.scl_fell();
        }
    }

    fn set_sda(&mut self, high: bool) {
        let before = self.sda_line();
        self.m_sda = high;
        let after = self.sda_line();
        if !self.m_scl || before == after {
            return;
        }
        if after {
            self.stops += 1;
            self.segment = 0;
            self.s_sda = true;
            self.phase = Phase::Idle;
        } else {
            self.s_sda = true;
            self.phase = Phase::Recv {
                n: 0,
                val: 0,
                addr: true,
            };
        }
    }

    fn scl(&mut self) -> bool {
        if self.m_scl && self.stretch_left > 0 {
            self.stretch_left -= 1;
            return false;
        }
        self.m_scl
    }

    fn sda(&mut self) -> bool {
        self.sda_line()
    }

    fn delay_us(&mut self, us: u32) {
        self.waited += u64::from(us);
    }
}
