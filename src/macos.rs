use crate::scroller::Scroller;
use std::ffi::c_void;
use std::fs;
use std::path::PathBuf;
use std::ptr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

type CGEventRef = *mut c_void;
type CGEventTapProxy = *mut c_void;
type CFMachPortRef = *mut c_void;
type CFRunLoopSourceRef = *mut c_void;
type CFRunLoopRef = *mut c_void;
type CFStringRef = *const c_void;
type CFArrayRef = *const c_void;
type CFDictionaryRef = *const c_void;
type CFNumberRef = *const c_void;
type CFBooleanRef = *const c_void;
type CFTypeRef = *const c_void;
type CGDisplayModeRef = *mut c_void;

type CGEventType = u32;
type CGEventMask = u64;
type CGEventFlags = u64;
type CGEventTapLocation = u32;
type CGEventTapPlacement = u32;
type CGEventTapOptions = u32;
type CGEventField = u32;
type CGScrollEventUnit = u32;
type CGDirectDisplayID = u32;
type CGError = i32;
type CGWindowListOption = u32;
type CGWindowID = u32;
type CFIndex = isize;
type CFStringEncoding = u32;

const K_CG_HID_EVENT_TAP: CGEventTapLocation = 0;
const K_CG_HEAD_INSERT_EVENT_TAP: CGEventTapPlacement = 0;
const K_CG_EVENT_TAP_OPTION_DEFAULT: CGEventTapOptions = 0;

const K_CG_EVENT_SCROLL_WHEEL: CGEventType = 22;
const K_CG_EVENT_TAP_DISABLED_BY_TIMEOUT: CGEventType = 0xFFFF_FFFE;
const K_CG_EVENT_TAP_DISABLED_BY_USER_INPUT: CGEventType = 0xFFFF_FFFF;

const K_CG_SCROLL_EVENT_UNIT_PIXEL: CGScrollEventUnit = 0;
const K_CG_SCROLL_WHEEL_EVENT_DELTA_AXIS1: CGEventField = 11;
const K_CG_SCROLL_WHEEL_EVENT_DELTA_AXIS2: CGEventField = 12;
const K_CG_EVENT_SOURCE_USER_DATA: CGEventField = 42;
const K_CG_SCROLL_WHEEL_EVENT_IS_CONTINUOUS: CGEventField = 88;
const K_CG_SCROLL_WHEEL_EVENT_SCROLL_PHASE: CGEventField = 99;
const K_CG_SCROLL_WHEEL_EVENT_MOMENTUM_PHASE: CGEventField = 123;

const K_CG_EVENT_FLAG_MASK_SHIFT: CGEventFlags = 0x0002_0000;
const K_CG_EVENT_FLAG_MASK_CONTROL: CGEventFlags = 0x0004_0000;
const K_CG_EVENT_FLAG_MASK_ALTERNATE: CGEventFlags = 0x0008_0000;
const K_CG_EVENT_FLAG_MASK_COMMAND: CGEventFlags = 0x0010_0000;

const K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY: CGWindowListOption = 1 << 0;
const K_CG_WINDOW_LIST_EXCLUDE_DESKTOP_ELEMENTS: CGWindowListOption = 1 << 4;
const K_CG_NULL_WINDOW_ID: CGWindowID = 0;

const K_CF_STRING_ENCODING_UTF8: CFStringEncoding = 0x0800_0100;
const K_CF_NUMBER_SINT32_TYPE: CFIndex = 3;

const INJECTED_TAG: i64 = 0x4E49_5343_524F_4C4C;
const LAUNCH_AGENT_LABEL: &str = "com.niscroll.app";

static ENGINE_STARTED: OnceLock<()> = OnceLock::new();
static EPOCH: OnceLock<Instant> = OnceLock::new();
static HOOK_RUN_LOOP: AtomicUsize = AtomicUsize::new(0);
static ACTIVE_TAP: AtomicUsize = AtomicUsize::new(0);

static SCROLLER: Mutex<Scroller> = Mutex::new(Scroller {
    vertical: crate::scroller::Axis::DEFAULT,
    horizontal: crate::scroller::Axis::DEFAULT,
});
static WAKE_LOCK: Mutex<bool> = Mutex::new(false);
static WAKE_CV: Condvar = Condvar::new();

