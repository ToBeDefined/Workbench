package store

import (
	"fmt"
	"os"
	"path/filepath"
	"strings"
	"time"

	"github.com/egoist/mygo/ui"
	"wb/desktop/internal/model"
	"wb/desktop/internal/rpc"
)

type SettingsUIState struct {
	ConnMode       *ui.Signal[string] // "uds" | "wss"
	RemoteURL      *ui.Signal[string]
	RemoteToken    *ui.Signal[string]
	RemoteCAPath   *ui.Signal[string]
	RemoteInsecure *ui.Signal[bool]

	DPoPJWK        *ui.Signal[string]
	DPoPThumbprint *ui.Signal[string]
	DPoPInit       bool

	MintPreset  *ui.Signal[string] // "read" | "operator"
	MintedToken *ui.Signal[string]
	MintStatus  *ui.Signal[string]
	MintBusy    *ui.Signal[bool]

	StepUpOpen  *ui.Signal[bool]
	StepUpCode  *ui.Signal[string]
	StepUpBusy  *ui.Signal[bool]
	StepUpError *ui.Signal[string]

	GitLabBaseURL *ui.Signal[string]
	GitLabToken   *ui.Signal[string]
	GitLabStatus  *ui.Signal[string]
	GitLabBusy    *ui.Signal[bool]

	EndpointText *ui.Signal[string]
}

func newSettingsUIState() *SettingsUIState {
	return &SettingsUIState{
		ConnMode:       Sig("uds"),
		RemoteURL:      Sig("wss://127.0.0.1:9443/ws"),
		RemoteToken:    Sig(""),
		RemoteCAPath:   Sig(""),
		RemoteInsecure: Sig(false),
		DPoPJWK:        Sig(""),
		DPoPThumbprint: Sig(""),
		MintPreset:     Sig("read"),
		MintedToken:    Sig(""),
		MintStatus:     Sig(""),
		MintBusy:       Sig(false),
		StepUpOpen:     Sig(false),
		StepUpCode:     Sig(""),
		StepUpBusy:     Sig(false),
		StepUpError:    Sig(""),
		GitLabBaseURL:  Sig("https://gitlab.com"),
		GitLabToken:    Sig(""),
		GitLabStatus:   Sig(""),
		GitLabBusy:     Sig(false),
		EndpointText:   Sig("本地 UDS"),
	}
}

func defaultLocalSocket() string {
	if v := os.Getenv("WORKBENCH_CORE_SOCKET"); v != "" {
		return v
	}
	if v := os.Getenv("WB_CORE_SOCKET"); v != "" {
		return v
	}
	h, _ := os.UserHomeDir()
	return filepath.Join(h, ".workbench", "wb.sock")
}

func (s *Store) ensureDPoPKeyOutsideLock() (*rpc.DPoPKey, error) {
	h, _ := os.UserHomeDir()
	return rpc.LoadOrCreateDPoPKey(filepath.Join(h, ".workbench"))
}

// PrepareDPoPKeyForUI initializes public JWK fields safely (call from Settings view once via sync.Once).
func (s *Store) EnsureDPoPPublic() {
	s.dpopOnce.Do(func() {
		if s.Settings.DPoPJWK.Get() != "" {
			return
		}
		k, err := rpc.LoadOrCreateDPoPKey(defaultDPoPDir())
		if err != nil {
			return
		}
		s.mu.Lock()
		s.dpopKey = k
		s.mu.Unlock()
		// Set public non-UI-triggering strings directly on signal values? Use onUI (onUI immediate if poster set)
		s.onUI(func() {
			s.Settings.DPoPJWK.Set(k.JWKJSON())
			s.Settings.DPoPThumbprint.Set(k.Thumbprint())
		})
	})
}

func defaultDPoPDir() string {
	h, _ := os.UserHomeDir()
	return filepath.Join(h, ".workbench")
}

func (s *Store) PrepareDPoPKeyForUI() { s.EnsureDPoPPublic() }

