# 专项深化设计：基于 Tern 原生 UI 构建工作台 & 多仓/单仓双模式工作区

> **【架构替代说明 · 2026-12-30】** 本文属于历史演进记录（记录当时的 TypeScript `workstationd` / `packages/*` / Web 或 TSX 方案）。当前生效架构已按用户拍板切换为：**纯 Rust 常驻 `workstation-server` + MyGo 纯原生 GPU 桌面 App（零 WebView）+ Tern 薄客户端插件**，旧 TS 引擎与前端代码已直接移除。现行唯一总纲见 [`rust-server-mygo-native-architecture.md`](./rust-server-mygo-native-architecture.md)；历史代码基线保留在 git tag `archive/pre-rust-rewrite`。

> **日期与基准**：2026-12-28。针对两条反馈的专项定稿：
> 1. **基于 Tern / 接入 Tern 的 UI 效果**：保留 Tern 配合 omp 时的原生 UI 质感，不另造仿制界面。
> 2. **多 Git 仓库工程隔离**：很多工程是多 git 仓工作区，不能套用单仓 `git worktree`；同时单仓工程仍应享受 worktree 的轻量隔离。
> **源码与注册表核实**：Tern 本地源码 `/Users/tbd/Git/Other/tern`（Tern 1.0.6）；`npm view @stencil-hq/tern` 实测 `latest = 1.0.6`（与本机 Tern 二进制版本完全一致）。

---

## 一、问题 1 定稿：基于 Tern 做、接入 Tern 原生 UI 效果的正确方式

### 1. 为什么「工作台长在 Tern 里」是原生 UI 效果最好的路线

先纠正一个容易误解的点：「Tern 配合 omp 的 UI 效果非常好」背后有**两个不同层面的来源**，都可以被我们直接复用：

1. **渲染引擎与窗口外壳在 Tern 里**：
   - `stencil-ui`（保留模式文档树 + CSS 层叠 + 布局 + 事件）与 `stencil-gfx`（macOS Metal GPU 合成器）画所有像素。
   - Tern 的窗口、分屏、标签、主题（`theme-geist`）、原生 Review diff、`accesskit` 无障碍、动画与字体（Geist / Ioskeley Mono Term）都是现成的。
2. **omp 有一套自己的组件词汇，Tern 原生渲染这套词汇**：
   - omp 在 Tern pane 里直接运行时，输出的是 **TSP（Tern Surface Protocol）** 组件树（`role: "omp.session"`、`omp.rewind`），组件就是 `tool`（工具卡）、`agent`（子代理卡）、`trace`（执行轨迹）、`questions`（提问表单）、`checklist`、`message`、`diff`、`code`、`md` 等。
   - 官方 ACP 聊天二进制 **`tern-acpchat`**（`app/tern-acpchat`）描述原文即："drives a stencil-acp client and draws **omp's chat vocabulary** over the Tern Surface Protocol"。

**关键结论**：只要我们的界面产出的是 Tern 官方认识的组件树（TSP / Luau `ui.luau` / ACP `session/update`），像素就是 Tern Rust 原生渲染的，**效果和 omp 原生界面同源**，不存在“用 HTML 模仿 Tern 导致质感不对”的问题。

### 2. 源码核实：`tern-acpchat` 能渲染哪些原生细节（ACP Facade 路线保真度）

从 `app/tern-acpchat/src/` 源码核实，它不是简单的 markdown 查看器，而是完整支持：

