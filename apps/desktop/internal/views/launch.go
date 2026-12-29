package views

import (
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"wb/desktop/internal/store"
	"wb/desktop/internal/theme"
)

func LaunchView(st *store.Store) {
	ui.Column().Style(s.Gap(14), s.Width(s.Fill)).Children(func() {
		ui.Row().Style(s.Gap(16), s.Align(s.Start), s.Width(s.Fill)).Children(func() {
			// Left main form
			ui.Column().Style(s.Grow(1), s.Gap(14)).Children(func() {
				theme.Panel(func() {
					theme.SectionTitle("目标与独立验收")
					theme.Muted("用自然语言说清楚要达成什么结果、有哪些边界约束。验收命令由 Core 独立执行，不信 agent 自报。")
					ui.TextArea(st.LaunchGoal).
						Placeholder("输入任务目标：背景、约束、验收标准…（支持中文输入法与 Cmd+Enter 发起）").
						OnSubmit(func() { st.LaunchFromForm() }).
						Style(theme.InputBox, s.Width(s.Fill), s.Height(132))

					ui.Column().Style(s.Gap(5)).Children(func() {
						theme.TextLabel("工程目录 (cwd)", 12, theme.TextSub)
						ui.TextInput(st.LaunchCwd).Placeholder("仓库绝对路径，例如 /Users/you/Git/project-a").Style(theme.InputBox, s.Width(s.Fill), s.Height(34))
					})

					ui.Column().Style(s.Gap(5)).Children(func() {
						theme.TextLabel("独立验收命令（每行一条，留空自动识别语言栈）", 12, theme.TextSub)
						ui.TextArea(st.LaunchVerify).Placeholder("例如：go test ./...\n或 xcodebuild -scheme App test").Style(theme.InputBox, s.Width(s.Fill), s.Height(68))
					})

					ui.Column().Style(s.Gap(5)).Children(func() {
						theme.TextLabel("保护文件（防篡改，agent 改动会被还原并判验收失败）", 12, theme.TextSub)
						ui.TextInput(st.LaunchProtected).Placeholder("例如 verify.sh 或 tests/core_test.rs，多个用空格或分号分隔").Style(theme.InputBox, s.Width(s.Fill), s.Height(34))
					})
				})

				// Driver & Mobile verification section
				theme.Panel(func() {
					theme.SectionTitle("Harness 驱动与移动端验证")
					ui.Dynamic(func() {
						d := st.LaunchDriver.Get()
						custom := st.LaunchAcpCmd.Get() != ""
						ui.Row().Style(s.Gap(8)).Children(func() {
							theme.Pill("omp-rpc（主力）", d == "omp-rpc" && !custom, func() { st.LaunchDriver.Set("omp-rpc"); st.LaunchAcpCmd.Set("") })
							theme.Pill("通用 ACP Agent", d != "omp-rpc" || custom, func() {
								if st.LaunchDriver.Get() == "omp-rpc" {
									st.LaunchDriver.Set("acp-v1")
								}
							})
						})
					})
					ui.Dynamic(func() {
						if st.LaunchDriver.Get() != "omp-rpc" || st.LaunchAcpCmd.Get() != "" {
							ui.TextInput(st.LaunchAcpCmd).Placeholder("自定义 ACP 启动命令（可选），例如 claude-code-acp；留空默认 claude-code-acp").Style(theme.InputBox, s.Width(s.Fill), s.Height(34))
						}
					})

					theme.Divider()

					ui.Dynamic(func() {
						on := st.LaunchMobileOn.Get()
						lbl := "启用移动端闭环验证：关（默认仅命令级验收）"
						if on {
							lbl = "启用移动端闭环验证：开（独立验收后追加真机/模拟器验证）"
						}
						theme.Btn(lbl, on, func() { st.LaunchMobileOn.Set(!on) })
					})
					ui.Dynamic(func() {
						if st.LaunchMobileOn.Get() {
							ui.Column().Style(s.Gap(8), s.PaddingY(4)).Children(func() {
								ui.Dynamic(func() {
									p := st.LaunchMobilePlat.Get()
									ui.Row().Style(s.Gap(8)).Children(func() {
										theme.Pill("iOS 模拟器", p == "ios", func() { st.LaunchMobilePlat.Set("ios") })
										theme.Pill("Android 设备/模拟器", p == "android", func() { st.LaunchMobilePlat.Set("android") })
									})
								})
								ui.TextInput(st.LaunchMobileAssert).Placeholder("可选：应用启动后屏幕上必须出现的文本，如「登录成功」（会自动附加断言与截图证据）").Style(theme.InputBox, s.Width(s.Fill), s.Height(34))
							})
						}
					})
				})
			})

			// Right execution contract panel
			ui.Column().Style(s.Width(350), s.Gap(14)).Children(func() {
				theme.Panel(func() {
					theme.SectionTitle("执行契约")
					theme.Muted("执行方式")
					ui.Dynamic(func() {
						m := st.LaunchMode.Get()
						ui.Column().Style(s.Gap(6)).Children(func() {
							ui.Row().Style(s.Gap(6)).Children(func() {
								theme.Pill("自主闭环", m == "autonomy", func() { st.LaunchMode.Set("autonomy") })
								theme.Pill("工作流编排", m == "workflow", func() { st.LaunchMode.Set("workflow") })
								theme.Pill("交互会话", m == "session", func() { st.LaunchMode.Set("session") })
							})
							theme.Muted(modeExplain(m))
						})
					})

					theme.Muted("工作区隔离")
					ui.Dynamic(func() {
						iso := st.LaunchIso.Get()
						ui.Column().Style(s.Gap(6)).Children(func() {
							ui.Row().Style(s.Gap(6)).Children(func() {
								theme.Pill("auto", iso == "auto", func() { st.LaunchIso.Set("auto") })
								theme.Pill("worktree", iso == "worktree", func() { st.LaunchIso.Set("worktree") })
								theme.Pill("目录池", iso == "pool", func() { st.LaunchIso.Set("pool") })
								theme.Pill("原地互斥", iso == "in-place", func() { st.LaunchIso.Set("in-place") })
							})
							theme.Muted(isoExplain(iso))
						})
					})

					theme.Muted("自主授权档位（决定哪些动作自动放行）")
					ui.Dynamic(func() {
						a := st.LaunchAuto.Get()
						ui.Column().Style(s.Gap(6)).Children(func() {
							ui.Row().Style(s.Gap(6)).Children(func() {
								theme.Pill("A1", a == "A1", func() { st.LaunchAuto.Set("A1") })
								theme.Pill("A2 推荐", a == "A2", func() { st.LaunchAuto.Set("A2") })
								theme.Pill("A3", a == "A3", func() { st.LaunchAuto.Set("A3") })
								theme.Pill("A4", a == "A4", func() { st.LaunchAuto.Set("A4") })
							})
							theme.Muted(autoExplain(a))
						})
					})

					ui.Column().Style(s.Background(theme.Bg), s.BorderWidth(1), s.BorderColor(theme.BorderSoft), s.Radius(6), s.Padding(10), s.Gap(4)).Children(func() {
						theme.TextLabel("安全底线（任何档位都生效）", 12, theme.Text)
						theme.Muted("git push --force、rm -rf、sudo、远端 MR 合并等高危动作永远先弹 Gate 经你批准；绝不自动合并 MR。")
					})
				})
			})
		})

		// Bottom action bar
		theme.Panel(func() {
			ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center), s.Width(s.Fill)).Children(func() {
				ui.Row().Style(s.Gap(10), s.Align(s.Center)).Children(func() {
					ui.Dynamic(func() {
						busy := st.LaunchBusy.Get()
						lbl := "开始执行任务"
						if busy {
							lbl = "正在启动…"
						}
						theme.Btn(lbl, true, func() { st.LaunchFromForm() })
					})
					theme.Btn("清空输入", false, func() {
						st.LaunchGoal.Set("")
						st.LaunchVerify.Set("")
					})
					theme.Muted("只有点击「开始执行任务」后才会调用模型并产生费用。")
				})
			})
		})
	})
}

