# 专项深化设计：多策略工作区、目录池（DirectoryPool）与并行互斥

> **【架构替代说明 · 2026-12-30】** 本文属于历史演进记录（记录当时的 TypeScript `workstationd` / `packages/*` / Web 或 TSX 方案）。当前生效架构已按用户拍板切换为：**纯 Rust 常驻 `workstation-server` + MyGo 纯原生 GPU 桌面 App（零 WebView）+ Tern 薄客户端插件**，旧 TS 引擎与前端代码已直接移除。现行唯一总纲见 [`rust-server-mygo-native-architecture.md`](./rust-server-mygo-native-architecture.md)；历史代码基线保留在 git tag `archive/pre-rust-rewrite`。

> **日期与基准**：2026-12-28。针对真实工作方式定稿：本机 `/Users/tbd/Git` 下存在 `FutuClient1`、`FutuClient2` … `FutuClient6` 多个长期并存的本地目录，由根壳仓 + `ftc` CLI（或项目自带脚本）拉取/挂载各子仓；不同 Project 的管理方式不同——有的适合 `git worktree`，有的必须用多本地目录池。
> **源码核实范围**（全程只读，未修改 FutuClient 任何文件、未执行任何写状态或拉远端 ref 的 `ftc` 命令）：
> - `/Users/tbd/Git/FutuClient1/AGENTS.md`、`.agents/skills/ftc/SKILL.md` 及 `references/workspace.md`、`references/sandbox.md`
> - `cli/wrapper/ftc`（wrapper help 与 `-C`/`-W`/`-S`/`--lab`/`-T` 实现）、`cli/ftc_cli/core/storage.py`、`core/project_registry.py`、`core/system/file_lock.py`、`core/repository_cache.py`、`main.py`、`ui/clack/style.py`、`features/run/run_worker.py`
> - 方案与契约已同步进 `interface-freeze.md` §10、`001_core.sql` 池首轮新增 3 张表；随后数据管理详细设计再新增 `pool_backups` 等修订，全库现为 **28 张逻辑表** 实测通过）与 Backlog（池首轮新增 5 个任务、原地扩展 3 个既有任务，随后数据管理扩展再增 `M1-DLC-01` 并扩展存储任务，远程安全加严再增 `M5-SEC-03`，当前总计 **154 任务**，DAG/文件所有权校验 0 冲突）。

---

## 一、先给结论：怎么管、怎么并行、怎么保证互不踩

1. **一个 Project 选一种主工作区策略，不同 Project 可以完全不同**（`.workstation.yml` 的 `isolationPolicy`）：
   - 普通单仓 → `worktree`（默认，轻量 linked worktree）。
   - 普通多仓（平铺多个独立 git 仓）→ `multi-worktree`（每个仓按原 `relPath` 各建 worktree，保持跨仓相对路径引用）。
   - FutuClient 壳仓工程，希望每任务干净隔离、能接受子仓重新挂载 → **`ftc-worktree`**（对壳仓建 `git worktree`，在该 worktree 内用 `ftc` 挂载/切换子仓；绝不只拉壳仓不拉子仓）。
   - FutuClient 这类重编译、需要热缓存、按 `FutuClient1..N` 多目录并行 → **`directory-pool`**（预置/导入多个长期本地目录槽位，每个槽位本身是完整多仓工作区，任务按租约独占申领一个槽位，用完备份并精准还原后归还池）。
   - 不能 worktree 的通用多仓 → `reflink-snapshot`（APFS CoW）；脚本写死绝对路径的极端场景 → `in-place-locked`（原地独占逃生门）。
2. **用户现有的 `FutuClient1..6` 默认绝不抢**。经只读核实，这 6 个目录当前都在活跃业务分支上（如 `feature/2026/2611_3/...split_kmp_framework_merge`、`release/2026/2612_4` 等），`FutuClient1` 工作区还有未提交的 `build-logic/...` 修改。因此：
   - 导入已有目录时一律落 `state = 'admission_pending'`、`enabled = 0`，必须人工 `admit`（准入）后才可能接任务。
   - `PoolSelector.ownership` **默认 `'dedicated'`**（只选 AI 专用池槽位），只有任务/项目显式声明允许 `borrowed` 才会碰“借用的用户目录”。
   - 推荐为 AI 单独建 2–4 个专用目录槽位（例如 `/Users/tbd/Git/FutuPool/A1..A4`），与手用的 `FutuClient1` 物理隔离；现有 `FutuClient1..6` 可以登记进控制台**只看状态不派活**。
3. **互斥不是靠“记得别撞车”，而是四层机制强约束**：SQLite 原子租约与 fencingToken + 宿主级 `node:sqlite` 锁库互斥 + 物理 `realpath` 祖先重叠互斥 + 进程/编译信号量/模拟器设备/ftc 全局状态协同。释放采用**两阶段释放**（先转 `releasing` 且全程持有租约，备份与还原全部通过健康门禁后，在同一个事务里把槽位改回 `available` 并把租约标记 `released`）。任何清理失败、残留进程、未归档文件或外部占用都进 **`quarantined`**，绝不让下一个任务领到脏现场。

---

## 二、已核实的 FutuClient / `ftc` 机制与硬约束（设计的事实底座）

以下每条都来自本地源码/文档原文，适配器与池策略必须遵守，不能凭通用 git 经验臆测：

| 已核实事实（源码位置） | 对池与适配器的硬约束 |
| --- | --- |
| **壳仓 + 子仓挂载**：根仓是壳工程，Android/iOS/Flutter/KMP/C++ 业务源码由 `ftc` 挂载到工作区，各子仓独立 Git 历史；`cli/`、`build-logic/`、`config/base/` 属于根仓随分支切换（`FutuClient1/AGENTS.md`）。新建根仓 worktree 只有壳工程，需要 `ftc create` 或挂载子仓才能验证。 | `ftc-worktree` 策略在 `git worktree add` 之后**必须**在该 worktree 内执行 `ftc` 挂载/切换子仓并核验子仓落盘；`directory-pool` 槽位内部本身已是完整多仓目录。 |
| **根目录标记 `.futuclient-root`**：105 字节标识文件，构建系统与 `ftc` 靠向上查找它定位根；`project_registry._has_marker` 要求 `lstat` 是**普通文件（`S_ISREG`），拒绝符号链接**（`cli/ftc_cli/core/project_registry.py:85-90`）；`storage.ROOT_MARKER = ".futuclient-root"`（`core/storage.py:20`）。 | 准入与每次跑 `ftc` 前检查槽根 `.futuclient-root` 为普通非 symlink 文件；槽位目录本身及其嵌套布局不得造成错误向上定位；池槽位父目录上方**不能**存在别的 `.futuclient-root`（防槽位被当成外层工程内部目录）。 |
| **路径优先级**：`FTC_WORKSPACE_ROOT` > 从当前目录向上查找 `.futuclient-root`（`wrapper/ftc:48,166`）；`-C` / `FTC_CLI_ROOT` 只选 CLI 源码根和 `.venv`，不改变业务工作目录（`wrapper/ftc:44-47`、`core/storage.py:7-8`）。 | `FtcAdapter` 固定 `cwd = slotCanonicalPath` **且**显式设置 `env.FTC_WORKSPACE_ROOT = slotCanonicalPath`（即使在 `slot/android/trader` 子目录里调用也不会找错根）；默认**清除 `FTC_CLI_ROOT`**、不传 `-C`，用本槽位壳仓自己的 `cli/`（与当前分支 `config/base` 匹配）。 |
| **`create` 重定义完整范围 + 默认远端副作用**：已有分支再次 `create` 仍按完整定义处理，未选模块可能被关闭；仅追加用 `add`；`create` 正常流程包含创建需求远端分支和发布分支配置；只有明确限定本地时才按 help 关闭（`references/workspace.md:7-10`）。`AGENTS.md` 同样写明：“再次 `create` 会重新定义完整范围，可能关闭未选模块。” | **严禁把 `ftc create` 当“补模块/重置池”命令乱用**。池内切已有需求默认走 `switch`；补模块走 `add`；`create` 只用于显式授权的新需求分支。`local-only` 时仅当运行时 help 确认支持才加 `--no-push`，否则宁可拒绝也不带远端副作用硬跑。 |
| **`add` 会发布 `config/branch`**：`workspace.md:10` 明确“add 会发布 config/branch，不能把它当纯本机 module open”。`config/branch` 本身是 `ftc` 管理的独立仓库（`AGENTS.md`、`wrapper/ftc:1809-1814` clone `multiplatform/branch.git`）。 | `FtcAdapter.addModules` 视为**远端配置发布操作**，必须持有显式授权 `allowRemoteConfigPublish`（或确认 local-only 且 help 提供本地参数）；否则抛 `POLICY_DENIED` + `remote_publish_unauthorized`。池预热阶段按模块画像预挂载常用子仓，减少任务运行时临时 `add`。 |
| **`switch` 恢复范围但可能移动分支指针**：根据目标分支定义选择范围并恢复本地配置、保留锁定配置；有登记模块时 `--all` 展开到登记模块（`workspace.md:14-18`）；“稳定版切换可能移动分支指针，**暂存工作文件并不保护未推送提交**”。 | 槽位切分支用 `ftc switch <branch>`（恢复登记源码范围用 `--all`，以运行时 `switch --help` 核对参数名）。**switch/merge 前必须先做 `git bundle` 备份**（`git stash` 保护不了未推送 commit 和分支指针移动）。 |
| **`merge` 的 `config/branch` 本地提交保护**：`config/branch` 中 `ftc merge` 产生的本地提交在 `ftc push` 发布前必须保护，只有用户显式 `--force` 才可丢弃（`AGENTS.md`）；冲突恢复用 `merge --continue` 恢复原范围与固定快照，不重新带 source 发起（`workspace.md:26`）。 | 备份覆盖**所有** git 仓（含 `config/branch` 与根壳仓）的本地分支与 HEAD（对有未推送 commit 的仓生成 `HEAD --not --remotes` 增量 bundle 并 `git bundle verify`，无未推送 commit 的仓只记 sha 不打 bundle）。清理/合入前绝不默认 `--force`；`ftc push` 永不自动执行（发布只走用户显式授权 Gate 或 ChangeSet `workstation/*` 分支流程）。 |
| **用户级 `~/.ftc` 跨所有工作区共享**：`storage.user_root()` 固定 `Path.home() / ".ftc"`（`core/storage.py:36-39`），`settings.yaml`、token、离线依赖是 USER scope，跨所有工作区共享；项目级 `.ftc` 跟随 `FTC_WORKSPACE_ROOT` 不跟随 `FTC_CLI_ROOT`（`storage.py:1-8`）。 | ① 池任务**禁止修改个人级 `ftc config` 偏好**（抛 `ftc_personal_config_write_denied`），确需修改须申领全局 `ftc-user-config` 互斥租约并在结束前恢复原值；② 不手改 `~/.ftc` 文件，让 `ftc` 自己用原生锁维护。 |
| **全局克隆缓存加速子仓准备**：`core/repository_cache.py:1` “完整 clone 的用户级对象缓存；业务仓保持独立”，缓存根在 `storage.user("repositories")` 即 **`~/.ftc/repositories`**（`:488`），使用 `file_lock`（flock）保护并发。但 `CI`、`JENKINS_URL`、`FTC_LAB_ROOT`、`GIT_DIR` 等环境变量任一非空**会禁用缓存**（`:32-36,61-65`）。 | 子仓 clone 默认享受 `~/.ftc/repositories` 对象缓存（无论池预热还是 `ftc-worktree` 都快很多）；适配器**绝不设 `CI=true`** 来防交互，改用 `FTC_PLAIN=1` + 非 TTY stdin。不手改缓存目录，由 `ftc` 原生 flock 保证并发安全。 |
| **工程登记表原生识别 4 类工程**：`~/.ftc/projects/registry.json`（`project_registry.py:65-68` 用 `file_lock` 写），`_PROJECT_KINDS = {"project", "worktree", "sandbox", "lab"}`（`:27`），`_is_worktree` 检查 `.git` 指针与 `commondir`（`:112-129`）。 | 池槽位（独立 clone，kind=`project`）和 `ftc-worktree`（linked worktree，kind=`worktree`）都能被 `ftc project list` 原生识别；`FutuClient1..6` 与用户其他 worktree 天然都在 ftc 视野内。 |
| **非交互 plain 模式与 `auto_stash` 提示**：`style.py:63-85`：`stdout` 非 TTY、`stdin` 非 TTY 或 `CI=true` 触发 plain（静态文本无动画），`FTC_PLAIN=1` 可强开。`main.py:150-186` `_check_pending_auto_stash` 在 `is_silent() or is_plain() or --json` 时直接返回；否则弹 `p.select("如何处理未恢复的本地修改？")` 交互菜单（只恢复/忽略 ftc 持久化记录的 stash，不扫用户手动 stash）。 | `FtcAdapter` 统一 `env.FTC_PLAIN = "1"` 且 spawn `stdio: ["ignore","pipe","pipe"]`（stdin 关闭/非 TTY），查询类命令在 help 支持时加 `--json`，**从机制上保证永不卡在交互菜单**。同时池适配器**主动只读预检 `<slot>/.ftc/auto_stash`**：有未恢复记录默认隔离槽位并报 `pending_auto_stash` Gate，绝不静默丢弃或盲目重跑。 |
| **`.ftc/locks/*.lock` 是长期保留的 flock inode**：`wrapper/ftc:337` 使用 `.ftc/locks/workspace-init.lock`；`features/run/run_worker.py:110` 在 `<workspace>/.ftc/locks/build-workspace.lock` 上加 flock；`file_lock.py:17` 明确注释：**“锁文件保持原位，避免出现两把锁”**（`fcntl.flock` + 不 unlink）。 | **任何清理/释放代码严禁删除 `.ftc/locks/*.lock`**——删掉锁文件后，旧进程锁着旧 inode、新进程新建 inode 加锁，两把“独占锁”同时成立！同时区分 `.git/index.lock`（`O_EXCL` 存在性锁，仅确认无活 git 进程时才处理）。`build-workspace.lock` 只锁**单个工作区**内构建，**跨槽位并发编译不会被 ftc 互斥**——所以机器级编译并发要由 Workstation 的 `build-permit` 信号量控制。 |
| **wrapper 的 `-W` / `-S` / `--lab` 边界**：`-W/--worktree` **只切换 CLI 来源**（选别的 worktree 的 `cli/` 并含其未提交修改）并把选择记到 `.ftc/last-worktree`，不改变工作项目（`wrapper/ftc:49-70`）；`-L/--cli-latest` 从 `origin/master` 刷新共享 `~/.ftc/cli-latest`（`:72-75`）；`-S/--sandbox` 在工作项目 `.ftc/sandbox/<名>` 下 clone 壳仓并补齐 `config/branch`，但**“只分离工作目录，仍连接真实远端，个人配置和外部服务不会隔离”**（`:78-86`）；`--lab` 本地裸仓模拟 GitLab，但“个人配置、系统、其他构建缓存及 FTP/Maven 等外部服务不隔离”，且同一 lab 同时只允许一个活动工作流（`:87-95`）。 | 池槽位内 **`FtcAdapter` 禁用 `-W` / `--last-worktree`**（会把槽 A 的 ftc 指向槽 B 未提交 CLI 代码并持久化污染 `.ftc/last-worktree`）、**默认禁用 `-L`**（全局共享缓存写竞争 + CLI 与分支 `config/base` 错配；显式要跑须持 `ftc-cli-latest` 租约）、**禁用嵌套 `-S` 与 `--lab`**（嵌套目录与隔离语义都不符合顶层平级槽位池；要隔离个人配置不是 `-S` 能解决的）。 |
| **`-T` 会话目录与关闭边界**：`FTC_AGENT_SESSION_ROOT` 默认 `~/.ftc/agent-sessions`（`wrapper/ftc:168-169`），恢复会话需同一目录；`--close` 关闭会话及其拥有的进程组，但“**不保证终止已脱离该组的后台程序**”（`:131-133`）。 | 设 `FTC_AGENT_SESSION_ROOT = <stateDir>/ftc-sessions/<slotId>` 按槽隔离 PTY 会话；释放时只对 `lease.meta` 记录的本租约 session ID 执行 `ftc -T=<id> --close`，再结合 `managed_processes` 与 `process_start_token` 清理本租约后台进程，确认无残留才还池。 |

