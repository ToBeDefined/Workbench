# `docs/design/` — 设计稿与离线可视化文档说明

本目录内容分三类，请区分现行界面与历史方案：

1. **现行 MyGo 原生桌面 App 真实渲染效果（当前生效）**：
   - 浏览器打开 [`./ui-gallery.html`](./ui-gallery.html)：10 个「任务第一维度」界面的真实像素截图画廊（由 MyGo `ui.Tester` 无窗口渲染，非 HTML 仿制界面），原图在 `./ui-previews/`。
   - 现行布局与视觉规范：[`./task-first-ui-design.md`](./task-first-ui-design.md)（任务为唯一第一维度、墨蓝 + 蓝强调色板、内联 Gate 横幅、无边框组件体系；替代 `mygo-native-ui-design-system.md` 的功能分区侧栏与信号青绿主色）。
2. **历史 HTML 流程图与交互设计稿（历史方案记录）**：
   - [`./index.html`](./index.html) 及 `assets/`（含 `assets/js/*.js`）是早期 TypeScript / Tern 方案阶段制作的静态浏览器交互设计稿与流程图。里面的 `.js` 只是**本地静态 HTML 页面的浏览器脚本**，不访问后端、不打包进任何产品程序。已在 `.gitattributes` 中标记为 `linguist-vendored`。
   - 页面内容反映当时的 TS 方案设想，现行架构请以 `docs/architecture/rust-server-mygo-native-architecture.md` 和 `ui-gallery.html` 为准。
3. **真机移动验证截图证据**：
   - [`./evidence/live-mobile-2026-12-30/`](./evidence/live-mobile-2026-12-30/)：真实 iOS 模拟器与 Android 模拟器验证前后截图和 JSON 结果。
