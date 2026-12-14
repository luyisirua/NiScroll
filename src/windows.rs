#![allow(non_snake_case, non_camel_case_types)]

use crate::engine::{decide_scroll_route, ScrollDecision};
use crate::scroller::{Scroller, WHEEL_DELTA};
use std::ffi::c_void;
use std::mem::{self, ManuallyDrop};
use std::ptr;
use std::sync::atomic::{AtomicIsize, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

type BOOL = i32; type UINT = u32; type DWORD = u32; type WORD = u16; type LONG = i32;
type ULONG_PTR = usize; type WPARAM = usize; type LPARAM = isize; type LRESULT = isize;
type HANDLE = *mut c_void; type HWND = *mut c_void; type HHOOK = *mut c_void; type HKEY = isize;

const WH_MOUSE_LL: i32 = 14; const HC_ACTION: i32 = 0; const WM_QUIT: UINT = 0x0012;
const WM_MOUSEWHEEL: UINT = 0x020A; const WM_MOUSEHWHEEL: UINT = 0x020E;
const MOUSEEVENTF_WHEEL: DWORD = 0x0800; const MOUSEEVENTF_HWHEEL: DWORD = 0x1000;
const LLMHF_INJECTED: DWORD = 0x01;
const CREATE_WAITABLE_TIMER_HIGH_RESOLUTION: DWORD = 0x00000002;
const TIMER_ALL_ACCESS: DWORD = 0x001F0003; const INFINITE: DWORD = 0xFFFFFFFF;
const GA_PARENT: UINT = 1; const PROCESS_QUERY_LIMITED_INFORMATION: DWORD = 0x1000;
const TOKEN_QUERY: DWORD = 0x0008; const TOKEN_ELEVATION_CLASS: i32 = 20;
const MONITOR_DEFAULTTONEAREST: DWORD = 2;
const VK_SHIFT: i32 = 0x10; const VK_CONTROL: i32 = 0x11; const VK_MENU: i32 = 0x12;
const VK_LWIN: i32 = 0x5B; const VK_RWIN: i32 = 0x5C;
const INJECTED_TAG: ULONG_PTR = 0x4E49_5343_524F_4C4C;

const ERROR_ALREADY_EXISTS: DWORD = 183;
// Win32 定义：#define HKEY_CURRENT_USER ((HKEY)(ULONG_PTR)((LONG)0x80000001))
// 64 位 Windows 上必须先转为有符号 i32 再符号扩展到 isize（0xFFFF_FFFF_8000_0001）
const HKEY_CURRENT_USER: HKEY = 0x8000_0001u32 as i32 as isize;
const KEY_QUERY_VALUE: DWORD = 0x0001;
const KEY_SET_VALUE: DWORD = 0x0002;
const REG_SZ: DWORD = 1;

static INSTANCE_MUTEX: OnceLock<usize> = OnceLock::new();
static HOOK_THREAD_ID: OnceLock<u32> = OnceLock::new();
static ENGINE_STARTED: OnceLock<()> = OnceLock::new();
static EPOCH: OnceLock<Instant> = OnceLock::new();
static SCROLLER: Mutex<Scroller> = Mutex::new(Scroller {
    vertical: crate::scroller::Axis::DEFAULT,
    horizontal: crate::scroller::Axis::DEFAULT,
});
/// 自动复位事件：钩子收到滚轮后唤醒空闲中的动画线程
static WAKE_EVENT: AtomicIsize = AtomicIsize::new(0);

fn now_ms() -> f64 {
    EPOCH.get_or_init(Instant::now).elapsed().as_secs_f64() * 1000.0
}

fn to_wide_nul(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 单实例互斥锁：防止重复启动挂载双份低级鼠标钩子
pub(crate) fn acquire_single_instance() -> bool {
    let name = to_wide_nul("Local\\NiScroll_SingleInstance_Mutex");
    unsafe {
        let h = CreateMutexW(ptr::null_mut(), 0, name.as_ptr());
        if h.is_null() {
            return true;
        }
        if GetLastError() == ERROR_ALREADY_EXISTS {
            CloseHandle(h);
            return false;
        }
        let _ = INSTANCE_MUTEX.set(h as usize);
        true
    }
}

pub(crate) fn request_exit() {
    if let Some(id) = HOOK_THREAD_ID.get().copied() {
        unsafe { let _ = PostThreadMessageW(id, WM_QUIT, 0, 0); }
    }
    let ev = WAKE_EVENT.load(Ordering::Relaxed);
    if ev != 0 { unsafe { SetEvent(ev as HANDLE); } }
}

fn refresh_rate_of(device: *const u16) -> Option<u32> {
    unsafe {
        let mut dm: DEVMODEW = mem::zeroed();
        dm.dm_size = mem::size_of::<DEVMODEW>() as WORD;
        if EnumDisplaySettingsW(device, 0xFFFFFFFF, &mut dm as *mut DEVMODEW as *mut c_void) != 0 {
            let hz = dm.dm_display_frequency;
            if (30..=1000).contains(&hz) {
                return Some(hz);
            }
        }
    }
    None
}

/// 查询鼠标所在显示器的刷新率（多显示器不同刷新率时也能对齐）
pub(crate) fn query_display_hz() -> u32 {
    unsafe {
        let mut pt = POINT { x: 0, y: 0 };
        if GetCursorPos(&mut pt) != 0 {
            let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
            if !mon.is_null() {
                let mut info: MONITORINFOEXW = mem::zeroed();
                info.cb_size = mem::size_of::<MONITORINFOEXW>() as u32;
                if GetMonitorInfoW(mon, &mut info) != 0 {
                    if let Some(hz) = refresh_rate_of(info.sz_device.as_ptr()) { return hz; }
                }
            }
        }
    }
    refresh_rate_of(ptr::null()).unwrap_or(60)
}

const RUN_SUBKEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_VALUE: &str = "NiScroll";

pub(crate) fn is_autostart_enabled() -> bool {
    let subkey = to_wide_nul(RUN_SUBKEY);
    let value = to_wide_nul(RUN_VALUE);
    unsafe {
        let mut hkey: HKEY = 0;
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_QUERY_VALUE, &mut hkey) != 0 {
            return false;
        }
        let exists = RegQueryValueExW(
            hkey,
            value.as_ptr(),
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
            ptr::null_mut(),
        ) == 0;
        let _ = RegCloseKey(hkey);
        exists
    }
}

pub(crate) fn set_autostart_enabled(enable: bool) {
    let subkey = to_wide_nul(RUN_SUBKEY);
    let value = to_wide_nul(RUN_VALUE);
    unsafe {
        let mut hkey: HKEY = 0;
        if RegOpenKeyExW(HKEY_CURRENT_USER, subkey.as_ptr(), 0, KEY_SET_VALUE, &mut hkey) != 0 {
            return;
        }
        if enable {
            if let Ok(exe) = std::env::current_exe() {
                let cmd = to_wide_nul(&format!("\"{}\"", exe.display()));
                let cb = (cmd.len() * mem::size_of::<u16>()) as DWORD;
                let _ = RegSetValueExW(hkey, value.as_ptr(), 0, REG_SZ, cmd.as_ptr() as *const u8, cb);
            }
        } else {
            let _ = RegDeleteValueW(hkey, value.as_ptr());
        }
        let _ = RegCloseKey(hkey);
    }
}

#[inline]
unsafe fn key_down(vk: i32) -> bool { (GetAsyncKeyState(vk) as u16 & 0x8000) != 0 }

#[inline]
fn modifier_keys_down() -> bool {
    unsafe { key_down(VK_CONTROL) || key_down(VK_MENU) || key_down(VK_LWIN) || key_down(VK_RWIN) }
}

/// 鼠标下窗口的信息，按 HWND 缓存，避免每次滚轮都查询进程
struct TargetCache {
    hwnd: usize,
    exe: String,
    classes: Vec<String>,
    /// 目标是管理员权限进程而本程序不是：UIPI 会拦截注入的滚轮，必须放行原始消息
    blocked: bool,
    excluded: bool,
    cfg_gen: u64,
}
static TARGET_CACHE: Mutex<TargetCache> = Mutex::new(TargetCache {
    hwnd: 0,
    exe: String::new(),
    classes: Vec::new(),
    blocked: false,
    excluded: false,
    cfg_gen: 0,
});
/// 最近一次接收滚轮的程序（供托盘“一键切换”使用）
static LAST_APP: Mutex<String> = Mutex::new(String::new());
static LAST_APP_GEN: AtomicU64 = AtomicU64::new(0);
static SELF_ELEVATED: OnceLock<bool> = OnceLock::new();

pub(crate) fn last_scrolled_app() -> Option<String> {
    LAST_APP.lock().ok().filter(|s| !s.is_empty()).map(|s| s.clone())
}

#[inline]
pub(crate) fn last_scrolled_app_gen() -> u64 {
    LAST_APP_GEN.load(Ordering::Acquire)
}

unsafe fn token_elevated(process: HANDLE) -> Option<bool> {
    let mut token: HANDLE = ptr::null_mut();
    if OpenProcessToken(process, TOKEN_QUERY, &mut token) == 0 { return None; }
    let mut elevation: DWORD = 0;
    let mut ret: DWORD = 0;
    let ok = GetTokenInformation(token, TOKEN_ELEVATION_CLASS, &mut elevation as *mut _ as *mut c_void, 4, &mut ret) != 0;
    CloseHandle(token);
    ok.then_some(elevation != 0)
}

fn self_elevated() -> bool {
    *SELF_ELEVATED.get_or_init(|| unsafe { token_elevated(GetCurrentProcess()).unwrap_or(false) })
}

unsafe fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    let n = GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
    if n <= 0 { return String::new(); }
    String::from_utf16_lossy(&buf[..n as usize]).to_lowercase()
}

