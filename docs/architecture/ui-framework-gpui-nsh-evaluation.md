# GPUI 与 Native Shell（NSH）作为桌面 UI 的可行性评估（2026-12-30）

> **评估对象**：Zed 的 **GPUI**（`zed-industries/gpui`，及 Longbridge 的组件体系 **GPUI Kit** / `gpui-component`）与 Longbridge 的 **Native Shell（NSH，`longbridge/nsh`）**。  
> **对照基线**：当前正在运行的 **Rust `workstation-server` + Go MyGo `v1.0.0-beta.18` 原生桌面 App（零 WebView）+ CrychicUI 局部组件 + Tern Luau 薄插件**。  
> **硬约束回顾**：不允许嵌入 WebView；Server 主力用 Rust、UI 负责调度与展示；快速迭代、便于调试、性能与流畅度兼顾；未来支持远程安全控制与大量可扩展面板。  
> **方法说明**：除官方文档与 crates.io API 元数据外，本评估下载并检查了 `.crate` 包内的 `Cargo.toml` feature 定义与源码目录，**并在本机（Apple Silicon Mac，`rustc` 分别实测 `1.99.1` 与临时独立安装的 `1.101.0`）串行独占 CPU 实测了冷编译、增量编译和无窗口交互测试耗时**。所有探针目录与临时工具链在测量后已卸载清理，默认 Rust 工具链保持 `1.99.1` 未变，仓库生产代码零改动。

---

## 1. 结论速览（可直接拿来做决策）

1. **两者在技术上都可行的，而且都比 MyGo 多一项结构性优势：Rust 类型系统在编译期保证线程所有权与 `Send` 边界**，从机制上根除我们上一轮遇到的「后台 goroutine 直接改 UI Signal 导致跨线程数据竞争 panic」这一类问题（在 Go/MyGo 里编译器不拦，只能靠 `-race` 事后抓）。
2. **但当前阶段不建议立刻把正在运行的主力桌面 App 推倒重写**。现在的 MyGo 方案在 `gui-bench` 的 Linux/Wayland 144Hz 实测里本身就有很高的帧率与很低的点击延迟（滚动/实时刷新 144fps 满帧、点击中位 5.4ms），我们近期的「丑」与「崩」主要是样式 Token 配置、组件组织与跨线程信号纪律问题，已经修掉并加了 `uivet` + `-race` 永久防线。立刻做第二次桌面壳替换成本高、风险大。
3. **如果未来决定把桌面端也统一为纯 Rust（退役 Go `apps/desktop` 客户端层，`workstation-server` 后端零改动继续复用）**：
   - **NSH（Native Shell）在理念上与「个人 Super-agent 工作台」最契合**，是我们最推荐的下一个 PoC 对象：原生平台视图与系统输入框/中文输入法/无障碍、细粒度 signal 静态低功耗、**保留状态的 TSX 热更新**、内置专业组件（`DiffView`/`TextView`/`Editor`/`Dock`/`Terminal` 均在 Apache-2.0 开源包 `nsh-base` 内），以及其它框架不具备的**运行时签名沙箱 UI 下发能力（天然支持 AI 动态生成界面）**。代价是它非常年轻（首个版本距今仅约 74 天，`0.11.1` 快速迭代期）且 Cargo feature 默认开启 QuickJS。
   - **GPUI + GPUI Kit 是桌面 GPU 自绘与编辑器级体验的最佳备选**：如果你在选型时把「桌面像素级一致视觉、极限自绘与高密度动画、代码/Diff 编辑器级专业交互」放在「原生输入框/移动跨端/TSX 热更」之前，GPUI + `gpui-kit` 更成熟可靠（已在商业产品 Longbridge Pro 与 Zed 系生态验证，组件有 1.x 版本号），但必须紧跟最新 Rust `stable` 工具链，且无头测试不做像素截图级视觉校验。

---

## 2. 版本、许可证与生态事实核查（2026-12-30）

| 维度 | GPUI（Zed）+ GPUI Kit | NSH（Native Shell） | 当前 MyGo（对照） |
|---|---|---|---|
| 核心 crate | `gpui 0.3.0` + `gpui_platform 0.3.0`（crates.io 2026-12-09 发布，仓库 `github.com/zed-industries/gpui` 已独立） | `nsh-core` / `nsh-base` / `nsh-platform-macos` `0.11.1`（crates.io 2026-12-26 更新）；`main` 已推进至 `0.12.0` | Go 模块 `github.com/egoist/mygo` |
| 当前版本号与稳定性 | pre-1.0（0.3.0），README 明确警告**版本间会有破坏性 API 变更**；`gpui` 与 `gpui_platform` 要求成对升级 | pre-1.0（0.11.1），首个版本 `0.1.0` 发布于 **2026-10-17（距今约 74 天）**，约 70 天发了 11+ 个 minor 版本；依赖大量使用精确 pin `=0.11.1` | `v1.0.0-beta.18`（最新已到 `beta.19`），pre-1.0 |
| 组件库 | `gpui-kit 1.2.0`（伞包，含 `gpui-base` 无样式基础件 + `gpui-component 1.2.0` 75+ 有样式组件 + 资产），crates.io 2026-12-28 更新，有 1.x 版本线 | 无样式行为组件在 `nsh-base` 内 + 专业组件内置；主题采用 shadcn `cssVars` 设计令牌（支持 tweakcn 导出） | 官方基础组件 + CrychicUI `1.1.1`（经 `internal/components` 适配层接入） |
| 许可证 | `gpui`、`gpui_platform`、`gpui-kit`、`gpui-component` 均为 **Apache-2.0**（crates.io 元数据核实） | 核心与平台 crate 均 **Apache-2.0**（`nsh-core`/`nsh-base`/`nsh-platform-macos` 元数据核实） | MIT |
| 商业/闭源使用限制 | 无，可闭源商用；内置字体遵循各自字体许可 | 核心 Apache-2.0 无商用限制；第三方扩展 `nshm` 遵循各自许可 | 无 |
| 包名坑 | 推荐只依赖 `gpui-kit`（内部精确 pin `gpui =0.3.0` 与匹配平台层），官方消费端写法 `extern crate gpui_kit as gpui;` | **crates.io 上的 `nsh` 是另一个 2021 年的 shell 项目（`nuta/nsh`），不能用**；要写 `nsh-core`/`nsh-base`/`nsh-platform-macos` | 直接 `go get github.com/egoist/mygo` |

