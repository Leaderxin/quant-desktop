<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue';
import { invoke } from '@tauri-apps/api/core';
import { listen, type UnlistenFn } from '@tauri-apps/api/event';
import { getCurrentWindow } from '@tauri-apps/api/window';

import { useQuoteStore } from '@/stores/quote';
import { useWatchlistStore } from '@/stores/watchlist';
import { useSettingsStore } from '@/stores/settings';
import { useTickerWindowHeight } from '@/composables/useTickerWindowHeight';
import { formatPrice } from '@/utils/format';
import { nextPageStart, windowItems } from '@/utils/paging';
import TickerSparkline from './TickerSparkline.vue';

const quoteStore = useQuoteStore();
const watchlist = useWatchlistStore();
const settings = useSettingsStore();

// 行情条窗口高度跟着内容走（见 composable 注释），避免系统缩放切换后高度不匹配。
// 初始加载完成（或失败）前内容是「暂无自选」占位行，量它会把窗口先压扁再
// 弹回（启动时 40→24→39 的跳变）；ready 之前 composable 不动窗口。
const tickerContent = ref<HTMLElement | null>(null);
const heightReady = ref(false);
useTickerWindowHeight(tickerContent, { ready: heightReady });

const paused = ref(false);
const page = ref(0);
let cycleTimer: ReturnType<typeof setInterval> | null = null;
let unlistenDatasource: UnlistenFn | null = null;
let unlistenWatchlist: UnlistenFn | null = null;
let unlistenSettings: UnlistenFn | null = null;
/** 当前手势挂出去的监听清理函数，见 onMouseDown。 */
let stopMouseTracking: (() => void) | null = null;
let openErrorTimer: ReturnType<typeof setTimeout> | null = null;

const initFailed = ref(false);

/**
 * 关掉「点击唤醒主界面」后，行情条不再是一个按钮 —— 不能让读屏继续把它念成
 * 「显示主界面」。初始化失败时的「点击重试」是另一回事，仍然可操作。
 */
const tickerActionable = computed(() => settings.tickerClickWakes || initFailed.value);
const tickerAriaLabel = computed(() => {
  if (initFailed.value) return '点击重试';
  return settings.tickerClickWakes ? '显示主界面' : '行情条';
});

/**
 * 「打开主窗口」失败。行情条会短暂变成错误行，几秒后自动退回行情显示 ——
 * 常驻不清的话，一次偶发的 IPC 失败会把行情条永久占成错误页。
 */
const openError = ref(false);
const OPEN_ERROR_MS = 5000;

/** 每屏展示几只。设置页可配，默认 2。 */
const perPage = computed(() => settings.tickerItemsPerPage);

/**
 * 透明背景是窗口级的视觉效果，而底板画在 #app 上（见 ticker.html），
 * 不在 Vue 组件里 —— 所以开关要落到 document.body 的 class 上。
 */
watch(
  () => settings.tickerTransparent,
  (v) => {
    document.body.classList.toggle('ticker-transparent', v);
  },
  { immediate: true },
);

watch(
  () => settings.colorScheme,
  (v) => {
    settings.applyColorScheme(v);
  },
  { immediate: true },
);

onMounted(async () => {
  try {
    await settings.fetchSettings();
    // 主题不在这里应用：fetchSettings 填好设置表之后，store 里的解析链会把
    // `<html data-theme>` 与本窗口的原生同步一起带过去（见 stores/settings.ts）。
    settings.applyColorScheme(settings.colorScheme);
    await watchlist.fetchWatchlist();
    await quoteStore.startListening();
    startCycle();
    startDatasourceListen();
    startWatchlistListener();
    startSettingsListen();
    heightReady.value = true;
  } catch (e) {
    initFailed.value = true;
    // 失败态（错误行）也是终态，按它设窗口高度没问题
    heightReady.value = true;
    console.error('[TickerBar] init failed:', e);
  }
});

onUnmounted(() => {
  stopMouseTracking?.();
  clearOpenError();
  quoteStore.stopListening();
  if (cycleTimer) clearInterval(cycleTimer);
  if (unlistenDatasource) unlistenDatasource();
  if (unlistenWatchlist) unlistenWatchlist();
  if (unlistenSettings) unlistenSettings();
});