| 能力 | 源码位置（已核实存在） | 对我们 Facade 的意义 |
| --- | --- | --- |
| 工具卡与 diff 内容（`tool_call` `content` 里 `type: "diff"` 带 `oldText/newText/path`、`_meta.kind` 区分 add/update） | `src/transcript/tools.rs`、`src/transcript/tests.rs:550-558` | Facade 把 Core 的文件编辑事件转成 ACP `diff` content，聊天里直接出现原生 diff 卡片 |
| 内嵌终端块（`content` 里 `type: "terminal", terminalId`） | `src/transcript/tests.rs:505` | 长耗时构建命令可渲染成 Tern 原生终端块而不是静态文本 |
| 计划文档 `plan` 与 `plan_update`（Items / Markdown / File 三种内容，按 `planId` 原位更新与 revision 管理） | `src/transcript/plans.rs:74-123` | 工作台的任务计划可以直接用原生计划文档展示，实时推进勾选而不刷重复卡片 |
| 子代理（subagents）与 compaction（压缩）记录 | `src/transcript/subagents.rs`、`plans.rs:1` | Core 派发的只读 Reviewer 子会话可映射成原生子代理折叠卡；上下文压缩有原生标记 |
| `_meta` 方言扩展（如 `_meta.claudeCode`、`_meta.terminal_info`）与 relays / quota 用量显示 | `src/transcript/tests.rs:223-234,505`、`relays.rs`、`quota.rs` | Facade 在 ACP `_meta` 里携带 omp/工作台扩展字段即可驱动更丰富的原生卡片与状态栏 |

因此：**Core 托管的 omp / 其他 ACP harness** 走 `OmpRpcDriver`/`AcpDriver` → Core 事件账本 → `workstation acp-facade`（ACP v1，补齐上述 `diff` / `terminal` / `plan_update` / `_meta` 映射）→ **官方 `tern-acpchat` 渲染**，原生聊天体验有源码级保障。

### 3. 重大增强：官方 TypeScript TSP SDK（`@stencil-hq/tern`）可直接用 TSX 写原生工作台界面

此前我们把“自写 TSP pane 程序（R2）”作为可选增强，原设想需要自己拼 `ESC _ tsp;...` 协议帧。源码核实后发现 **Tern 官方直接提供了 TypeScript SDK，且已发布到公开 npm**：

- **包信息（实测）**：`npm view @stencil-hq/tern` 返回 `version = '1.0.6'`、`dist-tags = { latest: '1.0.6' }`。
- **运行时要求（来自其 `package.json` / README）**：`MIT`、`type: "module"`、`sideEffects: false`、**零运行时依赖（不依赖 React）**、`engines: node >=22`（我们 Node 24 满足，Node 下跑包内预编译好的 `dist/index.js`）。包内包含 `./jsx-runtime` 与 `./jsx-dev-runtime` 导出。
- **TSX 写法（官方 README 核实）**：
  ```tsx
  import { connect } from '@stencil-hq/tern';

  const session = await connect({ app: 'workstation-mission' });
  if (session) {
     const surface = session.open({ mode: 'screen', font: 'sans', title: 'Mission Control' });
     surface.render({
        main: (
           <col>
              <stats items={[{ label: '进行中', value: '3' }, { label: '待审批', value: '2', tone: 'warning' }]} />
              <tabs key="tabs">
                 <table selectable selected={selectedId} onSelect={(e) => selectTask(e.item)}>
                    {/* 原生 table 列配置、徽章与 meter 单元格 */}
                 </table>
              </tabs>
           </col>
        ),
     });
     for await (const input of session) { /* 官方已把 TSP 事件解析成 input 对象 */ }
     await session.close();
  }
  ```
- **TSX 配置**：包内 `tsconfig.json` 设置：
  ```json
  { "compilerOptions": { "jsx": "react-jsx", "jsxImportSource": "@stencil-hq/tern" } }
  ```
- **官方 SDK 帮我们做好的事（`docs/src/protocol/sdks.md` 与 README 核实）**：
  - **线协议与分块**：按 Tern APC 上限自动把超大消息分片编码（保证接收端完整重组）、blob 二进制编码（sha256 命名）。
  - **Diff 增量与流式追加**：`surface.render(view)` 内部用 `View` reconcile 对比上一棵树，**只发送变化的 diff ops**，文本尾部增长走 `append`（流式输出不会闪屏或整段重排）；子节点 id 按 `key` 派生（`main.<key>`），兄弟节点 key 重复会在发送前抛 `ViewError`（保护机制）。
  - **流控 credit**：未 ack 帧数不超过 `credits`；阻塞期间多次 render 自动合并成最新一帧，ack 到达后一帧发增量。
  - **输入解析**：把 pty 输入流中的 TSP 回复/事件（APC 或 OSC 877）、键盘字节（xterm / kitty CSI u / bracketed paste）拆干净，路由到对应节点 handler，不会把用户粘贴文本误当协议。
  - **优雅降级与录制**：`connect()` 在非 Tern 环境（普通终端、screen 等不支持 TSP 的终端）返回 `null`，我们的进程可自动降级为文本/plain 输出（同一个组件函数，CLI 里也能看！）；支持 `TERN_TSP_RECORD=<file>` 录制 JSONL 回放。
