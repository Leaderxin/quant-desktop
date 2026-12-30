<script setup lang="ts">
import { computed, defineAsyncComponent, defineComponent, h, inject, onBeforeUnmount, onMounted, ref, watch } from 'vue';
import { NButton, NDataTable, NDropdown, useMessage } from 'naive-ui';
import type { DataTableColumns, DropdownOption } from 'naive-ui';
import { useWatchlistStore } from '@/stores/watchlist';
import { useQuoteStore } from '@/stores/quote';
import { useMarketStore } from '@/stores/market';
import { useSettingsStore } from '@/stores/settings';
import type { WatchItem } from '@/types';
import { Inbox, Plus, Upload } from '@lucide/vue';
import { formatPrice, formatVolume, formatCode, cnCategory, getQuotePrecision } from '@/utils/format';
import {
  computeHoldingPnl,
  formatShares,
  formatSignedAmount,
  formatSignedPct,
  holdingOf,
} from '@/utils/holding';
import {
  ALL_COLUMNS,
  COLUMN_MIN_WIDTH_PX,
  COLUMN_WEIGHT_MAX,
  COLUMN_WEIGHT_MIN,
  COLUMN_WIDTH_TOTAL,
  columnLabel,
  columnWidth,
  type ColumnKey,
  type ColumnWidths,
} from '@/utils/prefs';
import { normalizeColumnWidths, resizeColumnWidths } from '@/utils/columnWidths';
import { updateUiDiag } from '@/utils/uiDiag';
import AddStockDialog from './AddStockDialog.vue';
import ImportWatchlistDialog from './ImportWatchlistDialog.vue';
import DeleteStockDialog from './DeleteStockDialog.vue';
import HoldingDialog from './HoldingDialog.vue';
import GroupTabs from './GroupTabs.vue';
import MarketTag from './MarketTag.vue';
import DetailLoading from '@/components/detail/DetailLoading.vue';
import { prefetchWhenIdle } from '@/utils/prefetch';
import { CLEAR_INDEX_DETAIL_KEY } from '@/utils/keys';

/**
 * 详情面板懒加载：它（经 KLineChart）把 klinecharts 整包带进来，约 235KB，
 * 只在点开某一行时才用得上。空闲时预取，避免首次点击等 chunk。
 */
const loadStockDetail = () => import('@/components/detail/StockDetail.vue');

const StockDetail = defineAsyncComponent({
  loader: loadStockDetail,
  loadingComponent: defineComponent({
    render: () => h(DetailLoading, { variant: 'stock' }),
  }),
  delay: 120,
});

const watchlist = useWatchlistStore();
const quoteStore = useQuoteStore();
const market = useMarketStore();
const settings = useSettingsStore();
const message = useMessage();
const showAddDialog = ref(false);
const showImportDialog = ref(false);

const indexDetailCoord = inject<{
  clearIndexDetail: () => void;
  registerClearStockFn?: (fn: () => void) => void;
} | undefined>(CLEAR_INDEX_DETAIL_KEY);

onMounted(() => {
  indexDetailCoord?.registerClearStockFn?.(() => {
    selectedRow.value = null;
  });
  prefetchWhenIdle(loadStockDetail);
});

const selectedRow = ref<WatchItem | null>(null);
watch(selectedRow, (row) => updateUiDiag({ stockDetail: row?.code ?? '' }, 'stock-detail'));

// ── 列宽 ──
// 列表始终占满容器宽度：各列按默认/用户权重等比归一到容器宽度（总和恰好等于
// 容器宽度，不再让浏览器去摊剩余空间）。拖拽改的是「被拖列跟随鼠标、其它列按
// 比例联动」——naive-ui 原生拖拽只会改被拖的那一列，做不到按比例联动。

const tableWrapRef = ref<HTMLElement | null>(null);
const containerWidth = ref(0);
let tableResizeObserver: ResizeObserver | null = null;

// 表格容器（v-else 分支）可能在空状态之后才出现，用 watch 而非 onMounted 观察它。
watch(tableWrapRef, (el) => {
  tableResizeObserver?.disconnect();
  tableResizeObserver = null;
  if (!el) return;
  containerWidth.value = el.clientWidth;
  if (typeof ResizeObserver !== 'undefined') {
    tableResizeObserver = new ResizeObserver((entries) => {
      const w = entries[0]?.contentRect.width ?? el.clientWidth;
      if (w > 0) containerWidth.value = w;
    });
    tableResizeObserver.observe(el);
  }
});

