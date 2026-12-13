//! Firmware files, as the recipe installs them from linux-firmware. Only
//! reading happens here; amdgpu-logic validates the contents.
use std::fs::File;
use std::io::Read;
use std::path::PathBuf;

/// Where the recipe installs `amdgpu/*.bin` (Linux: /lib/firmware/amdgpu).
pub const DIR: &str = "/usr/lib/firmware/amdgpu";
/// Largest firmware file read (SI MC images are ~32 KiB).
const MAX_BYTES: u64 = 1 << 20;

/// Read `DIR/name`, at most [`MAX_BYTES`].
pub fn read(name: &str) -> Result<Vec<u8>, String> {
    let path = PathBuf::from(DIR).join(name);
    let file = File::open(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut data = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut data)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if data.len() as u64 > MAX_BYTES {
        return Err(format!("{}: larger than {MAX_BYTES} bytes", path.display()));
    }
    Ok(data)
}
