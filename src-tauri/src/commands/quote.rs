use tauri::State;
use std::sync::Arc;
use crate::cache::QuoteCache;
use crate::datasource::DataSourceManager;
use crate::domain::{Quote, IndexQuote, Depth, MinuteData, KLineData};

#[tauri::command]
pub fn get_quotes(cache: State<'_, Arc<QuoteCache>>) -> Vec<Quote> {
    cache.get_all_quotes()
}

#[tauri::command]
pub fn get_indices(cache: State<'_, Arc<QuoteCache>>) -> Vec<IndexQuote> {
    cache.get_indices()
}

#[tauri::command]
pub async fn get_depth(
    code: String,
    market: String,
    manager: State<'_, Arc<DataSourceManager>>,
) -> Result<Depth, String> {
    let source = manager.active_source().ok_or_else(|| {
        crate::logging::warn_throttled("quote.depth.no-source", || {
            "Depth fetch skipped: no active data source".to_string()
        });
        "No active data source".to_string()
    })?;
    source.fetch_depth(&code, &market).await.map_err(|e| {
        // 深度面板打开时 3s 拉一次：断网时逐次记 warn 会把日志刷满，
        // 同一个代码五分钟只记一条。失败原因仍原样交给面板显示。
        crate::logging::warn_throttled(&format!("quote.depth:{}:{}", market, code), || {
            format!("Depth fetch failed ({}:{}): {}", market, code, e)
        });
        e.to_string()
    })
}

#[tauri::command]
pub async fn get_intraday(
    code: String,
    market: String,
    manager: State<'_, Arc<DataSourceManager>>,
) -> Result<Vec<MinuteData>, String> {
    // 优先用活跃源；返回空时回退到备用源（如腾讯对北交所 bj 代码无分时数据）。
    let active_name = manager.active_name();
    if let Some(source) = manager.get_source(&active_name) {
        match source.fetch_minute_data(&code, &market).await {
            Ok(data) if !data.is_empty() => return Ok(data),
            Ok(_) => log::debug!(
                "Intraday empty from active source {} for {}:{}",
                active_name, market, code
            ),
            Err(e) => {
                // 活跃源报错以前被 `if let Ok` 吞掉，图表空白时日志里什么都没有
                crate::logging::warn_throttled(
                    &format!("quote.intraday:{}:{}", market, code),
                    || format!(
                        "Intraday fetch failed on active source {} ({}:{}): {}",
                        active_name, market, code, e
                    ),
                );
            }
        }
    }
    for (name, source) in manager.all_sources() {
        if name == active_name {
            continue;
        }
        match source.fetch_minute_data(&code, &market).await {
            Ok(data) if !data.is_empty() => {
                log::debug!(
                    "Intraday {}:{} fell back from active source {} to {}",
                    market, code, active_name, name
                );
                return Ok(data);
            }
            Ok(_) => {}
            Err(e) => crate::logging::warn_throttled(
                &format!("quote.intraday-fallback:{}:{}:{}", name, market, code),
                || format!("分时回退数据源 {} 失败: {}", name, e),
            ),
        }
    }
    log::debug!("No intraday data for {}:{} from any source", market, code);
    Ok(vec![])
}

fn is_long_period(period: &str) -> bool {
    matches!(period, "daily" | "weekly" | "monthly")
}

/// 把实时行情合成的「今日 K 柱」补进日/周/月 K 序列。
///
/// - 日 K：最后一根不是今天 → 直接追加今天这根。
/// - 周/月 K：若最后一根与本日同属一个 ISO 周 / 自然月，说明它就是当前
///   未完成的周期柱（新浪的周/月 K 只算到昨天），就地合并今天的
///   high/low/close/volume/turnover 并把日期推进到今天；跨周/跨月则追加新柱。
///
/// 日期已经 >= 今天（腾讯本来就有当天柱）时返回 false，不做任何改动。
fn supplement_today_bar(period: &str, bars: &mut Vec<KLineData>, today: KLineData) -> bool {
    use chrono::{Datelike, NaiveDate};
    if !is_long_period(period) {
        return false;
    }
    let Some(last) = bars.last() else {
        return false;
    };
    if last.date.as_str() >= today.date.as_str() {
        return false;
    }
    if period == "weekly" || period == "monthly" {
        let (Ok(last_date), Ok(today_date)) = (
            NaiveDate::parse_from_str(&last.date, "%Y-%m-%d"),
            NaiveDate::parse_from_str(&today.date, "%Y-%m-%d"),
        ) else {
            return false;
        };
        let same_period = if period == "weekly" {
            last_date.iso_week() == today_date.iso_week()
        } else {
            last_date.year() == today_date.year() && last_date.month() == today_date.month()
        };
        if !same_period {
            bars.push(today);
            return true;
        }
        let last = bars.last_mut().expect("non-empty bars checked above");
        last.date = today.date;
        if today.high > last.high {
            last.high = today.high;
        }
        if last.low <= 0.0 || today.low < last.low {
            last.low = today.low;
        }
        last.close = today.close;
        last.volume = last.volume.saturating_add(today.volume);
        last.turnover += today.turnover;
        true
    } else {
        bars.push(today);
        true
    }
}