/** 当前可见列按权重归一化到容器宽度后的像素宽度。 */
const renderedWidths = computed<number[]>(() => {
  const base = settings.watchlistColumns.map((key) =>
    columnWidth(key, settings.watchlistColumnWidths));
  const total = base.reduce((a, b) => a + b, 0);
  const w = containerWidth.value;
  if (w > 0 && total > 0) return normalizeColumnWidths(base, w);
  return base;
});

/** 拖拽过程中的实时宽度（px）；null 表示未在拖拽，用 renderedWidths。 */
const dragWidths = ref<number[] | null>(null);
const resizingKey = ref<ColumnKey | null>(null);
const currentWidths = computed<number[]>(() => dragWidths.value ?? renderedWidths.value);

let dragState: { index: number; startX: number; startWidths: number[] } | null = null;

function clampWeight(w: number): number {
  if (!Number.isFinite(w)) return COLUMN_WEIGHT_MIN;
  return Math.min(Math.max(Math.round(w), COLUMN_WEIGHT_MIN), COLUMN_WEIGHT_MAX);
}

/**
 * 把拖拽后的像素宽度换算回相对权重落库。
 *
 * 可见列归一到「默认总权重 - 隐藏列权重之和」，隐藏列保持原有权重 ——
 * 这样以后重新显示某个隐藏列时，它与当前列的比例仍然和隐藏前一致。
 */
async function saveColumnWidths(pxWidths: number[]) {
  const visibleKeys = settings.watchlistColumns;
  const visibleSet = new Set<ColumnKey>(visibleKeys);
  const hiddenSum = ALL_COLUMNS
    .filter((c) => !visibleSet.has(c.key))
    .reduce((s, c) => s + columnWidth(c.key, settings.watchlistColumnWidths), 0);
  const visibleTotal = Math.max(
    visibleKeys.length * COLUMN_WEIGHT_MIN,
    COLUMN_WIDTH_TOTAL - hiddenSum,
  );
  const pxSum = pxWidths.reduce((a, b) => a + b, 0);
  if (pxSum <= 0) return;
  const next: ColumnWidths = { ...settings.watchlistColumnWidths };
  visibleKeys.forEach((key, i) => {
    next[key] = clampWeight(((pxWidths[i] ?? 0) * visibleTotal) / pxSum);
  });
  await settings.setWatchlistColumnWidths(next);
}

// 拖拽结束时浏览器会紧跟着派发一次 click；若松手位置落在表头单元格而不是手柄
// （拖到最小宽度后光标移出手柄时就会这样），这个 click 会被 naive-ui 当成点列头
// 触发排序。松手后在捕获阶段挂监听吞掉紧随其后的那一次 click；没有 click 的情况
// 由定时器兜底解除。必须挂在 mouseup 而不是 mousedown —— mousedown 时挂 0ms 定时器
// 在拖动开始前就把监听撤掉了。
let swallowClick = false;
function onSwallowClick(e: MouseEvent) {
  if (!swallowClick) return;
  swallowClick = false;
  e.preventDefault();
  e.stopPropagation();
  window.removeEventListener('click', onSwallowClick, true);
}
function armClickSwallow() {
  swallowClick = true;
  window.addEventListener('click', onSwallowClick, true);
  setTimeout(() => {
    if (swallowClick) {
      swallowClick = false;
      window.removeEventListener('click', onSwallowClick, true);
    }
  }, 0);
}

function startResize(e: MouseEvent, key: ColumnKey) {
  if (e.button !== 0) return;
  const index = settings.watchlistColumns.indexOf(key);
  if (index < 0) return;
  e.preventDefault();
  e.stopPropagation();
  const startWidths = renderedWidths.value.slice();
  dragState = { index, startX: e.clientX, startWidths };
  dragWidths.value = startWidths;
  resizingKey.value = key;
  window.addEventListener('mousemove', onResizeMove);
  window.addEventListener('mouseup', onResizeUp);
}

function onResizeMove(e: MouseEvent) {
  if (!dragState) return;
  dragWidths.value = resizeColumnWidths(
    dragState.startWidths,
    dragState.index,
    e.clientX - dragState.startX,
    COLUMN_MIN_WIDTH_PX,
  );
}

