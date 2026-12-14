use crate::engine::ScrollConfig;
use std::error::Error;
use std::sync::Arc;

slint::include_modules!();

#[derive(Clone)]
pub(crate) struct UiHandles {
    pub(crate) config: Arc<ScrollConfig>,
}

impl UiHandles {
    pub fn show_settings(&self) {
        let cfg = self.config.clone();
        let _ = slint::invoke_from_event_loop(move || {
            crate::app::open_settings(cfg);
        });
    }

    pub fn show_about(&self) {
        let cfg = self.config.clone();
        let _ = slint::invoke_from_event_loop(move || {
            crate::app::open_about(cfg);
        });
    }

    pub fn sync_settings_if_open(&self) {
        let cfg = self.config.clone();
        let _ = slint::invoke_from_event_loop(move || {
            crate::app::sync_open_settings(&cfg);
        });
    }
}

pub(crate) fn sync_settings(win: &SettingsWindow, cfg: &ScrollConfig) {
    let s = cfg.snapshot();
    win.set_is_zh(s.is_zh);
    win.set_smooth_enabled(s.smooth_enabled);
    win.set_step_px(s.step_px as f32);
    win.set_animation_ms(s.animation_ms as f32);
    win.set_accel_delta_ms(s.accel_delta_ms as f32);
    win.set_accel_max(s.accel_max as f32);
    win.set_tail_head_ratio(s.tail_head_ratio as f32);
    win.set_easing(s.easing);
    win.set_shift_horizontal(s.shift_horizontal);
    win.set_horizontal_smooth(s.horizontal_smooth);
    win.set_reverse_vertical(s.reverse_vertical);
    win.set_reverse_horizontal(s.reverse_horizontal);
    win.set_reverse_trackpad(s.reverse_trackpad);
    win.set_reverse_mouse(s.reverse_mouse);
    win.set_excluded_apps(s.excluded_text().into());
    win.set_included_apps(s.included_text().into());
    win.set_builtin_exclusions(s.builtin_exclusions);
    win.set_launchpad_smooth(s.is_launchpad_smooth());
    #[cfg(target_os = "windows")]
    {
        win.set_is_macos(false);
        win.set_accessibility_granted(true);
        win.set_auto_start(crate::windows::is_autostart_enabled());
        let hz = crate::windows::query_display_hz();
        cfg.set_detected_hz(hz);
        win.set_refresh_info(format!("{} Hz", hz).into());
    }
    #[cfg(target_os = "macos")]
    {
        win.set_is_macos(true);
        win.set_accessibility_granted(crate::macos::is_accessibility_trusted());
        win.set_auto_start(crate::macos::is_autostart_enabled());
        let hz = crate::macos::query_display_hz();
        cfg.set_detected_hz(hz);
        win.set_refresh_info(format!("{} Hz", hz).into());
    }
}

pub(crate) fn start(ui: UiHandles) -> Result<(), Box<dyn Error>> {
    #[cfg(target_os = "windows")]
    return crate::tray_windows::start(ui);
    #[cfg(target_os = "macos")]
    return crate::tray_macos::start(ui);
    #[allow(unreachable_code)]
    Ok(())
}
