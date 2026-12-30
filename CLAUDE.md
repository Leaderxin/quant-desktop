# CLAUDE.md

本文件只记「代码里看不出来、踩过会再踩」的约定、操作步骤与坑。历史与取舍过程写在代码注释或提交信息里，不在这里复述。

## Build & Run

```bash
npm ci                      # 确定性安装
npm run tauri dev           # Vite + Tauri 开发模式
npm run tauri:build         # 生产构建（updater 产物需要签名变量，见下）
node scripts/build.mjs      # 跨平台构建 + 本地代理自动探测（Clash/V2Ray 常见端口）
npx vue-tsc --noEmit        # 前端类型检查
npm test                    # vitest；npm run test:watch 监听
cargo build --manifest-path src-tauri/Cargo.toml
```

生产构建的签名变量：

```powershell
$env:TAURI_SIGNING_PRIVATE_KEY = Get-Content "$env:USERPROFILE\.tauri\quant-desktop.key"
$env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = "your-password"
```

测试约定：

- **只 mock Tauri 边界**（`@tauri-apps/api/*` 的 `invoke`/`listen`/`emit`）。Pinia 与 store 用真的 —— 被钉的行为就是 store 自己的。需要 `document` 的 spec 在文件头加 `// @vitest-environment happy-dom`，不切全局环境。
- **组件测不了的纯逻辑抽到 `src/utils/`**：`dragSort`、`paging`、`watchGroups`、`minuteBars`、`minuteAxis`、`theme`、`webLog`、`holding`、`columnWidths` 都是这么来的。

重点 spec（其余 spec 覆盖解析兜底、格式、拖拽落点等，细节读 spec 本身）：

- `stores/watchlist.spec.ts` — IPC 参数拼写（Rust snake_case / JS camelCase，拼错只表现为反序列化失败）、派生顺序与悬空 id。
- `utils/csv.spec.ts` — 行号按物理行；与 Excel 网格共用 `mapWatchlistRows`；UTF-8 严格优先、失败才退 GBK。
- `stores/market.spec.ts` — 刷新并发：过期响应不落地、in-flight 与切时段交错。
- `utils/hotkey.spec.ts` — 裸键/只带 Shift 的组合不得当热键，修饰键顺序两端一致。
- `composables/useTickerWindowHeight.spec.ts` — 行情条并发改高只补偿一次。
- `composables/useChart.spec.ts` — 切股/切周期后旧 forward 响应被代次丢弃，不会 prepend 到新标的；同一标的的 forward 仍正常回调；forward 只回传新增 bar，分钟 K 不声明还有更早数据，加载失败后不再前向翻页。
- `utils/tickerSparkline.spec.ts` — 早盘/全天横轴与两种画法的绘制指令。

不覆盖，别把缺席当疏漏：Vue 组件渲染（无 `@vue/test-utils`）、拖拽 DOM 事件（只测落点算术）、纯视觉（配色、间距、图标）。`cargo test` 覆盖 Rust 侧（响应解析、时段、搜索与导入匹配、分组归属/迁移、日志工具、行情条位置边界）；`vue-tsc` 负责类型；暂无 lint 命令。

## Git 提交信息

提交信息中**不要出现 "Claude" 字眼** —— 包括 `Co-Authored-By: Claude`、`Generated with Claude Code` 之类的工具署名尾注。提交历史面向仓库读者，工具来源只是噪音；把改了什么、为什么改写清楚即可。

## Architecture

QuantDesktop 是监控 A 股的 Tauri 2 桌面应用：两个独立 webview 窗口、SQLite 后端、可切换的数据源适配器。

### 两个窗口

| 窗口 | Label | 入口 | 配置 |
|------|-------|------|------|
| 主界面 | `main` | `index.html` → `src/main.ts` | 1388×1009，启动隐藏，关闭即隐藏到托盘，位置/大小存库 |
| 行情条 | `ticker` | `ticker.html` → `src/ticker.ts` | 220×40（高度按内容测量），置顶、无边框、默认右下角、不进任务栏 |

[vite.config.ts](vite.config.ts) 配了两个 Rollup 入口；两个窗口各自挂一个 Vue app、各自一个 Pinia 实例，store 与 composable 通过 import 共用。

CSP 必须放行 `connect-src 'self' ipc: http://ipc.localhost`（Windows 走 `http://ipc.localhost`，其余平台 `ipc:`）；缺了它每次 invoke 都会先 fetch 失败再退回 postMessage，日志里成串 `IPC custom protocol failed`。

### Linux 启动后端：Wayland 会话自动切 XWayland

行情条的「始终置顶」靠 GTK `keep_above`，而 Wayland 没有对应协议（置顶是合成器权力），所以只能走 XWayland。[linux_backend.rs](src-tauri/src/linux_backend.rs) 在 `run()` 的**第一句**（GTK 初始化之前）检测会话，必要时带 `GDK_BACKEND=x11,wayland` 重新 `exec` 自己（替换进程映像，不双开）—— 图标、自启、终端三条路径因此一致；已设 `GDK_BACKEND` 的启动环境仍被尊重。

