//! GMC v6 (SI memory controller): MC address layout, VM sizing and the
//! register programming of gmc_v6_0.c, the MC microcode upload and the
//! bring-up setup, as pure functions (M2).
pub mod fault;
pub mod gart;
pub mod hw_init;
mod layout;
pub mod mc_ucode;
pub mod program;
pub mod regs;
pub mod setup;
pub mod table_pool;

pub use layout::{
    fb_location_value, mc_layout, vm_config, vram_base_from_fb_location, LayoutError, McInputs,
    McLayout, VmConfig, AGP_DISABLED_START, GART_SIZE_DEFAULT, GART_SIZE_PITCAIRN, MC_MASK,
};