### 关于“跟仓通过脚本拉取各个子仓”的工程

若某个 Project 不是用 `ftc` 而是用自己的脚本（例如 `./scripts/sync-workspace.sh` 从壳仓拉取/切换一组子仓），同样放进 `directory-pool`（或 `reflink-snapshot`）：工作区引导配置抽象为统一的 `BootstrapSpec`（`kind: "ftc" | "script"`），池的状态机、租约互斥、CAS 备份与零破坏还原完全复用；脚本执行走独立的 `ScriptBootstrapAdapter` 安全外壳（见 §七）。

---

## 三、多 Project 多策略统一模型

### 3.1 策略全景与 `auto` 路由

`WorkspaceIsolationPolicy`（在 `M0-CON-05` `packages/contracts/src/workspace.ts` 扩展）：

| `isolationPolicy` | 目录形态 | 互斥粒度 | 热编译缓存 | 远端副作用风险 | 适用 Project |
| --- | --- | --- | --- | --- | --- |
| `worktree`（或 `auto` + `single-git`） | 单仓 linked worktree（`<taskStateDir>/workstation`） | Git 自身 worktree 隔离 + `git-common-meta` 短租约保护 `worktree add/remove` | 冷 checkout（共享 git objects） | 无（不碰子仓工具） | 普通单 git 仓工程 |
| `multi-worktree`（或 `auto` + 普通 `multi-git`） | `<ws>/<repo.relPath>` 逐仓 linked worktree，相对布局与原工程一致 | 各仓独立 gitdir；原仓 HEAD/index 不动 | 冷 checkout | 无 | 平铺/嵌套多个普通 git 仓、跨仓 `../` 引用 |
| **`ftc-worktree`** | 壳仓 linked worktree，子仓在该 worktree 内由 `ftc` clone/挂载（独立子仓 `.git` 目录） | 壳仓 worktree 隔离 + `ftc` 子仓在各自 worktree 内独立 | 子仓源码 checkout 快（`~/.ftc/repositories` 缓存），编译目录冷/中 | `switch` 本地；`create`/`add` 按授权 Gate 管控 | FutuClient 希望任务级干净隔离、可并行多 worktree、不强依赖原目录热 DerivedData 的场景 |
| **`directory-pool`** | 预置/导入的长期本地目录槽位（如 `FutuPool/A1..A4`，或 admit 后的 `FutuClient3`） | **统一 `LeaseCoordinator` 四层互斥**（槽位独占 + realpath 祖先重叠 + 宿主锁 + 进程/资源互斥） | **热缓存**（保留 `Pods/`、`build/`、`.gradle/`、槽位 DerivedData，释放精准还原不删缓存） | 同 `ftc` / 脚本白名单约束 | `FutuClient1..N` 多目录模式、大型多仓重编译工程 |
| `reflink-snapshot` | `cp -Rc`（APFS CoW）整目录快照副本 | 副本独立 `.git` 目录（`.git` 指针文件禁止裸拷） | **完整保留**（连 `.git` 与缓存一起快照） | 无（纯本地复制） | 多仓布局复杂但不能 worktree、一次性隔离副本 |
| `in-place-locked` | 直接在用户原目录跑（逃生门，显式配置才允许） | `LeaseCoordinator` `kind='in-place'` 租约 + `canonicalPath` 祖先重叠互斥（**修正原 `M3-WSM-01` 误用 `worktrees.mode` 的写法**） | 原地热缓存 | 原地执行，基线前强制 CAS 备份 | 脚本写死绝对路径且完全不能搬目录的工程 |

**`auto` 默认路由优先级**（保守不踩用户现场）：
1. 显式配置了 `isolationPolicy`（非 `auto`）→ 严格按显式策略；显式策略所需前置不满足（例如 `directory-pool` 没配 `pool` 或池里 0 个已 admit 槽位）→ **明确报错或排队，不静默降级去 `in-place-locked` 改用户原目录**。
2. `topology === 'single-git'` → `worktree`。
3. 检测到 `.futuclient-root` 且 `ftc` 工程 → 若 `.workstation.yml` 配了 `pool` 且池非空 → 用 `directory-pool`；否则若声明了 `allowFtcWorktree: true`（或默认策略表允许）→ `ftc-worktree`；无 `ftc` 可用的普通壳仓兜底 `multi-worktree`（把已挂载子仓当普通多仓处理，未挂载子仓不凭空捏造）。
4. 其他 `multi-git` → `multi-worktree`（单仓不可 worktree 时逐仓 fallback `reflink` 混合模式）；`repo-manifest` → `reflink-snapshot`（除非显式指定其他策略）。

### 3.2 与 `WorkspaceSet` 单一抽象的关系

上层（`WorkflowExecutor`、`SessionService`、`ContextFabric`、模拟器验证、Evidence、ChangeSet）**仍然只面向 `WorkspaceSet`**（`M0-CON-05` 定义），不感知底下是 worktree 还是池槽位：

- 申领池槽位成功后，`PoolWorkspaceProvider` 返回一个 `WorkspaceSet` 实例：
  - `workspaceRoot = slot.canonicalPath`（直接作为 omp / ACP 会话的 cwd）。
  - `BoundRepo.mode = 'pool'`（`RepoIsolationMode` 新增枚举值），`originalRoot` 与 `isolatedDir` 均为槽内该仓的真实路径，`relPath` 为槽内相对路径，`baseSha` / `baselineTreeHash` 来自槽位 `PoolSlotBaseline`。
  - `computeSnapshot()` 复用 `M0-WSM-03` 的临时 `GIT_INDEX_FILE` 算法逐仓算 `treeHash` 与 `compositeHash` —— **Evidence 的 `EvidenceScope`（`composite` vs `repos`）与 stale 判定逻辑零改动**。