- **必须是候选列表 `x11,wayland`，不能写单值 `x11`**：socket 存在不等于授权可用，自启缺 `XAUTHORITY` 时 GTK 连不上 X 会直接退出，而 `exec` 已替换进程映像、没有第二次机会；GDK 按序回退到 Wayland。
- 没有 XWayland 时留在 Wayland（置顶失效但能启动）；`QUANT_BACKEND=x11|wayland` 可手动覆盖，`wayland` 会清掉启动器留下的 `GDK_BACKEND`；`QUANT_BACKEND_REEXEC=1` 防重入。
- 自启环境常缺 `XAUTHORITY`，模块会尽力扫 `$XDG_RUNTIME_DIR/.mutter-Xwaylandauth*`；真正的兜底是上面的候选列表。
- 启动日志有一行 `启动后端: … | 会话 … | QUANT_BACKEND=auto | 原因`；exec 失败会记「已退回」。该模块只在 Linux 编译，由 CI 的 `backend-linux` job 覆盖（Windows 的 cargo test 看不到）。
- 渲染排查日志在 [linux_diag.rs](src-tauri/src/linux_diag.rs)：启动时记 `[linux-diag]` 环境快照（WebKitGTK 版本、实际 GDK 后端/rgba_visual、`WEBKIT_*` 覆盖变量、`/sys/class/drm` 驱动与 `gpu_busy_percent`、`/dev/dri/renderD*` 可打开性、两个窗口可见性/焦点/尺寸/缩放与行情条透明设置），之后每 60s 汇总一条 GPU 采样（带主窗口/行情条焦点与尺寸、进程 RSS；峰值 <10% 落 debug），同时扫描 `/proc/*/fdinfo` 的 `drm-client-id` + `drm-engine-*` 记一条 `gpu-clients` 归因（各进程 GPU 引擎时间与占比）。前端 [uiDiag.ts](src/utils/uiDiag.ts) 在主窗口同步记 `[ui]` 状态变化与 60s heartbeat（当前视图、打开的个股/指数详情、概览是否展开、指数占位原因、窗口焦点/可见性）。只读探测，不改变渲染行为。
- 附带好处：X11 下 `outer_position()` 有真实坐标，`ticker_x/ticker_y` 位置记忆才生效。

为什么不做原生 Wayland 置顶（协议缺失、Mutter 不实现 layer-shell、各桌面方案）的完整调研与对照表见 [linux_backend.rs](src-tauri/src/linux_backend.rs) 的模块文档，别再重复调研。

### Rust 后端（`src-tauri/src/`）

**`lib.rs`** — 应用装配：开库、注册数据源（腾讯默认，新浪备用）、恢复报价缓存、起后台 `Scheduler`、建托盘（左键显示/隐藏、右键 显示 / 行情条 / — / 检查更新 / 设置 / 退出）、注册全部 IPC、初始化 updater。主窗口的 `CloseRequested` 被拦成隐藏。

- 启动路径上**不要做串行网络等待**：`detect_and_set_proxy` 的 7 个本地端口必须并行、超时 ≤150ms（Win10 上端口被静默丢弃时，串行的 1s 超时会逐个等满）。它与 `Scheduler::spawn` 都在 `main.show()` 之后，但必须「先探测、后调度器」。共享行情 client 用 `.no_proxy()` 且必须惰性获取 —— **适配器不要在构造时初始化它**。

三个必须单点实现的窗口 helper（托盘与设置页共用，各写一份必漂）：