async function onResizeUp() {
  window.removeEventListener('mousemove', onResizeMove);
  window.removeEventListener('mouseup', onResizeUp);
  armClickSwallow();
  const state = dragState;
  const finalWidths = dragWidths.value;
  dragState = null;
  resizingKey.value = null;
  if (!state || !finalWidths) {
    dragWidths.value = null;
    return;
  }
  const moved = finalWidths.some((w, i) => Math.abs(w - (state.startWidths[i] ?? 0)) >= 0.5);
  if (moved) {
    // 等设置落库、渲染切到新权重后再撤掉拖拽状态，避免松手瞬间闪回旧宽度
    await saveColumnWidths(finalWidths);
  }
  dragWidths.value = null;
}

// ── 列定义 ──
// 表格列按设置里的 key 顺序动态拼装。列宽来自 currentWidths（默认权重归一化到
// 容器宽度，或拖拽中的实时像素宽度）。

/** 涨跌色列。统一走 .pct-col 的 up/down 类，配色方案切换时无需改这里。 */
function coloredPct(row: WatchItem, text: string) {
  const q = quoteStore.getQuote(row.code, row.market);
  if (!q) return '--';
  return h('span', { class: `pct-col ${q.change_pct >= 0 ? 'up' : 'down'}` }, text);
}

/** 可排序的数值列。排除 code/name —— 它们是字符串，做减法没有意义。 */
type NumericColumnKey = 'price' | 'change_pct' | 'change' | 'volume' | 'turnover' | 'turnover_rate';

function sorterOf(key: NumericColumnKey) {
  return (a: WatchItem, b: WatchItem) => {
    const qa = quoteStore.getQuote(a.code, a.market);
    const qb = quoteStore.getQuote(b.code, b.market);
    return (qa?.[key] ?? 0) - (qb?.[key] ?? 0);
  };
}

/** 持仓列的排序依据：持仓市值（股数 × 现价）；无持仓/无行情记 0。 */
function holdingMarketValue(row: WatchItem): number {
  const h = holdingOf(row);
  if (!h) return 0;
  const q = quoteStore.getQuote(row.code, row.market);
  return q ? h.shares * q.price : 0;
}

/** 浮动盈亏列的排序依据：盈亏金额；无持仓/无行情记 0。 */
function pnlAmountOf(row: WatchItem): number {
  const q = quoteStore.getQuote(row.code, row.market);
  return computeHoldingPnl(row, q?.price)?.amount ?? 0;
}

/**
 * 持仓单元格：单行 `7.444(400股)` —— 成本价 + 括号里的股数。
 * 成本价精度沿用报价规则（ETF/LOF 固定 3 位）。
 */
function renderHolding(row: WatchItem) {
  const holding = holdingOf(row);
  if (!holding) return h('span', { class: 'cell-empty' }, '--');
  return h('span', { class: 'holding-text' }, [
    h(
      'span',
      formatPrice(holding.costPrice, '--', getQuotePrecision(row.code, holding.costPrice)),
    ),
    h('span', { class: 'holding-shares' }, `(${formatShares(holding.shares)}股)`),
  ]);
}

/** 浮动盈亏单元格：单行 `-1.07%(-32.00)` —— 盈亏比例 + 括号里的盈亏金额，整体涨跌色。 */
function renderPnl(row: WatchItem) {
  const q = quoteStore.getQuote(row.code, row.market);
  const pnl = computeHoldingPnl(row, q?.price);
  if (!pnl) return h('span', { class: 'cell-empty' }, '--');
  const cls = pnl.amount > 0 ? 'up' : pnl.amount < 0 ? 'down' : '';
  return h(
    'span',
    { class: `pct-col pnl-text ${cls}` },
    `${formatSignedPct(pnl.pct)}(${formatSignedAmount(pnl.amount)})`,
  );
}

