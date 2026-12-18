//! Milestone M1c2b: connectors follow their HPD pins. After an HPD
//! interrupt each connector's sense line is read again; a monitor that
//! appeared is probed as at start (EDID over AUX or DDC) and its modes
//! listed, one that went away leaves the connector disconnected. The
//! CRTC keeps running either way: a TMDS monitor shows the picture again
//! when it comes back, a DisplayPort one after the link is trained again.
//! Clients that asked for hotplug events are told by the caller.
use std::time::Duration;

use amdgpu_logic::display::modeset::seq::Output;
use driver_graphics::kms::connector::KmsConnectorStatus;
use driver_graphics::kms::objects::{KmsObjectId, KmsObjects};

use crate::adapter::AmdgpuAdapter;
use crate::hotplug;
use crate::kms::{fill_connector, Display};
use crate::m1::{self, Found};
use crate::mmio::Mmio;

/// How long a pin's sense line gets to settle (a DisplayPort sink's
/// short HPD pulses are over by then).
const SETTLE: Duration = Duration::from_millis(100);

impl Display {
    /// Arm the HPD pin of every connector.
    pub fn arm_hotplug(&self, mmio: &mut Mmio) {
        for (n, pin) in self.pins.iter().enumerate() {
            let Some(pin) = *pin else { continue };
            match hotplug::arm(mmio, pin) {
                Some(sense) => log::info!(
                    "amdgpud: M1c2 hotplug: DP-{} on HPD{}: armed (sense {})",
                    n + 1,
                    pin + 1,
                    u8::from(sense)
                ),
                None => log::warn!("amdgpud: M1c2 hotplug: DP-{}: no HPD pin {pin}", n + 1),
            }
        }
    }

    /// Bring the connectors in line with their sense lines; the ones
    /// that changed.
    pub fn rescan(
        &mut self,
        mmio: &mut Mmio,
        objects: &mut KmsObjects<AmdgpuAdapter>,
    ) -> Vec<KmsObjectId> {
        std::thread::sleep(SETTLE);
        let mut changed = Vec::new();
        for n in 0..self.ports.len() {
            let (Some(&id), Some(&Some(pin)), Some(&path)) =
                (self.connectors.get(n), self.pins.get(n), self.ports.get(n))
            else {
                continue;
            };
            let Some(sense) = hotplug::sense(mmio, pin) else {
                continue;
            };
            let was = connector_sink(objects, id).is_some();
            if sense == was {
                continue;
            }
            if !sense {
                self.unplugged(objects, n, id);
                changed.push(id);
            } else if let Some(found) = m1::probe_one(mmio, self.image, path) {
                self.plugged(mmio, objects, n, id, found);
                changed.push(id);
            } else {
                log::warn!(
                    "amdgpud: M1c2 hotplug: DP-{}: a monitor that cannot be read",
                    n + 1
                );
            }
        }
        changed
    }

    fn unplugged(&mut self, objects: &mut KmsObjects<AmdgpuAdapter>, n: usize, id: KmsObjectId) {
        log::info!("amdgpud: M1c2 hotplug: DP-{}: disconnected", n + 1);
        let Ok(c) = objects.get_connector(id) else {
            return;
        };
        let mut c = c.lock().unwrap_or_else(|p| p.into_inner());
        c.driver_data.sink = None;
        c.connection = KmsConnectorStatus::Disconnected;
        c.modes.clear();
        c.edid = None;
    }

    fn plugged(
        &mut self,
        mmio: &mut Mmio,
        objects: &mut KmsObjects<AmdgpuAdapter>,
        n: usize,
        id: KmsObjectId,
        found: Found,
    ) {
        log::info!(
            "amdgpud: M1c2 hotplug: DP-{}: connected, {} mode(s), preferred {}x{}@{}",
            n + 1,
            found.modes.len(),
            found.mode.hdisplay,
            found.mode.vdisplay,
            found.mode.refresh_hz()
        );
        let dp = matches!(found.output, Output::Dp { .. });
        let blob = (!found.edid.is_empty()).then(|| objects.add_blob(found.edid.clone()));
        // The sink keeps its slot: `running` names it by index.
        let sink = match self.sinks.iter().position(|s| s.index == found.index) {
            Some(s) => {
                if let Some(slot) = self.sinks.get_mut(s) {
                    *slot = found;
                }
                s
            }
            None => {
                self.sinks.push(found);
                self.sinks.len() - 1
            }
        };
        if let (Ok(c), Some(f)) = (objects.get_connector(id), self.sinks.get(sink)) {
            let mut c = c.lock().unwrap_or_else(|p| p.into_inner());
            c.driver_data.sink = Some(sink);
            fill_connector(&mut c, f, blob);
        }
        // A DisplayPort link is gone once the cable was out.
        if dp && self.running.is_some_and(|(_, s)| s == sink) {
            if let Some(surface) = self.active {
                log::info!(
                    "amdgpud: M1c2 hotplug: DP-{}: training the link again",
                    n + 1
                );
                let _ = self.modeset(mmio, surface);
            }
        }
    }
}

fn connector_sink(objects: &KmsObjects<AmdgpuAdapter>, id: KmsObjectId) -> Option<usize> {
    let c = objects.get_connector(id).ok()?;
    let c = c.lock().unwrap_or_else(|p| p.into_inner());
    c.driver_data.sink
}