- `set_ticker_visible(app, db, visible)`：显示时依次 show → 置顶 / 隐藏任务栏 / `WS_EX_TOOLWINDOW` / 还原位置，并持久化 `ticker_visible`。**顺序不能反**：`set_skip_taskbar` 走 `ITaskbarList::DeleteTab`，窗口必须已经真正显示过才生效；`WS_EX_TOOLWINDOW` 也必须在 show/置顶之后 —— tao 每次改窗口标志都会按自己的 flag 集合重写 `GWL_EXSTYLE`，先加的会被抹掉，建窗时带的 `WS_EX_APPWINDOW` 也要一并清掉。漏掉这层的症状不是启动时能看出来，而是 Explorer 重启后行情条回到任务栏、还能被右键「关闭窗口」连带关掉。
- `set_ticker_size(window, w, h)`：**行情条所有改尺寸的路径都必须走它**（启动、`set_ticker_visible`、前端按内容量出的高度）。三步都有坑：先清 min/max 提示（Linux/GTK 会把非 resizable 窗口的提示钉成建窗时的值，不清就收不回内容高度，底部永久多一截）→ 改尺寸 → 把新尺寸钉回 min/max（WM 见 min==max 才不给缩放手柄；只靠 `set_resizable(false)` 挡不住 GNOME/Mutter 的缩放手势）。前端因此**没有** `core:window:allow-set-size` 权限，绕过命令改不动尺寸。
- `show_main_window(app)`：`show()` 之后必须 `unminimize()` —— Windows 的 `SW_SHOW` 不会退出最小化，用户只看到任务栏图标闪一下。托盘左键还要判 `is_minimized()`：最小化窗口在 Win32 眼里仍是 `WS_VISIBLE`，只判 `is_visible()` 会把想叫回来的窗口又藏起来。托盘的「设置」在显示窗口后还要 `emit("open-settings")`（webview 常驻，隐藏时也收得到）。
- `set_app_theme(app, theme)`：参数是**模式**（`dark`/`light`/`system`），不是解析后的主题。`system` 在 Windows/macOS 必须传 `None` 给 tao，否则会钉死 `prefers-color-scheme`；**Linux 例外**：tao 把 `None` 实现成强制浅色，必须先用 `linux_portal_theme()` 读 portal 再 `set_theme(Some(...))`，先解 pin 会闪白（机制与 #37 见代码注释）。启动那次必须先于 `main.show()`；只作用于 `main`。
- 行情条位置边界：`window_bounds::restore_ticker_position` 用于启动/显示，`clamp_and_save` 只由去抖 worker 调用；规则见「窗口位置」，不要各自读 `ticker_x/ticker_y`。

**`domain/mod.rs`** — IPC 数据类型，对应 [src/types/index.ts](src/types/index.ts)：`Quote`、`IndexQuote`、`Depth`/`Level`、`MinuteData`、`KLineData`、`StockBrief`、`Market`（CN/HK/US）。

**`db/mod.rs`** — SQLite（rusqlite bundled），五张表：`watchlist` / `watch_groups` / `watch_group_members` / `settings` / `quote_cache`。

- 路径由 `dirs::data_dir()/quant-desktop` 决定，**不来自** Tauri `identifier`；Windows 实为 `%APPDATA%\quant-desktop`。便携模式（exe 旁有 `portable.dat`）用 `<exe_dir>/data`。Store(MSIX) 构建仍解析 `%APPDATA%`，由文件系统虚拟化重定向到包私有目录 —— 与 NSIS/便携版数据分离、卸载即删。启动日志会打印 `Data directory: ... (portable: ...)`。
- 建表与默认设置在首次打开时完成；`init_defaults()` 只在键不存在时写入，用户改动跨重启保留。
- 迁移在每次 `Database::open()` 都跑，必须保持幂等。

**自选是多分组（标签式）归属**：`watchlist` 是全局池（`UNIQUE(code, market)`），`ticker_enabled`/`ticker_order` 在池上（行情条是跨分组扁平列表）；`cost_price`/`shares`（可空，持仓成本价与股数）也在池上，跨分组共用一份；`watch_group_members` 是 (group, stock) 多对多并带**组内** `sort_order`。1.5.x 的全局 `sort_order` 列留在表里但不再读写（删列要重建表）。老库升级时 `migrate_holding_columns` 一次性把 `holding`/`pnl` 追加到 `watchlist_columns`（标记 `holding_columns_migrated`，用户之后隐藏不会再加回）。

| 场景 | 行为 |
|------|------|
| 加入已在其它分组的股票 | 追加目标分组，不移动 |
| 加入已在同组的股票 | 无操作；保留原组内位置 |
| 从分组移除 | 若是它**唯一**的分组，股票一并删除（`remove_watch_from_group` 返回 `true`） |
| `set_watch_groups` 传空列表 | 拒绝；全不勾是易误触，静默删数据代价太大。彻底删除走 `remove_watch` |
| 删除分组 | 只删归属；孤儿并入兜底分组，仍在其它分组的不动；最后一个分组不可删 |
| 重命名分组 | 拒绝空名、超长、重名 |

迁移用 `groups_migrated` 标记而不是「关联表是否为空」：用户可能合法地清空所有分组的成员而池里仍有行，空表检查会在下次启动重新播种。老数据按旧全局 `sort_order` 填入组内顺序，并回填 `ticker_order`。

**`datasource/`** — `DataSource` trait：`fetch_realtime` / `fetch_indices` / `search` / `fetch_depth` / `fetch_minute_data` / `fetch_kline` / `health_check`。`DataSourceManager` 持有适配器注册表与 active 名，切换时用 `tokio::sync::Notify` 唤醒调度器立即刷新。