unsafe fn refresh_target(cache: &mut TargetCache, hwnd: HWND) {
    cache.hwnd = hwnd as usize;
    cache.exe.clear();
    cache.classes.clear();
    cache.blocked = false;

    // 收集命中窗口及其祖先窗口的类名，支持 “exe:类名” 规则
    let mut w = hwnd;
    for _ in 0..16 {
        if w.is_null() { break; }
        let c = class_name(w);
        if !c.is_empty() { cache.classes.push(c); }
        w = GetAncestor(w, GA_PARENT);
        if w == GetDesktopWindow() { break; }
    }

    let mut pid: DWORD = 0;
    GetWindowThreadProcessId(hwnd, &mut pid);
    if pid == 0 { return; }
    let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
    if h.is_null() {
        // 连受限查询都打不开，多半是高权限/受保护进程，注入也会被拦截
        cache.blocked = !self_elevated();
        return;
    }
    let mut buf = [0u16; 520];
    let mut len = buf.len() as DWORD;
    if QueryFullProcessImageNameW(h, 0, buf.as_mut_ptr(), &mut len) != 0 {
        let path = String::from_utf16_lossy(&buf[..len as usize]);
        cache.exe = path.rsplit(['\\', '/']).next().unwrap_or("").to_lowercase();
    }
    if !self_elevated() {
        cache.blocked = token_elevated(h).unwrap_or(true);
    }
    CloseHandle(h);
}

