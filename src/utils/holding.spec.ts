// src/utils/holding.spec.ts
//
// 持仓与浮动盈亏的纯计算/格式化。数据来自库里可能为 null 的两个字段与实时行情，
// 任何一项缺失都不能算出误导性的 0，而要显示成「无」。
import { describe, it, expect } from 'vitest';
import {
  holdingOf,
  computeHoldingPnl,
  formatShares,
  formatSignedAmount,
  formatSignedPct,
  formatMoney,
  parseCostPriceInput,
  parseSharesInput,
} from './holding';

function row(cost_price: number | null, shares: number | null) {
  return { cost_price, shares };
}

describe('holdingOf', () => {
  it('成本价与股数都合法时返回持仓', () => {
    expect(holdingOf(row(12.34, 1000))).toEqual({ costPrice: 12.34, shares: 1000 });
  });

  it('任一缺失、非正或非有限数都视为未设置持仓', () => {
    expect(holdingOf(row(null, 100))).toBeNull();
    expect(holdingOf(row(10, null))).toBeNull();
    expect(holdingOf(row(null, null))).toBeNull();
    expect(holdingOf(row(0, 100))).toBeNull();
    expect(holdingOf(row(10, 0))).toBeNull();
    expect(holdingOf(row(-1, 100))).toBeNull();
    expect(holdingOf(row(10, -100))).toBeNull();
    expect(holdingOf(row(Number.NaN, 100))).toBeNull();
    expect(holdingOf(row(10, Number.POSITIVE_INFINITY))).toBeNull();
  });
});

describe('computeHoldingPnl', () => {
  it('盈利：金额与比例都为正', () => {
    const pnl = computeHoldingPnl(row(10, 100), 12);
    expect(pnl).not.toBeNull();
    expect(pnl!.marketValue).toBeCloseTo(1200);
    expect(pnl!.costValue).toBeCloseTo(1000);
    expect(pnl!.amount).toBeCloseTo(200);
    expect(pnl!.pct).toBeCloseTo(20);
  });

  it('亏损：金额与比例都为负', () => {
    const pnl = computeHoldingPnl(row(10, 100), 8.5);
    expect(pnl!.amount).toBeCloseTo(-150);
    expect(pnl!.pct).toBeCloseTo(-15);
  });

  it('现价与成本相同：盈亏为 0', () => {
    const pnl = computeHoldingPnl(row(10, 100), 10);
    expect(pnl!.amount).toBe(0);
    expect(pnl!.pct).toBe(0);
  });

  it('没有持仓或没有有效现价时返回 null（界面显示 -- 而不是 0）', () => {
    expect(computeHoldingPnl(row(null, null), 10)).toBeNull();
    expect(computeHoldingPnl(row(10, 100), null)).toBeNull();
    expect(computeHoldingPnl(row(10, 100), undefined)).toBeNull();
    expect(computeHoldingPnl(row(10, 100), 0)).toBeNull();
    expect(computeHoldingPnl(row(10, 100), Number.NaN)).toBeNull();
  });
});

describe('formatShares', () => {
  it('整数千分位分组', () => {
    expect(formatShares(100)).toBe('100');
    expect(formatShares(1000)).toBe('1,000');
    expect(formatShares(1234567)).toBe('1,234,567');
  });
});

describe('formatSignedAmount', () => {
  it('带符号、千分位、固定两位小数', () => {
    expect(formatSignedAmount(1234.5)).toBe('+1,234.50');
    expect(formatSignedAmount(-98.766)).toBe('-98.77');
    expect(formatSignedAmount(0)).toBe('0.00');
    expect(formatSignedAmount(1234567.891)).toBe('+1,234,567.89');
  });

  it('四舍五入到 0 时不带符号', () => {
    expect(formatSignedAmount(0.004)).toBe('0.00');
    expect(formatSignedAmount(-0.004)).toBe('0.00');
  });
});

describe('formatSignedPct', () => {
  it('带符号、两位小数、百分号', () => {
    expect(formatSignedPct(12.346)).toBe('+12.35%');
    expect(formatSignedPct(-0.876)).toBe('-0.88%');
    expect(formatSignedPct(0)).toBe('0.00%');
  });

  it('四舍五入到 0 时不带符号', () => {
    expect(formatSignedPct(0.001)).toBe('0.00%');
    expect(formatSignedPct(-0.001)).toBe('0.00%');
  });
});

describe('formatMoney', () => {
  it('无符号、千分位、两位小数', () => {
    expect(formatMoney(1234.5)).toBe('1,234.50');
    expect(formatMoney(0)).toBe('0.00');
  });
});

describe('parseCostPriceInput', () => {
  it('接受正整数与小数', () => {
    expect(parseCostPriceInput('12.34')).toBe(12.34);
    expect(parseCostPriceInput(' 10 ')).toBe(10);
    expect(parseCostPriceInput('0.5')).toBe(0.5);
    expect(parseCostPriceInput('1520.500')).toBe(1520.5);
  });

  it('空、非数字、零与负数都返回 null', () => {
    expect(parseCostPriceInput('')).toBeNull();
    expect(parseCostPriceInput('   ')).toBeNull();
    expect(parseCostPriceInput('0')).toBeNull();
    expect(parseCostPriceInput('0.00')).toBeNull();
    expect(parseCostPriceInput('-5')).toBeNull();
    expect(parseCostPriceInput('abc')).toBeNull();
    expect(parseCostPriceInput('1e3')).toBeNull();
    expect(parseCostPriceInput('12.3.4')).toBeNull();
    expect(parseCostPriceInput('.5')).toBeNull();
  });
});

describe('parseSharesInput', () => {
  it('接受正整数，允许千分位逗号', () => {
    expect(parseSharesInput('100')).toBe(100);
    expect(parseSharesInput(' 1,000 ')).toBe(1000);
    expect(parseSharesInput('1，200')).toBe(1200);
  });

  it('空、零、小数、负数与非数字都返回 null', () => {
    expect(parseSharesInput('')).toBeNull();
    expect(parseSharesInput('0')).toBeNull();
    expect(parseSharesInput('-100')).toBeNull();
    expect(parseSharesInput('1.5')).toBeNull();
    expect(parseSharesInput('abc')).toBeNull();
    expect(parseSharesInput(',')).toBeNull();
  });
});
