/**
 * K 线时间字符串 → klinecharts 用的毫秒时间戳。
 *
 * 数据源给的是交易所本地日历/钟点（`YYYY-MM-DD` 或 `YYYY-MM-DD HH:mm`），
 * 而 klinecharts 用浏览器本地时区格式化显示。直接 `new Date("YYYY-MM-DD")`
 * 会按 UTC 零点解析：UTC 以西的用户整张图的日期都会前移一天。这里拆开按
 * 本机时区构造，让图上显示的日期/钟点与数据源字符串一致（与分时图
 * `minuteBars.stamp` 同一口径）。
 *
 * 无法解析时返回 0（保持调用方原来的兜底行为）。
 */
export function parseKlineTimestamp(raw: string): number {
  const match = /^(\d{4})-(\d{1,2})-(\d{1,2})(?:[ T](\d{1,2}):(\d{2})(?::(\d{2}))?)?$/.exec(
    raw.trim(),
  );
  if (!match) return 0;
  const [, year, month, day, hour = '0', minute = '0', second = '0'] = match;
  const date = new Date(
    Number(year),
    Number(month) - 1,
    Number(day),
    Number(hour),
    Number(minute),
    Number(second),
  );
  const ts = date.getTime();
  return Number.isNaN(ts) ? 0 : ts;
}