/// 返回 `(是否被排除平滑, 是否因 UIPI 高权限受阻无法注入)`
unsafe fn target_state(x: LONG, y: LONG) -> (bool, bool) {
    let hwnd = WindowFromPoint(POINT { x, y });
    if hwnd.is_null() { return (false, false); }
    let cfg = crate::engine::config();
    let gen = cfg.generation();
    let Ok(mut cache) = TARGET_CACHE.lock() else { return (false, false); };
    if cache.hwnd != hwnd as usize {
        refresh_target(&mut cache, hwnd);
        cache.cfg_gen = 0;
        if !cache.exe.is_empty() && cache.exe != own_exe() {
            if let Ok(mut last) = LAST_APP.lock() {
                if *last != cache.exe {
                    *last = cache.exe.clone();
                    LAST_APP_GEN.fetch_add(1, Ordering::Release);
                }
            }
        }
    }
    if cache.blocked { return (true, true); }
    if cache.exe.is_empty() { return (false, false); }
    if cache.cfg_gen != gen {
        cache.excluded = cfg.read(|s| s.is_excluded(&cache.exe, &cache.classes));
        cache.cfg_gen = gen;
    }
    (cache.excluded, false)
}

fn own_exe() -> &'static str {
    static OWN: OnceLock<String> = OnceLock::new();
    OWN.get_or_init(|| {
        std::env::current_exe().ok()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_lowercase()))
            .unwrap_or_default()
    })
}

