use crate::tray::UiHandles;
use slint::{Timer, TimerMode};
use std::cell::RefCell;
use std::error::Error;
use std::time::Duration;
use tray_icon::menu::{Menu, MenuEvent, MenuItem};
use tray_icon::{TrayIcon, TrayIconBuilder};

/// macOS 菜单栏模板图标：72x72 纯黑轮廓 + 透明背景，配合 setTemplate(true) 由系统按浅色/深色菜单栏动态着色
const ICON_SIZE: u32 = 72;
const ICON_BYTES: &[u8] = include_bytes!("icon_macos_template_rgba.bin");

struct MacTrayState {
    _tray: TrayIcon,
    _timer: Timer,
}

thread_local! {
    static TRAY_STATE: RefCell<Option<MacTrayState>> = const { RefCell::new(None) };
}

/// macOS 要求 NSStatusBar / NSMenu 在主线程创建与更新：
/// - 菜单点击通过 MenuEvent::set_event_handler 即时投递到主事件循环（0 延迟）
/// - “当前程序”标签与辅助功能权限状态通过版本号守卫同步（空闲时零锁、零堆分配）
pub(crate) fn start(ui: UiHandles) -> Result<(), Box<dyn Error>> {
    let menu = Menu::new();
    let toggle_item = MenuItem::new("", false, None);
    let settings_item = MenuItem::new("设置 / Settings", true, None);
    let about_item = MenuItem::new("关于 / About", true, None);
    let exit_item = MenuItem::new("退出 / Exit", true, None);
    let _ = menu.append_items(&[&toggle_item, &settings_item, &about_item, &exit_item]);

    let toggle_id = toggle_item.id().clone();
    let settings_id = settings_item.id().clone();
    let about_id = about_item.id().clone();
    let exit_id = exit_item.id().clone();

    let ui_ev = ui.clone();
    MenuEvent::set_event_handler(Some(move |event: MenuEvent| {
        if crate::engine::should_exit() {
            return;
        }
        if event.id == toggle_id {
            if !crate::macos::is_accessibility_trusted() {
                crate::macos::open_accessibility_settings();
            } else if let Some(app) = crate::macos::last_scrolled_app() {
                crate::engine::config().toggle_app(&app);
                ui_ev.sync_settings_if_open();
            }
        } else if event.id == settings_id {
            ui_ev.show_settings();
        } else if event.id == about_id {
            ui_ev.show_about();
        } else if event.id == exit_id {
            crate::engine::request_exit();
            let _ = slint::quit_event_loop();
        }
    }));

    let mut builder = TrayIconBuilder::new()
        .with_tooltip("NiScroll")
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(true)
        .with_icon_as_template(true);

    if ICON_BYTES.len() == (ICON_SIZE * ICON_SIZE * 4) as usize {
        if let Ok(icon) = tray_icon::Icon::from_rgba(ICON_BYTES.to_vec(), ICON_SIZE, ICON_SIZE) {
            builder = builder.with_icon(icon);
        }
    }

    let tray = builder.build()?;

    // 初始同步一次菜单文案
    let sync_toggle_label = {
        let toggle_item = toggle_item.clone();
        let shown: RefCell<(bool, Option<String>, bool, bool)> = RefCell::new((true, None, false, false));
        let initialized: RefCell<bool> = RefCell::new(false);
        move || {
            let cfg = crate::engine::config();
            let trusted = crate::macos::is_accessibility_trusted();
            let zh = cfg.is_zh();
            let app = if trusted { crate::macos::last_scrolled_app() } else { None };
            let excluded = app.as_deref().map(|a| cfg.is_app_excluded(a)).unwrap_or(false);
            let state = (trusted, app.clone(), excluded, zh);
            let mut prev = shown.borrow_mut();
            let mut init = initialized.borrow_mut();
            if !*init || *prev != state {
                if !trusted {
                    toggle_item.set_text(if zh {
                        "未授予辅助功能权限（点击前往授权）"
                    } else {
                        "Accessibility permission required (click to grant)"
                    });
                    toggle_item.set_enabled(true);
                } else {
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
                }
                *prev = state;
                *init = true;
            }
        }
    };
    sync_toggle_label();

    let last_state = RefCell::new((
        crate::macos::last_scrolled_app_gen(),
        crate::engine::config().generation(),
        crate::macos::is_accessibility_trusted(),
    ));
    let ui_poll = ui.clone();
    let timer = Timer::default();
    timer.start(TimerMode::Repeated, Duration::from_millis(400), move || {
        if crate::engine::should_exit() {
            return;
        }
        let trusted = crate::macos::is_accessibility_trusted();
        let cur = (
            crate::macos::last_scrolled_app_gen(),
            crate::engine::config().generation(),
            trusted,
        );
        let mut prev = last_state.borrow_mut();
        if *prev == cur {
            return;
        }
        let trust_changed = prev.2 != cur.2;
        *prev = cur;
        sync_toggle_label();
        if trust_changed {
            ui_poll.sync_settings_if_open();
        }
    });

    TRAY_STATE.with(|cell| {
        *cell.borrow_mut() = Some(MacTrayState {
            _tray: tray,
            _timer: timer,
        });
    });

    Ok(())
}