- 释放差异封装在 `WorkspaceSet.release()` 内部：
  - worktree/reflink 的 `release({ removeIsolated: true })` 删除隔离副本。
  - `directory-pool` 的 `release` **忽略 `removeIsolated` 删目录语义**（映射为 `removeIsolated: false`），走 §五 的“两阶段释放 → 备份到 CAS → 精准还原基线 → 健康门禁 → 归还池/转 disabled”。
  - `in-place-locked` 的 `release` 走原地对账（只停本租约进程、备份新增现场到 CAS、核对原基线未丢，释放 `resource_leases`）。

---

## 四、`.workstation.yml` 配置示例（四类 Project 各选各的方式）

`M0-WSM-02` 的 `project-config.ts` 已扩展识别 `isolationPolicy` 新枚举及可选顶层键 `pool`（`PoolSelector`）与 `bootstrap`（`BootstrapSpec`），未知键仍报错防拼写错误。

### 4.1 普通单仓工程（worktree）

```yaml
projectKey: toy-ios-app
workspaceRoot: /Users/tbd/work/toy-ios-app
topology: single-git
isolationPolicy: worktree
includeBaselineChanges: true
```

### 4.2 FutuClient 工程：AI 专用目录池（推荐主力用法）

假设为 AI 建了专用父目录 `/Users/tbd/Git/FutuPool`（注意：**不要放在 `FutuClient1` 内部**，避免祖先 `.futuclient-root` 干扰），下面放 `A1`、`A2`、`A3` 三个长期目录。每个槽位都是独立完整的 FutuClient 多仓工作区（壳仓 clone + 预热挂载常用模块）。

```yaml
projectKey: futu-client
workspaceRoot: /Users/tbd/Git/FutuClient1   # 仅作模板参照/只读发现源；绝不作为任务 cwd
topology: multi-git
isolationPolicy: directory-pool
includeBaselineChanges: false               # 池槽位用干净的槽位基线；用户未提交改动留在原 FutuClient1 里，不自动带进池

pool:
  poolIds: []                               # 留空按 projectKey 匹配已导入的池，或写具体 pool id
  tags: ["futu-shell"]                      # 匹配槽位标签
  modules: ["android/trader", "kmp"]        # 需要已具备这些模块画像的槽位
  ownership: dedicated                      # 默认就是 dedicated：绝不分配 borrowed 用户目录
  maxWaitMs: 600000                         # 池满时有界排队最多 10 分钟；超时抛 WORKTREE_BUSY(reasonCode=pool_exhausted)

bootstrap:
  kind: ftc
  entryBranch: "master"                     # 池槽位基线（也可在 acquire 后按任务分支 switch；见下方说明）
  scope: registered                         # 恢复分支登记模块范围（switch --all）
  localOnly: false
```

> **任务分支与基线切换**：槽位 `PoolSlotBaseline` 记录的是该槽位“空闲归还时的健康基线”（例如某个基线 commit 或常用基准分支 + 已挂载模块集合）。任务申领成功后，若任务目标分支是已有需求分支，通过 `FtcAdapter.prepareBaseline` 在该槽位内 `ftc switch <branch> --all` 进入（执行前先跑槽内备份保护基线之外的意外残留）；释放时则还原回槽位记录的 `PoolSlotBaseline`，使下一次领取者对基线有确定预期。若用户想要“每个任务基线都是远端最新 master”，可在池配置 `refreshOnAcquire: "ff-only-base"` 中显式开启——适配器只对干净基线槽位执行 `git fetch` + 基线 commit 快进对齐（先备份，失败进 quarantine），绝不在用户 dirty 目录上自动拉取覆盖。

### 4.3 FutuClient 工程：借用现有 `FutuClient3`（显式人工准入后才允许）

```yaml
projectKey: futu-client
isolationPolicy: directory-pool
pool:
  poolIds: ["pool-futu-borrowed"]
  ownership: any          # 必须显式写出才允许选中 borrowed 槽位；默认 dedicated 永远不会碰它
  tags: ["user-admitted"]
bootstrap:
  kind: ftc
  scope: registered
```

对应命令（导入后**不会**自动接任务）：

```bash
ws pool import --dir /Users/tbd/Git/FutuClient3 --ownership borrowed --name futu-borrowed
# → 输出：已导入为 admission_pending（enabled=false），不会派发任何任务。请确认现场备份策略后执行 ws pool admit。
ws pool inspect <slotId>   # 查看当前分支、未提交文件数、未推送 commit 数、build-workspace.lock 是否被占用
ws pool admit <slotId>     # 人工确认现场备份/基线后准入
# 你想拿回 FutuClient3 自己开发时（无需等空闲后再手工改库）：
ws pool drain <slotId>     # 若正被任务占用：不打断当前任务，只标 drain_after_release=1，任务结束直接归 disabled 归还给你
```

### 4.4 壳仓 worktree + ftc 挂载（`ftc-worktree`）

```yaml
projectKey: futu-client
workspaceRoot: /Users/tbd/Git/FutuClient1
topology: multi-git
isolationPolicy: ftc-worktree
bootstrap:
  kind: ftc
  scope: registered
  # 新需求分支时由任务授权是否 create 及是否允许远端建分支；默认 localOnly 仅在本任务明确本地时生效
```

### 4.5 自定义跟仓脚本拉子仓（非 `ftc` 工程）

```yaml
projectKey: custom-shell-suite
workspaceRoot: /Users/tbd/Git/custom-shell
topology: multi-git
isolationPolicy: directory-pool
pool:
  tags: ["custom-shell"]
  ownership: dedicated
bootstrap:
  kind: script
  argv: ["./scripts/bootstrap-workspace.sh", "--with-android", "--with-kmp"]   # 禁 "sh -c '...'" 字符串拼接
  cwdRelPath: "."                          # 必须在槽内（禁 ".." 与绝对路径）
  sha256: "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08" # 可选但强烈建议：钉死基线脚本指纹
  timeoutMs: 900000                        # 默认 15 分钟
  envAllowlist: ["ANDROID_HOME", "JAVA_HOME"]
  remoteWrites: local-only                 # 默认 local-only：脚本内 git push 等远端写不被授权；拉代码 fetch/clone 本身允许
```

---

## 五、目录池数据模型与槽位七状态机

### 5.1 SQL 表（已追加进预置 `001_core.sql` 并用 `node:sqlite` 实测）

全库逻辑表由 **24 → 27 张（池首轮）→ 28 张（数据生命周期扩展加入第 4 张 `pool_backups`）**（不含 `sqlite_%` 与 `events_fts_*` shadow 表）。池首轮 3 张表加数据管理扩展的 `pool_backups` 如下（另同批修订了 `artifacts.keep_until`、`session_bindings.workspace_set_id/pool_slot_id` 与 `events_fts_ad` 触发器，详见 [`data-management-and-lifecycle.md`](./data-management-and-lifecycle.md)）：

1. **`directory_pools`**：`id` PK、`project_key`、`runner_id`、`name`、`parent_dir`（canonical 父目录）、`ownership`（`dedicated | borrowed`）、`default_enabled`（默认 0）、`config_json`、时间戳，`UNIQUE(runner_id, parent_dir)`。
2. **`pool_slots`**：
   - `id` PK、`pool_id`（FK → `directory_pools.id`，**默认 NO ACTION**：有槽位的池不能物理删行，只能 disable，保留审计）、`runner_id`、`canonical_path`（`fs.realpathSync.native` 结果，**全局 UNIQUE**，同物理目录不会在同一主库被登记成两个槽位）。
   - `ownership`（`dedicated | borrowed`）、`state`（7 态 CHECK）、`enabled`（**默认 0**）、`drain_after_release`（默认 0）、`fencing_generation`（默认 0，每次申领 +1）。
   - `current_lease_id`（普通 TEXT，不建外键以避免与 `resource_leases.pool_slot_id` 循环 FK）、`tags_json`、`modules_json`、`baseline_json`、`cache_hint_json`、`last_health_json`、时间戳。
3. **`resource_leases`**（统一互斥租约表，目录池、`in-place`、路径重叠、`git-common-meta`、编译信号量、ftc 全局配置共用）：
   - `resource_key`（如 `slot:<slotId>`、`path:<sha256>`、`in-place:<sha256>`、`git-common:<sha256>`、`ftc-user-config`、`build-permit:heavy:0`）、`kind`（CHECK 枚举）、`runner_id`。
   - `owner_task_id`（FK → `tasks.id` **ON DELETE SET NULL**）、`workspace_set_id`（**ON DELETE SET NULL**）、`pool_slot_id`（FK → `pool_slots.id` **NO ACTION**）——**刻意不用 `ON DELETE CASCADE`**：删除任务行或清理 workspace_set 绝不能把一把仍在保护目录的互斥租约连带删掉！实测验证：`DELETE FROM tasks` 后租约仍在且唯一索引继续拦截抢占。
   - `canonical_path`（路径类租约必填，`CHECK (kind NOT IN ('dir-slot','project-root','in-place') OR canonical_path IS NOT NULL)`）。
   - `fencing_token`（按 `resource_key` 单调递增）、`state`（`held | releasing | released`）、`released_at`、**一致性 CHECK** `((state = 'released') = (released_at IS NOT NULL))`（`state` 与 `released_at` 永远不可能各说各话）。
   - **核心部分唯一索引**：`CREATE UNIQUE INDEX resource_leases_active_key_unique ON resource_leases(resource_key) WHERE released_at IS NULL;` → 同一资源在全库最多一条未释放租约，即使应用层判断有 bug，SQLite 也在写入层兜底拒绝第二把锁。

### 5.2 槽位七状态机与 `enabled` 关系

```text
  import（导入任何已有目录）
     │
     ▼
 admission_pending ──admit（人工准入 + 健康检查 + 记录 baseline）──▶ available
     │  ▲                                                            │  ▲
     │  │ admit 失败保持                                             │  │ 原子提交：state=available（或 drain→disabled）
     │  │                                                            ▼  │          且 lease.state=released, released_at=now
     │  └──────────────────────────────┐                       reserved   │          （同一 BEGIN IMMEDIATE 事务内！）
     │                                 │                          │        │
     │                                 │                    申领预处理完成   │ 释放完成且健康门禁通过
     │                                 │                          ▼        │
     │                          ┌──────┴───────┐             active ──────┘
     │                          │ quarantined  │◀── 任何阶段异常 ───┐  │ release() 发起
     │                          └──────▲───────┘   （清理失败/残留   │  ▼
     │                                 │            进程/未归档文件 │ releasing ──（只经健康门禁）──▶ available / disabled
     └───────── reconcile 通过 ────────┘            /外部占用等）     │      （releasing 期间永不分配给新任务）
                                                   │
 disabled ◀── drain_after_release=1 的 active 任务正常释放后直接进入；也用于人工临时停用 / retain 保留现场查看
```

**状态与 `enabled` 组合纪律**（Zod 与 DB 双层约束说明）：

