#![allow(non_snake_case, non_camel_case_types)]

use crate::engine::{decide_scroll_route, ScrollDecision};
use crate::scroller::Scroller;
use std::ffi::{c_char, c_void};
use std::fs::{self, File, OpenOptions};
use std::os::fd::AsRawFd;
use std::path::PathBuf;
use std::process::Command;
use std::ptr;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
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
type CVDisplayLinkRef = *mut c_void;
type AXUIElementRef = *const c_void;
type AXError = i32;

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
const K_CG_EVENT_SOURCE_STATE_COMBINED_SESSION_STATE: i32 = 0;

const K_CG_EVENT_SCROLL_WHEEL: CGEventType = 22;
const K_CG_EVENT_TAP_DISABLED_BY_TIMEOUT: CGEventType = 0xFFFF_FFFE;
const K_CG_EVENT_TAP_DISABLED_BY_USER_INPUT: CGEventType = 0xFFFF_FFFF;

const K_CG_SCROLL_EVENT_UNIT_PIXEL: CGScrollEventUnit = 0;
const K_CG_SCROLL_WHEEL_EVENT_DELTA_AXIS1: CGEventField = 11;
const K_CG_SCROLL_WHEEL_EVENT_DELTA_AXIS2: CGEventField = 12;
const K_CG_EVENT_SOURCE_USER_DATA: CGEventField = 42;
const K_CG_SCROLL_WHEEL_EVENT_IS_CONTINUOUS: CGEventField = 88;
const K_CG_SCROLL_WHEEL_EVENT_FIXED_PT_DELTA_AXIS1: CGEventField = 93;
const K_CG_SCROLL_WHEEL_EVENT_FIXED_PT_DELTA_AXIS2: CGEventField = 94;
const K_CG_SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS1: CGEventField = 96;
const K_CG_SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS2: CGEventField = 97;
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
const K_CV_TIME_IS_INDEFINITE: i32 = 1 << 0;

const LOCK_EX: i32 = 2;
const LOCK_NB: i32 = 4;

const INJECTED_TAG: i64 = 0x4E49_5343_524F_4C4C;
const LAUNCH_AGENT_LABEL: &str = "com.niscroll.app";
const QOS_CLASS_USER_INTERACTIVE: u32 = 0x21;

static INSTANCE_LOCK: OnceLock<File> = OnceLock::new();
static ENGINE_STARTED: OnceLock<()> = OnceLock::new();
static EPOCH: OnceLock<Instant> = OnceLock::new();
static HOOK_RUN_LOOP: AtomicUsize = AtomicUsize::new(0);
static ACTIVE_TAP: AtomicUsize = AtomicUsize::new(0);
static AX_SYSTEM_WIDE: OnceLock<usize> = OnceLock::new();

/// 动画核心与条件变量共用同一把锁，消除“检查活跃态后再睡眠”的丢唤醒竞态
static SCROLLER: Mutex<Scroller> = Mutex::new(Scroller {
    vertical: crate::scroller::Axis::DEFAULT,
    horizontal: crate::scroller::Axis::DEFAULT,
});
static WAKE_CV: Condvar = Condvar::new();

static LAST_APP: Mutex<String> = Mutex::new(String::new());
static LAST_APP_GEN: AtomicU64 = AtomicU64::new(0);

struct TargetCache {
    x: f64,
    y: f64,
    at: Option<Instant>,
    app: String,
    aliases: Vec<String>,
    excluded: bool,
    cfg_gen: u64,
}
static TARGET_CACHE: Mutex<TargetCache> = Mutex::new(TargetCache {
    x: 0.0,
    y: 0.0,
    at: None,
    app: String::new(),
    aliases: Vec::new(),
    excluded: false,
    cfg_gen: 0,
});

#[inline]
fn now_ms() -> f64 {
    EPOCH.get_or_init(Instant::now).elapsed().as_secs_f64() * 1000.0
}

fn wake_ticker() {
    let _guard = SCROLLER.lock();
    WAKE_CV.notify_one();
}

