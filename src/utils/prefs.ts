// src/utils/prefs.ts — 设置项的取值域、默认值与解析工具
//
// 设置以字符串存在 SQLite 的 `settings` 表里（key-value），复杂结构走 JSON。
// 「字符串 → 结构化值」的解析集中在这里，避免每个组件各写一份 JSON.parse
// 并在数据损坏时抛出未捕获异常。

import { isValidAccelerator } from './hotkey';

/** 自选表可配置的列。顺序即设置页里的展示顺序，也是「全部显示」时的表格列序。 */
export const ALL_COLUMNS = [
  { key: 'code', label: '代码', required: true },
  { key: 'name', label: '名称', required: true },
  { key: 'price', label: '最新价' },
  { key: 'change_pct', label: '涨跌幅' },
  { key: 'change', label: '涨跌额' },
  { key: 'volume', label: '成交量' },
  { key: 'turnover', label: '成交额' },
  { key: 'turnover_rate', label: '换手率' },
  { key: 'holding', label: '持仓' },
  { key: 'pnl', label: '浮动盈亏' },
] as const;

export type ColumnKey = (typeof ALL_COLUMNS)[number]['key'];

/**
 * 各列默认的相对宽度（权重）。
 *
 * 列表始终占满容器：渲染时按容器宽度等比例归一（见 utils/columnWidths），
 * 所以这里只管相对比例，不管像素。用户拖动列头后的比例存在
 * `watchlist_column_widths`（见 parseColumnWidths），没拖过的列用这里的默认值。
 */
export const DEFAULT_COLUMN_WIDTHS: Record<ColumnKey, number> = {
  code: 76,
  name: 190,
  price: 100,
  change_pct: 100,
  change: 90,
  volume: 90,
  turnover: 100,
  turnover_rate: 80,
  holding: 120,
  pnl: 118,
};

/** 默认相对宽度的总和。保存拖拽结果时把整组列归一到这个总量，新增/隐藏列时比例才一致。 */
export const COLUMN_WIDTH_TOTAL = Object.values(DEFAULT_COLUMN_WIDTHS).reduce((a, b) => a + b, 0);

/** 拖拽时单列的最小渲染宽度（px）。其它列按比例联动时同样不得低于它。 */
export const COLUMN_MIN_WIDTH_PX = 48;

/** 权重合法区间（解析时夹取，防手工改坏的值）。只约束相对值，不是像素下限。 */
export const COLUMN_WEIGHT_MIN = 1;
export const COLUMN_WEIGHT_MAX = 10000;

/** 用户覆盖的列宽权重：只存改过的列，缺键 = 用 DEFAULT_COLUMN_WIDTHS。 */
export type ColumnWidths = Partial<Record<ColumnKey, number>>;

/**
 * 解析 `watchlist_column_widths`：JSON 对象 `{列key: 相对宽度}`。
 *
 * 未知列、非数值一律忽略；合法数值夹到 [COLUMN_WEIGHT_MIN, COLUMN_WEIGHT_MAX]
 * 并取整。任何坏输入都退回空表（全部用默认权重）而不抛错 —— 与其它设置项同一契约。
 */
export function parseColumnWidths(raw: string | undefined): ColumnWidths {
  if (!raw) return {};
  let parsed: unknown;
  try {
    parsed = JSON.parse(raw);
  } catch {
    return {};
  }
  if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) return {};
  const known = new Set<string>(ALL_COLUMNS.map((c) => c.key));
  const out: ColumnWidths = {};
  for (const [key, value] of Object.entries(parsed as Record<string, unknown>)) {
    if (!known.has(key) || typeof value !== 'number' || !Number.isFinite(value)) continue;
    out[key as ColumnKey] = Math.min(
      Math.max(Math.round(value), COLUMN_WEIGHT_MIN),
      COLUMN_WEIGHT_MAX,
    );
  }
  return out;
}

/** 某列实际使用的相对宽度：有用户覆盖用覆盖值，否则用默认值。 */
export function columnWidth(key: ColumnKey, widths: ColumnWidths): number {
  return widths[key] ?? DEFAULT_COLUMN_WIDTHS[key];
}

export const REQUIRED_COLUMNS: ColumnKey[] = ALL_COLUMNS
  .filter((c) => 'required' in c && c.required)
  .map((c) => c.key);

export function columnLabel(key: ColumnKey): string {
  return ALL_COLUMNS.find((c) => c.key === key)?.label ?? key;
}

/** 表格默认排序。「不排序」是合法状态（null），此时按自选自身顺序排列。 */
export interface DefaultSort {
  key: ColumnKey;
  order: 'ascend' | 'descend';
}

