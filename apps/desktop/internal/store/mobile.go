package store

import (
	"encoding/base64"
	"strings"
	"time"

	"github.com/egoist/mygo/ui"
	"wb/desktop/internal/model"
)

type MobileUIState struct {
	Devices         *ui.Signal[[]model.MobileDevice]
	PlatformFilter  *ui.Signal[string]
	Loading         *ui.Signal[bool]
	Runs            *ui.Signal[[]model.MobileRun] // for current detail/mobile view
	AllRecentRuns   *ui.Signal[[]model.MobileRun] // global latest runs
	SelRunIdx       *ui.Signal[int]
	ShotPath        *ui.Signal[string]
	ShotBitmap      *ui.Signal[*ui.Bitmap]
	ShotCaption     *ui.Signal[string]
	AdhocCwd        *ui.Signal[string]
	AdhocAssertText *ui.Signal[string]
	AdhocStepsText  *ui.Signal[string]
	RunningVerify   *ui.Signal[bool]
}

func newMobileUIState() *MobileUIState {
	return &MobileUIState{
		Devices:         Sig([]model.MobileDevice{}),
		PlatformFilter:  Sig("all"),
		Loading:         Sig(false),
		Runs:            Sig([]model.MobileRun{}),
		AllRecentRuns:   Sig([]model.MobileRun{}),
		SelRunIdx:       Sig(0),
		ShotPath:        Sig(""),
		ShotBitmap:      Sig[*ui.Bitmap](nil),
		ShotCaption:     Sig(""),
		AdhocCwd:        Sig(""),
		AdhocAssertText: Sig(""),
		AdhocStepsText:  Sig(""),
		RunningVerify:   Sig(false),
	}
}

func (s *Store) RefreshMobileDevices() {
	pf := s.Mobile.PlatformFilter.Get()
	p := map[string]any{}
	if pf != "" && pf != "all" {
		p["platform"] = pf
	}
	go func() {
		var res struct {
			Devices []model.MobileDevice `json:"devices"`
		}
		if err := s.getCaller().Call("mobile.devices", p, &res); err != nil {
			s.setNotice("获取模拟器列表失败: "+err.Error(), "bad")
			return
		}
		s.onUI(func() { s.Mobile.Devices.Set(res.Devices) })
	}()
}

func (s *Store) SetMobilePlatformFilter(pf string) {
	s.Mobile.PlatformFilter.Set(pf)
	s.RefreshMobileDevices()
}

func (s *Store) BootMobile(key string) {
	go func() {
		if err := s.getCaller().Call("mobile.boot", map[string]any{"deviceKey": key}, nil); err != nil {
			s.setNotice("无头启动模拟器失败: "+err.Error(), "bad")
			return
		}
		s.setNotice("模拟器已启动（无头模式，不弹 Simulator 窗口）", "ok")
		s.RefreshMobileDevices()
	}()
}

func (s *Store) ShutdownMobile(key string) {
	go func() {
		if err := s.getCaller().Call("mobile.shutdown", map[string]any{"deviceKey": key}, nil); err != nil {
			s.setNotice("关闭模拟器失败: "+err.Error(), "bad")
			return
		}
		s.setNotice("模拟器已关闭", "ok")
		s.RefreshMobileDevices()
	}()
}

func (s *Store) LoadMobileRunsFor(taskID string) {
	if taskID == "" {
		return
	}
	go func() {
		var res struct {
			Runs []model.MobileRun `json:"runs"`
		}
		if err := s.getCaller().Call("mobile.runs", map[string]any{"taskId": taskID, "limit": 20}, &res); err != nil {
			return
		}
		s.onUI(func() {
			s.Mobile.Runs.Set(res.Runs)
			if len(res.Runs) > 0 {
				s.pickFirstScreenshot(res.Runs)
			}
		})
	}()
}

func (s *Store) LoadRecentMobileRuns() {
	go func() {
		var res struct {
			Runs []model.MobileRun `json:"runs"`
		}
		if err := s.getCaller().Call("mobile.runs", map[string]any{"limit": 30}, &res); err != nil {
			return
		}
		s.onUI(func() { s.Mobile.AllRecentRuns.Set(res.Runs) })
	}()
}

func (s *Store) pickFirstScreenshot(runs []model.MobileRun) {
	for _, r := range runs {
		if len(r.Screenshots) > 0 {
			s.SelectMobileShot(r.Screenshots[0])
			return
		}
	}
}

func (s *Store) SelectMobileRun(idx int) {
	runs := s.Mobile.Runs.Get()
	if idx < 0 || idx >= len(runs) {
		return
	}
	s.Mobile.SelRunIdx.Set(idx)
	if len(runs[idx].Screenshots) > 0 {
		s.SelectMobileShot(runs[idx].Screenshots[0])
	} else {
		s.Mobile.ShotPath.Set("")
		s.Mobile.ShotBitmap.Set(nil)
	}
}

func (s *Store) SelectMobileShot(path string) {
	if path == "" {
		return
	}
	s.Mobile.ShotPath.Set(path)
	s.Mobile.ShotCaption.Set(path)
	go func() {
		var res struct {
			Base64 string `json:"base64"`
			Bytes  int64  `json:"bytes"`
		}
		if err := s.callWithTimeout("mobile.artifact", map[string]any{"path": path}, &res, 15*time.Second); err != nil {
			s.setNotice("加载截图失败: "+err.Error(), "bad")
			return
		}
		pngBytes, err := base64.StdEncoding.DecodeString(res.Base64)
		if err != nil {
			s.setNotice("截图 base64 解码失败", "bad")
			return
		}
		s.onUI(func() {
			bm, err := ui.DecodeBitmapScaled(pngBytes, 1800)
			if err != nil {
				s.setNotice("截图位图解码失败: "+err.Error(), "bad")
				return
			}
			s.Mobile.ShotBitmap.Set(bm)
		})
	}()
}

