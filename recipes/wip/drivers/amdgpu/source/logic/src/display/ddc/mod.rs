//! DDC: the monitor's EDID over plain I2C, for sinks that are not
//! DisplayPort (an HDMI or DVI monitor on a DP++ connector through a
//! passive adapter, where AUX reports NON_AUX_MODE).
//!
//! As Linux does by default (`amdgpu_hw_i2c=0`), the two lines are driven
//! in software through the connector's GPIO registers: [`GpioLines`] is
//! `amdgpu_i2c.c`'s pin handling, [`transfer`] an I2C master in the manner
//! of `i2c-algo-bit`, [`read_edid`] the E-DDC block read.
mod bitbang;
mod edid;
mod gpio;

pub use bitbang::{transfer, I2cError, Msg};
pub use edid::{read_edid, DdcError, EDID_TRIES};
pub use gpio::GpioLines;

/// The two open-drain lines of an I2C bus.
pub trait I2cLines {
    /// Release SCL (`true`) or pull it low.
    fn set_scl(&mut self, high: bool);
    /// Release SDA (`true`) or pull it low.
    fn set_sda(&mut self, high: bool);
    /// The level of SCL.
    fn scl(&mut self) -> bool;
    /// The level of SDA.
    fn sda(&mut self) -> bool;
    /// Wait `us` microseconds.
    fn delay_us(&mut self, us: u32);
}
