use async_trait::async_trait;
use std::collections::HashMap;
use std::sync::{OnceLock, RwLock};
use std::time::Duration;
use tokio::sync::Notify;
use reqwest::Client;
use crate::domain::*;
use crate::domain::AppError;

// ── Shared HTTP Client ──
// A single reqwest::Client shared across all data source adapters.
// Client::clone() is a shallow copy — the connection pool, TLS config,
// and timeout are all shared by every clone.

static SHARED_CLIENT: OnceLock<Client> = OnceLock::new();

/// Get or initialize the shared reqwest::Client.
/// All adapters should call this and clone the handle.
///
/// `.no_proxy()` 是刻意的：这个 client 只访问境内行情接口，它们全在
/// `detect_and_set_proxy` 的 `NO_PROXY` 名单里。关掉代理自动探测后，
/// client 何时构造就不再影响它读到什么代理环境变量 —— 启动顺序可以自由调整。
/// 需要走代理的请求（更新检查）由 updater 插件自己的 client 负责。
pub fn shared_client() -> &'static Client {
    SHARED_CLIENT.get_or_init(|| {
        Client::builder()
            .no_proxy()
            .timeout(Duration::from_secs(10))
            .user_agent(concat!(
                "Mozilla/5.0 (Windows NT 10.0; Win64; x64) ",
                "AppleWebKit/537.36 (KHTML, like Gecko) ",
                "Chrome/131.0.0.0 Safari/537.36"
            ))
            .pool_max_idle_per_host(10)
            .build()
            .expect("Failed to build shared reqwest Client — TLS backend may be missing")
    })
}

// ── Shared constants across data source adapters ──

/// 指数候选池 —— 顶部指数区里用户可以勾选的**全集**(顺序即设置页「可添加」区的展示顺序)。
///
/// 两个适配器都按这个串批量请求(单次 HTTP),前端再按 `index_codes` 设置过滤排序。
/// 为什么不做成「后端只拉用户选中的那几个」:
/// - 请求本来就是一次批量调用,多带 7 个代码只是响应里多几行文本,开销可忽略;
/// - 全量数据常驻缓存后,用户在设置页勾一个指数**当场**就能看到它出现在顶栏,
///   不必等下一轮轮询(盘中 2 秒、休市可达 30 秒)。
///
/// 新增代码必须在**腾讯与新浪两套接口上都实测有数据**再往里加 —— 两边的指数格式
/// 不同(腾讯 `s_` 简版 11 字段 / 新浪剥掉 `s_` 走股票格式 30+ 字段),一个能取到
/// 不代表另一个也能。已实测(2026-11):下列 16 个双源均可用(中证A500 与 深证100
/// 为本轮新增,代码 `sh000510` / `sz399330`,两源名称与量额一致)。
pub const INDEX_CODES: &str = concat!(
    "s_sh000001,s_sz399001,s_sz399006,s_sh000688,s_sh000698,s_sh000905,s_sh000680,",
    "s_sh000016,s_sh000300,s_sh000852,s_sh000906,s_bj899050,s_sz399106,s_sz399005,",
    "s_sh000510,s_sz399330"
);

/// 指数候选池的代码与中文名，供设置页的候选列表展示。
///
/// 为什么名字要在后端写死一份:指数名来自行情响应而不是代码本身，设置页在用户
/// 尚未选中该指数时拿不到它的名字。若前端再抄一份字面量，就会出现「改了候选池
/// 但设置页还显示旧列表」的漂移 —— 放在这里由 `index_pool_names_match_codes`
/// 测试与 `INDEX_CODES` 对齐差异。
///
/// 顺序即设置页「可添加」区的展示顺序。
pub const INDEX_POOL_NAMES: &[(&str, &str)] = &[
    ("s_sh000001", "上证指数"),
    ("s_sz399001", "深证成指"),
    ("s_sz399006", "创业板指"),
    ("s_sh000688", "科创50"),
    ("s_sh000698", "科创100"),
    ("s_sh000905", "中证500"),
    ("s_sh000680", "科创综指"),
    ("s_sh000016", "上证50"),
    ("s_sh000300", "沪深300"),
    ("s_sh000852", "中证1000"),
    ("s_sh000906", "中证800"),
    ("s_bj899050", "北证50"),
    ("s_sz399106", "深证综指"),
    ("s_sz399005", "中小100"),
    ("s_sh000510", "中证A500"),
    ("s_sz399330", "深证100"),
];