| `state` | `enabled` 常见值 | 能否被 `acquire` 选中 | 含义与约束 |
| --- | ---: | --- | --- |
| `admission_pending` | `0` | **否** | 已导入未准入，或 `admit` 健康检查未过；必须人工介入或 `admit` 成功。 |
| `available` | `1` | **是（唯一可申领状态）** | 空闲、健康、基线树哈希已核对；DB 条件 UPDATE `WHERE state='available' AND enabled=1 AND drain_after_release=0` 保证只有一个申领者把 CAS 改为 `reserved`。 |
| `reserved` | `1` | 否 | 申领临界区：已拿到槽位 CAS（`fencing_generation+1`）与 `dir-slot`/`canonical_path` 租约，正在做切换/脚本引导准备（**耗时子进程在 DB 事务外执行**）。准备完成转 `active`；失败按 §五.4 收尾。 |
| `active` | `1` | 否 | 任务持有中，`current_lease_id` 指向活跃租约，Agent cwd 位于槽内。此时调用 `drain` 只置 `drain_after_release=1`，不改 `state`，不打断正在跑的任务。 |
| `releasing` | `1` | 否 | 两阶段释放进行中：租约 `state='releasing'`、`released_at IS NULL`、宿主锁仍持有。正在停本租约进程、CAS 备份、精准还原。**其他 acquire 在 DB 和宿主锁两层都拿不到。** |
| `quarantined` | `0` | **绝不** | 现场不可安全归还（清理失败、健康门禁不过、残留进程、未归档超大 untracked、pending `auto_stash`、脚本半拉失败等）。保留现场与 `last_health_json` 诊断信息，只能人工/授权 `reconcile` 处理。**崩溃恢复也绝不把未知槽位直接放回 `available`。** |
| `disabled` | `0` | 否 | 人工临时停用、借用人收回目录（drain 完成）、或 `retain` 策略保留现场供查看。人工处理后重新 `admit` 才回 `available`。 |

**释放切换的原子不变量（防抢占窗口的关键）**：
- **归还 `available`**：健康门禁全部通过后，在**同一个 `BEGIN IMMEDIATE` 事务**里执行：
  `UPDATE pool_slots SET state='available' (或 drain 时 'disabled'), enabled=..., drain_after_release=0, current_lease_id=NULL, fencing_generation=fencing_generation (保持本次值，下次 acquire 再 +1) ... WHERE id=? AND current_lease_id=? AND fencing_generation=?` **以及** `UPDATE resource_leases SET state='released', released_at=? WHERE id=?`。
  提交之后才释放 `LeaseCoordinator` 持有的宿主锁。
  → **不存在“槽位已 available 但租约还没释放”或“租约已释放但还在清理”的中间可见状态**（事务外读者要么看到旧状态 `releasing` + 租约未释放，要么看到新状态 `available` + 租约已释放）。
- **转 `quarantined`**：同样在一个事务里把槽位置 `quarantined, enabled=0, current_lease_id=NULL`（或保留指针供 inspect，但 state 已非 available 不可领）并把租约标记 `released`（仅当确认释放宿主锁安全时——**注意：若槽内仍有失控残留进程，保留 `quarantined` 本身就已保证永不被池申领；宿主锁在租约关闭时释放不会影响池安全，因为 `state='quarantined'` 是第一道硬门禁**）。为简洁一致，quarantine 落库也在一个事务里完成 `state='quarantined', enabled=0` 与 `lease released`，而物理安全由 `quarantined` 永不入池保证（除非人工 `admit`/`reconcile` 显式解除）。

---

## 六、四层并行互斥防线（LeaseCoordinator）

目标：不仅要防“两个 Workstation 任务撞同一个目录”，还要防：
- 两个不同 `--state-dir`（不同主 SQLite DB）的 `workstationd` 实例同时操作本机同一目录；
- 原地 `in-place-locked` 工程与目录池槽位路径包含重叠（`/Users/tbd/Git` vs `/Users/tbd/Git/FutuClient2`）；
- symlink 别名指向同一物理目录绕过字符串比较；
- 任务结束清理时杀掉 PID 已被复用的无关进程；
- 多个槽位并行时把机器 CPU/内存打爆，或同时往同一台模拟器装同名 Bundle ID 覆盖对方验证；
- 并行池任务同时改共享的 `~/.ftc/settings.yaml` 个人配置。

### 第 1 层：主库 SQLite 原子租约 + fencingToken（`resource_leases`）

- `LeaseCoordinator.acquire(requests, ctx)` 接收**一组**资源请求（例如同时申领 `slot:<slotId>` 和 `path:<sha256>`），在主库单个 `BEGIN IMMEDIATE` 同步事务内完成全部检查与插入（all-or-nothing，失败整体 ROLLBACK，绝不出现“拿了 A 没拿到 B 还攥着 A 不放”的部分租约泄漏）。
- 同 `resource_key` 由部分唯一索引 `resource_leases_active_key_unique` 硬保证最多 1 条 `released_at IS NULL`。
- `fencing_token`：对每个 `resource_key` 在事务内取 `COALESCE(MAX(fencing_token),0) + 1`（槽位另同步递增 `pool_slots.fencing_generation`）。后续特权操作（执行清理、还原文件、关闭会话）前调用 `leaseHandle.assertValid()` 核对 DB 中该行未释放且 `fencing_token` 仍等于本 handle 值；不一致抛 `STALE_GENERATION`（`reasonCode: fencing_token_mismatch`）。
- **TTL 心跳只用于观测，绝不用于盲抢断**：`heartbeat_at` 过期不代表 holder 已死（可能只是长时间编译阻塞或 GC）。回收扫描必须同时核对本机进程活性与 `process_start_token`；即使确认 holder 进程死亡，也要走“恢复备份/隔离”流程，绝不直接把旧租约标 released 后把脏目录发出去。

### 第 2 层：宿主级互斥锁库（`host-lock.ts`，纯 `node:sqlite`，零 native 插件）

问题：如果用户开了两个不同 `--state-dir` 的 workstationd，它们的主 DB 不同，第 1 层的 `resource_leases` 唯一索引互相看不见；同时 Node 内置 `node:fs` 没有暴露 `flock` 系统调用。

方案（**已在本次设计阶段用本机 Node 24 `node:sqlite` 实测验证**）：
1. 每个 `resourceKey` 映射到共享宿主锁目录下的固定文件：`<hostLockDir>/<sha256(resourceKey)>.sqlite`。
   - `hostLockDir` 默认 `~/.workstation/host-locks`（权限 `0700`），可通过环境变量/配置显式指定，但**必须位于本机文件系统**（APFS/HFS+/ext4），禁止放 NFS/SMB 网络挂载（网络文件系统 POSIX 锁语义不可靠）。M5 远程场景每个 Runner 用各自机器本地的 `hostLockDir`。
   - **锁库文件终身保留、永不 unlink**（与 ftc flock 同理：unlink 后进程 A 锁旧 inode、进程 B 打开新 inode，互斥失效）。文件只有 0 业务表或 SQLite 空库头，几乎不占空间。
2. 加锁方式：打开该 `.sqlite`（`new DatabaseSync(file)`），设 `PRAGMA busy_timeout = 0`（不阻塞事件循环），执行 **`BEGIN IMMEDIATE`** 并**保持事务不提交**（连接留在内存 `Map` 中，随租约存活）。
   - SQLite 在 rollback journal 模式下，`BEGIN IMMEDIATE` 获取数据库 RESERVED 锁（底层即 OS `fcntl` 文件锁），**同一时刻只允许一个进程持有**；第二个进程执行 `BEGIN IMMEDIATE` 立即收到 `SQLITE_BUSY`（Node 抛 `database is locked` 错误）→ `tryAcquireHostLocks` 捕获后立即返回“忙”，按策略排队重试或报 `WORKTREE_BUSY`。
   - **进程崩溃或 SIGKILL 时，OS 自动关闭其文件描述符并释放 `fcntl` 锁**——没有任何陈旧锁文件死锁问题，也无需 unlink（实测子进程持锁被 SIGKILL 后父进程立即获取成功）。
3. **死锁预防：全序加锁 + 非阻塞尝试**：
   - 一次 `acquire` 请求的所有资源先按 `resourceKey` **字典序升序排序并去重**；先按该顺序逐个尝试 `BEGIN IMMEDIATE` 抢宿主锁（全部非阻塞 `busy_timeout=0`）。
   - 若第 k 个宿主锁抢不到：立即对前 `0..k-1` 个已抢到的宿主锁执行 `ROLLBACK`（释放锁），**不在持有锁的情况下 sleep 等待**（两个进程永远不可能互等——要么全拿到，要么立刻全放掉，天然无死锁）。
   - 全部宿主锁拿到后，再进主库 `BEGIN IMMEDIATE` 写 `resource_leases` 行并 `COMMIT`（这是唯一一处短暂持锁，事务内只有内存 SQL 无子进程/网络 IO，几毫秒完成）；若主库写入因路径重叠/唯一索引失败 → ROLLBACK 主库并按逆序释放所有宿主锁。
   - 释放租约时顺序相反：先在主库事务标记 `released`，提交后释放宿主锁并关闭/缓存连接。

### 第 3 层：`canonicalRealpath` 路径祖先重叠互斥 + `git-common-meta` 短租约

1. **统一用物理真实路径判互斥**（与 `projectKey` 逻辑标识区分——`workstation-architecture.md` §5.5 中 `projectKey` 可用 `path.resolve` 保持逻辑分组，但**互斥锁 key 与 `canonical_path` 列一律使用 `fs.realpathSync.native(p)`** 解析 symlink 与磁盘真实大小写；路径必须已存在，不存在抛 `INVALID_INPUT`，绝不 fallback 字符串拼接假装已解析）。
2. **按路径分量边界判重叠**（`path-guards.ts`）：
   ```ts
   function isSameOrDescendant(childReal: string, parentReal: string): boolean {
     const rel = path.relative(parentReal, childReal);
     return rel === '' || (rel !== '..' && !rel.startsWith('..' + path.sep) && !path.isAbsolute(rel));
   }
   function pathsOverlap(aReal: string, bReal: string): boolean {
     return isSameOrDescendant(aReal, bReal) || isSameOrDescendant(bReal, aReal);
   }
   ```
   - `/Users/tbd/Git/FutuClient1` 与 `/Users/tbd/Git/FutuClient10`：`path.relative` 得 `../FutuClient10`（以 `../` 开头）→ **不重叠，可并行**（裸 `startsWith` 字符串比较会误判互斥，本实现杜绝该 bug）。
   - `/Users/tbd/Git`（某任务 `in-place`）与 `/Users/tbd/Git/FutuClient2`（池槽位）→ **互为祖先后代，强制互斥**，且不只是查 `resource_key` 相等，而是在主库事务内把所有 `released_at IS NULL AND canonical_path IS NOT NULL` 且 `kind IN ('dir-slot','project-root','in-place')` 的行都拉出来做 `pathsOverlap` 两两检查。
   - 槽位嵌套保护：导入池时校验任何两个槽位的 `canonical_path` 互不包含（不允许池里套池），且槽位路径向上查祖先不得存在 `.futuclient-root`（防放进某个 FutuClient 壳仓目录里导致 ftc 定位错乱，抛 `foreign_workspace_root_ancestor`）。
