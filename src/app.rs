use crate::engine::{self, ScrollConfig};
use crate::tray::{AboutWindow, SettingsWindow, UiHandles};
use slint::ComponentHandle;
use std::cell::{Cell, RefCell};
use std::error::Error;
use std::sync::Arc;

thread_local! {
    static SETTINGS_WIN: RefCell<Option<SettingsWindow>> = const { RefCell::new(None) };
    static ABOUT_WIN: RefCell<Option<AboutWindow>> = const { RefCell::new(None) };
    static SETTINGS_GEN: Cell<u64> = const { Cell::new(0) };
    static ABOUT_GEN: Cell<u64> = const { Cell::new(0) };
}

#[cfg(target_os = "macos")]
fn init_macos_font() {
    // macOS 15+ 将 PingFang.ttc 移入 AssetsV2，fontique 默认只扫 /System/Library/Fonts
    // 会导致中文回退失败显示方框；启动前显式指定系统内建中文字体给 Slint
    if std::env::var_os("SLINT_DEFAULT_FONT").is_none() {
        for candidate in [
            "/System/Library/Fonts/Hiragino Sans GB.ttc",
            "/System/Library/Fonts/STHeiti Medium.ttc",
            "/System/Library/Fonts/STHeiti Light.ttc",
            "/System/Library/Fonts/PingFang.ttc",
        ] {
            if std::path::Path::new(candidate).exists() {
                std::env::set_var("SLINT_DEFAULT_FONT", candidate);
                break;
            }
        }
    }
}

fn close_settings(cfg: Arc<ScrollConfig>, hide_now: bool) {
    cfg.flush_to_disk();
    let gen = SETTINGS_GEN.with(|g| g.get());
    if hide_now {
        SETTINGS_WIN.with(|cell| {
            if let Some(win) = cell.borrow().as_ref() {
                let _ = win.hide();
            }
        });
    }
    // 关闭后销毁窗口实例与底层渲染表面，彻底避免 macOS/winit/femtovg 二次 hide->show 导致的画面停滞与交互错位
    let _ = slint::invoke_from_event_loop(move || {
        if SETTINGS_GEN.with(|g| g.get()) == gen {
            SETTINGS_WIN.with(|cell| {
                *cell.borrow_mut() = None;
            });
        }
    });
}

fn close_about(hide_now: bool) {
    let gen = ABOUT_GEN.with(|g| g.get());
    if hide_now {
        ABOUT_WIN.with(|cell| {
            if let Some(win) = cell.borrow().as_ref() {
                let _ = win.hide();
            }
        });
    }
    let _ = slint::invoke_from_event_loop(move || {
        if ABOUT_GEN.with(|g| g.get()) == gen {
            ABOUT_WIN.with(|cell| {
                *cell.borrow_mut() = None;
            });
        }
    });
}

pub(crate) fn sync_open_settings(cfg: &ScrollConfig) {
    SETTINGS_WIN.with(|cell| {
        if let Some(win) = cell.borrow().as_ref() {
            crate::tray::sync_settings(win, cfg);
        }
    });
}