function startWatchlistListener() {
  listen('watchlist-changed', () => {
    watchlist.fetchWatchlist().catch((e) => {
      console.error('[TickerBar] watchlist-changed refresh failed:', e);
    });
  }).then((unlisten) => {
    unlistenWatchlist = unlisten;
  }).catch((e) => {
    console.error('[TickerBar] Failed to listen watchlist-changed:', e);
  });
}

/**
 * 监听主窗口播出的设置变更。
 *
 * 按 payload 就地更新而不是重拉整份设置：这个窗口读不到主窗口的 store，
 * 而 `fetchSettings()` 会连带拉数据源列表、指数池、自启状态等 5 个命令 ——
 * 为一个轮播条数开关付这个代价不值得。
 *
 * `theme` 也走这一条：store 里那条模式 watch 会就地重算本窗口的主题（并重新读一次
 * 本窗口的 matchMedia）。原先另有一条 `theme-changed` 专线，它带的「解析好的实际
 * 主题」现在每个窗口都能自己算出来 —— 本窗口的主题从没被原生层钉过，matchMedia
 * 读到的永远是系统真值。
 */
function startSettingsListen() {
  listen<{ key: string; value: string }>('settings-changed', (event) => {
    settings.applyRemoteSetting(event.payload.key, event.payload.value);
  }).then((unlisten) => {
    unlistenSettings = unlisten;
  }).catch((e) => {
    console.error('[TickerBar] Failed to listen settings-changed:', e);
  });
}

function startDatasourceListen() {
  listen<{ datasource: string }>('datasource-changed', (event) => {
    settings.activeDatasource = event.payload.datasource;
  }).then((unlisten) => {
    unlistenDatasource = unlisten;
  }).catch((e) => {
    console.error('[TickerBar] Failed to listen datasource-changed:', e);
  });
}

function startCycle() {
  // 间隔来自设置（默认 3s）。重建前先清掉旧定时器 —— 设置页改间隔时走的也是
  // 这条路径，否则新旧两个 timer 会同时翻页。
  if (cycleTimer) clearInterval(cycleTimer);
  cycleTimer = setInterval(() => {
    if (paused.value) return;
    // nextPageStart 在「一屏装得下」时归零，所以短列表不会每隔 N 秒把同一批
    // 数据重排一次（那在界面上是无意义的抖动）。
    page.value = nextPageStart(page.value, tickerItems.value.length, perPage.value);
  }, settings.tickerRotateSeconds * 1000);
}

// 主窗口改了轮播间隔会广播 settings-changed，本窗口经 applyRemoteSetting 更新
// 设置表；定时器必须按新间隔重建才生效（不然得重启行情条）。首次 fetchSettings
// 也会触发这个 watch，但那时 cycleTimer 还没建（onMounted 晚一步调 startCycle）。
watch(
  () => settings.tickerRotateSeconds,
  () => {
    if (cycleTimer) startCycle();
  },
);

/**
 * 播报列表。顺序取自 store 的 `tickerItems`（按 `ticker_order` 排）——
 * 轮播顺序由设置页独立维护，与自选表的组内顺序无关。
 */
const tickerItems = computed(() =>
  watchlist.tickerItems.map((item) => {
    const q = quoteStore.getQuote(item.code, item.market);
    return {
      name: item.name,
      code: item.code,
      market: item.market,
      price: q?.price ?? null,
      changePct: q?.change_pct ?? null,
      // 分时线用它判断报价是不是当天的（Unix 秒，后端按抓取时刻写入）
      quoteTime: q?.timestamp,
      // 分时图数据里没有上一交易日时（新股首日）的兜底昨收
      prevClose: q ? q.price - q.change : undefined,
    };
  })
);

// 可见集合变化时回到第一屏，避免列表变短后观众从半截开始看。
//
// 必须监听 length 而不是 tickerItems 本身：tickerItems 依赖 quote store，
// 行情每次轮询都会重算，直接监听它会每 2 秒重置一次 page，翻页将永远
// 停在第一屏。
//
// perPage 也要一起监听：每屏条数变大后当前 page 可能已越过列表末尾，
// 虽然 visibleItems 里取模不会越界，但会让人看到半截窗口。
watch(
  [() => tickerItems.value.length, perPage],
  () => {
    page.value = 0;
  }
);

