use crate::scroller::Params;
use std::env;
use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

static CONFIG: OnceLock<Arc<ScrollConfig>> = OnceLock::new();
static EXIT_REQUESTED: AtomicBool = AtomicBool::new(false);

/// 与 SmoothScroll (Windows) 默认值保持一致
pub(crate) mod defaults {
    pub const STEP_PX: f64 = 100.0;
    pub const ANIMATION_MS: f64 = 360.0;
    pub const ACCEL_DELTA_MS: f64 = 70.0;
    pub const ACCEL_MAX: f64 = 7.0;
    pub const TAIL_HEAD_RATIO: f64 = 3.0;
}

pub(crate) mod limits {
    pub const STEP_PX: (f64, f64) = (10.0, 500.0);
    pub const ANIMATION_MS: (f64, f64) = (50.0, 1500.0);
    pub const ACCEL_DELTA_MS: (f64, f64) = (5.0, 300.0);
    pub const ACCEL_MAX: (f64, f64) = (1.0, 20.0);
    pub const TAIL_HEAD_RATIO: (f64, f64) = (0.0, 10.0);
}

#[derive(Clone, Debug)]
pub(crate) struct Settings {
    pub smooth_enabled: bool,
    pub is_zh: bool,
    pub step_px: f64,
    pub animation_ms: f64,
    pub accel_delta_ms: f64,
    pub accel_max: f64,
    pub tail_head_ratio: f64,
    pub easing: bool,
    pub shift_horizontal: bool,
    pub horizontal_smooth: bool,
    /// 翻转垂直滚动
    pub reverse_vertical: bool,
    /// 翻转水平滚动
    pub reverse_horizontal: bool,
    /// 翻转触摸板
    pub reverse_trackpad: bool,
    /// 翻转鼠标
    pub reverse_mouse: bool,
    /// 用户排除规则：`进程名` 或 `进程名:窗口类名`（均为小写），命中时原样放行滚轮
    pub excluded_apps: Vec<String>,
    /// 强制平滑：用于覆盖内置排除名单
    pub included_apps: Vec<String>,
    /// 是否启用内置的“离散滚动”程序名单
    pub builtin_exclusions: bool,
}

/// 内置排除名单：这些程序把每条滚轮消息当成一次“翻页/切图/固定步进”，
/// 不按 delta 比例累加，拆分后的小增量会被放大成几十次翻页。原样放行最符合用户预期。
#[cfg(target_os = "windows")]
pub(crate) const BUILTIN_EXCLUSIONS: &[&str] = &[
    // PDF / 电子书阅读器
    "sumatrapdf.exe",
    "acrord32.exe",
    "acrobat.exe",
    "foxitpdfreader.exe",
    "foxitreader.exe",
    "foxitphantompdf.exe",
    "foxitpdfeditor.exe",
    "pdfxedit.exe",
    "cdisplayex.exe",
    // 看图软件（滚轮通常是切图或缩放）
    "i_view32.exe",
    "i_view64.exe",
    "honeyview.exe",
    "bandiview.exe",
    "imageglass.exe",
    "xnview.exe",
    "xnviewmp.exe",
    "fsviewer.exe",
    "nomacs.exe",
    "qimgv.exe",
    "jpegview.exe",
    "photos.exe",
    "microsoft.photos.exe",
    // 远程桌面：远端会自行处理，拆分只会放大网络消息量
    "mstsc.exe",
];

#[cfg(target_os = "macos")]
pub(crate) const BUILTIN_EXCLUSIONS: &[&str] = &[
    // PDF / 电子书阅读器
    "preview",
    "skim",
    "adobe acrobat",
    "adobe reader",
    "adobeacrobat",
    "foxit pdf reader",
    "foxit pdf editor",
    // 看图软件
    "xee",
    "phoenix slides",
    "xnviewmp",
    "qview",
    "lilyview",
    // 远程桌面
    "microsoft remote desktop",
    "windows app",
    // 启动台 / 程序坞（翻页式滚动）
    "launchpad",
    "dock",
];

