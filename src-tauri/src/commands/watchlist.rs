use tauri::State;
use std::sync::Arc;
use crate::db::{Database, WatchGroup, WatchlistSnapshot};
use crate::datasource::DataSourceManager;
use crate::events::emit_or_warn;

/// 自选表的一次性全量状态:股票池 + 分组(含组内有序成员) + 默认分组。
///
/// 不用 `get_watchlist` + `get_watch_groups` 两个命令:分组标签栏切换必须瞬时，
/// 分两次拉就必然出现「分组已到、成员还没到」的中间态。一次拿全，前端切分组是
/// 纯本地过滤。
#[tauri::command]
pub fn get_watchlist(db: State<'_, Arc<Database>>) -> Result<WatchlistSnapshot, String> {
    db.get_watchlist_snapshot().map_err(|e| db_error("get_watchlist", e))
}

/// 命令层是所有写操作的入口：数据库错误在这里留一条日志。
///
/// 错误本身会作为字符串交给界面，但界面的 `console.error` 未必能被用户带回来
/// —— 用户报「删不掉 / 加不上」时，日志文件里得有对应的一条。
fn db_error(op: &str, e: rusqlite::Error) -> String {
    log::warn!("[watchlist] {} failed: {}", op, e);
    e.to_string()
}

/// 新增自选:股票入池(已在池中则复用) + 加入勾选的分组。
/// `group_ids` 为空/None 时落进默认分组。多归属下已在其它分组也能直接加入,不做移动。
#[tauri::command]
pub fn add_watch(
    app_handle: tauri::AppHandle,
    db: State<'_, Arc<Database>>,
    code: String,
    market: String,
    name: String,
    group_ids: Option<Vec<i64>>,
) -> Result<(), String> {
    let groups = group_ids.as_deref().unwrap_or(&[]);
    db.add_watch(&code, &market, &name, groups)
        .map_err(|e| db_error("add_watch", e))?;
    emit_or_warn(&app_handle, "watchlist-changed", ());
    log::info!(
        "[watchlist] added {}:{} ({}) groups={:?}",
        market, code, name, groups
    );
    Ok(())
}

/// 彻底删除自选:解除全部分组关联并从池中移除。
#[tauri::command]
pub fn remove_watch(
    app_handle: tauri::AppHandle,
    db: State<'_, Arc<Database>>,
    code: String,
    market: String,
) -> Result<(), String> {
    db.remove_watch(&code, &market)
        .map_err(|e| db_error("remove_watch", e))?;
    emit_or_warn(&app_handle, "watchlist-changed", ());
    log::info!("[watchlist] removed {}:{} from all groups", market, code);
    Ok(())
}

/// 把自选移出某个分组。返回 true 表示它因此不属于任何分组、已被连根删除
/// —— 前端据此在菜单里把文案换成「删除自选」，所以这个返回值是行为契约的一部分。
#[tauri::command]
pub fn remove_watch_from_group(
    app_handle: tauri::AppHandle,
    db: State<'_, Arc<Database>>,
    group_id: i64,
    watch_id: i64,
) -> Result<bool, String> {
    let deleted = db
        .remove_watch_from_group(group_id, watch_id)
        .map_err(|e| db_error("remove_watch_from_group", e))?;
    emit_or_warn(&app_handle, "watchlist-changed", ());
    if deleted {
        log::info!(
            "[watchlist] removed watch {} from its last group {} — watch deleted",
            watch_id, group_id
        );
    }
    Ok(deleted)
}

/// 全量覆盖一只自选的分组归属(右键「添加到分组」多选提交)。
/// 空集合会被后端拒绝 —— 勾选框全清空是很容易误触的状态，静默删数据代价太大。
#[tauri::command]
pub fn set_watch_groups(
    app_handle: tauri::AppHandle,
    db: State<'_, Arc<Database>>,
    watch_id: i64,
    group_ids: Vec<i64>,
) -> Result<(), String> {
    db.set_watch_groups(watch_id, &group_ids)
        .map_err(|e| db_error("set_watch_groups", e))?;
    emit_or_warn(&app_handle, "watchlist-changed", ());
    log::info!(
        "[watchlist] set groups for watch {}: {:?}",
        watch_id, group_ids
    );
    Ok(())
}