- **组件词表原生支持**：README 明确列出 `<button variant="primary|quiet|danger">`、`<stats items>`、`<table selectable>`（支持 `badge`、`button`、`meter`、`spark` 单元格、`onSelect`/`onAction`）、`<tabs>`（underline 与 `variant="segmented"`）、`<card>`（`head`/`meta`/`end`/`icon`）、`<select>`、`<switch>`、`<menu>` 等；TSP 全部 kind 还包括 `<tool>`、`<agent>`、`<trace>`、`<questions>`、`<diff>`、`<code>`、`<md>`、`<editor>` 等（见 `elements/work.md`/`text.md` 与 `dist/props.d.ts`）。

#### TSX TSP 面板与 Luau `ui.luau` 插件怎么分工（不重复造两套）

| 场景 | 载体 | 为什么选它 |
| --- | --- | --- |
| omp 手操主力会话 | **omp 原生 TSP pane**（在 Tern pane 直接运行 omp） | 100% omp 原生 UI（含 `omp.rewind` 等全部原生细节） |
| Core 托管会话（自动闭环执行） | **ACP Facade → `tern-acpchat`** | 复用官方聊天 UI（diff/terminal/plan/subagent 原生卡），关掉窗口任务照跑，重开 `session/load` 回放 |
| 侧栏/状态栏小组件、原生 diff 批注（`cx.git:annotate`）、深链路由 `workstation://`、快捷审批浮层 | **Luau 插件（`window.luau` + 精简 `ui.luau`）** | 这些能力只有 Tern 插件 API 能直接调用（如 `cx.git:annotate`、`tern.route.link`、sidebar slot） |
| **重型主工作台界面**（完整 Mission Control 含多仓视图、跨仓 MR 审阅台、TSP 工作流驾驶舱、移动证据大屏） | **TSX TSP Pane 进程（`@stencil-hq/tern`，`packages/tsp-panes`）** | 直接用 TS 写、无 Luau `ui.luau` 沙箱的 32 模块/1MiB/禁网络限制，可直接连 Core UDS；原生渲染，跨 ssh / `tern remote` 也原生显示；Luau 侧通过一个轻量模块 `window/open-cockpit.luau` 调 `tern new tab -- <node argv>` 拉起它即可 |

#### 设计稿与 TSX 实现几乎是 1:1 同构

我们 HTML 设计稿里的组件类名本来就复制自 `tern-surface` 渲染 `TSP` 节点生成的类名（`.sf-card` ↔ `<card>`、`.sf-stats` ↔ `<stats>`、`.sf-table` ↔ `<table>`、`.sf-tabs` ↔ `<tabs>`、`.sf-badge` ↔ `<badge>`、`.sf-kv` ↔ `<kv>`）。因此**HTML 设计稿不是在给 Luau 画一套、再给 TSP 重新翻译一套**——同一棵树映射成 TSX 组件就是最终代码。

#### 那到底要不要 Fork Tern 改 Rust？

- **M0–M5 默认不 fork Tern Rust 源码（零改 Rust 路线）**：用上面四条通道已经覆盖了 Tern/omp 原生 UI 的绝大部分效果，且永远跟得上官方 release 更新（直接换官方二进制）。
- **触发“薄 fork”的明确边界**（只有当你确实需要下面能力且官方未支持时才启动，并按架构 §7.7 冲突预算纪律执行）：
  1. 要把任务面板变成 Tern 原生固定一级侧边栏面板，而不是插件 block/window mount；
  2. 要把自定义卡片直接塞进 omp 原生 TSP 会话内部（与 omp 原生组件混排在一个滚动流里）；
  3. 要修改 `tern-acpchat` 或 `app/tern` 内部渲染逻辑做深度品牌定制。