### 2.1 NSH 是什么、和 GPUI 是什么关系（避免概念混淆）

- GPUI 是 **GPU 自绘**框架（macOS Metal、Windows DirectX 11、Linux wgpu）：元素树每帧重建（Immediate Mode），样式与文字由框架自己画。
- NSH 的默认桌面后端**不用 GPUI，而是直接用各平台自己的原生视图**：macOS 用 **AppKit 原生视图 + CoreText + Core Animation**，Windows 用 **Win32 + Direct2D（文本框用系统无窗口 RichEdit + IMM32/TSF）**，Linux 用 **GTK 4**；此外还有 iOS UIKit、Android 原生 View、Web HTML/CSS、终端 ratatui 后端，以及一个 **`nsh-platform-gpui` 后端**（把 NSH 界面用 GPUI 绘制、可嵌入 GPUI/GPUI Kit 应用，该后端走的是 **GPUI Fast**）。
- 更新模型上，NSH 是 **Retained Mode + 细粒度 signal（借鉴 Solid）**：组件函数只执行一次，状态变化只把变更属性推给对应绑定；GPUI 是每次 `cx.notify()` 后视图 `render` 重建元素树（上游官方 `gpui` 仍是 Immediate；Longbridge 另维护 **GPUI Fast** 分支提供 Retained/缓存能力）。
- 两者出自相近圈子：NSH 官方致谢明确说明借鉴了 GPUI 的几何/类型化样式词汇、`gpui-base` 的无样式组件分层，以及 shadcn 主题 Token 与 Solid 响应式图。NSH 的 GPUI 后端可让 NSH 组件嵌入 GPUI 应用（注意：NSH GPUI 后端基于 GPUI Fast，`gpui` 类型版本必须匹配，`filter: blur` / `backdropFilter` / `mixBlendMode` 在该后端不绘制）。

---

## 3. 源码级核实的组件与 Cargo feature 细节（直接影响选型）

### 3.1 GPUI + `gpui-kit` / `gpui-component` 1.2.0

我们对 `gpui-kit 1.2.0` 与 `gpui-component 1.2.0` 的 `.crate` 包做了实际解包检查：

- **默认渲染后端走官方 `gpui 0.3.0`**：`gpui-kit` 的 `default` feature 是 `["gpui-pre", "component", "assets", "x11", "web-threads"]`；其中 `gpui-pre` 拉的是官方 `dep:gpui`（精确 `=0.3.0`）。Longbridge 的 `gpui-fast` 是**可选 feature（`gpui-fast`）**，不在默认内，后续想切到 Retained 分支只需开启 feature（官方 `ai_recipes` crate 就是这么通过 `[features] gpui-fast = ["gpui-kit/gpui-fast"]` 切换并用 `extern crate gpui_kit as gpui` 透明适配的）。在 macOS 上可加 `default-features = false, features = ["gpui-pre","component","assets"]` 去掉 `x11`/`web-threads`。
- **专业组件默认就编译，无开源阉割**：`gpui-component` 源码中直接包含：
  - `src/diff`：只读虚拟化 patch 渲染器（`DiffFile`/`DiffState`、行内高亮、冲突标记 `conflict.rs`、选区复制 `selection.rs`、审阅装饰 `decoration.rs`、大量 parser/selection/scroll 测试），基于 `similar` crate 处理 diff；
  - `src/input`：基于 `ropey` 文本 rope 的完整输入与代码编辑器（`editor.rs`、行号 gutter、tree-sitter 语言配置 `language_config.rs`、LSP 补全 `completion_menu.rs`、诊断气泡 `diagnostic_popover.rs`、重命名/签名帮助/悬停 popover、`search.rs`）；
  - `src/text`：Markdown / HTML / 富文本视图（re-export 自 `gpui-base` 的 `TextView`/`markdown`、AST 插件 `MarkdownPlugin`、表格解析与任务勾选事件），支持 `syntect` 或 `tree-sitter` 代码高亮 feature；
  - 另有 `src/dock`（`Dock`/`Panel`/`TabPanel` 停靠面板）、`resizable.rs`（分栏拖拽）、`table`、`sidebar`、`resizable`、`notification.rs`、`dialog`、`sheet`、`command`（命令面板）、`menu`、`native_menu`（系统原生菜单）、`tab`、`progress`、`skeleton` 等。
- **tree-sitter 语法包全部是可选 feature**：`gpui-component` 虽声明了 30+ 个 `tree-sitter-*` 依赖，但 `default = ["gpui-pre"]`，只有启用 `tree-sitter` / `tree-sitter-rust` / `tree-sitter-diff` 等 feature 才编译对应语言（`gpui-kit` 也透传这些 feature）。`syntect`、`speech`（语音，拉 `cpal`/AVFoundation，默认关）、`decimal`、`inspector` 同样默认关。
- **可访问性**：`gpui-kit` README 说明 AccessKit 角色、名称、状态、关系与动作内建在交互层并有测试覆盖（GPUI 原生 `gpui` 层面 NSH 官方对比页认为无障碍暴露仍偏弱，这点建议以目标场景实测 VoiceOver 为准）。
- **工具链硬约束（本机实测踩中）**：
  - `gpui 0.3.0` 的 `Cargo.toml` **没有声明 `rust-version`（MSRV）**，README 明示「不保证最低 Rust 版本，跟随最新 stable」。
  - 在本机原装的 **`rustc 1.99.1`（2026-10-13）** 上直接 `cargo build` **失败**：`gpui-macros 0.3.0`（`derive_inspector_reflection.rs:169`）调用了当时尚未稳定的 `str::trim_prefix`（`error[E0658]: use of unstable library feature trim_prefix_suffix`，Rust issue #142312）。
  - 升级到 **Rust `1.101.0`（2026-12-22 发布的最新 stable）** 后正常编译通过。若采用 GPUI，应在仓库放 **`rust-toolchain.toml` 钉住版本**（如 `1.101.0`），而不是盲目追每日变动的 stable。
  - GPUI README 还列了几个可选 `[patch.crates-io]`（主要修 Linux `calloop`/`khronos-egl`、Windows 截屏和 Web 多线程在 `0.3.0` 及更早版本的问题），只跑 macOS 桌面用不到，跨桌面分发 Linux/Windows 时需留意。

