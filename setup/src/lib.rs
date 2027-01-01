pub mod associations;
#[cfg(any(target_os = "macos", target_os = "linux"))]
pub mod command;
#[cfg(any(target_os = "macos", target_os = "linux", windows))]
pub mod fonts;
#[cfg(unix)]
pub mod mode;
pub mod places;
pub mod record;
pub mod tools;

use std::path::PathBuf;

pub fn acord_dir() -> PathBuf {
    std::env::home_dir().expect("the user has a home directory for ~/.acord").join(".acord")
}
