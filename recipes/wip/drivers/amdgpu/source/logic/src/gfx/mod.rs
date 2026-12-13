//! SI graphics engine (M4c): golden registers, constants and tiling setup,
//! the RLC, and the command processor (CP) with its PM4 packets.
//!
//! Chip setup: `regs`, `golden`, `config`, `tiling`.
//! Command processor: `pm4`, `rlc`, `cp`, `clearstate`.
pub mod clearstate;
pub mod config;
pub mod cp;
pub mod golden;
pub mod job;
pub mod pm4;
pub mod regs;
pub mod rlc;
pub mod tiling;
