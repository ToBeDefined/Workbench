package views

import (
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"wb/desktop/internal/store"
	"wb/desktop/internal/theme"
)

func SettingsView(st *store.Store) {
	st.EnsureDPoPPublic()
	// DPoP public key init happens via tab-switch load or lazily below through EnsureDPoPPublic

	ui.Column().Style(s.Gap(14), s.Width(s.Fill)).Children(func() {
		// Connection section
		theme.Panel(func() {
			theme.SectionTitle("服务器连接（本地 UDS 或远程加密 WSS）")
			theme.Muted("所有任务状态、记忆和门禁都由后端常驻进程持有。你可以随时切换连接方式，当前默认连接本机常驻后台。")
			ui.Dynamic(func() {
				cm := st.Settings.ConnMode.Get()
				ui.Row().Style(s.Gap(8)).Children(func() {
					theme.Pill("本地 UDS（本机全权）", cm == "uds", func() { st.SwitchToLocal() })
					theme.Pill("远程 WSS（DPoP 绑定鉴权）", cm == "wss", func() { st.Settings.ConnMode.Set("wss") })
				})
			})

			ui.Dynamic(func() {
				if st.Settings.ConnMode.Get() == "uds" {
					ui.Column().Style(s.Gap(8)).Children(func() {
						theme.KVMono("Socket 路径", st.LocalSocket)
						theme.KV("权限级别", st.ActiveScopesText())
						theme.Btn("连接本地 UDS", true, func() { st.SwitchToLocal() })
					})
				} else {
					ui.Column().Style(s.Gap(8)).Children(func() {
						ui.Column().Style(s.Gap(4)).Children(func() {
							theme.Dim("远程服务器地址（建议 wss:// 加密）")
							ui.TextInput(st.Settings.RemoteURL).Placeholder("wss://host.example.com:9443/ws").Style(theme.InputBox, s.Width(s.Fill), s.Height(34))
						})
						ui.Column().Style(s.Gap(4)).Children(func() {
							theme.Dim("访问 Token（需与本机下方 DPoP 公钥绑定）")
							ui.TextInput(st.Settings.RemoteToken).Placeholder("粘贴 Token").Style(theme.InputBox, s.Width(s.Fill), s.Height(34))
						})
						ui.Column().Style(s.Gap(4)).Children(func() {
							theme.Dim("自定义根 CA 证书路径（可选，PEM 格式；用于自签内网证书）")
							ui.TextInput(st.Settings.RemoteCAPath).Placeholder("/path/to/ca.pem（留空使用系统信任根）").Style(theme.InputBox, s.Width(s.Fill), s.Height(34))
						})
						ui.Dynamic(func() {
							ins := st.Settings.RemoteInsecure.Get()
							lbl := "跳过 TLS 证书校验：关（安全默认）"
							if ins {
								lbl = "跳过 TLS 证书校验：开（仅本机自签联调，存在中间人风险）"
							}
							theme.Btn(lbl, ins, func() { st.Settings.RemoteInsecure.Set(!ins) })
						})
						ui.Row().Style(s.Gap(8)).Children(func() {
							theme.Btn("连接远程服务器", true, func() { st.SwitchToRemote() })
							theme.Btn("切回本地 UDS", false, func() { st.SwitchToLocal() })
						})
					})
				}
			})

			theme.Divider()
			ui.Dynamic(func() {
				theme.KV("当前连接", st.Settings.EndpointText.Get())
				theme.KV("已授权 Scope", st.ActiveScopesText())
			})
		})

		// DPoP device identity + token minting
		theme.Panel(func() {
			theme.SectionTitle("本机 DPoP 设备身份与远程 Token 签发")
			theme.Muted("远程 Token 绑定这台电脑的 Ed25519 公钥指纹（jkt）。即使 Token 被复制到其他电脑，没有本机私钥完成 DPoP 签名也无法登录。Token 7 天有效，高危远程审批还需 TOTP 二次提权。")
			ui.Dynamic(func() {
				theme.KV("JWK 指纹 (jkt)", st.Settings.DPoPThumbprint.Get())
			})
			ui.Column().Style(s.Background(theme.Bg), s.BorderWidth(1), s.BorderColor(theme.BorderSoft), s.Radius(6), s.Padding(10)).Children(func() {
				ui.Dynamic(func() { theme.MonoText(st.Settings.DPoPJWK.Get(), 11, theme.TextSub) })
			})

			ui.Dynamic(func() {
				mp := st.Settings.MintPreset.Get()
				ui.Row().Style(s.Gap(6)).Children(func() {
					theme.Pill("只读观察（看任务与 Diff）", mp == "read", func() { st.Settings.MintPreset.Set("read") })
					theme.Pill("操作员（可发起任务与批准普通 Gate）", mp == "operator", func() { st.Settings.MintPreset.Set("operator") })
				})
			})
			ui.Row().Style(s.Gap(8), s.Align(s.Center)).Children(func() {
				ui.Dynamic(func() {
					lbl := "一键在本机签发绑定公钥的 Token"
					if st.Settings.MintBusy.Get() {
						lbl = "正在签发…"
					}
					theme.Btn(lbl, true, func() { st.MintRemoteTokenForThisDevice() })
				})
				theme.Muted("通过本机 UDS 安全签发并自动填入上方远程 Token 输入框（不影响当前已建立的连接）。")
			})
			ui.Dynamic(func() {
				if m := st.Settings.MintStatus.Get(); m != "" {
					theme.TextLabel(m, 12, theme.AccentFg)
				}
			})
			ui.Dynamic(func() {
				if t := st.Settings.MintedToken.Get(); t != "" {
					ui.Column().Style(s.Gap(4)).Children(func() {
						theme.Dim("签发的 Token（请保存到密码管理器，也支持在手机上手动配置时使用）")
						ui.TextInput(st.Settings.RemoteToken).Style(theme.InputBox, s.Width(s.Fill), s.Height(32))
					})
				}
			})
		})

		// GitLab integration
		theme.Panel(func() {
			theme.SectionTitle("GitLab 集成（只创建 Draft MR，绝不自动合并）")
			theme.Muted("Token 保存在服务端私有目录的 0600 权限文件中，绝不写入 SQLite、也不会被任何查询 RPC 回显。仅允许本机 UDS 连接写入。")
			ui.Column().Style(s.Gap(6)).Children(func() {
				theme.Dim("GitLab 实例地址")
				ui.TextInput(st.Settings.GitLabBaseURL).Placeholder("https://gitlab.example.com").Style(theme.InputBox, s.Width(s.Fill), s.Height(34))
			})
			ui.Column().Style(s.Gap(6)).Children(func() {
				theme.Dim("Private Token（留空表示保持已保存的 Token 不变）")
				ui.TextInput(st.Settings.GitLabToken).Password(true).Placeholder("glpat-...（只写不回显）").Style(theme.InputBox, s.Width(s.Fill), s.Height(34))
			})
			ui.Row().Style(s.Gap(8)).Children(func() {
				theme.Btn("保存 GitLab 配置", true, func() { st.SaveGitLabSettings() })
				theme.Btn("测试 GitLab 连接", false, func() { st.TestGitLabConnection() })
			})
			ui.Dynamic(func() {
				if m := st.Settings.GitLabStatus.Get(); m != "" {
					theme.TextLabel(m, 12, theme.TextSub)
				}
			})
		})
	})
}