func modeExplain(m string) string {
	switch m {
	case "workflow":
		return "多节点 DAG 编排：先跑「理解实现与自修复」子任务，再执行移动验证或独立命令节点，支持并行节点与失败门禁。"
	case "session":
		return "交互会话模式：一轮对话完成后保留会话进入就绪态，适合先聊方案再派活。"
	default:
		return "自主闭环模式（推荐）：发送目标后自动实现、Core 独立验收、失败证据回投自修复，直到通过验收。"
	}
}

func isoExplain(iso string) string {
	switch iso {
	case "worktree":
		return "单仓 worktree 隔离：为任务创建独立 git worktree 目录，不改动主目录工作区。"
	case "pool":
		return "多目录槽位池：从 FutuClient1..N 类目录池租一个独立目录，并发任务各占不同槽位。"
	case "in-place":
		return "原地目录 + 写者租约：直接在指定目录工作，同目录同时只允许一个写者任务。"
	default:
		return "自动选择：单 Git 仓默认 worktree；多 Git 子仓工程优先分配目录池槽位，否则原地加写锁。"
	}
}

func autoExplain(a string) string {
	switch a {
	case "A1":
		return "A1 最保守：只读命令自动放行，测试脚本执行也需确认（适合首次探索陌生仓库）。"
	case "A3":
		return "A3 较激进：常规合并/网络下载类命令可自动执行，git push 与高危操作仍弹审批。"
	case "A4":
		return "A4 高自主：常规 push 也可自动执行，但 force push、rm -rf 等仍强制拦截审批。"
	default:
		return "A2 平衡档：本地测试、构建、代码读写自动执行；git push 等外部可见动作仍需你批准。"
	}
}
