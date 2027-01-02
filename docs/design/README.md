# `docs/design/` — 品牌标识与设计资产索引

> **当前状态**：项目正在准备 **UI 视觉重新设计**。旧 v2 UI 视觉稿（HTML 高保真稿、交互原型、v2 视觉规范文档）及旧版 NSH UI 归档截图（含 `ui-previews-v2/`、`docs/screenshots/nsh/`）已从工作树清理退役，如需追溯可从 Git 历史恢复。

## 当前保留的设计与品牌资产

| 资产 | 路径 | 说明 |
| --- | --- | --- |
| **品牌矢量标识** | [`./brand/`](./brand/) | 「经纬织梭 Loom W」SVG 母版（`logo-mark.svg`、`logo-mark-on-tile.svg`、`logo-lockup.svg`、`app-icon.svg` 等）与品牌预览图；根 `README.md` 直接引用 |
| **运行时 App 图标** | [`../../apps/desktop/assets/`](../../apps/desktop/assets/) | 打进 `.app` 的 `AppIcon.icns` / `AppIcon.png` 与 UI-kit SVG；重生成命令：`swift apps/desktop/scripts/render-brand-icons.swift` |
| **跨端设计令牌事实源** | [`../../design-system/tokens.json`](../../design-system/tokens.json) | L0 令牌唯一来源，经 `python3 design-system/sync_tokens.py` 同步到 `workstation-ui-kit` 与 Tern CSS；视觉重设计后在此更新令牌 |
| **UI 控件库工程约束** | [`../standards/03-ui-design-system-and-component-kit.md`](../standards/03-ui-design-system-and-component-kit.md) | `TOK-*` / `UI-*` 四层设计体系（L0–L3）与 `workstation-ui-kit` 组件准入规范 |
| **分层架构与数据交互图（HTML）** | [`./layered-architecture-data-flow.html`](./layered-architecture-data-flow.html) | 架构分层浏览器、`merge3` 三方合并与竞态演示（架构模型可视化，非 UI 视觉稿；依赖 `assets/prototype-a11y.{css,js}`，支持 `?selftest=1`） |
| **架构图预览** | `./layered-architecture-preview.png` | 上述架构 HTML 的静态预览图 |
| **移动端模拟器验证证据** | [`../screenshots/mobile-live/`](../screenshots/mobile-live/) | 真实 iOS / Android 模拟器移动验证链路的实测截图与 JSON 结果（非产品 UI 设计稿） |

## 新设计稿与新版截图的归档约定

- 新版视觉设计稿与交互原型确定后，在本目录新增并在此文件中登记索引，避免与已退役的 v2 文件混淆。
- 运行时 UI 截图不在仓库内归档旧版快照：本地运行 `bash apps/desktop/scripts/verify-e2e.sh`（或 `make e2e`）会将实时截图输出到 `/tmp/workstation-nsh-gallery`（可用 `SHOTS_OUT` 指定目录）；CI 也会将该目录作为 `desktop-e2e-gallery` 构件上传。

`assets/prototype-a11y.css` 与 `assets/prototype-a11y.js` 仅供本地离线 HTML 可视化稿在浏览器中查看时使用，不编译、不打包进 `.app`。
