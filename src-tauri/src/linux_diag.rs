//! Linux 渲染 / GPU 诊断日志。
//!
//! 用户报「Linux 上 GPU 占用高、风扇响」时，日志文件里要能直接看到排查所需的
//! 上下文，而不是只能靠用户在系统监视器里截图：
//!
//! - 实际生效的 GDK 后端（X11/XWayland 还是 Wayland）、显示器数量与 ARGB visual；
//! - WebKitGTK 链接版本，以及常见渲染覆盖环境变量（`WEBKIT_DISABLE_*` 等）；
//! - `/sys/class/drm` 下的显卡驱动 / PCI ID / 当前 `gpu_busy_percent`，以及
//!   `/dev/dri/renderD*` 是否可被当前用户打开；
//! - 两个窗口的可见性、焦点、物理尺寸、缩放因子，以及行情条透明/分时开关；
//! - 运行期每 60 秒汇总一次 GPU 占用（有负载时记 info，空闲落 debug），
//!   同时带上主窗口/行情条可见性、焦点、尺寸与进程 RSS，用来判断占用是持续
//!   的还是跟某个窗口/2 秒行情刷新节奏相关；
//! - 同一 60 秒窗口内扫描 `/proc/*/fdinfo` 的 `drm-client-id` / `drm-engine-*`，
//!   按进程归因 GPU 引擎时间（WebKitWebProcess、主进程本身等谁在吃 GPU）。
//!
//! 这里**只读探测，不改变任何渲染行为**。以后如果要加默认规避策略（类似
//! CC Switch 的 `linux_rendering`），那是另一处改动，不要把策略混进日志模块。

#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::collections::BTreeMap;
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

#[cfg(target_os = "linux")]
fn read_rss_mb() -> Option<u64> {
    let status = fs::read_to_string("/proc/self/status").ok()?;
    parse_rss_mb(&status)
}

/// `/proc/<pid>/fdinfo/<fd>` 里的 DRM 客户端信息。`drm-client-id` 把同一进程
/// 的多个 DRM fd 归到同一个客户端（避免重复计时），`drm-engine-*` 是该客户端
/// 在各 GPU 引擎上的累计纳秒数（amdgpu/i915 等驱动都会提供）。
struct FdinfoGpu {
    client_id: Option<u64>,
    engine_ns: u64,
}

fn parse_fdinfo_gpu(raw: &str) -> Option<FdinfoGpu> {
    let mut client_id = None;
    let mut engine_ns = 0_u64;
    let mut found = false;
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("drm-client-id:") {
            found = true;
            client_id = rest.trim().parse().ok();
        } else if let Some(rest) = line.strip_prefix("drm-engine-") {
            let Some((_, value)) = rest.split_once(':') else {
                continue;
            };
            if let Some(ns) = value
                .split_whitespace()
                .next()
                .and_then(|v| v.parse::<u64>().ok())
            {
                found = true;
                engine_ns = engine_ns.saturating_add(ns);
            }
        }
    }
    found.then_some(FdinfoGpu { client_id, engine_ns })
}

/// key = (pid, 客户端标识)，value = (进程名, 累计引擎时间 ns)。
type GpuUsageMap = BTreeMap<(u32, String), (String, u64)>;

/// 把两次快照做差，按时间降序归并到进程；百分比按「占满单引擎 100%」折算。
struct GpuUsageRow {
    pid: u32,
    comm: String,
    seconds: f64,
    percent: f64,
}

fn diff_gpu_usage(before: &GpuUsageMap, after: &GpuUsageMap, elapsed_secs: f64) -> Vec<GpuUsageRow> {
    let mut per_pid: BTreeMap<u32, (String, u64)> = BTreeMap::new();
    for ((pid, _client), (comm, after_ns)) in after {
        let before_ns = before
            .get(&(*pid, _client.clone()))
            .map(|(_, ns)| *ns)
            .unwrap_or(0);
        let delta = after_ns.saturating_sub(before_ns);
        if delta == 0 {
            continue;
        }
        let slot = per_pid.entry(*pid).or_insert((comm.clone(), 0));
        slot.1 = slot.1.saturating_add(delta);
    }
    let total_ns = (elapsed_secs.max(0.001) * 1e9) as f64;
    let mut rows: Vec<GpuUsageRow> = per_pid
        .into_iter()
        .map(|(pid, (comm, delta))| GpuUsageRow {
            pid,
            comm,
            seconds: delta as f64 / 1e9,
            percent: delta as f64 / total_ns * 100.0,
        })
        .collect();
    rows.sort_by(|a, b| b.seconds.partial_cmp(&a.seconds).unwrap_or(std::cmp::Ordering::Equal));
    rows
}