const visibleItems = computed(() =>
  windowItems(tickerItems.value, page.value, perPage.value),
);

/**
 * 是否给每行挂分时图。
 *
 * 行的排布跟着它走：挂图就改成「左文字（名称 / 价格+涨跌）| 右图」的左右结构，
 * 图才有约两行字的高度；不挂就维持原来的一行三段，行情条回到紧凑高度。
 * 两处必须同一个条件，否则会出现「文字按两行排、右边没有图」的空档。
 *
 * heightReady 之前不挂：那时窗口还是占位行的高度，长高会被量进一次无效位移。
 */
const showChart = computed(
  () => heightReady.value && settings.tickerChartEnabled,
);

const retryHintVisible = ref(false);

// ── Dragging ──
// Uses Tauri's startDragging() API (Win32 DefWindowProc) for smooth
// OS-level window dragging on both Windows 10 and 11.
// Position is auto-saved by the settle worker in src-tauri/src/window_bounds.rs.
//
// 点击 / 拖动靠按下后的位移区分：
// - 点击(位移 ≤ 阈值)：@click 照常触发 → 打开主窗口（受「点击唤醒主界面」设置控制）
// - 拖动(位移 > 阈值)：startDragging() 走 Win32 模态拖拽循环，它把 mouseup
//   吃掉，所以 @click 不会触发。
//
// ⚠ 关键在于「mouseup 被吃掉」不止发生在拖动之后：窗口失焦、或 OS 抢走
// mouseup，都会让挂在 document 上的 mousemove 留在原地。而它闭包里存的是
// 上一次按下的起点，于是用户只是把鼠标移到行情条上悬停(buttons 为 0)，
// 就会拿陈旧的起点算出一个巨大位移、误判成拖动并调用 startDragging() ——
// 窗口无端跳一下，紧跟着的那次点击也进不了 handleClick。
// 所以下面有三道收尾：按下前先收上一次的、事件里发现按键已松开就收、失焦也收。
/** 判定为拖动的最小位移(CSS px)。留点余量：手抖 4~5px 是常事，按 3px 判会
 *  把正常点击吃掉，主窗口反而打不开。 */
const DRAG_THRESHOLD_PX = 6;

let isDragging = false;

function onMouseDown(e: MouseEvent) {
  // 中键/右键既不拖动也不打开主窗口，别为它们挂监听。
  if (e.button !== 0) return;
  // 阻止 mousedown 的默认行为「按下即聚焦」。焦点落在行情条上之后，窗口
  // 重新激活时（主窗口关闭后激活权还给 ticker、startDragging 结束窗口被
  // 激活）WebView 会按键盘焦点重绘 UA 的黑色焦点框 —— 表现为整条行情条
  // 四周多出一圈黑边。行情条的鼠标交互只依赖 click / drag，不需要 DOM
  // 焦点；键盘 Tab 聚焦不经过这里，焦点与 :focus-visible 描边仍然保留。
  e.preventDefault();
  // preventDefault 只挡住「这次按下要聚焦」，挡不住已经持有的焦点：此前用
  // Tab 进来、或由窗口激活恢复的焦点要显式收掉，否则重新激活时同样会画框。
  // 鼠标一按下就视为切回鼠标操作，收掉键盘焦点不影响后续 Tab 导航。
  (e.currentTarget as HTMLElement | null)?.blur();
  // 上一次手势没收到 mouseup 的话，它的监听还挂着 —— 先收干净再挂新的，
  // 否则两份并存，旧的那份会拿旧起点抢先判定。
  stopMouseTracking?.();
  isDragging = false;
  if (initFailed.value) {
    return;
  }
  const startX = e.clientX;
  const startY = e.clientY;

  function cleanup() {
    document.removeEventListener('mousemove', onMouseMove);
    document.removeEventListener('mouseup', cleanup);
    window.removeEventListener('blur', cleanup);
    stopMouseTracking = null;
  }

  function onMouseMove(ev: MouseEvent) {
    // 左键已经松开却还收到 mousemove —— 那次 mouseup 被吞了，现在这只是
    // 悬停产生的事件。不拦住它，下面就会拿上次的起点误判成拖动。
    if (!(ev.buttons & 1)) { cleanup(); return; }
    if (isDragging) return;
    if (
      Math.abs(ev.clientX - startX) > DRAG_THRESHOLD_PX ||
      Math.abs(ev.clientY - startY) > DRAG_THRESHOLD_PX
    ) {
      isDragging = true;
      cleanup();
      getCurrentWindow().startDragging().catch((err) => {
        // 没真的拖起来，就别把这次手势算成拖动 —— 否则它之后的点击全被吞掉。
        isDragging = false;
        console.error('[TickerBar] startDragging failed:', err);
      });
    }
  }

  stopMouseTracking = cleanup;
  document.addEventListener('mousemove', onMouseMove);
  document.addEventListener('mouseup', cleanup);
  // 按下期间窗口失焦(Alt-Tab、系统模态框)后，mouseup 不会再送进这个 webview，
  // 只能靠 blur 兜底。
  window.addEventListener('blur', cleanup);
}