func buildMobileStepsFromText(assertText, stepsText string) []map[string]any {
	steps := []map[string]any{}
	for _, line := range strings.Split(stepsText, "\n") {
		line = strings.TrimSpace(line)
		if line == "" || strings.HasPrefix(line, "#") {
			continue
		}
		// Support either JSON object per line or friendly `action:参数` DSL
		if strings.HasPrefix(line, "{") {
			var m map[string]any
			if jsonUnmarshal([]byte(line), &m) == nil {
				steps = append(steps, m)
				continue
			}
		}
		parts := strings.SplitN(line, ":", 2)
		if len(parts) != 2 {
			continue
		}
		verb := strings.TrimSpace(parts[0])
		arg := strings.TrimSpace(parts[1])
		switch verb {
		case "assert_text", "断言", "断言文本":
			steps = append(steps, map[string]any{"action": "assert_text", "text": arg, "timeoutMs": 8000})
		case "assert_not_text":
			steps = append(steps, map[string]any{"action": "assert_not_text", "text": arg})
		case "tap_text", "点击", "点按":
			steps = append(steps, map[string]any{"action": "tap_text", "text": arg})
		case "type_text", "输入":
			steps = append(steps, map[string]any{"action": "type_text", "text": arg})
		case "screenshot", "截图":
			steps = append(steps, map[string]any{"action": "screenshot", "label": arg})
		case "wait", "等待":
			steps = append(steps, map[string]any{"action": "wait", "ms": 1000})
		case "launch", "启动":
			steps = append(steps, map[string]any{"action": "wait", "ms": 1200})
		}
	}
	if strings.TrimSpace(assertText) != "" {
		steps = append(steps,
			map[string]any{"action": "assert_text", "text": strings.TrimSpace(assertText), "timeoutMs": 10000},
			map[string]any{"action": "screenshot", "label": "verified_screen"},
		)
	}
	if len(steps) == 0 {
		steps = append(steps, map[string]any{"action": "screenshot", "label": "screen"})
	}
	return steps
}

func (s *Store) RunAdhocMobileVerify() {
	cwd := strings.TrimSpace(s.Mobile.AdhocCwd.Get())
	if cwd == "" {
		cwd = strings.TrimSpace(s.LaunchCwd.Get())
	}
	if cwd == "" {
		s.setNotice("请先填写移动工程目录（cwd）", "warn")
		return
	}
	pf := s.Mobile.PlatformFilter.Get()
	plat := "ios"
	if pf == "android" {
		plat = "android"
	}
	p := map[string]any{
		"background": true, "cwd": cwd,
		"spec": map[string]any{
			"platform": plat, "skipBuild": false,
			"steps": buildMobileStepsFromText(s.Mobile.AdhocAssertText.Get(), s.Mobile.AdhocStepsText.Get()),
		},
	}
	s.Mobile.RunningVerify.Set(true)
	go func() {
		defer s.onUI(func() { s.Mobile.RunningVerify.Set(false) })
		if err := s.callWithTimeout("mobile.verify", p, nil, 30*time.Second); err != nil {
			s.setNotice("启动移动验证失败: "+err.Error(), "bad")
			return
		}
		s.setNotice("移动验证已在后台开始：自动申请设备、构建装机并执行 UI 步骤（可在下方运行记录刷新查看证据）", "ok")
		s.refreshSoonAfterMobile()
	}()
}

func (s *Store) refreshSoonAfterMobile() {
	for _, sec := range []int{4, 10, 20} {
		t := time.Duration(sec) * time.Second
		go func(d time.Duration) {
			time.Sleep(d)
			s.LoadRecentMobileRuns()
			s.onUI(func() {
				if tid := s.SelectedID.Get(); tid != "" {
					s.LoadMobileRunsFor(tid)
				}
			})
		}(t)
	}
}

func (s *Store) SelectMobileRunFrom(runs []model.MobileRun, idx int) {
	if idx < 0 || idx >= len(runs) {
		return
	}
	s.Mobile.SelRunIdx.Set(idx)
	if len(runs[idx].Screenshots) > 0 {
		s.SelectMobileShot(runs[idx].Screenshots[0])
	} else {
		s.Mobile.ShotPath.Set("")
		s.Mobile.ShotBitmap.Set(nil)
	}
}

func (s *Store) RunMobileForCurrentTask(tid string) {
	t := s.Ledger.Get().Task
	if t.ID != tid || t.ID == "" {
		return
	}
	cwd := t.EffectiveCWD
	p := map[string]any{
		"taskId": tid, "background": true,
		"spec": map[string]any{
			"platform": "ios", "skipBuild": false,
			"steps": []map[string]any{{"action": "screenshot", "label": "launched_screen"}},
		},
	}
	_ = cwd
	go func() {
		if err := s.callWithTimeout("mobile.verify", p, nil, 30*time.Second); err != nil {
			s.setNotice("启动移动验证失败: "+err.Error(), "bad")
			return
		}
		s.setNotice("已在后台启动移动构建、安装、启动与截图流程", "ok")
		s.refreshSoonAfterMobile()
	}()
}

func (s *Store) SelectRecentMobileRunFrom(runs []model.MobileRun, idx int) {
	s.SelectMobileRunFrom(runs, idx)
}
