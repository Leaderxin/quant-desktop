//! Linux 渲染 / GPU 诊断日志。
//!
//! 用户报「Linux 上 GPU 占用高、风扇响」时，日志文件里要能直接看到排查所需的
//! 上下文，而不是只能靠用户在系统监视器里截图：
//!
//! - 实际生效的 GDK 后端（X11/XWayland 还是 Wayland）、显示器数量与 ARGB visual；
//! - WebKitGTK 链接版本，以及常见渲染覆盖环境变量（`WEBKIT_DISABLE_*` 等）；
//! - `/sys/class/drm` 下的显卡驱动 / PCI ID / 当前 `gpu_busy_percent`，以及
//!   `/dev/dri/renderD*` 是否可被当前用户打开；
//! - 两个窗口的可见性、物理尺寸、缩放因子，以及行情条透明/分时开关；
//! - 运行期每 60 秒汇总一次 GPU 占用（有负载时记 info，空闲落 debug），
//!   同时带上主窗口/行情条可见性与进程 RSS，用来判断占用是持续的还是跟某个
//!   窗口/2 秒行情刷新节奏相关。
//!
//! 这里**只读探测，不改变任何渲染行为**。以后如果要加默认规避策略（类似
//! CC Switch 的 `linux_rendering`），那是另一处改动，不要把策略混进日志模块。

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::fs;
use std::path::Path;

#[cfg(target_os = "linux")]
const SYSFS_DRM: &str = "/sys/class/drm";
#[cfg(target_os = "linux")]
const DRI_DIR: &str = "/dev/dri";

const SESSION_ENV_KEYS: &[&str] = &[
    "XDG_SESSION_TYPE",
    "XDG_CURRENT_DESKTOP",
    "XDG_SESSION_DESKTOP",
    "DESKTOP_SESSION",
    "WAYLAND_DISPLAY",
    "DISPLAY",
    "GDK_BACKEND",
    "QUANT_BACKEND",
    "QUANT_BACKEND_REEXEC",
    "QUANT_LOG",
];

const WEBKIT_ENV_KEYS: &[&str] = &[
    "WEBKIT_DISABLE_DMABUF_RENDERER",
    "WEBKIT_DISABLE_COMPOSITING_MODE",
    "WEBKIT_DMABUF_RENDERER_FORCE_SHM",
    "WEBKIT_FORCE_DMABUF_RENDERER",
    "LIBGL_ALWAYS_SOFTWARE",
    "MESA_LOADER_DRIVER_OVERRIDE",
    "GALLIUM_DRIVER",
];

#[cfg(target_os = "linux")]
const GPU_SAMPLE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(5);
/// 12 × 5s = 60s 汇总一条。
#[cfg(target_os = "linux")]
const GPU_LOG_EVERY_SAMPLES: u32 = 12;
/// 窗口内峰值达到这个百分比才记 info，避免正常用户日志被每分钟一条采样刷满。
#[cfg(target_os = "linux")]
const GPU_LOG_THRESHOLD: f64 = 10.0;