- 若启动薄 fork：**自有代码全部放新 crate/新目录**（如 `lib/workstation-ext` 或 `app/workstation-shell`），对上游原文件的 hook 控制在每处 ≤20 行并集中标记，优先把通用改动（如新的 ACP `_meta` 卡片类型）提 PR 给上游 MIT 仓库合入，CI 每日跑 `merge upstream/main` 冲突预算与编译 canary。

---

## 二、问题 2 定稿：多 Git 仓库工程与单仓 `worktree` 统一工作区架构

### 1. 为什么单仓 `git worktree` 在多仓工程里不够（以及“不能用 worktree”的真实原因）

1. **`git worktree` 是单 `.git` 仓库原语**：一个总目录下放 8 个独立 clone 的仓库（例如 `ios-client`、`android-client`、`kmp-shared`、`pods/FeedUI`、`build-tools`），只对主仓 `git worktree` 不会隔离其他 7 个仓。两个任务同时跑会共享并污染那 7 个仓的工作区与 `.git/index`。
2. **跨仓本地源码引用会被串改**：多仓工程通常靠相对路径互联（Gradle `includeBuild("../kmp-shared")`、CocoaPods `:path => "../FeedUI"`、TS `paths` 映射）。如果只隔离部分仓，隔离仓里改的东西和用户主目录里未隔离的仓拼在一起，编译和测试结果都不干净。
3. **新建 worktree 默认不带未提交改动**：`git worktree add` 从 commit checkout，用户在原目录已经改了半截但没 commit 的代码不会自动出现。另外一些工程存在写死绝对路径的脚本、`.repo` 工具元数据绑定原路径、LFS 大文件 checkout 成本等问题，导致不能简单换目录。

### 2. 核心抽象：统一 `WorkspaceProvider` 与 `WorkspaceSet`，隔离 Adapter 可插拔/可混合

上层（WorkflowExecutor、SessionService、Evidence、ChangeSet）只面向 `WorkspaceSet` Interface，不关心每个仓底下用的是什么隔离技术：

```ts
interface WorkspaceSet {
  id: string;
  workspaceRoot: string;              // 交给 omp / 构建工具的任务隔离根目录
  modeSummary: string;                // 例如 "multi-worktree (5) + reflink (1)" 或 "worktree"
  repos: BoundRepo[];                 // 每个子仓的绑定记录（见下）
  computeSnapshot(): Promise<WorkspaceSnapshot>; // 每仓 treeHash + compositeHash
  release(opts: { removeIsolated: boolean }): Promise<void>;
}
```

- 单仓工程也走同一个 Interface（`repos.length === 1`，`WorkspaceSnapshot.kind === "single"`）。
- 每个仓的隔离模式独立记录在 `BoundRepo.mode`（`"worktree" | "reflink" | "in-place"`）——**允许一个多仓工程里 5 个仓用 worktree、1 个特殊仓用 reflink 快照（混合模式）**。

#### 四种隔离 Adapter 对比与适用场景

