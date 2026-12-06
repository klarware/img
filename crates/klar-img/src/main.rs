#![cfg_attr(target_os = "windows", windows_subsystem = "windows")]

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;
use klar_img_core::{Viewer, diag};

#[cfg(target_os = "windows")]
fn attach_parent_console_if_needed() {
    let needs_console = std::env::args_os()
        .skip(1)
        .any(|arg| matches!(arg.to_str(), Some("--help" | "-h" | "--version" | "-V")));
    if needs_console {
        const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
        unsafe extern "system" {
            fn AttachConsole(dw_process_id: u32) -> i32;
        }
        // SAFETY: Standard Win32 kernel32 call; returns 0 if no parent console exists.
        unsafe {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

#[derive(Debug, Parser)]
#[command(
    name = "klar-img",
    version,
    about = "Klar Img — clean, fast, cross-platform image viewer"
)]
struct Cli {
    /// Disable diagnostic file logging
    #[arg(long)]
    no_log: bool,

    /// Write diagnostic logs to a custom path
    #[arg(long, value_name = "PATH")]
    log: Option<PathBuf>,

    /// Optional image file to open
    file: Option<PathBuf>,
}

fn main() -> ExitCode {
    #[cfg(target_os = "windows")]
    attach_parent_console_if_needed();

    let cli = Cli::parse();

    if !cli.no_log
        && let Some(log_path) = cli.log.or_else(diag::default_log_path)
    {
        let _ = diag::init(&log_path);
        diag::info(&format!(
            "startup version={} os={}",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS
        ));
    }

    let mut viewer = Viewer::new();
    if let Some(path) = cli.file
        && let Err(e) = viewer.open(&path)
    {
        diag::error(&format!("startup open failed '{}': {e}", path.display()));
        eprintln!("klar-img: failed to open '{}': {e}", path.display());
        return ExitCode::FAILURE;
    }

    if let Err(e) = klar_img_gui::run(viewer) {
        diag::error(&format!("gui exited with error: {e}"));
        eprintln!("klar-img: {e}");
        return ExitCode::FAILURE;
    }

    diag::info("clean exit");
    ExitCode::SUCCESS
}
