//! What a connector probe learns from a DP sink over AUX
//! (`amdgpu_atombios_dp_get_dpcd`, `_probe_oui` and the connector's EDID
//! read through the AUX I2C bus).
use super::aux::{AuxChannel, AuxError};
use super::dpcd::{addr, ReceiverCaps, RECEIVER_CAP_SIZE};
use super::xfer::{dpcd_read, dpcd_readb, read_edid_block, EDID_BLOCK};

/// Rounds of the first DPCD read (each [`super::xfer::NATIVE_TRIES`]
/// transactions) before a silent sink is given up.
pub const WAKE_ROUNDS: u32 = 10;
/// Pause between rounds, microseconds: a monitor leaving deep sleep can
/// take far longer than one round to answer AUX.
pub const WAKE_INTERVAL_US: u32 = 100_000;

/// The result of probing one sink.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SinkProbe {
    /// The receiver capability block.
    pub caps: ReceiverCaps,
    /// The sink count (DPCD SINK_COUNT bits 5:0, bit 7 as bit 6), if it
    /// could be read.
    pub sink_count: Option<u8>,
    /// The sink's IEEE OUI, if it has one and it could be read.
    pub oui: Option<[u8; 3]>,
    /// EDID block 0, or why it could not be read.
    pub edid: Result<[u8; EDID_BLOCK], AuxError>,
    /// Rounds that failed before the sink answered (0: at once).
    pub wake_rounds: u32,
}

/// Read the capability block, waiting for a sink that does not answer yet.
/// The rounds that failed first, or the last round's error.
fn read_caps(ch: &mut impl AuxChannel, raw: &mut [u8]) -> Result<u32, AuxError> {
    let mut round = 0;
    loop {
        match dpcd_read(ch, addr::DPCD_REV, raw) {
            Ok(()) => return Ok(round),
            Err(e @ (AuxError::Channel | AuxError::BadRequest)) => return Err(e),
            Err(e) if round + 1 >= WAKE_ROUNDS => return Err(e),
            Err(_) => ch.delay_us(WAKE_INTERVAL_US),
        }
        round += 1;
    }
}

/// Read the capability block; if a sink answers with a real one (rev not
/// 0), its sink count, OUI and EDID block 0. Only the capability read can
/// fail the probe.
pub fn probe_sink(ch: &mut impl AuxChannel) -> Result<SinkProbe, AuxError> {
    let mut raw = [0u8; RECEIVER_CAP_SIZE];
    let wake_rounds = read_caps(ch, &mut raw)?;
    let caps = ReceiverCaps::new(raw);
    if !caps.present() {
        return Ok(SinkProbe {
            caps,
            sink_count: None,
            oui: None,
            edid: Err(AuxError::Nack),
            wake_rounds,
        });
    }
    let sink_count = dpcd_readb(ch, addr::SINK_COUNT)
        .ok()
        .map(|c| (c & 0x80) >> 1 | c & 0x3F);
    let oui = if caps.oui_support() {
        let mut o = [0u8; 3];
        dpcd_read(ch, addr::SINK_OUI, &mut o).ok().map(|()| o)
    } else {
        None
    };
    let edid = read_edid_block(ch, 0);
    Ok(SinkProbe {
        caps,
        sink_count,
        oui,
        edid,
        wake_rounds,
    })
}