| Adapter | 做法 | 保留未提交改动与缓存 | 跨仓相对路径 | 隔离强度 | 适用场景 |
| --- | --- | --- | --- | --- | --- |
| **`worktree`**（单仓/多仓默认主力） | 每仓 `git worktree add --detach <任务根>/<relPath> <baseSha>`；可选叠加冻结 baseline patch | 通过显式 baseline overlay 叠加；不带编译缓存（首次全量编译） | **完全保持**（每仓路径 `relPath` 与原工程一致） | 最强（`.git` linked worktree 完全独立，git 自身还禁止同一分支同时 checkout 到两个 worktree） | 单仓工程；多仓工程里正常的 git 子仓库 |
| **`reflink-snapshot`**（CoW 文件系统快照，不用 worktree） | macOS APFS：`cp -Rc`（clonefile 写时复制）；Linux：`cp -a --reflink=auto` | **完整保留** `.git`、分支、stash、未提交改动、未跟踪文件，甚至增量编译缓存 | 保持（目录树整体原样复制到任务根） | 强（每个副本有独立 `.git` 目录时，所有 git 写入只发生副本内） | 多仓 `repo` manifest 布局、submodule 复杂布局、带大量未提交调试状态、想复用增量编译缓存、某仓 worktree 失败降级 |
| **`in-place-locked`**（原地独占逃生门，显式开启才用） | 直接在原目录执行，通过 `LeaseCoordinator` 持有 `resource_leases` 独占租约并与所有池槽位做 realpath 祖先重叠互斥 | 原地即原状（启动前 bundle+patch 备份） | 完全不变（绝对路径 100% 不变） | 逻辑互斥隔离（并发隔离=0，靠串行化防踩踏） | 脚本写死绝对路径且无法改、`repo` 强绑定原路径且不支持 reflink 的极端工程 |
| **`ftc-worktree`**（FutuClient 壳仓专用隔离） | 对壳仓 `git worktree add --detach`，再在该 worktree 内用 `ftc switch`（或授权后 `create`）挂载子仓（子仓为独立 clone，受益于 `~/.ftc/repositories` 对象缓存） | 子仓源码 checkout 快，编译目录冷/中 | 壳仓与子仓布局一致 | 强（壳仓 linked worktree + 独立子仓 `.git`；需遵守 ftc 远端发布纪律） | FutuClient 工程希望任务级干净隔离、不要求共享原目录热编译缓存的场景 |
| **`directory-pool`**（多本地目录槽位池，正对 `FutuClient1..N`） | 预置或导入多个长期本地目录槽位（如 `/Users/tbd/Git/FutuPool/A1..A4`），每槽本身是完整多仓工作区；按租约独占申领，两阶段释放时备份并精准还原回槽位基线 | **热缓存**（保留 `Pods/`、`build/` 与槽位 DerivedData） | 槽位内部相对布局不变 | 强（`LeaseCoordinator` 四层互斥：SQLite 唯一租约 + 宿主锁库 + realpath 祖先重叠 + 进程/编译/设备互斥；导入目录默认待准入不抢） | 壳仓 `ftc` 或脚本拉子仓的重编译多仓工程、习惯用多个本地目录并行开发的团队/个人（详见专篇 `directory-pool-and-parallel-mutex.md`） |

### 3. `multi-worktree` 的关键设计细节

1. **布局保持（灵魂规则）**：
   - 任务隔离根目录：`<stateDir>/tasks/<taskId>/workstation/`。
   - 仓库 `r` 在原工程中的相对路径是 `r.relPath`（如 `modules/kmp-shared`），则它的隔离 worktree 路径必须是 `<任务ws根>/<r.relPath>`（如 `<ws>/modules/kmp-shared`）。
   - 结果：仓 A 里的 `../../modules/kmp-shared` 或 Podfile `:path => '../modules/...'` 在隔离根里指向的正是**隔离后的仓 B**，绝不会串回 `/Users/.../原工程`。
   - `relPath` 必须经严格校验（POSIX 分隔、非绝对路径、不含 `..` 段、同一 `WorkspaceSet` 内唯一——DB 有 `UNIQUE(workspace_set_id, rel_path)` 兜底）。
2. **分支策略**：初始 `git worktree add --detach <path> <baseCommit>` 不占用分支名（避免产生一堆没提交东西的分支）；只有某仓真正要 commit 时才 `git switch -c workstation/<taskSlug>`。Git 原生限制同一分支不能被两个 worktree 同时 checkout，这也是一道额外的安全网。
3. **冻结基线脏改动（`includeBaselineChanges`）**：
   - 默认开启：任务启动那一刻，从原仓**只读**导出 `git diff --binary HEAD`（含 staged + unstaged）与遵循 `.gitignore` 的未跟踪普通文件清单（超阈值文件如 >50MB 跳过并记入 `skippedFiles` 告知 Agent），在隔离 worktree 里 `git apply --binary` 并复制进去，形成**任务创建时刻的冻结快照**。
   - 之后用户在原目录怎么改都传不进任务，任务在隔离区怎么改也绝不会污染用户原目录。
   - 记录 `baselineTreeHash`（叠加基线后的 treeHash）与 `baseline_json`（含 skipped 清单），保证之后 `computeSnapshot()` 可追溯。
