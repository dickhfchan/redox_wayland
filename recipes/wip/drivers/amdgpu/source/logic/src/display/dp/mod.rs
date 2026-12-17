//! DisplayPort (M1a): the AUX channel, DPCD, EDID over AUX and link
//! training, as Linux's legacy amdgpu display path does them for DCE6
//! (atombios_dp.c): AUX transactions run through the VBIOS
//! ProcessAuxChannelTransaction table, and the source side of training
//! through the DIG encoder and transmitter tables.
//!
//! - [`aux`]: messages, reply codes, the [`aux::AuxChannel`] trait.
//! - [`atom_aux`]: [`aux::AuxChannel`] over the ATOM interpreter.
//! - [`xfer`]: DPCD reads/writes and I2C over AUX (EDID) with retries.
//! - [`dpcd`]: receiver caps, link status, link configuration.
//! - [`probe`]: what a connector probe reads from a sink.
//! - [`train`]: the link-training state machine.
pub mod atom_aux;
pub mod aux;
pub mod dpcd;
pub mod probe;
pub mod train;
pub mod xfer;