- `INDEX_CODES` 是 16 个宽基指数的**候选池**，每轮一次性批量拉取，前端按 `index_codes` 过滤排序 —— 这样设置里勾选后立刻显示，不用等下一轮（交易中 2s，休市最长 30s）。`INDEX_POOL_NAMES` 是设置页用的名称表；新增代码必须**同时**在腾讯与新浪上验证。
- 量/额归一：个股原始单位是手、万元，进共享管道前 `normalize_volume(×100)`、`normalize_turnover(×10000)` 转成股、元。
- 涨跌额只保留到 4 位压浮点噪声，**不能截到分**：ETF/LOF/可转债的最小变动价位是 0.001，截断后前端拿不到 0.013；显示精度由前端 `getQuotePrecision` 按标的类别决定（ETF/LOF 固定 3 位，其余值自适配）。
- `sina.rs`（备用）：GBK、`var hq_str_`。指数必须用**股票格式**接口（不带 `s_` 前缀）——紧凑格式对 `s_sz399006` 的量额是错的；上证指数成交额在所有格式下都只有 1/100，需 `saturating_mul(100)`；指数数据已是股/元，不再乘。搜索只认精确代码；深度借腾讯；分时/K 线走 `money.finance.sina.com.cn`。
- `tencent.rs`（默认）：GBK、`v_sh600519=` + `~` 分隔；分时 `ifzq.gtimg.cn`、K 线 `web.ifzq.gtimg.cn`、深度取内嵌字段（位置 9–28）。
- `market_clock.rs`：`MarketSession`（PreOpen/MorningTrade/LunchBreak/AfternoonTrade/Closed，含周末）。`recommended_interval()`：交易 2s、盘前 5s、午休 10s、休市 30s；概览另用 `overview_interval()`。

**`hotkey.rs`** — 全局老板键（按下只隐藏主窗口，不动行情条、不改设置）。注册放在 Rust 侧，因为要响应时应用没有任何焦点。

- `apply(app, accelerator)` 是唯一注册入口，空串 = 不设；**先 `unregister_all()` 再注册**，否则旧键会继续响应且设置页上看不到。
- `set_boss_key` 先注册成功再落库；注册失败与落库失败都回滚旧键（前者会先注销全部，不回滚就把原来能用的键也弄丢；后者会让系统与库不一致）。
- 启动时 `register_from_db` 读库注册，失败只记 warning，不拦启动。
- 加速键词表是 global-hotkey 的 `Code` 名，与 `KeyboardEvent.code` 基本一致，前端直接取 `e.code`；两端各写一份由 [src/utils/hotkey.ts](src/utils/hotkey.ts) 与 spec 对齐。插件钉 `~2.3`（2.4 起要求 tauri ^2.12）。

**`cache/mod.rs`** — `QuoteCache`：内存 `HashMap` + SQLite 双写，启动时 `restore_from_db()`。`Scheduler` 按会话跑自适应状态机：

| 状态 | 触发 | 间隔 |
|------|------|------|
| Probing（3×2s） | 进入早/午盘 | 2s |
| Normal | 探测到价格变化 | `market_clock` 基准（2s） |
| Idle | 连续 10 次无变化 / 节假日 | 30s |

调度器按市场分组批量拉报价、更新缓存，发 `quotes-updated` / `indices-updated` / `market-session-changed`；数据源切换有单独的 wakeup 监听。抓取失败回退缓存；Closed 时段优先用缓存。

**`commands/`** — IPC 处理函数，全部在 `lib.rs` 注册：

- `quote.rs` — `get_quotes`/`get_indices` 读缓存；`get_depth`/`get_intraday`/`get_kline` 走活跃源，分时与 K 线在活跃源失败/数据不足时回退备用源。日/周/月 K 最新一根缺今天时（新浪盘中不含当天柱、或回退新浪），用同一数据源的实时报价合成当天柱补进序列（`fetch_today_bar` 校验报价自带交易日等于北京今天；周/月 K 同周期就地合并，历史翻页 `end_date` 请求不补）；回退源记 info 日志。前端 K 线日期由 [klineTime.ts](src/utils/klineTime.ts) 按本机时区构造时间戳，不用 `new Date("YYYY-MM-DD")`（UTC 解析会让 UTC 以西时区显示前移一天）。
- `watchlist.rs` — `get_watchlist` 一次返回 `WatchlistSnapshot { items, groups, default_group_id }`，`groups[].watch_ids` 带有序成员，切分组是纯本地过滤。池/归属/组内排序/分组/行情条范围各组命令见文件；组内排序一律按 `(group_id, watch_id)` 定位。写操作后发 `watchlist-changed`。
- `settings.rs` — 键值读写、老板键、切数据源（**先落库再切**，否则重启会回退）、数据源与指数池列表、便携/商店标志。
- `autostart.rs` — 非商店版走 registry Run key；Store 版走 StartupTask WinRT。
- `window.rs` — 三个窗口 helper 的 IPC 包装。
- `import.rs` — 自选导入：一次 IPC 完成匹配 + 落库 + 逐行结果（`added`/`exists`/`failed`），只发一次 `watchlist-changed`。模板是 xlsx（表头要底色、代码列设为文本，`000001` 不被 Excel 吃掉前导零）；`.xlsx/.xls` 由后端拆网格，CSV 由前端解析，**两者共用 `mapWatchlistRows`**。匹配只认完全相等：代码优先、名称兜底；代码命中多只（沪深同号）时用名称再筛；不足 6 位的纯数字按左补零**但必须由名称证实**，否则报「不足 6 位」，且搜索关键字用名称。`exists` 按**导入前**快照判断。逐行搜索限 6 并发，单次上限 500 行。
- `market.rs` — 市场概览。`top_n` 后端再夹一次（IPC 参数不能假定已校验）。行业榜先**合并同名板块**再截取（东财 `m:90+t:2` 混了申万各级，「白酒Ⅱ/Ⅲ」成分相同）；概念榜过滤 = 代码表（风格/指数/资金/业绩各期）+ 名字规则（业绩预告、持仓、风格），后者不可省 —— 东财每季新开板块。`turnover_delta` 必须**同源同时刻**（今日与昨日曲线都取腾讯分时），混用两家口径的误差与真实增减同量级；拿不到给 `null`（面板隐藏），不给 0。
- `updater.rs` — 更新检查/安装；交易时段抑制提示；Store 版运行时早退（命令仍注册）。
- `log.rs` — `log_event`，前端日志落盘。