/// 指数区默认勾选的指数,即 1.5.x 版本硬编码的那 7 个。
/// 与 `db::DEFAULT_INDEX_CODES_JSON` 是同一份数据的两种写法,由
/// `default_index_codes_match_datasource` 测试保证不会漂移。
pub const DEFAULT_INDEX_CODES: &[&str] = &[
    "s_sh000001", // 上证指数
    "s_sz399001", // 深证成指
    "s_sz399006", // 创业板指
    "s_sh000688", // 科创50
    "s_sh000698", // 科创100
    "s_sh000905", // 中证500
    "s_sh000680", // 科创综指
];

/// Ticker window default dimensions (logical pixels — keep in sync with
/// `tauri.conf.json` → `app.windows[ticker]` and `SPARKLINE_CANVAS_WIDTH`;
/// the frontend no longer carries a width constant).
///
/// 宽度按内容配平：内边距 16 + 文字列 108 + 图前间距 8 + 分时图 88 = 220。
/// 文字列（名称 / 价格 + 涨跌）吃掉剩余宽度；再窄会截长名称、再把涨跌条挤出
/// 右缘，再宽只会在文字与图之间多出一块空白。
///
/// The ticker's height is only a first-launch fallback: the frontend measures the
/// real content height, calls `set_ticker_size`, and persists it to the internal
/// `ticker_height` setting (see `useTickerWindowHeight.ts`). Startup and
/// `set_ticker_visible` restore that saved height before restoring the window
/// position, so the bottom-edge anchor never mistakes a size change for a move.
///
/// Consumers needing *physical* pixels (e.g. `window_bounds` sizing) must
/// multiply by the relevant monitor's `scale_factor()` — the raw value
/// undersizes the window at DPI ≠ 100%.
pub const TICKER_WIDTH: u32 = 220;
pub const TICKER_HEIGHT: u32 = 40;

// ── Data Normalization ──

/// 成交量归一化: 手 → 股 (×100)
pub const VOLUME_HANDS_TO_SHARES: u64 = 100;

/// 成交额归一化: 万元 → 元 (×10000)
pub const TURNOVER_WAN_TO_YUAN: f64 = 10000.0;

/// 将成交量从手转换为股
#[inline]
pub fn normalize_volume(volume_hands: u64) -> u64 {
    volume_hands * VOLUME_HANDS_TO_SHARES
}

/// 将成交额从万元转换为元
#[inline]
pub fn normalize_turnover(turnover_wan: f64) -> f64 {
    turnover_wan * TURNOVER_WAN_TO_YUAN
}

/// Derive a display category from a full CN symbol (sh/sz/bj + 6-digit code),
/// following the A-share code-assignment convention:
///   sh 0xxxxx → 指数 (上证/中证);  sh 5xxxxx → ETF;  sh 6xxxxx → A股;  sh 9xxxxx → B股
///   sz 399xxx → 指数 (深证);      sz 159xxx → ETF; sz 16xxxx → LOF;  sz 2xxxxx → B股;  其余 → A股
///   bj 899xxx → 指数 (北证50 等);  其余 bj → 北交所 A股
/// Returns "" for symbols without a CN exchange prefix (HK/US etc.).
pub fn cn_category(full_code: &str) -> &'static str {
    if full_code.starts_with("sh") {
        let code = &full_code[2..];
        if code.starts_with('0') {
            return "ZS";
        }
        if code.starts_with('5') {
            return "ETF";
        }
        if code.starts_with('9') {
            return "GP-B";
        }
        return "GP-A";
    }
    if full_code.starts_with("sz") {
        let code = &full_code[2..];
        if code.starts_with("39") {
            return "ZS";
        }
        if code.starts_with("159") {
            return "ETF";
        }
        if code.starts_with("16") {
            return "LOF";
        }
        if code.starts_with('2') {
            return "GP-B";
        }
        return "GP-A";
    }
    if full_code.starts_with("bj") {
        let code = &full_code[2..];
        if code.starts_with("899") {
            return "ZS";
        }
        return "GP-A";
    }
    ""
}

/// 将图表周期字符串映射为分钟跨度（仅分钟周期返回 Some）。
/// 用于区分分钟 K 线与日/周/月 K 线。
pub fn minute_span(period: &str) -> Option<u32> {
    match period {
        "1min" => Some(1),
        "5min" => Some(5),
        "15min" => Some(15),
        "30min" => Some(30),
        "60min" => Some(60),
        _ => None,
    }
}

/// Abstract data source trait — all market data adapters implement this
#[async_trait]
pub trait DataSource: Send + Sync {
    /// Unique identifier for this data source
    fn name(&self) -> &str;

    /// Human-readable display name
    fn display_name(&self) -> &str;