function clearOpenError() {
  if (openErrorTimer) {
    clearTimeout(openErrorTimer);
    openErrorTimer = null;
  }
  openError.value = false;
}

async function handleClick(event: MouseEvent | KeyboardEvent) {
  // 键盘走 keydown，没有 button；鼠标事件里中键/右键也不该打开主窗口。
  if (event instanceof MouseEvent && (event.button !== 0 || isDragging)) return;
  if (initFailed.value) {
    if (cycleTimer) { clearInterval(cycleTimer); cycleTimer = null; }
    if (unlistenDatasource) { unlistenDatasource(); unlistenDatasource = null; }
    if (unlistenWatchlist) { unlistenWatchlist(); unlistenWatchlist = null; }
    if (unlistenSettings) { unlistenSettings(); unlistenSettings = null; }
    quoteStore.stopListening();

    initFailed.value = false;
    retryHintVisible.value = true;
    // 「重连中...」是过渡态，重连期间别按它改窗口高度
    heightReady.value = false;
    try {
      await settings.fetchSettings();
      settings.applyColorScheme(settings.colorScheme);
      await watchlist.fetchWatchlist();
      await quoteStore.startListening();
      startCycle();
      startDatasourceListen();
      startWatchlistListener();
      startSettingsListen();
      retryHintVisible.value = false;
      heightReady.value = true;
    } catch (e) {
      initFailed.value = true;
      retryHintVisible.value = false;
      heightReady.value = true;
      console.error('[TickerBar] retry failed:', e);
    }
    return;
  }
  // 上一次失败留下的错误行，点一下就当重试，先撤掉
  clearOpenError();
  // 设置里可以关掉「点击唤醒主界面」；关掉后行情条只是纯展示。
  // 上面的初始化失败重试不受这个开关影响 —— 那是修自己，不是叫主窗口。
  if (!settings.tickerClickWakes) return;
  try {
    await invoke('show_main_window');
  } catch (e) {
    console.error('[TickerBar] show_main_window failed:', e);
    openError.value = true;
    openErrorTimer = setTimeout(clearOpenError, OPEN_ERROR_MS);
  }
}
</script>