### Frontend（`src/`）

**Stores（Pinia）**
- `quote.ts` — 监听行情事件，`Map<"market:code", Quote>` 做 O(1) 查找；`indices` 存整个候选池，`IndexBar` 按设置过滤排序。
- `watchlist.ts` — 只存快照，其余全部本地派生（`activeGroup`/`visibleItems`/`tickerItems`）。写操作一律「一次 IPC + 重拉快照」，不做乐观更新 —— 归属、顺序、孤儿处理都在后端，猜会漂；唯一例外是 `setTickerEnabled` 先翻本地再同步。
- `settings.ts` — 键值表 + 全部派生为 `computed`（单一口径）。**主题是三态**：库里的 `themeMode` ∈ `system`/`dark`/`light`，窗口用的 `theme` 只会是 `dark`/`light`。`theme` 变 → 立即落 `<html data-theme>`（`immediate`，首帧前就位）；`themeMode` 变 → 先把**模式**交原生层，**再**重读 `matchMedia`（顺序反了读到的是被钉的值）；系统主题变化只在 `system` 下采纳。`setSetting` 广播 `settings-changed`，ticker 用 `applyRemoteSetting` 就地更新且**不回写不重播**。
- `updater.ts` — 更新状态机，监听后端事件。

**`utils/prefs.ts`** — 设置值域与解析。所有值都是字符串，结构化值存 JSON；每个 parser 都回退到可用默认值而不抛错。`ALL_COLUMNS` 是列的唯一清单，`parseColumns` 会补回被坏配置弄丢的 `code`/`name`。

**`utils/webLog.ts`** — 前端日志桥（见 Logging）。

**组件地图** — `AppLayout` 之下两块：设置页（`components/settings/`，覆盖式整页，`KeepAlive` 保留分区状态，`v-if` 卸载看盘界面以停轮询并在返回时重建自选表）；看盘界面 `TopBar` / `IndexBar` / `MarketOverviewPanel` / `WatchlistTable`（含 `GroupTabs`、添加/删除/导入弹框、`GroupPicker`）/ `StockDetail`（分时/K 线/深度/摘要）/ `StatusBar`。不要在这里维护完整层级树 —— 代码即地图。