### 3.2 NSH（`0.11.1`）与 `nsh-base`

- **专业组件全部在 Apache-2.0 的 `nsh-base` 开源包里**：解包 `nsh-base 0.11.1`（约 3 MB crate）核实 `src/` 顶层包含：
  - `src/diff`（`DiffView`）：源码文档原话支持 **Split 并排（默认）与 Unified 统一视图、行内变更单词高亮（`DiffInline`）、未变更区间折叠为可展开分隔条、复用编辑器的语法高亮、审阅批注（`review.rs`）**，有 `patch.rs`/`controller.rs`/`files.rs` 等完整实现；
  - `src/text_view`（`TextView`）：Markdown（含 **`markdown/streaming.rs` 流式增量解析**、**`markdown/cjk.rs` 中日韩排版适配**、代码块高亮、表格、链接）、HTML 解析渲染、数学公式（`math` feature 用 `ratex` 原生排版库，非 Web 依赖）；
  - `src/editor`：完整代码编辑器（`buffer`、`commands` 选择与变换、`fold` 折叠、`completion` 补全、`diagnostics` 诊断、`keymap`、`highlight` 语法高亮，feature `editor` 拉 `ropey` + `imara-diff`；`highlight` 拉 `syntect` + `two-face` + `onig`）；
  - 其它开箱目录：`data_table`（数据表虚拟化与选区）、`dock`（可拖拽拆分/标签停靠、布局树与布局持久化）、`terminal.rs`（内置终端组件，`term` feature 拉 `vte`）、`toast`、`command.rs`（命令面板）、`tabs.rs`、`resizable`、`title_bar.rs`、`menu_bar.rs` 等。
  - **结论：之前担忧的 `DiffView`/`Editor`/`Dock` 开源版阉割问题不存在——它们都在 Apache-2.0 的 `nsh-base` 里。** 外置 `nshm`（如 `nsh-oauth2`）主要是平台集成扩展模块。
- **QuickJS 默认开启的 feature 地雷（本机读 `Cargo.toml` 并实测验证）**：
  - `nsh-engine` 自身 `default = ["js"]`（`js` → `js-core` → `dep:nsh-js` + `nsh-package` + `nsh-updater`）。
  - `nsh-platform-macos` 在依赖表中对 `nsh-engine` 写的是 `default-features = false`，**但它自己的 `default` feature 列表里包含 `"js"`，还默认包含 `"shader"`（拉 `wgpu`/`nsh-gpu`）、`"crypto"`（`crypto = ["js", ...]` 会重新打开 `js`）、`"zlib"`（`zlib = ["js", ...]` 同样会重新打开 `js`）以及 `plot`、`math`、`term` 等**！
  - 因此，如果照常规 `cargo add nsh-platform-macos` 用默认 features，**二进制会链接 QuickJS 和 wgpu**。要得到官方宣称的「纯 Rust、不带 JS 引擎」，必须显式写：
    ```toml
    nsh-platform-macos = { version = "=0.11.1", default-features = false, features = ["editor", "highlight", "svg"] }
    nsh-base = { version = "=0.11.1", default-features = false, features = ["editor", "highlight"] }
    ```
    并确保 `crypto`/`zlib` 不被打开（需要压缩传输可在网络层用非 JS 的 HTTP client 处理，或确认走非 `js` 的启用路径）。我们本机探针按上述配置编译后，`cargo tree`（含 dev-dependencies）**零 `quickjs`/`rquickjs`/`nsh-js`**，证实配置正确时确实完全不链 JS 引擎。
- **Rust 模式可以不依赖 `nsh` CLI 直接跑**：查 `examples/tasks-rs/src/main.rs`，入口就是普通 `fn main()` 调用 `nsh_platform_macos::run_app(AppSource::Rust(Root::of::<App>()), AppOptions { title, size, ..Default::default() })`，直接 `cargo run` 即可在 AppKit 后端开原生窗口；`nsh` CLI 主要用于 iOS/Android/Web 的跨平台打包、签名下发、热更新宿主管理。
- **主题与原生标题栏开箱**：主题原生支持 shadcn `cssVars`（浅色/深色分离、自定义 Token、Oklch 颜色），天然契合我们现有的 `#0E131A` / `#3B7EF6` 色板映射；官方文档直接给出 `TitleBarStyle::Hidden` + `.window_drag(true)` + `title_bar().left/right` 留出系统按钮区域的完整代码。

---

## 4. 本机实测：编译速度、依赖规模与无头测试（2026-12-30）

**测试环境**：本机 Apple Silicon Mac，`rustc/cargo`；每个探针先 `cargo fetch` 完成下载（下载时间另计，不混入编译时间），清空 `target` 后在**无其它 cargo 进程并发**的环境下串行测量冷编译、干净增量编译、以及真实无窗口交互测试。

### 4.1 实测数据汇总表