static LAST_APP: Mutex<String> = Mutex::new(String::new());

struct TargetCache {
    x: f64,
    y: f64,
    at: Option<Instant>,
    app: String,
}
static TARGET_CACHE: Mutex<TargetCache> = Mutex::new(TargetCache {
    x: 0.0,
    y: 0.0,
    at: None,
    app: String::new(),
});

fn now_ms() -> f64 {
    EPOCH.get_or_init(Instant::now).elapsed().as_secs_f64() * 1000.0
}

fn wake_ticker() {
    if let Ok(mut ready) = WAKE_LOCK.lock() {
        *ready = true;
        WAKE_CV.notify_one();
    }
}

pub(crate) fn request_exit() {
    let rl = HOOK_RUN_LOOP.load(Ordering::Relaxed) as CFRunLoopRef;
    if !rl.is_null() {
        unsafe { CFRunLoopStop(rl); }
    }
    wake_ticker();
}

pub(crate) fn last_scrolled_app() -> Option<String> {
    LAST_APP.lock().ok().filter(|s| !s.is_empty()).map(|s| s.clone())
}

/// 提示用户授予辅助功能权限（未授权时系统会自动弹出授权引导）
pub(crate) fn check_accessibility_permission(prompt: bool) -> bool {
    unsafe {
        if !prompt {
            return AXIsProcessTrustedWithOptions(ptr::null());
        }
        let keys = [kAXTrustedCheckOptionPrompt as CFTypeRef];
        let vals = [kCFBooleanTrue as CFTypeRef];
        let dict = CFDictionaryCreate(
            ptr::null(),
            keys.as_ptr(),
            vals.as_ptr(),
            1,
            &kCFTypeDictionaryKeyCallBacks as *const c_void,
            &kCFTypeDictionaryValueCallBacks as *const c_void,
        );
        let trusted = AXIsProcessTrustedWithOptions(dict);
        if !dict.is_null() {
            CFRelease(dict);
        }
        trusted
    }
}

fn display_hz_for_id(id: CGDirectDisplayID) -> Option<u32> {
    unsafe {
        let mode = CGDisplayCopyDisplayMode(id);
        if mode.is_null() {
            return None;
        }
        let rate = CGDisplayModeGetRefreshRate(mode);
        CGDisplayModeRelease(mode);
        if rate >= 30.0 && rate <= 1000.0 {
            Some(rate.round() as u32)
        } else {
            None
        }
    }
}

/// 查询鼠标所在显示器的刷新率（内建屏幕若返回 0 则回退到 60 Hz）
pub(crate) fn query_display_hz() -> u32 {
    unsafe {
        let ev = CGEventCreate(ptr::null());
        if !ev.is_null() {
            let pt = CGEventGetLocation(ev);
            CFRelease(ev);
            let mut id: CGDirectDisplayID = 0;
            let mut count: u32 = 0;
            if CGGetDisplaysWithPoint(pt, 1, &mut id, &mut count) == 0 && count > 0 {
                if let Some(hz) = display_hz_for_id(id) {
                    return hz;
                }
            }
        }
        display_hz_for_id(CGMainDisplayID()).unwrap_or(60)
    }
}

fn launch_agent_path() -> Option<PathBuf> {
    Some(
        PathBuf::from(std::env::var_os("HOME")?)
            .join("Library")
            .join("LaunchAgents")
            .join(format!("{LAUNCH_AGENT_LABEL}.plist")),
    )
}

pub(crate) fn is_autostart_enabled() -> bool {
    launch_agent_path().map(|p| p.exists()).unwrap_or(false)
}

pub(crate) fn set_autostart_enabled(enable: bool) {
    let Some(path) = launch_agent_path() else { return; };
    if enable {
        let Ok(exe) = std::env::current_exe() else { return; };
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let escaped = exe
            .to_string_lossy()
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;");
        let plist = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
             <plist version=\"1.0\">\n\
             <dict>\n\
             \t<key>Label</key>\n\
             \t<string>{LAUNCH_AGENT_LABEL}</string>\n\
             \t<key>ProgramArguments</key>\n\
             \t<array>\n\
             \t\t<string>{escaped}</string>\n\
             \t</array>\n\
             \t<key>RunAtLoad</key>\n\
             \t<true/>\n\
             </dict>\n\
             </plist>\n"
        );
        let _ = fs::write(path, plist);
    } else {
        let _ = fs::remove_file(path);
    }
}

