#![cfg_attr(all(target_os = "windows", not(debug_assertions)), windows_subsystem = "windows")]
#![allow(non_snake_case, non_camel_case_types, dead_code)]

#[cfg(not(target_os = "windows"))]
compile_error!("NiScroll currently supports Windows only.");

mod app;
mod engine;
mod scroller;
mod tray;
mod windows;

#[path = "tray-windows.rs"]
mod tray_windows;

fn main() {
    let _ = app::run();
}
