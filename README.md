# NiScroll

Windows / macOS 全局鼠标滚轮平滑滚动工具，手感参考 [SmoothScroll](https://github.com/gblazex/smoothscroll)。
System-wide smooth mouse wheel scrolling for Windows and macOS, modeled after SmoothScroll.

[中文](#中文) | [English](#english)

---

## 中文

### 功能

- 在所有程序中平滑滚动：每一格滚轮生成一段独立动画，多段动画叠加输出，连续滚动时速度自然衔接
- 与 SmoothScroll 一致的参数：步长、动画时长、加速间隔、最大加速、尾头比
- Shift + 滚轮平滑水平滚动，可选反转滚轮方向
- 自动识别触控板和高精度滚轮，直接放行，不重复平滑
- Ctrl / Alt / Win + 滚轮保持原生行为（缩放等）
- 按显示器刷新率输出，多显示器刷新率不同时也能对齐
- 排除程序：内置 PDF 阅读器、看图软件等名单，可自行添加
- 托盘菜单一键对当前程序禁用或恢复平滑
- 中英文界面，可设置开机自启

### 安装

**Windows**
1. 到 [Releases](https://github.com/luyisirua/NiScroll/releases) 下载 `NiScroll-windows-x64.exe`
2. 直接运行，程序会常驻系统托盘
3. 点击托盘图标打开菜单，选择“设置”调整参数

**macOS**
1. 到 [Releases](https://github.com/luyisirua/NiScroll/releases) 下载对应架构的 `.dmg`（Apple Silicon 选 `NiScroll-macos-arm64.dmg`，Intel 选 `NiScroll-macos-x64.dmg`）
2. 打开 `.dmg` 并将 `NiScroll.app` 拖入应用程序；首次运行会提示授予“辅助功能”权限（系统设置 -> 隐私与安全性 -> 辅助功能），授权后自动生效，无需重启
3. 程序常驻顶部菜单栏，点击图标打开设置

系统要求：Windows 10 / 11（64 位）或 macOS 11+。

### 默认参数

| 参数 | 默认值 | 说明 |
|---|---|---|
| 步长 | 100 px | 一格滚轮的滚动距离 |
| 动画时长 | 360 ms | 每一段动画的持续时间 |
| 加速间隔 | 70 ms | 两格滚轮间隔小于该值时开始加速 |
| 最大加速 | 7 x | 加速倍数上限 |
| 尾头比 | 3 x | 减速段与加速段的时长比，越大停得越柔和 |

### 排除程序

少数程序（如 PDF 阅读器的单页模式、看图软件）把每条滚轮消息当成一次翻页，平滑滚动会把一格滚轮拆成几十条小消息，导致一次翻几十页。对这类程序，NiScroll 会原样放行滚轮。

- 内置名单：SumatraPDF、Adobe Acrobat / Reader、福昕、常见看图软件等，可在设置中整体关闭
- 托盘一键切换：先在目标程序上滚动一下，再点击托盘菜单第一项
- 手动添加：在设置的排除框中填写，逗号分隔。支持 `程序名`，也支持 `程序名:窗口类名`，只在该程序的特定视图放行
- 目标程序以管理员权限运行而 NiScroll 不是时，系统会拦截注入的滚轮，此时自动放行原始滚轮

### 配置文件

- Windows：`%USERPROFILE%\Documents\NiScroll\config.txt`
- macOS：`~/Library/Application Support/NiScroll/config.txt`

均为简单的 `key=value` 文本。

### 从源码构建

需要 Rust 工具链（Windows 使用 MSVC，macOS 需安装 Xcode Command Line Tools）。

```bash
cargo build --release
cargo test
```

- Windows：产物位于 `target/release/NiScroll.exe`。`resources/app.res` 是由 `resources/app.rc` 预编译的图标资源。
- macOS：运行 `./scripts/package-macos.sh` 可自动构建并打包 `dist/NiScroll.app` 与 `.dmg` 安装包。

### 工作原理

- Windows：通过低级鼠标钩子（`WH_MOUSE_LL`）拦截滚轮消息，按 SmoothScroll 的算法展开为按帧输出的小增量，再用 `SendInput` 注入（见 `src/windows.rs`）
- macOS：通过 `CGEventTap` 拦截离散鼠标滚轮事件（自动放行触控板和 Magic Mouse 的连续事件），按帧通过 `CGEventCreateScrollWheelEvent2` 以像素模式注入（见 `src/macos.rs`）
- 平台无关的动画核心见 `src/scroller.rs`。

### 许可证

MIT，见 [LICENSE](LICENSE)。

---

## English

### Features

- Smooth scrolling in all applications: every wheel notch spawns its own animation segment, and all segments are summed each frame, so rapid scrolling blends naturally
- The same parameters as SmoothScroll: step size, animation time, acceleration delta, acceleration max, tail-to-head ratio
- Smooth horizontal scrolling with Shift + wheel, optional wheel direction reversal
- Touchpads and high-resolution wheels are detected and passed through untouched
- Ctrl / Alt / Win + wheel keep their native behavior (zoom, etc.)
- Output follows the refresh rate of the monitor under the cursor
- Per-app exclusions: a built-in list of PDF and image viewers, plus your own entries
- One-click tray toggle for the current app
- Chinese and English UI, optional start with Windows

### Install

**Windows**
1. Download `NiScroll-windows-x64.exe` from [Releases](https://github.com/luyisirua/NiScroll/releases)
2. Run it directly; it stays in the system tray
3. Open the tray menu and choose Settings to tune the parameters

**macOS**
1. Download the `.dmg` for your architecture from [Releases](https://github.com/luyisirua/NiScroll/releases) (`NiScroll-macos-arm64.dmg` for Apple Silicon, `NiScroll-macos-x64.dmg` for Intel)
2. Open the `.dmg` and drag `NiScroll.app` to Applications; on first launch, grant Accessibility permission in System Settings -> Privacy & Security -> Accessibility (takes effect automatically without restarting)
3. The app stays in the menu bar; click its icon to open Settings

Requires Windows 10 / 11 (64-bit) or macOS 11+.

### Defaults

| Parameter | Default | Description |
|---|---|---|
| Step size | 100 px | Distance of one wheel notch |
| Animation time | 360 ms | Duration of each segment |
| Acceleration delta | 70 ms | Notches closer than this start to accelerate |
| Acceleration max | 7 x | Upper limit of the acceleration factor |
| Tail to head ratio | 3 x | Ratio of deceleration to acceleration time; larger stops softer |

### Excluded apps

Some apps (e.g. PDF readers in single-page mode, image viewers) treat every wheel message as one page turn. Smoothing splits one notch into dozens of small messages, which flips dozens of pages at once. NiScroll passes the wheel through untouched for such apps.

- Built-in list: SumatraPDF, Adobe Acrobat / Reader, Foxit, common image viewers; can be turned off as a whole in Settings
- Tray toggle: scroll once over the target app, then click the first tray menu item
- Manual entries: comma separated in Settings. Use `exe` or `exe:windowclass` to exclude only a specific view of an app
- If the target app runs elevated and NiScroll does not, Windows blocks injected wheel input, so the original wheel is passed through automatically

### Configuration

- Windows: `%USERPROFILE%\Documents\NiScroll\config.txt`
- macOS: `~/Library/Application Support/NiScroll/config.txt`

Both use plain `key=value` lines.

### Build from source

Requires the Rust toolchain (MSVC on Windows, Xcode Command Line Tools on macOS).

```bash
cargo build --release
cargo test
```

- Windows: the binary is `target/release/NiScroll.exe`. `resources/app.res` is the icon resource precompiled from `resources/app.rc`.
- macOS: run `./scripts/package-macos.sh` to build and package `dist/NiScroll.app` and the `.dmg` installer.

### How it works

- Windows: a low-level mouse hook (`WH_MOUSE_LL`) intercepts wheel messages and injects per-frame increments with `SendInput` (`src/windows.rs`)
- macOS: a `CGEventTap` intercepts discrete mouse wheel events (passing trackpad and Magic Mouse continuous events through) and posts pixel scroll events with `CGEventCreateScrollWheelEvent2` (`src/macos.rs`)
- Shared animation core: `src/scroller.rs`.

### License

MIT, see [LICENSE](LICENSE).