unsafe fn cf_string_to_rust(s: CFStringRef) -> Option<String> {
    if s.is_null() {
        return None;
    }
    let len = CFStringGetLength(s);
    if len <= 0 {
        return Some(String::new());
    }
    let max_size = CFStringGetMaximumSizeForEncoding(len, K_CF_STRING_ENCODING_UTF8) + 1;
    let mut buf = vec![0u8; max_size as usize];
    if CFStringGetCString(s, buf.as_mut_ptr() as *mut i8, max_size, K_CF_STRING_ENCODING_UTF8) {
        let nul = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
        Some(String::from_utf8_lossy(&buf[..nul]).into_owned())
    } else {
        None
    }
}

unsafe fn app_name_at(pt: CGPoint) -> Option<String> {
    let list = CGWindowListCopyWindowInfo(
        K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY | K_CG_WINDOW_LIST_EXCLUDE_DESKTOP_ELEMENTS,
        K_CG_NULL_WINDOW_ID,
    );
    if list.is_null() {
        return None;
    }
    let count = CFArrayGetCount(list);
    let mut found: Option<String> = None;
    for i in 0..count {
        let dict = CFArrayGetValueAtIndex(list, i) as CFDictionaryRef;
        if dict.is_null() {
            continue;
        }
        // 只匹配普通应用层窗口（layer == 0）
        let layer_num = CFDictionaryGetValue(dict, kCGWindowLayer as CFTypeRef) as CFNumberRef;
        let mut layer: i32 = -1;
        if layer_num.is_null()
            || !CFNumberGetValue(layer_num, K_CF_NUMBER_SINT32_TYPE, &mut layer as *mut i32 as *mut c_void)
            || layer != 0
        {
            continue;
        }
        let bounds_dict = CFDictionaryGetValue(dict, kCGWindowBounds as CFTypeRef) as CFDictionaryRef;
        if bounds_dict.is_null() {
            continue;
        }
        let mut rect = CGRect::default();
        if !CGRectMakeWithDictionaryRepresentation(bounds_dict, &mut rect) {
            continue;
        }
        if pt.x >= rect.origin.x
            && pt.x <= rect.origin.x + rect.size.width
            && pt.y >= rect.origin.y
            && pt.y <= rect.origin.y + rect.size.height
        {
            let owner = CFDictionaryGetValue(dict, kCGWindowOwnerName as CFTypeRef) as CFStringRef;
            if let Some(name) = cf_string_to_rust(owner) {
                if !name.is_empty() {
                    found = Some(name.to_lowercase());
                    break;
                }
            }
        }
    }
    CFRelease(list);
    found
}

fn own_app_name() -> &'static str {
    static OWN: OnceLock<String> = OnceLock::new();
    OWN.get_or_init(|| {
        std::env::current_exe()
            .ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()))
            .unwrap_or_else(|| "niscroll".to_string())
    })
}

unsafe fn target_wants_passthrough(pt: CGPoint) -> bool {
    let app = {
        let mut cache = match TARGET_CACHE.lock() {
            Ok(c) => c,
            Err(_) => return false,
        };
        let fresh = cache.at.map(|t| t.elapsed() < Duration::from_millis(150)).unwrap_or(false);
        let close = (cache.x - pt.x).abs() < 4.0 && (cache.y - pt.y).abs() < 4.0;
        if !(fresh && close) {
            cache.x = pt.x;
            cache.y = pt.y;
            cache.at = Some(Instant::now());
            cache.app = app_name_at(pt).unwrap_or_default();
        }
        cache.app.clone()
    };

    if !app.is_empty() && app != own_app_name() {
        if let Ok(mut last) = LAST_APP.lock() {
            if *last != app {
                *last = app.clone();
            }
        }
    }
    if app.is_empty() {
        return false;
    }
    crate::engine::config().read(|s| s.is_excluded(&app, &[]))
}