4. **临时 index 算 treeHash（不碰真实 index）**：
   - 计算每个仓的 `treeHash` 时使用环境变量 `GIT_INDEX_FILE=<临时唯一路径>`：先 `git read-tree HEAD`（或 `git read-tree --empty`）再 `git add -A` 最后 `git write-tree` 得到 Git tree OID；计算完删除临时 index。原仓的 `.git/index` 文件字节与 mtime 保持不变（有测试断言）。

### 4. `reflink-snapshot`（不用 worktree 的隔离主力）的安全红线

APFS 的 `clonefile`（`cp -c` / `cp -Rc`）是**写时复制**：创建副本秒级完成，初始几乎不占额外磁盘块（只有后续修改的文件块才真正写入新块），而且 `.git`、未提交代码、未跟踪文件、Gradle/node_modules 增量缓存全部原样保留——这正好解决“不能用 worktree、还要保留未提交现场和编译缓存”的多仓场景。

但必须处理以下三个真实安全细节（已写入 `M3-WSM-01` 接口与测试）：

1. **`.git` 是文件（指针）而不是目录时禁止裸拷**：
   - 普通独立 clone 仓库的 `.git` 是**目录**，`cp -Rc` 复制后 `.git/HEAD`、`.git/index`、`.git/refs` 都是副本自己的，互相完全独立，安全。
   - 但如果源目录本身是一个 **linked worktree**（`.git` 文件内容形如 `gitdir: /Users/.../主仓/.git/worktrees/xxx`）或某些 **submodule**（`.git` 文件 `gitdir: ../.git/modules/...`），裸拷后副本 `.git` 文件仍指向**原来的外部 gitdir**！这样两个工作目录会**共用同一个 HEAD 指针和同一个 `index`**（`git add` 会互相覆盖索引、分支 checkout 互相跳变），属于严重事故。
   - 因此代码里必须有 `assertSafeToCloneGitDir(repoDir)`：检测 `.git` 为文件时**拒绝裸 `cp`**，自动回退到对该仓执行 `git worktree add`（获得独立登记的新 gitdir）或显式重建隔离 gitdir，绝不静默放行。
2. **非 CoW 文件系统的大小护栏**：在外置 exFAT/非 APFS 或某些 Linux 文件系统上 `cp -Rc` 可能报错或退化为全量物理拷贝。先探测文件系统 CoW 支持，非 CoW 时若预估大小超过阈值（默认 8GB）默认拒绝并建议换 worktree，避免瞬间吃满磁盘。
3. **陈旧 lock 清理只在副本内**：复制完成后仅检查并清理**副本目录内**的 `.git/index.lock`，绝不触碰原目录任何文件或锁。

### 5. `in-place-locked`（实在搬不了时的安全兜底）

当工程因写死绝对路径等原因只能在原目录跑时（必须用户在 `.workstation.yml` 显式设置 `isolationPolicy: in-place-locked` 才启用）：
- 在 Core SQLite 中以 `BEGIN IMMEDIATE` 同步事务检查并写入该工程 `rootDir` 的未释放占用记录（复用 `worktrees` 表记录 `mode='in-place'` 行，利用写事务串行化原子占位，**不私建未迁移小表**）；已被占用则抛 `WORKTREE_BUSY` 或排队。
- 开始前强制备份：生成只新增的分支/标签引用 `refs/workstation/backup/<taskId>/<timestamp>` 指向当前 HEAD，并把当前完整 diff patch 存入 CAS（永不覆盖已有 ref、永不执行 `git reset --hard` 或 `git clean`）。
- 任务产出的改动最终整理成 commit 或 patch 交付给用户，绝不擅自丢弃原目录未跟踪文件。