<template>
  <div
    class="ticker-bar"
    :class="{ 'is-transparent': settings.tickerTransparent }"
    :role="tickerActionable ? 'button' : undefined"
    :tabindex="tickerActionable ? 0 : undefined"
    :aria-label="tickerAriaLabel"
    @keydown.enter="handleClick"
    @keydown.space.prevent="handleClick"
    @mousedown="onMouseDown"
    @mouseenter="paused = true"
    @mouseleave="paused = false"
    @click="handleClick"
  >
    <div ref="tickerContent" class="ticker-content">
      <template v-if="initFailed">
        <div class="ticker-row ticker-error-row">
          <span class="ticker-error-text" :title="'点击重试'">QuantDesktop</span>
          <span class="ticker-retry-hint">· 点击重试</span>
        </div>
      </template>
      <template v-else-if="retryHintVisible">
        <div class="ticker-row ticker-error-row">
          <span class="ticker-error-text">重连中...</span>
        </div>
      </template>
      <!-- 打开主窗口没成功。和上面的重连失败同一套行内样式，几秒后自动退回
           行情显示(见 OPEN_ERROR_MS)，不会把行情条永久占成错误页。 -->
      <template v-else-if="openError">
        <div class="ticker-row ticker-error-row">
          <span class="ticker-error-text">打开失败</span>
          <span class="ticker-retry-hint">· 点击重试</span>
        </div>
      </template>
      <template v-else-if="visibleItems.length > 0">
        <div
          v-for="item in visibleItems"
          :key="item.code"
          class="ticker-row"
          :class="{ 'with-chart': showChart }"
        >
          <!-- 左侧上下两行：名称 / 价格+涨跌。右侧整块留给分时图，
               图高 ≈ 两行字，形状才看得出。 -->
          <div class="ticker-text">
            <span class="ticker-name">{{ item.name }}</span>
            <span class="ticker-figures">
              <span
                v-if="item.price !== null"
                class="ticker-price tabular-nums"
                :class="item.changePct !== null && item.changePct >= 0 ? 'up' : 'down'"
              >{{ formatPrice(item.price) }}</span>
              <span v-else class="ticker-na">--</span>
              <span
                v-if="item.changePct !== null"
                class="ticker-change tabular-nums"
                :class="item.changePct >= 0 ? 'up' : 'down'"
              >{{ item.changePct >= 0 ? '+' : '' }}{{ item.changePct.toFixed(2) }}%</span>
            </span>
          </div>
          <!-- 每行自己的迷你分时线：与行情同一横轴（09:30–15:00），一眼对应到
               左边这行字。heightReady 之前窗口还是占位行的高度，此时挂载会让
               窗口先长高再被内容量回来，跳过它。 -->
          <TickerSparkline
            v-if="showChart"
            :code="item.code"
            :market="item.market"
            :chart-style="settings.tickerChartStyle"
            :prev-close="item.prevClose"
            :price="item.price"
            :quote-time="item.quoteTime"
          />
        </div>
      </template>
      <!-- 区分两种为空：诚然没有自选，与有自选但全部关闭了播报 -->
      <div v-else class="ticker-empty">
        {{ watchlist.items.length === 0 ? '暂无自选' : '暂未设置播报标的' }}
      </div>
    </div>
  </div>
</template>

<style scoped>
.ticker-bar {
  width: 100%;
  height: 100%;
  background: transparent;
  user-select: none;
  cursor: grab;
  overflow: hidden;
  transition: background var(--transition-fast);
}
.ticker-bar:hover {
  background: rgba(255, 255, 255, 0.03);
}
/*
  焦点样式显式接管，不依赖 UA 默认值（那圈黑框在深色透明行情条上很扎眼）：
  - 鼠标路径已在 onMouseDown 里阻止聚焦，正常情况下不会命中这两条；
  - 键盘 Tab 进来时保留一圈主题色描边，键盘用户仍能看清焦点位置。
*/
.ticker-bar:focus:not(:focus-visible) {
  outline: none;
}
.ticker-bar:focus-visible {
  outline: 2px solid var(--color-accent);
  outline-offset: -2px;
}
/* 透明模式下不能有 hover 底色：底板已经去掉了，悬停时冒出一块半透明矩形
   会像渲染残留。光标仍会变成 grab，交互提示没有丢。 */
.ticker-bar.is-transparent:hover {
  background: transparent;
}
/* 内容层：高度由内容撑开（不要写 height:100%，否则量高度会自我循环）。
   useTickerWindowHeight 量的就是这个元素，再据此设窗口高度。 */