function buildColumn(key: ColumnKey, width: number): DataTableColumns<WatchItem>[number] {
  const titleText = columnLabel(key);
  // 标题渲染成「文字 + 列宽拖拽手柄」。手柄带 data-data-table-resizable：
  // naive-ui 的列头点击处理会跳过带该属性的元素（见 seemly happensIn），
  // 否则点手柄松手后冒泡的 click 会被当成点列头排序。
  const title = () => [
    h('span', { class: 'col-title' }, titleText),
    h('span', {
      class: ['col-resize-handle', resizingKey.value === key && 'col-resize-handle--active'],
      'data-data-table-resizable': '',
      onMousedown: (e: MouseEvent) => startResize(e, key),
    }),
  ];

  switch (key) {
    case 'code':
      return {
        title, key, width,
        render: (row) => h('span', { class: 'code-text' }, formatCode(row.code)),
      };
    case 'name':
      return {
        title, key, width,
        render: (row) => h('div', { class: 'name-cell' }, [
          h(MarketTag, { code: row.code, category: cnCategory(row.code) }),
          h('span', { class: 'name-text' }, row.name),
        ]),
      };
    case 'price':
      return {
        title, key, width, sorter: sorterOf('price'),
        render: (row) => {
          const q = quoteStore.getQuote(row.code, row.market);
          if (!q) return '--';
          return coloredPct(row, formatPrice(q.price, '--', getQuotePrecision(row.code, q.price)));
        },
      };
    case 'change_pct':
      return {
        title, key, width, sorter: sorterOf('change_pct'),
        render: (row) => {
          const q = quoteStore.getQuote(row.code, row.market);
          if (!q) return '--';
          return coloredPct(row, `${q.change_pct >= 0 ? '+' : ''}${q.change_pct.toFixed(2)}%`);
        },
      };
    case 'change':
      return {
        title, key, width, sorter: sorterOf('change'),
        render: (row) => {
          const q = quoteStore.getQuote(row.code, row.market);
          if (!q) return '--';
          // ETF/LOF 固定 3 位：涨跌额与价格同精度，整分变化也显示 +0.010 而不是 +0.01
          return coloredPct(row, `${q.change >= 0 ? '+' : ''}${formatPrice(q.change, '--', getQuotePrecision(row.code, q.change))}`);
        },
      };
    case 'volume':
      return {
        title, key, width, sorter: sorterOf('volume'),
        render: (row) => {
          const q = quoteStore.getQuote(row.code, row.market);
          if (!q || q.volume == null) return '--';
          return h('span', formatVolume(q.volume));
        },
      };
    case 'turnover':
      return {
        title, key, width, sorter: sorterOf('turnover'),
        render: (row) => {
          const q = quoteStore.getQuote(row.code, row.market);
          if (!q || q.turnover == null) return '--';
          const wan = q.turnover / 10000;
          if (wan >= 10000) return h('span', `${(wan / 10000).toFixed(2)}亿`);
          if (wan > 0) return h('span', `${wan.toFixed(2)}万`);
          return h('span', '0');
        },
      };
    case 'turnover_rate':
      return {
        title, key, width, sorter: sorterOf('turnover_rate'),
        render: (row) => {
          const q = quoteStore.getQuote(row.code, row.market);
          if (!q || q.turnover_rate == null) return '--';
          return h('span', `${q.turnover_rate.toFixed(2)}%`);
        },
      };
    case 'holding':
      return {
        title, key, width,
        sorter: (a, b) => holdingMarketValue(a) - holdingMarketValue(b),
        render: renderHolding,
      };
    case 'pnl':
      return {
        title, key, width,
        sorter: (a, b) => pnlAmountOf(a) - pnlAmountOf(b),
        render: renderPnl,
      };
  }
}

/**
 * 列配置 + 默认排序一起决定表格形态。
 *
 * `defaultSortOrder` 是 naive-ui 的**非受控**初值：只在表格挂载时生效一次。
 * 这正好符合「默认排序」的语义（点列头临时改排，不该被设置覆盖），但代价是
 * 改完设置必须重新挂载表格才生效 —— AppLayout 用 v-if 切换设置页与看盘界面，
 * 返回时表格本来就会重建，所以这点自动成立。
 */
const columns = computed<DataTableColumns<WatchItem>>(() => {
  const def = settings.watchlistDefaultSort;
  const widths = currentWidths.value;
  return settings.watchlistColumns.map((key, index) => {
    const col = buildColumn(
      key,
      widths[index] ?? columnWidth(key, settings.watchlistColumnWidths),
    );
    if (def && def.key === key) {
      return { ...col, defaultSortOrder: def.order };
    }
    return col;
  });
});

onBeforeUnmount(() => {
  window.removeEventListener('mousemove', onResizeMove);
  window.removeEventListener('mouseup', onResizeUp);
  window.removeEventListener('click', onSwallowClick, true);
  tableResizeObserver?.disconnect();
  tableResizeObserver = null;
});

// ── 右键菜单 ──