/// 设置或清除一只自选的持仓（成本价 + 股数）。两者都为 None 表示清除持仓。
/// 持仓挂在全局股票池的行上，同一只股票在各分组里共用一份。
#[tauri::command]
pub fn set_watch_holding(
    app_handle: tauri::AppHandle,
    db: State<'_, Arc<Database>>,
    watch_id: i64,
    cost_price: Option<f64>,
    shares: Option<i64>,
) -> Result<(), String> {
    db.set_watch_holding(watch_id, cost_price, shares)
        .map_err(|e| db_error("set_watch_holding", e))?;
    emit_or_warn(&app_handle, "watchlist-changed", ());
    log::info!(
        "[watchlist] set holding for watch {}: cost={:?} shares={:?}",
        watch_id,
        cost_price,
        shares
    );
    Ok(())
}

// ── 组内排序 ──
// 全部按 (group_id, watch_id) 定位:多归属下同一只股票在不同分组里位置不同，
// 只给 watch_id 无法确定该动哪个分组。

#[tauri::command]
pub fn move_group_member_top(
    app_handle: tauri::AppHandle,
    db: State<'_, Arc<Database>>,
    group_id: i64,
    watch_id: i64,
) -> Result<(), String> {
    db.move_group_member_top(group_id, watch_id)
        .map_err(|e| db_error("move_group_member_top", e))?;
    emit_or_warn(&app_handle, "watchlist-changed", ());
    log::debug!("[watchlist] move watch {} in group {} -> top", watch_id, group_id);
    Ok(())
}

#[tauri::command]
pub fn move_group_member_up(
    app_handle: tauri::AppHandle,
    db: State<'_, Arc<Database>>,
    group_id: i64,
    watch_id: i64,
) -> Result<(), String> {
    db.move_group_member_up(group_id, watch_id)
        .map_err(|e| db_error("move_group_member_up", e))?;
    emit_or_warn(&app_handle, "watchlist-changed", ());
    log::debug!("[watchlist] move watch {} in group {} -> up", watch_id, group_id);
    Ok(())
}

#[tauri::command]
pub fn move_group_member_down(
    app_handle: tauri::AppHandle,
    db: State<'_, Arc<Database>>,
    group_id: i64,
    watch_id: i64,
) -> Result<(), String> {
    db.move_group_member_down(group_id, watch_id)
        .map_err(|e| db_error("move_group_member_down", e))?;
    emit_or_warn(&app_handle, "watchlist-changed", ());
    log::debug!("[watchlist] move watch {} in group {} -> down", watch_id, group_id);
    Ok(())
}

#[tauri::command]
pub fn reorder_group_members(
    app_handle: tauri::AppHandle,
    db: State<'_, Arc<Database>>,
    group_id: i64,
    watch_ids: Vec<i64>,
) -> Result<(), String> {
    db.reorder_group_members(group_id, &watch_ids)
        .map_err(|e| db_error("reorder_group_members", e))?;
    emit_or_warn(&app_handle, "watchlist-changed", ());
    log::debug!("[watchlist] reordered {} member(s) in group {}", watch_ids.len(), group_id);
    Ok(())
}

// ── 分组 CRUD ──

/// 新建分组。返回完整分组行，前端可直接切到新分组，不必再拉一次列表。
#[tauri::command]
pub fn add_watch_group(
    app_handle: tauri::AppHandle,
    db: State<'_, Arc<Database>>,
    name: String,
) -> Result<WatchGroup, String> {
    let group = db
        .add_watch_group(&name)
        .map_err(|e| db_error("add_watch_group", e))?;
    emit_or_warn(&app_handle, "watchlist-changed", ());
    log::info!("[watchlist] added group {} '{}'", group.id, group.name);
    Ok(group)
}