impl Default for Settings {
    fn default() -> Self {
        Self {
            smooth_enabled: true,
            is_zh: true,
            step_px: defaults::STEP_PX,
            animation_ms: defaults::ANIMATION_MS,
            accel_delta_ms: defaults::ACCEL_DELTA_MS,
            accel_max: defaults::ACCEL_MAX,
            tail_head_ratio: defaults::TAIL_HEAD_RATIO,
            easing: true,
            shift_horizontal: true,
            horizontal_smooth: true,
            reverse_vertical: cfg!(target_os = "macos"),
            reverse_horizontal: false,
            reverse_trackpad: false,
            reverse_mouse: cfg!(target_os = "macos"),
            excluded_apps: Vec::new(),
            included_apps: Vec::new(),
            builtin_exclusions: true,
        }
    }
}

fn parse_bool(v: &str) -> bool {
    matches!(v.trim(), "1" | "true" | "yes" | "on")
}

/// 规范化单条规则：去引号与路径、补全 .exe、全部小写。支持 `exe:窗口类名`。
fn normalize_rule(raw: &str) -> Option<String> {
    let raw = raw.trim().trim_matches('"').to_lowercase();
    if raw.is_empty() {
        return None;
    }
    let mut name = match raw.rfind(['\\', '/']) {
        Some(pos) => raw[pos + 1..].to_string(),
        None => raw,
    };
    let class = match name.split_once(':') {
        Some((exe, cls)) => {
            let cls = cls.trim().to_string();
            name = exe.trim().to_string();
            (!cls.is_empty()).then_some(cls)
        }
        None => None,
    };
    if name.is_empty() {
        return None;
    }
    #[cfg(target_os = "windows")]
    if !name.contains('.') {
        name.push_str(".exe");
    }
    #[cfg(target_os = "macos")]
    {
        if let Some(stripped) = name.strip_suffix(".app") {
            name = stripped.to_string();
        }
        if name == "启动台" {
            name = "launchpad".to_string();
        } else if name == "程序坞" {
            name = "dock".to_string();
        }
    }
    Some(match class {
        Some(c) => format!("{name}:{c}"),
        None => name,
    })
}

pub(crate) fn parse_app_list(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for raw in text.split([',', ';', '\n', '|']) {
        if let Some(rule) = normalize_rule(raw) {
            if !out.contains(&rule) {
                out.push(rule);
            }
        }
    }
    out
}

/// `exe` 为小写进程名，`classes` 为鼠标下窗口及其祖先窗口的小写类名
fn rule_matches(rule: &str, exe: &str, classes: &[String]) -> bool {
    match rule.split_once(':') {
        Some((e, c)) => e == exe && classes.iter().any(|k| k == c),
        None => rule == exe,
    }
}

impl Settings {
    pub fn is_excluded(&self, exe: &str, classes: &[String]) -> bool {
        if self.excluded_apps.iter().any(|r| rule_matches(r, exe, classes)) {
            return true;
        }
        if self.included_apps.iter().any(|r| rule_matches(r, exe, classes)) {
            return false;
        }
        self.builtin_exclusions && BUILTIN_EXCLUSIONS.iter().any(|r| rule_matches(r, exe, classes))
    }

    /// 托盘“一键切换”：返回切换后是否处于排除状态
    pub fn toggle_app(&mut self, exe: &str) -> bool {
        let exe = exe.to_lowercase();
        if self.is_excluded(&exe, &[]) {
            self.excluded_apps.retain(|r| *r != exe);
            if self.is_excluded(&exe, &[]) {
                self.included_apps.push(exe);
            }
            false
        } else {
            self.included_apps.retain(|r| *r != exe);
            if !self.is_excluded(&exe, &[]) {
                self.excluded_apps.push(exe);
            }
            true
        }
    }

    pub fn included_text(&self) -> String {
        self.included_apps.join(", ")
    }
    pub fn clamp(&mut self) {
        let c = |v: f64, (lo, hi): (f64, f64), def: f64| if v.is_finite() { v.clamp(lo, hi) } else { def };
        self.step_px = c(self.step_px, limits::STEP_PX, defaults::STEP_PX);
        self.animation_ms = c(self.animation_ms, limits::ANIMATION_MS, defaults::ANIMATION_MS);
        self.accel_delta_ms = c(self.accel_delta_ms, limits::ACCEL_DELTA_MS, defaults::ACCEL_DELTA_MS);
        self.accel_max = c(self.accel_max, limits::ACCEL_MAX, defaults::ACCEL_MAX);
        self.tail_head_ratio = c(self.tail_head_ratio, limits::TAIL_HEAD_RATIO, defaults::TAIL_HEAD_RATIO);
    }