/// 把选定的环境变量拼成一行；未设置与空串分开标记，方便区分「默认」和
/// 「被桌面环境设成空」。
fn format_env(keys: &[&str], get: impl Fn(&str) -> Option<String>) -> String {
    keys.iter()
        .map(|key| match get(key) {
            Some(value) if value.is_empty() => format!("{key}=<empty>"),
            Some(value) => format!("{key}={value}"),
            None => format!("{key}=<unset>"),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn read_trim(path: &Path) -> Option<String> {
    fs::read_to_string(path)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn symlink_name(path: &Path) -> Option<String> {
    fs::read_link(path)
        .ok()
        .and_then(|target| target.file_name().map(|n| n.to_string_lossy().into_owned()))
}

/// 列出 `/sys/class/drm` 下指定前缀 + 纯数字的节点（card0 / renderD128），
/// 排除 card0-HDMI-A-1 这类连接器条目；排序保证日志顺序稳定。
fn drm_names(sysfs: &Path, prefix: &str) -> Vec<String> {
    let Ok(entries) = fs::read_dir(sysfs) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| {
            let Some(rest) = name.strip_prefix(prefix) else {
                return false;
            };
            !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit())
        })
        .collect();
    names.sort();
    names
}

fn parse_busy(raw: &str) -> Option<f64> {
    let value: f64 = raw.trim().parse().ok()?;
    (0.0..=100.0).contains(&value).then_some(value)
}

fn parse_rss_mb(status: &str) -> Option<u64> {
    status.lines().find_map(|line| {
        let rest = line.strip_prefix("VmRSS:")?.trim();
        let kb: u64 = rest.split_whitespace().next()?.parse().ok()?;
        Some(kb / 1024)
    })
}

fn read_rss_mb() -> Option<u64> {
    let status = fs::read_to_string("/proc/self/status").ok()?;
    parse_rss_mb(&status)
}

fn node_status(path: &Path) -> &'static str {
    use std::fs::OpenOptions;
    match OpenOptions::new().read(true).write(true).open(path) {
        Ok(_) => "ok",
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => "missing",
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => "denied",
        Err(_) => "error",
    }
}

fn describe_card(name: &str, sysfs: &Path) -> String {
    let dir = sysfs.join(name);
    let device = dir.join("device");
    let driver = symlink_name(&device.join("driver")).unwrap_or_else(|| "unknown".into());
    let vendor = read_trim(&device.join("vendor")).unwrap_or_else(|| "-".into());
    let device_id = read_trim(&device.join("device")).unwrap_or_else(|| "-".into());
    let busy = read_trim(&device.join("gpu_busy_percent"))
        .or_else(|| read_trim(&dir.join("gpu_busy_percent")))
        .map(|value| format!("{value}%"))
        .unwrap_or_else(|| "-".into());
    format!("{name} driver={driver} vendor={vendor} device={device_id} busy={busy}")
}

fn describe_render_node(name: &str, sysfs: &Path, dri_dir: &Path) -> String {
    let device = sysfs.join(name).join("device");
    let driver = symlink_name(&device.join("driver")).unwrap_or_else(|| "unknown".into());
    let vendor = read_trim(&device.join("vendor")).unwrap_or_else(|| "-".into());
    let device_id = read_trim(&device.join("device")).unwrap_or_else(|| "-".into());
    format!(
        "{name} driver={driver} vendor={vendor} device={device_id} dev={}",
        node_status(&dri_dir.join(name))
    )
}

#[cfg(target_os = "linux")]
fn webkit_version() -> (u32, u32, u32) {
    // SAFETY: 这三个 getter 只返回链接库的版本号，不初始化 GTK / WebKit。
    unsafe {
        (
            webkit2gtk::ffi::webkit_get_major_version(),
            webkit2gtk::ffi::webkit_get_minor_version(),
            webkit2gtk::ffi::webkit_get_micro_version(),
        )
    }
}

/// 实际生效的 GDK 后端。环境里写的是 `GDK_BACKEND=x11,wayland` 这种候选列表，
/// 真正落到哪个后端只能问 GTK；`rgba_visual` 则关系到透明窗口/ARGB 合成路径。
#[cfg(target_os = "linux")]
fn display_backend() -> String {
    use gtk::prelude::*;

    let Some(display) = gtk::gdk::Display::default() else {
        return "unavailable".to_string();
    };
    let kind = display.type_().name().to_string();
    let rgba = display.default_screen().rgba_visual().is_some();
    let monitors = display.n_monitors();
    format!(
        "actual={} monitors={} rgba_visual={}",
        kind,
        monitors,
        rgba
    )
}

#[cfg(target_os = "linux")]
fn window_visibility(app: &tauri::AppHandle, label: &str) -> &'static str {
    use tauri::Manager;
    match app.get_webview_window(label) {
        Some(window) => match window.is_visible() {
            Ok(true) => "visible",
            Ok(false) => "hidden",
            Err(_) => "error",
        },
        None => "absent",
    }
}

