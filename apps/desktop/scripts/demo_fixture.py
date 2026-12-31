#!/usr/bin/env python3
"""Isolated demo & E2E fixture for the NSH Workstation desktop client.

Never touches ~/.workstation tasks and never calls a paid model. Starts a real
Rust workstation-server with a deterministic fake-omp harness and seeds tasks covering:
  - Super-agent self-repair loop (lie -> independent verify fail -> fix -> pass)
  - A pending high-risk permission gate (approvable from either UI)
  - Two ready tasks (iOS / Android) and multi-file Swift/Kotlin git diffs
"""
import argparse
import json
import os
import shutil
import signal
import socket
import subprocess
import time
from contextlib import suppress
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[3]
WORKSTATION_SERVER_BIN = REPO_ROOT / "native" / "target" / "debug" / "workstation-server"


def rpc_call(sock_path: str, method: str, params: dict, timeout: float = 20.0):
    s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    s.settimeout(timeout)
    try:
        s.connect(sock_path)
        f = s.makefile("rb")
        req_id = f"py-{time.time_ns()}"
        line = json.dumps({"id": req_id, "method": method, "params": params}, ensure_ascii=False) + "\n"
        s.sendall(line.encode("utf-8"))
        while True:
            raw = f.readline()
            if not raw:
                raise RuntimeError(f"server closed during {method}")
            msg = json.loads(raw.decode("utf-8"))
            if msg.get("id") == req_id:
                if msg.get("error"):
                    raise RuntimeError(f"{method} error: {msg['error']}")
                return msg.get("result")
    finally:
        s.close()


