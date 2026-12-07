use crate::engine::{self, ScrollConfig};
use crate::tray::{AboutWindow, SettingsWindow, UiHandles};
use slint::ComponentHandle;
use std::error::Error;
use std::sync::Arc;

pub(crate) fn run() -> Result<(), Box<dyn Error>> {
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
    bind!(on_reverse_changed, |s, v| s.reverse = v);
    bind!(on_builtin_exclusions_changed, |s, v| s.builtin_exclusions = v);
    bind!(on_excluded_apps_changed, |s, v| s.excluded_apps = engine::parse_app_list(&v));
    {
        let cfg = config.clone(); let weak = settings.as_weak();
        settings.on_reset_defaults(move || { cfg.reset_defaults(); let c = cfg.clone(); let _ = weak.upgrade_in_event_loop(move |win| crate::tray::sync_settings(&win, &c)); });
    }
    { let weak = about.as_weak(); settings.on_open_about(move || { let _ = weak.upgrade_in_event_loop(move |win| { let _ = win.show(); }); }); }
    { let weak = settings.as_weak(); settings.on_request_close(move || { let _ = weak.upgrade_in_event_loop(move |win| { let _ = win.hide(); }); }); }
    { let weak = about.as_weak(); about.on_request_close(move || { let _ = weak.upgrade_in_event_loop(move |win| { let _ = win.hide(); }); }); }

    let ui = UiHandles { settings: settings.as_weak(), about: about.as_weak(), config: config.clone() };
    crate::tray::start(ui)?;
    let _ = slint::run_event_loop_until_quit();

    engine::request_exit();
    #[cfg(target_os = "windows")]
    crate::windows::request_exit();
    #[cfg(target_os = "macos")]
    crate::macos::request_exit();
    Ok(())
}
