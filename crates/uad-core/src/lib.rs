#![allow(
    clippy::missing_panics_doc,
    clippy::missing_errors_doc,
    clippy::collapsible_if,
    clippy::uninlined_format_args,
    clippy::result_unit_err,
    reason = "Doc+style pedantic lints are out-of-scope for this pass"
)]

pub mod adb;
pub mod config;
pub mod save;
pub mod sync;
pub mod uad_lists;
pub mod update;
pub mod utils;

use std::path::PathBuf;
use std::sync::{LazyLock, OnceLock};

static PORTABLE_DIR: OnceLock<PathBuf> = OnceLock::new();

/// Select local storage at GUI startup, before any settings or logs are opened.
pub fn init_portable_storage() -> std::io::Result<()> {
    let mut dir = std::env::current_exe()?;
    dir.set_file_name("uad");
    std::fs::create_dir_all(&dir)?;
    PORTABLE_DIR.set(dir).expect("Storage already initialised");
    Ok(())
}

pub static CONFIG_DIR: LazyLock<PathBuf> = LazyLock::new(|| {
    PORTABLE_DIR.get().cloned().unwrap_or_else(|| {
        utils::setup_uad_dir(&dirs::config_dir().expect("Can't detect config dir"))
    })
});
pub static CACHE_DIR: LazyLock<PathBuf> = LazyLock::new(|| {
    PORTABLE_DIR.get().cloned().unwrap_or_else(|| {
        utils::setup_uad_dir(&dirs::cache_dir().expect("Can't detect cache dir"))
    })
});
