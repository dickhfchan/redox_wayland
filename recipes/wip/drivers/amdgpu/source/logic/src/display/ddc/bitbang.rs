//! A bit-banged I2C master over [`I2cLines`]: 7-bit addresses, combined
//! write/read transactions with repeated starts, clock stretching.
//! Written from the I2C bus specification, with the timing of Linux's
//! `i2c-algo-bit` as amdgpu sets it up (10 us, 2.2 ms stretch timeout).
use core::fmt;

use super::I2cLines;

/// Half a clock period, microseconds (about 50 kHz).
const HALF_US: u32 = 10;
/// Polls of a stretched clock, [`HALF_US`] apart (2.2 ms).
const STRETCH_POLLS: u32 = 220;

/// One part of a transaction.
#[derive(Debug)]
pub enum Msg<'a> {
    /// Send the bytes to the 7-bit address.
    Write(u8, &'a [u8]),
    /// Fill the buffer from the 7-bit address.
    Read(u8, &'a mut [u8]),
}

/// Why a transaction failed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum I2cError {
    /// A line is low with nothing sent: `scl` and `sda` are the levels.
    BusStuck {
        /// SCL level.
        scl: bool,
        /// SDA level.
        sda: bool,
    },
    /// Nothing acknowledged this 7-bit address.
    AddrNack(u8),
    /// The device refused a data byte.
    DataNack,
    /// The clock stayed low past the stretch timeout.
    ClockTimeout,
}

impl fmt::Display for I2cError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BusStuck { scl, sda } => write!(
                f,
                "I2C bus not idle (SCL {}, SDA {})",
                u8::from(*scl),
                u8::from(*sda)
            ),
            Self::AddrNack(a) => write!(f, "no I2C device at {a:#04x}"),
            Self::DataNack => f.write_str("I2C data byte refused"),
            Self::ClockTimeout => f.write_str("I2C clock held low"),
        }
    }
}

struct Master<'l, L: I2cLines>(&'l mut L);

impl<L: I2cLines> Master<'_, L> {
    fn sda(&mut self, high: bool) {
        self.0.set_sda(high);
        self.0.delay_us(HALF_US / 2);
    }

    fn scl_low(&mut self) {
        self.0.set_scl(false);
        self.0.delay_us(HALF_US / 2);
    }

    /// Release the clock and wait for a device that stretches it.
    fn scl_high(&mut self) -> Result<(), I2cError> {
        self.0.set_scl(true);
        for _ in 0..STRETCH_POLLS {
            if self.0.scl() {
                self.0.delay_us(HALF_US);
                return Ok(());
            }
            self.0.delay_us(HALF_US);
        }
        Err(I2cError::ClockTimeout)
    }

    /// START, or a repeated START when the clock is low.
    fn start(&mut self) -> Result<(), I2cError> {
        self.sda(true);
        self.scl_high()?;
        self.0.set_sda(false);
        self.0.delay_us(HALF_US);
        self.scl_low();
        Ok(())
    }

    fn stop(&mut self) {
        self.sda(false);
        // A device still stretching cannot be helped here.
        let _ = self.scl_high();
        self.0.set_sda(true);
        self.0.delay_us(HALF_US);
    }

    /// Send a byte; whether it was acknowledged.
    fn write(&mut self, byte: u8) -> Result<bool, I2cError> {
        for bit in (0..8).rev() {
            self.sda(byte >> bit & 1 != 0);
            self.scl_high()?;
            self.scl_low();
        }
        self.sda(true);
        self.scl_high()?;
        let ack = !self.0.sda();
        self.scl_low();
        Ok(ack)
    }

    fn read(&mut self, ack: bool) -> Result<u8, I2cError> {
        let mut byte = 0;
        self.sda(true);
        for _ in 0..8 {
            self.scl_high()?;
            byte = byte << 1 | u8::from(self.0.sda());
            self.scl_low();
        }
        self.sda(!ack);
        self.scl_high()?;
        self.scl_low();
        Ok(byte)
    }

    fn message(&mut self, msg: &mut Msg<'_>) -> Result<(), I2cError> {
        self.start()?;
        match msg {
            Msg::Write(addr, data) => {
                if !self.write(*addr << 1)? {
                    return Err(I2cError::AddrNack(*addr));
                }
                for &b in data.iter() {
                    if !self.write(b)? {
                        return Err(I2cError::DataNack);
                    }
                }
            }
            Msg::Read(addr, buf) => {
                if !self.write(*addr << 1 | 1)? {
                    return Err(I2cError::AddrNack(*addr));
                }
                let last = buf.len().saturating_sub(1);
                for (i, b) in buf.iter_mut().enumerate() {
                    *b = self.read(i != last)?;
                }
            }
        }
        Ok(())
    }
}

/// Run `msgs` as one transaction: START, each message after a (repeated)
/// START, STOP. The STOP is sent after a failure too.
pub fn transfer<L: I2cLines>(lines: &mut L, msgs: &mut [Msg<'_>]) -> Result<(), I2cError> {
    lines.set_scl(true);
    lines.set_sda(true);
    lines.delay_us(HALF_US);
    let (scl, sda) = (lines.scl(), lines.sda());
    if !(scl && sda) {
        return Err(I2cError::BusStuck { scl, sda });
    }
    let mut m = Master(lines);
    let result = msgs.iter_mut().try_for_each(|msg| m.message(msg));
    m.stop();
    result
}