#[cfg(target_os = "linux")]
fn log_windows(app: &tauri::AppHandle, db: &crate::db::Database) {
    use crate::db::keys;
    use tauri::Manager;

    for label in ["main", "ticker"] {
        let Some(window) = app.get_webview_window(label) else {
            log::info!("[linux-diag] window {label}: absent");
            continue;
        };
        let visible = window
            .is_visible()
            .map(|v| v.to_string())
            .unwrap_or_else(|e| format!("err({e})"));
        let size = window
            .outer_size()
            .map(|s| format!("{}x{}", s.width, s.height))
            .unwrap_or_else(|e| format!("err({e})"));
        let scale = window
            .scale_factor()
            .map(|s| format!("{s:.2}"))
            .unwrap_or_else(|e| format!("err({e})"));
        log::info!(
            "[linux-diag] window {label}: visible={visible} outer={size} scale={scale}"
        );
    }

    let setting = |key: &str| {
        db.get_setting(key)
            .ok()
            .flatten()
            .unwrap_or_else(|| "<unset>".to_string())
    };
    log::info!(
        "[linux-diag] ticker settings: visible={} transparent_css={} chart_mode={} chart_style={} items_per_page={} rotate_seconds={} keep_in_screen={}",
        setting(keys::TICKER_VISIBLE),
        setting(keys::TICKER_TRANSPARENT),
        setting(keys::TICKER_CHART_MODE),
        setting(keys::TICKER_CHART_STYLE),
        setting(keys::TICKER_ITEMS_PER_PAGE),
        setting(keys::TICKER_ROTATE_SECONDS),
        setting(keys::TICKER_KEEP_IN_SCREEN),
    );
    log::info!(
        "[linux-diag] ticker window is created with transparent=true at OS level (tauri.conf.json); ticker_transparent only toggles the CSS background"
    );
    log::info!(
        "[linux-diag] general settings: theme={} color_scheme={} index_codes={} market_overview_visible={}",
        setting(keys::THEME),
        setting(keys::COLOR_SCHEME),
        setting(keys::INDEX_CODES),
        setting(keys::MARKET_OVERVIEW_VISIBLE),
    );
}

/// 启动时的一次性环境快照。调用点必须在 logger 就绪、窗口恢复可见性之后。
#[cfg(target_os = "linux")]
pub(crate) fn log_startup(app: &tauri::AppHandle, db: &crate::db::Database) {
    let (major, minor, micro) = webkit_version();
    log::info!("[linux-diag] WebKitGTK {major}.{minor}.{micro}");
    log::info!("[linux-diag] display: {}", display_backend());
    log::info!(
        "[linux-diag] session-env: {}",
        format_env(SESSION_ENV_KEYS, |key| std::env::var(key).ok())
    );
    log::info!(
        "[linux-diag] webkit-env: {}",
        format_env(WEBKIT_ENV_KEYS, |key| std::env::var(key).ok())
    );

    let sysfs = Path::new(SYSFS_DRM);
    let cards = drm_names(sysfs, "card");
    if cards.is_empty() {
        log::info!("[linux-diag] gpu: no DRM card nodes under {SYSFS_DRM}");
    }
    for card in &cards {
        log::info!("[linux-diag] gpu: {}", describe_card(card, sysfs));
    }
    for node in drm_names(sysfs, "renderD") {
        log::info!(
            "[linux-diag] render: {}",
            describe_render_node(&node, sysfs, Path::new(DRI_DIR))
        );
    }

    log_windows(app, db);
}

#[cfg(target_os = "linux")]
struct BusyWindow {
    card: String,
    sum: f64,
    count: u32,
    max: f64,
    last: f64,
}

#[cfg(target_os = "linux")]
impl BusyWindow {
    fn new(card: String) -> Self {
        Self { card, sum: 0.0, count: 0, max: 0.0, last: 0.0 }
    }

    fn push(&mut self, value: f64) {
        self.sum += value;
        self.count += 1;
        self.max = self.max.max(value);
        self.last = value;
    }

    fn reset(&mut self) {
        self.sum = 0.0;
        self.count = 0;
        self.max = 0.0;
        self.last = 0.0;
    }
}

#[cfg(target_os = "linux")]
fn read_card_busy(card: &str, sysfs: &Path) -> Option<f64> {
    let dir = sysfs.join(card);
    let raw = read_trim(&dir.join("device").join("gpu_busy_percent"))
        .or_else(|| read_trim(&dir.join("gpu_busy_percent")))?;
    parse_busy(&raw)
}

