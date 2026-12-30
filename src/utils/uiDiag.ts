// 主窗口 UI 状态诊断日志。
//
// GPU 采样只能看到系统总占用；排查「开盘后 GPU 常亮」需要知道当时主窗口在
// 展示什么、是否聚焦、是否被遮挡/切走、是否打开了详情或设置页。这里集中维护
// 一份轻量状态：状态变化时记一条，并每 60s 记一条 heartbeat，和 Rust 侧
// `[linux-diag] gpu 60s` 采样对齐。
import { logWebInfo } from './webLog';

export interface UiDiagState {
  /** 主界面 / 设置页 */
  view: 'main' | 'settings';
  /** 当前打开的个股详情代码，空串 = 未打开 */
  stockDetail: string;
  /** 当前打开的指数详情代码，空串 = 未打开 */
  indexDetail: string;
  /** 市场概览板块榜单是否展开 */
  overviewExpanded: boolean;
  /** 指数区占位原因（空串 = 指数卡片正常显示） */
  indexPlaceholder: string;
  focused: boolean;
  visibility: DocumentVisibilityState;
}

const state: UiDiagState = {
  view: 'main',
  stockDetail: '',
  indexDetail: '',
  overviewExpanded: false,
  indexPlaceholder: '',
  focused: true,
  visibility: 'visible',
};

export function formatUiDiag(s: UiDiagState = state): string {
  return [
    `view=${s.view}`,
    `stockDetail=${s.stockDetail || 'off'}`,
    `indexDetail=${s.indexDetail || 'off'}`,
    `overviewExpanded=${s.overviewExpanded}`,
    `indexPlaceholder=${s.indexPlaceholder || 'off'}`,
    `focused=${s.focused}`,
    `visibility=${s.visibility}`,
  ].join(' ');
}

export function updateUiDiag(
  patch: Partial<UiDiagState>,
  reason = 'change',
): void {
  let changed = false;
  for (const key of Object.keys(patch) as (keyof UiDiagState)[]) {
    const value = patch[key];
    if (value !== undefined && state[key] !== value) {
      Object.assign(state, { [key]: value });
      changed = true;
    }
  }
  if (changed) {
    logWebInfo('main', `[ui] ${reason} ${formatUiDiag()}`);
  }
}

export function startUiDiag(): void {
  state.focused = document.hasFocus();
  state.visibility = document.visibilityState;
  logWebInfo('main', `[ui] init ${formatUiDiag()}`);
  setInterval(() => {
    logWebInfo('main', `[ui] heartbeat ${formatUiDiag()}`);
  }, 60_000);

  window.addEventListener('focus', () => updateUiDiag({ focused: true }, 'focus'));
  window.addEventListener('blur', () => updateUiDiag({ focused: false }, 'blur'));
  document.addEventListener('visibilitychange', () => {
    updateUiDiag({ visibility: document.visibilityState }, 'visibility');
  });
}