3. **`git-common-meta` 短租约**：linked worktree 共享主仓 `.git` common dir（`commondir` 文件）。普通 commit/diff/status 在各自 worktree 独立 gitdir 下并发安全；但 `git worktree add/remove/prune` 与改共享 refs 的 `git fetch` 会写 common 元数据。因此对同一 `git rev-parse --git-common-dir` 的 realpath 加短时 `kind='git-common-meta'` 租约（`resourceKey = "git-common:" + sha256(commonDirReal)`），**只在元数据命令执行期间持有，几秒即释放**，绝不全程持有拖垮并发。

### 第 4 层：进程、编译、模拟器与 `ftc` 全局状态互斥

1. **进程精确归属（禁粗放杀进程）**：
   - 所有由工作台启动的长跑子进程（构建、脚本 bootstrap、`ftc run` worker 等）写 `managed_processes`（`pid`, `pgid`, `process_start_token`, `owner_task_id`, `owner_job_id`）并关联到 `lease.meta_json`。
   - `process_start_token`：进程启动时间指纹（macOS 用 `ps -o lstart= -p <pid>` 规范化时间串或 libproc 启动时间，Linux 读 `/proc/<pid>/stat` field 22 `starttime`）。清理杀进程前**必须先确认该 PID 当前的 start token 与记录完全一致**才 `process.kill(-pgid, ...)`（先 SIGTERM、宽限 10s、再 SIGKILL）；token 不符说明 PID 已被 OS 复用，绝不杀！
   - 代码与 `verify` 静态禁用 `pkill`、`killall`、按端口 `lsof -ti:PORT | xargs kill`（端口上可能是用户自己的 dev server）。本地服务端口冲突通过 Job 分配随机/池化端口环境变量解决。
2. **外部人工占用检测（不打扰用户正在用的目录）**：
   - 准入、申领与释放健康门禁时做**非破坏性只读/试锁探测**：
     - 对槽内 `.ftc/locks/build-workspace.lock` 用原生 flock 探测（若经 Rust sidecar `cmd-guard`/helper 调 `flock(LOCK_EX|LOCK_NB)` 试拿后**立即放开且绝不删除文件**）：若被外部进程持有，说明用户正在该目录跑 `ftc run` 构建 → 该槽位本轮不可选（申领时换别的槽位；释放时遇此情况说明有外部进程介入，转 `quarantined` 保护用户现场）。
     - 检查 `pool_slots` / `managed_processes` 登记的存活子进程与 cwd 在槽内的本工作台进程是否已退出。
     - 可选轻量 `lsof`（限制超时与非递归参数，防止大目录遍历卡死）检查是否有 Xcode 进程正持有槽内 `.xcodeproj`/`xcworkspace`；发现外部 IDE 占用时在 UI 给出提示“该目录似乎正被 Xcode 使用”，优先分配别的槽位（不擅自杀 Xcode）。

   > 注：`flock` 试锁若通过 Rust sidecar 或 tiny helper 执行需保证“试拿后立即释放、绝不 unlink 文件”；没有 helper 时以 LeaseCoordinator 自身租约 + `managed_processes` 检查为主，`build-workspace.lock` 探测作为增强防线（接口里用可注入的 `processProbe` seam，测试用 fake probe 覆盖）。

3. **`build-permit` 重型编译信号量**：
   - 因为 `build-workspace.lock` 只在单工作区内串行，N 个池槽位并行跑全量 `xcodebuild`/Gradle 会把一台 Mac 的 CPU/内存打满、互相拖慢甚至超时假失败。
   - 用 LeaseCoordinator 实现**原子计数信号量**：在 `hostLockDir`/DB 预定义 `N` 个槽位资源 `build-permit:heavy:0` … `build-permit:heavy:N-1`（N 默认 **2**，可在 stateDir 配置 `machineHeavyBuildSlots` 调整）。任务进入重型编译步骤前非阻塞尝试获取其中任意一个（按 0→N-1 顺序试，全部占满则走有界队列等待，不空烧模型 token）；编译 Job 结束（含失败/取消）在 `finally` 中释放。
   - 每个槽位的 DerivedData 默认独立目录 `~/.workstation/derived-data/<slotId>`（或工程配置的槽位内路径），**跨任务复用以保留增量编译缓存，跨槽位互不共享**。
4. **模拟器 `DeviceBroker` 互斥与死锁顺序**：
   - 两个池任务各自独占不同目录，但**可能选中同一台模拟器**装同一个 Bundle ID，互相覆盖对方 App！因此验证阶段必须同时持有 `DeviceBroker` 的设备租约（`M3-DEV-02`，`003_workflow_verification.sql` 的 `device_leases` 部分唯一索引与 fencing_token 已保证同设备最多一条 active/releasing 租约）且只操作 `ownedByWorkstation` 的 `WS-*` 设备池。
   - **固定资源获取顺序防 AB-BA 死锁**：池槽位租约（申领工作区时）→ `build-permit` 重型编译许可（进入编译前）→ 模拟器设备租约（安装/运行验证前）。释放严格逆序：设备租约 → `build-permit` → 池槽位两阶段释放。任务内并行 fan-out 子任务若需要额外资源也必须走同一顺序。
5. **`ftc` 用户级共享资源互斥**：
   - `ftc-user-config`：任何确需写 `~/.ftc/settings.yaml` 个人偏好的操作必须持有该全局租约，且执行前备份原文件、完成后恢复；默认池任务直接禁用此类写入（抛 `POLICY_DENIED` + `ftc_personal_config_write_denied`）。
   - `ftc-cli-latest`：默认禁用 `-L`；显式授权 `-L` 时须持有该全局租约（因 `~/.ftc/cli-latest` 是全局共享目录）。
   - `~/.ftc/repositories` 克隆缓存与 `~/.ftc/projects/registry.json`：**由 `ftc` 自身的 `file_lock`（fcntl flock）保护**，Workstation 不重复加锁、不手改文件（跨槽位并发 clone 使用 ftc 原生缓存是安全的）。
   - `FTC_AGENT_SESSION_ROOT` 指向 `<stateDir>/ftc-sessions/<slotId>`，会话 ID 永不跨槽冲突；释放只 close `lease.meta` 里记录的 session ID。

---

## 七、两阶段释放、现场备份与“零破坏精准还原”

目录池相对 `worktree` 的核心价值是**热编译缓存 + 长期本地目录习惯**；它最难也最关键的地方在于**归还时必须干净到可证明，同时不能粗暴删掉缓存或丢掉人的未推送提交**。

### 7.1 为什么明确禁用 `git reset --hard`、`git clean -fdx`、递归 `rm -rf`

1. `git reset --hard` 会**直接覆盖未提交修改**——如果释放前备份漏了 staged/unstaged 边界或 symlink 外文件，现场就永久丢了。
2. `git clean -fdx` 会连 `.gitignore` 忽略的 **`Pods/`、`build/`、`.gradle/`、本地离线缓存**全部删掉——下一个人/任务拿到槽位就得重新全量编译几十分钟，目录池的热缓存优势荡然无存；它也会删掉用户/工具放在槽内的未跟踪脚本与配置。
3. 因此工作台全代码红线（已写入 `interface-freeze.md` §9.1/§10 并在任务 acceptance 静态检查）：**禁止 `git reset --hard`、`git clean`（任何形式）、`git checkout -- .`、`git push --force`（无 lease）以及按模糊目录递归强删清理现场**。所有恢复都必须**先备份可验证、后按精确清单逐文件操作、未备份成功的不删**。

### 7.2 释放前全量现场备份（`slot-snapshot-backup.ts`）

对每个槽位，用 `scanGitRepos` 思路枚举槽内全部 git 仓（根壳仓、`config/branch`、已挂载子仓、脚本拉下来的独立子仓；跳过 `.repo_cache`、`Pods`、`node_modules`、`build`、`DerivedData`、`.ftc` 等非仓目录）：

0. **前置 `gitCommonDir` 槽内包含红线**：对每个仓执行 `git rev-parse --git-common-dir` 并 `realpathSync.native`。**其真实路径必须位于该槽位 `canonical_path` 内部**！如果脚本或人为在槽里建了一个指向外部 `FutuClient1/.git` 的 linked worktree（`.git` 文件指向槽外），立即拒绝任何清理写入并抛 `gitdir_outside_slot` 转 `quarantined`——否则在槽里 `git checkout` 会改到外部仓的索引/HEAD！（这也是为什么池槽位要求是**独立 clone 的子仓**，与 `ftc-worktree` 下子仓独立 clone 的布局一致。）
1. **本地全部提交备份（含未 push commit）**：
   ```bash
   # 先判定是否有未推送 commit：无则 needsBundle=false（零 bundle 开销）
   git -C <repoDir> rev-list HEAD --not --remotes
   # 有未推送 commit 时只打增量 bundle（仅包含未推送 commit，不含全历史）：
   git -C <repoDir> bundle create <tmpBundlePath> HEAD --not --remotes
   git -C <repoDir> bundle verify <tmpBundlePath>
   ```
   把通过 verify 的 bundle 文件字节写入 CAS（`@workstation/artifacts` `put`），记录 sha256 与 repoId。
   - **为什么按需打增量 bundle 而不是每次全量打包**：FutuClient 多仓一次释放十几个仓，全量 bundle 包含整个仓库历史、体积几十~几百 MB 且每次二进制不同无法被 CAS 去重，释放会卡几十秒以上。改用 `git rev-list HEAD --not --remotes` 先筛选：没有未推送 commit 的仓 `needsBundle=false`（其未提交修改已由 `git diff --binary HEAD` 完整保护）；只有存在未推送 commit 的仓才生成 `HEAD --not --remotes` 增量 bundle（覆盖游离 HEAD、`config/branch` 未 push 提交与任务 commit），并在 manifest 记录 `prerequisiteShas`（从 `git bundle verify` 输出解析）。恢复前必须确认这些 prerequisite 基线对象在目标仓本地对象库存在（缺失则拒绝还原并转 quarantine，绝不带缺口覆盖）。
   - 恢复方式（写进 `pool.inspect` 输出供用户一键复制）：`git clone <bundleFile> recovered-repo` 或 `git -C <targetRepo> fetch <bundleFile> 'refs/heads/*:refs/recovery/*'`。
2. **工作区未提交修改 patch**：`git diff --binary HEAD`（覆盖 staged + unstaged tracked 改动，含二进制；无改动则为空字节）写 CAS。另用临时 `GIT_INDEX_FILE` 计算当前 `treeHash` 记录（不碰真实 `.git/index`，复用 `M0-WSM-03` 方法）。
3. **未跟踪（untracked、非忽略）文件归档**：
   - `git ls-files --others --exclude-standard -z` 只列**未被 `.gitignore` 忽略**的未跟踪文件（天然排除 `Pods/`、`build/` 等被 ignore 的编译产物——它们属于要保留的热缓存，不归档也不删除！）。
   - 逐文件 `lstat` 安全检查（拒绝目录、socket 等特殊文件；symlink 单独记录 link target 或列入 skipped）：对单文件 ≤50MB 且总和 ≤512MB（阈值可配）的文件读取内容计算 sha256 并存入 CAS tar/逐文件归档；超过阈值或读取失败的写入 `skippedUnarchived: [{ rel, size, reason }]`。