enum Route {
    Pass,
    ReverseImmediate(DWORD, i32),
    Vertical(f64),
    Horizontal(f64),
}

unsafe fn route_wheel(msg: UINT, delta: i32, info: &MSLLHOOKSTRUCT) -> Route {
    if delta == 0 { return Route::Pass; }
    // 无论是否平滑都先识别目标程序，保证托盘里的“当前程序”始终准确
    let (excluded, blocked) = target_state(info.pt.x, info.pt.y);
    // 目标为高权限进程时 UIPI 会拦截 SendInput，必须原样放行避免滚动失效
    if blocked { return Route::Pass; }

    // 非 120 整数倍的增量来自触控板/高精度滚轮，不做平滑，但遵循方向翻转设置
    let is_trackpad = delta % (WHEEL_DELTA as i32) != 0;
    let flags_cfg = crate::engine::config().fast_flags();
    let modifier_pass = modifier_keys_down();
    let shift_down = key_down(VK_SHIFT);

    let notches = delta as f64 / WHEEL_DELTA;
    let (v_notches, h_notches) = if msg == WM_MOUSEWHEEL {
        (notches, 0.0)
    } else {
        (0.0, notches)
    };

    match decide_scroll_route(
        flags_cfg,
        is_trackpad,
        excluded,
        modifier_pass,
        shift_down,
        v_notches,
        h_notches,
        true,
    ) {
        ScrollDecision::Pass { rev_v, rev_h } => {
            if msg == WM_MOUSEWHEEL && rev_v {
                Route::ReverseImmediate(MOUSEEVENTF_WHEEL, delta.wrapping_neg())
            } else if msg == WM_MOUSEHWHEEL && rev_h {
                Route::ReverseImmediate(MOUSEEVENTF_HWHEEL, delta.wrapping_neg())
            } else {
                Route::Pass
            }
        }
        ScrollDecision::SmoothVertical(n) => Route::Vertical(n),
        ScrollDecision::SmoothHorizontal(n) => Route::Horizontal(n),
    }
}

unsafe extern "system" fn low_level_mouse_proc(n_code: i32, w_param: WPARAM, l_param: LPARAM) -> LRESULT {
    if n_code == HC_ACTION && l_param != 0 {
        let msg = w_param as UINT;
        if msg == WM_MOUSEWHEEL || msg == WM_MOUSEHWHEEL {
            let info = &*(l_param as *const MSLLHOOKSTRUCT);
            if info.dw_extra_info != INJECTED_TAG && (info.flags & LLMHF_INJECTED) == 0 {
                let delta = ((info.mouse_data >> 16) as i16) as i32;
                match route_wheel(msg, delta, info) {
                    Route::Pass => {}
                    Route::ReverseImmediate(flags, rev_delta) => {
                        send_wheel(flags, rev_delta);
                        return 1;
                    }
                    Route::Vertical(n) => {
                        let params = cached_hook_params();
                        let now = now_ms();
                        if let Ok(mut sc) = SCROLLER.lock() {
                            sc.vertical.push(n, now, &params);
                        }
                        let ev = WAKE_EVENT.load(Ordering::Relaxed);
                        if ev != 0 { SetEvent(ev as HANDLE); }
                        return 1;
                    }
                    Route::Horizontal(n) => {
                        let params = cached_hook_params();
                        let now = now_ms();
                        if let Ok(mut sc) = SCROLLER.lock() {
                            sc.horizontal.push(n, now, &params);
                        }
                        let ev = WAKE_EVENT.load(Ordering::Relaxed);
                        if ev != 0 { SetEvent(ev as HANDLE); }
                        return 1;
                    }
                }
            }
        }
    }
    CallNextHookEx(ptr::null_mut(), n_code, w_param, l_param)
}