- 设置页共用原语：`SettingsRow`（标签 + 常驻说明，不靠 placeholder）、`SegmentedControl`（与 `ChartSwitcher`、概览方向同一套视觉）、`DragSortList`（拖拽 + `Alt+↑/↓` + 行内按钮）。开关用 `NSwitch size="small"`，下拉用 `NSelect size="small"`（原生 `<select>` 的展开列表不跟主题）。共用样式在 [settings.css](src/assets/styles/settings.css)，以 `.settings-page` 为祖先。
- 分组删除确认（[DeleteGroupDialog.vue](src/components/watchlist/DeleteGroupDialog.vue)）：两份名单逐只列名称 + 代码；孤儿并入**展示顺序里第一个别的分组**（不能取 `defaultGroupId`，被删的恰是默认分组时那正是它自己；与后端 fallback 规则一致）；最后一个分组时菜单项禁用。
- 自选删除确认（[DeleteStockDialog.vue](src/components/watchlist/DeleteStockDialog.vue)）：列出会从哪些分组消失。只剩一个分组时「从本组移除」与「删除自选」等价，菜单里只留后者。两个确认框共用 [ConfirmDialog.vue](src/components/common/ConfirmDialog.vue) 外壳（默认焦点在「取消」）。
- 分组标签栏（[GroupTabs.vue](src/components/watchlist/GroupTabs.vue)）：滚动条隐藏，但可滚动提示不能省 —— 纵向滚轮转横向、两侧渐隐 + 箭头按钮、当前分组自动滚入视野；「新建分组」固定在滚动区外。只留 `overflow-x: auto` 会把溢出内容变成鼠标用户看不见也滚不到的死角。
- 行情条（`TickerBar`）：跨分组按 `ticker_order` 轮播，每屏 `ticker_items_per_page` 条、按 `ticker_rotate_seconds`（默认 3 秒）翻页，悬停暂停，点击恢复主窗口（受 `ticker_click_wakes` 控制）；只播 `ticker_enabled`；`watchlist-changed` 触发重拉。挂图时每行是「左列上下两行（名称 / 价格+涨跌）| 右侧 88×30 迷你分时」；`ticker_chart_mode` 默认关，关掉时左列退回 `display: contents`，行恢复一行三段的紧凑高度。迷你分时横轴 09:30–15:00（早盘只铺 09:30–11:30，11:30 后切全天；画的是上一交易日时按全天），`axis` 画法下早盘两个端点刻度、11:30 后三个。**绘制本体是 `utils/tickerSparkline` 的 `paintTickerSparkline`，设置页 `SparklinePreview` 也用它** —— 各画一份会漂成「设置里看着对、实际不是那样」。尺寸/坐标只认 `SPARKLINE_*` 常量；缓存/在途请求/重试下限必须放 composable 的**模块作用域**（翻页会重建整批行）。透明背景由 `body.ticker-transparent` 控制，底板/圆角/阴影**一起**去掉；窗口在 `tauri.conf.json` 开了 `transparent: true`。
- 详情面板高度必须是**确定值**（按视口 clamp），图表容器 `flex: 1` 填满剩余空间；`chart.css` 里**不要给图区写死高度** —— 1080p @150% 这类矮窗口会把副图顶出容器、被 `.main-content` 的 `overflow: hidden` 裁掉。详情与设置页用 `defineAsyncComponent` 懒加载；**StockDetail 与 IndexDetail 两个入口必须同时异步**，否则 klinecharts 会经静态链回到首屏。
- Composables：`useTauriEvent`（生命周期包装）、`useTheme`、`useChart`（分时/K 线共用）、`useUpdateCheck`（交易时段抑制）。
- Styles：`variables.css`（设计令牌；涨跌配色的 `[data-color-scheme="us"]` 必须放在两个主题块之后，浅色变体用复合选择器提高特异性；派生 `-bg`/`-bar` 必须跟着主色换）、`dark.css`（滚动条）、`chart.css`、`settings.css`、`buttons.css`（弹框按钮 `.btn`/`.btn-ghost`/`.btn-danger`，28px，确认框与导入框共用）。

### Data flow 与事件

```
DataSource → Scheduler → QuoteCache（内存 + SQLite）
  → emit quotes-updated / indices-updated / market-session-changed
    → Pinia stores → Vue 组件（主窗口 + 行情条）
```

按需请求：深度 3s、分时 5s、日 K 30s、周/月 K 60s。分时/K 线的关键约束（日期来自数据而非本机时钟、以 UTC+8 墙钟过滤未来 bar、网格按会话固定、composable 自己注册卸载）见 [minuteBars.ts](src/utils/minuteBars.ts)、[minuteAxis.ts](src/utils/minuteAxis.ts)、[useMinuteChart.ts](src/composables/useMinuteChart.ts) 的注释与 spec。分时均价必须前端按成交量累计 VWAP（`cumulativeAvgPrices`）—— 后端 `MinuteData.avg_price` 填的是 bar 开盘价，不能直接画；成交量是独立 `VOL` 副图（`calcParams: []` 只留量柱），高度与 K 线共用 28%/48–80px 规则。

自选写操作：`invoke` → Rust → SQLite → 前端重拉；每个影响自选的命令都发 `watchlist-changed`，行情条靠它同步。数据源切换走 `Notify` 立即刷新。

跨窗口设置：`setSetting` 写库并广播 `settings-changed`；ticker 直接 `applyRemoteSetting`，**不得回广播**（会来回弹）。`datasource-changed` 单独一条，因为它还有每窗口的副作用。主题不需要专线：两个窗口各自用本窗口的 `matchMedia` 解析 —— ticker 的窗口没被钉过，读到的是系统真值。

K 线：蜡烛按 `compareRule: 'previous_close'`（红涨绿跌灰平），wick 颜色显式对齐，底部是带 MA5/10/20 的 `VOL`。切股/切周期时主请求由 `AbortController` 丢弃，forward/增量由 `dataEpoch` 丢弃 —— 图表实例与 `allData` 跨标的复用，旧响应的 prepend 会让新标的的图上多出一段旧历史。分钟 K 不做前向翻页（mkline 的 `end_date` 不生效，返回的仍是最近一段）；forward 只把去重后的 bar 交给图表，否则 prepend 会叠出重复段。