#[tauri::command]
pub async fn get_kline(
    code: String,
    market: String,
    period: String,
    end_date: Option<String>,
    count: Option<u32>,
    manager: State<'_, Arc<DataSourceManager>>,
) -> Result<Vec<KLineData>, String> {
    // 优先用活跃源；仅返回单根 K 线时视为数据缺失（如腾讯对北交所仅返回当日），回退备用源。
    let active_name = manager.active_name();
    let mut active_result: Vec<KLineData> = Vec::new();
    let mut active_error: Option<String> = None;
    let mut chosen: Option<(String, Vec<KLineData>)> = None;
    if let Some(source) = manager.get_source(&active_name) {
        match source
            .fetch_kline(&code, &market, &period, end_date.as_deref(), count)
            .await
        {
            Ok(data) => {
                if data.len() >= 2 {
                    chosen = Some((active_name.clone(), data));
                } else {
                    active_error = Some(format!("only {} bar(s)", data.len()));
                    active_result = data;
                    log::debug!(
                        "Kline {} from active source {} for {}:{} has {} bar(s), trying fallback",
                        period, active_name, market, code, active_result.len()
                    );
                }
            }
            Err(e) => {
                active_error = Some(e.to_string());
                crate::logging::warn_throttled(
                    &format!("quote.kline:{}:{}:{}", market, code, period),
                    || format!(
                        "Kline {} fetch failed on active source {} ({}:{}): {}",
                        period, active_name, market, code, e
                    ),
                );
            }
        }
    }
    if chosen.is_none() {
        for (name, source) in manager.all_sources() {
            if name == active_name {
                continue;
            }
            match source
                .fetch_kline(&code, &market, &period, end_date.as_deref(), count)
                .await
            {
                Ok(data) if !data.is_empty() => {
                    // 回退来源必须留痕：新浪日/周/月 K 盘中不含当天柱，
                    // 用户报「今天 K 线时有时无」时靠这条确认是不是走了回退。
                    log::info!(
                        "Kline {} {}:{} fell back to {} (active {}: {})",
                        period,
                        market,
                        code,
                        name,
                        active_name,
                        active_error.as_deref().unwrap_or("unavailable")
                    );
                    chosen = Some((name.clone(), data));
                    break;
                }
                Ok(_) => {}
                Err(e) => crate::logging::warn_throttled(
                    &format!("quote.kline-fallback:{}:{}:{}:{}", name, market, code, period),
                    || format!("K线回退数据源 {} 失败: {}", name, e),
                ),
            }
        }
    }
    // 回退失败时返回活跃源的结果（可能为空或单根）。
    let (source_name, mut bars) = chosen.unwrap_or((active_name, active_result));

    // 日/周/月 K 的最新一根缺今天时（新浪盘中、或回退到新浪），用同一数据源
    // 的实时行情合成今天这根。历史翻页请求（带 end_date）绝不能补当天。
    if end_date.is_none() && is_long_period(&period) && !bars.is_empty() {
        let today = crate::datasource::market_clock::beijing_today();
        if bars.last().is_some_and(|last| last.date < today) {
            if let Some(source) = manager.get_source(&source_name) {
                match source.fetch_today_bar(&code, &market).await {
                    Some(today_bar) => {
                        let last_before = bars
                            .last()
                            .map(|b| b.date.clone())
                            .unwrap_or_default();
                        if supplement_today_bar(&period, &mut bars, today_bar) {
                            log::debug!(
                                "Kline {} {}:{} supplemented today's bar from {} (last was {})",
                                period,
                                market,
                                code,
                                source_name,
                                last_before
                            );
                        }
                    }
                    None => crate::logging::warn_throttled(
                        &format!("quote.kline-today:{}:{}:{}", market, code, period),
                        || format!(
                            "Kline {} {}:{} missing today's bar and today's quote is unavailable from {}",
                            period, market, code, source_name
                        ),
                    ),
                }
            }
        }
    }
    Ok(bars)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bar(date: &str, open: f64, high: f64, low: f64, close: f64, volume: u64, turnover: f64) -> KLineData {
        KLineData { date: date.to_string(), open, high, low, close, volume, turnover }
    }

    #[test]
    fn daily_kline_appends_today_bar_when_missing() {
        let mut bars = vec![bar("2026-12-29", 60.0, 62.0, 59.0, 61.0, 1000, 100.0)];
        let today = bar("2026-12-30", 61.5, 64.0, 53.0, 53.11, 2000, 210.0);
        assert!(supplement_today_bar("daily", &mut bars, today));
        assert_eq!(bars.len(), 2);
        assert_eq!(bars[1].date, "2026-12-30");
        assert_eq!(bars[1].close, 53.11);
        assert_eq!(bars[1].volume, 2000);
    }

    #[test]
    fn daily_kline_leaves_existing_today_bar_untouched() {
        let mut bars = vec![bar("2026-12-30", 61.5, 64.0, 53.0, 53.11, 2000, 210.0)];
        let today = bar("2026-12-30", 0.0, 0.0, 0.0, 0.0, 0, 0.0);
        assert!(!supplement_today_bar("daily", &mut bars, today));
        assert_eq!(bars.len(), 1);
        assert_eq!(bars[0].open, 61.5);
    }

    #[test]
    fn weekly_kline_merges_today_into_current_week_bar() {
        let mut bars = vec![
            bar("2026-12-18", 70.0, 72.0, 68.0, 71.0, 500, 50.0),
            bar("2026-12-29", 62.0, 65.0, 58.0, 60.0, 1000, 100.0),
        ];
        let today = bar("2026-12-30", 61.0, 61.5, 53.0, 53.11, 400, 40.0);
        assert!(supplement_today_bar("weekly", &mut bars, today));
        assert_eq!(bars.len(), 2);
        let last = bars.last().unwrap();
        assert_eq!(last.date, "2026-12-30");
        assert_eq!(last.open, 62.0);
        assert_eq!(last.high, 65.0);
        assert_eq!(last.low, 53.0);
        assert_eq!(last.close, 53.11);
        assert_eq!(last.volume, 1400);
        assert_eq!(last.turnover, 140.0);
    }

    #[test]
    fn weekly_kline_appends_bar_when_today_starts_new_week() {
        let mut bars = vec![bar("2026-12-25", 62.0, 65.0, 58.0, 60.0, 1000, 100.0)];
        let today = bar("2026-12-28", 61.0, 62.0, 59.0, 60.5, 400, 40.0);
        assert!(supplement_today_bar("weekly", &mut bars, today));
        assert_eq!(bars.len(), 2);
        assert_eq!(bars[1].date, "2026-12-28");
        assert_eq!(bars[1].open, 61.0);
        assert_eq!(bars[1].volume, 400);
    }

    #[test]
    fn monthly_kline_merges_same_month_and_appends_new_month() {
        let mut bars = vec![bar("2026-11-28", 80.0, 82.0, 78.0, 81.0, 500, 50.0)];
        let today = bar("2026-12-30", 61.0, 61.5, 53.0, 53.11, 400, 40.0);
        assert!(supplement_today_bar("monthly", &mut bars, today.clone()));
        assert_eq!(bars.len(), 2);
        assert_eq!(bars[1].date, "2026-12-30");

        let mut dec = vec![bar("2026-12-15", 70.0, 72.0, 68.0, 71.0, 1000, 100.0)];
        let today2 = bar("2026-12-30", 61.0, 61.5, 53.0, 53.11, 400, 40.0);
        assert!(supplement_today_bar("monthly", &mut dec, today2));
        assert_eq!(dec.len(), 1);
        let last = dec.last().unwrap();
        assert_eq!(last.date, "2026-12-30");
        assert_eq!(last.open, 70.0);
        assert_eq!(last.low, 53.0);
        assert_eq!(last.close, 53.11);
        assert_eq!(last.volume, 1400);
    }

    #[test]
    fn supplement_ignores_empty_or_non_long_period_bars() {
        let mut empty: Vec<KLineData> = vec![];
        let today = bar("2026-12-30", 61.0, 62.0, 60.0, 61.0, 100, 10.0);
        assert!(!supplement_today_bar("daily", &mut empty, today.clone()));

        // 周期保护：即使最后一根日期早于今天，非日/周/月周期也不得被塞入日 K 柱。
        let mut minute = vec![bar("2026-12-29 15:00", 61.0, 62.0, 60.0, 61.0, 100, 10.0)];
        assert!(!supplement_today_bar("30min", &mut minute, today));
        assert_eq!(minute.len(), 1);
        assert_eq!(minute[0].date, "2026-12-29 15:00");
    }
}
