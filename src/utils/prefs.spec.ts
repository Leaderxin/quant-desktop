// src/utils/prefs.spec.ts
//
// 设置值存在 SQLite 的字符串表里，可能被手工改坏、也可能来自旧版本。
// 这些解析函数的契约是「任何坏输入都退回一个可用值，绝不抛出」—— 一个坏键
// 不该让整个界面白屏，所以坏输入的路径必须逐个覆盖。
import { describe, it, expect } from 'vitest';
import {
  ALL_COLUMNS,
  COLUMN_WIDTH_TOTAL,
  COLUMN_WEIGHT_MAX,
  COLUMN_WEIGHT_MIN,
  DEFAULT_COLUMN_WIDTHS,
  REQUIRED_COLUMNS,
  SECTOR_TOP_N_PRESETS,
  TICKER_ITEMS_MAX,
  TICKER_ITEMS_PRESET_MAX,
  clampTickerItems,
  clampTopN,
  columnWidth,
  nearestTopNPreset,
  parseAccelerator,
  parseBool,
  parseColumns,
  parseCount,
  parseColumnWidths,
  parseDefaultSort,
  parseJsonArray,
  parseThemeMode,
  parseTickerChartEnabled,
  parseTickerChartStyle,
} from './prefs';

describe('parseJsonArray', () => {
  it('解析合法数组', () => {
    expect(parseJsonArray<string>('["a","b"]', [])).toEqual(['a', 'b']);
  });

  it('缺键、非法 JSON、类型不符都退回 fallback', () => {
    expect(parseJsonArray(undefined, ['x'])).toEqual(['x']);
    expect(parseJsonArray('', ['x'])).toEqual(['x']);
    expect(parseJsonArray('not json', ['x'])).toEqual(['x']);
    // JSON 合法但不是数组 —— 直接返回它会让调用方在后面对字符串做 .map 而崩
    expect(parseJsonArray('"just a string"', ['x'])).toEqual(['x']);
    expect(parseJsonArray('{"a":1}', ['x'])).toEqual(['x']);
  });
});

describe('parseColumns', () => {
  it('缺键时返回全部列（含必选列，顺序即 ALL_COLUMNS）', () => {
    expect(parseColumns(undefined)).toEqual(ALL_COLUMNS.map((c) => c.key));
  });

  it('过滤未知列并去重', () => {
    const parsed = parseColumns('["code","price","price","bogus","name","volume"]');
    expect(parsed).toEqual(['code', 'price', 'name', 'volume']);
    expect(parsed).not.toContain('bogus');
  });

  it('必选列被坏配置抹掉时补回队首，但不强制排在已有列之前', () => {
    // 只剩 price/volume 的坏配置：代码与名称是表格可读性下限，必须补回来
    expect(parseColumns('["price","volume"]')).toEqual(['code', 'name', 'price', 'volume']);
  });

  it('尊重用户把名称拖到代码之前的顺序', () => {
    // 与上一条的区别：两列都在，此时用户顺序是要尊重的，不该被"必选列排最前"打乱
    expect(parseColumns('["name","code","price"]')).toEqual(['name', 'code', 'price']);
  });

  it('全是未知列时退回全部列', () => {
    expect(parseColumns('["bogus","nope"]')).toEqual(ALL_COLUMNS.map((c) => c.key));
  });

  it('必选列是代码与名称', () => {
    expect(REQUIRED_COLUMNS).toEqual(['code', 'name']);
  });
});

describe('parseDefaultSort', () => {
  it('解析合法配置', () => {
    expect(parseDefaultSort('{"key":"change_pct","order":"ascend"}'))
      .toEqual({ key: 'change_pct', order: 'ascend' });
  });

  it('空串 / 非法 JSON / 未知列都表示「不排序」', () => {
    expect(parseDefaultSort(undefined)).toBeNull();
    expect(parseDefaultSort('')).toBeNull();
    expect(parseDefaultSort('{')).toBeNull();
    expect(parseDefaultSort('{"key":"bogus"}')).toBeNull();
    expect(parseDefaultSort('null')).toBeNull();
  });

  it('order 非法时退回降序，而不是原样透传给 naive-ui', () => {
    expect(parseDefaultSort('{"key":"price","order":"sideways"}'))
      .toEqual({ key: 'price', order: 'descend' });
  });
});