func renderStepUpDialog(st *store.Store) {
	ui.Dialog(st.Settings.StepUpOpen, func(panel ui.Element) {
		_ = panel
		ui.Column().Style(s.Background(theme.Card), s.BorderWidth(1), s.BorderColor(theme.Warn), s.Radius(10), s.Width(480), s.Padding(22), s.Gap(12)).Children(func() {
			theme.Title("远程高危门禁二次提权")
			theme.Muted("你正在远程连接下批准一个 high / critical 风险操作。请输入认证器上的 6 位 TOTP 动态口令换取 5 分钟提权凭证，验证通过后会自动重试刚才的门禁操作。")
			ui.TextInput(st.Settings.StepUpCode).Placeholder("输入 6 位数字 TOTP 验证码").Style(theme.InputBox, s.Width(s.Fill), s.Height(40))
			ui.Dynamic(func() {
				if e := st.Settings.StepUpError.Get(); e != "" {
					theme.TextLabel(e, 12, theme.Bad)
				}
			})
			ui.Row().Style(s.Justify(s.End), s.Gap(8)).Children(func() {
				theme.Btn("取消", false, func() { st.CloseStepUp() })
				ui.Dynamic(func() {
					lbl := "验证并重试审批"
					if st.Settings.StepUpBusy.Get() {
						lbl = "正在验证…"
					}
					theme.Btn(lbl, true, func() { st.SubmitStepUp() })
				})
			})
		})
	})
}
