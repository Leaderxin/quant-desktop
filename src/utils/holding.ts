// src/utils/holding.ts — 持仓与浮动盈亏的纯计算与格式化
//
// 持仓存在自选池的 `cost_price` / `shares` 两个可空字段上（跨分组一致）。
// 浮动盈亏由「实时现价 vs 成本价」现算，不落库 —— 落库会与行情不同步。
// 缺任何一项都返回 null，由界面显示成 `--`，而不是算出一个误导性的 0。

import type { WatchItem } from '@/types';

export interface Holding {
  costPrice: number;
  shares: number;
}

export interface HoldingPnl extends Holding {
  /** 当前市值 = 现价 × 股数 */
  marketValue: number;
  /** 持仓成本 = 成本价 × 股数 */
  costValue: number;
  /** 浮动盈亏金额 = 市值 - 成本 */
  amount: number;
  /** 浮动盈亏比例（%）= (现价 - 成本价) / 成本价 × 100 */
  pct: number;
}

type HoldingFields = Pick<WatchItem, 'cost_price' | 'shares'>;

/** 从自选条目取出合法持仓；未设置或数据损坏（非正 / 非有限）返回 null。 */
export function holdingOf(item: HoldingFields): Holding | null {
  const { cost_price: costPrice, shares } = item;
  if (
    costPrice == null ||
    shares == null ||
    !Number.isFinite(costPrice) ||
    !Number.isFinite(shares) ||
    costPrice <= 0 ||
    shares <= 0
  ) {
    return null;
  }
  return { costPrice, shares };
}

/**
 * 计算浮动盈亏。没有持仓或现价无效（缺失 / 0 / NaN）时返回 null。
 */
export function computeHoldingPnl(
  item: HoldingFields,
  price: number | null | undefined,
): HoldingPnl | null {
  const holding = holdingOf(item);
  if (!holding) return null;
  if (price == null || !Number.isFinite(price) || price <= 0) return null;
  const marketValue = price * holding.shares;
  const costValue = holding.costPrice * holding.shares;
  return {
    ...holding,
    marketValue,
    costValue,
    amount: marketValue - costValue,
    pct: ((price - holding.costPrice) / holding.costPrice) * 100,
  };
}

/** 千分位分组（不依赖运行环境的 locale，结果确定）。 */
function groupDigits(intText: string): string {
  return intText.replace(/\B(?=(\d{3})+(?!\d))/g, ',');
}

/** 股数：整数千分位，如 `1,000`。 */
export function formatShares(shares: number): string {
  const n = Math.round(Math.abs(shares));
  return groupDigits(String(n));
}

/** 固定两位小数的绝对值，带千分位。 */
function fixed2(abs: number): string {
  const [int, frac] = abs.toFixed(2).split('.');
  return `${groupDigits(int)}.${frac}`;
}

/** 先四舍五入到两位再定符号：-0.004 显示成 `0.00` 而不是 `-0.00`。 */
function rounded2(v: number): number {
  return Math.round(v * 100) / 100;
}

/** 带符号金额：`+1,234.50` / `-98.77` / `0.00`。 */
export function formatSignedAmount(amount: number): string {
  const v = rounded2(amount);
  const sign = v > 0 ? '+' : v < 0 ? '-' : '';
  return `${sign}${fixed2(Math.abs(v))}`;
}

/** 带符号百分比：`+12.35%` / `-0.88%` / `0.00%`。 */
export function formatSignedPct(pct: number): string {
  const v = rounded2(pct);
  const sign = v > 0 ? '+' : v < 0 ? '-' : '';
  return `${sign}${Math.abs(v).toFixed(2)}%`;
}

/** 无符号金额（市值等）：千分位、两位小数。 */
export function formatMoney(value: number): string {
  return fixed2(Math.abs(rounded2(value)));
}

/**
 * 解析持仓设置弹框里的成本价输入。
 * 只认纯数字（可带小数），空串、负数、0、科学计数法等一律 null —— 界面据此就地报错。
 */
export function parseCostPriceInput(raw: string): number | null {
  const text = raw.trim();
  if (!/^\d+(\.\d+)?$/.test(text)) return null;
  const n = Number(text);
  return Number.isFinite(n) && n > 0 ? n : null;
}

/**
 * 解析股数输入：正整数，允许千分位逗号（中英文逗号都接受，方便粘贴）。
 */
export function parseSharesInput(raw: string): number | null {
  const text = raw.trim().replace(/[,，]/g, '');
  if (!/^\d+$/.test(text)) return null;
  const n = Number(text);
  return Number.isSafeInteger(n) && n > 0 ? n : null;
}
