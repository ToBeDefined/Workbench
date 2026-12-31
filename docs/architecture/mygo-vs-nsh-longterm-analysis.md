# MyGo 与 NSH 长期路线深度对比（含 UI 效果、动画与自验能力专题）

> **后续结论（2026-12-30）**：对比实测后已选择 **NSH** 作为唯一桌面客户端并合入 `main`，MyGo 客户端已移除。本文保留为选型阶段的长期对比分析记录。

> 调研日期：2026-12-30
>
> 前置说明：
> - 讨论中提到的「NyGo」经检索不存在同名 UI 框架，按上下文指 **MyGo**（`egoist/mygo`）。
> - 注意不要与第三方移植项目 `nsgo-dev/nsgo` 混淆：后者是用 Go 复刻 NSH 模型的实验项目（作者自述约对应 NSH **0.3.0** 能力、不支持 TSX），与当前 NSH `0.11.x` 差距很大，**不作为长期主力候选**。本文只在 **MyGo** 与 **NSH** 之间比较。
> - 版本与证据基准：
>   - MyGo：本机 `go.mod` 锁定的 **`v1.0.0-beta.18`**（官方最新 beta 为 beta.19），本地源码 `$GOPATH/pkg/mod/github.com/egoist/mygo@v1.0.0-beta.18`。
>   - NSH：**`v0.11.1`**（crates.io 与本机实测编译探针）及官方文档站 `nsh.dev`（2026-12-30 抓取）；官方性能报告中的帧率数据采集于 `0.8.1` 至 `2026-12-02 main` 不等，正文逐项标明。
>   - 本机实测：纯 Rust NSH `=0.11.1`（`default-features = false` + `editor`/`highlight`/`svg`）在本机默认工具链 `rustc 1.99.1` 下编译通过（319 个普通依赖 crate 冷编译 39.95s、增量 0.85s，`cargo tree` 零 `quickjs`/`nsh-js`）。
> - 关联文档：[`ui-framework-gpui-nsh-evaluation.md`](ui-framework-gpui-nsh-evaluation.md)（GPUI/NSH 首轮评估）、[`rust-server-mygo-native-architecture.md`](rust-server-mygo-native-architecture.md)（现行架构总纲）。本文聚焦 MyGo 与 NSH 的 3–5 年取舍，并补充此前未深挖的动画/视觉细节与测试能力。

---

## 1. 一页结论与决策建议

### 1.1 三个核心判断

1. **NSH 的 UI 效果和动画支持能力很强，属于当前跨端/原生框架的第一梯队。** 它的核心竞争力不是「动画参数多」，而是**动画在平台 UI 线程原生逐帧播放，引擎（跑业务/排版/状态）再忙也不会让动画掉帧，播放期间零业务代码回调**；再叠加物理弹簧打断保速、`decay` 惯性边界反弹、原生组合动画树、40 个开箱即用动效预设、活视图共享元素转场、Apple Liquid Glass 与 14 种 `NSVisualEffectView` 原生材质、连续超椭圆（squircle）圆角，做「有原生质感、跟手的复杂交互」非常顺手。
2. **但不要因此低估 MyGo 的动画底座。** MyGo 的 `ui.Transition` 同样**只步进绘制轨道、不运行 binding 或组件**，支持解析解弹簧（中途改目标保留速度）、Oklab 颜色插值、`Position` 不重排位移、以及 NSH 样式过渡没有的 `Width/Height/Size` 直接尺寸过渡；也有 `Match` + `Fly: true`（官方对标 Keynote Magic Move 的共享飞行）。两者真正的差距在**预设库丰富度、手势惯性/滚动联动声明式体系、共享转场边界场景完整度、真系统玻璃材质**，不在「MyGo 动画会卡」。
3. **3–5 年选谁，取决于产品终局形态，且我们不需要一次性豪赌：**
   - **若终局是「macOS 桌面优先的重度 Super-agent IDE，强调极快迭代、像素级跨端一致、纯 Go 无窗口自验简单直接」**：继续以 **MyGo** 为桌面主力，完成第 8.2 节的 4 项原地加固（去 DTO 双写、切 `markdown.Stream`、ViewModel/Intent 解耦、版本纪律）即可拿到 80% 收益。
   - **若终局是「桌面 + 原生 iOS/Android 远程审批端 + 浏览器远程控制台统一一套组件模型，且产品代码希望收敛到纯 Rust、与 `workstation-server` 共享类型，并看重原生 IME/终端/Dock/共享转场/Liquid Glass」**：**NSH 的长期上限更高**。
   - **推荐落地方式：MyGo 主力不动 + NSH 独立第二客户端并行灰度。** 因为 `workstation-server` 常驻且持有全部任务/账本/审批状态，UI 是无状态客户端（Tern 插件已经是第二个客户端）。新写一个 NSH Rust 客户端连同一个 `~/.workstation/workstation.sock`，与 MyGo App **同时跑同一批真实任务**，用 1–2 周真实体验投票决定谁当默认入口，切错了回滚成本几乎为零。

### 1.2 什么时候重仓 NSH 风险最小（两个客观观察信号）

- **兼容冻结落地**：`longbridge/nsh-compat` 的 README 目前原话仍是 `"No release is recorded yet: nothing is frozen."`（**0 个正式冻结版本**）。等它出现正式冻结记录，并连续覆盖 2–3 个 minor 版本证明老包可在新运行时运行，升级风险才算被工程机制兜住。
- **发布节奏收敛**：NSH 从 `v0.1.0`（2026-10-17）到当前 `0.11.x`，约 74 天发了 11 个 minor，处于高速 breaking 演进期。等节奏明显放缓（或接近/进入 1.0）再全面押注，长期维护成本更可控。

---

## 2. 专题：NSH 的 UI 效果与动画支持能力详评

资料来源：NSH 官方文档 `animation.md`、`styling.md`、`macos.md`、`performance-report.md`（2026-12-30 抓取）。

### 2.1 底层架构：为什么「引擎忙，动画也不卡」

NSH 在原生平台采用 **引擎线程（Engine Thread）+ 平台主线程（UI Thread）** 双线程模型：

- **引擎线程**运行响应式图、业务状态、Taffy 布局计算与文本排版，每轮提交把一批视图变更（`MountBatch`）发给主线程。
- **主线程**持有原生视图与平台动画器。你用 TSX 或 Rust **只描述一次动画，平台随后逐帧播放，不再回调你的代码**。

官方原话：

> **NSH 中的所有动画都运行在 UI 线程上**。你用 TSX 或 Rust 描述一次，平台就逐帧播放……不再回调你的代码。**繁忙的引擎线程不会让动画卡顿，动画运行期间也不消耗你的任何代码**。

**明确在 UI 线程零回调运行的能力**：样式过渡、关键帧样式动画、动效（Motions）、`AnimatedValue` 的 `timing`/`spring`/`decay`、关键帧与组合动画树、`interpolate`、算术节点、`diffClamp`、`scrollValue`/`pan`/`pinch`/`rotation` 联动、`LayoutAnimation`。

**需要每帧跑你代码的例外（官方明确建议少用，改用上面的绑定）**：

- `requestAnimationFrame` 循环（Rust `request_animation_frame`）；
- `onScroll` 事件处理函数（要跟着滚动做视差/顶栏缩放，用 `scrollValue`/`diffClamp` 绑定代替）；
- `PanResponder` 手动逐帧处理拖拽（用 `pan` 手势直接绑定 `translateX/Y` + 松手 `decay` 代替）。

**macOS 渲染层配套优化（AppKit + Core Animation + CoreText）**：

- 文字与 `Canvas` 各自画在**独立 layer** 里：内容或尺寸没变时，移动、滚动、缩放、透明度动画只让 Core Animation 在 GPU 上变换 layer，**不重绘文字/画布内容**。
- 频繁动画的 `Canvas` 在 Core Animation 线程以 `drawsAsynchronously` **异步重放**绘制命令（不占主线程），稳定静态部分保留为图层。
- Display link **随动画停止而停止**：画面不动时不产生任何帧，空闲 CPU 为 0–2%。
- 动画与过渡默认跟随屏幕最高刷新率（ProMotion 120Hz）；支持给单个动画声明 `frameRate` 上限（如加载指示器限 30Hz），**macOS 和 iOS 会据此在只有该动画运行时真的下调屏幕刷新率省电**（Android/Windows 为跳过重绘帧）。

### 2.2 六层动画工具体系（Rust 与 TSX 均为一等 API）

纯 Rust 模式不是「二等公民」：六层工具全部有类型化 Rust API。