fn cached_hook_params() -> crate::scroller::Params {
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
}

fn send_wheel(flags: DWORD, delta: i32) {
    if delta == 0 { return; }
    unsafe {
        let input = INPUT {
            type_: 0,
            input: INPUT_UNION {
                mi: ManuallyDrop::new(MOUSEINPUT { dx: 0, dy: 0, mouse_data: delta, dw_flags: flags, time: 0, dw_extra_info: INJECTED_TAG }),
            },
        };
        let _ = SendInput(1, &input, mem::size_of::<INPUT>() as i32);
    }
}

struct FrameTimer(HANDLE);
impl FrameTimer {
    fn new() -> Self {
        unsafe { FrameTimer(CreateWaitableTimerExW(ptr::null_mut(), ptr::null(), CREATE_WAITABLE_TIMER_HIGH_RESOLUTION, TIMER_ALL_ACCESS)) }
    }
    fn sleep(&self, d: Duration) {
        let us = d.as_micros() as i64;
        if us <= 0 { return; }
        unsafe {
            if !self.0.is_null() {
                let due: i64 = -(us * 10);
                if SetWaitableTimer(self.0, &due, 0, None, ptr::null_mut(), 0) != 0 {
                    WaitForSingleObject(self.0, INFINITE);
                    return;
                }
            }
        }
        std::thread::sleep(d);
    }
}
impl Drop for FrameTimer { fn drop(&mut self) { if !self.0.is_null() { unsafe { CloseHandle(self.0); } } } }

fn ticker_loop() {
    let timer = FrameTimer::new();
    let wake = WAKE_EVENT.load(Ordering::Relaxed) as HANDLE;
    let cfg = crate::engine::config();
    let mut frame = Duration::from_secs_f64(1.0 / cfg.detected_hz() as f64);
    let mut last_hz_check = Instant::now() - Duration::from_secs(10);
    let mut next_tick: Option<Instant> = None;
    let mut cached_gen = 0u64;
    let mut params = crate::scroller::Params::default();

    loop {
        if crate::engine::should_exit() { break; }

        let active = SCROLLER.lock().map(|s| s.is_active()).unwrap_or(false);
        if !active {
            next_tick = None;
            unsafe { WaitForSingleObject(wake, 1000); }
            continue;
        }

        if last_hz_check.elapsed() > Duration::from_secs(2) {
            last_hz_check = Instant::now();
            let hz = query_display_hz();
            cfg.set_detected_hz(hz);
            frame = Duration::from_secs_f64(1.0 / hz as f64);
        }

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
                timer.sleep(wait);
            }
        }

        // 防止惯性滚动期间按下 Ctrl/Alt/Win 触发意外缩放：立即清空残余队列并停止注入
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
        send_wheel(MOUSEEVENTF_WHEEL, v);
        send_wheel(MOUSEEVENTF_HWHEEL, h);
    }
}

