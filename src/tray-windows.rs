#![allow(non_snake_case, non_camel_case_types)]

use crate::tray::UiHandles;
use std::error::Error;
use std::ffi::c_void;
use std::mem;
use std::ptr;

const ICON_BYTES: &[u8] = include_bytes!("icon_rgba.bin");
const PM_REMOVE: u32 = 0x0001;
const QS_ALLINPUT: u32 = 0x04FF;

#[allow(dead_code)]
#[repr(C)]
struct MSG {
    hwnd: *mut c_void,
    message: u32,
    w_param: usize,
    l_param: isize,
    time: u32,
    pt_x: i32,
    pt_y: i32,
    l_private: u32,
}

#[link(name = "user32")]
unsafe extern "system" {
    fn PeekMessageA(lp_msg: *mut MSG, h_wnd: *mut c_void, min: u32, max: u32, remove: u32) -> i32;
    fn TranslateMessage(lp_msg: *const MSG) -> i32;
    fn DispatchMessageA(lp_msg: *const MSG) -> isize;
    fn MsgWaitForMultipleObjects(count: u32, handles: *const *mut c_void, wait_all: i32, ms: u32, wake_mask: u32) -> u32;
}

pub(crate) fn start(ui: UiHandles) -> Result<(), Box<dyn Error>> {
    std::thread::Builder::new()
        .name("niscroll-tray".into())
        .spawn(move || {
            use tray_icon::menu::{Menu, MenuEvent, MenuItem};
            use tray_icon::TrayIconBuilder;

            let menu = Menu::new();
            let toggle_item = MenuItem::new("", false, None);
            let settings_item = MenuItem::new("设置 / Settings", true, None);
            let about_item = MenuItem::new("关于 / About", true, None);
            let exit_item = MenuItem::new("退出 / Exit", true, None);
            let _ = menu.append_items(&[&toggle_item, &settings_item, &about_item, &exit_item]);
            let mut shown: (Option<String>, bool, bool) = (None, false, false);
            let mut initialized = false;
            let mut last_gens: (u64, u64) = (u64::MAX, u64::MAX);

            let mut builder = TrayIconBuilder::new()
                .with_tooltip("NiScroll")
                .with_menu(Box::new(menu))
                .with_menu_on_left_click(true);

            if ICON_BYTES.len() == 32 * 32 * 4 {
                if let Ok(icon) = tray_icon::Icon::from_rgba(ICON_BYTES.to_vec(), 32, 32) {
                    builder = builder.with_icon(icon);
                }
            }

            let Ok(_tray) = builder.build() else {
                return;
            };

            let receiver = MenuEvent::receiver();
            let mut msg: MSG = unsafe { mem::zeroed() };

            loop {
                if crate::engine::should_exit() {
                    break;
                }

                unsafe {
                    while PeekMessageA(&mut msg, ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                        TranslateMessage(&msg);
                        DispatchMessageA(&msg);
                    }
                }

                // 双原子版本号守卫：仅在目标程序或配置变更时同步托盘菜单文案
                let cur_gens = (
                    crate::windows::last_scrolled_app_gen(),
                    crate::engine::config().generation(),
                );
                if !initialized || cur_gens != last_gens {
                    last_gens = cur_gens;
                    let cfg = crate::engine::config();
                    let app = crate::windows::last_scrolled_app();
                    let excluded = app.as_deref().map(|a| cfg.is_app_excluded(a)).unwrap_or(false);
                    let zh = cfg.is_zh();
                    let state = (app.clone(), excluded, zh);
                    if !initialized || state != shown {
                        match &app {
                            Some(a) => {
                                let text = match (zh, excluded) {
                                    (true, false) => format!("对 {a} 禁用平滑"),
                                    (true, true) => format!("对 {a} 恢复平滑"),
                                    (false, false) => format!("Disable smoothing for {a}"),
                                    (false, true) => format!("Enable smoothing for {a}"),
                                };
                                toggle_item.set_text(text);
                                toggle_item.set_enabled(true);
                            }
                            None => {
                                toggle_item.set_text(if zh {
                                    "当前程序：先滚动一次滚轮"
                                } else {
                                    "Scroll once over an app first"
                                });
                                toggle_item.set_enabled(false);
                            }
                        }
                        shown = state;
                        initialized = true;
                    }
                }

                while let Ok(event) = receiver.try_recv() {
                    if event.id == toggle_item.id() {
                        if let Some(app) = crate::windows::last_scrolled_app() {
                            crate::engine::config().toggle_app(&app);
                            ui.sync_settings_if_open();
                        }
                    } else if event.id == settings_item.id() {
                        ui.show_settings();
                    } else if event.id == about_item.id() {
                        ui.show_about();
                    } else if event.id == exit_item.id() {
                        crate::engine::request_exit();
                        let _ = slint::quit_event_loop();
                        return;
                    }
                }

                unsafe {
                    MsgWaitForMultipleObjects(0, ptr::null(), 0, 50, QS_ALLINPUT);
                }
            }
        })?;

    Ok(())
}
