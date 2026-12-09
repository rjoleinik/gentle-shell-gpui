//! OS integration: the single-instance guard, the agents' command shims,
//! the user's `gsd` command, the Dock/window icons, the installed code
//! editors and web browsers, the window's display server on Linux, the power
//! state, the GPU's utilization, whether a terminal's shell is idle, the
//! system's trash and video decoding for backdrops.

pub mod browsers;
#[cfg(any(target_os = "linux", test))]
pub mod desktop_entry;
pub mod display;
pub mod font_metadata;
pub mod gpu;
pub mod gsd;
pub mod icons;
pub mod ides;
pub mod instance;
pub mod power;
pub mod shell_idle;
pub mod shims;
pub mod trash;
pub mod video;