    pub fn params(&self) -> Params {
        Params {
            step_px: self.step_px,
            animation_ms: self.animation_ms,
            accel_delta_ms: self.accel_delta_ms,
            accel_max: self.accel_max,
            tail_head_ratio: self.tail_head_ratio,
            easing: self.easing,
        }
    }

    pub fn excluded_text(&self) -> String {
        self.excluded_apps.join(", ")
    }

    pub fn is_launchpad_smooth(&self) -> bool {
        !self.is_excluded("launchpad", &[])
    }

    pub fn set_launchpad_smooth(&mut self, smooth: bool) {
        if smooth {
            self.excluded_apps.retain(|r| r != "launchpad" && r != "dock");
            if self.is_excluded("launchpad", &[]) && !self.included_apps.iter().any(|r| r == "launchpad") {
                self.included_apps.push("launchpad".to_string());
            }
        } else {
            self.included_apps.retain(|r| r != "launchpad" && r != "dock");
            if !self.is_excluded("launchpad", &[]) && !self.excluded_apps.iter().any(|r| r == "launchpad") {
                self.excluded_apps.push("launchpad".to_string());
            }
        }
    }

    /// 返回当前设备是否需要翻转 `(垂直, 水平)`
    pub fn should_reverse(&self, is_trackpad: bool) -> (bool, bool) {
        let device_match = if is_trackpad {
            self.reverse_trackpad
        } else {
            self.reverse_mouse
        };
        if !device_match {
            return (false, false);
        }
        (self.reverse_vertical, self.reverse_horizontal)
    }

    fn apply_kv(&mut self, k: &str, v: &str) {
        let num = || v.trim().parse::<f64>().ok();
        match k.trim() {
            "smooth_enabled" => self.smooth_enabled = parse_bool(v),
            "is_zh" => self.is_zh = parse_bool(v),
            "step_px" => if let Some(x) = num() { self.step_px = x },
            "animation_ms" => if let Some(x) = num() { self.animation_ms = x },
            "accel_delta_ms" => if let Some(x) = num() { self.accel_delta_ms = x },
            "accel_max" => if let Some(x) = num() { self.accel_max = x },
            "tail_head_ratio" => if let Some(x) = num() { self.tail_head_ratio = x },
            "easing" => self.easing = parse_bool(v),
            "shift_horizontal" => self.shift_horizontal = parse_bool(v),
            "horizontal_smooth" => self.horizontal_smooth = parse_bool(v),
            // 兼容旧配置中的 reverse 字段
            "reverse" => {
                let on = parse_bool(v);
                self.reverse_vertical = on;
                self.reverse_mouse = on;
                if !on {
                    self.reverse_horizontal = false;
                }
            }
            "reverse_vertical" => self.reverse_vertical = parse_bool(v),
            "reverse_horizontal" => self.reverse_horizontal = parse_bool(v),
            "reverse_trackpad" => self.reverse_trackpad = parse_bool(v),
            "reverse_mouse" => self.reverse_mouse = parse_bool(v),
            "excluded_apps" => self.excluded_apps = parse_app_list(v),
            "included_apps" => self.included_apps = parse_app_list(v),
            "builtin_exclusions" => self.builtin_exclusions = parse_bool(v),
            _ => {}
        }
    }

    pub fn from_text(text: &str) -> Self {
        let mut s = Self::default();
        for line in text.lines() {
            let line = line.trim();
            if line.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = line.split_once('=') {
                s.apply_kv(k, v);
            }
        }
        s.clamp();
        s
    }

    pub fn to_text(&self) -> String {
        format!(
            "smooth_enabled={}\nis_zh={}\nstep_px={}\nanimation_ms={}\naccel_delta_ms={}\naccel_max={}\ntail_head_ratio={}\neasing={}\nshift_horizontal={}\nhorizontal_smooth={}\nreverse_vertical={}\nreverse_horizontal={}\nreverse_trackpad={}\nreverse_mouse={}\nexcluded_apps={}\nincluded_apps={}\nbuiltin_exclusions={}\n",
            self.smooth_enabled,
            self.is_zh,
            self.step_px,
            self.animation_ms,
            self.accel_delta_ms,
            self.accel_max,
            self.tail_head_ratio,
            self.easing,
            self.shift_horizontal,
            self.horizontal_smooth,
            self.reverse_vertical,
            self.reverse_horizontal,
            self.reverse_trackpad,
            self.reverse_mouse,
            self.excluded_apps.join(","),
            self.included_apps.join(","),
            self.builtin_exclusions,
        )
    }
}