fn format_gpu_usage(rows: &[GpuUsageRow], top: usize) -> String {
    if rows.is_empty() {
        return "none".to_string();
    }
    rows.iter()
        .take(top)
        .map(|row| format!("{}({}) {:.1}s/{:.0}%", row.comm, row.pid, row.seconds, row.percent))
        .collect::<Vec<_>>()
        .join(" | ")
}

/// 扫描 `/proc/*/fdinfo` 收集当前所有可读 DRM 客户端的累计引擎时间。
/// 其他用户的进程目录读不到会直接跳过，不影响同用户进程（quant-desktop 与
/// WebKitWebProcess 等）的归属统计。
fn collect_gpu_usage(proc_root: &Path) -> GpuUsageMap {
    let mut map = GpuUsageMap::new();
    let Ok(entries) = fs::read_dir(proc_root) else {
        return map;
    };
    for entry in entries.flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|s| s.parse::<u32>().ok()) else {
            continue;
        };
        let comm = read_trim(&entry.path().join("comm"))
            .unwrap_or_else(|| "?".into())
            .replace(|c: char| c.is_whitespace(), "_");
        let Ok(fdinfos) = fs::read_dir(entry.path().join("fdinfo")) else {
            continue;
        };
        for fdinfo in fdinfos.flatten() {
            let Ok(raw) = fs::read_to_string(fdinfo.path()) else {
                continue;
            };
            let Some(parsed) = parse_fdinfo_gpu(&raw) else {
                continue;
            };
            let client = match parsed.client_id {
                Some(id) => format!("cid:{id}"),
                None => format!("fd:{}", fdinfo.file_name().to_string_lossy()),
            };
            let slot = map
                .entry((pid, client))
                .or_insert_with(|| (comm.clone(), 0));
            slot.1 = slot.1.max(parsed.engine_ns);
        }
    }
    map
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