/// 单实例互斥锁：防止重复启动挂载双份 CGEventTap 导致滚轮被双重拦截
pub(crate) fn acquire_single_instance() -> bool {
    let lock_path = std::env::var_os("HOME")
        .map(|h| {
            PathBuf::from(h)
                .join("Library")
                .join("Application Support")
                .join("NiScroll")
                .join("niscroll.lock")
        })
        .unwrap_or_else(|| PathBuf::from("/tmp/niscroll.lock"));

    if let Some(parent) = lock_path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let Ok(file) = OpenOptions::new().create(true).write(true).open(&lock_path) else {
        return true;
    };
    let rc = unsafe { flock(file.as_raw_fd(), LOCK_EX | LOCK_NB) };
    if rc != 0 {
        return false;
    }
    let _ = INSTANCE_LOCK.set(file);
    true
}

/// 激活 LSUIElement 应用，使打开的设置/关于窗口立刻获得前景焦点并正常重绘
pub(crate) fn activate_app() {
    unsafe {
        let cls = objc_getClass(b"NSApplication\0".as_ptr() as *const c_char);
        if cls.is_null() {
            return;
        }
        let sel_shared = sel_registerName(b"sharedApplication\0".as_ptr() as *const c_char);
        let msg_shared: unsafe extern "C" fn(*const c_void, *const c_void) -> *mut c_void =
            std::mem::transmute(objc_msgSend as *const c_void);
        let app = msg_shared(cls, sel_shared);
        if app.is_null() {
            return;
        }
        let sel_activate = sel_registerName(b"activateIgnoringOtherApps:\0".as_ptr() as *const c_char);
        let msg_activate: unsafe extern "C" fn(*mut c_void, *const c_void, i8) =
            std::mem::transmute(objc_msgSend as *const c_void);
        msg_activate(app, sel_activate, 1);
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

#[inline]
pub(crate) fn last_scrolled_app_gen() -> u64 {
    LAST_APP_GEN.load(Ordering::Acquire)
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

#[inline]
pub(crate) fn is_accessibility_trusted() -> bool {
    check_accessibility_permission(false)
}

pub(crate) fn open_accessibility_settings() {
    let _ = Command::new("open")
        .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
        .spawn();
}

fn display_hz_for_id(id: CGDirectDisplayID) -> Option<u32> {
    unsafe {
        let mode = CGDisplayCopyDisplayMode(id);
        if !mode.is_null() {
            let rate = CGDisplayModeGetRefreshRate(mode);
            CGDisplayModeRelease(mode);
            if (30.0..=1000.0).contains(&rate) {
                return Some(rate.round() as u32);
            }
        }
        // Apple Silicon ProMotion 内建屏在 CGDisplayModeGetRefreshRate 常返回 0.0，
        // 回退到 CVDisplayLink 获取真实的标称刷新率（如 120 Hz）
        let mut link: CVDisplayLinkRef = ptr::null_mut();
        if CVDisplayLinkCreateWithCGDisplay(id, &mut link) == 0 && !link.is_null() {
            let period = CVDisplayLinkGetNominalOutputVideoRefreshPeriod(link);
            CVDisplayLinkRelease(link);
            if (period.flags & K_CV_TIME_IS_INDEFINITE) == 0 && period.time_value > 0 && period.time_scale > 0 {
                let rate = period.time_scale as f64 / period.time_value as f64;
                if (30.0..=1000.0).contains(&rate) {
                    return Some(rate.round() as u32);
                }
            }
        }
        None
    }
}

/// 查询鼠标所在显示器的刷新率（ProMotion 屏自动通过 CVDisplayLink 识别）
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
    // 常规进程名走栈上 256B 缓冲，避免热路径堆分配
    let mut stack = [0u8; 256];
    if CFStringGetCString(s, stack.as_mut_ptr() as *mut i8, stack.len() as CFIndex, K_CF_STRING_ENCODING_UTF8) {
        let nul = stack.iter().position(|&b| b == 0).unwrap_or(stack.len());
        return Some(String::from_utf8_lossy(&stack[..nul]).into_owned());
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

unsafe fn process_name_for_pid(pid: i32) -> Option<String> {
    if pid <= 0 {
        return None;
    }
    let mut buf = [0u8; 256];
    let len = proc_name(pid, buf.as_mut_ptr() as *mut c_void, buf.len() as u32);
    if len <= 0 {
        return None;
    }
    let n = (len as usize).min(buf.len());
    let nul = buf[..n].iter().position(|&b| b == 0).unwrap_or(n);
    Some(String::from_utf8_lossy(&buf[..nul]).to_lowercase())
}

/// 从可执行文件完整路径提取未本地化的 `.app` 包名与二进制名（均为小写）
fn extract_app_names_from_path(path: &str) -> Vec<String> {
    let mut out = Vec::new();
    for seg in path.split('/') {
        if let Some(app) = seg.strip_suffix(".app") {
            let lower = app.to_lowercase();
            if !lower.is_empty() && !out.contains(&lower) {
                out.push(lower);
            }
        }
    }
    if let Some(bin) = path.rsplit('/').next() {
        let lower = bin.to_lowercase();
        if !lower.is_empty() && !out.contains(&lower) {
            out.push(lower);
        }
    }
    out
}

unsafe fn process_aliases_for_pid(pid: i32) -> Vec<String> {
    if pid <= 0 {
        return Vec::new();
    }
    let mut buf = [0u8; 1024];
    let len = proc_pidpath(pid, buf.as_mut_ptr() as *mut c_void, buf.len() as u32);
    if len > 0 {
        let n = (len as usize).min(buf.len());
        let nul = buf[..n].iter().position(|&b| b == 0).unwrap_or(n);
        let path = String::from_utf8_lossy(&buf[..nul]);
        let names = extract_app_names_from_path(&path);
        if !names.is_empty() {
            return names;
        }
    }
    process_name_for_pid(pid).into_iter().collect()
}

/// 缓存系统级 AXUIElement 并施加 20ms 硬超时，防止卡死应用拖慢或触发 CGEventTap 超时禁用
unsafe fn system_wide_ax() -> AXUIElementRef {
    *AX_SYSTEM_WIDE.get_or_init(|| {
        let sys = AXUIElementCreateSystemWide();
        if !sys.is_null() {
            let _ = AXUIElementSetMessagingTimeout(sys, 0.02);
        }
        sys as usize
    }) as AXUIElementRef
}

/// 通过辅助功能命中测试识别光标下真实 UI 归属进程（可穿透透明层并准确命中启动台 / 程序坞）
unsafe fn ax_process_name_at(pt: CGPoint) -> Option<String> {
    let sys = system_wide_ax();
    if sys.is_null() {
        return None;
    }
    let mut elem: AXUIElementRef = ptr::null();
    let err = AXUIElementCopyElementAtPosition(sys, pt.x as f32, pt.y as f32, &mut elem);
    if err != 0 || elem.is_null() {
        return None;
    }
    let mut pid: i32 = 0;
    let pid_err = AXUIElementGetPid(elem, &mut pid);
    CFRelease(elem);
    if pid_err != 0 || pid == std::process::id() as i32 {
        return None;
    }
    process_name_for_pid(pid)
}

struct AppIdentity {
    primary: String,
    aliases: Vec<String>,
}

unsafe fn app_identity_at(pt: CGPoint) -> Option<AppIdentity> {
    // 启动台（Launchpad）由 Dock 进程在非 0 窗口层渲染，常规 layer==0 遍历会漏掉
    if let Some(ax_proc) = ax_process_name_at(pt) {
        if ax_proc == "dock" {
            return Some(AppIdentity {
                primary: "launchpad".to_string(),
                aliases: vec!["launchpad".to_string(), "dock".to_string(), "com.apple.dock".to_string()],
            });
        }
    }

    let list = CGWindowListCopyWindowInfo(
        K_CG_WINDOW_LIST_OPTION_ON_SCREEN_ONLY | K_CG_WINDOW_LIST_EXCLUDE_DESKTOP_ELEMENTS,
        K_CG_NULL_WINDOW_ID,
    );
    if list.is_null() {
        return None;
    }
    let count = CFArrayGetCount(list);
    let mut found: Option<AppIdentity> = None;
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
            let mut aliases = Vec::new();
            let pid_num = CFDictionaryGetValue(dict, kCGWindowOwnerPID as CFTypeRef) as CFNumberRef;
            let mut pid: i32 = 0;
            if !pid_num.is_null()
                && CFNumberGetValue(pid_num, K_CF_NUMBER_SINT32_TYPE, &mut pid as *mut i32 as *mut c_void)
            {
                aliases = process_aliases_for_pid(pid);
            }
            let owner = CFDictionaryGetValue(dict, kCGWindowOwnerName as CFTypeRef) as CFStringRef;
            if let Some(name) = cf_string_to_rust(owner) {
                let lower = name.to_lowercase();
                if !lower.is_empty() && !aliases.contains(&lower) {
                    aliases.push(lower);
                }
            }
            if let Some(primary) = aliases.first().cloned() {
                found = Some(AppIdentity { primary, aliases });
                break;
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
    let cfg = crate::engine::config();
    let gen = cfg.generation();
    let mut new_app: Option<String> = None;

    let excluded = {
        let mut cache = match TARGET_CACHE.lock() {
            Ok(c) => c,
            Err(_) => return false,
        };
        let fresh = cache.at.map(|t| t.elapsed() < Duration::from_millis(150)).unwrap_or(false);
        let close = (cache.x - pt.x).abs() < 4.0 && (cache.y - pt.y).abs() < 4.0;
        if fresh && close && cache.cfg_gen == gen {
            return cache.excluded;
        }
        if !(fresh && close) {
            cache.x = pt.x;
            cache.y = pt.y;
            cache.at = Some(Instant::now());
            match app_identity_at(pt) {
                Some(id) => {
                    if id.primary != cache.app {
                        cache.app = id.primary;
                        if !cache.app.is_empty() && cache.app != own_app_name() {
                            new_app = Some(cache.app.clone());
                        }
                    }
                    cache.aliases = id.aliases;
                }
                None => {
                    cache.app.clear();
                    cache.aliases.clear();
                }
            }
        }
        cache.excluded = if cache.aliases.is_empty() {
            false
        } else {
            let refs: Vec<&str> = cache.aliases.iter().map(|s| s.as_str()).collect();
            cfg.read(|s| s.is_excluded_any(&refs, &[]))
        };
        cache.cfg_gen = gen;
        cache.excluded
    };

    if let Some(app) = new_app {
        if let Ok(mut last) = LAST_APP.lock() {
            if *last != app {
                *last = app;
                LAST_APP_GEN.fetch_add(1, Ordering::Release);
            }
        }
    }
    excluded
}

enum Route {
    Pass,
    Vertical(f64),
    Horizontal(f64),
}

unsafe fn reverse_event_in_place(event: CGEventRef, rev_v: bool, rev_h: bool) {
    if !rev_v && !rev_h {
        return;
    }
    // 按需读取：先读出目标轴全部字段再按 Delta -> FixedPt -> Point 顺序写回
    if rev_v {
        let delta1 = CGEventGetIntegerValueField(event, K_CG_SCROLL_WHEEL_EVENT_DELTA_AXIS1);
        let fixed1 = CGEventGetDoubleValueField(event, K_CG_SCROLL_WHEEL_EVENT_FIXED_PT_DELTA_AXIS1);
        let point1 = CGEventGetIntegerValueField(event, K_CG_SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS1);
        if delta1 != 0 || point1 != 0 || fixed1 != 0.0 {
            CGEventSetIntegerValueField(event, K_CG_SCROLL_WHEEL_EVENT_DELTA_AXIS1, delta1.wrapping_neg());
            CGEventSetDoubleValueField(event, K_CG_SCROLL_WHEEL_EVENT_FIXED_PT_DELTA_AXIS1, -fixed1);
            CGEventSetIntegerValueField(event, K_CG_SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS1, point1.wrapping_neg());
        }
    }
    if rev_h {
        let delta2 = CGEventGetIntegerValueField(event, K_CG_SCROLL_WHEEL_EVENT_DELTA_AXIS2);
        let fixed2 = CGEventGetDoubleValueField(event, K_CG_SCROLL_WHEEL_EVENT_FIXED_PT_DELTA_AXIS2);
        let point2 = CGEventGetIntegerValueField(event, K_CG_SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS2);
        if delta2 != 0 || point2 != 0 || fixed2 != 0.0 {
            CGEventSetIntegerValueField(event, K_CG_SCROLL_WHEEL_EVENT_DELTA_AXIS2, delta2.wrapping_neg());
            CGEventSetDoubleValueField(event, K_CG_SCROLL_WHEEL_EVENT_FIXED_PT_DELTA_AXIS2, -fixed2);
            CGEventSetIntegerValueField(event, K_CG_SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS2, point2.wrapping_neg());
        }
    }
}

#[inline]
fn modifier_keys_down() -> bool {
    let flags = unsafe { CGEventSourceFlagsState(K_CG_EVENT_SOURCE_STATE_COMBINED_SESSION_STATE) };
    (flags & (K_CG_EVENT_FLAG_MASK_COMMAND | K_CG_EVENT_FLAG_MASK_CONTROL | K_CG_EVENT_FLAG_MASK_ALTERNATE)) != 0
}

unsafe fn route_event(event: CGEventRef) -> Route {
    if CGEventGetIntegerValueField(event, K_CG_EVENT_SOURCE_USER_DATA) == INJECTED_TAG {
        return Route::Pass;
    }

    // 触控板 / 连续手势事件：不重复平滑，但按 Scroll Reverser 设置原地翻转方向
    let is_continuous = CGEventGetIntegerValueField(event, K_CG_SCROLL_WHEEL_EVENT_IS_CONTINUOUS) != 0;
    let has_phase = CGEventGetIntegerValueField(event, K_CG_SCROLL_WHEEL_EVENT_SCROLL_PHASE) != 0
        || CGEventGetIntegerValueField(event, K_CG_SCROLL_WHEEL_EVENT_MOMENTUM_PHASE) != 0;
    let is_trackpad = is_continuous || has_phase;

    // 钩子热路径通过单个原子加载获取全部布尔开关，零 Mutex 争用
    let flags_cfg = crate::engine::config().fast_flags();
    if is_trackpad {
        let (rev_v, rev_h) = flags_cfg.should_reverse(true);
        reverse_event_in_place(event, rev_v, rev_h);
        return Route::Pass;
    }

    let pt = CGEventGetLocation(event);
    let passthrough = target_wants_passthrough(pt);
    let flags = CGEventGetFlags(event);
    // Cmd / Ctrl / Option 组合保持原生（缩放、前进后退等），但依然遵循方向翻转设置
    let modifier_pass = (flags
        & (K_CG_EVENT_FLAG_MASK_COMMAND | K_CG_EVENT_FLAG_MASK_CONTROL | K_CG_EVENT_FLAG_MASK_ALTERNATE))
        != 0;
    let shift_down = (flags & K_CG_EVENT_FLAG_MASK_SHIFT) != 0;

    let dy = CGEventGetIntegerValueField(event, K_CG_SCROLL_WHEEL_EVENT_DELTA_AXIS1);
    let dx = CGEventGetIntegerValueField(event, K_CG_SCROLL_WHEEL_EVENT_DELTA_AXIS2);
    // 使用符号（±1 格）交给 SmoothScroll 加速算法处理，避免与 macOS 原生滚轮加速叠加
    let v_notches = if dy > 0 { 1.0 } else if dy < 0 { -1.0 } else { 0.0 };
    let h_notches = if dx > 0 { 1.0 } else if dx < 0 { -1.0 } else { 0.0 };

    match decide_scroll_route(flags_cfg, false, passthrough, modifier_pass, shift_down, v_notches, h_notches, false) {
        ScrollDecision::Pass { rev_v, rev_h } => {
            reverse_event_in_place(event, rev_v, rev_h);
            Route::Pass
        }
        ScrollDecision::SmoothVertical(n) => Route::Vertical(n),
        ScrollDecision::SmoothHorizontal(n) => Route::Horizontal(n),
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

    let params = {
        use std::cell::Cell;
        thread_local! {
            static HOOK_PARAMS: Cell<(u64, crate::scroller::Params)> =
                Cell::new((0, crate::scroller::Params::default()));
        }
        let cfg = crate::engine::config();
        let gen = cfg.generation();
        HOOK_PARAMS.with(|cell| {
            let (cached_gen, cached) = cell.get();
            if cached_gen == gen {
                cached
            } else {
                let fresh = cfg.params();
                cell.set((gen, fresh));
                fresh
            }
        })
    };
    let now = now_ms();
    if let Ok(mut sc) = SCROLLER.lock() {
        match route {
            Route::Vertical(n) => sc.vertical.push_scaled(n, now, &params, 1.0),
            Route::Horizontal(n) => sc.horizontal.push_scaled(n, now, &params, 1.0),
            Route::Pass => {}
        }
        WAKE_CV.notify_one();
    }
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
    unsafe {
        let _ = pthread_set_qos_class_self_np(QOS_CLASS_USER_INTERACTIVE, 0);
    }
    let cfg = crate::engine::config();
    let mut frame = Duration::from_secs_f64(1.0 / cfg.detected_hz() as f64);
    let mut last_hz_check = Instant::now() - Duration::from_secs(10);
    let mut next_tick: Option<Instant> = None;
    let mut cached_gen = 0u64;
    let mut params = crate::scroller::Params::default();

    loop {
        if crate::engine::should_exit() {
            break;
        }

        // 单锁条件变量等待：彻底避免丢唤醒，且空闲时重置锁相时钟
        {
            let Ok(guard) = SCROLLER.lock() else { break; };
            if !guard.is_active() {
                next_tick = None;
                let _ = WAKE_CV.wait_timeout_while(guard, Duration::from_secs(1), |sc| {
                    !sc.is_active() && !crate::engine::should_exit()
                });
                continue;
            }
        }

        if last_hz_check.elapsed() > Duration::from_secs(2) {
            last_hz_check = Instant::now();
            let hz = query_display_hz();
            cfg.set_detected_hz(hz);
            frame = Duration::from_secs_f64(1.0 / hz as f64);
        }

        // 绝对截止时间锁相帧时钟：首帧半周期起步降低起手延迟，后续严格按 frame 推进消除累计漂移
        let now_inst = Instant::now();
        let deadline = match next_tick {
            None => now_inst + frame / 2,
            Some(prev) => {
                let candidate = prev + frame;
                if candidate + frame < now_inst {
                    now_inst + frame
                } else {
                    candidate
                }
            }
        };
        next_tick = Some(deadline);
        if let Some(wait) = deadline.checked_duration_since(now_inst) {
            if !wait.is_zero() {
                std::thread::sleep(wait);
            }
        }

        // 防止惯性滚动期间用户按下 Cmd/Ctrl/Option 触发意外缩放：立即清空残余队列并停止注入
        if modifier_keys_down() {
            if let Ok(mut sc) = SCROLLER.lock() {
                sc.clear();
            }
            next_tick = None;
            continue;
        }

        let gen = cfg.generation();
        if gen != cached_gen {
            params = cfg.params();
            cached_gen = gen;
        }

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
            let _ = pthread_set_qos_class_self_np(QOS_CLASS_USER_INTERACTIVE, 0);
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

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CVTime {
    time_value: i64,
    time_scale: i32,
    flags: i32,
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    static kCGWindowLayer: CFStringRef;
    static kCGWindowBounds: CFStringRef;
    static kCGWindowOwnerName: CFStringRef;
    static kCGWindowOwnerPID: CFStringRef;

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
    fn CGEventSourceFlagsState(state_id: i32) -> CGEventFlags;
    fn CGEventGetIntegerValueField(event: CGEventRef, field: CGEventField) -> i64;
    fn CGEventSetIntegerValueField(event: CGEventRef, field: CGEventField, value: i64);
    fn CGEventGetDoubleValueField(event: CGEventRef, field: CGEventField) -> f64;
    fn CGEventSetDoubleValueField(event: CGEventRef, field: CGEventField, value: f64);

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

#[link(name = "CoreVideo", kind = "framework")]
unsafe extern "C" {
    fn CVDisplayLinkCreateWithCGDisplay(display_id: CGDirectDisplayID, display_link_out: *mut CVDisplayLinkRef) -> i32;
    fn CVDisplayLinkGetNominalOutputVideoRefreshPeriod(display_link: CVDisplayLinkRef) -> CVTime;
    fn CVDisplayLinkRelease(display_link: CVDisplayLinkRef);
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
    fn AXUIElementCreateSystemWide() -> AXUIElementRef;
    fn AXUIElementSetMessagingTimeout(element: AXUIElementRef, timeout_in_seconds: f32) -> AXError;
    fn AXUIElementCopyElementAtPosition(
        application: AXUIElementRef,
        x: f32,
        y: f32,
        element: *mut AXUIElementRef,
    ) -> AXError;
    fn AXUIElementGetPid(element: AXUIElementRef, pid: *mut i32) -> AXError;
}

#[link(name = "objc")]
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> *const c_void;
    fn sel_registerName(name: *const c_char) -> *const c_void;
    fn objc_msgSend();
}

unsafe extern "C" {
    fn proc_name(pid: i32, buffer: *mut c_void, buffersize: u32) -> i32;
    fn proc_pidpath(pid: i32, buffer: *mut c_void, buffersize: u32) -> i32;
    fn pthread_set_qos_class_self_np(qos_class: u32, relative_priority: i32) -> i32;
    fn flock(fd: i32, operation: i32) -> i32;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_app_names_handles_macos_bundles() {
        assert_eq!(
            extract_app_names_from_path("/System/Applications/Preview.app/Contents/MacOS/Preview"),
            vec!["preview"]
        );
        assert_eq!(
            extract_app_names_from_path("/Applications/Adobe Acrobat.app/Contents/MacOS/AdobeAcrobat"),
            vec!["adobe acrobat", "adobeacrobat"]
        );
    }

    #[test]
    fn reverse_event_in_place_negates_selected_axes() {
        unsafe {
            let ev = CGEventCreateScrollWheelEvent2(ptr::null(), K_CG_SCROLL_EVENT_UNIT_PIXEL, 2, 15, -8, 0);
            assert!(!ev.is_null());
            let d1 = CGEventGetIntegerValueField(ev, K_CG_SCROLL_WHEEL_EVENT_DELTA_AXIS1);
            let d2 = CGEventGetIntegerValueField(ev, K_CG_SCROLL_WHEEL_EVENT_DELTA_AXIS2);
            let p1 = CGEventGetIntegerValueField(ev, K_CG_SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS1);
            let p2 = CGEventGetIntegerValueField(ev, K_CG_SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS2);
            let f1 = CGEventGetDoubleValueField(ev, K_CG_SCROLL_WHEEL_EVENT_FIXED_PT_DELTA_AXIS1);
            let f2 = CGEventGetDoubleValueField(ev, K_CG_SCROLL_WHEEL_EVENT_FIXED_PT_DELTA_AXIS2);

            reverse_event_in_place(ev, true, false);
            assert_eq!(CGEventGetIntegerValueField(ev, K_CG_SCROLL_WHEEL_EVENT_DELTA_AXIS1), -d1);
            assert_eq!(CGEventGetIntegerValueField(ev, K_CG_SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS1), -p1);
            assert!((CGEventGetDoubleValueField(ev, K_CG_SCROLL_WHEEL_EVENT_FIXED_PT_DELTA_AXIS1) + f1).abs() < 1e-4);
            assert_eq!(CGEventGetIntegerValueField(ev, K_CG_SCROLL_WHEEL_EVENT_DELTA_AXIS2), d2);
            assert_eq!(CGEventGetIntegerValueField(ev, K_CG_SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS2), p2);
            assert!((CGEventGetDoubleValueField(ev, K_CG_SCROLL_WHEEL_EVENT_FIXED_PT_DELTA_AXIS2) - f2).abs() < 1e-4);

            reverse_event_in_place(ev, false, true);
            assert_eq!(CGEventGetIntegerValueField(ev, K_CG_SCROLL_WHEEL_EVENT_DELTA_AXIS2), -d2);
            assert_eq!(CGEventGetIntegerValueField(ev, K_CG_SCROLL_WHEEL_EVENT_POINT_DELTA_AXIS2), -p2);
            assert!((CGEventGetDoubleValueField(ev, K_CG_SCROLL_WHEEL_EVENT_FIXED_PT_DELTA_AXIS2) + f2).abs() < 1e-4);

            CFRelease(ev);
        }
    }
}
