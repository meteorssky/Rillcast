// GUI subsystem: no console window for the desktop app. CLI modes attach one on demand.
#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]

#[cfg(any(windows, test))]
mod app_state;
#[cfg(any(windows, test))]
mod auth;
#[cfg(windows)]
mod console;
#[cfg(any(windows, test))]
mod env;
#[cfg(any(windows, test))]
mod g0;
#[cfg(any(windows, test))]
mod hls_backend;
#[cfg(any(windows, test))]
mod logger;
#[cfg(any(windows, test))]
mod mvp;
#[cfg(any(windows, test))]
mod notifications;
#[cfg(any(windows, test))]
mod playback;
#[cfg(any(windows, test))]
mod proxy;
#[cfg(any(windows, test))]
mod settings;
#[cfg(any(windows, test))]
mod streamlink_config;
#[cfg(any(windows, test))]
mod twitch_account;
#[cfg(any(windows, test))]
mod vod;
#[cfg(any(windows, test))]
mod watchdog;

#[cfg(windows)]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let exe_dir = std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.to_path_buf()));
    let has_portable_marker = exe_dir
        .as_deref()
        .is_some_and(|d| d.join("portable.txt").is_file() || d.join("data").is_dir());

    if args.as_slice() == ["--mvp"]
        || args.as_slice() == ["--portable"]
        || (args.is_empty() && has_portable_marker)
    {
        let portable = args.as_slice() == ["--portable"] || has_portable_marker;
        return mvp::run_mvp(portable, exe_dir.as_deref());
    }

    console::attach_for_cli();
    let mode = g0::G0Mode::from_args(&args)?;
    g0::run_g0(mode)
}

#[cfg(not(windows))]
fn main() {
    eprintln!("The Rillcast desktop app requires Windows.");
}