| 指标 | GPUI + `gpui-kit`（需 Rust `1.101.0`） | NSH 纯 Rust（`0.11.1`，关 QuickJS，Rust `1.99.1`） | 当前 MyGo App（对照，经验值） |
|---|---|---|---|
| 本机默认 `rustc 1.99.1` 能否直接编译 | **否**（`gpui-macros` E0658 未稳定 `trim_prefix`） | **能**（`rust-version = "1.97"`） | **能**（`go build` 无此问题） |
| 启用工具链 / feature 配置 | 临时 `cargo +1.101.0`；`gpui-kit` 开启 `component/assets` + 5 个 tree-sitter 语言 feature | `nsh-platform-macos` `default-features=false, features=["editor","highlight","svg"]` | Go 1.27.4 直接构建 |
| **冷编译（全新 `target`，debug）** | **40.43 s** | **39.95 s**（cargo 自报） | 极快（`go build` 秒级） |
| **干净增量编译（改一行代码后 build）** | **1.61 s** | **0.85 s** | 约 1–2 s |
| 首次编译测试 feature 的开销 | `test-support` 开启后触发 GPUI/组件库重编，首轮 **23.37 s**（另有后续修测试代码） | 首次 `test` profile 特征统一触发核心库重编，首轮 **40.93 s**（cargo 编译 `40.11s`） | 首次 `-race` 编译约 20 s，之后缓存命中 |
| **改代码 → 重跑测试总耗时（含编译）** | **1.95 s**（测试二进制编译 ~1.49 s + 执行 **0.03 s**） | **2.51 s**（cargo `Finished test` 1.70 s + 执行 **0.02 s**） | 无 `-race` 重测约 1–3 s；`-race` 稍高 |
| 不改代码仅重跑测试 | **0.24 s**（执行 `0.01 s`） | **0.35 s**（执行 `0.02 s`） | 秒级内 |
| 普通依赖 crate 数量（`cargo tree --edges normal` 去重） | **516** 个 | **319** 个（比 GPUI 少约 38%） | Go module 依赖很少 |
| JS 引擎 / WebView 链接情况 | `otool -L` 链接 Metal、QuartzCore、AppKit、CoreText 等，**无 WebKit**；二进制内无 `WKWebView` 符号 | 全依赖图（含 dev-deps）**零 `quickjs`/`nsh-js`**；无 WebKit | `otool -L` 不链 WebKit，静态测试扫描零 WebView |

> **对迭代速度的直接结论**：在这台 Mac Studio 上，GPUI 和 NSH 纯 Rust 的**增量编译都已经进入 1 秒上下区间（0.85s–1.61s），改代码重跑无头测试也只要约 2 秒**，与 Go MyGo 的增量体验处于同一量级——「Rust 桌面端改一行要等几分钟」在这台机器上不成立。**两者真正的迭代差异不在编译速度，而在「改 UI 是否需要重启进程」以及「测试能不能看像素」**（见下）。

### 4.2 无头交互测试能力与视觉审查差异

- **GPUI**：
  - 实测通过了官方 `ai_recipes` 同款测试：`#[gpui_kit::test]` 在 `TestAppContext` 中 `add_window_view` 挂载真实 `Root` + `Input` 组件，`input.focus` 后用 `cx.simulate_keystrokes("a")` 输入、触发一次无关 `cx.notify()` 重绘、再输入 `"b"`，断言外部 owner 模型正确收到 `Change` 订阅更新（`"ab"`）——能捕获组件重挂载丢订阅这类真实 bug，运行只要 0.03s。
  - 生态还有第三方 `gpui-testing-library`（crates.io 0.1.0）。
  - **限制**：`gpui-kit` 官方 `ai_recipes/README.md` 明确写明 *"This is a GPUI test-window check; visual layout and OS accessibility require native review."* 即无头测试**验证状态、焦点与输入，不验证像素级视觉布局**，没有像 MyGo `ui.Tester.Image()` 那样一行导出彩屏 PNG 供 AI 审查截图的工具链。
  - 热更新：GPUI 0.3 提供 `hot-reload` feature（`subsecond` 相关依赖，Rust 热替换机制），但成熟度和生态实践不如 TSX/JS 热更新普及。
- **NSH**：
  - `nsh_testing::Headless` 在 `cargo test` 中启动**真实 NSH 引擎（无窗口，60Hz 帧推进，默认不含 QuickJS）**，按文本/无障碍标签/test-id 选择器（`text:`、`label:`、`id:`）执行 `press`、`type_text`、`submit`、`scroll`、`wait_for`；执行失败时会打印屏幕上的全部文本。实测 `press("Tap")` → `wait_for("Count: 1")` 一次通过（0.02s）。
  - 提供 `app.screen()`（屏幕上文字与命令模型）和 **`layout_nodes()`**（返回每个视图的类型、test id、根坐标边界、是否隐藏、是否裁剪、滚动内容尺寸、文字排版框），可以写断言检查「视图是否超出父容器、是否被裁剪、文字是否放得下」——几何断言能力比纯状态断言强。
  - **两个限制**：
    1. `Headless::start` 默认使用 `ApproxTextEngine`（按字符 `0.55 × 字号` 估算字宽）；**中文 CJK 文本字宽按估算会严重失真**，要做真实文字排版与溢出断言需用 `start_with_text_engine` 传入平台 `CoreTextEngine`。
    2. 与 GPUI 一样，默认不输出像素截图 PNG；若要像我们现在这样逐张看图审查美观度，需要自己起真实窗口截图或补截图工具。
- **TSX 模式的热更新（NSH 独有强项）**：如果采用 NSH 的 TSX 模式或混合模式（Rust 壳 + 局部 TSX 页面），修改 TSX 页面**保留界面状态热更新，不重启进程、不丢窗口现场，且不需要 Node/npm（QuickJS 内置在 Rust 宿主里）**。改视觉细节可以「即改即看」，这是纯 Rust（含 GPUI 与纯 Rust NSH）在改视觉调试时都比不了的体验。代价是仓库会重新出现 `.tsx` 文件和 QuickJS 运行时（但只跑 UI 声明层，跑不了后端编排与任意原生系统调用，重逻辑仍在 Rust）。

---

## 5. 性能基准数据与公平性核查

### 5.1 GUI Bench 横向基准（含我们当前使用的 MyGo）

数据来源：`https://huacnlee.github.io/gui-bench/data.json`，本次运行 ID `2026-12-24-linux-x64`（2026-12-23 晚启动）。