### Logging

日志与数据库同目录：`%APPDATA%\quant-desktop\quant-desktop.log`（便携模式 `<exe_dir>/data/`）。

- **本机时区**；**追加写 + 2MB 轮转**（启动与运行期都检查，改名 `.log.1`）；级别由 `QUANT_LOG` 覆盖（默认 info）；panic hook 落一条 error（release 是 GUI，stderr 不可见）。
- 前端经 `log_event` 落同一份文件，前缀 `[web] [main|ticker]`；[bootstrapLog.ts](src/bootstrapLog.ts) 必须排在 App / TickerBar 的 import 之前（静态 import 先求值整张依赖图）。捕获 `console.error/warn`、`window.onerror`、`unhandledrejection`；同一句 5 秒内只转发一次，单条封顶 4000 字符。
- 高频轮询失败一律 `logging::warn_throttled`（同 key 5 分钟一条，抑制的仍在 debug）；跨窗口事件走 `events::emit_or_warn`；自选写库失败 warn、破坏性操作 info、导入每次一行汇总。
- 设置页「关于」里的「导出日志」走 `export_logs`（[commands/log.rs](src-tauri/src/commands/log.rs)）：前端 `save()` 选路径，后端把 `quant-desktop.log` 与 `.log.1` 打成一个 stored zip 并附 `export-info.txt`。zip 格式手写（CRC-32 + 本地头/中央目录/EOCD），**不要**加 `zip` 依赖 —— zip 9 默认 features 会要求 `aes ^0.9` 预发布版，当前 lockfile 解析不了；日志导出也不含数据库/自选数据。

### 默认设置

由 `db::init_defaults()` 写入；前端镜像在 [settings.ts](src/stores/settings.ts) 与 [prefs.ts](src/utils/prefs.ts)。只在键不存在时写入，复杂值存 JSON。

| Key | 默认 | 说明 |
|-----|------|------|
| `active_datasource` | `tencent` | 数据源 |
| `theme` | `system` | `system` 跟随系统（Windows「默认应用模式」）/`dark`/`light` 显式。首启默认跟随系统：透明行情条的文字要与桌面深浅一致才可读 |
| `ticker_visible` | `1` | 行情条可见性（托盘与设置页都持久化） |
| `auto_launch` | `false` | 开机自启 |
| `index_codes` | 原始 7 个 | JSON 数组，顺序即指数条从左到右 |
| `market_overview_visible` | `1` | `0` 时整块概览不发请求 |
| `sector_top_n` | `5` | 榜单条数；界面只给 5/10，后端仍按 `clamp_top_n` 夹到 1–50 |
| `ticker_transparent` | `0` | 透明背景 |
| `ticker_click_wakes` | `1` | 点击行情条是否唤醒主界面。关闭后只是纯展示，恢复主界面走托盘或老板键（初始化失败时的「点击重试」不受它影响） |
| `ticker_items_per_page` | `2` | 每屏条数 1–10（预设到 4 + 自定义）；上限也就是行情条最大高度 |
| `ticker_rotate_seconds` | `3` | 轮播间隔秒数 1–60（预设 3/5/10 + 自定义）；改值后行情条重建定时器 |
| `ticker_chart_mode` | `off` | 迷你分时线开关：`off`/`on`，默认关；旧值 `price`/`limit`/`both` 按开处理 |
| `ticker_chart_style` | `axis` | `axis` 带 x 轴线与刻度 / `plain` 纯曲线；高度固定 30px，切换不跳 |
| `ticker_keep_in_screen` | `1` | 行情条是否限制在显示器工作区内；关闭后允许拖出屏幕边缘（半隐藏/完全移出），位置照常记住。缺键按开处理 |
| `watchlist_columns` | 全部 10 列 | JSON 数组，顺序即列顺序，不含 `ticker_enabled` |
| `watchlist_default_sort` | `""` | JSON `{key, order}`，空 = 不自排 |
| `watchlist_column_widths` | `""` | JSON `{列key: 相对宽度}`，列头拖拽写入（其他列按比例联动，列表始终占满宽度），空 = 默认相对宽度（`utils/prefs` 的 `DEFAULT_COLUMN_WIDTHS`） |
| `color_scheme` | `cn` | `cn` 红涨绿跌 / `us` 反过来 |
| `boss_key` | `""` | 空 = 不注册任何全局热键 |

键名一律从 `db::keys` 取：裸字符串拼错不会编译失败，只会让 `get_setting` 返回 `None`、调用方静默用兜底值，症状是「这个设置永远不生效」。

`groups_migrated` **故意不在默认表里**：迁移靠它不存在来触发，给默认值会让迁移永不执行。

