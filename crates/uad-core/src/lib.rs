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

fn data_dir(base: Option<PathBuf>) -> std::io::Result<PathBuf> {
    if let Some(dir) = PORTABLE_DIR.get() {
        return Ok(dir.clone());
    }
    let base = base.ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "Cannot find the user's data folder.",
        )
    })?;
    utils::setup_uad_dir(&base)
}

/// Create the data folders at startup, so that failures can be reported.
/// `CONFIG_DIR` and `CACHE_DIR` panic if they are first used while unavailable.
pub fn prepare_storage() -> std::io::Result<()> {
    data_dir(dirs::config_dir())?;
    data_dir(dirs::cache_dir())?;
    Ok(())
}

pub static CONFIG_DIR: LazyLock<PathBuf> =
    LazyLock::new(|| data_dir(dirs::config_dir()).expect("Can't set up config dir"));
pub static CACHE_DIR: LazyLock<PathBuf> =
    LazyLock::new(|| data_dir(dirs::cache_dir()).expect("Can't set up cache dir"));