describe('clampTopN / clampTickerItems', () => {
  it('夹到各自区间', () => {
    expect(clampTopN(0)).toBe(1);
    expect(clampTopN(5)).toBe(5);
    expect(clampTopN(999)).toBe(50);
    expect(clampTickerItems(0)).toBe(1);
    expect(clampTickerItems(2)).toBe(2);
    expect(clampTickerItems(99)).toBe(10);
  });

  it('小数取整、NaN 退回下限', () => {
    expect(clampTopN(7.6)).toBe(8);
    expect(clampTopN(Number.NaN)).toBe(1);
    expect(clampTickerItems(Number.NaN)).toBe(1);
  });
});

describe('nearestTopNPreset', () => {
  it('归到最近的一档，距离相等时取较小的一档', () => {
    expect(nearestTopNPreset(5)).toBe(5);
    expect(nearestTopNPreset(10)).toBe(10);
    expect(nearestTopNPreset(8)).toBe(10);
    expect(nearestTopNPreset(7), '7 与 5/10 等距，取小').toBe(5);
    expect(nearestTopNPreset(1)).toBe(5);
    expect(nearestTopNPreset(50)).toBe(10);
    expect(nearestTopNPreset(0)).toBe(5);
  });

  it('结果一定落在预设里 —— 否则归一化会写出第三个值，分段控件照样一个都不高亮', () => {
    for (let n = 0; n <= 60; n++) {
      expect(SECTOR_TOP_N_PRESETS).toContain(nearestTopNPreset(n));
    }
  });
});

/**
 * 「自定义」档只有在预设上限**严格小于**夹取上限时才有意义 —— 两者相等的话，
 * 输入框能填的每个值都已经在分段控件里了，这一档就是死的。改任一常数都可能
 * 悄悄破坏这个关系，所以在测试里钉住。
 */
describe('自定义档的存在前提', () => {
  it('行情条：预设上限严格小于夹取上限', () => {
    expect(TICKER_ITEMS_PRESET_MAX).toBeLessThan(TICKER_ITEMS_MAX);
  });
});

describe('parseColumnWidths / columnWidth', () => {
  it('缺键、非法 JSON、非对象都退回空表（全部用默认宽度）', () => {
    expect(parseColumnWidths(undefined)).toEqual({});
    expect(parseColumnWidths('')).toEqual({});
    expect(parseColumnWidths('{')).toEqual({});
    expect(parseColumnWidths('null')).toEqual({});
    expect(parseColumnWidths('[]')).toEqual({});
    expect(parseColumnWidths('"wide"')).toEqual({});
    expect(parseColumnWidths('120')).toEqual({});
  });

  it('只保留已知列，忽略未知列与非数值', () => {
    const parsed = parseColumnWidths(
      '{"name":220,"price":"100","bogus":300,"volume":null,"change":true}',
    );
    expect(parsed).toEqual({ name: 220 });
  });

  it('权重夹到合法区间并取整 —— 手工改坏的库值不该把列撑到离谱', () => {
    const parsed = parseColumnWidths(
      `{"name":999999,"code":0,"price":-5,"volume":90.6,"change":${COLUMN_WEIGHT_MAX + 1}}`,
    );
    expect(parsed).toEqual({
      name: COLUMN_WEIGHT_MAX,
      code: COLUMN_WEIGHT_MIN,
      price: COLUMN_WEIGHT_MIN,
      volume: 91,
      change: COLUMN_WEIGHT_MAX,
    });
  });

  it('没有覆盖时用默认权重，有覆盖时用覆盖值', () => {
    expect(columnWidth('name', {})).toBe(DEFAULT_COLUMN_WIDTHS.name);
    expect(columnWidth('name', { name: 260 })).toBe(260);
    expect(columnWidth('code', { name: 260 })).toBe(DEFAULT_COLUMN_WIDTHS.code);
  });

  it('默认宽度表覆盖全部列（新增列必须同时给默认宽度），总权重等于各列之和', () => {
    expect(Object.keys(DEFAULT_COLUMN_WIDTHS).sort()).toEqual(
      ALL_COLUMNS.map((c) => c.key).sort(),
    );
    expect(COLUMN_WIDTH_TOTAL).toBe(
      Object.values(DEFAULT_COLUMN_WIDTHS).reduce((a, b) => a + b, 0),
    );
  });
});

