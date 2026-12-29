use tauri::State;
use tauri::Manager;
use std::collections::HashMap;
use std::sync::Arc;
use crate::db::Database;
use crate::datasource::DataSourceManager;
use crate::PortableMode;

#[tauri::command]
pub fn get_settings(db: State<'_, Arc<Database>>) -> Result<HashMap<String, String>, String> {
    let pairs = db.get_all_settings().map_err(|e| {
        log::warn!("[settings] get_settings failed: {}", e);
        e.to_string()
    })?;
    Ok(pairs.into_iter().collect())
}

#[tauri::command]
pub fn set_setting(
    app: tauri::AppHandle,
    db: State<'_, Arc<Database>>,
    key: String,
    value: String,
) -> Result<(), String> {
    db.set_setting(&key, &value).map_err(|e| {
        // 只记键名不记值：值是 JSON 串，落进日志既冗长又可能被用户当成配置泄露。
        log::warn!("[settings] set_setting('{}') failed: {}", key, e);
        e.to_string()
    })?;

    // 视觉/渲染相关设置的变更记进日志，方便把 GPU 采样曲线和用户操作对上。
    // 只放非敏感、枚举/数字类键；JSON 配置与路径类不记值。
    const LOGGED_SETTING_KEYS: &[&str] = &[
        crate::db::keys::THEME,
        crate::db::keys::COLOR_SCHEME,
        crate::db::keys::MARKET_OVERVIEW_VISIBLE,
        crate::db::keys::TICKER_VISIBLE,
        crate::db::keys::TICKER_TRANSPARENT,
        crate::db::keys::TICKER_CHART_MODE,
        crate::db::keys::TICKER_CHART_STYLE,
        crate::db::keys::TICKER_ITEMS_PER_PAGE,
        crate::db::keys::TICKER_ROTATE_SECONDS,
        crate::db::keys::TICKER_KEEP_IN_SCREEN,
    ];
    if LOGGED_SETTING_KEYS.contains(&key.as_str()) {
        log::info!("[settings] {} = {}", key, value);
    }

    // Win32 拖拽钩子跑在原生回调里、读不到库，需要把开关镜像过去。
    crate::window_bounds::on_setting_changed(&key, &value);

    // 重新打开「限制在屏幕内」时立刻把停在屏幕外的行情条拉回来 —— 否则开关
    // 看起来没生效，要等用户下一次拖动或重新显示行情条。
    if key == crate::db::keys::TICKER_KEEP_IN_SCREEN && value != "0" {
        if let Some(window) = app.get_webview_window("ticker") {
            crate::window_bounds::clamp_and_save(&window, &db);
        }
    }
    Ok(())
}

/// 设置老板键（设置页 → 通用）。空串表示取消。
///
/// 没有走 `set_setting`：改热键不只是写一行库 —— 还要把旧键注销、新键注册
/// 上去，而注册会失败（组合键已被别的程序占着），用户需要看到这个失败。
///
/// 顺序是「先注册、成功了再落库」，两条失败路径都**回滚到旧键**：
/// - 注册失败：`hotkey::apply` 内部是先注销全部再注册，新键注册不上时旧键
///   已经没了 —— 不回滚的话，用户试着换一个已被占用的键，代价是连原来能用
///   的那个也一起丢掉。
/// - 落库失败（DB 锁 / IO）：此时 OS 里已经在响应新键，而库与界面显示的都
///   还是旧键 —— 不回滚的话两边会分家到下次重启。
#[tauri::command]
pub fn set_boss_key(
    app: tauri::AppHandle,
    db: State<'_, Arc<Database>>,
    accelerator: String,
) -> Result<(), String> {
    let previous = db
        .get_setting(crate::db::keys::BOSS_KEY)
        .ok()
        .flatten()
        .unwrap_or_default();

    if let Err(e) = crate::hotkey::apply(&app, &accelerator) {
        log::warn!("[hotkey] failed to apply '{}': {}", accelerator, e);
        rollback_boss_key(&app, &previous);
        return Err(e);
    }

    if let Err(e) = db.set_setting(crate::db::keys::BOSS_KEY, &accelerator) {
        log::warn!("[hotkey] failed to persist boss key: {}", e);
        rollback_boss_key(&app, &previous);
        return Err(e.to_string());
    }
    if accelerator.trim().is_empty() {
        log::info!("[hotkey] boss key cleared");
    } else {
        log::info!("[hotkey] boss key set: {}", accelerator);
    }
    Ok(())
}

/// 把 OS 侧的热键还原成库里记的那个（两条失败路径共用，见 `set_boss_key`）。
/// 回滚本身失败只能记日志 —— 此时 OS 与库已经分家，但命令会带着原始错误
/// 返回，设置页会显示失败，用户改一次键就会重试。
fn rollback_boss_key(app: &tauri::AppHandle, previous: &str) {
    if let Err(rollback) = crate::hotkey::apply(app, previous) {
        log::warn!("[hotkey] Failed to restore previous boss key: {}", rollback);
    }
}

#[tauri::command]
pub fn switch_datasource(
    manager: State<'_, Arc<DataSourceManager>>,
    db: State<'_, Arc<Database>>,
    name: String,
) -> Result<(), String> {
    // Persist to DB first so a restart doesn't revert to the old source.
    // 键名取自 db::keys —— 这里和 lib.rs 的启动恢复是同一个键的两端，
    // 任一处拼错都会表现为"切换了数据源但重启后变回去"。
    db.set_setting(crate::db::keys::ACTIVE_DATASOURCE, &name)
        .map_err(|e| {
            log::warn!("[settings] failed to persist datasource '{}': {}", name, e);
            e.to_string()
        })?;
    manager.set_active(&name)
}

#[tauri::command]
pub fn list_datasources(manager: State<'_, Arc<DataSourceManager>>) -> Vec<(String, String)> {
    manager
        .list_sources()
        .into_iter()
        .map(|(id, name)| (id.to_string(), name.to_string()))
        .collect()
}

/// 指数候选池 (代码, 中文名)，供设置页列出可勾选的指数。
///
/// 名字在后端写死一份的原因见 `datasource::INDEX_POOL_NAMES` 的注释 ——
/// 前端再抄一份字面量迟早会与候选池漂移。
#[tauri::command]
pub fn list_index_pool() -> Vec<(String, String)> {
    crate::datasource::INDEX_POOL_NAMES
        .iter()
        .map(|(code, name)| (code.to_string(), name.to_string()))
        .collect()
}

/// Query whether the app is running in portable mode (portable.dat next to exe).
#[tauri::command]
pub fn get_portable_mode(portable: State<'_, PortableMode>) -> bool {
    portable.0
}

/// Whether this is a Microsoft Store build. Store builds disable the built-in
/// updater (the Store distributes updates itself); the frontend uses this to
/// choose *which* update UI to show, not whether to show one — the About page
/// swaps the in-app check button for a Store link, and only the status bar
/// hides its button outright.
#[tauri::command]
pub fn is_store_build() -> bool {
    cfg!(feature = "store")
}
