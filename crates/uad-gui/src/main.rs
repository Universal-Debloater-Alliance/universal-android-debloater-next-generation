#![windows_subsystem = "windows"]

use fern::{
    FormatCallback,
    colors::{Color, ColoredLevelConfig},
};
use log::Record;
use std::sync::LazyLock;
use std::{fmt::Arguments, fs::OpenOptions, path::PathBuf};
use uad_core::utils::setup_uad_dir;

use uad_gui::gui::UadGui;

static CACHE_DIR: LazyLock<PathBuf> =
    LazyLock::new(|| setup_uad_dir(&dirs::cache_dir().expect("Can't detect cache dir")));

/// Log target of panics, so that the terminal output can leave them out.
const PANIC_TARGET: &str = "panic";

fn main() -> iced::Result {
    // Safety: This function is safe to call in a single-threaded program.
    // The exact requirement is: you must ensure that there are no other threads concurrently writing or
    // reading(!) the environment through functions or global variables other than the ones in this module.
    unsafe {
        // Force WGPU/Iced to use discrete GPU to prevent crashes on PCs with two GPUs.
        // See #848 and related pull 850.
        std::env::set_var("WGPU_POWER_PREF", "high");

        // Prefer DX12 on Windows: buggy vendor Vulkan drivers (e.g. old amdvlk64.dll) segfault
        // inside the driver, which no wgpu/iced fallback can catch. Users can still override it.
        #[cfg(target_os = "windows")]
        if std::env::var_os("WGPU_BACKEND").is_none() {
            std::env::set_var("WGPU_BACKEND", "dx12");
        }
    }

    setup_logger().expect("setup logging");
    log_panics(|message| log::error!(target: PANIC_TARGET, "{message}"));
    UadGui::start()
}

/// Sets up logging to a new file in `CACHE_DIR"/uadng.log"`
/// Also attaches the terminal on Windows machines
/// '''
/// match `setup_logger().expect("Error` setting up logger")
/// '''
fn setup_logger() -> Result<(), fern::InitError> {
    #[cfg(target_os = "windows")]
    {
        attach_windows_console();
    }

    let colors = ColoredLevelConfig::new().info(Color::Green);

    let make_formatter = |use_colors: bool| {
        move |out: FormatCallback, message: &Arguments, record: &Record| {
            out.finish(format_args!(
                "{} {} [{}:{}] {}",
                chrono::Local::now().format("%Y-%m-%d %H:%M:%S"),
                if use_colors {
                    format!("{:5}", colors.color(record.level()))
                } else {
                    format!("{:5}", record.level().to_string())
                },
                record.file().unwrap_or("?"),
                record.line().map_or_else(String::new, |l| l.to_string()),
                message
            ));
        }
    };

    let default_log_level = log::LevelFilter::Warn;
    let log_file = OpenOptions::new()
        .create(true)
        .append(true)
        .truncate(false)
        .open(CACHE_DIR.join("uadng.log"))?;

    let file_dispatcher = fern::Dispatch::new()
        .format(make_formatter(false))
        .level(default_log_level)
        // Rust compiler makes module names use _ instead of -
        .level_for("uad_gui", log::LevelFilter::Debug)
        .chain(log_file);

    let stdout_dispatcher = fern::Dispatch::new()
        .format(make_formatter(true))
        .level(default_log_level)
        // Rust compiler makes module names use _ instead of -
        .level_for("uad_gui", log::LevelFilter::Warn)
        // The default panic hook already prints them to stderr
        .level_for(PANIC_TARGET, log::LevelFilter::Off)
        .chain(std::io::stdout());

    fern::Dispatch::new()
        .chain(stdout_dispatcher)
        .chain(file_dispatcher)
        .apply()?;

    Ok(())
}

/// Passes the message of every panic to `log`, whichever thread it happens in:
/// the panic hook is global to the process.
///
/// The previous hook still runs, and runs first, so what it prints to the
/// terminal doesn't depend on `log` working.
fn log_panics(log: impl Fn(&str) + Send + Sync + 'static) {
    let previous_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        previous_hook(info);

        let thread = std::thread::current();
        let name = thread.name().unwrap_or("<unnamed>");
        log(&format!("thread '{name}' {info}"));
    }));
}

/// (Windows) Allow the application to display logs to the terminal
/// regardless if it was compiled with `windows_subsystem = "windows"`.
///
/// This is excluded on non-Windows targets.
#[cfg(target_os = "windows")]
fn attach_windows_console() {
    use win32console::console::WinConsole;

    const ATTACH_PARENT_PROCESS: u32 = 0xFFFF_FFFF;
    let _ = WinConsole::attach_console(ATTACH_PARENT_PROCESS);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    #[test]
    fn init_logger() {
        match setup_logger() {
            Ok(()) => (),
            Err(error) => panic!("Error: {error}"),
        }
    }

    #[test]
    fn log_panics_of_all_threads() {
        fn panic_in_thread(name: &str, f: fn()) {
            let thread = std::thread::Builder::new().name(name.to_string());
            assert!(thread.spawn(f).unwrap().join().is_err());
        }

        let (log_tx, log_rx) = mpsc::channel();
        let (previous_tx, previous_rx) = mpsc::channel();

        let original_hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            let _ = previous_tx.send(info.to_string());
        }));
        log_panics(move |message| {
            let _ = log_tx.send(message.to_string());
        });
        panic_in_thread("literal", || panic!("static message"));
        panic_in_thread("formatted", || panic!("code {}", std::process::id()));
        // This also drops the senders, which ends the iterators below
        std::panic::set_hook(original_hook);

        let logged: Vec<String> = log_rx.iter().collect();
        let previous: Vec<String> = previous_rx.iter().collect();
        for (thread, message) in [
            ("literal", "static message".to_string()),
            ("formatted", format!("code {}", std::process::id())),
        ] {
            let entry = logged
                .iter()
                .find(|entry| entry.starts_with(&format!("thread '{thread}' panicked at ")))
                .unwrap_or_else(|| panic!("panic of `{thread}` not in {logged:?}"));
            assert!(entry.contains("main.rs:"), "no location in {entry:?}");
            assert!(entry.ends_with(&message), "no message in {entry:?}");
            assert!(previous.iter().any(|info| info.ends_with(&message)));
        }
    }
}