/** 市场概览板块榜单条数的合法区间，与后端 `market::SECTOR_TOP_N_MIN/MAX` 一致。 */
export const SECTOR_TOP_N_MIN = 1;
export const SECTOR_TOP_N_MAX = 50;

/** 板块榜单条数的可选档位。设置页原有一个「自定义」输入框，去掉后取值域就收在这两档上。
 *  区间常量留着是因为后端 `clamp_top_n` 仍按 1–50 兜底（IPC 参数不能假设已被校验）。 */
export const SECTOR_TOP_N_PRESETS: readonly number[] = [5, 10];

/**
 * 把任意条数归到最近的预设档。
 *
 * 取值域收窄后，库里可能还留着老版本存的自定义值（8、20 之类）—— 分段控件拿它
 * 一个都匹配不上，会显示成「全都不选中」。设置页打开时用它对齐，见 MarketSection。
 * 距离相等时取较小的一档（`<` 而不是 `<=`），7 归 5。
 */
export function nearestTopNPreset(n: number): number {
  return SECTOR_TOP_N_PRESETS.reduce((best, p) =>
    Math.abs(p - n) < Math.abs(best - n) ? p : best,
  );
}

/** 分组名长度上限，与后端 `db::GROUP_NAME_MAX_LEN` 一致。 */
export const GROUP_NAME_MAX_LEN = 20;

export const TICKER_ITEMS_MIN = 1;

/** 分段控件里列出的预设档位上限。超过它的取值走「自定义」输入框。 */
export const TICKER_ITEMS_PRESET_MAX = 4;

/** 单次轮播条数的上限，也是「自定义」能填到的最大值。
 *  它同时决定行情条窗口的最大高度：开迷你分时线后一行被 30px 的图格撑到约 32px，
 *  10 条约 320px（宽度固定 220px，见 datasource::TICKER_WIDTH 的配平；窗口高度由 useTickerWindowHeight 按内容量出来，
 *  没有 maxHeight 约束）。 */
export const TICKER_ITEMS_MAX = 10;

export function clampTopN(n: number): number {
  if (!Number.isFinite(n)) return SECTOR_TOP_N_MIN;
  return Math.min(Math.max(Math.round(n), SECTOR_TOP_N_MIN), SECTOR_TOP_N_MAX);
}

export function clampTickerItems(n: number): number {
  if (!Number.isFinite(n)) return 1;
  return Math.min(Math.max(Math.round(n), TICKER_ITEMS_MIN), TICKER_ITEMS_MAX);
}

/** 行情条轮播间隔（秒）的取值范围。下限 1s 已经比行情刷新间隔（交易中 2s）还快，
 *  没必要再小；上限 60s 让一屏能停得足够久。 */
export const TICKER_ROTATE_MIN = 1;
export const TICKER_ROTATE_MAX = 60;

/** 默认 3 秒 —— 与后端 `DEFAULT_SETTINGS` 的 `ticker_rotate_seconds` 一致。 */
export const TICKER_ROTATE_DEFAULT = 3;

/**
 * 轮播间隔夹取。非法值退回默认档而不是下限：设置被手工改坏时，
 * 停在一直以来的 3s 比突然变成每 1s 狂翻更不吓人。
 */
export function clampTickerRotate(n: number): number {
  if (!Number.isFinite(n)) return TICKER_ROTATE_DEFAULT;
  return Math.min(Math.max(Math.round(n), TICKER_ROTATE_MIN), TICKER_ROTATE_MAX);
}

/**
 * 行情条迷你分时线开关，默认关。
 *
 * 落库值 `on` / `off`。缺失、空串与坏值都按关处理（首装默认）；早期版本存过的
 * `price` / `limit` / `both` 是「开」的历史写法，继续按开处理，不迁移数据。
 * 键名保持 `ticker_chart_mode`：它已经是 wire format，改键会让老库里的设置失效。
 */
export function parseTickerChartEnabled(raw: string | undefined): boolean {
  return raw === 'on' || raw === 'both' || raw === 'price' || raw === 'limit';
}

/**
 * 行情条迷你分时线的画法。
 *
 * `axis` = 0% 虚线 + 价格曲线 + 一条 x 轴线与三个刻度（起点/午间/终点）；
 * `plain` = 只有 0% 虚线与价格曲线。默认 `axis`：格子很小，没有轴线时「横轴是
 * 一整个交易日」只能靠曲线午间那段断口去猜，第一次看的人不知道左边是几点。
 */