const ctxX = ref(0);
const ctxY = ref(0);
const ctxItem = ref<WatchItem | null>(null);
const showCtxMenu = ref(false);
/** 持仓设置弹框对应的自选；null = 弹框关闭。 */
const holdingDialogItem = ref<WatchItem | null>(null);

function handleContextMenu(e: MouseEvent, row: WatchItem) {
  e.preventDefault();
  // 菜单大致尺寸，用来把位置夹进视口
  const menuW = 176;
  const menuH = 268;
  ctxX.value = Math.min(e.clientX, window.innerWidth - menuW);
  ctxY.value = Math.min(e.clientY, window.innerHeight - menuH);
  ctxItem.value = row;
  showCtxMenu.value = true;
}

/** 当前分组里的位置，用于禁用首/末行的上移/下移。 */
const ctxIndex = computed(() =>
  ctxItem.value ? watchlist.visibleItems.findIndex((i) => i.id === ctxItem.value!.id) : -1,
);

/**
 * 「从本组移除」在只剩这一个分组时与「删除自选」是同一件事（后端会连股票
 * 一起删掉），菜单里直接不出现这一项 —— 两条同名菜单项只会让人以为其中一个
 * 更轻。删除的确认交给「删除自选」那条统一做。
 */
const isOnlyGroup = computed(() => {
  if (!ctxItem.value) return false;
  return watchlist.groupsOf(ctxItem.value.id).length <= 1;
});

const iconTop = () => h('svg', { viewBox: '0 0 16 16', width: 14, height: 14, fill: 'none', stroke: 'currentColor', strokeWidth: 2, style: 'vertical-align:middle;margin-right:6px' }, [
  h('path', { d: 'M8 2V14' }),
  h('polyline', { points: '4 6 8 2 12 6' }),
  h('line', { x1: 2, y1: 14, x2: 14, y2: 14 }),
]);
const iconUp = () => h('svg', { viewBox: '0 0 16 16', width: 14, height: 14, fill: 'none', stroke: 'currentColor', strokeWidth: 2, style: 'vertical-align:middle;margin-right:6px' }, [
  h('polyline', { points: '4 9 8 5 12 9' }),
]);
const iconDown = () => h('svg', { viewBox: '0 0 16 16', width: 14, height: 14, fill: 'none', stroke: 'currentColor', strokeWidth: 2, style: 'vertical-align:middle;margin-right:6px' }, [
  h('polyline', { points: '4 5 8 9 12 5' }),
]);
const iconFolder = () => h('svg', { viewBox: '0 0 16 16', width: 14, height: 14, fill: 'none', stroke: 'currentColor', strokeWidth: 1.6, style: 'vertical-align:middle;margin-right:6px' }, [
  h('rect', { x: 2, y: 3.5, width: 9, height: 9, rx: 1.5 }),
  h('path', { d: 'M13.5 5.5v6a2 2 0 0 1-2 2h-6' }),
]);
const iconRemove = () => h('svg', { viewBox: '0 0 16 16', width: 14, height: 14, fill: 'none', stroke: 'currentColor', strokeWidth: 1.6, style: 'vertical-align:middle;margin-right:6px' }, [
  h('path', { d: 'M3 8h10' }),
  h('path', { d: 'M8 3l5 5-5 5' }),
]);
const iconDelete = () => h('svg', { viewBox: '0 0 16 16', width: 14, height: 14, fill: 'none', stroke: '#f85149', strokeWidth: 1.5, style: 'vertical-align:middle;margin-right:6px' }, [
  h('path', { d: 'M3 4h10' }),
  h('path', { d: 'M5 4V3a1 1 0 011-1h4a1 1 0 011 1v1' }),
  h('path', { d: 'M6 7v4' }),
  h('path', { d: 'M10 7v4' }),
  h('path', { d: 'M4 4l1 9h6l1-9' }),
]);

const checkMark = () => h('svg', { viewBox: '0 0 16 16', width: 14, height: 14, fill: 'none', stroke: 'currentColor', strokeWidth: 2, style: 'vertical-align:middle;margin-right:6px' }, [
  h('polyline', { points: '3 8.5 6.5 12 13 4' }),
]);
const iconHolding = () => h('svg', { viewBox: '0 0 16 16', width: 14, height: 14, fill: 'none', stroke: 'currentColor', strokeWidth: 1.6, style: 'vertical-align:middle;margin-right:6px' }, [
  h('rect', { x: 2, y: 4, width: 12, height: 9, rx: 1.5 }),
  h('path', { d: 'M2 6.5h12' }),
  h('circle', { cx: 11.2, cy: 9.5, r: 0.9, fill: 'currentColor', stroke: 'none' }),
]);