#[tauri::command]
pub fn rename_watch_group(
    app_handle: tauri::AppHandle,
    db: State<'_, Arc<Database>>,
    id: i64,
    name: String,
) -> Result<(), String> {
    db.rename_watch_group(id, &name)
        .map_err(|e| db_error("rename_watch_group", e))?;
    emit_or_warn(&app_handle, "watchlist-changed", ());
    log::info!("[watchlist] renamed group {} to '{}'", id, name);
    Ok(())
}

/// 删除分组。不删自选 —— 仅解除该分组关联，因此变成孤儿的股票并入默认分组。
/// 返回被救回的孤儿数量，供前端提示影响面。
#[tauri::command]
pub fn delete_watch_group(
    app_handle: tauri::AppHandle,
    db: State<'_, Arc<Database>>,
    id: i64,
) -> Result<usize, String> {
    let rescued = db
        .delete_watch_group(id)
        .map_err(|e| db_error("delete_watch_group", e))?;
    emit_or_warn(&app_handle, "watchlist-changed", ());
    log::info!(
        "[watchlist] deleted group {} — {} orphan watch(es) moved to the fallback group",
        id, rescued
    );
    Ok(rescued)
}

#[tauri::command]
pub fn reorder_watch_groups(
    app_handle: tauri::AppHandle,
    db: State<'_, Arc<Database>>,
    ids: Vec<i64>,
) -> Result<(), String> {
    db.reorder_watch_groups(&ids)
        .map_err(|e| db_error("reorder_watch_groups", e))?;
    emit_or_warn(&app_handle, "watchlist-changed", ());
    log::debug!("[watchlist] reordered {} group(s)", ids.len());
    Ok(())
}

// ── 行情条播报范围 ──

#[tauri::command]
pub fn set_watch_ticker_enabled(
    app_handle: tauri::AppHandle,
    db: State<'_, Arc<Database>>,
    id: i64,
    enabled: bool,
) -> Result<(), String> {
    db.set_watch_ticker_enabled(id, enabled)
        .map_err(|e| db_error("set_watch_ticker_enabled", e))?;
    // 复用已有的 watchlist-changed 事件：行情条窗口正是靠它刷新列表，
    // 因此开关一拨即在行情条生效，无需新增事件。
    emit_or_warn(&app_handle, "watchlist-changed", ());
    log::debug!("[watchlist] ticker enabled={} for watch {}", enabled, id);
    Ok(())
}

/// 批量开关播报 —— 设置页「按分组全选/全不选」用。
#[tauri::command]
pub fn set_ticker_enabled_bulk(
    app_handle: tauri::AppHandle,
    db: State<'_, Arc<Database>>,
    ids: Vec<i64>,
    enabled: bool,
) -> Result<(), String> {
    db.set_ticker_enabled_bulk(&ids, enabled)
        .map_err(|e| db_error("set_ticker_enabled_bulk", e))?;
    emit_or_warn(&app_handle, "watchlist-changed", ());
    log::debug!(
        "[watchlist] ticker enabled={} for {} watch(es)",
        enabled, ids.len()
    );
    Ok(())
}

/// 重排行情条轮播顺序。传入的是设置页「全部」视图下播报范围列表的顺序。
#[tauri::command]
pub fn reorder_ticker(
    app_handle: tauri::AppHandle,
    db: State<'_, Arc<Database>>,
    ids: Vec<i64>,
) -> Result<(), String> {
    db.reorder_ticker(&ids)
        .map_err(|e| db_error("reorder_ticker", e))?;
    emit_or_warn(&app_handle, "watchlist-changed", ());
    log::debug!("[watchlist] reordered {} ticker item(s)", ids.len());
    Ok(())
}

#[tauri::command]
pub async fn search_stocks(
    manager: State<'_, Arc<DataSourceManager>>,
    keyword: String,
) -> Result<Vec<crate::domain::StockBrief>, String> {
    Ok(crate::datasource::search::search_cn(manager.inner().as_ref(), &keyword).await)
}