#[derive(Debug)]
pub(crate) struct ScrollConfig {
    settings: Mutex<Settings>,
    /// 每次修改设置都会自增，供钩子线程失效缓存
    generation: AtomicU64,
    detected_hz: AtomicU32,
}

impl ScrollConfig {
    pub fn new() -> Self {
        let settings = Self::config_path()
            .and_then(|p| fs::read_to_string(p).ok())
            .map(|t| Settings::from_text(&t))
            .unwrap_or_default();
        let this = Self {
            settings: Mutex::new(settings),
            generation: AtomicU64::new(0),
            detected_hz: AtomicU32::new(60),
        };
        this.save_to_disk();
        this
    }

    fn config_path() -> Option<PathBuf> {
        #[cfg(target_os = "windows")]
        {
            Some(PathBuf::from(env::var_os("USERPROFILE")?).join("Documents").join("NiScroll").join("config.txt"))
        }
        #[cfg(target_os = "macos")]
        {
            Some(PathBuf::from(env::var_os("HOME")?).join("Library").join("Application Support").join("NiScroll").join("config.txt"))
        }
    }

    fn save_to_disk(&self) {
        let Some(path) = Self::config_path() else { return; };
        if let Some(p) = path.parent() {
            let _ = fs::create_dir_all(p);
        }
        let text = self.read(|s| s.to_text());
        let _ = fs::write(path, text);
    }

    /// 读取设置（持锁时间极短，钩子线程中也可安全调用）
    pub fn read<R>(&self, f: impl FnOnce(&Settings) -> R) -> R {
        let guard = self.settings.lock().unwrap_or_else(|e| e.into_inner());
        f(&guard)
    }

    /// 修改设置、自动约束取值范围并写入磁盘
    pub fn update(&self, f: impl FnOnce(&mut Settings)) {
        {
            let mut guard = self.settings.lock().unwrap_or_else(|e| e.into_inner());
            f(&mut guard);
            guard.clamp();
        }
        self.generation.fetch_add(1, Ordering::Relaxed);
        self.save_to_disk();
    }

    pub fn reset_defaults(&self) {
        self.update(|s| {
            // 只重置手感参数，开关状态和程序规则保留
            let keep = s.clone();
            *s = Settings::default();
            s.smooth_enabled = keep.smooth_enabled;
            s.is_zh = keep.is_zh;
            s.excluded_apps = keep.excluded_apps;
            s.included_apps = keep.included_apps;
            s.builtin_exclusions = keep.builtin_exclusions;
        });
    }

    /// 切换某程序的平滑状态，返回切换后是否被排除
    pub fn toggle_app(&self, exe: &str) -> bool {
        let mut result = false;
        self.update(|s| result = s.toggle_app(exe));
        result
    }

    pub fn is_app_excluded(&self, exe: &str) -> bool {
        self.read(|s| s.is_excluded(&exe.to_lowercase(), &[]))
    }

    pub fn snapshot(&self) -> Settings { self.read(|s| s.clone()) }
    pub fn generation(&self) -> u64 { self.generation.load(Ordering::Relaxed) }
    pub fn smooth_enabled(&self) -> bool { self.read(|s| s.smooth_enabled) }
    pub fn is_zh(&self) -> bool { self.read(|s| s.is_zh) }
    pub fn params(&self) -> Params { self.read(|s| s.params()) }
    pub fn detected_hz(&self) -> u32 { self.detected_hz.load(Ordering::Relaxed).max(30) }
    pub fn set_detected_hz(&self, hz: u32) { self.detected_hz.store(hz.clamp(30, 500), Ordering::Relaxed); }
}