### 6. 项目配置 `.workstation.yml`（自动探测 + 用户确认）

`workstation` 自动探测工程拓扑（`RepoInventory`），可一键生成配置草案供确认：

```yaml
projectKey: client-suite
workspaceRoot: /Users/tbd/work/client-suite
topology: multi-git                # single-git | multi-git | submodules | repo-manifest | plain
isolationPolicy: auto              # auto | worktree | multi-worktree | ftc-worktree | directory-pool | reflink-snapshot | in-place-locked
# 当 isolationPolicy 为 directory-pool 时可配 pool（PoolSelector，ownership 默认 dedicated 不抢用户目录）与 bootstrap（kind: ftc 或 script）——完整示例见 directory-pool-and-parallel-mutex.md §四
includeBaselineChanges: true       # 启动时冻结携带原目录未提交改动

repos:                             # 显式清单最可靠；也支持只写 exclude 自动扫描
  - id: ios-client
    relPath: ios-client
    defaultBranch: master
    gitlabProjectPath: group/ios-client
  - id: kmp-shared
    relPath: shared/kmp-shared
    defaultBranch: develop
    gitlabProjectPath: group/kmp-shared
  - id: build-tools                # 这个仓脚本绑定特殊路径，单独覆盖用快照隔离
    relPath: tools/build
    defaultBranch: main
    isolationOverride: reflink-snapshot

build:
  # 构建产物目录隔离，避免多任务共享 DerivedData / Gradle 构建目录互相锁冲突
  derivedDataPerTask: true
  gradleProjectCachePerTask: true
```

### 7. 多仓代码指纹与 Evidence（stale）判定

- **每仓独立 `treeHash`**：`perRepo: Record<repoId, gitTreeOid>`。
- **整体复合指纹 `compositeHash`**：`sha256` over 按 `repoId` 字典序排序拼接的 `<repoId>\0<treeHash>\n`（顺序无关、含 NUL 分隔防拼接歧义）。
- **Evidence 绑定粒度（避免过度失效）**：
  - 跨仓联调 / 端到端 UI 验证证据：`EvidenceScope = { kind: "composite" }`，任一相关仓 `treeHash` 变化都会让证据 stale。
  - 单仓内部验证证据（例如 KMP 纯 JVM 单测报告、某个独立模块自己的 UI 测试截图）：`EvidenceScope = { kind: "repos", repoIds: ["kmp-shared"] }` —— **只绑 `perRepo["kmp-shared"]`**！当任务在 `ios-client` 里继续修 iOS 代码时，KMP 仓测试通过的报告不会被迫全部重跑（而跨仓集成门禁仍要求 composite 上有一次全量通过）。这比粗暴“任何一个文件变就全部作废”高效得多。

### 8. 跨仓交付：`ChangeSet`（变更集）与多 GitLab Draft MR

GitLab 一个 MR 只能属于一个 project。多仓工程改了一个功能往往要同时改 `kmp-shared`、`ios-client` 两个仓，因此引入 `ChangeSet`（数据库表 `changesets` + `changeset_mrs`，已在 `001_core.sql` 预置并实测）：

1. **按仓独立分支与提交，但同任务同名**：每个**有代码改动**的仓分支名统一为 `workstation/<branchSlug>`（例如都叫 `workstation/feed-refresh-a1b2`，跨仓一眼识别是一组变更）；**无改动的仓不创建空 commit、不 push、不建空 MR**。
2. **一个仓一个 Draft MR，互相链接成矩阵**：用既有 `ForgeProvider.createOrUpdateDraftMr` 为每个有改动的仓幂等 upsert 一个 Draft MR；然后由 `changeset-linker` 在每个 MR 描述中维护一段带隐藏 marker（`<!-- workstation-changeset:<id> -->`）的 **“跨仓关联变更集”链接表**（upsert 原位替换，不重复追加、不覆盖用户手写正文）：
   - 列出本变更集所有关联 MR 链接、各自 `headSha` 短码、CI 状态；
   - 给出**建议合并顺序**（例如先合 `kmp-shared` 再合 `ios-client`，按仓库间依赖拓扑排序）——默认交付终点仍是不自动 merge，由人工按顺序合并。