| 层级 | 核心能力（Rust / TSX 同名语义） | 在 Workstation 的典型用法 |
|---|---|---|
| 1. 动效 `Motion`（`motion()` / `createMotion()`） | 独立通道：`opacity/translateX/translateY/rotate/rotateX/rotateY/scale/scaleX/scaleY`；约 **40 个内置 `MotionPreset`**（入场 `fadeIn/fadeInUp/zoomIn/popIn/slideInUp/flipInX/Y`，退场 `fadeOut/popOut/slideOutDown`，注意力 `shake/pulse/rubberBand/heartbeat`，循环 `spin/breathe/glow`）；支持自定义 `MotionSpec` 关键帧；**支持给动效配物理弹簧（打断另一动效时保留当前速度平滑转向）**；列表按 index 错峰（建议 `min(index, 10) * 60` 封顶）；退场可先 `await play("fadeOutLeft")` 再删数据并配合 `LayoutAnimation` 补空位；**自动遵循系统「减少动态效果」**（直接落终点） | 时间线新消息增量入场、Gate 审批卡弹入与抖动提醒、Toast 出入场、按钮呼吸/发光态 |
| 2. 样式过渡 `transition` | `.transition()` / `.transition_all()` / `.transition_colors()` / `.transition_opacity()` / `.transition_transform()` / `.transition_shadow()` / `.transition_filter()` / `.transition_clip_path()` / `.transition_mask()`；缓动支持 `cubic-bezier(x1,y1,x2,y2)` 与 **`spring(stiffness, damping, mass)` / `.ease_spring(...)`**；可过渡颜色（背景/边框/文字/阴影色、渐变色标）、不透明度、变换、box-shadow、圆角/边框宽、`blur()` 滤镜半径、`clip-path`、遮罩。**注意：宽高与位置属于布局，不走样式过渡（走 `LayoutAnimation` 或 `AnimatedValue`）** | hover 抬升与阴影加深、Tab/按钮颜色平滑过渡、`active:` 按压缩放回弹、开关切换 |
| 3. 内置关键帧样式动画 | `spin` / `ping` / `pulse` / `bounce`（Tailwind `animate-*` 同名）+ `animationFrameRate` 限帧省电 | Agent 运行中 spinner、待审批脉冲点 |
| 4. 动画值 `AnimatedValue`（`animated_value`） | 住在 UI 线程的数字/值，经 `.bind_opacity`、`.bind_translate_x/y`、`.bind_scale`、`.bind_rotate`、`.bind_transform`、`.bind_background`/`.bind_border_color`/`.bind_color`（颜色插值）绑定视图；驱动方式：`timing`、`spring`（默认 stiffness 170/damping 26/mass 1，**可传初速度 `velocity`，重设目标沿用当前速度**）、**`decay` / `decay_within`（惯性滑行 + 边界 `bounce` 反弹，松手速度接管）**、`keyframes`（CSS 语义：分段缓动、`offset`、迭代/`infinite`、`alternate` 反向、`steps` 跳帧缓动）；组合能力：`interpolate`/`interpolate_colors`（默认 `extrapolate: clamp`，可 `extend`/`identity`）、原生算术 `add/sub/mul/div/modulo`、**`diffClamp`（含 `{snap:true}` 滚动停止自动吸附展开/收起顶栏，全程 UI 线程）**、`setOffset`/`extractOffset` | 手势拖拽卡片松手惯性回弹、滚动时顶栏标题渐进缩放/折叠并吸附、下拉刷新进度形变 |
| 5. 组合动画树（`Animation` / `Animated`） | `sequence`、`parallel(stopTogether)`、`stagger`（支持从 `first/last/center/指定下标` 开始错峰）、`delay`、`loop`（可配迭代次数与每轮重置）、步骤为 `timing`/`spring`/`decay`/`keyframes`；**整棵树在 UI 线程原生连续运行，步骤衔接处无间隙、不回调代码**；返回可 await 的完成布尔值（被打断返回 `false`）；所属视图/组件销毁时无限循环动画自动停止（防泄漏） | 多步骤任务阶段推进编排、Plan 节点依次点亮 + 并行工具卡展开 |
| 6. 布局动画 `LayoutAnimation` | `animate_layout` / `LayoutAnimation.configureNext` 分 **`create`（出现）/`update`（移动或改尺寸）/`delete`（消失）** 三阶段独立配曲线（`easeInEaseOut`/`spring`/`bezier`/**`keyboard` 跟随系统软键盘曲线**）与出现属性（`opacity`/`scale`/`scaleXY`）；支持物理参数弹簧（`LayoutTransition::spring(Spring::from_stiffness(800).damping_ratio(0.6))`，官方给了 Material 3 Expressive 示例）；**局部 `ref.animateLayout(transition)` / `ElementRef::animate_layout`** 只动画该元素及被它推挤的相关兄弟/祖先兄弟，避免整列无关行跟着动（`nsh-base` 的 `Collapsible` 和 `AccordionPanel` 弹簧高度展开即基于此） | 侧栏收展、Plan 列表折叠展开、Gate 卡出现后其余时间线行平滑下移让位、软键盘弹出输入框跟随 |

### 2.3 共享元素转场（NSH 的体系化强项）

- **`sharedElement`（Rust `.shared_element(...)`）**：同一次更新里一个视图离开、另一个视图出现且 key 相同，**两端都是活视图（不是截图）**，新视图从旧视图屏幕位置移动过去，**圆角同步过渡**。
- **`sharedBounds`**：两端内容不同（如卡片 → 详情）时边界移动 + 内容交叉淡化 + 圆角过渡，特定条件下底色保持实色不透底；`sharedResize` 三模式：
  - `layout`（默认）：内容各自布局按曲线滑动，文字中途**不重排**；
  - `clip`：边界裁剪揭示；
  - `scale`：缩略图整体缩放。
- **嵌套与防串**：支持 `sharedBounds` 内嵌套独立飞行的 `sharedElement`（如卡片里一张 Diff 预览图单独飞入详情，文字各自交叉淡化）；`sharedScope` 防止同一 item 在两列同时出现时配错对。
- **与导航和系统能力集成**：`NavPage animation="shared"` 支持页面间共享元素展开/缩回，iOS 侧滑返回、Android 14 预测性返回手势都跟手；**iOS 18 起支持 UIKit 原生 `zoomTransition`**。
- **边界与限制（必须知道）**：
  1. 只配对**同一批更新内**的切换（普通 `when`/`dynamic` 就地复用不触发，`NavPage animation="shared"` 除外）；
  2. 跨 `Dialog` 浮层不配对；
  3. 被回收或滚出视口的源视图不配对；
  4. 带共享 key 的视图切换分支时会**新建视图**（该视图内部滚动位置/输入状态不保留）。
- **Workstation 可用场景**：侧栏/卡片点击展开为任务详情 Hero 区、Diff 文件卡片飞入全屏审阅、多窗口/多栏切换时的视觉连续性。

### 2.4 视觉效果、材质与样式能力

- **颜色与渐变**：支持 `oklch`/`oklab`/`color-mix`，渐变可指定混色空间（srgb、Oklab、oklch 色相路径），支持 `repeating-*` 重复渐变画细网格/斜纹背景；`backgroundClip: "text"`（`.bg_clip_text()`）渐变文字。
  - 文档细节注意：渐变一节写有「在 iOS 上，文本元素不绘制渐变」（上下文指背景渐变铺满文本框），另有 `backgroundClip: "text"` 渐变文字专节；**iOS 上渐变文字建议实测确认**。GPUI 后端不支持渐变填字形（退化为第一个可见颜色，文字背后不画渐变框）；Windows 只用最上层渐变填充字形。
- **圆角**：按角/按边精细控制；**`borderCurve: "continuous"`（Apple 连续超椭圆 squircle 曲率，类名 `corner-squircle`）在 iOS、Android、macOS、Linux、Windows 均支持**（Web 仅 Chromium `corner-shape`）；`overflow_hidden` 同时按圆角裁剪布局内容尺寸。
- **阴影**：多层 CSS `boxShadow`（含 spread 与 **`inset` 内阴影**），可随过渡动画；`filter: drop-shadow(...)` 贴合透明图标字形边缘投射阴影；`textShadow`。
- **滤镜与背景模糊（平台差异最大的地方）**：
  - 视图 `filter`：macOS 支持全部颜色滤镜且额外支持 `blur()`；**iOS 视图滤镜只支持 `opacity`、≤1 的 `brightness`、`drop-shadow`**（iOS 的 `blur` 只支持图片滤镜和 `backdropFilter`！）；Android 12（API 31）起全部颜色滤镜支持，更低版本仅颜色滤镜；Web/Windows 支持视图滤镜（Linux 见下方 `backdropFilter` 特别说明）；**GPUI 只画颜色滤镜和 `drop-shadow`**。多个 `drop-shadow` 在 iOS/macOS/Android 只画最后一个。
  - `backdropFilter`（毛玻璃）：macOS（系统模糊材质近似半径）与 iOS 支持，且 **iOS/macOS 可选系统材质档位**（`ios={{ backdropMaterial: "ultraThin"|"thin"|"regular"|"thick"|"chrome" }}` 或 `.backdrop_material(...)`，半径用于近似控制强度）；Android 12（API 31）起支持；Web 支持；**Linux 和 GPUI 不绘制 `backdropFilter`**（官方渐进式模糊一节原文明确，Linux 上需叠加渐隐 `backgroundImage` 保证文字可读）；Windows 的通用毛玻璃走 `backdrop: { material: "blur" }` 材质属性。
- **Apple Liquid Glass（`glassEffect`）**：
  - `"regular"` / `"clear"`：**iOS 26、macOS 26+ 绘制 Apple 原生 Liquid Glass**；Android 13+ 画外观一致的自有材质（磨砂主体、折射边缘、一圈细边）；更早系统搭配 `backdropFilter` 回退模糊。
  - `"regular interactive"` **互动玻璃**：按压向外扩张、高光随指针/手指移动——注意系统要求更高：**iOS 26、macOS 27+、Android 13+**（macOS 26 上非 interactive 玻璃可用，interactive 需 macOS 27）。
  - `glassTintColor` 染色（iOS 26 / macOS 26 / Android 13+）；玻璃层随尺寸和圆角更新；可用于侧栏、`Dialog`/`Sheet`/`Popover`/`HoverCard`/菜单面板（macOS 超出窗口的弹出框在独立原生面板中仍能折射透出后方内容）。
- **macOS 原生材质 `macOS={{ backdrop: ... }}`（Rust `.macos_backdrop(...)`）**：独立的 `NSVisualEffectView`，无需模糊滤镜。14 种材质（`"titlebar"`、`"selection"`、`"menu"`、`"popover"`（默认）、`"sidebar"`、`"hudWindow"` 等）；`blending: "withinWindow" | "behindWindow"`（`behindWindow` 透出桌面**必须窗口本身透明 `transparent: true`**，材质属性自己不会把窗口变透明）；`state` 为 `"followsWindowActiveState"` / `"active"`（默认）/ `"inactive"`。显式背景色优先于 `glassEffect` 和 `backdropFilter`。
- **Windows 11 `backdrop: { material: "blur" }`**：圆角框内系统背景模糊。官方注意事项：显示它的窗口每帧全量重绘；按祖先裁剪外接矩形裁剪；位于 filter/`mixBlendMode`/3D 变换内时不显示。
- **渐进式毛玻璃配方与性能代价**：官方给出 **5 层 `backdropFilter` + 递增 `maskImage` 线性遮罩**（半径逐层减半叠加）实现顶栏/图片边缘渐进模糊（Rust `.mask_linear(deg(90.0), ...)`）。但官方同时警告：**「每一层在每帧都要模糊窗口内容，所以层数要少、面积要小」**——5 层全屏宽毛玻璃在低端机上有实打实的每帧 GPU 开销，Workstation 只建议在窄侧栏顶栏小面积使用。
- **3D 变换与混合**：`perspective`、独立 `rotateX/rotateY`/`skew`、步骤列表 `transform`（可配动画值驱动 3D 翻转卡片）、`transformOrigin`、`backfaceVisibility`；`mixBlendMode`（macOS 由 Core Animation 视图图层合成滤镜绘制；Android 10/API 29+ 支持；**GPUI 不按混合模式绘制**；GPUI 后端也不旋转图片像素，正放）。
- **交互状态零往返与原生手感**：`active:`/`hover:`/`focus:`/`disabled:` 或 Rust `.active(|s| ...)` 由原生侧直接应用并配 `transition`（如 `active:scale-95`）。macOS 上触控板滚动、轻扫惯性滑行、边缘拉伸回弹与 AppKit 滚动视图一致；**触控板轻点导致的极快按下/抬起也会保证短暂显示 `active:` 视觉反馈**，但回调仍在抬起触发；开启减少动态效果时视觉状态立即释放。

### 2.5 视觉效果与材质平台支持矩阵（速查防踩坑）

| 能力 | macOS (AppKit) | iOS (UIKit) | Android (原生 View) | Windows (Win32/D2D) | Linux (GTK 4) | Web (HTML/CSS) | GPUI 后端 |
|---|---|---|---|---|---|---|---|
| 样式 `transition`（含 spring 缓动） | ✅ | ✅ | ✅ | ✅ | ✅ | ✅（转 CSS transition） | ✅ |
| `LayoutAnimation` / 局部 `animate_layout` | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | 以后端支持为准 |
| `backdropFilter` 毛玻璃 | ✅（近似半径材质） | ✅（5 档原生材质） | API 31+ ✅ | 走 `backdrop` 材质 | ❌ 不绘制 | ✅ | ❌ 不绘制 |
| 视图 `filter: blur()` | ✅ | ❌（仅图片/blur 背景） | API 31+ ✅ | ✅ | 文档未列视图 blur 保证 | ✅ | ❌ |
| `glassEffect` Liquid Glass | 26+ 原生；interactive 需 27+ | 26+ 原生（含 interactive） | 13+ 自有仿玻璃 | 回退模糊 | 回退模糊（无 backdropFilter 时需自兜底） | 回退 CSS blur | 回退/不支持 |
| `NSVisualEffectView` 14 材质 | ✅（`behindWindow` 需透明窗口） | —（用 `backdropMaterial`） | — | — | — | — | — |
| `maskImage` 遮罩 | ✅ | ✅ | ✅ | ✅ | ✅ | ✅ | ❌（硬边不裁） |
| `mixBlendMode` | ✅（合成器截图可见） | ✅ | API 29+ ✅ | ✅ | ✅ | ✅ | ❌（按普通混合） |
| `borderCurve: continuous` 超椭圆 | ✅ | ✅ | ✅ | ✅ | ✅ | Chromium `corner-shape` | 见 GPUI 差异文档 |
| `backgroundClip: text` 渐变文字 | ✅ | 需实测确认 | ✅ | 仅最上层渐变 | ✅ | ✅ | ❌（退化单色） |
| 3D `perspective`/`rotateX/Y` | ✅ | ✅ | ✅ | ✅ | ✅ | CSS 3D | 图片像素不旋转 |

### 2.6 与 MyGo 动画/视觉能力硬碰硬对照

MyGo 事实来源：本地 `$MYGO/docs/ui/motion.md`、`$MYGO/ui` 源码与包文档。

| 维度 | NSH | MyGo (`ui` / `ui.Transition`) | 判断 |
|---|---|---|---|
| 每帧是否重跑组件/binding | 否：平台 UI 线程原生播放，引擎忙也不卡 | 否：`ui.Transition` 只步进绘制轨道，不运行 binding 或组件 | **底层打平**，都不因动画重跑视图函数 |
| 弹簧物理与打断保速 | `spring(stiffness, damping, mass)`、`LayoutTransition::spring` 物理参数弹簧、Motion 弹簧；改目标沿用当前速度 | `Mass/Stiffness/Damping` 解析解弹簧 + `ui.Spring`（Duration+Bounce 的 `Smooth/Snappy/Bouncy` 预设）；中途改目标保留速度平滑转向 | 基本同级；NSH 可直接用于 CSS transition 曲线更方便 |
| 宽高尺寸直接过渡 | 样式过渡不含宽高，需用 `LayoutAnimation`（或局部 `ref.animateLayout`） | `ui.Transition` 直接支持 `Size`/`Width`/`Height` 标志位过渡尺寸 | **MyGo 写单元素尺寸动画更直接**；NSH 的 `LayoutAnimation` 在整列联动位移上更自动 |
| 位置滑动不重排 | `translateX/Y` 变换或 `LayoutAnimation` | `Position: true` 位移滑动不触发重排，另有 `ClipInset` 擦除揭示 | 打平，MyGo `ClipInset` 做揭示很方便 |
| 手势惯性与滚动联动 | **`decay` / `decay_within` 惯性+边界反弹**、`diffClamp`（含 `snap` 吸附）、`scrollValue`/`pan`/`pinch` 声明式绑定 UI 线程值，配原生算术节点 | 手势回调更新 `Signal` + `Spring`/`Transition` 接管；滚动组件自身原生惯性，但声明式滚动联动/惯性物理积木较少 | **NSH 明显更体系化**，写复杂跟手手势代码量少得多 |
| 编排与预设 | **40 个 `MotionPreset`** + `sequence/parallel/stagger/loop` 原生组合树 + CSS `keyframes`（`steps`/`offset`/`alternate`） | `Keyframes` + `ui.Loop` + 手动组合多个 `Transition`，内置命名预设少（我们已在 `motion.go` 自建 magpie 曲线 Token） | **NSH 更丰富开箱即用** |
| 共享元素飞行 | `sharedElement` / `sharedBounds` / `sharedResize` 三模式 / 嵌套飞行 / `sharedScope` / `NavPage animation="shared"` / iOS 18 原生 `zoomTransition`（活视图，非截图） | `Transition.Match` + **`Fly: true`**（官方注释对标 "Keynote's Magic Move"，含 `ScaleContent`） | **两者都有活视图飞行**；NSH 在跨导航、手势返回、嵌套边界与 `sharedBounds` 内容切换上覆盖更全 |
| 颜色/阴影/材质 | Oklab/oklch 混色、多层 inset 阴影、超椭圆 squircle、**真 Apple Liquid Glass + 14 种 `NSVisualEffectView` 原生材质 + interactive 玻璃** | Oklab 颜色插值、多层阴影与圆角过渡、SDF 着色器解析圆角/边框/阴影（任意缩放锐利）、`glass` 插件模拟毛玻璃（非系统原生 Liquid Glass 层） | **要真原生玻璃质感选 NSH（macOS）；要跨平台像素完全一致选 MyGo** |
| 自定义 Shader / 特殊绘制 | `Canvas`（异步命令重放）+ 可选 shader 视图（注意 Android 离屏回读开销） | GPU 自绘管线 + SDF + 自定义着色器自由度高，全平台像素一致 | 做高度定制可视化两者都行，MyGo 像素可预期性更强 |
| 减少动态效果（无障碍） | Motions 与过渡自动遵循 `reducedMotion`（直接落终点/改淡入淡出） | 提供对应 API/环境读取，需组件层显式接入 | NSH 默认行为更省心 |

**一句话总结动画与视觉**：单论「写复杂物理动效和跟手手势的顺手程度 + 苹果原生材质质感」，**NSH 胜在体系完整度和原生集成**；单论「跨平台每个像素长一样、尺寸过渡直观、着色器自由可控」，**MyGo 更可控**。

### 2.7 官方实测帧率与性能证据（连同测试条件一起看）

来自 NSH `performance-report.md`（注意不同小节测量版本与设备不同，官方如实标注了干扰因素）：

| 平台与场景 | 测量条件 | FPS | 帧耗时 | CPU | 解读 |
|---|---|---|---|---|---|
| macOS 真实窗口 jank 基线 | 0.8.1 真实窗口 | — | 动画场景主线程 p95/max **0.17 / 0.24 ms**；1 万行 `List` 滚动 p95/max **1.26 / 2.44 ms**；10 万行 `DataTable` 滚动 p95 **2.7–4.4 ms** | — | 主线程开销极低，远低于 120Hz 的 8.3ms 预算 |
| macOS 引擎流式基准 | 0.8.1 | — | `TextViewStream` 流入一段 **0.19–0.95 ms**；`MarkdownDefinitions` 40KB 替换一次 **0.69–1.8 ms**；10 万×20 列 `DataTable` 滚动一步 **0.09–0.12 ms** | — | 流式回复增量排版非常快 |
| macOS `Animations` 页 | M3 120Hz ProMotion **亮屏** | **119 fps** | 帧 p95 **1.0–2.8 ms** | 14–18% | 满血 ProMotion 表现 |
| macOS 普通组件滚动（`DiffView`/`Editor`/`Terminal`/`TextView`） | 锁屏显示器只刷 ~52Hz 时 | 顶满 ~52 fps | `DiffView` 帧 p95 **0.2 ms**、`Editor` **0.3 ms**、`Terminal` **0.3 ms**、时间线类 `Animations` **0.7–1.3 ms** | 3–7% | 锁屏会拉低 FPS 读数，但看帧耗时便知余量很大（**教训：自测帧率必须亮屏并确认当前刷新率**） |
| macOS 重度实时 `Stocks`（22 条实时走势线+盘口逐笔） | M3 亮屏 / 锁屏 Mac mini | 亮屏 **116–119** / 锁屏 36–38 | 亮屏 p95 **6.7 ms** | 亮屏 **67–71%** | 极端高频全屏数据刷新下 CPU 占用偏高，普通聊天/Diff 场景远低于此 |
| Windows 11 `Animations` 等页 | i7-13700KF + RTX 3060 Ti，4K 144Hz（150% 缩放，窗内 1800×1200 像素） | 基本满 **144 fps** | `Animations` 帧 p95 **1.0–3.6 ms**；`Stocks` p95 3.7–4.3ms | **`Animations` 20–41%**、`Stocks` 36–43%（多数页面超一次刷新比例 0%） | **关键平台差异**：Windows Direct2D 每帧在主线程重画变化区域内所有视图（变大的圆环要重画底下卡片），所以 CPU 明显高于 macOS（Core Animation GPU 直接变换保留 layer）和 Linux（GSK 保留渲染节点）的 5–13% |
| iOS 模拟器逐页（iPhone 18 Pro，iOS 27，60Hz） | Mac 同时高负载跑其他任务，官方注明读数只看上限 | 列表/Diff/Editor/Terminal/Animations 均 **60 fps**；`DataTable` 为 **30 fps** | 滚动帧 p95 普遍 **0.1–0.2 ms**，`Animations` **0.6 ms** | 5–12% | `DataTable` 的 30fps 配 0.2ms p95 是限帧省电策略特征，不是跑不动；模拟器 ProMotion 真机由 display link 跑 120Hz |
| Android 真机逐页（Pixel 10 Pro，Android 17，120Hz，2026-12-02 main 打包 release） | `adb` + `dumpsys gfxinfo` 真实手势四阶段 | 滑动时大多顶满刷新率 | 其余 53 页：**滑动卡顿 ≤1.2%**，丢失 vsync 0，p90 ≤10ms | — | **注意转场短板**：滑动很顺，但页面 push/pop 动画仍在打磨——`Styles` 页打开卡顿 **61–80%**（p90 150–450ms，最慢一帧 UI 线程 <20ms、渲染线程 ~160ms，离屏图层多），多数页返回 pop 前几帧卡顿 **5–15%**；官方对比 11-27 到 12-02 已修复 Shader 打开 52%→0.6–2% 卡顿（#3472）等 |

**对 Workstation 的直接启示**：

- **桌面 macOS 端**：NSH 的动画与滚动流畅度有扎实的数据背书，且 Core Animation 保留图层机制让「卡片位移/缩放/淡入淡出」几乎不花重绘 CPU。
- **Windows 端**：能跑满 144fps，但大面积位移动画的 CPU 占用高于 macOS/Linux，未来做 Windows 客户端时要避免全屏大范围同时位移。
- **手机远程审批端**：NSH 列表滚动（看会话、翻 Diff）非常稳，但**复杂页面进入/返回转场动画目前仍有可测卡顿**。如果手机端首要追求「点开审批丝滑无感」，PoC 阶段必须实测真机 push/pop（或先用简单淡入过渡规避重样式页 push 卡顿）。

---

## 3. 长期组织、维护与升级风险（3–5 年视角）

### 3.1 团队背景、热度与 fork 可自救性

| 维度 | MyGo (`egoist/mygo`) | NSH (`longbridge/nsh`) |
|---|---|---|
| 社区热度（2026-12-30） | **9.1k stars**，MIT | **6k stars**，Apache-2.0 |
| 项目年龄 | 更早，已走过 v0.x 并刚完成 1.0 大重构 | 首个版本 `v0.1.0` 于 2026-10-17 发布，至今约 **74 天** |
| 提交节奏与作者分布（近 20 个提交抽样） | 跨约 14 小时；`egoist` 为主（约 8 个）+ 多名外部贡献者（`521ox`、`firede` 等） | 仅跨约 **3.5 小时**；`huacnlee`、`madcodelife`、`AuroraZiling`、`krhougs` 等多名 Longbridge 专职工程师密集提交 |
| 商业/组织背景 | 个人独立开发者（egoist，以 OpenUptime 赞助等方式维持），精力集中于个人开源产品 | 商业公司（Longbridge 证券）专职团队，工程投入强度高、测试/文档/工具链极其扎实 |
| 第一优先级方向 | 通用桌面/移动原生应用框架（自绘 GPU），桌面与移动并重 | **服务 Longbridge 自家跨端交易产品与 TSX 插件下发**。官方 `rust.md` 明确写：「**TSX 适合大多数应用**」，`nsh init` 默认模板是 TS；纯 Rust 模板定位为「核心是庞大、复杂业务逻辑的应用」（交易、编辑器、数据密集工具） |
| 源码与 fork 自救难度 | **纯 Go + `purego`/`dlopen`**（桌面 `CGO_ENABLED=0`），代码库自包含、体量小，个人 fork 改 bug、跟系统 API 的心智与编译门槛都低 | Rust workspace 巨大（引擎、Taffy 布局、各平台桥、Oxc/rolldown 打包链、QuickJS 绑定、签名包 PKI、CLI、模拟器管理），**个人 fork 并长期 rebase 上游的难度显著更高** |
| 战略风险点 | 个人作者精力与方向集中（bus factor = 1）；作者同时维护 MyGo 原生 `ui` 与早期 WebView 路线（当前主推原生 `ui`），需关注路线精力分配 | 公司战略优先（例如更偏向 TSX 生态、移动端或内部交易需求）；纯 Rust 桌面属于被官方支持但非默认主力的细分路径，遇到问题个人难以独自维护整个上游 workspace |

**长期判断**：3–5 年尺度上，**「商业团队高投入 + 非默认路径」与「个人作者高自治 + 代码极易 fork」各有风险**。MyGo 的风险是「人」，但它代码好 fork；NSH 的风险是「方向与复杂度」，单靠个人很难长期维护一个分叉版 NSH，所以选 NSH 必须尽量贴近上游主线、少改框架内部。

### 3.2 版本稳定性与兼容承诺的真实含金量

- **MyGo：已经痛过一次，正在接近 1.0 稳定期。**
  - 事实：`docs/ui/migration.md` 记录了 v0.x（immediate，每帧重跑视图）到 1.0（retained signal，组件函数只跑一次、绑定信号）的大换代，官方提供 `mygo migrate-ui` 自动迁移 CLI。
  - 第三方生态断层实证：`lobe-mygo`（v0.10）、`shadcn-ui-mygo`（v0.11）、`uix`（v0.4）等社区组件库大量卡在旧版 API 上——所以我们此前接入 CrychicUI 时专门做了 `v1.0.0-beta.18` 兼容验证，并强制经 `internal/components` 适配层隔离。
  - 好消息：当前已是 `v1.0.0-beta.18`（最新 beta.19），**离 1.0 正式 semver 承诺冻结比 NSH 的 0.11 更近**。策略：1.0 正式版发布前非必要不追 beta，正式版后只跟正式 tag。
- **NSH：兼容工程框架设计得很认真，但目前「还没冻过任何版本」，且主保 TSX 编译包。**
  - 正面：有独立的 `nsh-compat` 仓库与 `cargo xtask compat` CI 设计（老版本编译的包在新运行时运行；只留别名、类型只放宽、行为变更 opt-in、安全修复例外），这在同类框架里是非常超前的设计。
  - 现实约束一：`longbridge/nsh-compat` README 原话 **`"No release is recorded yet: nothing is frozen."`** —— 机制有了，**实际冻结记录为 0**。
  - 现实约束二：其兼容承诺的核心保护对象是 **TSX 编译产物与运行时契约**（`runtime.txt`、`types/`、`tailwind.txt`）。对于**纯 Rust crate 应用**，上游改 Rust 函数签名、trait 或 struct 字段时，`cargo build` 源码编译兼容**仍需靠精确锁版本 `=0.11.1` 并自己跑升级测试兜底**。

### 3.3 语言栈、线程安全与迭代效率的长期账

| 维度 | MyGo（Go UI + Rust `workstation-server`） | NSH 纯 Rust（UI 与 Server 同语言） |
|---|---|---|
| 类型契约 | Rust DTO ↔ Go struct 双写，字段漂移靠联调或测试发现（需引入代码生成解决） | **共享 `workstation-proto` crate**，请求/响应/事件 DTO 编译期一致，零序列化猜测 |
| 线程安全边界 | Go 允许任意 goroutine 调用非线程安全的 `Signal.Set`——我们此前 App 频繁 panic exit-2 的根因正是后台 goroutine 漏走 `poster` 直接写信号（已在 `ad7c2aa` 修复并加 `-race` 风暴测试）。语言本身不拦你，靠纪律与 race 检测 | Rust 所有权 + `Send`/`Sync` + 引擎线程边界在**编译期**阻止跨线程乱改信号；`run_on_main_thread` / `cx.run_on_main_thread` 语义清晰（引擎继续工作，`await` 拿结果） |
| 重计算放置 | UI 侧重计算放 goroutine，结果经 poster 回主线程 | `spawn` 在引擎线程跑 async，`background`/`blocking` 跑后台线程；文本排版、列表虚拟化、Markdown 解析本就在引擎线程/原生层，不占 UI 主线程 |
| 开发修改反馈 | `go build` 秒级，重启 App；纯 Go 交叉编译极快 | 纯 Rust 模式无热更，改代码需重新编译重启（TSX 模式才有 HMR；纯 Rust 上叠加 TSX 页面需引入 QuickJS，纯 Rust 模式则不带） |
| **为什么「无热更」对我们伤害很小** | — | **因为 `workstation-server` 常驻持有全部状态，UI 无状态**。NSH 纯 Rust 重启后重连 `~/.workstation/workstation.sock` 拉一次 `overview` + `mission` 即恢复现场。本机实测纯 Rust NSH 增量编译仅 **0.85s**，加上重启与重连，完整「改代码 → 看到真实现场」循环约 **2.5s**，接近热更体验。 |
| 编译规模与缓存（本机实测） | Go 编译通常 1–3s | 裸核心 Rust 模板官方称首次只编译约 **60 个 crate**；我们加 `editor`/`highlight`/`svg` 实测 **319 个依赖 crate**，冷编译 **39.95s**、增量 **0.85s**（对比 GPUI 516 个 crate，见前篇评估）。NSH 官方还推荐 `huacnlee/cargo`（作者 fork 的 Cargo，跨项目与多 git worktree 共享依赖编译缓存并自动限制 target 目录体积）——对我们这种多 worktree 并行开发场景能省大量磁盘与冷编译，但属可选外部工具链依赖。 |
| UI 崩溃对任务的影响 | UI 是独立进程，UI panic 杀掉桌面 App **不影响后台 `workstation-server` 和正在跑的 Agent** | 同理，纯 Rust NSH App 也是连 `workstation-server` 的独立客户端进程，崩溃不杀任务。 |

---

## 4. 核心开发场景组件与日常体验硬碰硬

| 能力 | MyGo（`v1.0.0-beta.18`） | NSH（`0.11.x`） | 对工作台的影响 |
|---|---|---|---|
| **代码编辑器 `Editor`** | `ui/editor`：对标 Zed 编辑器——多光标、折叠、软换行、查找替换、补全+snippets、hover、诊断、inlay hints、语义 token/LSP 回调、**minimap**、代码块 `SetBlocks`；只排可见行（官方称百万行像十行一样滚）；包内约 130 个测试文件（含 `ime_lifecycle_test.go`） | `Editor`：**50+ 语言内置高亮**（syntect/two-face）、多光标/折叠/换行/查找替换/诊断/装饰、补全列表、inline completion、定义跳转链接、LSP 形状 `CompletionItem`（含 `incomplete`）、**UTF-16 位置（直接对齐 LSP 协议）**、语义 token、`foldRanges`、**自带基于主题 token 的默认皮肤**（默认 `font-mono` 13pt/20pt 行高、行号、当前行、缩进参考线） | **两者都不内建多 LSP 进程生命周期管理**（需应用自己起 LSP server 并回调喂数据，我们 `workstation-server` 可统一做 LSP 网关给所有客户端喂，避免每个 UI 各起一份）。MyGo 有 minimap；NSH 自带好看默认皮 + UTF-16 位置更省心 |
| **中文输入法与键盘细节** | 自绘文本输入，有专门 `ime_lifecycle_test.go` 生命周期测试；候选窗定位与复杂组字边界 case 取决于自绘层覆盖度 | **平台原生输入路径**（`Editor` 明确走平台原生输入；macOS `Input`/`Editor` 实现 `NSTextInputClient`）：拼音/假名/dead keys 按原生文本框工作。文档明确保证：**① 组字期间 `Escape` 先取消组字；② 确认组字的 `Return` 不触发提交；③ 组字期间应用快捷键（包括 `when: "always"`）全部让路给输入法**；④ 非美式键盘布局（西里尔/希腊等）下 Cmd+C 仍按物理键位触发；⑤ Mac 标准键位齐全（Option+方向键按词、Ctrl+A/E/K、Cmd+Z 撤销重做） | **NSH 明显更稳**。对中文用户高频在输入框里用拼音给 Agent 下指令的场景，「组字按回车误发送」「组字按 Esc 把弹窗关了」「组字时按空格/字母触发全局快捷键」这三类恼火 bug，NSH 在框架层就解决了 |
| **Diff 审阅 `DiffView`** | 对标 Pierre：Split/Unified、词级 diff、折叠未变区、行批注、**新侧可直接编辑**、**hunk revert / 写 patch**；超 1 万行或 1MB 自动后台线程算 diff 不卡 UI；限制：Split↔Unified 切换需 remount | Split/Unified、词高亮、折叠、编辑器同款语法高亮色、每处改动操作、行批注、原生文本选择；实测滚动帧 p95 极低（macOS 0.2ms / iOS 0.1ms） | 都能胜任 GitLab/本地 Diff 审阅。**MyGo 内建「新侧编辑 + hunk revert 写 patch」更省事**；NSH 原生选择复制与中文批注输入更自然 |
| **流式 Markdown** | `ui/markdown` 有 **`markdown.Stream(src, done, *Options)` 专用流式渲染器**（`markdown/view.go`：半写完的末尾按最可能补全形态预览、新文本匀速淡入；支持 GFM 表格/任务列表/警告/脚注/公式）。**注意：我们当前 `StreamText` 还在用 `markdown.View`，切到 `markdown.Stream` 是低成本原地优化** | `TextView`：流式增量解析（`TextViewStream` 流入一段实测 **0.19–0.95 ms**；40KB `MarkdownDefinitions` 替换 **0.69–1.8 ms**）+ **CJK 避头尾排版** + 引擎线程排版不占主线程 | 两边都有真流式方案，**不需要为了流式 Markdown 换框架**，先在 MyGo 把 `markdown.Stream` 接上即可 |
| **内置终端 `Terminal`** | **无内置终端组件**（需自接 PTY + 自绘字符网格，或用外部终端/网页方案） | **内置 `Terminal` 组件**：用平台文字引擎绘制，`term` feature 只增加 `vte` 终端模拟器、**不含 JS**；实测滚动帧 p95 macOS 0.3ms / iOS 0.1ms | **NSH 直接省掉一块硬自研**。内嵌 Agent 交互式终端（`omp` 原始输出/交互式 CLI 调试）开箱可用 |
| **停靠布局 `Dock`** | **无内置 Dock 管理器**（当前分栏/侧栏收展为我们自绘） | **内置 `Dock`**：拖拽分栏、面板移动时**保留面板内容状态**、布局持久化；实测 Windows/Linux 滚动帧 p95 0.5ms | 你之前明确提过「随意开启窗口/分栏、深度集成」的需求——**NSH `Dock` 正好对口**，MyGo 则需继续自研 |
| **窗口/标题栏/系统面板** | 我们已手写实现隐藏标题栏 + 红绿灯避让 + 拖拽 + 双击缩放；多窗口需自行管理 | 内建 `TitleBarStyle::Hidden` + `.window_drag(true)` + **`title_bar()` 自动返回系统按钮 `left/right` 占用宽度并随全屏进出自动更新** + `.window_control(WindowControl::Close)`；`window()` 开多窗口；`AlertDialog` 直接弹原生 `NSAlert`（窗口不可见时单独置顶接收回答）；`file_dialog()`、`open_path`、`reveal_path`（访达显示）、`move_to_trash`；`presenting_view`/`native_view` 锚定系统分享/popover/sheet | NSH 在**多窗口、原生系统对话框/菜单/拖拽手势光标（`grabbing` 持续闭合手形）**等桌面细节封装更全 |

---

## 5. 跨平台覆盖、包体与分发（面向远程与未来手机端）

### 5.1 目标平台与渲染方式

| 平台 | MyGo | NSH | 长期差异要点 |
|---|---|---|---|
| macOS | 自绘 GPU（Metal 等），`CGO_ENABLED=0` 纯 Go 运行，`purego` 直调系统 API | AppKit + Core Animation + CoreText（最低 **macOS 14+**） | MyGo 像素跨平台一致；NSH 原生观感、输入法与材质最强 |
| Windows | 自绘 GPU，`CGO_ENABLED=0` | Win32 + Direct2D（最低 **Windows 10 1809+**；用 `<WebView>` 才需 WebView2） | NSH Windows 大面积动效 CPU 偏高（见 2.7） |
| Linux | 自绘 GPU，`CGO_ENABLED=0`，**不依赖 GTK/WebKit**，老发行版部署面宽 | **依赖 GTK 4.14+ 与 glibc 2.39**（Ubuntu 24.04+；Ubuntu 22.04 等老 LTS 跑不了官方构建）；用 WebView 另需 WebKitGTK 6.0，音视频需 GStreamer | **MyGo Linux 部署兼容性明显更好**；NSH 在 Linux 还缺 `backdropFilter` |
| iOS | cgo 链接，内容自绘 GPU + UIKit 原生导航/交互壳 | **纯 UIKit 原生 View 模型**（最低 **iOS 15.0+**，ProMotion 通过 `CADisableMinimumFrameDurationOnPhone` 跑 120Hz） | NSH 手机端是更彻底的系统原生控件行为（菜单、Sheet、输入、辅助功能） |
| Android | cgo 链接，自绘内容 + Material 导航壳 | **原生 Android View 模型**（最低 **Android 8 / API 26+**） | 同上；注意 NSH Android 页面 push/pop 转场仍在打磨 |
| Web（浏览器远程控制台） | WASM + WebGL Canvas **自绘像素** | **WASM Rust 引擎 + 真 HTML 元素与 CSS**（`web.md` 明确：即使纯 Rust 应用，crate 编译进 `nsh.wasm` 负责组件状态与 Taffy 布局，输出 JSON 批次给 `nsh.js` 做 DOM 更新；文本在 Rust 里用浏览器 `measureText` 度量后逐段绘制；原生动画在 WASM Rust 中由 `requestAnimationFrame` 驱动，**每帧不过 JS**；官方称整个 Rust gallery 的 `nsh.wasm` 为 **3.3 MB，brotli 后 0.75 MB**） | **NSH Web 是真 DOM**：原生文字选择、浏览器页内查找、原生输入框/IME、无障碍语义天然可用；MyGo Canvas 方案胜在像素一致，但浏览器文本选择与可访问性弱 |
| 其他后端 | 无 | **TUI 后端**（同一组件模型渲染成终端 Cell 网格，支持 `ratatui` 嵌入与 `--target tui` Cell JSON 断言）；**GPUI 后端**（用 `AppView` 把 NSH 应用嵌进 GPUI 应用里——如果未来想拥抱 Zed/GPUI 生态，NSH 多了一条桥） | NSH 的「一套模型多渲染目标」广度更大，对远程控制形态（Web 真 DOM、SSH 终端 TUI）是实打实的加分 |

### 5.2 包体、内存、启动与自更新

- **NSH 官方实测（`performance-report.md`，release 构建）**：
  - macOS：Rust hello world 空闲 Footprint **~22 MB**（参照：纯 AppKit label 窗口 18.8 MB），窗口上屏比原生 AppKit 晚约 **10–30 ms**。只开 `svg` feature 的 Rust 模板可执行文件 **13.8 MB（压缩后 6.6 MB）**；开满所有 feature（编辑器/终端/公式/高亮/shader 等）为 **19.0 MB（压缩后 9.1 MB）**——实证 **`default-features = false` 按需裁剪非常有效**。
  - Windows：Rust hello world `.exe` **27.4 MB**（zip 11.7 MB），空闲专用工作集 **~14 MB**。
  - Linux：相比裸 GTK 4 label 窗口，私有脏页只增加 **+3.9 MiB（Cairo）~ +4.9 MiB（GL）**（其余 RSS 大头是 GTK 和 GPU 驱动本身）。
  - Android：Pixel 10 Pro 冷启动到第一帧中位数 **103 ms**，首页 PSS **247–251 MB**（其中图形缓冲/GPU 纹理 155–159 MB），APK **22.3 MB**（`libnsh.so` 解压后 45.1 MB、APK 内 20.7 MB——含 QuickJS 的 TSX 运行时口径）。
- **MyGo 本机现状**：`Workstation.app` 单二进制约 **20 MB**（基础骨架 README 记约 15 MB），空闲内存与冷启动同属轻量级。
- **打包、签名与更新**：
  - MyGo：Go 工具链一把梭，内置 macOS 签名/公证/打包与类 Sparkle 增量自更新支持，不依赖外部 CLI 运行时下载组件。
  - NSH：统一 `nsh` CLI（`brew install longbridge/tap/nsh` 或安装脚本，`NSH_VERSION=v0.11.1` 可锁版本）负责 `nsh run` / `nsh package`（签名、公证、App Store/MS Store 等发布）、`nsh test`，以及 `nsh-updater` / App Updates 自更新体系；非本机平台运行时组件（iOS/Android/Web/GPUI 运行时）按需自动下载到缓存。额外维护一个外部 CLI 版本与 Rust crate 版本对齐（用 `NSH_VERSION` 与 `=0.11.1` 锁死即可）。

---

## 6. 动态 AI 界面能力与「安全第一」的长期路线

NSH 相比 MyGo 有一个独特的叙事：**AI 在运行时生成 TSX 界面，打成签名包下发到已安装的 App 内运行**（`nsh` 支持签名包 + QuickJS 沙箱；纯 Rust 应用平时不带 QuickJS，只有显式挂载 TSX 扩展页面时才引入）。

### 6.1 安全红线（读官方沙箱文档必须记住的事实）

1. **默认沙箱并不安全收紧**：NSH 官方沙箱文档明确——**独立 App 如果不在 `nsh.json` 里声明 `"capabilities"`，默认不做能力限制，也不设内存/执行时间上限**。「不写就是放开」，这与最小权限直觉相反。
2. **Workstation 若未来运行 AI 生成的 TSX，必须满足的硬约束**：
   - 必须作为**嵌入子视图（`AppView`）**由宿主 Rust 代码显式创建，绝不以无配置独立入口运行；
   - 宿主强制传入 `limits`（例如内存上限 64 MB、单次 CPU 调用 100 ms、渲染节点数上限）与 `granted_capabilities`；
   - **能力白名单只给自定义 `host` 桥函数**（桥接 `workstation-server` 的只读查询与审批意图提交），**显式禁掉 `network`、`webview`、`clipboard`、`fs`**；
   - 所有出网请求、GitLab Token、SSH 密钥、DPoP 私钥、TOTP 与远程审批签名**只存在于 `workstation-server`**，沙箱 UI 永远拿不到凭证本体，只能发起「意图」并由 Server 鉴权、审计、执行（完全符合我们已定的远程安全第一原则）。
   - 供应链约束：开启 TSX 沙箱意味着 App 二进制要链入 QuickJS（破坏纯 Rust 零 JS VM 的纯净性，增加约 2–5 MB 体积与新的 CVE 攻击面），需要单独评审。

### 6.2 更稳的通用路线：白名单 JSON Schema → 原生组件树（优先推荐）

无论最终选 MyGo 还是 NSH，**80% 的「AI 动态生成界面」需求其实不需要下发代码**：

- Super-agent 在 `workstation-server` 侧输出**受限 JSON Schema**（只允许 `Card`、`Row`、`Badge`、`Stat`、`Markdown`、`CodeBlock`、`DiffSummary`、`ChoiceGroup`、`ConfirmForm`、`ApproveButton` 等白名单组件与字段，绑定 Server 侧已鉴权的数据 ID 和动作 ID）。
- 客户端用一个 **200–400 行的解释器**把 JSON 渲染成原生组件（MyGo 用 `ui` 组件写一份；NSH 用 `nsh-base` 组件写一份），动作只回调 `OnIntent(actionID, payload)` 发给 `workstation-server`。
- **优势**：纯数据零代码执行、天然通过权限 scope 与 Schema 校验、可完整落审计日志、性能可控，且 MyGo 现在就能做、不引入 QuickJS。只有确实需要复杂本地交互（如自定义小画布工具）时，才考虑 NSH 的签名沙箱 TSX。

---

## 7. 无人值守自验能力对比（重要修正与最新核实）

你的硬要求是「尽量不要让我参与验证，你可以自行验证」。这部分直接决定 AI 能不能自己看到 UI 对不对、动画顺不顺。

### 7.1 对此前评估文档的重要修正

在 `ui-framework-gpui-nsh-evaluation.md` 中，我们基于 `nsh-testing`（cargo test）的判断写了「NSH 测试无像素 PNG，macOS 要自研 AppKit `NSBitmapImageRep`」。

本次通读官方 `testing-and-trace.md` 与 `macos.md` 后确认：**那个结论只对 `cargo test` 里的 `nsh_testing::Headless` 成立，对 `nsh test --target macos --headless` 不成立。** NSH CLI 驱动的真实平台 `--headless` 模式自带完整的**离屏全帧率绘制 + PNG 截图 + 暂停平台时钟逐帧截图**能力，**不需要自研 AppKit 截图代码**。

### 7.2 三档测试方式真实能力对照

| 档位 | MyGo | NSH | 评价 |
|---|---|---|---|
| ① 极速无窗口逻辑/布局测试 | `ui.NewTester`（`go test`）：**完全不开窗**，CPU 光栅化直接产出像素 **`tst.Image()` PNG**，单语言 Go 一个命令跑完，支持逐帧推进验证多帧插值 | `cargo test` + `nsh_testing::Headless`：纯 Rust（默认 feature 不含 QuickJS），60Hz 显示帧与手动时钟（`pause_clock`/`run_for`/`fast_forward`），支持 Playwright 风格选择器（`text:`、`id:`、`>> nth=0` 等）、`layout` 溢出断言、`viewStyle`（返回 CSS 解析后颜色与 `boxShadow` 每层 x/y/blur/spread/color/inset）。**不绘制像素**；默认 `ApproxTextEngine` 按 `0.55×字号` 估字宽，中文排版断言需传 `CoreTextEngine`；`viewStyle` 在动画进行中返回**终值**而非当前帧 | 纯速度/零依赖：MyGo 略胜（纯 Go 无需 Rust 重链、且自带像素）；NSH 纯 Rust 写断言体验也很好，本机实测 `Headless` 按钮点击测试本身仅 **0.02s** |
| ② 真实平台像素截图与逐帧动画验证 | `ui.Tester` 步进 + `Image()`：确定性极高，无需登录图形会话，截的就是 MyGo 自绘结果 | **`nsh test --target macos --headless`**：**屏幕上什么都不出现**（无窗口、无 Dock 图标、无托盘、不抢键盘），但应用在 macOS 平台开发 host 中**以完整帧率离屏绘制**并走平台输入。`await app.screenshot("out.png")` 返回并保存 **PNG `Uint8Array`**。纯 Rust 应用只需写 `.test.tsx` 驱动调 `open(".")`——官方 `rust.md` 确认 host 直接运行你的 **Rust root**（应用本身不链 QuickJS）。<br>**逐帧动画截图杀手锏**：`await app.clock.pause()` 后，**macOS / Windows / Linux 上的平台原生动画也按被暂停的时钟计时**（iOS/Android 真目标抛 `ERR_NSH_TEST_UNSUPPORTED`），执行 `await app.clock.runFor(ms)` 后 `screenshot()` 得到的就是**精确第 N 毫秒的画面**（图片淡入和 GIF 仍按真实时间）。<br>**防误报细节**：截图前自动等应用静止（连续 100ms 无渲染、无自终止动画，最多等 2s），macOS 上还额外等窗口内图片读取/解码/绘制/淡入完成（最多 5s，超时照常截图并在日志列出缺图文件名）；点击被遮挡（如透明顶栏、右键菜单盖住）的视图会以 `ERR_NSH_TEST_COVERED` **失败而不是点错地方**。<br>**材质截图**：合成器截图能显示 `mixBlendMode` 和 `NSVisualEffectView` 材质，进程内截图回退则不能（需确认跑通的是合成器路径）。 | **NSH 追平甚至部分反超**：真平台像素 + 原生动画暂停时钟逐帧截图 + 跨平台 `--target windows/linux/ios/android/web` 同一套测试 API。代价：需要本机处于**已登录的图形会话**（纯 SSH 无 window server 会话不行，本机 Mac 完全满足），且像素截图驱动脚本需写少量 TS（或用 stdin 管道传给 `nsh test`，无需把它编进产品） |
| ③ 调试期抓现场与性能诊断 | 已装有 App 需自己抓屏/日志 | **`nsh test --attach`**：直接附着正在运行的 `nsh run`/`nsh dev` 会话（包括热更新多次后的脏现场），从 stdin 执行 `await app.screenshot("now.png")` 立即抓图。<br>**内置 `--fps` 屏幕性能监视器**（`AppOptions { fps: true }` 或 `NSH_FPS=1`）：右上角显示 FPS、刷新间隔 p95/gap、主线程每帧耗时与 p95/掉帧率、`CORE` commit 耗时、引擎↔主线程 `HOP` 等待、CPU/GPU/MEM 与 120 帧柱状图，可折叠成小药丸，**默认关闭零开销**。另外 NSH 还有 `--trace` 打印每次原生视图操作及耗时（首帧/点击/滚动），支持把「工作量」写成断言 | NSH 在「AI 远程诊断正在运行的 App 为什么卡/为什么长歪」上工具链更现代 |

---

## 8. 迁移成本盘点与可逆落地路线图

### 8.1 换 UI 框架时，什么 100% 保留，什么要重写（按实测代码量算）

我们对当前仓库 `apps/desktop` 实测统计（2026-12-30）：

- Go 文件共 **38 个**，总计 **8,440 行**：其中非测试代码 **6,783 行**，测试代码 **1,657 行**。

| 资产类别 | 换成 NSH 时的去向 | 说明 |
|---|---|---|
| `workstation-server` 全部 Rust 后端（ACP 多 Agent 接入、omp 集成、Super-agent 自主闭环与自修复、任务账本/时间线/DAG/移动流水线、多仓/多目录/Worktree Project 管理与并行互斥锁、GitLab Diff RPC、SQLite 防巨表治理、远程安全/DPoP/TOTP 网关） | **100% 保留，零改动** | 核心价值与最重资产都在 Server |
| 协议契约、CLI、Tern 插件、后端测试、`workstation-proto`（若抽出） | **100% 保留** | NSH 客户端只是新增一个连 `workstation.sock` 的客户端，与 MyGo App、Tern 插件平级 |
| `apps/desktop` 非测试 Go 代码（6,783 行） | **需要重写为 Rust NSH 视图与客户端逻辑** | 粗分：视图与组件布局约 3–3.5k 行、状态绑定与交互逻辑约 1.5–2k 行、RPC/WSS/DPoP/TOTP/本地 socket 客户端约 1.3–1.5k 行。用 Rust 写 + 共享 `workstation-proto` 类型，估工作量 **3–5 人日原型、1–2 周全功能追平** |
| `apps/desktop` 测试 Go 代码（1,657 行） | **部分保留逻辑思想、重写测试载体** | 纯状态机/数据转换测试迁到 Rust 单元测试；UI 交互与截图测试改写为 `nsh_testing` + `nsh test --target macos --headless` |

**结论**：切换的爆炸半径被限制在 `apps/desktop` 一个目录内（约 8.4k 行 Go），后端、流水线、安全、协议零影响——这正是我们坚持前后端分离架构换来的底气。

### 8.2 近期继续以 MyGo 为主力时的 4 项原地加固（投入小、收益立现）

1. **消灭 Rust ↔ Go DTO 双写漂移**：
   - 把 RPC 请求/响应/事件 DTO 在 Rust 侧收敛为 `workstation-proto` crate，引入 `tygo`（或 JSON Schema 生成 Go struct）在 CI 自动生成并校验 `apps/desktop/internal/rpc/types_gen.go`，生成文件禁止手改。
2. **流式 Markdown 立即切 `markdown.Stream` + 刷新合并**：
   - 当前 `StreamText` 用的是全量 `markdown.View`，改为官方专为 LLM 设计的 `markdown.Stream(src, done, opts)`（支持半写结构预测与匀速淡入），配合 16–30fps 合并 `Signal` 刷新（流式 token 高频到达时不必每 token 触发一次排版提交）。
3. **ViewModel 与 Intent 解耦（同时是为 NSH PoC 铺路）**：
   - 在 `apps/desktop/internal/` 明确一层纯数据/纯逻辑的 `ViewModel` 接口与 `Intents` 回调接口（如 `ApproveGate(id)`、`SendSteer(taskID, text)`），视图组件只依赖接口、不直接拼 RPC。这一层做完，即使未来迁到 NSH，视图状态映射逻辑也能直接照搬语义。
4. **版本与依赖纪律**：
   - MyGo 只跟正式 `v1.0.0` 及后续 patch/minor tag（beta 期不追非必要 beta）；第三方组件库一律经 `internal/components` 适配层隔离（如现在的 CrychicUI）；每次升级必跑全量 `./scripts/verify.sh`（含 `uivet`、`-race` 风暴测试、逐帧动画像素测试与离屏 PNG 截图审查）。

### 8.3 NSH 第二客户端 PoC 落地方案（不删 MyGo，2–3 天见真章）

目录：`apps/desktop-nsh`（独立工程，不污染现有 `apps/desktop`）。

**两种工程组织方式（按 PoC 目的选）**：

- **方式 A：官方 Rust 模板 + `nsh` CLI（推荐用于本次 PoC，验证链路最全）**
  - `NSH_VERSION=v0.11.1` 固定 CLI 版本；`nsh init apps/desktop-nsh --template rust`。
  - `nsh.json` 关键配置：`{ "name": "Workstation NSH", "rust": ".", "root": "App", "theme": "theme.json", "appearance": "dark" }`。
  - 官方保证：配置 `"rust"` + `"root"` 后，`nsh run` / `nsh package` 构建的运行器直接挂载你的 Rust 根组件，**不链接 QuickJS**；纯核心首次只编约 60 个 crate。
  - 直接可用官方能力：`nsh run`（`Cmd+R` 重载最新构建）、`nsh package --target macos`（签名/公证）、`nsh test --target macos --headless`（离屏 PNG 截图 + `clock.pause` 逐帧动画截图），以及后续 `--target ios` / `android` / `web` 跨端验证。
  - 依赖 `Cargo.toml` 里按需开 feature（核心思路同我们已验证的纯 Rust 配置：只开 `"editor"`、`"highlight"`、`"term"`、`"svg"`，不开 `"js"`/`"shader"`/`"crypto"`/`"zlib"`，确保 `cargo tree` 无 QuickJS）。
- **方式 B：纯 Cargo workspace 依赖（不装 `nsh` CLI 时备选，已本机实测可编）**
  - 我们已实测可编译的配置（`rustc 1.99.1` 即可）：
    ```toml
    [dependencies]
    nsh-core = { version = "=0.11.1", default-features = false }
    nsh-engine = { version = "=0.11.1", default-features = false }
    nsh-base = { version = "=0.11.1", default-features = false, features = ["editor", "highlight", "term", "svg"] }
    nsh-platform-macos = { version = "=0.11.1", default-features = false, features = ["editor", "highlight", "term", "svg"] }

    [dev-dependencies]
    nsh-testing = { version = "=0.11.1", default-features = false }
    ```
  - 优点：完全融入现有 Cargo 构建，`cargo test` 直接跑 `Headless`，零外部 CLI 依赖；缺点：跨端打包和离屏像素 PNG 截图测试要再借助 `nsh` CLI 或自行封装。

**Day 1–3 最小垂直切片（全部连真实 `~/.workstation/workstation.sock`）**：

1. **先做 `workstation-ui` 皮肤层**：`nsh-base` 的基础控件（如 `button()`）是**无样式行为组件**（行为/焦点/键盘/无障碍归它，颜色圆角阴影由我们用 `theme()` token 封装自己的 `workstation_button`、`workstation_card`、`workstation_badge`）。一次性写好深色皮肤与间距/圆角 Token（`Editor`/`DiffView`/`TextView` 本身自带基于主题 token 的默认外观，不用从零画皮）。
2. **三栏工作台骨架**：用内置 **`Dock`** 做「左任务列表 / 中会话与计划流 / 右 Diff 或终端审阅」可拖拽布局（布局持久化到本地 JSON）；窗口用 `TitleBarStyle::Hidden` + `.window_drag(true)` + `title_bar().left` 自动避让红绿灯。
3. **会话流与 Gate**：`TextView` 流式 Markdown + `motion()`（`fadeInUp` + 弹簧）新消息入场 + `LayoutAnimation` 折叠工具卡；跨子标签 Gate 置顶横幅。
4. **重型组件**：接入 `DiffView`（连现有 Diff RPC）与内置 `Terminal`（或模拟终端输出验证 `vte` 渲染），验证多窗口 `window()` 弹出独立审阅窗。
5. **Rust 网络层**：复用/抽取 `workstation-proto` Rust 类型，用 `tokio` + Unix socket / `tokio-tungstenite` WSS + DPoP 签名实现与 MyGo 客户端一致的 RPC 与推送订阅。

**6 个量化验收指标（全程 AI 自行跑，无需用户参与）**：

| 编号 | 验收项 | 通过标准 | 验证手段 |
|---|---|---|---|
| A1 | 无人值守视觉自验 | 主界面、Gate 审批态、Diff 态、弹窗态各产出 PNG，且用 `clock.pause` + `runFor(150ms)` / `runFor(300ms)` 截出按钮/侧栏动画中间帧与结束帧，肉眼/模型看图审查通过 | `nsh test --target macos --headless` + `ReadMediaFile` |
| A2 | 动画帧率 | `NSH_FPS=1` 下侧栏收展、10 个卡片错峰入场、列表滚动帧率顶满当前屏幕刷新率（120Hz 屏 ≥115fps），主线程帧 p95 < 4ms，且 `cargo tree` 确认零 `quickjs` | `NSH_FPS=1` / `nsh test --target macos --fps` 日志断言 |
| A3 | 大列表与 Diff 性能 | 1 万行会话事件 `List` 滚动帧 p95 < 4ms；大 Diff（≥5000 行）`DiffView` 滚动无明显掉帧 | `nsh test` 滚动步骤 + `--fps` 输出 |
| A4 | 中文 IME 安全 | 在流式输出进行中聚焦输入框做拼音组字（测试发送 `type` 组合键序列 + 关键场景一次真窗后台验证），组字中 `Return` 不发送消息、`Escape` 只取消组字不关弹窗、字母不触发全局快捷键 | `nsh test --target macos`（默认后台运行不抢用户键盘） |
| A5 | 远程 TLS 安全链路 | Rust 客户端通过 WSS + DPoP（+ TOTP 审批提权）连接真实远程 `workstation-server` 跑通鉴权、订阅与审批，并验证重放攻击被拒 | 连接本机起的 TLS 测试实例跑集成脚本 |
| A6 | 包体与内存基线 | `nsh package --target macos` 产物签名后正常启动；可执行文件体积与空闲 Footprint 对比 MyGo 版（目标：二进制 ≤ 25 MB，空闲 Footprint ≤ 35 MB） | `du -h`、`footprint` / Activity Monitor 采样 |

### 8.4 阶段 2：双客户端并存灰度 → 数据决定默认入口

- MyGo App 与 NSH App **同时安装、同时运行**，连同一个 `workstation-server`（天然支持多客户端订阅同一任务时间线）。
- 日常真实任务（写代码、跑移动流水线、批 Gate、看 GitLab Diff、插话纠偏）两边各用 1–2 周，记录：
  - 主观流畅度与动效愉悦感；
  - 中文输入误触/组字问题次数（目标 0）；
  - 每周 UI 崩溃次数（目标 0）与改 UI 代码到看到效果的平均耗时；
  - 离屏截图自验一次通过率（AI 改 UI 后自己修到过为止的轮数）。
- 谁赢谁做默认桌面入口，另一个保留至少一个版本周期作为兜底再归档。**全程不存在「一刀切迁移失败回不来」的风险。**

---

## 9. 十维评分速查与最终建议

评分 1–5（5 为最强），分数代表**针对 Workstation 场景的相对适配度**，权重因产品终局而异，不设伪精确加权总分：

| 维度 | MyGo | NSH | 一句话依据 |
|---|:---:|:---:|---|
| 1. 动画表现力与手势物理连贯 | 4 | **5** | MyGo 绘制轨道步进+弹簧保速已很好；NSH 预设、组合树、`decay`/`diffClamp` 体系更全且 UI 线程零回调 |
| 2. 原生材质与视觉质感（尤其 macOS） | 3 | **5** | NSH 有真 Liquid Glass、interactive 玻璃、14 种 `NSVisualEffectView`、squircle；MyGo 是自绘 SDF + 模拟毛玻璃 |
| 3. 跨平台像素一致与自绘/Shader 可控性 | **5** | 3 | MyGo 全平台自绘 GPU 像素一致；NSH 各平台原生渲染（材质、字体、滤镜支持不一），Linux/GPUI 缺 `backdropFilter` |
| 4. 中文输入法与原生键盘/文本选择体验 | 3 | **5** | NSH 走原生 `NSTextInputClient` 且框架层处理组字期间快捷键让路、Return/Escape 语义 |
| 5. 重型开发组件开箱度（编辑器/Diff/终端/Dock） | 3 | **5** | MyGo 编辑器与 Diff 极强（新侧可编辑/hunk 写 patch），但缺内置终端与 Dock；NSH 四件套齐全且自带主题皮肤 |
| 6. 迭代反馈与热更便利 | **4** | 3 | 两边桌面改代码都要重编重启；MyGo `go build` 更快，NSH 纯 Rust 增量实测 0.85s 但有进程重启；NSH 热更 HMR 主要属于 TSX 路线 |
| 7. 无人值守像素与动画自验便利度 | **5** | 4 | MyGo 纯 Go `ui.Tester.Image()` 单命令、零窗口零外部依赖；NSH `nsh test --headless` 离屏 PNG + 暂停原生动画时钟极强，但需登录图形会话与少量 TS 测试驱动脚本 |
| 8. 跨端广度与远程控制台形态 | 3 | **5** | NSH 一套模型覆盖原生桌面/原生手机/真 HTML DOM Web/TUI/GPUI 嵌入；MyGo 手机端成熟但 Web 是 Canvas 像素、无 TUI |
| 9. 升级稳定预期（当下时点） | **4** | 2 | MyGo 已到 1.0 beta（逼近 semver 冻结）；NSH 74 天 11 个 minor，`nsh-compat` 正式冻结记录为 0 且主保 TSX |
| 10. Fork 自救与源码可控性 | **5** | 2 | MyGo 纯 Go 自包含、小代码库个人好 fork；NSH 巨型 Rust workspace + Oxc/QuickJS/多平台桥，个人长期维护分叉成本高 |

### 最终行动建议（三句话）

1. **现在不推翻 MyGo**：继续把 MyGo 当桌面主力（避开 NSH 0.x 高速变动期与 `nsh-compat` 零冻结的空窗期），本周内先做 **8.2 节的 4 项原地加固**（其中切 `markdown.Stream` 和 DTO 代码生成收益最快）。
2. **如果你看重 NSH 的原生动画、Liquid Glass、终端/Dock 三件套、中文输入安全和跨端上限，立刻做一个不删旧代码的 NSH 第二客户端 PoC（方式 A，按 8.3 节执行）**：预计 2–3 天连上真实 `workstation.sock` 跑出可对比的桌面应用和离屏逐帧截图，6 项量化指标全部由 AI 自行验证。
3. **用双客户端并存跑真实任务投票，而不是靠想象二选一**：`workstation-server` 的多客户端架构让我们拥有「两条腿走路、随时切换」的结构性自由；等未来 `nsh-compat` 真正开始冻结版本，且 NSH 真机与 PoC 指标赢过 MyGo，再正式把桌面默认入口切过去。