/**
 * 「添加到分组」子菜单：多归属，所以是**勾选**而不是单选移动。
 * 勾选状态来自每只股票当前的分组集合。
 */
const groupOptions = computed<DropdownOption[]>(() => {
  const item = ctxItem.value;
  if (!item) return [];
  const memberOf = new Set(watchlist.groupsOf(item.id).map((g) => g.id));
  return watchlist.groups.map((g) => ({
    key: `grp:${g.id}`,
    label: g.name,
    // naive-ui 的 dropdown 没有 checkbox 类型，用 icon 位置画勾
    icon: memberOf.has(g.id) ? checkMark : undefined,
  }));
});

const ctxOptions = computed<DropdownOption[]>(() => [
  { label: '置顶', key: 'top', icon: iconTop, disabled: ctxIndex.value <= 0 },
  { label: '上移', key: 'up', icon: iconUp, disabled: ctxIndex.value <= 0 },
  { label: '下移', key: 'down', icon: iconDown, disabled: ctxIndex.value >= watchlist.visibleItems.length - 1 },
  { type: 'divider', key: 'd1' },
  { label: '添加到分组', key: 'groups', icon: iconFolder, children: groupOptions.value },
  { type: 'divider', key: 'd2' },
  { label: '持仓设置', key: 'holding', icon: iconHolding },
  { type: 'divider', key: 'd3' },
  // 只剩一个分组时「从本组移除」就是删除，不重复列出（见 isOnlyGroup 注释）
  ...(isOnlyGroup.value
    ? []
    : [{ label: '从本组移除', key: 'remove', icon: iconRemove }]),
  { label: '删除自选', key: 'delete', icon: iconDelete },
]);

function toggleMembership(groupId: number, checked: boolean) {
  const item = ctxItem.value;
  if (!item) return;
  const current = watchlist.groupsOf(item.id).map((g) => g.id);
  const next = checked
    ? [...current, groupId]
    : current.filter((id) => id !== groupId);
  if (next.length === 0) {
    // 后端也会拒绝空集合，但这里先给出可执行的解释，而不是把原始报错甩给用户
    message.warning('至少要属于一个分组。如果确实不需要了，请用「删除自选」。');
    return;
  }
  void watchlist.setWatchGroups(item.id, next);
}

/**
 * 右键菜单里的「删除自选」不可逆，先过一道确认框。
 *
 * 确认框里要说明它会从哪些分组里消失 —— 多归属下用户往往正看着某一个分组，
 * 「删除自选」删的是股票池里的整条记录，不只是当前分组里的那一行。
 */
const pendingDelete = ref<WatchItem | null>(null);

/** 待删自选当前所属的分组，确认框用它说明会从哪些分组里消失。 */
const pendingGroups = computed(() =>
  pendingDelete.value ? watchlist.groupsOf(pendingDelete.value.id) : [],
);

async function confirmDelete() {
  const item = pendingDelete.value;
  pendingDelete.value = null;
  if (item) await watchlist.removeStock(item.code, item.market);
}

async function handleCtxSelect(key: string) {
  const item = ctxItem.value;
  showCtxMenu.value = false;
  if (!item) return;

  if (key.startsWith('grp:')) {
    const gid = Number(key.slice(4));
    const wasMember = watchlist.groupsOf(item.id).some((g) => g.id === gid);
    toggleMembership(gid, !wasMember);
    return;
  }

  switch (key) {
    case 'top': await watchlist.moveTop(item.id); break;
    case 'up': await watchlist.moveUp(item.id); break;
    case 'down': await watchlist.moveDown(item.id); break;
    case 'holding':
      holdingDialogItem.value = item;
      break;
    case 'remove':
      // 这一项只在「还有别的分组」时出现（见 isOnlyGroup），只是移除归属
      await watchlist.removeFromActiveGroup(item.id);
      break;
    case 'delete':
      pendingDelete.value = item;
      break;
  }
}

const emptyGroupName = computed(() => watchlist.groupName(watchlist.activeGroupId));

defineExpose({ clearSelection: () => { selectedRow.value = null; } });
</script>

