use crate::engine::{self, ScrollConfig};
use crate::tray::{AboutWindow, SettingsWindow, UiHandles};
use slint::ComponentHandle;
use std::error::Error;
use std::sync::Arc;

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

pub(crate) fn run() -> Result<(), Box<dyn Error>> {
    #[cfg(target_os = "macos")]
    init_macos_font();

    let config = Arc::new(ScrollConfig::new());
    engine::init_config(config.clone());

    #[cfg(target_os = "windows")]
    crate::windows::start_engine();
    #[cfg(target_os = "macos")]
    crate::macos::start_engine();

    let settings = SettingsWindow::new()?;
    let about = AboutWindow::new()?;

    settings.window().on_close_requested(|| slint::CloseRequestResponse::HideWindow);
    about.window().on_close_requested(|| slint::CloseRequestResponse::HideWindow);

    crate::tray::sync_settings(&settings, &config);
    about.set_is_macos(cfg!(target_os = "macos"));
    about.set_version(env!("CARGO_PKG_VERSION").into());

    {
        let cfg = config.clone();
        let weak = settings.as_weak();
        settings.on_lang_selected(move |val| { let v = val == "简体中文";
            cfg.update(|s| s.is_zh = v);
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
        let cfg = config.clone(); let weak = settings.as_weak();
        settings.on_reset_defaults(move || { cfg.reset_defaults(); let c = cfg.clone(); let _ = weak.upgrade_in_event_loop(move |win| crate::tray::sync_settings(&win, &c)); });
    }
    { let weak = about.as_weak(); settings.on_open_about(move || { let _ = weak.upgrade_in_event_loop(move |win| { let _ = win.show(); }); }); }
    { let weak = settings.as_weak(); settings.on_request_close(move || { let _ = weak.upgrade_in_event_loop(move |win| { let _ = win.hide(); }); }); }
    { let weak = about.as_weak(); about.on_request_close(move || { let _ = weak.upgrade_in_event_loop(move |win| { let _ = win.hide(); }); }); }

    let ui = UiHandles { settings: settings.as_weak(), about: about.as_weak(), config: config.clone() };
    crate::tray::start(ui)?;
    if std::env::args().any(|a| a == "--show-settings") {
        let _ = settings.show();
    }
    let _ = slint::run_event_loop_until_quit();

    engine::request_exit();
    #[cfg(target_os = "windows")]
    crate::windows::request_exit();
    #[cfg(target_os = "macos")]
    crate::macos::request_exit();
    Ok(())
}