export const TICKER_CHART_STYLES = ['axis', 'plain'] as const;
export type TickerChartStyle = (typeof TICKER_CHART_STYLES)[number];

/** 非法/缺失归为 `axis` —— 与 Rust 侧 `DEFAULT_SETTINGS` 的默认值一致。 */
export function parseTickerChartStyle(raw: string | undefined): TickerChartStyle {
  return (TICKER_CHART_STYLES as readonly string[]).includes(raw ?? '')
    ? (raw as TickerChartStyle)
    : 'axis';
}

/**
 * 解析设置里的 JSON 数组。任何异常（缺键、非法 JSON、类型不符）都退回 `fallback`
 * 而不是抛出 —— 设置值可能被手工改坏或来自旧版本，一个坏键不该让整个界面白屏。
 */
export function parseJsonArray<T>(raw: string | undefined, fallback: T[]): T[] {
  if (!raw) return fallback;
  try {
    const parsed = JSON.parse(raw);
    return Array.isArray(parsed) ? (parsed as T[]) : fallback;
  } catch {
    return fallback;
  }
}

/**
 * 列配置：过滤掉未知列、去重，并在必选列被坏配置抹掉时补回队首。
 *
 * 除此之外完全尊重用户顺序 —— 必选列（代码/名称）不可**隐藏**，但可以拖动，
 * 把「名称」排到「代码」前面是合法的。
 */
export function parseColumns(raw: string | undefined): ColumnKey[] {
  const known = new Set<string>(ALL_COLUMNS.map((c) => c.key));
  const parsed = parseJsonArray<string>(raw, [])
    .filter((k): k is ColumnKey => known.has(k));
  const deduped = Array.from(new Set(parsed));
  if (deduped.length === 0) return ALL_COLUMNS.map((c) => c.key);
  const missing = REQUIRED_COLUMNS.filter((k) => !deduped.includes(k));
  return [...missing, ...deduped];
}

/** 默认排序配置。空串/非法值/未知列都表示「不排序」。 */
export function parseDefaultSort(raw: string | undefined): DefaultSort | null {
  if (!raw) return null;
  try {
    const parsed = JSON.parse(raw) as Partial<DefaultSort> | null;
    if (!parsed || typeof parsed.key !== 'string') return null;
    const known = ALL_COLUMNS.some((c) => c.key === parsed.key);
    if (!known) return null;
    const order = parsed.order === 'ascend' ? 'ascend' : 'descend';
    return { key: parsed.key as ColumnKey, order };
  } catch {
    return null;
  }
}

/** 布尔型设置：约定 "1" 为开、"0" 为关。缺键时取 `fallback`。 */
export function parseBool(raw: string | undefined, fallback: boolean): boolean {
  if (raw === '1') return true;
  if (raw === '0') return false;
  return fallback;
}

export function parseCount(raw: string | undefined, fallback: number, clamp: (n: number) => number): number {
  const n = Number.parseInt(raw ?? '', 10);
  return Number.isNaN(n) ? clamp(fallback) : clamp(n);
}

/**
 * 主题模式。三态而不是两态：「跟随系统」要表达的**不是一种颜色，而是
 * 「谁来决定」**，而这件事只有原生层能表达（Rust 侧拿到 "system" 会把窗口
 * 交还给系统，见 lib.rs 的 set_app_theme）。所以库里存模式，界面上用的才是
 * 解析出来的实际主题 —— 两态存库时「系统是深色」这个事实没地方待。
 */
export const THEME_MODES = ['system', 'dark', 'light'] as const;
export type ThemeMode = (typeof THEME_MODES)[number];

/**
 * 主题模式解析。缺键与手工改坏的值一律按「跟随系统」——与后端
 * `DEFAULT_SETTINGS` 里 theme 的默认值、以及 Rust 侧 `set_app_theme` 对未知值的
 * 归类（同样交给系统）三处一致。老库里存着的 "light"/"dark" 不受影响。
 */
export function parseThemeMode(raw: string | undefined): ThemeMode {
  return (THEME_MODES as readonly string[]).includes(raw ?? '')
    ? (raw as ThemeMode)
    : 'system';
}

/**
 * 老板键。空串和坏值都归为「未设置」。
 *
 * 与其它解析器不同，这里不能退回某个 fallback 值 —— 退回一个具体的组合键，
 * 等于替用户注册一个他没按过的全局热键，而这个键会被全系统抢走。
 * 判定规则（词表、裸字符键的限制）都在 utils/hotkey 里，与录制端共用一份。
 */
export function parseAccelerator(raw: string | undefined): string {
  return raw && isValidAccelerator(raw) ? raw : '';
}