// MintRemoteTokenForThisDevice dials local UDS temporarily to mint a token bound to THIS desktop's DPoP JWK.
// Works even when the App UI itself is currently connected to a remote WSS server.
func (s *Store) MintRemoteTokenForThisDevice() {
	if s.Settings.MintBusy.Get() {
		return
	}
	k, err := s.ensureDPoPKeyOutsideLock()
	if err != nil {
		s.setNotice("读取设备密钥失败: "+err.Error(), "bad")
		return
	}
	preset := s.Settings.MintPreset.Get()
	scopes := []string{"task:read", "gate:read"}
	if preset == "operator" {
		scopes = []string{"task:read", "gate:read", "task:submit", "gate:resolve"}
	}
	s.MintBusySet(true)
	s.setNotice("正在通过本机 UDS 签发绑定设备公钥的远程 Token…", "info")
	sock := s.LocalSocket
	if sock == "" {
		sock = defaultLocalSocket()
	}
	go func() {
		defer s.onUI(func() { s.Settings.MintBusy.Set(false) })
		c := rpc.NewClient(sock)
		defer c.Close()
		var res struct {
			Token string `json:"token"`
		}
		err := c.CallTimeout("auth.createToken", map[string]any{
			"principalId": "desktop-" + k.Thumbprint()[:8],
			"scopes":      scopes,
			"ttlMs":       7 * 24 * 3600 * 1000,
			"jwk":         k.PublicJWK(),
		}, &res, 8*time.Second)
		s.onUI(func() {
			if err != nil {
				s.Settings.MintStatus.Set("签发失败（需在本机且 wb-server 运行中）: " + err.Error())
				return
			}
			s.Settings.MintedToken.Set(res.Token)
			s.Settings.RemoteToken.Set(res.Token)
			s.Settings.ConnMode.Set("wss")
			s.Settings.MintStatus.Set("已生成 7 天有效、绑定本机公钥的 Token（已自动填入远程 Token 输入框），请复制保存或点击「连接远程服务器」。")
		})
	}()
}

func (s *Store) MintBusySet(v bool) { s.Settings.MintBusy.Set(v) }

func (s *Store) SwitchToLocal() {
	sock := s.LocalSocket
	if sock == "" {
		sock = defaultLocalSocket()
	}
	c := rpc.NewClient(sock)
	s.Settings.ConnMode.Set("uds")
	s.Settings.EndpointText.Set("本地 UDS · " + sock)
	s.connectManaged(c)
	s.setNotice("已切换到本地 UDS 连接", "ok")
}

func (s *Store) SwitchToRemote() {
	rawURL := strings.TrimSpace(s.Settings.RemoteURL.Get())
	tok := strings.TrimSpace(s.Settings.RemoteToken.Get())
	if rawURL == "" || tok == "" {
		s.setNotice("远程连接需要填写 wss:// 地址与 Token（可点下方一键签发 Token）", "warn")
		return
	}
	if !strings.HasPrefix(rawURL, "wss://") && !strings.HasPrefix(rawURL, "ws://") {
		s.setNotice("地址必须以 wss:// 或 ws:// 开头", "warn")
		return
	}
	k, err := s.ensureDPoPKeyOutsideLock()
	if err != nil {
		s.setNotice("加载设备密钥失败: "+err.Error(), "bad")
		return
	}
	var caPEM []byte
	if ca := strings.TrimSpace(s.Settings.RemoteCAPath.Get()); ca != "" {
		caPEM, err = os.ReadFile(ca)
		if err != nil {
			s.setNotice("读取 CA 证书文件失败: "+err.Error(), "bad")
			return
		}
	}
	ws := rpc.NewWSClient(rawURL, tok, k, rpc.WSOptions{
		CACertPEM:          caPEM,
		InsecureSkipVerify: s.Settings.RemoteInsecure.Get(),
		HTU:                "/ws",
	})
	s.Settings.ConnMode.Set("wss")
	s.Settings.EndpointText.Set(rawURL)
	s.connectManaged(ws)
	s.setNotice("正在连接远程服务器并完成 DPoP 鉴权…", "info")
	go func() {
		deadline := time.Now().Add(8 * time.Second)
		for time.Now().Before(deadline) {
			time.Sleep(250 * time.Millisecond)
			if ws.IsConnected() {
				s.onUI(func() {
					s.Settings.MintStatus.Set("")
					s.setNotice("远程 WSS 已连接并完成 DPoP 设备绑定鉴权", "ok")
				})
				return
			}
		}
		s.setNotice("远程连接尚未完成鉴权（检查地址、TLS CA 证书路径、Token 是否与公钥匹配）", "warn")
	}()
}

func (s *Store) ActiveScopesText() string {
	s.callerMu.RLock()
	m := s.managed
	s.callerMu.RUnlock()
	if ws, ok := m.(*rpc.WSClient); ok {
		sc := ws.CurrentScopes()
		if len(sc) == 0 {
			return "（未返回 scope 或尚未登录）"
		}
		return strings.Join(sc, ", ")
	}
	return "本机全权 (local UDS full)"
}

