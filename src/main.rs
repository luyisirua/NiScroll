#![cfg_attr(all(target_os = "windows", not(debug_assertions)), windows_subsystem = "windows")]

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
compile_error!("NiScroll currently supports Windows and macOS.");

mod app;
mod engine;
mod scroller;
mod tray;

#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "windows")]
#[path = "tray-windows.rs"]
mod tray_windows;

#[cfg(target_os = "macos")]
#[path = "tray-macos.rs"]
mod tray_macos;

fn main() {
    if let Err(e) = app::run() {
        eprintln!("NiScroll error: {e}");
        std::process::exit(1);
    }
}