pub(crate) fn init_config(cfg: Arc<ScrollConfig>) { let _ = CONFIG.set(cfg); }
pub(crate) fn config() -> &'static ScrollConfig { CONFIG.get().expect("Config not initialized") }
pub(crate) fn request_exit() { EXIT_REQUESTED.store(true, Ordering::Relaxed); }
pub(crate) fn should_exit() -> bool { EXIT_REQUESTED.load(Ordering::Relaxed) }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let mut s = Settings::default();
        s.step_px = 150.0;
        s.reverse_vertical = true;
        s.reverse_horizontal = true;
        s.reverse_trackpad = true;
        s.reverse_mouse = false;
        #[cfg(target_os = "windows")]
        {
            s.excluded_apps = parse_app_list("Game, C:\\x\\Foo.EXE; bar.exe");
            let t = Settings::from_text(&s.to_text());
            assert_eq!(t.step_px, 150.0);
            assert!(t.reverse_vertical && t.reverse_horizontal && t.reverse_trackpad && !t.reverse_mouse);
            assert_eq!(t.excluded_apps, vec!["game.exe", "foo.exe", "bar.exe"]);
        }
        #[cfg(target_os = "macos")]
        {
            s.excluded_apps = parse_app_list("Preview.app, /Applications/Skim.app; Firefox, 启动台");
            let t = Settings::from_text(&s.to_text());
            assert_eq!(t.step_px, 150.0);
            assert!(t.reverse_vertical && t.reverse_horizontal && t.reverse_trackpad && !t.reverse_mouse);
            assert_eq!(t.excluded_apps, vec!["preview", "skim", "firefox", "launchpad"]);
        }
    }

    #[test]
    fn scroll_reverser_matrix() {
        let mut s = Settings::default();
        s.reverse_vertical = true;
        s.reverse_horizontal = false;
        s.reverse_trackpad = false;
        s.reverse_mouse = true;

        assert_eq!(s.should_reverse(false), (true, false));
        assert_eq!(s.should_reverse(true), (false, false));

        s.reverse_trackpad = true;
        s.reverse_horizontal = true;
        assert_eq!(s.should_reverse(true), (true, true));

        // 全部取消勾选即不启用
        s.reverse_vertical = false;
        s.reverse_horizontal = false;
        assert_eq!(s.should_reverse(false), (false, false));
        assert_eq!(s.should_reverse(true), (false, false));

        let legacy = Settings::from_text("reverse=true\n");
        assert!(legacy.reverse_vertical && legacy.reverse_mouse);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn launchpad_smooth_toggle() {
        let mut s = Settings::default();
        assert!(!s.is_launchpad_smooth());
        s.set_launchpad_smooth(true);
        assert!(s.is_launchpad_smooth());
        assert!(s.included_apps.contains(&"launchpad".to_string()));
        s.set_launchpad_smooth(false);
        assert!(!s.is_launchpad_smooth());
        assert!(s.included_apps.is_empty());
    }

    #[test]
    fn clamps_garbage() {
        let s = Settings::from_text("step_px=99999\naccel_max=-3\nanimation_ms=abc");
        assert_eq!(s.step_px, limits::STEP_PX.1);
        assert_eq!(s.accel_max, limits::ACCEL_MAX.0);
        assert_eq!(s.animation_ms, defaults::ANIMATION_MS);
    }

    #[test]
    fn class_rules_and_builtin() {
        let mut s = Settings::default();
        let sample = BUILTIN_EXCLUSIONS[0];
        assert!(s.is_excluded(sample, &[]));
        s.excluded_apps = parse_app_list("Foo:MyView");
        #[cfg(target_os = "windows")]
        let expected_app = "foo.exe";
        #[cfg(target_os = "macos")]
        let expected_app = "foo";
        assert_eq!(s.excluded_apps, vec![format!("{expected_app}:myview")]);
        assert!(s.is_excluded(expected_app, &["other".into(), "myview".into()]));
        assert!(!s.is_excluded(expected_app, &["other".into()]));
        s.builtin_exclusions = false;
        assert!(!s.is_excluded(sample, &[]));
    }

    #[test]
    fn toggle_overrides_builtin() {
        let mut s = Settings::default();
        let sample = BUILTIN_EXCLUSIONS[0];
        assert!(!s.toggle_app(&sample.to_uppercase()));
        assert_eq!(s.included_apps, vec![sample]);
        assert!(!s.is_excluded(sample, &[]));
        assert!(s.toggle_app(sample));
        assert!(s.included_apps.is_empty() && s.excluded_apps.is_empty());
        assert!(s.toggle_app("chrome"));
        assert_eq!(s.excluded_apps, vec!["chrome"]);
        assert!(!s.toggle_app("chrome"));
        assert!(s.excluded_apps.is_empty());
    }
}
