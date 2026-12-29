pub mod config;
pub mod detect;
pub mod discovery;
pub mod error;
pub mod identity;
pub mod launcher;
pub mod limits;
pub mod model;
pub mod ops;
pub mod paths;
pub mod process;
pub mod secrets;
mod windows;

pub use error::{Error, Result};
pub use model::*;
pub use ops::Workspace;
pub use windows::CloseOutcome;
#[cfg(windows)]
pub mod taskbar;