4. 生成 `BackupManifest`（含每仓 `baseHeadSha`、`branchName`、`bundleSha256`、`patchSha256`、`treeHash`、`untrackedEntries: [{rel, sha256, size, archived}]`、`skippedUnarchived`、`createdAt`、`leaseId`），**写入 `pool_backups` 表并在同一事务写 `artifact_links`（`owner_kind = 'pool_backup'`、`owner_id = pool_backups.id`）建立可达性引用**（`lease.meta_json` 只存 `poolBackupId` 指针；备份元数据不依赖 lease 历史行永久保留，GC 只按 links 判活绝不误收有引用备份）。
   - **备份滚存保留规则**（默认 `enforcePoolBackupRetention`）：`tier="rolling"` 默认 TTL **7 天**且每槽位最多保留最近 **3** 份未过期备份；`tier="pinned"`（用户手动 pin）永不自动清理；**`quarantined` 槽位的最新一份隔离/释放恢复备份在恢复成功前受保护不清理**。到期/超代数备份在同一事务内解 links 并置 `pool_backups.cleaned_at = now`（manifest sha 记录保留作审计），blob 由 CAS GC 按 grace 回收；`pool.inspect` 如实返回 `blobAvailable: cleaned_at IS NULL`（已回收 blob 的备份明确提示仅存审计 sha，不谎称可恢复）。详见数据管理专篇 §5.5。

### 7.3 零破坏精准还原算法（`slot-restore.ts`）

前提：`backupSlotState` 已 100% 成功完成且 `git bundle verify` 通过（备份没成功绝不进入清理步骤，直接进 `quarantined`）。在**该任务仍持有租约与 fencingToken 的 `releasing` 状态下**执行：

对每个仓 `r`：
1. **检查未归档新增 untracked**：对比当前 `git ls-files --others --exclude-standard -z` 与 `BackupManifest`。如果存在本次任务新产生、但未成功归档进 CAS 的文件（例如超大产物、未 ignore 的核心 dump 文件）→ **不删除它们**，把槽位转 `quarantined`（`reasonCode: unarchived_untracked`），现场完整保留给人看/手动处理。
2. **还原 tracked 工作区文件（只动相对 baseline 有差异的路径）**：
   - 用 `git diff --name-only -z <baselineCommit>` 得到相对槽位基线 commit 有差异的 tracked 文件清单（先用 `git diff` 不修改任何状态），与备份 patch 覆盖范围交叉核对（未备份成功的路径绝不强覆盖）。
   - 用 `git checkout-index -f --stdin -z` 从 `baselineCommit` 的 tree（先通过临时 index 或 `git checkout-index` 配合指定 tree）精确恢复这些已备份路径的文件内容——仅覆盖清单内的具体文件路径，**不碰其他任何文件**。或者等价地用 `git restore --source=<baselineCommit> --worktree --pathspec-from-file=- --pathspec-file-nul`（stdin 传 NUL 分隔的精确路径清单；`git restore` 只作用于显式列出的 pathspec，不是 `git checkout -- .` 全仓丢弃，也不是 `reset --hard` 移动 HEAD）。**推荐 `git restore --source=<baselineCommit> --worktree --pathspec-from-file=- --pathspec-file-nul`**（Git ≥2.23 均支持，macOS 自带 Git 满足；运行时先 `git --version` 探测）。
3. **删除仅限“已归档验证”的 untracked 文件**：
   - 遍历 `untrackedEntries` 中 `archived === true` 的条目，核对当前文件仍存在且内容 sha256 与归档记录一致（若内容在备份后又被外部改动 → 不删，转 quarantine 保护外部新写入！），`lstat` 确认是普通文件后 `fs.unlinkSync(absPath)`（`absPath` 先经 `path.resolve` 且父目录 realpath 校验在仓内，绝不跟随 symlink 删到外部）。
   - 清理变空的父目录只用**非递归** `fs.rmdirSync(dir)`：`ENOTEMPTY` 即忽略（说明目录里还有别的文件，保留它！），绝不 `fs.rmSync(dir, { recursive: true })`。
4. **对齐 index 与分支指针到槽位基线**：
   - 工作区 tracked 内容已等于 `baselineCommit` 后，执行 `git read-tree <baselineCommit>`（把 index 重置为 baseline tree；先确认无活进程持有 `.git/index.lock`，绝不删活锁）使暂存区也干净（staged 新增文件因 index 重置而变为 untracked——若它不在归档清单里，同样触发第 1 步保护而不是删除！）。
   - 将 HEAD 切回基线：`git switch --detach <baselineSha>`（池槽位空闲基线统一用 **detached HEAD 指向固定 `baselineSha`** 或专用池基准分支，避免占用/移动用户业务分支名；若任务创建过 `workstation/*` 分支，分支 ref 本身保留不删——几十个轻量 ref 几乎零成本，留着还能随时 checkout 找回，无需 `git branch -D`）。
   - `keep-branch` 策略额外在还原前为各仓当前 HEAD 建只新增 ref `refs/workstation/pool-keep/<taskId>/<repoId>`（`git update-ref` 不覆盖已有 ref）方便用户在原 git 工具里直接看到分支引用。
   - `retain` 策略：跳过第 2–4 步文件还原，仅停本租约进程，然后把槽位直接落 `disabled`（保留完整现场，不占着可分配池名额也不丢改动），并在 `last_health_json` 记录各仓 diff 摘要与 CAS 备份引用。

### 7.4 归还前健康门禁（6 项全部通过才回 `available`）

1. **树哈希完全匹配基线**：对每个基线仓用临时 `GIT_INDEX_FILE`（`read-tree <baselineCommit>` + `add -A` + `write-tree`，遵循 `.gitignore`）计算当前 treeHash，必须**逐仓等于 `baseline.repos[i].treeHash`**（有任何残留 tracked/untracked 非忽略改动都能被发现，立即转 `quarantined` 而不是骗自己“已经干净了”）。
2. **HEAD 指针符合预期**：各仓 `git rev-parse HEAD` 等于基线 commit（或配置的基线分支解析 sha）。
3. **无本租约残留进程**：`lease.meta` / `managed_processes` 中本租约所有 PID/PGID 经 start token 核对均已退出；`FTC_AGENT_SESSION_ROOT` 下本租约记录的 `-T` 会话已 close 或无存活子进程。
4. **无外部构建/锁占用**：若配置了 flock 探测，`build-workspace.lock` 可非阻塞试拿并立即释放；`.git/index.lock` 不存在（若存在且确认无 git 进程持有，按陈旧 index.lock 处理记录日志，仍失败则 quarantine）。
5. **无 pending `auto_stash`**（`ftc` 工程）：`<slot>/.ftc/auto_stash` 无未恢复记录。
6. **磁盘空间护栏**：槽位所在文件系统可用空间 > 阈值（如 20GB），不足则槽位标 `disabled` 并告警（不硬塞任务导致编译半途磁盘满）。

全部通过后执行 §5.2 所述的**单事务原子切换**（`available` + `released_at` 同提交）。

### 7.5 崩溃恢复与 `quarantined` 对账

- **`reconcileOnStartup(runnerId)`（workstationd 启动时自动执行）**：
  - 只扫描本 `runnerId` 且 `state IN ('reserved','active','releasing')` 的槽位（先确认本进程持有该 runner 的单实例锁，避免与活着的另一个 daemon 抢恢复）。
  - **铁律：绝不因为“重启了所以直接清空置 available”**。逐槽检查：
    - 若原任务 Agent 子进程仍存活（start token 匹配）：保持槽位绑定关系，尝试恢复原租约心跳/会话附着或挂安全 Gate 交由上层决定，**不释放租约、不清理目录**。
    - 若确认原持有进程与租约持有进程均已死亡：把槽位置 `releasing`（他人不可领），走一遍“全量备份到 CAS（挂到原 taskId 或恢复专用 artifact_link）→ 尝试精准还原 baseline → 健康门禁”：成功则回 `available`；任何一步不过 → `quarantined`。
- **`workstation pool reconcile <slotId>`（人工或 Gate 触发）**：对 `quarantined` 槽位重新执行“备份（若尚未备份或现场有新变化）→ 精准还原 → 健康门禁”。通过才回 `available`；不通过返回具体失败项（哪些仓 treeHash 不等、哪些文件未归档、哪个 PID 仍在占用）。**控制台不提供“一键强制清干净”按钮**，只提供“备份后还原 / 保留现场转 disabled / 查看恢复命令”三个安全选项。

---

## 八、`FtcWorkspaceAdapter` 与 `ScriptBootstrapAdapter` 执行规格

### 8.1 `ftc` argv / env 白名单黑名单速查

| 项 | 规则 |
| --- | --- |
| `cwd` | `slotCanonicalPath`（池模式）或 `<taskWorktree>`（`ftc-worktree` 模式），两者都必须 `realpathSync.native` 后无祖先 `.futuclient-root` 干扰（`ftc-worktree` 的 worktree 自身就是含 `.futuclient-root` 的根） |
| 必设 env | `FTC_WORKSPACE_ROOT = 工作区根绝对路径`、`FTC_PLAIN = "1"`、`GIT_TERMINAL_PROMPT = "0"`、`FTC_AGENT_SESSION_ROOT = <stateDir>/ftc-sessions/<slotId 或 taskId>` |
| 清除 env | 删除 `FTC_CLI_ROOT`（防外部指定 CLI 与分支错配；用户显式 `useExternalCliRoot` 才允许）、**不设 `CI` / `JENKINS_URL`**（避免 `repository_cache.py` 禁用 `~/.ftc/repositories` 克隆缓存） |
| spawn 选项 | `spawn(argv[0], argv.slice(1), { shell: false, stdio: ["ignore", "pipe", "pipe"], detached: true })`（独立进程组便于按 pgid 精确回收；stdin `ignore` 保证非 TTY） |
| 默认使用 CLI 来源 | 工作区自带 `cli/`（根仓分支自带匹配 `config/base` 的 ftc 代码）；若 help 支持可显式 `--local-cli`，但**禁用 `-W` / `--last-worktree` / `-C`（除非显式授权）** |
| 硬禁 wrapper 参数 | `-W`/`--worktree`、`-W=...`、`--last-worktree`、`-L`/`--cli-latest`（未持 `ftc-cli-latest` 租约时）、`-S`/`--sandbox`（含 `-S=...`）、`--lab`/`--lab=...`、顶层 `-A`/`--agent`（已移除）——命中即抛 `POLICY_DENIED` + `forbidden_ftc_flag`，**在 spawn 前拦截** |
| 交互与超时 | 所有子进程必须有超时（默认查询 120s、switch/add/merge 900s 可配）与输出字节上限；超时只杀本 pgid（核对 start token），不留孤儿 |