`sector_top_n` 的界面域（5/10）比库里（1–50）窄：老版本可能存过 8/20，分段控件匹配不上会显示「全都不选中」。`MarketSection` 挂载（且 `loaded` 为真）时归到最近档并写回；后端不跟着收窄（`clamp_top_n` 是 IPC 兜底，概念榜预取上限也按 1–50 推导）。行情条相反：预设之外的值就是「自定义」，必须原样读回。

以下测试把这张表和前端钉在一起：键名不可改（就是 wire format）、无重复键、`groups_migrated` 不是默认键、布尔只认 `"0"/"1"`、数字可解析。

两个刻意不是设置的东西：市场概览的刷新间隔不可配（节奏全由 `market_clock` + 自适应状态机决定）；行情条宽度固定 220 逻辑像素（高度按内容测量）。宽度只有两个落点：`datasource::TICKER_WIDTH` 与 `tauri.conf.json`；改尺寸走 `set_ticker_size`，配平见 `datasource` 注释。

### 窗口位置

主窗口的 `window_x`/`window_y`/`window_width`/`window_height` 在移动/缩放/关闭时写入 `settings`，下次启动按显示器边界校验后恢复。

行情条位置存 `ticker_x`/`ticker_y`（物理像素），由 [window_bounds.rs](src-tauri/src/window_bounds.rs) 单点管理：边界是**显示器工作区并集**（已扣除 Windows 任务栏 / macOS 菜单栏与 Dock / Linux 面板），判定是窗口矩形被并集完整覆盖，因此允许骑在相邻显示器交界上、但整条不会出界；混合 DPI 下按目标显示器的缩放换算物理尺寸。设置 `ticker_keep_in_screen` 关闭时，恢复与拖拽都不再钳制（位置仍照常落库），只在缺存档时落到主屏右下角；Win32 的 `WM_MOVING` 钩子靠 `MOVE_CLAMP_ENABLED` 随手设置切开关，因为原生回调里不能查库。恢复入口只有 `restore_ticker_position`（启动、显示、拔屏后下次显示；应用没有热插拔监听）；Windows 拖拽在 `WM_MOVING` 实时修正，macOS/Linux 在停止移动 200ms 后钳制，`Resized` 走同一套兜底（高度增长不会钻进任务栏）。原生 Wayland 无法设置窗口位置，钳制退化为 no-op。**不要**再按 `primary_monitor()` 或显示器矩形另写一份边界判断 —— 负坐标扩展屏与任务栏遮挡都会漏掉。

### 官网（`website/`）

独立静态站，发布在 <https://leaderxin.github.io/quant-desktop/>，不在 Vite 入口里、不参与 `npm run build`、不依赖 npm 包。应用内唯一入口是状态栏的 `SITE_URL`。

改完跑 **`npm run site:assets`**（资源复制 + 引用校验 + 顶栏一致性校验 + sitemap 生成）。截图、配色、SEO、内容页与图片管线的具体约束见 [website/CLAUDE.md](website/CLAUDE.md)。

## CI/CD

- [release.yml](.github/workflows/release.yml) — `v*` tag / 手动；三平台矩阵，产出 exe/msi/dmg/deb/AppImage。
- [ci.yml](.github/workflows/ci.yml) — push/PR：前端 `vue-tsc` + vitest；Windows job 跑 `cargo check`（default + `--features store`）与 `cargo test`；`backend-linux` job 编译并运行 Linux-only 的 `linux_backend` 用例。
- [pages.yml](.github/workflows/pages.yml) — 官网：`site-assets.mjs` 校验后发布；PR 只校验。
- [store-release.yml](.github/workflows/store-release.yml) — 手动 MSIX：`--features store` 构建后 `msiexec /a` + `makeappx` 重打包；`store` feature 关 updater、Windows 自启换 StartupTask。**任务栏图标**取自包资源而非 exe 内嵌图标（exe/msi 版没有包身份，所以正常）：必须带 `Square44x44Logo.targetsize-N_altform-unplated/lightunplated` 变体（`npm run msix:icons` 生成、产物提交）并由 `makepri` 编进 `resources.pri`，否则 Windows 按 plated 语义画一块底板，颜色取 `BackgroundColor`（`transparent` 会解析成系统强调色）。manifest 的图片路径不能带限定符；生成后必须回读 dump 确认 `AlternateForm-UNPLATED/LIGHTUNPLATED` 真在里面（空索引同样返回 0）。

## 依赖版本钉子

`tauri-plugin-dialog` 钉 `~2.7`、npm 侧 `@tauri-apps/plugin-dialog ~2.7.3` 且 `@tauri-apps/api ~2.11.0`（2.8 起要求 tauri ^2.12；`tauri build` 会核对两侧 major/minor，漂移直接挂）；`tauri-plugin-global-shortcut` 钉 `~2.3`（2.4 同理）。图标统一用 `@lucide/vue`（旧包 `lucide-vue-next` 已弃用）；图表用 klinecharts v10 beta。