describe('parseBool / parseCount', () => {
  it('parseBool 只认 "1"/"0"，其余退回 fallback', () => {
    expect(parseBool('1', false)).toBe(true);
    expect(parseBool('0', true)).toBe(false);
    expect(parseBool(undefined, true)).toBe(true);
    expect(parseBool('true', false)).toBe(false);
  });

  it('parseCount 解析失败时走 clamp 后的 fallback', () => {
    expect(parseCount('10', 5, clampTopN)).toBe(10);
    expect(parseCount(undefined, 5, clampTopN)).toBe(5);
    expect(parseCount('abc', 5, clampTopN)).toBe(5);
    expect(parseCount('999', 5, clampTopN)).toBe(50);
  });
});

describe('parseThemeMode', () => {
  it('三个合法值原样返回', () => {
    expect(parseThemeMode('system')).toBe('system');
    expect(parseThemeMode('dark')).toBe('dark');
    expect(parseThemeMode('light')).toBe('light');
  });

  /**
   * 缺键与坏值都归「跟随系统」，而不是某个具体主题：这条与后端
   * `DEFAULT_SETTINGS` 的默认值、以及 Rust 侧 `set_app_theme` 对未知值的处理是
   * 同一个归类。三处要是分家，症状是「库里是跟随系统、界面上按亮色渲染」。
   */
  it('缺键与坏值退回「跟随系统」', () => {
    expect(parseThemeMode(undefined)).toBe('system');
    expect(parseThemeMode('')).toBe('system');
    expect(parseThemeMode('Dark')).toBe('system');
    expect(parseThemeMode('auto')).toBe('system');
  });
});

describe('parseTickerChartEnabled', () => {
  it('只有 off 是关', () => {
    expect(parseTickerChartEnabled('off')).toBe(false);
    expect(parseTickerChartEnabled('on')).toBe(true);
  });

  /**
   * 首装默认关：缺键、空串与坏值都按关处理。旧版的 price / limit / both 已经
   * 不在 UI 里，但老库里可能存着：一律按开处理，用户下次拨开关时会被改写成 on。
   */
  it('旧版 price/limit/both 按开处理，缺键与坏值默认关', () => {
    expect(parseTickerChartEnabled('price')).toBe(true);
    expect(parseTickerChartEnabled('limit')).toBe(true);
    expect(parseTickerChartEnabled('both')).toBe(true);
    expect(parseTickerChartEnabled(undefined)).toBe(false);
    expect(parseTickerChartEnabled('')).toBe(false);
    expect(parseTickerChartEnabled('bogus')).toBe(false);
  });
});

describe('parseTickerChartStyle', () => {
  it('两个合法值原样返回', () => {
    expect(parseTickerChartStyle('axis')).toBe('axis');
    expect(parseTickerChartStyle('plain')).toBe('plain');
  });

  /**
   * 缺键退回带刻度 —— 与 Rust 侧 `DEFAULT_SETTINGS` 的默认值一致。
   * 这个键比 `ticker_chart_mode` 更晚出现，1.7.x 及更早的库里根本没有它，
   * 两边默认值不一致的症状是「设置页显示带刻度、实际画的是纯曲线」。
   */
  it('缺键与坏值退回带刻度', () => {
    expect(parseTickerChartStyle(undefined)).toBe('axis');
    expect(parseTickerChartStyle('')).toBe('axis');
    expect(parseTickerChartStyle('bogus')).toBe('axis');
  });
});

describe('parseAccelerator', () => {
  it('认得的值原样返回', () => {
    expect(parseAccelerator('Ctrl+Shift+KeyH')).toBe('Ctrl+Shift+KeyH');
    expect(parseAccelerator('F9')).toBe('F9');
  });

  /**
   * 这里与其它解析器不同：不能退回某个 fallback 值。退回一个具体的组合键等于
   * 替用户注册一个他没按过的全局热键，而全局热键会把那个键从整个系统抢走。
   */
  it('空值与坏值都归为「未设置」，而不是退回某个默认键', () => {
    expect(parseAccelerator(undefined)).toBe('');
    expect(parseAccelerator('')).toBe('');
    expect(parseAccelerator('Ctrl+')).toBe('');
    expect(parseAccelerator('KeyH')).toBe('');
    // 大写字母的输入路径，与录制端同一条规矩
    expect(parseAccelerator('Shift+KeyH')).toBe('');
    expect(parseAccelerator('Ctrl+Nonsense')).toBe('');
  });
});