enum Route {
    Pass,
    Vertical(f64),
    Horizontal(f64),
}

unsafe fn route_event(event: CGEventRef) -> Route {
    if CGEventGetIntegerValueField(event, K_CG_EVENT_SOURCE_USER_DATA) == INJECTED_TAG {
        return Route::Pass;
    }
    // 触控板 / Magic Mouse 本身发送连续像素事件，直接放行
    if CGEventGetIntegerValueField(event, K_CG_SCROLL_WHEEL_EVENT_IS_CONTINUOUS) != 0 {
        return Route::Pass;
    }
    if CGEventGetIntegerValueField(event, K_CG_SCROLL_WHEEL_EVENT_SCROLL_PHASE) != 0
        || CGEventGetIntegerValueField(event, K_CG_SCROLL_WHEEL_EVENT_MOMENTUM_PHASE) != 0
    {
        return Route::Pass;
    }

    let cfg = crate::engine::config();
    let (enabled, shift_h, h_smooth, reverse) =
        cfg.read(|s| (s.smooth_enabled, s.shift_horizontal, s.horizontal_smooth, s.reverse));

    let pt = CGEventGetLocation(event);
    let passthrough = target_wants_passthrough(pt);
    if !enabled || passthrough {
        return Route::Pass;
    }

    let flags = CGEventGetFlags(event);
    // Cmd / Ctrl / Option 组合保持原生（缩放、前进后退等）
    if (flags & (K_CG_EVENT_FLAG_MASK_COMMAND | K_CG_EVENT_FLAG_MASK_CONTROL | K_CG_EVENT_FLAG_MASK_ALTERNATE)) != 0 {
        return Route::Pass;
    }

    let dy = CGEventGetIntegerValueField(event, K_CG_SCROLL_WHEEL_EVENT_DELTA_AXIS1);
    let dx = CGEventGetIntegerValueField(event, K_CG_SCROLL_WHEEL_EVENT_DELTA_AXIS2);
    let shift_down = (flags & K_CG_EVENT_FLAG_MASK_SHIFT) != 0;

    // 使用符号（±1 格）交给 SmoothScroll 加速算法处理，避免与 macOS 原生滚轮加速叠加
    let sign = |v: i64| -> f64 {
        let s = if v > 0 { 1.0 } else { -1.0 };
        if reverse { -s } else { s }
    };

    if shift_down {
        if dx != 0 {
            return if h_smooth { Route::Horizontal(sign(dx)) } else { Route::Pass };
        }
        if dy != 0 {
            return if shift_h && h_smooth { Route::Horizontal(sign(dy)) } else { Route::Pass };
        }
        return Route::Pass;
    }

    if dy != 0 {
        Route::Vertical(sign(dy))
    } else if dx != 0 {
        if h_smooth { Route::Horizontal(sign(dx)) } else { Route::Pass }
    } else {
        Route::Pass
    }
}

unsafe extern "C" fn event_tap_callback(
    _proxy: CGEventTapProxy,
    event_type: CGEventType,
    event: CGEventRef,
    _user_info: *mut c_void,
) -> CGEventRef {
    if event_type == K_CG_EVENT_TAP_DISABLED_BY_TIMEOUT || event_type == K_CG_EVENT_TAP_DISABLED_BY_USER_INPUT {
        let tap = ACTIVE_TAP.load(Ordering::Relaxed) as CFMachPortRef;
        if !tap.is_null() {
            CGEventTapEnable(tap, true);
        }
        return event;
    }
    if event_type != K_CG_EVENT_SCROLL_WHEEL || event.is_null() {
        return event;
    }

    let route = route_event(event);
    if matches!(route, Route::Pass) {
        return event;
    }

    let params = crate::engine::config().params();
    let now = now_ms();
    if let Ok(mut sc) = SCROLLER.lock() {
        match route {
            Route::Vertical(n) => sc.vertical.push_scaled(n, now, &params, 1.0),
            Route::Horizontal(n) => sc.horizontal.push_scaled(n, now, &params, 1.0),
            Route::Pass => {}
        }
    }
    wake_ticker();
    ptr::null_mut()
}