    /// Fetch real-time quotes (batch)
    async fn fetch_realtime(
        &self,
        codes: &[String],
        market: &str,
    ) -> Result<Vec<Quote>, AppError>;

    /// Fetch major indices
    async fn fetch_indices(&self) -> Result<Vec<IndexQuote>, AppError>;

    /// Search stocks (fuzzy match code or name)
    async fn search(
        &self,
        keyword: &str,
        market: &str,
    ) -> Result<Vec<StockBrief>, AppError>;

    /// Fetch 5-level depth (bid/ask order book)
    async fn fetch_depth(
        &self,
        _code: &str,
        _market: &str,
    ) -> Result<crate::domain::Depth, AppError> {
        Ok(crate::domain::Depth {
            code: _code.to_string(),
            bids: vec![],
            asks: vec![],
        })
    }

    /// Fetch intraday minute data for charting
    async fn fetch_minute_data(
        &self,
        _code: &str,
        _market: &str,
    ) -> Result<Vec<crate::domain::MinuteData>, AppError> {
        Ok(vec![])
    }

    /// Fetch K-line data for charting (daily/weekly/monthly)
    /// - `end_date`: None → latest data; Some("YYYY-MM-DD") → data up to and including this date
    /// - `count`: None → default 200; Some(n) → return at most n bars
    async fn fetch_kline(
        &self,
        _code: &str,
        _market: &str,
        _period: &str,
        _end_date: Option<&str>,
        _count: Option<u32>,
    ) -> Result<Vec<crate::domain::KLineData>, AppError> {
        Ok(vec![])
    }

    /// 从实时报价合成「今天」尚未收盘的日 K 柱。仅当报价接口自己给出的交易日
    /// 等于北京时间的今天（排除周末/节假日/停牌导致的陈旧报价）且 OHLC 有效时
    /// 返回 Some。用于补齐新浪日/周/月 K 盘中不含当天柱的缺口。
    async fn fetch_today_bar(
        &self,
        _code: &str,
        _market: &str,
    ) -> Option<crate::domain::KLineData> {
        None
    }

    /// Health check
    async fn health_check(&self) -> Result<bool, AppError>;
}

/// Data source manager — registration, switching, unified dispatch
pub struct DataSourceManager {
    sources: HashMap<String, Box<dyn DataSource>>,
    /// 注册顺序。`HashMap` 的迭代顺序每个进程随机 —— 直接迭代它的话，
    /// 设置页与顶栏下拉里「备用源」可能排到「主数据源」前面，且每次启动
    /// 顺序都可能不同。对外列表一律按注册顺序给出。
    order: Vec<String>,
    active: RwLock<String>,
    pub wakeup: Notify,
}

impl DataSourceManager {
    pub fn new() -> Self {
        Self {
            sources: HashMap::new(),
            order: Vec::new(),
            active: RwLock::new(String::new()),
            wakeup: Notify::new(),
        }
    }

    /// Register a data source. First registered source becomes active automatically.
    pub fn register(&mut self, source: Box<dyn DataSource>) {
        let name = source.name().to_string();
        if self.sources.is_empty() {
            *self.active.write().unwrap_or_else(|e| e.into_inner()) = name.clone();
        }
        if !self.sources.contains_key(&name) {
            self.order.push(name.clone());
        }
        self.sources.insert(name, source);
    }

    /// Switch the active data source (notifies the scheduler to refresh immediately).
    pub fn set_active(&self, name: &str) -> Result<(), String> {
        if self.sources.contains_key(name) {
            *self.active.write().unwrap_or_else(|e| e.into_inner()) = name.to_string();
            log::info!("Data source switched to: {}", name);
            self.wakeup.notify_one();
            Ok(())
        } else {
            log::warn!("Attempted to switch to unregistered data source: {}", name);
            Err(format!("Data source '{}' is not registered", name))
        }
    }

    /// Set the active data source WITHOUT notifying the scheduler.
    /// Used during initial setup — the scheduler's main loop will pick up
    /// the correct source on its first tick without a duplicate wakeup fetch.
    pub fn set_active_initial(&self, name: &str) -> Result<(), String> {
        if self.sources.contains_key(name) {
            *self.active.write().unwrap_or_else(|e| e.into_inner()) = name.to_string();
            log::info!("Data source set (initial): {}", name);
            Ok(())
        } else {
            log::warn!("Attempted to set unregistered data source: {}", name);
            Err(format!("Data source '{}' is not registered", name))
        }
    }

