//! A fake [`AtomHost`] that records every access, plus run helpers.
use std::collections::{HashMap, VecDeque};

use amdgpu_logic::atom::{AtomHost, ExecError, Interpreter, VbiosImage};

use super::asm::Image;

/// One hardware access made by the interpreter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    RegRead(u32),
    RegWrite(u32, u32),
    PllRead(u32),
    PllWrite(u32, u32),
    McRead(u32),
    McWrite(u32, u32),
    Delay(u32),
}

/// Register files for MM/PLL/MC; reads of unknown registers return 0.
/// `script` queues values returned by successive reads of an MM register.
#[derive(Debug, Default)]
pub struct FakeHost {
    pub regs: HashMap<u32, u32>,
    pub pll: HashMap<u32, u32>,
    pub mc: HashMap<u32, u32>,
    pub script: HashMap<u32, VecDeque<u32>>,
    pub log: Vec<Access>,
}

impl FakeHost {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_reg(mut self, reg: u32, value: u32) -> Self {
        self.regs.insert(reg, value);
        self
    }

    /// The MM register writes, in order.
    pub fn reg_writes(&self) -> Vec<(u32, u32)> {
        self.log
            .iter()
            .filter_map(|a| match *a {
                Access::RegWrite(r, v) => Some((r, v)),
                _ => None,
            })
            .collect()
    }

    pub fn reg(&self, reg: u32) -> u32 {
        self.regs.get(&reg).copied().unwrap_or(0)
    }
}

impl AtomHost for FakeHost {
    fn reg_read(&mut self, reg: u32) -> u32 {
        self.log.push(Access::RegRead(reg));
        if let Some(v) = self.script.get_mut(&reg).and_then(VecDeque::pop_front) {
            return v;
        }
        self.reg(reg)
    }

    fn reg_write(&mut self, reg: u32, value: u32) {
        self.log.push(Access::RegWrite(reg, value));
        self.regs.insert(reg, value);
    }

    fn pll_read(&mut self, reg: u32) -> u32 {
        self.log.push(Access::PllRead(reg));
        self.pll.get(&reg).copied().unwrap_or(0)
    }

    fn pll_write(&mut self, reg: u32, value: u32) {
        self.log.push(Access::PllWrite(reg, value));
        self.pll.insert(reg, value);
    }

    fn mc_read(&mut self, reg: u32) -> u32 {
        self.log.push(Access::McRead(reg));
        self.mc.get(&reg).copied().unwrap_or(0)
    }

    fn mc_write(&mut self, reg: u32, value: u32) {
        self.log.push(Access::McWrite(reg, value));
        self.mc.insert(reg, value);
    }

    fn udelay(&mut self, us: u32) {
        self.log.push(Access::Delay(us));
    }
}

/// Command table index the single-table helpers use.
pub const TABLE: usize = 1;

/// Run command table `index` of `img` with `ps` as parameter space.
pub fn run_image(
    img: &Image,
    index: usize,
    host: &mut FakeHost,
    ps: &mut [u32],
) -> Result<(), ExecError> {
    let vb = VbiosImage::parse(&img.bytes).expect("synthetic image parses");
    Interpreter::new(vb).execute_table(host, index, ps)
}

/// Assemble `code` as table [`TABLE`] (8 WS dwords, 16 PS dwords), run it,
/// and return the host and the parameter space afterwards.
pub fn run_code(code: &[u8], host: FakeHost, ps_in: [u32; 16]) -> (FakeHost, [u32; 16]) {
    let mut host = host;
    let mut ps = ps_in;
    let mut img = Image::new();
    img.command_table(TABLE, 8, 64, code);
    run_image(&img, TABLE, &mut host, &mut ps).expect("table runs");
    (host, ps)
}
