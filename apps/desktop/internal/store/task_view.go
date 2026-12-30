package store

import (
	"encoding/json"
	"strings"
	"time"

	"github.com/egoist/mygo/ui"
	"wb/desktop/internal/model"
)

// TaskViewUI holds signals for the task-first master-detail workspace.
type TaskViewUI struct {
	TaskSearch     *ui.Signal[string]
	TaskFilter     *ui.Signal[string] // all | gates | active
	Timeline       *ui.Signal[[]model.TimelineItem]
	ChangesSource  *ui.Signal[string] // local | mr
	ComposerOpen   *ui.Signal[bool]
	DraftMROpen    *ui.Signal[bool]
	ShotZoomOpen   *ui.Signal[bool]
	CtxSubTab      *ui.Signal[string] // hypotheses | dag | capsule
	PoolSubTab     *ui.Signal[string] // pool | devices
	CapsuleDriver  *ui.Signal[string]
	CapsuleMD      *ui.Signal[string]
	CapsuleMeta    *ui.Signal[string]
	CapsuleLoading *ui.Signal[bool]
	SidebarOpen    *ui.Signal[bool]
}

func newTaskViewUI() *TaskViewUI {
	return &TaskViewUI{
		TaskSearch:     Sig(""),
		TaskFilter:     Sig("all"),
		Timeline:       Sig([]model.TimelineItem{}),
		ChangesSource:  Sig("local"),
		ComposerOpen:   Sig(false),
		DraftMROpen:    Sig(false),
		ShotZoomOpen:   Sig(false),
		CtxSubTab:      Sig("hypotheses"),
		PoolSubTab:     Sig("pool"),
		CapsuleDriver:  Sig("omp-rpc"),
		CapsuleMD:      Sig(""),
		CapsuleMeta:    Sig(""),
		CapsuleLoading: Sig(false),
		SidebarOpen:    Sig(true),
	}
}

func (s *Store) OpenComposer() {
	s.LaunchBusy.Set(false)
	s.TV.ComposerOpen.Set(true)
}

func (s *Store) CloseComposer() {
	s.TV.ComposerOpen.Set(false)
}

func (s *Store) SetDetailTab(tab string) {
	s.DetailTab.Set(tab)
	tid := s.SelectedID.Get()
	if tid == "" {
		return
	}
	switch tab {
	case "changes":
		s.LoadDiffFor(tid)
	case "verify":
		s.LoadMobileRunsFor(tid)
		s.RefreshMobileDevices()
	case "session":
		s.RefreshLedger()
		s.LoadTaskTimeline(tid)
	}
}

