//! VBIOS data tables the display path needs: Object_Header (connectors,
//! encoders, routers and their DDC / HPD records), GPIO_I2C_Info,
//! GPIO_Pin_LUT and the pixel-PLL limits in FirmwareInfo.
mod clocks;
mod connector;
mod gpio;
mod objects;

pub use clocks::{display_clocks, DisplayClocks};
pub use connector::ConnectorType;
pub use gpio::{hpd_from_gpio, i2c_buses, lookup_gpio, lookup_i2c, GpioPin, I2cBus};
pub use objects::{display_paths, has_dce_engine, DisplayPath, Encoder, Hpd, Mux, Router};

/// Master data table index of GPIO_Pin_LUT (ATOM_MASTER_LIST_OF_DATA_TABLES).
pub const GPIO_PIN_LUT: usize = 12;
