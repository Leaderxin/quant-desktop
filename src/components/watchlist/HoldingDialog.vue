<script setup lang="ts">
// 持仓设置弹框：录入/修改一只自选的持仓成本价与股数，或清除持仓。
//
// 视觉与确认框（ConfirmDialog）同一套外壳：surface-1 卡片 + 1px 边框 + radius-lg，
// 而不是 naive 的 NCard —— 后者自带一套字号与内边距，放在这里像另一个应用的窗口。
// 表单遵循可见标签 + 常驻说明 + 字段下方行内错误；底部实时预览用当前行情算出市值
// 与浮动盈亏，录入前就能核对结果。
import { computed, nextTick, ref, useId, watch } from 'vue';
import { NInput, NModal, useMessage } from 'naive-ui';
import type { InputInst } from 'naive-ui';
import type { WatchItem } from '@/types';
import { useWatchlistStore } from '@/stores/watchlist';
import { useQuoteStore } from '@/stores/quote';
import {
  computeHoldingPnl,
  formatMoney,
  formatSignedAmount,
  formatSignedPct,
  holdingOf,
  parseCostPriceInput,
  parseSharesInput,
  type HoldingPnl,
} from '@/utils/holding';
import { cnCategory, formatCode, formatPrice, getQuotePrecision } from '@/utils/format';
import { Wallet } from '@lucide/vue';
import MarketTag from './MarketTag.vue';

const props = defineProps<{ item: WatchItem | null }>();
const emit = defineEmits<{ (e: 'close'): void }>();

const watchlist = useWatchlistStore();
const quotes = useQuoteStore();
const message = useMessage();

const titleId = useId();
const costId = useId();
const sharesId = useId();
const costHintId = useId();
const sharesHintId = useId();

const costText = ref('');
const sharesText = ref('');
const costError = ref('');
const sharesError = ref('');
const formError = ref('');
const saving = ref(false);
const costInputRef = ref<InputInst | null>(null);
const sharesInputRef = ref<InputInst | null>(null);

/** 打开时是否有已保存的持仓 —— 决定是否显示「清除持仓」。 */
const hasHolding = computed(() => (props.item ? holdingOf(props.item) !== null : false));

/** 每次打开都用条目里的已存值初始化；关闭后内容不卸载，必须重置。 */
watch(() => props.item, async (item) => {
  if (!item) return;
  const h = holdingOf(item);
  costText.value = h ? String(h.costPrice) : '';
  sharesText.value = h ? String(h.shares) : '';
  costError.value = '';
  sharesError.value = '';
  formError.value = '';
  saving.value = false;
  await nextTick();
  costInputRef.value?.focus();
});

// 一旦开始改输入，就把上一次的校验错误收掉（不让红字挂在那里继续误导）
watch(costText, () => { costError.value = ''; formError.value = ''; });
watch(sharesText, () => { sharesError.value = ''; formError.value = ''; });

const quotePrice = computed<number | null>(() => {
  const item = props.item;
  if (!item) return null;
  const q = quotes.getQuote(item.code, item.market);
  return q && Number.isFinite(q.price) && q.price > 0 ? q.price : null;
});

/** 实时预览：两个输入都合法且当前有行情时才显示。 */
const preview = computed<HoldingPnl | null>(() => {
  const cost = parseCostPriceInput(costText.value);
  const shares = parseSharesInput(sharesText.value);
  if (cost == null || shares == null) return null;
  return computeHoldingPnl({ cost_price: cost, shares }, quotePrice.value);
});

/** 盈亏预览的涨跌色类（0 不带色，交给默认文字色）。 */
const previewClass = computed(() => {
  const amount = preview.value?.amount ?? 0;
  return amount > 0 ? 'up' : amount < 0 ? 'down' : '';
});

function close() {
  if (saving.value) return;
  emit('close');
}

function validate(): { cost: number; shares: number } | null {
  const cost = parseCostPriceInput(costText.value);
  const shares = parseSharesInput(sharesText.value);
  costError.value =
    cost == null
      ? costText.value.trim() === ''
        ? '请输入成本价'
        : '请输入大于 0 的价格，如 12.34'
      : '';
  sharesError.value =
    shares == null
      ? sharesText.value.trim() === ''
        ? '请输入股数'
        : '请输入大于 0 的整数股数，如 100'
      : '';
  if (cost == null || shares == null) {
    // 焦点交给第一个出错的字段（WCAG：提交错误后自动聚焦）
    if (costError.value) costInputRef.value?.focus();
    else sharesInputRef.value?.focus();
    return null;
  }
  return { cost, shares };
}