.ticker-content {
  display: flex;
  flex-direction: column;
  justify-content: center;
  padding: var(--space-1) var(--space-2);
}
.ticker-row {
  display: flex;
  align-items: center;
  gap: var(--space-1);
  line-height: 1.4;
}
/* 挂图时左列与图之间给足间距，比文字之间的 4px 松一档 */
.ticker-row.with-chart {
  gap: var(--space-2);
}
/* 上下两行本身已经比一行紧凑；两行之间再留 4px，避免行与行糊成一块 */
.ticker-row.with-chart + .ticker-row.with-chart {
  margin-top: var(--space-1);
}
/*
  没挂图时这个包装不参与布局（display: contents）—— 名称与数字直接成为
  `.ticker-row` 的 flex 子项，仍是原来的一行三段；挂图时它才立起来变成
  上下两行的文字列。一份 DOM 两种排布，不用把模板写两遍。
*/
.ticker-text {
  display: contents;
}
.ticker-row.with-chart .ticker-text {
  display: flex;
  flex-direction: column;
  gap: 2px;
  flex: 1;
  min-width: 0;
}
.ticker-figures {
  display: flex;
  align-items: baseline;
  gap: var(--space-1);
  flex-shrink: 0;
}
.ticker-name {
  /* 一行三段时占满剩余宽度，把价格与涨跌推到右边；上下两行时按内容走 */
  flex: 1;
  min-width: 0;
  color: var(--color-text-primary);
  font-size: var(--text-xs);
  font-weight: var(--font-weight-medium);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
/* 上下两行时名称不再需要撑宽（列本身已经 flex:1），只要允许它收缩截断 ——
   `flex: 1` 在纵向的列里会沿主轴长高，那是另一回事。 */
.ticker-row.with-chart .ticker-name {
  flex: 0 1 auto;
  line-height: 1.3;
}
/*
  价格按内容宽：短价格（ETF 常见 1.234）不再占着 46px 的空列，省下的宽度
  直接给左侧名称，长 ETF 名称才不会被截。涨跌列仍固定 48px —— 它是每行最右
  一列，定宽能保证跨行右缘对齐，不会因为 +/- 位数不同而错位。
*/
.ticker-price {
  flex-shrink: 0;
  font-weight: var(--font-weight-semibold);
  font-size: var(--text-xs);
  font-family: var(--font-mono);
  text-align: right;
  color: var(--color-text-primary);
}
.ticker-na {
  flex-shrink: 0;
  color: var(--color-text-tertiary);
  font-size: var(--text-xs);
  font-family: var(--font-mono);
  text-align: right;
}
.ticker-change {
  flex-shrink: 0;
  font-size: var(--text-xs);
  font-family: var(--font-mono);
  width: 48px;
  text-align: right;
}
/*
  挂图后两行文字的字号/权重拉开一档：价格是主角（12px/600，跟着方向着色），
  名称退成 11px/500；涨跌收进同色浅底的小胶囊，与右侧曲线共用同一种颜色。
  胶囊只改变文字块内部的观感，不占额外行高。
*/
.ticker-row.with-chart .ticker-figures {
  width: 100%;
  align-items: center;
  justify-content: space-between;
  gap: var(--space-1);
}
.ticker-row.with-chart .ticker-price {
  width: auto;
  font-size: var(--text-sm);
  line-height: 1.3;
}
.ticker-row.with-chart .ticker-change {
  width: auto;
  display: inline-flex;
  align-items: center;
  justify-content: center;
  padding: 0 3px;
  border-radius: var(--radius-sm);
  font-size: 10px;
  line-height: 14px;
  font-weight: var(--font-weight-semibold);
}
.ticker-row.with-chart .ticker-change.up {
  background: var(--color-up-bg);
}
.ticker-row.with-chart .ticker-change.down {
  background: var(--color-down-bg);
}
.up { color: var(--color-up); }
.down { color: var(--color-down); }
.ticker-empty {
  color: var(--color-text-tertiary);
  font-size: var(--text-xs);
  text-align: center;
  width: 100%;
}
.ticker-error-row {
  justify-content: center;
}
.ticker-error-text {
  color: var(--color-text-tertiary);
  font-size: var(--text-xs);
  font-weight: var(--font-weight-medium);
  letter-spacing: 0.05em;
}
.ticker-retry-hint {
  color: var(--color-warning);
  font-size: 9px;
  opacity: 0.7;
}
</style>