3. **聚合 CI 门禁（精确 headSha）与定向自修**：
   - 每个 MR 独立跟踪其**当前精确 `headSha`** 对应的 pipeline（若发现远端 MR 的 `sha` 与记录的不一致，标 `superseded` 等待新 pipeline）。
   - `all_green` 当且仅当 ChangeSet 中所有 MR 的最新 `headSha` pipeline 全绿。
   - **定向自修**：假如 `kmp-shared` 的 CI 已经绿了，而 `ios-client` 的 CI 红了（代码原因）：
     - 自修 Agent 仍然在**同一个多仓隔离工作区 `WorkspaceSet`** 中操作（因为它需要完整的跨仓源码现场来改 iOS 代码）；
     - 修复后只给 `ios-client` 产生新 commit 并 push（`kmp-shared` 没改动就不 push、不建空 commit）；
     - `kmp-shared` 的 MR `headSha` 没变，**它已有的绿 pipeline 继续有效、不重跑**，只跟踪 `ios-client` 新 `headSha` 的 pipeline！
   - 最多 3 轮代码修复（infra 失败只 retry 对应 job 不计轮数），仍失败或超预算转人工 Gate。全程不自动 merge。
4. **单仓统一**：单仓场景 `ChangeSet.items.length === 1`，逻辑自然退化为原有单仓交付（复用 `M4-GLB-04` 与 `M4-CIW-01`），无两套代码分叉。

### 9. M5 远程场景与对既有计划的增量映射

- **跨 Runner 迁移**：`M5-XFR-01` 的 `WorkspaceBundle` 在多仓模式下导出为 **WorkspaceSet Bundle**（manifest 记录 `repos[]` 各自的 `relPath`、打包归档与 `perRepoTreeHashes`，在目标 Runner 上按相同相对目录结构重组后校验 `compositeHash` 一致）。`in-place` 模式工作区不参与自动跨机 bundle 迁移（只迁移隔离副本）。
- **对现有 Backlog 的处理（增量扩展，不推翻重排）**：
  - `001_core.sql` 直接预置新增多仓/变更集 4 表与目录池/互斥/备份 4 表（`directory_pools`, `pool_slots`, `resource_leases`, `pool_backups`；已用 `node:sqlite` 验证全库 **28 张逻辑表**全部建表、部分唯一索引、CHECK、触发器与完整性通过），无跨里程碑迁移序号空洞。
  - **2026-12-28 后续扩展（`FutuClient1..N` 目录池模式）**：再增 `M0-CON-06`、`M0-LPB-01`、`M1-LPB-01`、`M1-LPB-02`、`M3-LPB-01` 共 5 个任务（随后数据管理扩展再加 `M1-DLC-01`、远程安全加严再加 `M5-SEC-03`，当前全 Backlog 154 任务），原地扩展 `M0-CON-05`/`M0-WSM-02`/`M3-WSM-01`；完整设计与冻结契约见 [`directory-pool-and-parallel-mutex.md`](./directory-pool-and-parallel-mutex.md) 与 `interface-freeze.md` §10。
  - 新增 **5 个多仓任务**：`M0-CON-05`（契约）、`M0-WSM-02`（拓扑探测/配置）、`M0-WSM-03`（多仓 worktree 编排 + 基线 overlay + compositeHash）、`M3-WSM-01`（reflink 快照 + in-place 锁 + 路由选择器）、`M4-CHS-01`（ChangeSet 多 MR 交付与聚合 CI）。全部只新增文件、不改兄弟任务文件。
  - 原有 `M0-WSM-01` 继续作为单仓 git 底层工具与 worktree 基础层被多仓适配器复用；`M4-GLB-04`/`M4-CIW-01` 的单仓实现由 `M4-CHS-01` 通过 Port 组合调用。