async function save() {
  const item = props.item;
  if (!item || saving.value) return;
  formError.value = '';
  const values = validate();
  if (!values) return;
  saving.value = true;
  try {
    await watchlist.setHolding(item.id, values.cost, values.shares);
    message.success('持仓已更新');
    emit('close');
  } catch (e) {
    formError.value = `保存失败：${String(e)}`;
  } finally {
    saving.value = false;
  }
}

async function clearHolding() {
  const item = props.item;
  if (!item || saving.value) return;
  formError.value = '';
  saving.value = true;
  try {
    await watchlist.setHolding(item.id, null, null);
    message.success('已清除持仓');
    emit('close');
  } catch (e) {
    formError.value = `清除失败：${String(e)}`;
  } finally {
    saving.value = false;
  }
}
</script>

<template>
  <NModal
    :show="item !== null"
    :auto-focus="false"
    @update:show="(v: boolean) => { if (!v) close(); }"
  >
    <div
      class="holding-card"
      role="dialog"
      aria-modal="true"
      :aria-labelledby="titleId"
    >
      <div class="holding-head">
        <span class="holding-mark" aria-hidden="true">
          <Wallet :size="15" />
        </span>
        <div class="head-text">
          <h2 :id="titleId" class="holding-title">持仓设置</h2>
          <div v-if="item" class="stock-line">
            <MarketTag :code="item.code" :category="cnCategory(item.code)" />
            <span class="stock-text">
              <span class="stock-name">{{ item.name }}</span>
              <span class="stock-code">{{ formatCode(item.code) }}</span>
            </span>
          </div>
        </div>
      </div>

      <form class="holding-form" novalidate @submit.prevent="save">
        <div class="field-row">
          <div class="field">
            <label :for="costId" class="field-label">成本价（元）</label>
            <NInput
              ref="costInputRef"
              v-model:value="costText"
              :status="costError ? 'error' : undefined"
              :input-props="{
                id: costId,
                inputmode: 'decimal',
                autocomplete: 'off',
                'aria-describedby': costError ? undefined : costHintId,
                'aria-invalid': costError ? 'true' : undefined,
              }"
              placeholder="如 12.34"
              size="medium"
            />
            <p v-if="costError" class="field-error" role="alert">{{ costError }}</p>
            <p v-else :id="costHintId" class="field-hint">买入成本或持仓均价</p>
          </div>

          <div class="field">
            <label :for="sharesId" class="field-label">股数（股）</label>
            <NInput
              ref="sharesInputRef"
              v-model:value="sharesText"
              :status="sharesError ? 'error' : undefined"
              :input-props="{
                id: sharesId,
                inputmode: 'numeric',
                autocomplete: 'off',
                'aria-describedby': sharesError ? undefined : sharesHintId,
                'aria-invalid': sharesError ? 'true' : undefined,
              }"
              placeholder="如 1000"
              size="medium"
            />
            <p v-if="sharesError" class="field-error" role="alert">{{ sharesError }}</p>
            <p v-else :id="sharesHintId" class="field-hint">持有股数，需为正整数</p>
          </div>
        </div>

        <div v-if="preview && item && quotePrice" class="preview" aria-label="持仓预览">
          <div class="preview-row">
            <span class="preview-label">现价</span>
            <span class="preview-value">
              {{ formatPrice(quotePrice, '--', getQuotePrecision(item.code, quotePrice)) }}
            </span>
          </div>
          <div class="preview-row">
            <span class="preview-label">持仓市值</span>
            <span class="preview-value">{{ formatMoney(preview.marketValue) }}</span>
          </div>
          <div class="preview-row preview-pnl" :class="previewClass">
            <span class="preview-label">浮动盈亏</span>
            <span class="preview-value">
              {{ formatSignedPct(preview.pct) }} · {{ formatSignedAmount(preview.amount) }}
            </span>
          </div>
        </div>

        <p v-if="formError" class="form-error" role="alert">{{ formError }}</p>

        <div class="holding-foot">
          <button
            v-if="hasHolding"
            type="button"
            class="btn btn-ghost-danger"
            :disabled="saving"
            @click="clearHolding"
          >
            清除持仓
          </button>
          <span class="foot-spacer" />
          <button
            type="button"
            class="btn btn-ghost"
            :disabled="saving"
            @click="close"
          >
            取消
          </button>
          <button type="submit" class="btn btn-primary" :disabled="saving">
            {{ saving ? '保存中…' : '保存' }}
          </button>
        </div>
      </form>
    </div>
  </NModal>