pub(crate) fn open_settings(config: Arc<ScrollConfig>) {
    SETTINGS_GEN.with(|g| g.set(g.get().wrapping_add(1)));
    let already_open = SETTINGS_WIN.with(|cell| {
        if let Some(win) = cell.borrow().as_ref() {
            crate::tray::sync_settings(win, &config);
            let _ = win.show();
            true
        } else {
            false
        }
    });
    if already_open {
        #[cfg(target_os = "macos")]
        crate::macos::activate_app();
        return;
    }

    let Ok(settings) = SettingsWindow::new() else {
        return;
    };

    {
        let cfg = config.clone();
        settings.window().on_close_requested(move || {
            close_settings(cfg.clone(), false);
            slint::CloseRequestResponse::HideWindow
        });
    }

    crate::tray::sync_settings(&settings, &config);

    {
        let cfg = config.clone();
        let weak = settings.as_weak();
        settings.on_lang_selected(move |val| {
            let v = val == "简体中文";
            cfg.update(|s| s.is_zh = v);
            ABOUT_WIN.with(|cell| {
                if let Some(win) = cell.borrow().as_ref() {
                    win.set_is_zh(v);
                }
            });
            let c = cfg.clone();
            let _ = weak.upgrade_in_event_loop(move |win| crate::tray::sync_settings(&win, &c));
        });
    }
    {
        settings.on_auto_start_changed(move |v| {
            #[cfg(target_os = "windows")]
            crate::windows::set_autostart_enabled(v);
            #[cfg(target_os = "macos")]
            crate::macos::set_autostart_enabled(v);
        });
    }
    {
        settings.on_open_accessibility_settings(move || {
            #[cfg(target_os = "macos")]
            crate::macos::open_accessibility_settings();
        });
    }

    macro_rules! bind {
        ($cb:ident, |$s:ident, $v:ident| $body:expr) => {{
            let cfg = config.clone();
            settings.$cb(move |$v| cfg.update(|$s| $body));
        }};
    }
    bind!(on_smooth_enabled_changed, |s, v| s.smooth_enabled = v);
    bind!(on_step_px_changed, |s, v| s.step_px = v as f64);
    bind!(on_animation_ms_changed, |s, v| s.animation_ms = v as f64);
    bind!(on_accel_delta_ms_changed, |s, v| s.accel_delta_ms = v as f64);
    bind!(on_accel_max_changed, |s, v| s.accel_max = v as f64);
    bind!(on_tail_head_ratio_changed, |s, v| s.tail_head_ratio = v as f64);
    bind!(on_easing_changed, |s, v| s.easing = v);
    bind!(on_shift_horizontal_changed, |s, v| s.shift_horizontal = v);
    bind!(on_horizontal_smooth_changed, |s, v| s.horizontal_smooth = v);
    bind!(on_reverse_vertical_changed, |s, v| s.reverse_vertical = v);
    bind!(on_reverse_horizontal_changed, |s, v| s.reverse_horizontal = v);
    bind!(on_reverse_trackpad_changed, |s, v| s.reverse_trackpad = v);
    bind!(on_reverse_mouse_changed, |s, v| s.reverse_mouse = v);

    {
        let cfg = config.clone();
        let weak = settings.as_weak();
        settings.on_builtin_exclusions_changed(move |v| {
            cfg.update(|s| s.builtin_exclusions = v);
            let c = cfg.clone();
            let _ = weak.upgrade_in_event_loop(move |win| crate::tray::sync_settings(&win, &c));
        });
    }
    {
        let cfg = config.clone();
        let weak = settings.as_weak();
        settings.on_launchpad_smooth_changed(move |v| {
            cfg.update(|s| s.set_launchpad_smooth(v));
            let c = cfg.clone();
            let _ = weak.upgrade_in_event_loop(move |win| crate::tray::sync_settings(&win, &c));
        });
    }
    {
        let cfg = config.clone();
        let weak = settings.as_weak();
        settings.on_excluded_apps_changed(move |v| {
            cfg.update(|s| s.excluded_apps = engine::parse_app_list(&v));
            let lp = cfg.read(|s| s.is_launchpad_smooth());
            let _ = weak.upgrade_in_event_loop(move |win| win.set_launchpad_smooth(lp));
        });
    }
    {
        let cfg = config.clone();
        let weak = settings.as_weak();
        settings.on_clear_included_apps(move || {
            cfg.clear_included_apps();
            let c = cfg.clone();
            let _ = weak.upgrade_in_event_loop(move |win| crate::tray::sync_settings(&win, &c));
        });
    }
    {
        let cfg = config.clone();
        let weak = settings.as_weak();
        settings.on_reset_defaults(move || {
            cfg.reset_defaults();
            let c = cfg.clone();
            let _ = weak.upgrade_in_event_loop(move |win| crate::tray::sync_settings(&win, &c));
        });
    }
    {
        let cfg = config.clone();
        settings.on_open_about(move || {
            open_about(cfg.clone());
        });
    }
    {
        let cfg = config.clone();
        settings.on_request_close(move || {
            close_settings(cfg.clone(), true);
        });
    }

    let _ = settings.show();
    SETTINGS_WIN.with(|cell| {
        *cell.borrow_mut() = Some(settings);
    });
    #[cfg(target_os = "macos")]
    crate::macos::activate_app();
}

pub(crate) fn open_about(config: Arc<ScrollConfig>) {
    ABOUT_GEN.with(|g| g.set(g.get().wrapping_add(1)));
    let already_open = ABOUT_WIN.with(|cell| {
        if let Some(win) = cell.borrow().as_ref() {
            win.set_is_zh(config.is_zh());
            let _ = win.show();
            true
        } else {
            false
        }
    });
    if already_open {
        #[cfg(target_os = "macos")]
        crate::macos::activate_app();
        return;
    }

    let Ok(about) = AboutWindow::new() else {
        return;
    };
    about.set_is_macos(cfg!(target_os = "macos"));
    about.set_is_zh(config.is_zh());
    about.set_version(env!("CARGO_PKG_VERSION").into());
    about.window().on_close_requested(|| {
        close_about(false);
        slint::CloseRequestResponse::HideWindow
    });
    about.on_request_close(|| {
        close_about(true);
    });

    let _ = about.show();
    ABOUT_WIN.with(|cell| {
        *cell.borrow_mut() = Some(about);
    });
    #[cfg(target_os = "macos")]
    crate::macos::activate_app();
}

pub(crate) fn run() -> Result<(), Box<dyn Error>> {
    #[cfg(target_os = "windows")]
    if !crate::windows::acquire_single_instance() {
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    if !crate::macos::acquire_single_instance() {
        return Ok(());
    }

    #[cfg(target_os = "macos")]
    init_macos_font();

    let config = Arc::new(ScrollConfig::new());
    engine::init_config(config.clone());

    #[cfg(target_os = "windows")]
    crate::windows::start_engine();
    #[cfg(target_os = "macos")]
    crate::macos::start_engine();

    let ui = UiHandles { config: config.clone() };
    let show_settings_on_start = std::env::args().any(|a| a == "--show-settings");
    let start_cfg = config.clone();

    // 必须先初始化 Slint 后端平台，才能在尚未创建任何窗口时向事件循环投递回调；
    // 否则 invoke_from_event_loop 会直接返回 NoEventLoopProvider 导致启动即退出
    slint::BackendSelector::new().select()?;

    slint::invoke_from_event_loop(move || {
        if let Err(e) = crate::tray::start(ui) {
            eprintln!("Failed to initialize tray: {e}");
        }
        if show_settings_on_start {
            open_settings(start_cfg);
        }
    })?;

    slint::run_event_loop_until_quit()?;

    SETTINGS_WIN.with(|cell| { *cell.borrow_mut() = None; });
    ABOUT_WIN.with(|cell| { *cell.borrow_mut() = None; });
    config.flush_to_disk();
    engine::request_exit();
    #[cfg(target_os = "windows")]
    crate::windows::request_exit();
    #[cfg(target_os = "macos")]
    crate::macos::request_exit();
    Ok(())
}