<template>
  <div class="watchlist-container">
    <div class="watchlist-header">
      <GroupTabs />
      <div class="header-actions">
        <button
          class="import-btn"
          @click="showImportDialog = true"
          aria-label="导入自选"
        >
          <Upload :size="14" aria-hidden="true" />
          导入自选
        </button>
        <button class="add-btn" @click="showAddDialog = true" aria-label="添加自选股票">
          <Plus :size="14" aria-hidden="true" />
          添加自选
        </button>
      </div>
    </div>

    <div v-if="watchlist.error" class="error-state" role="alert">
      <p class="error-text">{{ watchlist.error }}</p>
      <NButton size="tiny" @click="watchlist.fetchWatchlist()">重试</NButton>
    </div>
    <div v-else-if="watchlist.visibleItems.length === 0" class="empty-state">
      <Inbox class="empty-icon" :size="32" aria-hidden="true" />
      <!-- 区分「整个自选是空的」与「只是这个分组空」：后者用户会以为数据丢了 -->
      <template v-if="watchlist.items.length === 0">
        <p class="empty-text">暂无自选股票</p>
        <p class="empty-hint">点击「添加自选」搜索并添加股票</p>
      </template>
      <template v-else>
        <p class="empty-text">「{{ emptyGroupName }}」分组下暂无自选</p>
        <p class="empty-hint">切换到其它分组，或点上方「添加自选」加入本组</p>
      </template>
    </div>

    <div v-else ref="tableWrapRef" class="watchlist-table-wrap">
      <NDataTable
        :columns="columns"
        :data="watchlist.visibleItems"
        :bordered="false"
        :single-line="true"
        size="small"
        :row-props="(row: WatchItem) => ({
          style: `height: 36px; cursor: pointer; ${selectedRow?.id === row.id ? 'background: var(--color-bg-elevated, rgba(255,255,255,0.04))' : ''}`,
          onContextmenu: (e: MouseEvent) => handleContextMenu(e, row),
          onClick: () => {
            if (selectedRow?.id === row.id) {
              selectedRow = null;
            } else {
              indexDetailCoord?.clearIndexDetail();
              // 详情面板要占竖向空间,先把同样吃高度的市场概览收起(已折叠时是 no-op)
              market.setExpanded(false);
              selectedRow = row;
            }
          }
        })"
        flex-height
        class="watchlist-table"
      />
    </div>

    <StockDetail
      v-if="selectedRow"
      :item="selectedRow"
      @close="selectedRow = null"
    />

    <AddStockDialog v-model:show="showAddDialog" />
    <ImportWatchlistDialog v-model:show="showImportDialog" />
    <DeleteStockDialog
      :stock-name="pendingDelete?.name ?? null"
      :groups="pendingGroups"
      @close="pendingDelete = null"
      @confirm="confirmDelete"
    />
    <HoldingDialog
      :item="holdingDialogItem"
      @close="holdingDialogItem = null"
    />

    <NDropdown
      :show="showCtxMenu"
      :x="ctxX"
      :y="ctxY"
      :options="ctxOptions"
      placement="bottom-start"
      trigger="manual"
      @select="handleCtxSelect"
      @clickoutside="showCtxMenu = false"
    />
  </div>
</template>

<style scoped>
.watchlist-container {
  flex: 1;
  display: flex;
  flex-direction: column;
  overflow: hidden;
  padding: 0 var(--space-4);
}
.watchlist-header {
  display: flex;
  align-items: flex-end;
  justify-content: space-between;
  gap: var(--space-3);
  /* 下留 8px：分组标签原本直接压在分隔线上，标签文字与线之间只剩标签自身
     的内边距，视觉上"触底"。8px 也符合 4/8 间距节奏。标签的选中下划线跟着
     标签一起上移 —— 它是标签自身的状态指示，不必贴在分隔线上。 */
  padding: var(--space-2) 0;
  flex-shrink: 0;
  border-bottom: 1px solid var(--color-border-0);
}
/* 导入是低频操作，做成描边按钮 —— 每个区域只留一个主按钮（添加自选） */
.header-actions {
  display: flex;
  align-items: center;
  gap: var(--space-2);
  margin-bottom: 2px;
  flex-shrink: 0;
}
.import-btn {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  padding: 0 10px;
  height: 28px;
  border: 1px solid var(--color-border-1);
  border-radius: var(--radius-sm);
  background: transparent;
  color: var(--color-text-secondary);
  font-size: var(--text-xs);
  font-family: var(--font-sans);
  font-weight: var(--font-weight-medium);
  cursor: pointer;
  transition: border-color var(--transition-fast), color var(--transition-fast),
    background var(--transition-fast);
}
.import-btn:hover {
  border-color: var(--color-accent);
  color: var(--color-accent);
  background: var(--color-accent-dim);
}
.import-btn:focus-visible {
  outline: 2px solid var(--color-accent);
  outline-offset: 1px;
}
.add-btn {
  display: inline-flex;
  align-items: center;
  gap: 3px;
  padding: 0 12px;
  height: 28px;
  border: none;
  border-radius: var(--radius-sm);
  background: var(--color-accent);
  color: #fff;
  font-size: var(--text-xs);
  font-family: var(--font-sans);
  font-weight: var(--font-weight-medium);
  cursor: pointer;
  flex-shrink: 0;
  transition: filter var(--transition-fast);
}
.add-btn:hover {
  filter: brightness(1.15);
}
.add-btn:active {
  filter: brightness(0.9);
}

