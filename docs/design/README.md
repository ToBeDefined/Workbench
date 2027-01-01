# `docs/design/` — 品牌标识、UI 设计稿与交互稿索引

> **现行版本（2026-12-30）**：**「经纬织梭 Loom W」品牌 + 「墨岩与琥珀 Graphite & Ember」视觉体系**，已同步落地到唯一的纯 Rust NSH 桌面客户端 `apps/desktop`。

## 1. 现行设计交付（从这里打开）

直接用浏览器（Chrome / Safari）双击打开即可，全部为**纯离线本地 HTML**（四份 v2 原型复用本地离线无障碍辅助文件 `assets/prototype-a11y.css` 与 `assets/prototype-a11y.js`，零 CDN、零外部网络请求）：

| 交付物 | 入口 | 包含内容 |
| --- | --- | --- |
| **高保真 UI 设计稿（HTML）** | [`workstation-v2-ui-design.html`](./workstation-v2-ui-design.html) | Logo 几何规范与留白、色彩/字体/圆角/动效令牌、按钮/状态/输入/Gate/轨道组件状态矩阵、7 张 1480×940 像素级界面设计稿（支持单张切换、全部展开、`#capture=N` 纯净导出模式） |
| **可点击交互稿（HTML 原型）** | [`workstation-v2-interactive.html`](./workstation-v2-interactive.html) | 状态机驱动原型：一键自动演示完整闭环、门禁批准/拒绝、远程 WSS 的 TOTP 提权弹窗（错误抖动反馈）、插话仲裁、跨 Harness 胶囊预览与交接、移动验证步骤与手机截图放大、真可输入终端、目录池并发互斥争抢演示、可拖拽独立多窗口、实时状态机标注抽屉 |
> 主题色提供 **3 款白肤 + 4 款暗肤共 7 套**：交互稿顶部有「白肤 / 暗肤」两组胶囊一键切换，也支持 `?theme=porcelain` / `ivory` / `frost`（白肤）或 `glacier` / `monochrome` / `copper` / `violet`（暗肤）参数直达；设计稿在「2 · 主题色设计系统」章节可一键给 7 张大设计稿换任意一套主题预览。

| **设计规范与交互规格文档** | [`workstation-v2-design-system.md`](./workstation-v2-design-system.md) | 品牌比稿取舍与几何参数、图标生成脚本用法、完整 Hex/Rust 令牌对照表、Pipeline 四阶段状态映射表、各组件解剖规范、6 大核心交互流程、键盘地图与无障碍规范、自检命令 |
| **工作流编排工坊设计与交互稿（HTML）** | [`workflow-studio-design.html`](./workflow-studio-design.html) | 动态工作流复查核销 + 模板/版本/草稿持久化 + 三栏可视化编排画布交互原型（支持 `?selftest=1` 自检） |
| **分层架构与数据交互设计稿（HTML）** | [`layered-architecture-data-flow.html`](./layered-architecture-data-flow.html) | UI / 逻辑 / 数据分离专题：交互式四层与 Cargo Crate 浏览器、MVI 单向数据流图、慢网络在途保存竞态对比器、`merge3` 三方合并与误删对比器、Patch 三态 / DomainError / Outbox / 状态派生契约实验台、多窗口 Session 弹窗隔离演示、Phase 0–3 迁移与守护规则；`?selftest=1` 跑 2 万组随机序列自检，支持 `?theme=porcelain`、`?only=<sectionId>` 单区块直达 |

### 图片与资产目录

- **品牌资产**：[`./brand/`](./brand/)
  - `brand-preview.png`（品牌速览图）
  - `logo-mark.svg` / `logo-mark-on-tile.svg`（裸标志 / 带底标志）
  - `logo-mark-mono-light.svg` / `logo-mark-mono-dark.svg`（单色版）
  - `logo-lockup.svg`（横向组合标）/ `app-icon.svg`（1024 图标母版）
- **设计稿与交互稿 PNG 预览**：[`./ui-previews-v2/`](./ui-previews-v2/)（7 张静态像素稿 + 3 张交互状态预览，GitHub 上直接点开就能看）。
- **原生七套主题色实像素画廊（含白肤）**：[`../screenshots/nsh/themes/index.html`](../screenshots/nsh/themes/index.html)（3 款白肤 + 4 款暗肤共 12 张原生实拍，含白肤原生浅色 Diff 与浅色选择器弹窗；对比拼图在 `ui-previews-v2/theme-light-comparison.png` 与 `theme-comparison.png`）。
- **原生 Rust 客户端真实像素截图（37 张主图 + 12 张主题图，含动态 DAG 在线增删、Workflow Studio 编排与多窗口弹窗归属隔离实拍）**：[`../screenshots/nsh/gallery.html`](../screenshots/nsh/gallery.html) — 由 NSH 离屏 AppKit 测试器对真实 `workstation-server` 渲染，用于核对「设计稿 = 实现」。
- **运行时图标（打进 `.app` 的资源）**：位于 [`../../apps/desktop/assets/`](../../apps/desktop/assets/)（`AppIcon.icns`、`AppIcon.png`、`AppIcon-512.png`、NSH 专用实色 SVG）。重生成命令：`swift apps/desktop/scripts/render-brand-icons.swift`。

### HTML 内的 `<script>` 说明

v2 的四份 HTML 原型内联了浏览器交互脚本，并共用 `docs/design/assets/prototype-a11y.css` 与 `docs/design/assets/prototype-a11y.js` 提供离线键盘导航、焦点环与对话框焦点管理，仅用于本地文档展示与交互状态机演示。它们**只存在于 `docs/design/` 的本地 HTML 文档里**，不编译、不打包进 `.app`，与产品运行时（纯 Rust）完全无关。

---

## 2. 历史方案归档（保留仅供追溯演进，**勿当现行规范**）

- **MyGo（Go）桌面客户端时期界面稿**（MyGo 已被 NSH 取代并删除）：
  - `ui-gallery.html` 与 `ui-previews/*.png`（MyGo `ui.Tester` 渲染的 11 张旧图）
  - `task-first-ui-design.md`（MyGo 时代「任务第一维度」初版规范）、`mygo-native-ui-design-system.md`（更早的十分区导航规范）
  - `assets/`（当时的 CSS/字体/JS 静态资源）
- **早期 TypeScript / Tern 阶段 HTML 流程图与交互设想**：`index.html` 与 `assets/js/*.js`（已在 `.gitattributes` 标记 `linguist-vendored`）。
- **真机移动验证截图证据（仍为有效验证证据）**：[`./evidence/live-mobile-2026-12-30/`](./evidence/live-mobile-2026-12-30/)（真实 iOS / Android 模拟器验证截图与 JSON 结果）。

现行架构请以 `docs/architecture/nsh-desktop-client-implementation.md` 和根目录 `README.md` 为准。