**必须写明的四个前提（否则数字会误导决策）**：
1. **测试平台是 Linux/Wayland，不是 macOS**：主机为 24 核 Intel Core Ultra 7 270K Plus + Intel 核显（非 Apple Silicon），144Hz 屏幕。macOS 上 MyGo 走 Metal 自绘、GPUI 走 Metal 自绘、NSH 走 AppKit 原生视图，表现与 Linux/Wayland（NSH 走 GTK 4、GPUI 走 wgpu/Vulkan）不同。
2. **测试框架的作者是 NSH 作者本人（`huacnlee`）**：数据公开、方法透明（提供原始 JSON），但属于利益相关方基准，且各框架由基准维护者分别实现同一 dashboard，实现调优程度会有差异（如 GPUI 另列了 `gpui-tuned` 缓存列）。
3. **NSH 的默认滚动裁剪会影响「行数场景」**：官方说明自 `v0.5.0` 起 NSH 的 `Scroll` + `Each` 默认只创建视口附近的行（3,000 行时实际只建约 32 行）。我们核对了 `data.json` 中本次取样的 `size=300` 场景：`culling: ["nsh", "nsh-rs"]`——**即使在 300 行仪表盘场景下 NSH 也开启了滚动裁剪**（该规模下总元素数为 3,528 个，NSH 只建可见子集，其余框架全部创建后再裁剪绘制）。因此下表中 NSH 的 hover/点击/响应延迟优势有一部分来自「少建了节点」，属于框架真实的默认行为优势，但不能等同于「每个组件自身计算快 2 倍」。
4. 下表中 `gpui-fast` 列有若干 `None`：按 GUI Bench 的预算跳过规则（任何一步响应超过 1s 或 hover 超过 250ms 会跳过该单元格），**`None` 是触发预算跳过，不能直接解释为无限慢**，因此表格对该列不作排名只标注说明。

**各框架实际版本**：`nsh`/`nsh-rs` `0.11.0`（git `02c8f4f`）、`gpui-kit` `1.1.0`（即 GPUI 官方 `0.x` + Kit 1.1，非 12 月 28 日的 1.2）、`gpui-fast` `0.1.24`、**`mygo` = `egoist/mygo` Go module `v1.0.0-beta.15`（正是我们用的框架）**、`tauri 2.13.1`、`flutter 3.50.4`。

**300 行仪表盘规模实测中位数（越低越好的标 ↓，越高的标 ↑）**：

| 指标 | NSH (TSX) ↓ | NSH 纯 Rust ↓ | GPUI (`gpui-kit`) ↓ | GPUI 缓存调优 ↓ | **MyGo (我们用的)** ↓ | Tauri ↓ | Flutter ↓ |
|---|---|---|---|---|---|---|---|
| 启动到首帧 (ms) ↓ | 120 | **113** | 155 | 154 | 183 | 168 | 488 |
| 空闲 CPU (ms/s) ↓ | **0.26** | **0.26** | 6.2 | 4.87 | 0.41 | 110 | 0.06 |
| 空闲内存 RSS (MB) ↓ | 91.4 | 88.8 | 115 | 114 | **87.9** | 322 | 194 |
| 悬停行响应 p50 (ms) ↓ | 5.69 | 5.72 | 11.9 | 11.9 | **5.37** | 9.72 | 25.4 |
| 点击排序响应 p50 (ms) ↓ | 10.3 | 10.3 | 12.5 | 12.4 | **5.4** | 26.3 | 27.4 |
| 键盘输入响应 p50 (ms) ↓ | 5.35 | 5.37 | 11.1 | 12.2 | **5.34** | 12.4 | 18.5 |
| 触控板滚动帧率 (fps) ↑ | **144** | **144** | 72 | 72 | **144** | 130 | 32 |
| 滚动帧间隔 p99 (ms) ↓ | **6.94** | **6.94** | 13.9 | 13.9 | **6.94** | 12.4 | 34.7 |
| 实时数据更新帧率 (fps) ↑ | **144** | **144** | 72 | **144** | **144** | 62.7 | 60.1 |

**这张表对我们的直接启示**：**MyGo 引擎本身的性能底子非常好**（点击、输入响应中位数全场最快之一，滚动和实时更新满帧 144fps 且 p99 6.94ms，内存最小）——它比 GPUI 在这组测试里的表现更贴合 AI 工作台（点击、输入、滚动优先）的负载。所以「为了性能而换 GPUI/NSH」在当前证据下站不住脚，换栈的真实理由只能是：**Rust 线程安全、原生输入体验、开发范式/热更新、或动态 UI 能力**。

### 5.2 极限高频负载下 NSH vs GPUI Fast 的补充数据

NSH 官方对比页和 `nsh-perf-bench`（另由 `gpui-starter` 2026-12 综述引用）给出的极限压力测试，结论与日常负载相反：

| 极限场景 | NSH | GPUI Fast | 说明 |
|---|---|---|---|
| 1,000 条行情更新/秒 CPU（Linux 单核） | NSH Rust **18%** | GPUI Fast 20.2% | 轻中载接近，NSH 略低 |
| 20,000 条更新/秒 CPU（Linux / macOS M3） | NSH Rust **73.1% / 76.0%** | GPUI Fast **25.1% / 56.4%** | 超高频持续流 GPUI Fast 大幅领先 |
| 每帧 1,000 个方块动画 CPU（Linux） | NSH **39.9%** | GPUI Fast **14.8%** | 大规模每帧重绘 GPUI 明显强（NSH 为平台原生视图树，跨视图改属性成本更高） |
| Tab 切换到上屏（Linux） | NSH **22.2 ms** | GPUI Fast **2.2 ms** | 大量原生视图重建时比 GPU 立即绘制慢 |
| 进程启动到首帧（macOS M3） | NSH **167–201 ms** | GPUI Fast 225–242 ms | NSH 启动更快 |

**对我们工作台的适用性判断**：AI 编程工作台的负载是流式 Markdown 增量、Diff 审查、任务事件时间线、模拟器截图与门禁交互——属于低频到中等频率更新，**NSH 与 GPUI（含 GPUI Fast）性能余量都非常充足**。只有在未来做高频实时画布/复杂粒子或行情级动态图表时，GPUI Fast 的自绘优势才会明显压过平台原生视图。

---

## 6. 与 Workstation 现有架构的融合成本（重点：后端零改动）

我们的架构天然支持换 UI 壳而不动后端：

```
                ┌──────────────────────────────────┐
                │  Rust workstation-server（常驻，完全不动） │
                │  UDS JSON-RPC / WSS+TLS+DPoP     │
                └───────┬──────────┬───────────────┘
                        │          │
        ┌───────────────┘          └────────────────┐
        ▼                                           ▼
 Tern Luau 薄插件                           原生桌面客户端（可替换）
 （经 workstation-stdio-bridge）                     现状：Go MyGo apps/desktop
                                          可替换为：Rust GPUI 或 Rust NSH crate
```