.empty-state {
  flex: 1;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: var(--space-2);
  color: var(--color-text-tertiary);
}
.empty-icon { color: var(--color-text-tertiary); opacity: 0.4; }
.empty-text { font-size: var(--text-md); font-weight: var(--font-weight-medium); color: var(--color-text-secondary); }
.empty-hint { font-size: var(--text-xs); }
.error-state {
  flex: 1;
  display: flex;
  flex-direction: column;
  align-items: center;
  justify-content: center;
  gap: var(--space-3);
}
.error-text {
  font-size: var(--text-sm);
  color: var(--color-warning);
  text-align: center;
  max-width: 300px;
}

.watchlist-table-wrap {
  flex: 1;
  /* 详情面板有固定高度，表格必须能缩到 0 而不是撑住 min-content，否则二者合力
     再次超出容器（详情底部被裁）。overflow:hidden 防止极短窗口下被压到 0 时
     表头（sticky 层）溢出到详情标题上方。 */
  min-height: 0;
  display: flex;
  flex-direction: column;
  overflow: hidden;
  margin-top: var(--space-1);
}
.watchlist-table-wrap :deep(.watchlist-table) {
  flex: 1;
  min-height: 0;
  overflow: hidden;
}
/* 列头拖拽手柄：平时隐藏，悬停表头或手柄、拖拽中才显示一条强调色圆角短线。 */
:deep(.col-title) {
  display: block;
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
:deep(.col-resize-handle) {
  position: absolute;
  top: 0;
  right: -4px;
  bottom: 0;
  width: 8px;
  z-index: 2;
  cursor: col-resize;
  user-select: none;
}
:deep(.col-resize-handle::after) {
  content: '';
  position: absolute;
  top: 20%;
  bottom: 20%;
  left: 3px;
  width: 2px;
  border-radius: 1px;
  background-color: var(--color-accent);
  opacity: 0;
  transition: opacity var(--transition-fast);
}
:deep(.n-data-table-th:hover .col-resize-handle::after),
:deep(.col-resize-handle:hover::after),
:deep(.col-resize-handle--active::after) {
  opacity: 1;
}

:deep(.cell-empty) { color: var(--color-text-tertiary); }
:deep(.holding-text) {
  font-family: var(--font-mono);
  font-variant-numeric: tabular-nums;
  color: var(--color-text-primary);
  white-space: nowrap;
}
:deep(.pct-col.pnl-text) {
  font-family: var(--font-mono);
  font-variant-numeric: tabular-nums;
  /* 与普通列同一字重（.pct-col 默认 500，这里覆盖掉） */
  font-weight: var(--font-weight-normal);
  white-space: nowrap;
}

/* P&L color classes (used via render functions) */
:deep(.pct-col) { font-weight: 500; }
:deep(.pct-col.up) { color: var(--color-up); }
:deep(.pct-col.down) { color: var(--color-down); }
/* 列渲染内容由 NDataTable 挂载，scoped 样式需用 :deep() 才能生效 */
:deep(.code-text) {
  font-family: var(--font-mono);
  font-variant-numeric: tabular-nums;
  white-space: nowrap;
}
:deep(.name-cell) {
  display: flex;
  align-items: center;
  gap: 6px;
  min-width: 0;
}
:deep(.name-text) {
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
</style>