#[cfg(target_os = "linux")]
fn flush_gpu_window(windows: &[BusyWindow], app: &tauri::AppHandle) {
    let parts: Vec<String> = windows
        .iter()
        .filter(|w| w.count > 0)
        .map(|w| {
            format!(
                "{} avg={:.1}% max={:.0}% last={:.0}%",
                w.card,
                w.sum / f64::from(w.count),
                w.max,
                w.last
            )
        })
        .collect();
    if parts.is_empty() {
        return;
    }
    let max = windows
        .iter()
        .filter(|w| w.count > 0)
        .map(|w| w.max)
        .fold(0.0, f64::max);
    let rss = read_rss_mb()
        .map(|mb| format!(" | rss={mb}MB"))
        .unwrap_or_default();
    let secs = GPU_SAMPLE_INTERVAL.as_secs() * u64::from(GPU_LOG_EVERY_SAMPLES);
    let message = format!(
        "[linux-diag] gpu {secs}s: {} | main={} ticker={}{rss}",
        parts.join("; "),
        window_visibility(app, "main"),
        window_visibility(app, "ticker"),
    );
    if max >= GPU_LOG_THRESHOLD {
        log::info!("{message}");
    } else {
        log::debug!("{message}");
    }
}

/// 每 5 秒采样一次 `gpu_busy_percent`，每 60 秒汇总一条。没有可读的 DRM
/// 节点（某些专有驱动 / 容器环境）时直接不启动线程。
#[cfg(target_os = "linux")]
pub(crate) fn spawn_gpu_sampler(app: tauri::AppHandle) {
    let cards = drm_names(Path::new(SYSFS_DRM), "card");
    if cards.is_empty() {
        return;
    }
    let spawned = std::thread::Builder::new()
        .name("linux-gpu-diag".into())
        .spawn(move || {
            let sysfs = Path::new(SYSFS_DRM);
            let mut windows: Vec<BusyWindow> =
                cards.into_iter().map(BusyWindow::new).collect();
            let mut ticks = 0_u32;
            loop {
                std::thread::sleep(GPU_SAMPLE_INTERVAL);
                ticks += 1;
                for window in &mut windows {
                    if let Some(value) = read_card_busy(&window.card, sysfs) {
                        window.push(value);
                    }
                }
                if ticks >= GPU_LOG_EVERY_SAMPLES {
                    flush_gpu_window(&windows, &app);
                    for window in &mut windows {
                        window.reset();
                    }
                    ticks = 0;
                }
            }
        });
    if let Err(e) = spawned {
        log::warn!("[linux-diag] GPU 采样线程启动失败: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_env_marks_unset_and_empty() {
        let line = format_env(&["A", "B", "C"], |key| match key {
            "A" => Some("1".into()),
            "B" => Some(String::new()),
            _ => None,
        });
        assert_eq!(line, "A=1 B=<empty> C=<unset>");
    }

    #[test]
    fn parses_gpu_busy_percent_strictly() {
        assert_eq!(parse_busy("42\n"), Some(42.0));
        assert_eq!(parse_busy("0"), Some(0.0));
        assert_eq!(parse_busy("100"), Some(100.0));
        assert_eq!(parse_busy("101"), None);
        assert_eq!(parse_busy(""), None);
        assert_eq!(parse_busy("n/a"), None);
    }

    #[test]
    fn parses_rss_from_proc_status() {
        let status = "Name:\tquant-desktop\nVmPeak:\t 1000000 kB\nVmRSS:\t 821300 kB\n";
        assert_eq!(parse_rss_mb(status), Some(802));
        assert_eq!(parse_rss_mb("Name:\tx\n"), None);
    }

    #[test]
    fn collects_only_numbered_drm_nodes() {
        let fixture =
            std::env::temp_dir().join(format!("quant-drm-diag-{}", std::process::id()));
        let _ = fs::remove_dir_all(&fixture);
        for name in ["card0", "card1", "card0-DP-1", "cardX", "renderD128", "renderD", "version"] {
            fs::create_dir_all(fixture.join(name)).unwrap();
        }

        assert_eq!(drm_names(&fixture, "card"), vec!["card0", "card1"]);
        assert_eq!(drm_names(&fixture, "renderD"), vec!["renderD128"]);
        assert!(drm_names(&fixture.join("missing"), "card").is_empty());

        let _ = fs::remove_dir_all(&fixture);
    }
}