- **后端 `native/crates/workstation-server` 零改动**：继续通过现有 JSON-RPC 提供 `system.health`、`workstation.overview`、`workstation.mission`、`workstation.launch`、`prompt.submit`、`gate.resolve`（含 `actionDigest`/`expectedRevision`）、`context.events`（含刚加的 `tail`）、`context.preview`、`repo.diff`、`gitlab.*`、`mobile.*` 等全部 RPC。
- **Tern 薄插件与 `workstation-stdio-bridge` 完全不受影响**：Tern 插件走的是 Luau + `workstation-stdio-bridge`，与桌面原生 App 是平级客户端。无论桌面换成 GPUI 还是 NSH，Tern 集成、`workstation-omp` ACP 入口都照常工作。（至于「桌面壳直接嵌进 Tern 进程」：Tern 插件沙箱是 Luau，GPUI/NSH 原生二进制是独立进程，适合与 Tern 并存、互相同步状态，而不是变成 Tern 的进程内 Luau 插件。）
- **语言栈统一红利（GPUI 与 NSH 共有）**：桌面客户端改 Rust 后，Go 语言可以从产品中完全退出——Server、桌面客户端、`workstation` CLI、`workstation-stdio-bridge` 全部是 Rust，Tern 插件为 Luau（Tern 沙箱要求）。如果再抽一个轻量 **`workstation-proto` crate**（只放 serde RPC DTO 与请求/响应类型，不依赖 `rusqlite`/Server 引擎，从 `workstation-server` 的 `types.rs` 把纯 DTO 分离出来，约半天工作量），Rust 客户端可以直接共享类型，消除目前 Go `internal/model/types.go` 手写对齐 JSON 的维护成本。
- **远程安全客户端移植（两端都需重做，但难度低）**：目前 Go 端 `internal/rpc/wsclient.go` 的 WSS + TLS（自定义 CA / 严格系统根）+ Ed25519 DPoP 签名 `auth.login`、TOTP `auth.stepUp` 换 5 分钟提权 token 并重登，在 Rust 里用成熟 crates（`tokio` 或 GPUI 自带 executor + `tokio-tungstenite`/`tungstenite`、`ed25519-dalek`、`serde_json`、`base64`）约 300–500 行即可实现，而且服务端 `auth.rs` 本身就是 Rust（验签逻辑同语言，算法参数不易写错）。`workstation-server` 服务端已有针对假 TLS + 真 DPoP 的 Rust 集成测试可复用做测试夹具。

---

## 7. 详细对比矩阵（针对 Workstation 的需求权重）

| 维度 | 当前 MyGo（Go + 原生 GPU 自绘） | GPUI 0.3 + GPUI Kit 1.2（Rust GPU 自绘） | NSH 纯 Rust（AppKit 原生视图） | NSH TSX / 混合模式 |
|---|---|---|---|---|
| 是否零 WebView | 是（`otool` 无 WebKit） | 是（实测 `otool` 无 WebKit） | 是（默认用 AppKit，仅主动调用 `webview` feature 才用） | 是（QuickJS 只做计算不画 DOM，画的是原生视图） |
| 语言栈统一 | Server Rust / 桌面 Go / Tern Luau | Server + 桌面 + CLI 全 Rust，Tern Luau | 全 Rust + Tern Luau | Rust + UI 层 `.tsx` + Tern Luau |
| 跨 goroutine 信号竞态安全 | 需靠纪律 + `uivet`/`-race` 防线（我们已建） | Rust 类型系统编译期约束（`Entity`/`Context` 主线程与 `Send`） | Rust 类型系统 + 显式引擎线程/`run_on_main_thread` 约束 | 响应图与渲染在 Rust，QuickJS 单线程执行 TSX |
| 中文输入法（IME）体验 | 自绘输入 + 框架 IME 桥（曾有交互期崩溃史，已修信号线程） | 自绘文本编辑 + OS IME 接入（源自 Zed，通用控件需磨合） | **系统 `NSTextField`/`NSTextView` 原生输入**，系统输入法/候选词/选区/右键菜单最稳 | 同左（原生输入框） |
| 文本选择/复制/系统菜单 | 框架自实现 | 框架自实现（GPUI Kit 较完善） | **平台原生行为** | **平台原生行为** |
| 系统无障碍（VoiceOver） | 自实现 AccessTree | AccessKit 内建在 Kit 交互层 | **真实原生视图层级**，系统无障碍最完整 | 同左 |
| Diff 组件 | MyGo `editor.DiffView`（已在用） | `gpui-component/diff` 虚拟化 patch（词高亮/冲突/审阅装饰），成熟 | `nsh-base` `DiffView`（Split/Unified、词高亮、折叠未变区、审阅批注） | 同左 |
| 流式 Markdown | MyGo `markdown.View`（可用） | `gpui-base`/`component` `TextView`（Markdown/HTML、插件 AST） | `nsh-base` `TextView`（**流式增量解析 + CJK 专门排版**，内置公式/代码块） | 同左 |
| 代码编辑器/浏览器 | `editor.View` 只读高亮 + 行号 | **强**：`input/editor`（ropey、LSP 补全/诊断/hover、tree-sitter 可选） | **强**：内置 `Editor`（ropey、高亮/折叠/诊断/补全） | 同左 |
| Dock/多面板布局 | 需手写固定/分栏布局 | `dock` + `resizable` 组件齐备 | `dock` 组件内置（拖拽移动保留面板内容、布局持久化） | 同左 |
| 终端面板 | 需自绘或用外部终端 | 社区方案（非核心标配） | **`nsh-base` 内置 `terminal.rs`** | 同左 |
| 增量编译实测 | Go 秒级（~1–2 s） | **1.61 s**（需 Rust `1.101.0`） | **0.85 s**（Rust `1.99.1` 即可） | Rust 壳增量 + **TSX 热更新免重启** |
| UI 热更新 | 无（改代码重编译重启 App） | `hot-reload` feature（subsecond，较新） | 无（Rust 改代码重启进程，但增量编译仅 0.85s） | **保留界面状态的热更新（核心卖点）** |
| 无头自动化测试 | **`ui.Tester` 最强项：有 `Image()` 真实像素 PNG** + 点击输入断言 | `#[gpui_kit::test]` 交互测试很强（0.03s），**无像素 PNG** | `Headless` 有状态与布局树/溢出断言（0.02s），**无像素 PNG**（默认估算字宽） | `cargo test` + `nsh test`（TSX 测试，该路径带 QuickJS） |
| 高频绘制/动画上限 | 好（GUI Bench 144fps 满帧） | **极高**（尤其开 `gpui-fast` 后） | 日常负载极好且省电；极限每帧上千视图重绘/2 万条更新场景弱于 GPUI Fast | 与纯 Rust 同引擎，动画跑在 Rust 不受 JS 忙影响 |
| 空闲资源占用 | 低（GUI Bench idle RSS 87.9MB、CPU 0.41ms/s） | 中（原版 idle CPU 略高，缓存调优后改善；GPUI Fast 内存更低） | **极低**（细粒度 signal + Retained，低频界面几乎零 CPU） | 极低（主线程动画不等 JS） |
| 动态下发 / AI 生成 UI | 不支持框架级下发 | `gpui-shell` 可选 JS 扩展宿主（需单独集成） | **内建签名 `.nshpkg` + 吊销 + 能力沙箱 + 限额 + 失败回滚**，明确面向 AI 生成 UI 场景 | **核心场景，TSX 热更与 OTA 一体** |
| 跨平台范围（远期） | macOS/Windows/Linux（MyGo 自身） | 桌面优先（Win/macOS/Linux/WASM；iOS 实验性） | **桌面 + iOS + Android + HTML Web + TUI 同一引擎** | 同左（移动 App 内甚至可 OTA 下发 TSX，商店规则内需合规） |
| API 稳定性 / 工具链风险 | `v1.0.0-beta.18` pre-1.0 | `0.3.0` pre-1.0；**不承诺 MSRV**（本机 `1.99.1` 编译失败需 `1.101.0`）；需精确 pin | **`0.11.1` 发布仅 74 天项目**，minor 版本更迭极快；默认 feature 误开 QuickJS/wgpu | 同左（外加 QuickJS 工具链约束） |
| 迁入工作量（基于现有功能对齐） | 已完成 | 重写现有 Go 视图与 RPC/DPoP 客户端（估 4k–5.5k 行 Rust） | 同量级（视图代码量可能略少于 GPUI，因 Diff/Markdown/Dock/终端内置多） | 混合模式视图用 TSX 写（更快写界面）+ Rust 壳 |