### 8.2 操作矩阵（授权与远端副作用）

| 操作 | 用途 | 前置条件 | 远端副作用控制 |
| --- | --- | --- | --- |
| `status` / `module query` / `config query` / `repo list` | 只读发现与状态核验 | 根标记有效、lease 有效 | 纯查询（`ftc` 自身只读探测可能 `git fetch` 只读拉远端引用——SKILL 注明“上下文查询可能读取远端引用”，属只读同步非发布）；help 支持时加 `--json` 解析 |
| `switch <branch>`（恢复登记范围加 `--all`） | 池槽位切换到已有需求分支（**池内首选**） | **先跑槽内 `git bundle` + diff 备份**；pending `auto_stash` 预检；在 `reserved`/`active` 租约内 | 本地 checkout 与范围恢复；稳定版分支指针可能移动（已靠 bundle 保护未推送 commit）；`switch` 后核验各子仓分支与模块范围而非只看根仓 |
| `addModules(modules)` | 仅追加平台/模块 | **显式授权 `allowRemoteConfigPublish`**（或任务 localOnly 且 help 确认本地开关） | 默认 `add` 会发布 `config/branch` → 未授权抛 `POLICY_DENIED` + `remote_publish_unauthorized`；授权后才执行并在完成后 `status` 核验 |
| `createRequirement(branch, scopeArgs)` | **仅**创建全新需求分支工作区 | **显式授权创建需求** + 按 `workspace.md` 取 `branch_prefix` 补业务后缀或用户完整分支名校验 | `create` 是**完整范围定义**（未选模块可能关闭）且默认**建远端分支 + 发布分支配置**。`local-only` 时仅当 `ftc-help-cache` 确认 `supportsNoPush` 才加 `--no-push`，否则抛 `remote_publish_unauthorized` 拒绝执行（绝不假装它是纯本地命令） |
| `mergeUpstream` / `continueMerge` | 更新上游代码 / 冲突后继续 | 备份完成；目标非 master/release 受保护目标（按 CLI 指引走对应流程） | 绝不自动 `--force` 丢 `config/branch` 本地提交；冲突返回结构化冲突仓列表并开 Gate；`merge --continue` 只提交/暂存本次已解决冲突文件后按原范围继续 |
| `ftc push` | 发布完整 FutuClient 需求工作区 | **只能由用户显式发布 Gate 触发**（`policy` 审批） | 池自动清理/自动交付**绝不调用 `ftc push`**。AI 自动交付默认走 ChangeSet：只在有改动的仓 push `workstation/<branchSlug>` 分支并建 GitLab Draft MR（不自动 merge）；若用户明确要对 ftc 需求分支走正式发布，由显式授权的发布步骤调 `ftc push` 工作流而非裸子仓 `git push` |

> **参数名运行时核对（`ftc-help-cache.ts`）**：SKILL 明确规定“参数含义、默认值、支持的平台和查询入口以当前 `ftc --help` 为准”。所以 `FtcWorkspaceAdapter` 每次使用前用缓存的 `probeFtcCapabilities`（按 `ftc` wrapper realpath + 工作区 `cli/` commit sha 作为缓存 key）核对 `create`/`switch`/`add` 实际支持的参数（如 `--no-push`、`--all`），只拼当前版本真实存在的参数，帮助文本 sha256 变化时自动重探。

### 8.3 `ScriptBootstrapAdapter` 安全模型

1. **脚本指纹与路径**：
   - 相对脚本路径（如 `./scripts/bootstrap-workspace.sh`）在槽内解析后必须 `realpathSync.native` 且组件边界位于槽 `canonicalPath` 内（拒绝 symlink 指向槽外/指向 `FutuClient1` 里的同名脚本）。
   - 绝对路径脚本必须在项目配置 `allowedExternalScripts` 白名单内。
   - 配置了 `sha256` 时必须与文件实际 sha256 完全一致（不符抛 `POLICY_DENIED` + `script_sha256_mismatch`，**未执行任何代码**）。因为槽位基线已把 tracked 脚本还原到 `baselineCommit`，基线脚本哈希天然稳定；若脚本本身被某任务改了，释放会还原它，下一次申领 sha256 匹配基线。
   - 拒绝 `["sh", "-c", "..."]` / `["bash", "-c", "..."]` 拼接字符串（契约 Zod + 运行双层拒绝），强制脚本文件 + 参数数组。
2. **执行环境**：
   - `cwd = path.resolve(slotCanonicalPath, scriptSpec.cwdRelPath ?? ".")` 且 realpath 后必须在槽内。
   - `spawn(argv[0], argv.slice(1), { cwd, shell: false, detached: true, stdio: ["ignore", "pipe", "pipe"], env })`。
   - `env` 最小化：`PATH`、`HOME`、`USER`、`LANG`、`TMPDIR` 基础变量 + `scriptSpec.envAllowlist` 明确列出的变量（如 `ANDROID_HOME`、`JAVA_HOME`；只有需要 ssh clone 时才透传 `SSH_AUTH_SOCK`）+ `GIT_TERMINAL_PROMPT=0`、`FTC_PLAIN=1`、`WORKSTATION_POOL_SLOT_ID`。不继承调用方全部 env（防泄露无关 token 给脚本里子命令，防意外 `CI` 变量改变工具行为）。
3. **进程与超时治理**：
   - spawn 成功后立即把 `{ pid: child.pid, pgid: child.pid, process_start_token }` 写入 `managed_processes`（`kind='pool-bootstrap'`, `owner_task_id`, `owner_binding_id`）并记入 `lease.meta_json`。
   - `timeoutMs`（默认 900000）或任务取消 `AbortSignal` 触发：先核对 pgid leader 当前 `process_start_token` 与记录一致 → `process.kill(-pgid, 'SIGTERM')` → 10s 宽限后对仍存活且 start token 匹配的进程 `process.kill(-pgid, 'SIGKILL')`。
   - 注意 `detached: true` 只保证直接子进程组 pgid 独立；脚本若 `setsid` 脱离该组，靠释放健康门禁中的“无本租约进程/无外部占用探测”兜底进 `quarantined`（绝不静默忽略残留后台构建）。
4. **结果判定（失败即隔离，绝不带病还池）**：
   - 非 0 退出码、超时、取消 → 记录尾部 stdout/stderr 到 CAS 日志 artifact，**立即把槽位转 `quarantined`（`reasonCode: bootstrap_script_failed`）**——此时目录里可能是拉了一半的子仓，绝不能还给池里下一个任务。
   - 退出码 0 后做落盘核验（不是“脚本说成功就算成功”）：槽根 `.futuclient-root` 是普通文件；任务所需子仓目录存在且 `git rev-parse --git-dir` 成功；每个子仓 `gitCommonDir` realpath 在槽内；无遗留锁冲突。核验通过更新 `modules_json` 并把 `PoolSlotBaseline` 更新为当前准备好的基线（记录本次 bootstrap 后快照）。

---

## 九、不同角色使用建议与边界场景处置

### 9.1 推荐的目录组织（立即可用、不影响你现在的 6 个目录）

```text
/Users/tbd/Git/
├── FutuClient1          ← 你手用（未提交 build-logic 修改原样保留）：若登记进 Workstation 也只读可见、admission_pending
├── FutuClient2 … 6      ← 你/团队手用：默认完全不碰；想借给 AI 时显式 import(borrowed) + admit，可用 drain 随时收回
├── FutuPool/            ← 建议新建的 AI 专用父目录（上方无 .futuclient-root，不嵌套在任何 FutuClient 里）
│   ├── A1/              ← dedicated 槽位（独立完整 FutuClient 多仓 clone + 预热常用模块 + 热编译缓存）
│   ├── A2/              ← dedicated 槽位
│   └── A3/              ← dedicated 槽位（需要几路并行就建几个；池满任务排队而不是抢你的目录）
└── ...
```

- **为什么不把 `-S`（`ftc --sandbox`）当主力池**：`-S` 会把沙箱 clone 放在**外层工作区内部** `.ftc/sandbox/<名>`，且只自动 clone 壳仓和 `config/branch`（业务子仓还得进去 `create`），个人配置 `~/.ftc/settings.yaml`、远端、外部服务都不隔离；默认名 `FutuClient` 并发任务还会撞名。我们用自己的顶层平级目录池 + LeaseCoordinator 互斥，可控性、可见性和热缓存保留都更强。`-S` 仍保留给 `ftc` CLI 自身开发测试场景（见 `sandbox.md`），与工作台业务池不混用。
- **磁盘占用预算**：每个专用 FutuClient 槽位是独立多仓工作区（有热 `Pods`/`build` 缓存，占用数 GB 到几十 GB）。`workstation pool` 初始化专用槽位前必须探测磁盘可用空间（默认至少预留 `slots × 预估单槽大小` 并保留 100GB 或 20% 余量），`import` 已有目录不占额外磁盘。`~/.ftc/repositories` 克隆对象缓存让子仓重复 clone 走本地对象复用（具体克隆参数由 ftc 内部实现决定，适配器不绕过 ftc 自己拼 clone）。

### 9.2 典型并发踩踏场景 → 本方案的拦截点

| 场景 | 拦截机制 |
| --- | --- |
| 3 个任务同时来，池里只有 2 个 available 槽位，还有用户 `FutuClient1` | 前 2 个经条件 UPDATE CAS + 租约拿到 `A1`、`A2`；第 3 个在 `maxWaitMs` 内等不到就抛 `WORKTREE_BUSY(pool_exhausted)`，**`FutuClient1` 因为 `admission_pending` 且 `ownership=dedicated` 过滤器双重拦截绝不会被选中**。 |
| 任务 A 释放清理到一半，任务 B 申领到同一槽位 | `releasing` 状态不在 `available` 候选集内，且 `resource_leases` 未释放（唯一索引 + 宿主锁仍持有），B 在 SQL 候选查询和 LeaseCoordinator 两层都被挡。 |
| workstationd 在 `releasing` 清到一半被 SIGKILL | 重启 `reconcileOnStartup` 扫到非 available 且无活跃持有者的槽位 → 不直接放回 `available`，而是重走备份 + 精准还原 + 健康门禁，过不了进 `quarantined`。 |
| 用户一边让 AI 跑 `in-place-locked` 于 `/Users/tbd/Git`，一边另一 Project 申领池槽位 `/Users/tbd/Git/FutuClient2` | `resource_leases` 中 `in-place` 租约 `canonical_path=/Users/tbd/Git` 与槽位 `/Users/tbd/Git/FutuClient2` 组件边界祖先重叠 → 后者 `acquire` 返回 `WORKTREE_BUSY(path_overlap)`。 |
| 任务超时残留 `xcodebuild`/`gradle` 子进程，释放后 PID 被系统复用给别的程序 | 清理只针对 `lease.meta` / `managed_processes` 中本租约 pgid 且核对 `process_start_token` 后杀；健康门禁第 3 项发现本租约进程未退直接 `quarantined`，绝不放给下一任务。 |
| `ftc merge` 在 `config/branch` 留了本地 commit 未 push，释放时差点被切分支覆盖 | 切分支/还原前已对含未推送 commit 的仓做增量 `git bundle`（`HEAD --not --remotes`）并通过 verify 存 CAS 且挂 `artifact_links`；stable switch 指针移动也丢不了 commit；提供 `pool.inspect` 恢复命令。 |
| 某脚本往槽里 clone 了 linked worktree 指向外部仓 `.git` | 备份/引导后核验发现 `gitCommonDir` realpath 不在槽 `canonical_path` 内 → `gitdir_outside_slot`，拒绝执行清理并 `quarantined`，外部仓完全不被触碰。 |