fn send_scroll(dy: i32, dx: i32) {
    if dy == 0 && dx == 0 {
        return;
    }
    unsafe {
        let ev = CGEventCreateScrollWheelEvent2(ptr::null(), K_CG_SCROLL_EVENT_UNIT_PIXEL, 2, dy, dx, 0);
        if !ev.is_null() {
            CGEventSetIntegerValueField(ev, K_CG_EVENT_SOURCE_USER_DATA, INJECTED_TAG);
            CGEventPost(K_CG_HID_EVENT_TAP, ev);
            CFRelease(ev);
        }
    }
}

fn ticker_loop() {
    let cfg = crate::engine::config();
    let mut frame = Duration::from_secs_f64(1.0 / cfg.detected_hz() as f64);
    let mut last_hz_check = Instant::now() - Duration::from_secs(10);

    loop {
        if crate::engine::should_exit() {
            break;
        }

        let active = SCROLLER.lock().map(|s| s.is_active()).unwrap_or(false);
        if !active {
            if let Ok(mut ready) = WAKE_LOCK.lock() {
                if !*ready && !crate::engine::should_exit() {
                    let _ = WAKE_CV.wait_timeout(ready, Duration::from_secs(1));
                } else {
                    *ready = false;
                }
            }
            continue;
        }

        if last_hz_check.elapsed() > Duration::from_secs(2) {
            last_hz_check = Instant::now();
            let hz = query_display_hz();
            cfg.set_detected_hz(hz);
            frame = Duration::from_secs_f64(1.0 / hz as f64);
        }

        std::thread::sleep(frame);

        let params = cfg.params();
        let now = now_ms();
        let (v, h) = match SCROLLER.lock() {
            Ok(mut sc) => (sc.vertical.tick(now, &params), sc.horizontal.tick(now, &params)),
            Err(_) => (0, 0),
        };
        send_scroll(v, h);
    }
}