---

## 8. 对「Super-agent 工作台」的独特契合点分析

你的核心目标始终是：**「发送一个任务，让系统自我设计、自我分析、自我实现，尽量减少人工参与成本」**，并且未来远程控制安全是第一要素。从这个目标出发看两者的差异化能力：

1. **NSH 的「签名 + 沙箱 + 能力授权」动态 TSX 下发能力，是目前最贴合 Super-agent 终局形态的框架特性**：
   - 设想未来场景：Agent 在排查一个支付并发 bug 时，判断「光用文字描述不够直观」，于是**当场生成一个小型 UI 模块**——比如一个「并发时序回放对比面板」或一个「带 3 个关键参数滑块、由用户调整后一键回填给 Agent 的参数实验台」——打包成 `.nshpkg` 下发到工作台里运行。
   - 关键在于安全模型是内建的：`.nshpkg` 包经过签名验证、支持吊销列表，跑在**内存上限、调用时长上限、节点数上限受限的独立沙箱 VM**里，只能访问宿主明确授予的网络主机与系统能力；启动失败的包自动回滚。这正好符合我们「远程与安全第一」的硬约束——AI 生成的代码能在受控边界里跑界面，而不需要碰宿主文件系统或原生气筒。
   - 它还内置了面向模型编写的 `skills/` 与 `llms.txt`、从 Rust 函数签名自动生成 `.d.ts` 声明（TSX 与 Rust 接口类型不手写重复）——明显是按「AI 参与写 UI」的工作流设计的。GPUI 核心完全专注纯 Rust 编译期开发（`gpui-shell` 是可选 JS 扩展宿主，但不以签名沙箱下发为核心）。MyGo 同样没有这层内建下发沙箱。
2. **GPUI 的强项则在于「像 Zed 一样精致统一的桌面专业工具」**：如果你的 Workstation 未来最看重「桌面端跟 IDE 一样硬核（内嵌类 Zed 代码编辑、复杂的 LSP 诊断悬浮/补全、自定义 shader 可视化、Dock 多窗口自由拼接），并且视觉在不同桌面系统上完全统一」，GPUI + GPUI Kit（特别是 `gpui-component` 的 `input/editor` 代码编辑器成熟度与 `dock`）更有长期打磨优势。它不适合在手机上跑原生 UI（iOS 支持官方标为实验性），而 NSH 天然把 iOS/Android 当一等公民——如果你未来想把「移动端查看/批准远程任务」的客户端也顺手纳入，NSH 一套模型覆盖桌面和手机的诱惑很大（当然移动端原生 App 也可继续走我们现有的 UDS/WSS RPC 协议）。

---

## 9. 落地建议与低风险演进路线

### 建议 A（当前立即执行，零风险）：主力桌面保持 MyGo，守住 RPC 边界与协议契约

- **未来 1–2 个月主力桌面继续用已稳定的 MyGo App**（我们刚修好跨线程崩溃、补上 CrychicUI 组件与 magpie 曲线动效、建立 `uivet` + `go test -race` + 像素级动画测试与真实窗口浸泡验证）。它在基准测试中帧率与响应延迟都很优秀，且拥有四者中最省事的**离屏像素截图审查闭环**（改 UI 后 AI 可以直接看图迭代，对「你自己验收、不让用户参与」的目标极重要）。
- **让未来换壳零负担的架构保险**：
  1. 持续坚持 `workstation-server` 只做纯 JSON-RPC/WSS 接口，不在 RPC payload 中泄漏任何 MyGo/Go 专属结构；
  2. 抽取轻量 `workstation-proto` Rust crate（或基于现有 `contracts/workstation-server-schemas.json` JSON Schema 生成各语言客户端 DTO），替代手写维护的 Go `internal/model/types.go`，将来切到 GPUI 或 NSH 时客户端直接 `use workstation_proto::*`，不用重写数据模型层。