/// 采样行里用的紧凑窗口状态：可见性、焦点、物理尺寸与缩放。
#[cfg(target_os = "linux")]
fn window_state(app: &tauri::AppHandle, label: &str) -> String {
    use tauri::Manager;
    let Some(window) = app.get_webview_window(label) else {
        return "absent".to_string();
    };
    let visible = match window.is_visible() {
        Ok(true) => "visible",
        Ok(false) => "hidden",
        Err(_) => "err",
    };
    let focused = match window.is_focused() {
        Ok(true) => "true",
        Ok(false) => "false",
        Err(_) => "err",
    };
    let size = window
        .outer_size()
        .map(|s| format!("{}x{}", s.width, s.height))
        .unwrap_or_else(|_| "err".to_string());
    let scale = window
        .scale_factor()
        .map(|s| format!("{s:.2}"))
        .unwrap_or_else(|_| "err".to_string());
    format!("{visible},focused={focused},{size}@{scale}")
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
        let focused = window
            .is_focused()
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
            "[linux-diag] window {label}: visible={visible} focused={focused} outer={size} scale={scale}"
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
fn flush_gpu_window(
    windows: &[BusyWindow],
    app: &tauri::AppHandle,
    usage_before: &GpuUsageMap,
    elapsed_secs: f64,
) -> GpuUsageMap {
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
    let max = windows
        .iter()
        .filter(|w| w.count > 0)
        .map(|w| w.max)
        .fold(0.0, f64::max);
    let usage_after = collect_gpu_usage(Path::new("/proc"));
    let rows = diff_gpu_usage(usage_before, &usage_after, elapsed_secs);
    if !parts.is_empty() {
        let rss = read_rss_mb()
            .map(|mb| format!(" | rss={mb}MB"))
            .unwrap_or_default();
        let secs = GPU_SAMPLE_INTERVAL.as_secs() * u64::from(GPU_LOG_EVERY_SAMPLES);
        let message = format!(
            "[linux-diag] gpu {secs}s: {} | main={} ticker={}{rss}",
            parts.join("; "),
            window_state(app, "main"),
            window_state(app, "ticker"),
        );
        if max >= GPU_LOG_THRESHOLD {
            log::info!("{message}");
        } else {
            log::debug!("{message}");
        }
    }
    let client_line = format!(
        "[linux-diag] gpu-clients {}s: {}",
        elapsed_secs.round() as u64,
        format_gpu_usage(&rows, 8)
    );
    if max >= GPU_LOG_THRESHOLD {
        log::info!("{client_line}");
    } else {
        log::debug!("{client_line}");
    }
    usage_after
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
            let mut usage_before = collect_gpu_usage(Path::new("/proc"));
            let mut window_start = std::time::Instant::now();
            loop {
                std::thread::sleep(GPU_SAMPLE_INTERVAL);
                ticks += 1;
                for window in &mut windows {
                    if let Some(value) = read_card_busy(&window.card, sysfs) {
                        window.push(value);
                    }
                }
                if ticks >= GPU_LOG_EVERY_SAMPLES {
                    let elapsed = window_start.elapsed().as_secs_f64();
                    usage_before =
                        flush_gpu_window(&windows, &app, &usage_before, elapsed);
                    window_start = std::time::Instant::now();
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

    #[test]
    fn parses_fdinfo_drm_client_and_engine_times() {
        let raw = "pos:\t0\nflags:\t0100002\ndrm-driver:\tamdgpu\n\
            drm-client-id:\t3841\ndrm-pdev:\t0000:64:00.0\n\
            drm-engine-gfx:\t123456789 ns\ndrm-engine-compute:\t100 ns\n\
            drm-cycles-rcs:\t999 cycles\n";
        let parsed = parse_fdinfo_gpu(raw).unwrap();
        assert_eq!(parsed.client_id, Some(3841));
        assert_eq!(parsed.engine_ns, 123_456_889);

        let plain = "pos:\t0\ndrm-client-id:\t7\ndrm-engine-gfx:\t42\n";
        let parsed = parse_fdinfo_gpu(plain).unwrap();
        assert_eq!(parsed.client_id, Some(7));
        assert_eq!(parsed.engine_ns, 42);

        assert!(parse_fdinfo_gpu("pos:\t0\nflags:\t0100002\n").is_none());
        assert!(parse_fdinfo_gpu("drm-engine-gfx:\tbogus ns\n").is_none());
    }

    #[test]
    fn collects_clients_with_fixture_proc_and_dedups_same_client() {
        let root = std::env::temp_dir().join(format!("quant-proc-diag-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let proc_a = root.join("100");
        fs::create_dir_all(proc_a.join("fdinfo")).unwrap();
        fs::write(proc_a.join("comm"), "WebKitWebProces\n").unwrap();
        // 同一 client-id 的两个 fd：取较大值而不是相加。
        fs::write(
            proc_a.join("fdinfo").join("7"),
            "drm-client-id:\t55\ndrm-engine-gfx:\t1000 ns\n",
        )
        .unwrap();
        fs::write(
            proc_a.join("fdinfo").join("8"),
            "drm-client-id:\t55\ndrm-engine-gfx:\t1500 ns\n",
        )
        .unwrap();
        // 没有 client-id 的旧内核格式按 fd 区分。
        fs::write(
            proc_a.join("fdinfo").join("9"),
            "drm-engine-gfx:\t300 ns\n",
        )
        .unwrap();
        fs::write(proc_a.join("fdinfo").join("10"), "pos:\t0\nfilp:\t0x1\n").unwrap();
        // 非数字目录和没有 fdinfo 的进程都被忽略。
        fs::create_dir_all(root.join("self")).unwrap();
        fs::create_dir_all(root.join("200")).unwrap();
        fs::write(root.join("200").join("comm"), "other\n").unwrap();

        let map = collect_gpu_usage(&root);
        assert_eq!(map.get(&(100, "cid:55".into())), Some(&("WebKitWebProces".into(), 1500)));
        assert_eq!(map.get(&(100, "fd:9".into())), Some(&("WebKitWebProces".into(), 300)));
        assert_eq!(map.len(), 2);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn diffs_usage_per_pid_and_formats_top_consumers() {
        let mut before = GpuUsageMap::new();
        before.insert((100, "cid:1".into()), ("WebKitWebProces".into(), 1_000_000_000));
        before.insert((200, "cid:2".into()), ("quant-desktop".into(), 500_000_000));
        before.insert((300, "cid:3".into()), ("gone".into(), 1_000_000_000));

        let mut after = GpuUsageMap::new();
        // 同一进程两个客户端：归并到进程。
        after.insert((100, "cid:1".into()), ("WebKitWebProces".into(), 31_000_000_000));
        after.insert((100, "cid:4".into()), ("WebKitWebProces".into(), 2_000_000_000));
        after.insert((200, "cid:2".into()), ("quant-desktop".into(), 1_500_000_000));
        // 新进程从 0 起算。
        after.insert((400, "cid:5".into()), ("WebKitNetwork".into(), 1_000_000_000));

        let rows = diff_gpu_usage(&before, &after, 60.0);
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].pid, 100);
        assert!((rows[0].seconds - 32.0).abs() < 1e-9);
        assert!((rows[0].percent - 53.333).abs() < 0.01);
        assert_eq!(rows[1].pid, 200);
        assert_eq!(rows[2].pid, 400);

        let line = format_gpu_usage(&rows, 2);
        assert_eq!(line, "WebKitWebProces(100) 32.0s/53% | quant-desktop(200) 1.0s/2%");
        assert_eq!(format_gpu_usage(&[], 8), "none");
    }
}