pub(crate) fn start_engine() {
    let _ = ENGINE_STARTED.get_or_init(|| {
        let _ = now_ms();
        let _ = check_accessibility_permission(true);

        let _ = std::thread::Builder::new().name("niscroll-hook".into()).spawn(move || unsafe {
            let mask: CGEventMask = 1u64 << K_CG_EVENT_SCROLL_WHEEL;
            // 若用户尚未在“系统设置 -> 隐私与安全性 -> 辅助功能”中授权，等待授权后自动挂载
            let tap = loop {
                if crate::engine::should_exit() {
                    return;
                }
                let t = CGEventTapCreate(
                    K_CG_HID_EVENT_TAP,
                    K_CG_HEAD_INSERT_EVENT_TAP,
                    K_CG_EVENT_TAP_OPTION_DEFAULT,
                    mask,
                    event_tap_callback,
                    ptr::null_mut(),
                );
                if !t.is_null() {
                    break t;
                }
                std::thread::sleep(Duration::from_secs(2));
            };

            ACTIVE_TAP.store(tap as usize, Ordering::Relaxed);
            let source = CFMachPortCreateRunLoopSource(ptr::null(), tap, 0);
            if source.is_null() {
                CFRelease(tap);
                return;
            }
            let rl = CFRunLoopGetCurrent();
            HOOK_RUN_LOOP.store(rl as usize, Ordering::Relaxed);
            CFRunLoopAddSource(rl, source, kCFRunLoopCommonModes);
            CGEventTapEnable(tap, true);
            CFRunLoopRun();

            HOOK_RUN_LOOP.store(0, Ordering::Relaxed);
            ACTIVE_TAP.store(0, Ordering::Relaxed);
            CFRunLoopRemoveSource(rl, source, kCFRunLoopCommonModes);
            CFRelease(source);
            CFRelease(tap);
        });

        let _ = std::thread::Builder::new().name("niscroll-ticker".into()).spawn(move || {
            ticker_loop();
        });
    });
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGPoint {
    x: f64,
    y: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGSize {
    width: f64,
    height: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CGRect {
    origin: CGPoint,
    size: CGSize,
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    static kCGWindowLayer: CFStringRef;
    static kCGWindowBounds: CFStringRef;
    static kCGWindowOwnerName: CFStringRef;

    fn CGEventTapCreate(
        tap: CGEventTapLocation,
        place: CGEventTapPlacement,
        options: CGEventTapOptions,
        events_of_interest: CGEventMask,
        callback: unsafe extern "C" fn(CGEventTapProxy, CGEventType, CGEventRef, *mut c_void) -> CGEventRef,
        user_info: *mut c_void,
    ) -> CFMachPortRef;
    fn CGEventTapEnable(tap: CFMachPortRef, enable: bool);
    fn CGEventCreate(source: *const c_void) -> CGEventRef;
    fn CGEventCreateScrollWheelEvent2(
        source: *const c_void,
        units: CGScrollEventUnit,
        wheel_count: u32,
        wheel1: i32,
        wheel2: i32,
        wheel3: i32,
    ) -> CGEventRef;
    fn CGEventPost(tap: CGEventTapLocation, event: CGEventRef);
    fn CGEventGetLocation(event: CGEventRef) -> CGPoint;
    fn CGEventGetFlags(event: CGEventRef) -> CGEventFlags;
    fn CGEventGetIntegerValueField(event: CGEventRef, field: CGEventField) -> i64;
    fn CGEventSetIntegerValueField(event: CGEventRef, field: CGEventField, value: i64);

    fn CGMainDisplayID() -> CGDirectDisplayID;
    fn CGGetDisplaysWithPoint(
        point: CGPoint,
        max_displays: u32,
        displays: *mut CGDirectDisplayID,
        matching_display_count: *mut u32,
    ) -> CGError;
    fn CGDisplayCopyDisplayMode(display: CGDirectDisplayID) -> CGDisplayModeRef;
    fn CGDisplayModeGetRefreshRate(mode: CGDisplayModeRef) -> f64;
    fn CGDisplayModeRelease(mode: CGDisplayModeRef);

    fn CGWindowListCopyWindowInfo(option: CGWindowListOption, relative_to_window: CGWindowID) -> CFArrayRef;
    fn CGRectMakeWithDictionaryRepresentation(dict: CFDictionaryRef, rect: *mut CGRect) -> bool;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    static kCFRunLoopCommonModes: CFStringRef;
    static kCFBooleanTrue: CFBooleanRef;
    static kCFTypeDictionaryKeyCallBacks: c_void;
    static kCFTypeDictionaryValueCallBacks: c_void;

    fn CFRelease(cf: CFTypeRef);
    fn CFMachPortCreateRunLoopSource(allocator: *const c_void, port: CFMachPortRef, order: CFIndex) -> CFRunLoopSourceRef;
    fn CFRunLoopGetCurrent() -> CFRunLoopRef;
    fn CFRunLoopAddSource(rl: CFRunLoopRef, source: CFRunLoopSourceRef, mode: CFStringRef);
    fn CFRunLoopRemoveSource(rl: CFRunLoopRef, source: CFRunLoopSourceRef, mode: CFStringRef);
    fn CFRunLoopRun();
    fn CFRunLoopStop(rl: CFRunLoopRef);

    fn CFDictionaryCreate(
        allocator: *const c_void,
        keys: *const CFTypeRef,
        values: *const CFTypeRef,
        num_values: CFIndex,
        key_callbacks: *const c_void,
        value_callbacks: *const c_void,
    ) -> CFDictionaryRef;
    fn CFDictionaryGetValue(dict: CFDictionaryRef, key: CFTypeRef) -> CFTypeRef;
    fn CFArrayGetCount(array: CFArrayRef) -> CFIndex;
    fn CFArrayGetValueAtIndex(array: CFArrayRef, idx: CFIndex) -> CFTypeRef;
    fn CFNumberGetValue(number: CFNumberRef, the_type: CFIndex, value_ptr: *mut c_void) -> bool;
    fn CFStringGetLength(s: CFStringRef) -> CFIndex;
    fn CFStringGetMaximumSizeForEncoding(length: CFIndex, encoding: CFStringEncoding) -> CFIndex;
    fn CFStringGetCString(s: CFStringRef, buffer: *mut i8, buffer_size: CFIndex, encoding: CFStringEncoding) -> bool;
}

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    static kAXTrustedCheckOptionPrompt: CFStringRef;
    fn AXIsProcessTrustedWithOptions(options: CFDictionaryRef) -> bool;
}
