// src/utils/columnWidths.ts — 自选表列宽的纯算术
//
// 表格始终占满容器宽度：各列宽度之和恒等于容器宽度，拖拽一列时其它列按原比例
// 分担剩余宽度（而不是只改被拖的那一列、让浏览器去摊多余空间 —— 后者是
// naive-ui 原生拖拽在 table-layout: fixed + width: 100% 下的跳宽根源）。

/**
 * 把一组权重按比例缩放到总宽 `total`，保持各列之间的比例。
 * 总宽或权重之和非正时原样返回副本（调用方此时还没有容器宽度）。
 */
export function normalizeColumnWidths(widths: number[], total: number): number[] {
  const sum = widths.reduce((a, b) => a + b, 0);
  if (sum <= 0 || total <= 0) return widths.slice();
  const scale = total / sum;
  return widths.map((w) => w * scale);
}

/**
 * 拖动第 `index` 列 `dx` 像素后的新宽度数组。
 *
 * - 被拖列跟随鼠标 1:1，夹在 [minWidth, total - (n-1)*minWidth]；
 * - 其它列按**开始拖拽前**的比例分担总宽减掉被拖列后的剩余空间；
 * - 其它列触底时钉在 minWidth，剩下的列继续按比例分担（水填），
 *   所以只要总宽允许，任何一列都不会低于 minWidth；
 * - 总宽不足以让每列都达到 minWidth 时不做分配，原样返回。
 *
 * 返回的新数组总和恒等于原数组总和（非法入参除外）。
 */
export function resizeColumnWidths(
  widths: number[],
  index: number,
  dx: number,
  minWidth: number,
): number[] {
  const n = widths.length;
  if (n < 2 || index < 0 || index >= n) return widths.slice();

  const total = widths.reduce((a, b) => a + b, 0);
  if (total <= n * minWidth) return widths.slice();

  const maxDragged = total - (n - 1) * minWidth;
  const dragged = Math.min(Math.max(widths[index] + dx, minWidth), maxDragged);
  const result = widths.slice();
  result[index] = dragged;

  // 其它列按原宽比例分剩余空间，低于下限的钉住后重算。
  let pool = total - dragged;
  let flexible = widths.map((_, i) => i).filter((i) => i !== index);
  while (flexible.length > 0) {
    const flexTotal = flexible.reduce((s, i) => s + widths[i], 0);
    if (flexTotal <= 0) {
      const share = pool / flexible.length;
      for (const i of flexible) result[i] = share;
      break;
    }
    const scale = pool / flexTotal;
    const tooSmall = flexible.filter((i) => widths[i] * scale < minWidth);
    if (tooSmall.length === 0) {
      for (const i of flexible) result[i] = widths[i] * scale;
      break;
    }
    for (const i of tooSmall) {
      result[i] = minWidth;
      pool -= minWidth;
    }
    flexible = flexible.filter((i) => !tooSmall.includes(i));
  }
  return result;
}