pub(crate) fn start_engine() {
    let _ = ENGINE_STARTED.get_or_init(|| {
        let _ = now_ms();
        unsafe {
            let ev = CreateEventW(ptr::null_mut(), 0, 0, ptr::null());
            WAKE_EVENT.store(ev as isize, Ordering::Relaxed);
        }

        let _ = std::thread::Builder::new().name("niscroll-hook".into()).spawn(move || unsafe {
            let _ = HOOK_THREAD_ID.set(GetCurrentThreadId());
            // THREAD_PRIORITY_TIME_CRITICAL：钩子必须极快返回，否则系统会卸载它
            let _ = SetThreadPriority(GetCurrentThread(), 15);
            let hook = SetWindowsHookExW(WH_MOUSE_LL, Some(low_level_mouse_proc), GetModuleHandleW(ptr::null()), 0);
            if hook.is_null() { return; }
            let mut msg: MSG = mem::zeroed();
            while GetMessageW(&mut msg, ptr::null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            let _ = UnhookWindowsHookEx(hook);
        });

        let _ = std::thread::Builder::new().name("niscroll-ticker".into()).spawn(move || {
            unsafe { let _ = SetThreadPriority(GetCurrentThread(), 2); }
            ticker_loop();
        });
    });
}

#[allow(dead_code)]
#[repr(C)]
#[derive(Clone, Copy)]
struct DEVMODEW {
    dm_device_name: [u16; 32],
    dm_spec_version: WORD,
    dm_driver_version: WORD,
    dm_size: WORD,
    dm_driver_extra: WORD,
    dm_fields: DWORD,
    _pad: [u8; 108],
    dm_display_frequency: DWORD,
    _tail: [u8; 32],
}

#[allow(dead_code)] #[repr(C)] #[derive(Clone, Copy)] struct POINT { x: LONG, y: LONG }
#[allow(dead_code)] #[repr(C)] #[derive(Clone, Copy)] struct RECT { l: LONG, t: LONG, r: LONG, b: LONG }
#[allow(dead_code)] #[repr(C)] #[derive(Clone, Copy)] struct MONITORINFOEXW { cb_size: DWORD, rc_monitor: RECT, rc_work: RECT, dw_flags: DWORD, sz_device: [u16; 32] }
#[allow(dead_code)] #[repr(C)] #[derive(Clone, Copy)] struct MSLLHOOKSTRUCT { pt: POINT, mouse_data: DWORD, flags: DWORD, time: DWORD, dw_extra_info: ULONG_PTR }
#[allow(dead_code)] #[repr(C)] #[derive(Clone, Copy)] struct MSG { hwnd: HWND, message: UINT, w_param: WPARAM, l_param: LPARAM, time: DWORD, pt_x: LONG, pt_y: LONG, l_private: DWORD }
#[allow(dead_code)] #[repr(C)] #[derive(Clone, Copy)] struct INPUT { type_: DWORD, input: INPUT_UNION }
#[allow(dead_code)] #[repr(C)] #[derive(Clone, Copy)] union INPUT_UNION { mi: ManuallyDrop<MOUSEINPUT>, ki: ManuallyDrop<KEYBDINPUT> }
#[allow(dead_code)] #[repr(C)] #[derive(Clone, Copy)] struct MOUSEINPUT { dx: LONG, dy: LONG, mouse_data: i32, dw_flags: DWORD, time: DWORD, dw_extra_info: ULONG_PTR }
#[allow(dead_code)] #[repr(C)] #[derive(Clone, Copy)] struct KEYBDINPUT { w_vk: WORD, w_scan: WORD, dw_flags: DWORD, time: DWORD, dw_extra_info: ULONG_PTR }

#[link(name = "user32")] #[link(name = "kernel32")] #[link(name = "advapi32")]
unsafe extern "system" {
    fn EnumDisplaySettingsW(lpsz_device_name: *const u16, i_mode_num: DWORD, lp_dev_mode: *mut c_void) -> BOOL;
    fn GetCursorPos(p: *mut POINT) -> BOOL;
    fn MonitorFromPoint(pt: POINT, flags: DWORD) -> HANDLE;
    fn GetMonitorInfoW(m: HANDLE, info: *mut MONITORINFOEXW) -> BOOL;
    fn WindowFromPoint(pt: POINT) -> HWND;
    fn GetAncestor(h: HWND, flags: UINT) -> HWND;
    fn GetWindowThreadProcessId(h: HWND, pid: *mut DWORD) -> DWORD;
    fn OpenProcess(access: DWORD, inherit: BOOL, pid: DWORD) -> HANDLE;
    fn GetClassNameW(h: HWND, buf: *mut u16, max: i32) -> i32;
    fn GetDesktopWindow() -> HWND;
    fn GetCurrentProcess() -> HANDLE;
    fn OpenProcessToken(p: HANDLE, access: DWORD, token: *mut HANDLE) -> BOOL;
    fn GetTokenInformation(t: HANDLE, class: i32, info: *mut c_void, len: DWORD, ret: *mut DWORD) -> BOOL;
    fn QueryFullProcessImageNameW(h: HANDLE, flags: DWORD, name: *mut u16, size: *mut DWORD) -> BOOL;
    fn PostThreadMessageW(id: DWORD, msg: UINT, wp: WPARAM, lp: LPARAM) -> BOOL;
    fn GetCurrentThreadId() -> DWORD; fn GetCurrentThread() -> HANDLE; fn SetThreadPriority(h: HANDLE, p: i32) -> BOOL;
    fn GetModuleHandleW(name: *const u16) -> HANDLE;
    fn GetAsyncKeyState(vk: i32) -> i16;
    fn SetWindowsHookExW(id: i32, lpfn: Option<unsafe extern "system" fn(i32, WPARAM, LPARAM) -> LRESULT>, hmod: HANDLE, tid: DWORD) -> HHOOK;
    fn CallNextHookEx(hhk: HHOOK, nc: i32, wp: WPARAM, lp: LPARAM) -> LRESULT; fn UnhookWindowsHookEx(hhk: HHOOK) -> BOOL;
    fn SendInput(c: UINT, p: *const INPUT, cb: i32) -> UINT; fn DispatchMessageW(m: *const MSG) -> isize;
    fn GetMessageW(m: *mut MSG, h: HWND, min: UINT, max: UINT) -> i32; fn TranslateMessage(m: *const MSG) -> i32;
    fn CreateWaitableTimerExW(a: *mut c_void, n: *const u16, f: DWORD, acc: DWORD) -> HANDLE;
    fn SetWaitableTimer(h: HANDLE, due: *const i64, p: LONG, cb: Option<unsafe extern "system" fn(*mut c_void, DWORD, DWORD)>, arg: *mut c_void, res: BOOL) -> BOOL;
    fn CreateEventW(a: *mut c_void, manual: BOOL, initial: BOOL, name: *const u16) -> HANDLE;
    fn CreateMutexW(a: *mut c_void, initial_owner: BOOL, name: *const u16) -> HANDLE;
    fn GetLastError() -> DWORD;
    fn SetEvent(h: HANDLE) -> BOOL;
    fn WaitForSingleObject(h: HANDLE, ms: DWORD) -> DWORD; fn CloseHandle(h: HANDLE) -> BOOL;
    fn RegOpenKeyExW(hkey: HKEY, subkey: *const u16, opts: DWORD, sam: DWORD, result: *mut HKEY) -> LONG;
    fn RegQueryValueExW(hkey: HKEY, name: *const u16, reserved: *mut DWORD, typ: *mut DWORD, data: *mut u8, cb_data: *mut DWORD) -> LONG;
    fn RegSetValueExW(hkey: HKEY, name: *const u16, reserved: DWORD, typ: DWORD, data: *const u8, cb_data: DWORD) -> LONG;
    fn RegDeleteValueW(hkey: HKEY, name: *const u16) -> LONG;
    fn RegCloseKey(hkey: HKEY) -> LONG;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn devmodew_layout_matches_win32() {
        assert_eq!(mem::size_of::<DEVMODEW>(), 220);
        let dm: DEVMODEW = unsafe { mem::zeroed() };
        let base = &dm as *const DEVMODEW as usize;
        assert_eq!(&dm.dm_size as *const WORD as usize - base, 68);
        assert_eq!(&dm.dm_display_frequency as *const DWORD as usize - base, 184);
    }

    #[test]
    fn hkey_current_user_matches_win32() {
        assert_eq!(HKEY_CURRENT_USER, -2_147_483_647isize);
        #[cfg(target_pointer_width = "64")]
        assert_eq!(HKEY_CURRENT_USER as usize, 0xFFFF_FFFF_8000_0001usize);
    }
}
