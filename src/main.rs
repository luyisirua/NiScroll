#![cfg_attr(all(target_os = "windows", not(debug_assertions)), windows_subsystem = "windows")]
#![allow(non_snake_case, non_camel_case_types, dead_code)]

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
    let _ = app::run();
}
