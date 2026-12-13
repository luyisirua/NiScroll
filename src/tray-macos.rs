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

/// macOS 要求 NSStatusBar / NSMenu 在主线程创建与更新，因此通过 Slint 主线程 Timer 驱动
pub(crate) fn start(ui: UiHandles) -> Result<(), Box<dyn Error>> {
    let menu = Menu::new();
    let toggle_item = MenuItem::new("", false, None);
    let settings_item = MenuItem::new("设置 / Settings", true, None);
    let about_item = MenuItem::new("关于 / About", true, None);
    let exit_item = MenuItem::new("退出 / Exit", true, None);
    let _ = menu.append_items(&[&toggle_item, &settings_item, &about_item, &exit_item]);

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
    let shown = RefCell::new((None::<String>, false, false));

    let timer = Timer::default();
    timer.start(TimerMode::Repeated, Duration::from_millis(100), move || {
        if crate::engine::should_exit() {
            return;
        }

        // 同步“当前程序”菜单项
        {
            let cfg = crate::engine::config();
            let app = crate::macos::last_scrolled_app();
            let excluded = app.as_deref().map(|a| cfg.is_app_excluded(a)).unwrap_or(false);
            let zh = cfg.is_zh();
            let state = (app.clone(), excluded, zh);
            let mut prev = shown.borrow_mut();
            if *prev != state {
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
                *prev = state;
            }
        }

        let receiver = MenuEvent::receiver();
        while let Ok(event) = receiver.try_recv() {
            if event.id == toggle_item.id() {
                if let Some(app) = crate::macos::last_scrolled_app() {
                    crate::engine::config().toggle_app(&app);
                    let cfg = ui.config.clone();
                    let _ = ui.settings.upgrade_in_event_loop(move |win| {
                        crate::tray::sync_settings(&win, &cfg);
                    });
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
    });

    TRAY_STATE.with(|cell| {
        *cell.borrow_mut() = Some(MacTrayState {
            _tray: tray,
            _timer: timer,
        });
    });

    Ok(())
}
