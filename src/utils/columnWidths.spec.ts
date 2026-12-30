// src/utils/columnWidths.spec.ts
//
// 自选表列宽的纯算术：渲染前的等比归一，以及拖拽一列时其它列的按比例联动。
// 不变量只有一个：无论怎么拖，各列宽度之和始终等于容器宽度（表格占满），
// 且任何一列都不低于拖拽下限。
import { describe, it, expect } from 'vitest';
import { normalizeColumnWidths, resizeColumnWidths } from './columnWidths';

describe('normalizeColumnWidths', () => {
  it('按比例缩放到总宽，保持各列比例', () => {
    expect(normalizeColumnWidths([100, 300], 800)).toEqual([200, 600]);
    expect(normalizeColumnWidths([76, 190, 100], 366)).toEqual([76, 190, 100]);
  });

  it('不改动入参', () => {
    const input = [100, 300];
    normalizeColumnWidths(input, 800);
    expect(input).toEqual([100, 300]);
  });

  it('总宽或权重之和非法时原样返回副本', () => {
    expect(normalizeColumnWidths([100, 300], 0)).toEqual([100, 300]);
    expect(normalizeColumnWidths([100, 300], -1)).toEqual([100, 300]);
    expect(normalizeColumnWidths([0, 0], 500)).toEqual([0, 0]);
    expect(normalizeColumnWidths([], 500)).toEqual([]);
  });
});

describe('resizeColumnWidths', () => {
  const MIN = 40;

  it('拖宽一列：被拖列跟随鼠标，其它列按原比例缩减，总宽不变', () => {
    const result = resizeColumnWidths([100, 200, 300], 0, 50, MIN);
    expect(result).toEqual([150, 180, 270]);
    expect(sum(result)).toBe(600);
  });

  it('拖窄一列：其它列按原比例扩展，总宽不变', () => {
    const result = resizeColumnWidths([100, 200, 300], 0, -50, MIN);
    expect(result[0]).toBe(50);
    expect(result[1]).toBeCloseTo(220);
    expect(result[2]).toBeCloseTo(330);
    expect(sum(result)).toBeCloseTo(600);
  });

  it('被拖列被夹在下限，拖过头也不低于 MIN', () => {
    const result = resizeColumnWidths([100, 200, 300], 0, -500, MIN);
    expect(result[0]).toBe(40);
    expect(sum(result)).toBe(600);
  });

  it('被拖列最多顶到「其它列都恰好在下限」', () => {
    const result = resizeColumnWidths([100, 200, 300], 0, 5000, MIN);
    expect(result).toEqual([520, 40, 40]);
    expect(sum(result)).toBe(600);
  });

  it('其它列不会被按比例压到下限以下：触底列钉在 MIN，其余继续按比例分担', () => {
    // 拖宽第 0 列后剩余 140：按原比例 40 列会变成 23.3 < 40，应先钉死在 40
    const result = resizeColumnWidths([300, 40, 200], 0, 100, MIN);
    expect(result).toEqual([400, 40, 100]);
    expect(sum(result)).toBe(540);
  });

  it('最小值同时作用于多个其它列时仍然守住下限', () => {
    // 剩余 300 给另外 4 列；原比例下最小的几列会低于 40，逐轮钉住后总和仍守恒
    const result = resizeColumnWidths([200, 30, 30, 100, 300], 0, 100, MIN);
    expect(sum(result)).toBe(660);
    expect(result[0]).toBe(300);
    expect(result.slice(1).every((w) => w >= MIN - 1e-9)).toBe(true);
  });

  it('总宽度不足以让每列都达到下限时原样返回（不做无意义的分配）', () => {
    expect(resizeColumnWidths([20, 20, 20], 0, 10, MIN)).toEqual([20, 20, 20]);
  });

  it('下标越界或只有一列时原样返回副本', () => {
    expect(resizeColumnWidths([100, 200], 5, 10, MIN)).toEqual([100, 200]);
    expect(resizeColumnWidths([100, 200], -1, 10, MIN)).toEqual([100, 200]);
    expect(resizeColumnWidths([100], 0, 10, MIN)).toEqual([100]);
  });

  it('拖动零位移不改宽度', () => {
    expect(resizeColumnWidths([100, 200, 300], 1, 0, MIN)).toEqual([100, 200, 300]);
  });
});

function sum(xs: number[]) {
  return xs.reduce((a, b) => a + b, 0);
}
