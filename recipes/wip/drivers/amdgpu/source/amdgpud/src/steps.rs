//! Named bring-up steps: each logs `amdgpud: <milestone> step <name>: ok`,
//! or `... FAILED: <reason>` at ERROR level and exits (tools/vfio-gpu-test.sh
//! stops on that line).
use std::process;

use amdgpu_logic::step::{run_steps, PollTimeout, RegStep};

use crate::mmio::Mmio;

pub type StepResult<T> = Result<T, String>;

/// Run one named step of `milestone`: log `ok`, or `FAILED` and exit.
pub fn step<T>(milestone: &str, name: &str, f: impl FnOnce() -> StepResult<T>) -> T {
    match f() {
        Ok(v) => {
            log::info!("amdgpud: {milestone} step {name}: ok");
            v
        }
        Err(reason) => {
            log::error!("amdgpud: {milestone} step {name}: FAILED: {reason}");
            log::error!("amdgpud: {milestone} stopped at {name}; remaining steps skipped");
            process::exit(1);
        }
    }
}

pub(crate) fn describe(t: &PollTimeout) -> String {
    format!(
        "reg {:#06x} & {:#010x} != {:#010x} after {} us (last {:#010x})",
        t.poll.reg, t.poll.mask, t.poll.value, t.poll.timeout_us, t.last
    )
}

/// Run register steps; timed-out warning polls are logged under `label`
/// (e.g. "M2 mc-idle"), a failing poll becomes the step's error.
pub fn run_logged(mmio: &mut Mmio, label: &str, steps: &[RegStep]) -> StepResult<()> {
    let warnings = run_steps(mmio, steps).map_err(|t| format!("timeout: {}", describe(&t)))?;
    for t in &warnings {
        log::warn!(
            "amdgpud: {label}: step {} timed out: {}",
            t.index,
            describe(t)
        );
    }
    Ok(())
}