---

## 十、M5 远程 Runner 下的目录池映射

- **物理归属 Runner**：目录池槽位是某台具体机器上的本地目录，所以 `directory_pools` 与 `pool_slots` 都有 `runner_id` 列；互斥的 `host-lock.ts` 锁库目录与 `managed_processes` 存活探测都在 **Runner 所在机器本地**执行（Control 不跨网络直接 `realpathSync` 远程路径）。
- **租约权威在 Control 主库**：`resource_leases` 在 Control DB（本地模式同机 SQLite；M5 模式 Control DB 仍单写者），行上带 `runner_id`。`LeaseCoordinator` 在本地 Runner 模式下直接操作本机 DB + 本地宿主锁；M5 拆分后 Runner 上的池执行代理通过既有 M5 `distributed_leases` / Runner RPC（`M5-SCH-02` / `M5-RUN-*` seam）向 Control 申请带 `fencing_token` 的槽位租约，Runner 本地仍叠加本机宿主锁与 `managed_processes` 进程核对。
- **崩溃 fencing 与 quarantine 对齐**：Runner 失联/掉线时 Control 把该 Runner 标记 `offline` / `quarantined`（既有 M5 不变量），其名下所有 `active`/`reserved` 槽位**保持占用或标隔离，绝不分配给别的任务，也不允许别的 Runner 挂载同一目录**；Runner 重连后先跑 `reconcileOnStartup` 对账，结果同步回 Control 后才重新 `online` 接新任务（与 M5 `reconciling` 门禁一致）。
- **远程放置打分**：`PlacementRequirement` 可声明 `workspacePreference: 'pool' | 'worktree' | 'any'`，调度器优先把 FutuClient 任务放到**已有该池 `dedicated` available 槽位与热缓存亲和**的 Mac Runner 上；池满时可在该 Runner 排队（不隐式回退本机除非 `allowLocalFallback=true`）。
- **远程 bundle 导出**：池槽位的代码交付走 `ChangeSet`（git 分支/patch），不直接整机搬运含热缓存的目录；确需跨 Runner 迁移未提交现场时复用 `M5-XFR-01` `WorkspaceBundle`（按 `BoundRepo` 逐仓打包 patch/bundle/untracked，目标 Runner 在**它自己的隔离槽位/worktree**内重组并校验 `perRepo` / `compositeHash`），`in-place` 原地目录不参与跨机自动迁移。

---

## 十一、错误码映射与 Backlog 落地清单

### 11.1 错误码（严格复用 `M0-CON-01` 冻结的 `ERROR_CODES`，细原因放 `reasonCode`）

| 场景 | `DomainError.code`（冻结表内） | `reasonCode` | `retryable` |
| --- | --- | --- | --- |
| 池满排队超时、槽位正被占用、编译 permit 满 | `WORKTREE_BUSY` | `pool_exhausted` / `slot_reserved` / `build_permit_busy` | `true`（可稍后重试，非盲重试授权） |
| realpath 祖先重叠冲突（如 in-place 与池槽位互斥） | `WORKTREE_BUSY` | `path_overlap` | `true` |
| 目标槽位未准入 / quarantined | `WORKTREE_BUSY` 或 `NOT_FOUND` | `slot_not_admitted` / `slot_quarantined` | `false`（需先 admit/reconcile） |
| 用户目录未 admit 就想用 borrowed / 脚本 sha256 不符 / 未授权远端发布 / 禁用 wrapper 参数 / 个人配置写入 | `POLICY_DENIED` | `admission_required` / `script_sha256_mismatch` / `remote_publish_unauthorized` / `forbidden_ftc_flag` / `ftc_personal_config_write_denied` | `false`（需授权 Gate） |
| fencingToken 过期（旧 holder 清理/写操作） | `STALE_GENERATION` | `fencing_token_mismatch` | `false` |
| 路径/relPath/cwdRelPath 非法或脚本形态非法 | `INVALID_INPUT` | `invalid_pool_path` / `invalid_script_argv` | `false` |
| pending auto_stash、未归档 untracked、gitdir 越界、祖先 `.futuclient-root`、脚本非零退出、清理后健康门禁失败 | `INFRA_ERROR`（或 Gate 挂载详情） | `pending_auto_stash` / `unarchived_untracked` / `gitdir_outside_slot` / `foreign_workspace_root_ancestor` / `bootstrap_script_failed` / `cleanup_health_check_failed` | `false`（槽位已 quarantined 保护现场） |
| 外部进程/工具执行超时 | `TIMEOUT` | `bootstrap_timeout` 等 | 视阶段而定（bootstrap 超时后槽位已隔离，重试需重新申领其他槽位） |

### 11.2 Backlog 增量映射（池首轮后 152 任务；数据管理扩展与远程安全加严（`M5-SEC-03`）后当前全量 154 任务，0 无序文件冲突）

| 类型 | 任务 ID | 内容 | 规模 / 测试层 |
| --- | --- | --- | --- |
| 原地扩展 | `M0-CON-05` | `WorkspaceIsolationPolicy` 增加 `ftc-worktree`、`directory-pool`；`RepoIsolationMode` 增加 `pool` | M / unit（文件不变） |
| 原地扩展 | `M0-WSM-02` | `.workstation.yml` 解析 `pool` / `bootstrap` 块与新 `isolationPolicy`，`dependsOn` 增加 `M0-CON-06` | M / integration（文件不变） |
| 原地修正+扩展 | `M3-WSM-01` | `in-place-locked` 改走 `LeaseCoordinator` + `resource_leases`（修正原误用 `worktrees.mode`/`released_at` 不存在列的描述）并与池槽位路径祖先重叠互斥；`provider-router` 纯函数输出 `directory-pool` / `ftc-worktree` 判别计划 | M / integration（文件不变，依赖加 `M0-LPB-01`） |
| 新增 | `M0-CON-06` | `pool.ts`：Pool / PoolSlot / ResourceLease / PoolSelector / BootstrapSpec 契约与 reasonCode 常量 | M / unit |
| 新增 | `M0-LPB-01` | `LeaseCoordinator` + `path-guards.ts` + `host-lock.ts`（SQLite 锁库宿主互斥、realpath 重叠、fencing） | M / integration |
| 新增 | `M1-LPB-01` | `DirectoryPoolBroker`（准入/七态机/drain）、`slot-snapshot-backup.ts`（bundle+diff+untracked CAS）、`slot-restore.ts`（精准还原保缓存）、`pool-workspace-provider.ts`（接 `WorkspaceSet`） | L / integration |
| 新增 | `M1-LPB-02` | `FtcWorkspaceAdapter` + `ftc-help-cache.ts`（真实 help 参数探测、非交互 env、禁用 flag、范围与授权纪律）+ `script-bootstrap.ts`（脚本 sha256/pgid/start token 沙箱） | L / integration |
| 新增 | `M3-LPB-01` | `FtcWorktreeProvider`（壳仓 worktree + ftc 子仓挂载）、`build-permit` + DeviceBroker 互斥编排、`control/pool.ts` + `routes/pool.ts`（`router.register` 挂载、specs 由 `M3-DMN-01` 合入 registry）+ `commands/pool.ts`（`workstation pool` CLI）+ **池 TSX TSP 面板 `pool-pane.tsx`/`pool-view-model.ts` 与 `pane.ts --kind pool`** + local-e2e | L / local-e2e |

> 预声明包 exports：`plan/package-exports-contract.json` 经多轮扩展并将原 `/**` 包目录全部展开为显式源文件后，当前为 **37 个包 419 个子路径**，新增 `./pool`、`./control/pool` 与 `packages/workspace/src/pool/*.ts` 子路径均已预声明，后续实现任务**不需要改任何 `package.json`**。SQL 表全部预置在 `001_core.sql`，不产生 002–005 迁移序号空洞（`002` 仍归 `M1-CTX-01` 等原负责人）。

### 11.3 本次已验证 vs 待实现阶段验证（诚实边界）

- **已在本机实测验证**：FutuClient 6 个目录分支与 dirty 现状（只读 `git status`/`branch`）；`ftc` wrapper/skill/core 源码上述全部行为引用；`001_core.sql` **28 张逻辑表**建表与计数、`foreign_key_check`/`integrity_check`、部分唯一索引拦截重复活跃租约、CHECK 约束、FK `SET NULL` 不级联误删租约、两阶段原子提交切换，以及数据管理新增约束（`pool_backups` CHECK/FK、`events_fts_ad` 触发器删除同步、`keep_until` 候选 SQL 与 NO ACTION 拦截有引用删除）；`node:sqlite` 独立锁库 `busy_timeout=0` + `BEGIN IMMEDIATE` 双连接互斥与 COMMIT 后释放；`VACUUM INTO ?` 参数绑定与 `fs.statfsSync`；Backlog **154 任务** DAG 无环、依赖里程碑方向、无序任务文件零重叠（关键路径仍 53 WU）。
- **待任务实现后验证（未在本轮执行）**：真实 `ftc switch/create/add/merge` 在非交互与 `local-only` 下的具体参数名与输出格式（设计上已通过 `ftc-help-cache.ts` 运行时读 `--help` 核对 + fake ftc 测试覆盖，不在真实 `FutuClient1..6` 上试验）；`flock` 原生试锁探测依赖宿主 helper/sidecar（通过 `processProbe` seam 隔离，无 helper 时自动退化为租约 + `managed_processes` 检查）；大规模真实 FutuClient 专用槽位的首次预热磁盘/耗时预算（建议在实现 `M1-LPB-01` 后用一个新建的 `/Users/tbd/Git/FutuPool` 专用目录做人工验收，绝不拿正在使用的 `FutuClient1` 试刀）。

---

## 十二、可视化设计稿入口

`docs/design/index.html`（双击离线打开）已同步新增：

- **流程图 #9「目录池与多策略互斥」**（`#/flow/pool-strategy`）：Project 多策略路由、`DirectoryPool` 准入与槽位七状态机、四层互斥防线、`ftc` 范围/远端写入护栏、两阶段释放与 CAS bundle 备份精准还原，附 2 个可播放剧本。
- **高保真设计稿 #6「目录池与互斥控制台」**（`#/mock/pool-dashboard`）：用 Tern 原生 `.sf-*` 组件呈现专用池槽位 vs 受保护的用户目录（`FutuClient1..6` 默认待准入不抢）、并发申领模拟（第 3 个任务排队而不是抢用户目录）、两阶段释放演示、清理失败进 quarantine 不被二次分配、`drain` 收回目录与 CAS 备份恢复信息查看。