    /// Get the name of the currently active data source
    pub fn active_name(&self) -> String {
        self.active.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// Get a reference to the currently active data source.
    /// Returns None if no source is registered (shouldn't happen after setup).
    pub fn active_source(&self) -> Option<&dyn DataSource> {
        let name = self.active.read().unwrap_or_else(|e| e.into_inner());
        self.sources.get(&*name).map(|s| s.as_ref())
    }

    /// Get a reference to a specific data source by name
    pub fn get_source(&self, name: &str) -> Option<&dyn DataSource> {
        self.sources.get(name).map(|s| s.as_ref())
    }

    /// Iterate over all registered data sources (name, source), in registration order
    pub fn all_sources(&self) -> Vec<(String, &dyn DataSource)> {
        self.order
            .iter()
            .filter_map(|name| {
                self.sources
                    .get(name)
                    .map(|source| (name.clone(), source.as_ref()))
            })
            .collect()
    }

    /// List all registered data sources (id, display_name), in registration order
    pub fn list_sources(&self) -> Vec<(&str, &str)> {
        self.order
            .iter()
            .filter_map(|name| {
                self.sources
                    .get(name)
                    .map(|source| (name.as_str(), source.display_name()))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn minute_span_maps_known_periods() {
        assert_eq!(minute_span("1min"), Some(1));
        assert_eq!(minute_span("5min"), Some(5));
        assert_eq!(minute_span("15min"), Some(15));
        assert_eq!(minute_span("30min"), Some(30));
        assert_eq!(minute_span("60min"), Some(60));
        assert_eq!(minute_span("daily"), None);
        assert_eq!(minute_span("weekly"), None);
    }

    /// 候选池的代码表与名字表必须一一对应、且顺序一致 —— 设置页直接按下标
    /// 对应展示，错位会让「上证50」显示成别的指数。
    #[test]
    fn index_pool_names_match_codes() {
        let codes: Vec<&str> = INDEX_CODES.split(',').collect();
        let names: Vec<&str> = INDEX_POOL_NAMES.iter().map(|(c, _)| *c).collect();
        assert_eq!(codes, names, "INDEX_POOL_NAMES 的顺序与内容必须与 INDEX_CODES 一致");
        assert_eq!(codes.len(), 16);

        // 默认勾选的 7 个必须是候选池的子集，且保持原有先后
        for code in DEFAULT_INDEX_CODES {
            assert!(codes.contains(code), "默认指数 {} 不在候选池中", code);
        }
    }

    #[test]
    fn cn_category_classifies_cn_symbols() {        assert_eq!(cn_category("sh600519"), "GP-A");
        assert_eq!(cn_category("sz000001"), "GP-A");
        assert_eq!(cn_category("sz300750"), "GP-A");
        assert_eq!(cn_category("sh000852"), "ZS");
        assert_eq!(cn_category("sz399006"), "ZS");
        assert_eq!(cn_category("sh510050"), "ETF");
        assert_eq!(cn_category("sz159915"), "ETF");
        assert_eq!(cn_category("sz161725"), "LOF");
        assert_eq!(cn_category("sh900901"), "GP-B");
        assert_eq!(cn_category("bj920185"), "GP-A");
        assert_eq!(cn_category("bj899050"), "ZS");
        assert_eq!(cn_category(""), "");
    }

    /// 下拉框按注册顺序展示。`HashMap` 迭代顺序每个进程随机，曾经会让
    /// 「备用源」排到「主数据源」前面，且每次启动都可能换位置。
    #[test]
    fn list_sources_keeps_registration_order() {
        struct Dummy(&'static str, &'static str);

        #[async_trait]
        impl DataSource for Dummy {
            fn name(&self) -> &str {
                self.0
            }

            fn display_name(&self) -> &str {
                self.1
            }

            async fn fetch_realtime(
                &self,
                _codes: &[String],
                _market: &str,
            ) -> Result<Vec<Quote>, AppError> {
                Ok(vec![])
            }

            async fn fetch_indices(&self) -> Result<Vec<IndexQuote>, AppError> {
                Ok(vec![])
            }

            async fn search(
                &self,
                _keyword: &str,
                _market: &str,
            ) -> Result<Vec<StockBrief>, AppError> {
                Ok(vec![])
            }

            async fn health_check(&self) -> Result<bool, AppError> {
                Ok(true)
            }
        }

        let mut manager = DataSourceManager::new();
        manager.register(Box::new(Dummy("tencent", "主数据源")));
        manager.register(Box::new(Dummy("sina", "备用源")));

        let names: Vec<&str> = manager
            .list_sources()
            .into_iter()
            .map(|(_, name)| name)
            .collect();
        assert_eq!(names, vec!["主数据源", "备用源"]);
    }
}

pub mod sina;
pub mod tencent;
pub mod market;
pub mod market_clock;
pub mod search;
pub mod headers;
