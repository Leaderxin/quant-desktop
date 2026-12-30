import { describe, expect, it } from 'vitest';
import { parseKlineTimestamp } from './klineTime';

describe('parseKlineTimestamp', () => {
  it('把日期按本机时区零点解析，不随 UTC 偏移前移一天', () => {
    const ts = parseKlineTimestamp('2026-12-30');
    const d = new Date(ts);
    expect(d.getFullYear()).toBe(2026);
    expect(d.getMonth()).toBe(11);
    expect(d.getDate()).toBe(30);
    expect(d.getHours()).toBe(0);
  });

  it('解析日/分钟 K 的钟点并保留本地墙上时间', () => {
    const d = new Date(parseKlineTimestamp('2026-12-30 09:35'));
    expect(d.getFullYear()).toBe(2026);
    expect(d.getMonth()).toBe(11);
    expect(d.getDate()).toBe(30);
    expect(d.getHours()).toBe(9);
    expect(d.getMinutes()).toBe(35);

    const withSeconds = new Date(parseKlineTimestamp('2026-12-30 09:35:12'));
    expect(withSeconds.getSeconds()).toBe(12);
  });

  it('不同日期按顺序递增且无解析失败', () => {
    expect(parseKlineTimestamp('2026-12-29')).toBeLessThan(
      parseKlineTimestamp('2026-12-30'),
    );
    expect(parseKlineTimestamp('2026-12-30 09:30')).toBeLessThan(
      parseKlineTimestamp('2026-12-30 09:31'),
    );
  });

  it('无法解析的字符串回退为 0', () => {
    expect(parseKlineTimestamp('')).toBe(0);
    expect(parseKlineTimestamp('20261230')).toBe(0);
    expect(parseKlineTimestamp('not-a-date')).toBe(0);
  });
});