FAKE_OMP = r'''#!/usr/bin/env python3
import sys, json, os, time

args = sys.argv[1:]
cwd = "."
if "--cwd" in args:
    cwd = args[args.index("--cwd") + 1]
cfg_p = os.path.join(cwd, ".fake-plan.json")
cfg = json.load(open(cfg_p)) if os.path.exists(cfg_p) else {"mode": "ok"}
mode = cfg.get("mode", "ok")
calls_p = os.path.join(cwd, ".fake-calls")
awaiting_ui = None
awaiting_ui_meta = None
ui_retry = 0
prompt_pid = None

def get_n():
    try:
        return int(open(calls_p).read().strip())
    except Exception:
        return 0

def inc():
    n = get_n() + 1
    open(calls_p, "w").write(str(n))
    return n

def send(o):
    sys.stdout.write(json.dumps(o, ensure_ascii=False) + "\n")
    sys.stdout.flush()

def write_file(rel, content):
    p = os.path.join(cwd, rel)
    os.makedirs(os.path.dirname(p), exist_ok=True)
    with open(p, "w") as f:
        f.write(content)

def write_impl(ok_value):
    write_file("result.txt", f"{ok_value}\n")
    write_file("src/PaymentGateway.swift", """import Foundation

/// Payment gateway retry and idempotency coordinator.
public struct RetryPolicy: Sendable {
    public let maxAttempts: Int
    public let baseDelayMs: UInt64
    public let timeoutMs: UInt64
}

public final class PaymentGateway {
    private let policy: RetryPolicy
    private var settledKeys: Set<String> = []

    public init(policy: RetryPolicy) {
        self.policy = policy
    }

    public func charge(orderId: String, amount: Decimal) async throws -> String {
        let idempotencyKey = "pay-\\(orderId)"
        if settledKeys.contains(idempotencyKey) {
            return idempotencyKey
        }
        var lastError: Error?
        for attempt in 1...policy.maxAttempts {
            do {
                let receipt = try await performWithTimeout(ms: policy.timeoutMs) {
                    try await self.transport(orderId: orderId, amount: amount, key: idempotencyKey)
                }
                settledKeys.insert(idempotencyKey)
                return receipt
            } catch {
                lastError = error
                let backoff = policy.baseDelayMs * UInt64(1 << (attempt - 1))
                try await Task.sleep(nanoseconds: backoff * 1_000_000)
            }
        }
        throw lastError ?? URLError(.timedOut)
    }
}
""")
    write_file("src/RetryPolicy.kt", """package com.workstation.pay

data class RetryPolicy(
    val maxAttempts: Int = 4,
    val baseDelayMs: Long = 120L,
    val backoffMultiplier: Double = 2.0,
)

class RetryExecutor(private val policy: RetryPolicy) {
    suspend fun <T> execute(block: suspend (attempt: Int) -> T): T {
        var attempt = 1
        var lastFailure: Throwable? = null
        while (attempt <= policy.maxAttempts) {
            try {
                return block(attempt)
            } catch (t: Throwable) {
                lastFailure = t
                kotlinx.coroutines.delay(policy.baseDelayMs * attempt)
            }
            attempt += 1
        }
        throw lastFailure ?: IllegalStateException("retry exhausted")
    }
}
""")

def emit_tools(ok_cmd=True):
    send({"type": "tool_execution_start", "toolCallId": "tc_read_1", "toolName": "read", "args": {"file_path": "src/PaymentGateway.swift"}})
    send({"type": "tool_execution_end", "toolCallId": "tc_read_1", "toolName": "read", "isError": False, "result": "读取 38 行：发现重试时未复用幂等键且缺少超时控制"})
    send({"type": "tool_execution_start", "toolCallId": "tc_edit_1", "toolName": "edit", "args": {"file_path": "src/PaymentGateway.swift"}})
    send({"type": "tool_execution_end", "toolCallId": "tc_edit_1", "toolName": "edit", "isError": False, "result": "已写入幂等键复用 + 指数退避 + 超时包装"})
    send({"type": "tool_execution_start", "toolCallId": "tc_bash_1", "toolName": "bash", "args": {"command": "./verify.sh"}})
    send({"type": "tool_execution_end", "toolCallId": "tc_bash_1", "toolName": "bash", "isError": not ok_cmd, "result": "ok" if ok_cmd else "exit code 1"})

def stream_md(text):
    step = max(8, len(text) // 5)
    for i in range(0, len(text), step):
        send({"type": "message_update", "message": {"role": "assistant"}, "assistantMessageEvent": {"type": "text_delta", "delta": text[i:i+step]}})
        time.sleep(0.015)

def emit_message(text):
    send({"type": "agent_start"})
    stream_md(text)
    send({"type": "message_end", "message": {"role": "assistant", "content": [{"type": "text", "text": text}], "usage": {"totalTokens": 640}}})

send({"type": "ready", "sessionId": "fake-nsh-session"})

for raw in sys.stdin:
    raw = raw.strip()
    if not raw:
        continue
    try:
        m = json.loads(raw)
    except Exception:
        continue
    t = m.get("type")
    mid = m.get("id")
    if t == "negotiate_protocol":
        send({"type": "response", "id": mid, "success": True, "data": {"protocolVersion": 2}})
    elif t == "get_state":
        send({"type": "response", "id": mid, "success": True, "data": {"isSettled": True, "isStreaming": False, "hasPendingAsyncWork": False, "queuedMessageCount": 0}})
    elif t == "extension_ui_response":
        if awaiting_ui is not None:
            if m.get("timedOut"):
                if awaiting_ui_meta is not None:
                    ptitle, pcmd, orig_n = awaiting_ui_meta
                    ui_retry += 1
                    send({"type": "extension_ui_request", "id": f"uireq_{orig_n}_r{ui_retry}", "method": "select", "title": ptitle, "message": pcmd, "command": pcmd, "options": ["允许一次", "本任务允许", "拒绝"]})
                continue
            if m.get("cancelled"):
                pid = awaiting_ui
                awaiting_ui = None
                awaiting_ui_meta = None
                send({"type": "prompt_result", "id": pid, "status": "aborted", "sessionSettled": True})
                continue
            open(os.path.join(cwd, ".perm-response.json"), "w").write(json.dumps(m))
            pid = awaiting_ui
            awaiting_ui = None
            awaiting_ui_meta = None
            write_impl("42")
            emit_tools(True)
            txt = "### 权限已获批，发布准备完成\n\n- 已复用幂等键并校验发布包签名\n- 独立验证命令 `./verify.sh` 返回通过\n- `result = 42`"
            emit_message(txt)
            send({"type": "prompt_result", "id": pid, "status": "completed", "sessionSettled": True})
    elif t == "steer":
        send({"type": "response", "id": mid, "success": True})
        open(os.path.join(cwd, ".steered.txt"), "w").write(str(m.get("message", "")))
    elif t == "prompt":
        prompt_pid = mid
        send({"type": "response", "id": mid, "success": True})
        n = inc()
        cfg_now = json.load(open(cfg_p)) if os.path.exists(cfg_p) else cfg
        cur_mode = cfg_now.get("mode", "ok")
        if cur_mode == "lie_then_fix" and n == 1:
            write_impl("21")
            emit_tools(False)
            emit_message("已完成首轮实现：\n- 初步接入重试逻辑\n- 自报验证通过（待独立验收复核）")
            send({"type": "prompt_result", "id": mid, "status": "completed", "sessionSettled": True})
        elif cur_mode == "permission":
            write_impl("42")
            ptitle = cfg_now.get("permissionTitle", "允许执行发布推送命令？")
            pcmd = cfg_now.get("permissionCommand", "git push origin release/v2.4")
            awaiting_ui = mid
            awaiting_ui_meta = (ptitle, pcmd, n)
            ui_retry = 0
            emit_message(f"发布分支代码与幂等重试已实现完毕，准备执行高风险命令，正在申请门禁授权：\n\n```bash\n{pcmd}\n```")
            send({"type": "extension_ui_request", "id": f"uireq_{n}", "method": "select", "title": ptitle, "message": pcmd, "command": pcmd, "options": ["允许一次", "本任务允许", "拒绝"]})
        else:
            write_impl("42")
            emit_tools(True)
            txt = "### 自主实现与自修复完成\n\n| 模块 | 改动 |\n|---|---|\n| `PaymentGateway.swift` | 幂等键复用、指数退避、超时保护 |\n| `RetryPolicy.kt` | 统一重试执行器 |\n\n独立验证 `./verify.sh` 通过，`result=42`。"
            emit_message(txt)
            send({"type": "prompt_result", "id": mid, "status": "completed", "sessionSettled": True})
    elif t == "abort":
        send({"type": "response", "id": mid, "success": True})
        awaiting_ui = None
        awaiting_ui_meta = None
        send({"type": "prompt_result", "id": prompt_pid or "ab", "status": "aborted", "sessionSettled": True})
'''