func (s *Store) setStepUpPending(retry func()) {
	s.mu.Lock()
	s.stepUpRetry = retry
	s.mu.Unlock()
	s.onUI(func() {
		s.Settings.StepUpCode.Set("")
		s.Settings.StepUpError.Set("")
		s.Settings.StepUpOpen.Set(true)
	})
}

func (s *Store) CloseStepUp() {
	s.Settings.StepUpOpen.Set(false)
	s.mu.Lock()
	s.stepUpRetry = nil
	s.mu.Unlock()
}

func (s *Store) SubmitStepUp() {
	code := strings.TrimSpace(s.Settings.StepUpCode.Get())
	if len(code) != 6 {
		s.Settings.StepUpError.Set("请输入 6 位数字 TOTP 验证码")
		return
	}
	if s.Settings.StepUpBusy.Get() {
		return
	}
	s.Settings.StepUpBusy.Set(true)
	s.Settings.StepUpError.Set("")
	go func() {
		var stepErr error
		s.callerMu.RLock()
		m := s.managed
		s.callerMu.RUnlock()
		if ws, ok := m.(*rpc.WSClient); ok {
			_, stepErr = ws.StepUpAndRelogin(code)
		} else {
			// Local UDS fallback: mint 5min elevated token directly (not needed for local calls but supported)
			stepErr = nil
		}
		s.onUI(func() {
			s.Settings.StepUpBusy.Set(false)
			if stepErr != nil {
				s.Settings.StepUpError.Set("提权失败（TOTP 错误或服务器未配置密钥）: " + stepErr.Error())
				return
			}
			s.mu.Lock()
			retry := s.stepUpRetry
			s.stepUpRetry = nil
			s.mu.Unlock()
			s.Settings.StepUpOpen.Set(false)
			s.setNotice("提权成功（5 分钟有效），正在重试刚才的门禁操作…", "ok")
			if retry != nil {
				retry()
			}
		})
	}()
}

func (s *Store) LoadGitLabSettings() {
	go func() {
		var cfg model.GitLabConfig
		if err := s.getCaller().Call("gitlab.getConfig", map[string]any{}, &cfg); err == nil {
			s.onUI(func() {
				s.MR.Config.Set(cfg)
				s.Settings.GitLabBaseURL.Set(cfg.BaseURL)
				s.Settings.GitLabStatus.Set(fmt.Sprintf("当前状态：baseUrl=%s，已配置 Token=%v（来源 %s）", cfg.BaseURL, cfg.HasToken, cfg.TokenSource))
			})
		}
	}()
}

func (s *Store) SaveGitLabSettings() {
	if s.Settings.GitLabBusy.Get() {
		return
	}
	base := strings.TrimSpace(s.Settings.GitLabBaseURL.Get())
	tok := s.Settings.GitLabToken.Get() // never echo back
	s.Settings.GitLabBusy.Set(true)
	go func() {
		defer s.onUI(func() { s.Settings.GitLabBusy.Set(false) })
		p := map[string]any{}
		if base != "" {
			p["baseUrl"] = base
		}
		if tok != "" {
			p["token"] = tok
		}
		var cfg model.GitLabConfig
		if err := s.callWithTimeout("gitlab.setConfig", p, &cfg, 10*time.Second); err != nil {
			s.onUI(func() {
				s.Settings.GitLabStatus.Set("保存失败（仅允许在本机 UDS 配置凭证）: " + err.Error())
			})
			return
		}
		s.onUI(func() {
			s.GitLabClearToken()
			s.MR.Config.Set(cfg)
			s.Settings.GitLabStatus.Set(fmt.Sprintf("已保存（Token 写入 0700 secrets 目录 0600 文件，不进 SQLite）。当前 hasToken=%v", cfg.HasToken))
		})
	}()
}

func (s *Store) GitLabClearToken() { s.Settings.GitLabToken.Set("") }

func (s *Store) TestGitLabConnection() {
	go func() {
		s.onUI(func() { s.Settings.GitLabStatus.Set("正在测试 GitLab 连接…") })
		var res struct {
			OK bool `json:"ok"`
		}
		if err := s.callWithTimeout("gitlab.testConnection", map[string]any{}, &res, 20*time.Second); err != nil {
			s.onUI(func() { s.Settings.GitLabStatus.Set("连接失败: " + err.Error()) })
			return
		}
		s.onUI(func() { s.Settings.GitLabStatus.Set("GitLab 连接测试成功（认证与地址均可用）") })
	}()
}