func (s *Store) LoadTaskTimeline(tid string) {
	if tid == "" {
		return
	}
	go func() {
		var res struct {
			Events []map[string]any `json:"events"`
		}
		err := s.callWithTimeout("context.events", map[string]any{"taskId": tid, "limit": 160, "tail": true}, &res, 10*time.Second)
		if err != nil {
			return
		}
		items := make([]model.TimelineItem, 0, len(res.Events))
		fallbackSeq := int64(0)
		toolPos := map[string]int{}
		for _, ev := range res.Events {
			kind, _ := ev["type"].(string)
			ts, _ := ev["ts"].(float64)
			seqF, _ := ev["seq"].(float64)
			seq := int64(seqF)
			fallbackSeq--
			if seq == 0 {
				seq = fallbackSeq
			}
			push := func(it model.TimelineItem) {
				it.Seq = seq
				items = append(items, it)
			}
			pl, _ := ev["payload"].(map[string]any)
			str := func(k string) string { s, _ := pl[k].(string); return s }

			switch kind {
			case "prompt_submitted":
				t := str("text")
				if t == "" {
					continue
				}
				push(model.TimelineItem{Kind: "user", Title: "你发送的指令", Text: t, Tone: "accent", Icon: "message", Ts: int64(ts)})
			case "prompt_sent":
				if steered, _ := pl["steered"].(bool); steered {
					t := firstNonEmpty(str("preview"), str("text"))
					if t != "" {
						push(model.TimelineItem{Kind: "user", Title: "插话已送达", Text: t, Tone: "accent", Icon: "send", Ts: int64(ts)})
					}
				}
			case "prompt_queued":
				t := firstNonEmpty(str("preview"), str("text"))
				if t != "" {
					push(model.TimelineItem{Kind: "user", Title: "指令已排队（" + str("mode") + "）", Text: t, Tone: "muted", Icon: "clock", Ts: int64(ts)})
				}
			case "agent_message":
				t := str("text")
				if strings.TrimSpace(t) == "" {
					continue
				}
				push(model.TimelineItem{Kind: "agent", Title: "Agent", Text: t, Tone: "", Icon: "sparkles", Ts: int64(ts)})
			case "tool_started":
				tn := str("toolName")
				if tn == "" {
					tn = "工具"
				}
				if id := str("id"); id != "" {
					toolPos[id] = len(items)
				}
				push(model.TimelineItem{Kind: "tool", Title: tn, Text: summarizeArgs(pl["args"], 180), State: "running", Tone: "muted", Icon: "terminal", Ts: int64(ts)})
			case "tool_finished":
				isErr, _ := pl["isError"].(bool)
				id := str("id")
				if idx, ok := toolPos[id]; ok && id != "" {
					if isErr {
						items[idx].State = "failed"
						items[idx].Text = valueText(pl["preview"], 220)
					} else {
						items[idx].State = "done"
					}
					delete(toolPos, id)
				} else if isErr {
					push(model.TimelineItem{Kind: "tool_err", Title: str("toolName") + " 报错", Text: valueText(pl["preview"], 200), State: "failed", Tone: "bad", Icon: "alert", Ts: int64(ts)})
				}
			case "verification_completed":
				ver, _ := pl["verification"].(map[string]any)
				summary, _ := ver["summary"].(string)
				vstatus, _ := pl["status"].(string)
				if vstatus == "" {
					vstatus, _ = ver["status"].(string)
				}
				tone, ic, title := "ok", "check-circle", "独立验收通过"
				if vstatus != "passed" {
					tone, ic, title = "bad", "alert", "独立验收未通过"
				}
				push(model.TimelineItem{Kind: "verify", Title: title, Text: summary, Tone: tone, Icon: ic, Ts: int64(ts)})
			case "workspace_failed":
				push(model.TimelineItem{Kind: "error", Title: "工作区准备失败", Text: str("error"), Tone: "bad", Icon: "alert", Ts: int64(ts)})
			case "mobile_verify_started":
				push(model.TimelineItem{Kind: "verify", Title: "开始移动端验证", Text: strings.ToUpper(str("platform")) + " 构建安装与 UI 步骤", Tone: "accent", Icon: "phone", Ts: int64(ts)})
			case "mobile_verify_completed":
				passed, _ := pl["passed"].(bool)
				tone := "bad"
				if passed {
					tone = "ok"
				}
				push(model.TimelineItem{Kind: "verify", Title: "移动端验证结果", Text: str("summary"), Tone: tone, Icon: "phone", Ts: int64(ts)})
			case "task_done":
				push(model.TimelineItem{Kind: "done", Title: "任务通过独立验收", Text: str("summary"), Tone: "ok", Icon: "check-circle", Ts: int64(ts)})
			case "gate_opened":
				title := "需要人工审批"
				if gm, ok := pl["gate"].(map[string]any); ok {
					if gt, ok := gm["title"].(string); ok && gt != "" {
						title = "待审批：" + gt
					}
				}
				push(model.TimelineItem{Kind: "gate", Title: title, Text: "审批横幅已置顶，可直接在上方裁决", Tone: "warn", Icon: "alert", Ts: int64(ts)})
			case "gate_resolved":
				push(model.TimelineItem{Kind: "gate", Title: "门禁已裁决", Text: "选择：" + str("choice"), Tone: "ok", Icon: "check-circle", Ts: int64(ts)})
			}
		}
		if len(items) > 120 {
			items = items[len(items)-120:]
		}
		s.onUI(func() {
			if s.SelectedID.Get() == tid {
				s.TV.Timeline.Set(items)
			}
		})
	}()
}

func compactJSON(v any, n int) string {
	if v == nil {
		return ""
	}
	b, err := json.Marshal(v)
	if err != nil {
		return ""
	}
	r := []rune(string(b))
	if len(r) > n {
		return string(r[:n]) + "…"
	}
	return string(r)
}

func valueText(v any, n int) string {
	if s, ok := v.(string); ok {
		r := []rune(strings.TrimSpace(s))
		if len(r) > n {
			return string(r[:n]) + "…"
		}
		return string(r)
	}
	return compactJSON(v, n)
}

func summarizeArgs(v any, n int) string {
	if m, ok := v.(map[string]any); ok {
		for _, k := range []string{"command", "path", "file_path", "filePath", "pattern", "query", "url"} {
			if s, ok := m[k].(string); ok && s != "" {
				return valueText(s, n)
			}
		}
	}
	return valueText(v, n)
}

func firstNonEmpty(vals ...string) string {
	for _, v := range vals {
		if strings.TrimSpace(v) != "" {
			return v
		}
	}
	return ""
}

func (s *Store) PreviewCapsule() {
	tid := s.SelectedID.Get()
	if tid == "" {
		return
	}
	driver := s.TV.CapsuleDriver.Get()
	if driver == "" {
		driver = "omp-rpc"
	}
	s.TV.CapsuleLoading.Set(true)
	go func() {
		defer s.onUI(func() { s.TV.CapsuleLoading.Set(false) })
		var res struct {
			SummaryMarkdown string `json:"summaryMarkdown"`
			EstimatedTokens int64  `json:"estimatedTokens"`
			OmittedCount    int64  `json:"omittedCount"`
		}
		if err := s.callWithTimeout("context.preview", map[string]any{"taskId": tid, "targetDriverKind": driver}, &res, 15*time.Second); err != nil {
			s.setNotice("胶囊预览失败: "+err.Error(), "bad")
			return
		}
		s.onUI(func() {
			s.TV.CapsuleMD.Set(res.SummaryMarkdown)
			s.TV.CapsuleMeta.Set("估算 " + itoaStr(int(res.EstimatedTokens)) + " tokens · 省略 " + itoaStr(int(res.OmittedCount)) + " 条早期历史")
		})
	}()
}