### 建议 B（若未来决定桌面端统一回 Rust）：先做 2–3 天「并行不删旧」的对比 PoC，再决定是否替换

不要一上来删现有 App。用同一组真实验收标准同时起一个最小 GPUI 客户端 crate 与一个 NSH 纯 Rust 客户端 crate（或先挑你更倾向的一个起），连**真实的 `~/.workstation/workstation.sock`**，各实现最小闭环：

1. **最小链路范围**：左侧任务分组列表（可点击切换）+ 任务会话流（`context.events tail` 拉历史 + 订阅实时推送渲染流式 Markdown）+ 底部插话框 + 内联 Gate 审批横幅（调 `gate.resolve` 带 `actionDigest`/`expectedRevision`）+ `代码变更` 标签（`repo.diff` 交给 GPUI `Diff` 或 NSH `DiffView` 渲染 Split/Unified）。这四块跑通，就能测出 80% 的真实日常体验差异。
2. **本机实测验收指标（每项给出量化及格线）**：
   - **工具链与构建**：GPUI 在仓库放 `rust-toolchain.toml` 钉死 `1.101.0`（或当时实测通过版本），验证不污染系统其它 Rust 项目；NSH 在 `Cargo.toml` 用 `default-features = false` 且 `cargo tree | grep quickjs` 为空；两者的增量编译与 `cargo test` 在 `scripts/verify.sh` 中接入耗时；
   - **中文输入法压力**：连续在任务搜索框、插话框输入中英文混合文本、拼音候选词翻页、marked text（未上屏拼音）期间收到 100 条/秒流式 delta，持续 10 分钟无崩溃、无丢字、无光标错位；
   - **Diff 与长会话性能**：打开 3,000–10,000 行真实 Diff 切换并排/统一视图、连续滚动，测帧间隔 p99（目标 < 16ms）与内存峰值；注入 20k token 流式 Markdown 文本，测流式追加时滚动与文本选择复制是否卡顿；
   - **动画与视觉审查方式**：确认两边各自的入场/切换/按压动画实现（GPUI `with_animation`/`Animation`、NSH 动画 props/视图过渡），并落实一套可自动导 PNG 截图的脚本（真窗启动参数 `--screenshot-out` 离屏/后台截屏）替代 MyGo `ui.Tester.Image()`，否则 AI 自验视觉会很别扭；
   - **远程安全客户端**：用 Rust `tokio-tungstenite` + `ed25519-dalek` 实现 WSS+DPoP `auth.login` 与 TOTP `auth.stepUp` 重试，连仓库已有的 TLS `workstation-server` 集成测试环境一次跑通（复用现有 Rust 测试里的 DPoP 测试向量生成方法）。
3. **PoC 时间估算（由 agent 辅助实施）**：
   - 单个最小链路 PoC：约 **1.5–3 天**（含中文 IME 压测、Diff/Markdown 性能压测与远程 DPoP 验证）。
   - 若 PoC 胜出后做**完整功能对齐替换**（含任务 4 子标签全部状态、MR 浏览器、代码浏览器、移动模拟器截图证据查看、目录池互斥、远程设置/GitLab Token 签发、所有弹窗快捷键与 Toast）：约 **3,500–5,500 行 Rust UI 代码 + 约 400–600 行 RPC/DPoP 客户端代码**，估 **5–10 个集中开发日**（外加 2–3 天稳定性浸泡）。后端 `workstation-server`、Tern 插件、CLI 和现有自验脚本中的 Rust/Luau 部分均不需要重写。
   - **NSH 选型附加注意**：若选 NSH，建议桌面主框架用**纯 Rust 模式**（不污染仓库零 TS 现状、无 QuickJS），**仅将「AI 动态生成的临时面板 / 需要保留状态秒级热更的实验页」作为可选 TSX 扩展点**按需开启——这样既能守住仓库干净，又能用 NSH 独有沙箱热更能力做差异化。NSH 依赖版本必须精确 pin `=x.y.z` 并定期有计划升级，不要裸跟 `main`。
   - **GPUI 选型附加注意**：锁定 `gpui-kit` 版本与精确 `gpui`/`gpui_platform` 版本（直接用 `gpui-kit` 单依赖让它内部 pin），先跑默认官方 `gpui` 后端，遇到静态 CPU 或大量自定义绘制压力后再开启 `gpui-fast` feature 对比，不需要重写组件代码。

---

## 10. 参考来源（均为一手仓库、crates.io 官方 API 或原始基准数据）

- GPUI 官方仓库与 README：<https://github.com/zed-industries/gpui>（crates.io `gpui` 0.3.0、`gpui_platform` 0.3.0 元数据）。
- GPUI Kit 组件库 README 与 crates：<https://github.com/longbridge/gpui-kit>（crates.io `gpui-kit` 1.2.0、`gpui-component` 1.2.0 `Cargo.toml` features、dependencies 与 `src/` 文件清单解包核查；消费端测试范例 `examples/ai_recipes/`）。
- NSH 官方仓库 README 与许可证：<https://github.com/longbridge/nsh>（Apache-2.0；crates.io `nsh-core`/`nsh-base`/`nsh-platform-macos`/`nsh-engine`/`nsh-testing` 0.11.1 元数据、`Cargo.toml` features、`src/` 目录与文档注释解包核查）。
- NSH 纯 Rust 开发文档：<https://nsh.dev/zh-CN/docs/rust>。
- NSH 官方方案对比（含自报的与 GPUI Fast 极限负载对比数字及边界说明）：<https://nsh.dev/zh-CN/docs/comparison/>。
- GPUI vs Native Shell 综述（2026-12-22 数据整理）：<https://gpui-starter.freeoxide.com/blog/gpui-vs-nsh-native-shell/>。
- GUI Bench 原始数据 JSON：<https://huacnlee.github.io/gui-bench/data.json>（运行 `2026-12-24-linux-x64`，Linux/Wayland 144Hz）及 <https://huacnlee.github.io/gui-bench/> 的滚动裁剪说明。
