# Workbench — 个人 AI Super-agent 开发工作台

> **架构形态（2026-12-30 起生效）**：**纯 Rust 常驻 `wb-server` + MyGo 纯原生 GPU 桌面 App（零 WebView）+ Tern 薄插件共用同一后端**。
> 旧的 TypeScript `workbenchd` / `packages` / Web 前端代码已直接移除；历史 TS 基线封存在本地 git tag `archive/pre-rust-rewrite` 中。
> 现行架构总纲：[`docs/architecture/rust-server-mygo-native-architecture.md`](docs/architecture/rust-server-mygo-native-architecture.md)。

## 核心特性

- **一个常驻大脑，多种平级界面**：任务闭环在后台 Rust 进程 `wb-server` 中运行。关闭桌面 App 或 Tern，任务照常推进；重新打开任意客户端立即恢复现场并实时同步。
- **零 WebView 原生桌面体验**：`apps/desktop` 使用 [MyGo](https://github.com/egoist/mygo)（锁定 `v1.0.0-beta.18`）GPU 原生 `ui`、`ui/markdown` 流式渲染与官方 `ui/editor` `DiffView` 代码差异查看；原生 `.app` 单二进制约 15MB。静态扫描测试强制保证无 `WebView` 代码。
- **Super-agent 自主闭环（默认 `autonomy` + `A2`）**：发送目标后自动探测/执行验收命令，独立验证 agent 产出（不信任 agent 自报），失败证据自修复回投，受保护测试/验收脚本被篡改时字节级还原并判违规，语义停滞自动熔断开 Gate 请求人工换方向。
- **多 Harness 支持 + 上下文胶囊**：主力走 `omp` RPC v2 驱动（`omp-rpc`），同时支持任意 ACP v1 stdio agent（`acp-v1` / `acp:<cmd>`）；跨 Harness 切换时生成包含「已证伪方案（禁止重走）」的上下文胶囊无缝交接。
- **多工作区策略与互斥**：支持单仓 `worktree`、多本地目录池 `pool`（适配 `FutuClient1..N` 由根壳仓拉取子仓的管理模式）、原地 `in-place`（写者租约互斥）与自动识别 `auto`；模拟器/设备租约避免并发抢同一台模拟器。
- **安全第一**：
  - 默认只监听本机 Unix Domain Socket（`0600` 权限，目录 `0700`）。远程 WS/WSS 默认关闭；非 loopback 必须 TLS 证书 + 显式远程启用，否则拒绝启动（fail-closed）。
  - 远程连接强制 `auth.login`（Ed25519 DPoP 签名绑定 token、SQLite `jti` 防重放、`iat` 窗口、IP 失败限速锁定）。
  - `gate.resolve` 带 `actionDigest`/`expectedRevision` TOCTOU 校验；远程审批 high/critical 门禁必须 TOTP `auth.stepUp` 获取 5 分钟提权 token。
  - 只创建 GitLab **Draft MR**，故意不提供任何自动合并接口；策略层拦截 `gh pr merge` / `rm -rf` / `git push --force` 等高危命令。
- **防巨型数据库表**：流式 token 只在内存广播不落库；大日志落盘 `artifacts/` 文件、DB 只存路径与 `log-digest` 指纹；严格键集游标分页（配 `(task_id, seq)` 等复合索引）；每 30 秒有界分批清理超上限事件（默认每任务保留最近 2 万条事件，每小批 DELETE ≤500 行）。

## 目录结构

```
native/                  Rust workspace
  crates/wb-server/      常驻 Server、Supervisor 闭环、omp RPC v2 / ACP v1 驱动、存储、远程安全、CLI、原生桥
  crates/cmd-guard/      Shell 命令风险静态分析内核（进程内库调用）
  crates/tree-hash/      Git tree OID 计算（与 git write-tree 对齐）
  crates/log-digest/     流式大日志根因签名与上下文压缩
apps/desktop/            MyGo 纯原生桌面 App（Go，零 WebView）
clients/tern-plugin/     Tern Luau 薄插件（经原生 wb-stdio-bridge 连 wb-server，保留原生 UI 与窗口联动）
contracts/               wb-server schema 导出的 JSON Schema 契约
scripts/verify.sh        6 阶段全离线一键自验（不碰屏幕、不调付费模型、不改用户配置）
scripts/install-local.sh 用户手动安装脚本（装 release 二进制、.app、launchd 常驻、Tern 配置）
docs/                    全部设计与实施文档（现行文档见下）
```

## 快速自验（离线、安全、零外部副作用）

需要本机装有：Rust toolchain（cargo/rustc）、Go（1.27+）、`python3`、`node`（仅用于仓库自带的 Luau 验证脚本运行器，运行时不需要 Node）。

```bash
make verify
# 等价于：bash scripts/verify.sh
```

通过时最后一行输出：`ALL_OFFLINE_VERIFICATION_PASSED`。它会自动跑完：

1. Rust `wb-server`、`wb`、`wb-stdio-bridge` 构建与全 workspace 测试（含真实 SQLite WAL、git worktree、假 omp RPC v2 与假 ACP stdio 集成测试）。
2. Go `go vet` + 单元测试 + `ui.NewTester` **无窗口**端到端测试（挂载真实界面连接真实 `wb-server` 子进程跑通自修复、插话、Diff、Omni）。
3. `Workbench.app` 打包、`codesign --verify`、以及 `.app` 二进制 `--self-test`（不弹窗自检连 Server）。
4. `wb` CLI 通过 UDS 做 `doctor` / `launch` / `overview` 冒烟测试，并刷新 `contracts/wb-server-schemas.json`。
5. Tern Luau 插件 7 个单测、`smoke` 与 `typecheck`。

## 如何运行工作台

### 1. 长期使用（当前已在方式 A 安装并就绪）

当前机器已按推荐的方式 A 安装完成；如需重装或升级二进制，重新运行 `bash scripts/install-local.sh` 即可。当前已就绪的组件：
- 后台常驻 Rust Server（launchd 服务 `dev.workbench.server`）：`~/.workbench/bin/wb-server`，socket 位于 `~/.workbench/wb.sock`（开机自启、崩溃自动拉起）。
- 原生桌面 App：`~/Applications/Workbench.app`（**双击即可打开**并连上后台）。
- Tern 插件已热重载并 `ready`：在 Tern 命令面板执行 `Workbench: Open Attention Inbox`（打开 Mission Control）或 `Workbench: Open Cockpit in New Tern Window`（新开独立窗口），快捷键 `ctrl+alt+space` 打开 Omni。
- Tern 原生 ACP 聊天：运行 `/Applications/Tern.app/Contents/MacOS/tern acp wb-omp`，或在 Tern 的 agent 选择器中选择 `Workbench (Rust Server native bridge)`。

完整细节与卸载步骤见 [`docs/architecture/remote-security-and-macos-setup.md`](docs/architecture/remote-security-and-macos-setup.md)。

### 2. 临时手动跑（不修改任何系统或 Tern 配置）

```bash
cargo build --manifest-path native/Cargo.toml -p wb-server --bins
mkdir -p /tmp/wb-demo-home
./native/target/debug/wb-server serve --home /tmp/wb-demo-home --socket /tmp/wb-demo-home/wb.sock &
# 等 stderr 出现 WB_SERVER_READY 后，构建并打开 App 指向该 socket：
bash apps/desktop/scripts/build-app.sh
./dist/mygo-desktop/Workbench.app/Contents/MacOS/Workbench --server-socket /tmp/wb-demo-home/wb.sock
```

### 3. 命令行操作（Rust `wb` CLI）

```bash
cargo run --manifest-path native/Cargo.toml -p wb-server --bin wb -- --socket ~/.workbench/wb.sock doctor
cargo run --manifest-path native/Cargo.toml -p wb-server --bin wb -- --socket ~/.workbench/wb.sock launch --goal "修复 result 使其等于 42 并通过验收" --cwd /path/to/repo
```

## 文档索引

- **现行总纲**：[Rust wb-server + MyGo 原生架构](docs/architecture/rust-server-mygo-native-architecture.md)
- **协议与 RPC 契约**：[protocol-and-rpc-contract.md](docs/architecture/protocol-and-rpc-contract.md)
- **数据模型与防巨表**：[data-model-and-storage-bloat-guard.md](docs/architecture/data-model-and-storage-bloat-guard.md)
- **Super-agent 自主闭环**：[superagent-loop-in-rust.md](docs/architecture/superagent-loop-in-rust.md)
- **远程安全与本机安装手册**：[remote-security-and-macos-setup.md](docs/architecture/remote-security-and-macos-setup.md)
- **直接替换实施记录与 backlog**：[docs/plan/rust-mygo-direct-replacement-plan.md](docs/plan/rust-mygo-direct-replacement-plan.md)