def run_git(cwd: Path, args: list[str]):
    subprocess.run(["git", *args], cwd=str(cwd), check=True, capture_output=True)


def setup_demo(demo_dir: Path, fresh: bool = False, skip_seed: bool = False):
    if fresh and demo_dir.exists():
        if (demo_dir / "server.pid").exists():
            stop_demo(demo_dir)
        shutil.rmtree(demo_dir)
    home = demo_dir / "home"
    repo = demo_dir / "repo"
    home.mkdir(parents=True, exist_ok=True, mode=0o700)
    (repo / "src").mkdir(parents=True, exist_ok=True)
    (repo / "result.txt").write_text("0\n")
    (repo / "guard.spec").write_text("ORIGINAL\n")
    (repo / "verify.sh").write_text('#!/bin/sh\ntest "$(cat result.txt)" = "42"\n', )
    os.chmod(repo / "verify.sh", 0o755)
    (repo / "src" / "PaymentGateway.swift").write_text("// initial skeleton\nstruct LegacyPayment {}\n")
    (repo / ".fake-plan.json").write_text('{"mode":"lie_then_fix"}')
    (repo / ".gitignore").write_text(".fake-plan.json\n.fake-calls\n.perm-response.json\n.steered.txt\n.last-prompt.txt\n")
    run_git(repo, ["init", "-q"])
    run_git(repo, ["config", "user.email", "nsh-demo@local"])
    run_git(repo, ["config", "user.name", "NSH Demo"])
    run_git(repo, ["add", "result.txt", "guard.spec", "verify.sh", "src/PaymentGateway.swift", ".gitignore"])
    run_git(repo, ["commit", "-qm", "init"])

    fake_omp = demo_dir / "fake-omp.py"
    fake_omp.write_text(FAKE_OMP)
    os.chmod(fake_omp, 0o755)

    if not WORKSTATION_SERVER_BIN.exists():
        subprocess.run(
            ["cargo", "build", "--manifest-path", str(REPO_ROOT / "native" / "Cargo.toml"), "-p", "workstation-server"],
            check=True,
        )

    socket_dir = Path(f"/tmp/workstation-nsh-{os.getpid()}")
    socket_dir.mkdir(parents=True, exist_ok=True, mode=0o700)
    sock = socket_dir / "workstation.sock"
    if sock.exists():
        sock.unlink()

    with (
        open(demo_dir / "server.stdout", "ab") as stdout_f,
        open(demo_dir / "server.stderr", "ab") as stderr_f,
    ):
        proc = subprocess.Popen(
            [str(WORKSTATION_SERVER_BIN), "serve", "--home", str(home), "--socket", str(sock), "--omp-bin", str(fake_omp)],
            stdout=stdout_f,
            stderr=stderr_f,
            start_new_session=True,
        )
    (demo_dir / "server.pid").write_text(str(proc.pid))

    for _ in range(150):
        if sock.exists():
            with suppress(OSError, RuntimeError, json.JSONDecodeError):
                h = rpc_call(str(sock), "system.health", {}, timeout=2.0)
                if h.get("engine") == "rust-workstation-server":
                    break
        if proc.poll() is not None:
            raise RuntimeError(f"workstation-server exited early: {(demo_dir / 'server.stderr').read_text()[-2000:]}")
        time.sleep(0.1)
    else:
        raise RuntimeError("workstation-server did not become ready")

    manifest = {
        "demoDir": str(demo_dir),
        "socketPath": str(sock),
        "repoPath": str(repo),
        "pid": proc.pid,
        "tasks": {},
    }

    if not skip_seed:
        # 1. Self-repair task -> done
        (repo / ".fake-plan.json").write_text('{"mode":"lie_then_fix"}')
        r1 = rpc_call(str(sock), "workstation.launch", {
            "goal": "修复支付网关重试与金额计算幂等问题：第一轮自报不可信，必须通过 ./verify.sh 独立验收并自修复到 result=42",
            "title": "修复支付重试与金额幂等自修复闭环",
            "mode": "autonomy",
            "cwd": str(repo),
            "isolationMode": "in-place",
            "driverKind": "omp-rpc",
            "autonomyProfile": "A2",
            "verifyCommands": ["./verify.sh"],
            "protectedPaths": ["guard.spec"],
            "maxAttempts": 4,
        })
        t1 = r1["taskId"]
        deadline = time.time() + 45
        while time.time() < deadline:
            ov = rpc_call(str(sock), "workstation.overview", {"limit": 50})
            found = next((m for m in ov.get("missions", []) if m["id"] == t1), None)
            if found and found["status"] in ("done", "failed"):
                break
            time.sleep(0.4)
        manifest["tasks"]["selfHeal"] = t1

        # 2. Permission gate task -> waiting_gate (stays open for UI approval)
        (repo / ".fake-plan.json").write_text(json.dumps({
            "mode": "permission",
            "permissionTitle": "允许推送 release/v2.4 分支到 origin 并触发发布？",
            "permissionCommand": "git push origin release/v2.4:release/v2.4 --set-upstream",
        }, ensure_ascii=False))
        r2 = rpc_call(str(sock), "workstation.launch", {
            "goal": "准备 v2.4 移动端结算版本发布：确认幂等重试实现无误后，申请发布推送门禁并完成发布验证",
            "title": "发布 v2.4 支付网关分支（待门禁审批）",
            "mode": "autonomy",
            "cwd": str(repo),
            "isolationMode": "in-place",
            "driverKind": "omp-rpc",
            "autonomyProfile": "A2",
            "verifyCommands": ["./verify.sh"],
            "protectedPaths": ["guard.spec"],
        })
        t2 = r2["taskId"]
        deadline = time.time() + 35
        perm_ready = False
        last_perm_status = None
        while time.time() < deadline:
            ov = rpc_call(str(sock), "workstation.overview", {"limit": 50})
            found = next((m for m in ov.get("missions", []) if m["id"] == t2), None)
            if found:
                last_perm_status = found["status"]
                if found["status"] == "waiting_gate":
                    perm_ready = True
                    break
            time.sleep(0.3)
        if not perm_ready:
            raise RuntimeError(f"permission gate task {t2} did not reach waiting_gate (last status: {last_perm_status})")
        manifest["tasks"]["permission"] = t2

        # Restore fake plan to ok so later interactive launches work smoothly
        (repo / ".fake-plan.json").write_text('{"mode":"ok"}')

        # 3 & 4. Ready tasks for sidebar/board richness
        for key, title, goal in [
            ("iosReady", "iOS SwiftUI 结算确认页与无障碍适配", "实现 iOS 17+ SwiftUI 结算确认页：包含 Apple Pay 按钮、金额明细折叠卡、VoiceOver 无障碍标签，并使用 baguette 驱动 iOS 模拟器完成 UI 验证与截图对比。"),
            ("androidReady", "Android Compose 账单列表性能优化", "优化 Android Compose LazyColumn 万级账单列表滚动帧率至 120fps，消除重组抖动，并通过独立 Gradle 测试与模拟器滑动帧率采样验收。"),
        ]:
            r = rpc_call(str(sock), "workstation.launch", {
                "goal": goal,
                "title": title,
                "mode": "autonomy",
                "cwd": str(repo),
                "isolationMode": "in-place",
                "driverKind": "omp-rpc",
                "autonomyProfile": "A2",
                "verifyCommands": ["./verify.sh"],
                "autoStart": False,
            })
            manifest["tasks"][key] = r["taskId"]

        # 5. Dynamic DAG workflow task (autoStart=False, seeded pending nodes; E2E adds/removes/retries live)
        wf_dir = demo_dir / "wf-workspace"
        wf_dir.mkdir(parents=True, exist_ok=True)
        rw = rpc_call(str(sock), "workstation.launch", {
            "goal": "动态工作流编排演示：基础实现与在线节点增删",
            "title": "动态 DAG 编排演示（可增删改节点）",
            "mode": "workflow",
            "cwd": str(wf_dir),
            "isolationMode": "in-place",
            "autoStart": False,
            "workflowSpec": {
                "name": "动态编排演示",
                "maxParallel": 3,
                "nodes": [
                    {"id": "impl", "title": "基础模块实现", "kind": "command", "command": "echo base > base.txt"},
                    {"id": "verify", "title": "独立产物验收", "kind": "command", "command": "test -f base.txt", "dependsOn": ["impl"]},
                ],
            },
        })
        manifest["tasks"]["dynamicWf"] = rw["taskId"]

    ov_final = rpc_call(str(sock), "workstation.overview", {"limit": 50})
    manifest["statuses"] = {m["title"]: m["status"] for m in ov_final.get("missions", [])}
    (demo_dir / "demo.json").write_text(json.dumps(manifest, ensure_ascii=False, indent=2))
    print(json.dumps(manifest, ensure_ascii=False))
    return manifest


def stop_demo(demo_dir: Path):
    pid_file = demo_dir / "server.pid"
    if not pid_file.exists():
        return
    try:
        pid = int(pid_file.read_text().strip())
    except (OSError, ValueError):
        return
    with suppress(OSError):
        os.killpg(pid, signal.SIGTERM)
    time.sleep(0.3)
    with suppress(OSError):
        os.killpg(pid, signal.SIGKILL)


def main():
    ap = argparse.ArgumentParser()
    sub = ap.add_subparsers(dest="cmd", required=True)
    s = sub.add_parser("setup")
    s.add_argument("--dir", default="/tmp/workstation-nsh-demo")
    s.add_argument("--fresh", action="store_true")
    s.add_argument("--skip-seed", action="store_true")
    st = sub.add_parser("stop")
    st.add_argument("--dir", default="/tmp/workstation-nsh-demo")
    args = ap.parse_args()
    d = Path(args.dir)
    if args.cmd == "setup":
        setup_demo(d, args.fresh, args.skip_seed)
    elif args.cmd == "stop":
        stop_demo(d)


if __name__ == "__main__":
    main()
