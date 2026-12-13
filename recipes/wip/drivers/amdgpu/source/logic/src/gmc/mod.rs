//! GMC v6 (SI memory controller): MC address layout, VM sizing and the
//! register programming of gmc_v6_0.c, as pure functions (M2).
mod layout;
pub mod program;
pub mod regs;

pub use layout::{
    fb_location_value, mc_layout, vm_config, vram_base_from_fb_location, LayoutError, McInputs,
    McLayout, VmConfig, AGP_DISABLED_START, GART_SIZE_DEFAULT, GART_SIZE_PITCAIRN, MC_MASK,
};