</template>

<style scoped>
.holding-card {
  width: 420px;
  max-width: calc(100vw - 48px);
  padding: var(--space-5) var(--space-5) var(--space-4);
  background: var(--color-surface-1);
  border: 1px solid var(--color-border-0);
  border-radius: var(--radius-lg);
  box-shadow: var(--shadow-md);
  font-family: var(--font-sans);
}

.holding-head {
  display: flex;
  align-items: flex-start;
  gap: var(--space-3);
}
.holding-mark {
  display: inline-flex;
  align-items: center;
  justify-content: center;
  flex-shrink: 0;
  width: 32px;
  height: 32px;
  border: 1px solid var(--color-border-0);
  border-radius: var(--radius-md);
  background: var(--color-accent-dim);
  color: var(--color-accent);
}
.head-text {
  min-width: 0;
}
.holding-title {
  margin: 0;
  font-size: var(--text-lg);
  font-weight: var(--font-weight-semibold);
  line-height: 1.4;
  color: var(--color-text-primary);
}
.stock-line {
  display: flex;
  align-items: center;
  gap: 6px;
  margin-top: 3px;
  min-width: 0;
}
/* 名称（无衬线 12px）与代码（等宽 11px）字号/字体不同，按中线对齐时字形看起来
   一高一低；按文字基线对齐才齐平。标签仍随整行垂直居中。 */
.stock-text {
  display: inline-flex;
  align-items: baseline;
  gap: 6px;
  min-width: 0;
  font-size: var(--text-sm);
  line-height: 1.4;
}
.stock-name {
  color: var(--color-text-secondary);
  overflow: hidden;
  text-overflow: ellipsis;
  white-space: nowrap;
}
.stock-code {
  flex-shrink: 0;
  font-family: var(--font-mono);
  font-variant-numeric: tabular-nums;
  font-size: var(--text-xs);
  line-height: inherit;
  color: var(--color-text-tertiary);
}

.holding-form {
  margin-top: var(--space-4);
}
.field-row {
  display: grid;
  grid-template-columns: 1fr 1fr;
  gap: var(--space-3);
}
.field {
  display: flex;
  flex-direction: column;
  min-width: 0;
}
.field-label {
  margin-bottom: 6px;
  font-size: var(--text-sm);
  font-weight: var(--font-weight-medium);
  color: var(--color-text-secondary);
}
.field-hint {
  margin: 5px 0 0;
  font-size: var(--text-xs);
  line-height: 1.5;
  color: var(--color-text-tertiary);
}
.field-error {
  margin: 5px 0 0;
  font-size: var(--text-xs);
  line-height: 1.5;
  color: var(--color-error);
}

/* 预览块：surface-0 底 + 细边框，与表单输入拉开层级，数值等宽右对齐 */
.preview {
  display: flex;
  flex-direction: column;
  gap: 5px;
  margin-top: var(--space-4);
  padding: 10px 12px;
  border: 1px solid var(--color-border-0);
  border-radius: var(--radius-md);
  background: var(--color-surface-0);
}
.preview-row {
  display: flex;
  align-items: baseline;
  justify-content: space-between;
  gap: var(--space-3);
  font-size: var(--text-xs);
  line-height: 1.5;
}
.preview-label {
  color: var(--color-text-secondary);
}
.preview-value {
  font-family: var(--font-mono);
  font-variant-numeric: tabular-nums;
  color: var(--color-text-primary);
  white-space: nowrap;
}
.preview-pnl.up .preview-value { color: var(--color-up); }
.preview-pnl.down .preview-value { color: var(--color-down); }

.form-error {
  margin: var(--space-3) 0 0;
  font-size: var(--text-xs);
  line-height: 1.5;
  color: var(--color-error);
}

.holding-foot {
  display: flex;
  align-items: center;
  gap: var(--space-2);
  margin-top: var(--space-5);
}
.foot-spacer {
  flex: 1;
}
</style>
