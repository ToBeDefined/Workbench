package theme

import (
	"strings"

	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
	"github.com/egoist/mygo/ui/markdown"
)

var (
	Bg         = s.Hex("#10141B")
	BgSide     = s.Hex("#0B0F16")
	BgTop      = s.Hex("#131924")
	Card       = s.Hex("#161C26")
	CardAlt    = s.Hex("#1D2531")
	CodeWell   = s.Hex("#121722")
	HoverBg    = s.Hex("#1B232F")
	Border     = s.Hex("#283241")
	BorderSoft = s.Hex("#202834")

	Text     = s.Hex("#EBF0F7")
	TextSub  = s.Hex("#98A5B8")
	TextMute = s.Hex("#68758B")

	Accent      = s.Hex("#4FD1B5")
	AccentHover = s.Hex("#66DEC4")
	AccentFg    = s.Hex("#5CE0C5")
	AccentBg    = s.Hex("#162E29")
	OnAccent    = s.Hex("#081E17")

	Ok       = s.Hex("#4CC38A")
	OkBg     = s.Hex("#152A21")
	Warn     = s.Hex("#E2AE52")
	WarnBg   = s.Hex("#2E2413")
	Bad      = s.Hex("#E56B70")
	BadBg    = s.Hex("#311B1F")
	Violet   = s.Hex("#A28EFF")
	VioletBg = s.Hex("#242038")

	MonoFont = "Menlo"
)

var EditorTheme = buildEditorTheme()
var MarkdownTheme = buildMarkdownTheme()

var (
	RootStyle = s.Of(s.Background(Bg), s.TextColor(Text), s.FontSize(13), s.Width(s.Fill), s.Height(s.Fill))
	CardBox   = s.Of(s.Background(Card), s.BorderWidth(1), s.BorderColor(Border), s.Radius(8), s.Padding(16), s.Gap(10))
	PanelBox  = s.Of(s.Background(Card), s.BorderWidth(1), s.BorderColor(Border), s.Radius(8))
	InputBox  = s.Of(s.Background(Bg), s.BorderWidth(1), s.BorderColor(Border), s.Radius(6), s.TextColor(Text), s.PlaceholderColor(TextMute), s.Padding(8), s.Hover(s.BorderColor(s.Hex("#354256"))), s.Focused(s.BorderColor(Accent)))
)

func buildEditorTheme() *editor.Theme {
	ct := editor.DefaultTheme(ui.DarkTheme())
	ct.Background = CodeWell
	ct.Text = Text
	ct.LineNumber = TextMute
	ct.ActiveLineNumber = TextSub
	ct.ActiveLine = s.RGBA(255, 255, 255, 0.03)
	ct.Selection = s.Hex("#243B4A")
	ct.Added = Ok
	ct.Deleted = Bad
	ct.Modified = AccentFg
	ct.IndentGuide = BorderSoft
	ct.GutterBorder = BorderSoft
	return ct
}

func buildMarkdownTheme() *markdown.Theme {
	mt := markdown.DefaultTheme(ui.DarkTheme())
	mt.CodeBlockBackground = CodeWell
	mt.CodeBackground = CodeWell
	return mt
}

func ToneColors(tone string) (fg, bg s.Color) {
	switch strings.ToLower(tone) {
	case "ok", "passed", "done", "supported", "ready", "open_ok":
		return Ok, OkBg
	case "warn", "medium", "high", "verifying", "repairing", "queued", "waiting_gate", "proposed", "queued_lease", "budget_exhausted", "open", "working":
		return Warn, WarnBg
	case "bad", "failed", "rejected", "critical", "stagnated", "error", "blocked", "abandoned":
		return Bad, BadBg
	case "accent", "running", "active", "implementing":
		return AccentFg, AccentBg
	case "violet", "agent", "workflow":
		return Violet, VioletBg
	default:
		return TextSub, CardAlt
	}
}

func StatusTone(status string) string {
	switch status {
	case "done", "passed", "supported", "resolved", "merged":
		return "ok"
	case "failed", "stagnated", "rejected", "critical", "high", "abandoned":
		return "bad"
	case "running", "implementing":
		return "accent"
	case "verifying", "repairing":
		return "warn"
	case "waiting_gate", "open", "queued", "budget_exhausted", "device_busy", "leased":
		return "warn"
	default:
		return "muted"
	}
}

func StatusCN(status string) string {
	switch status {
	case "ready":
		return "就绪"
	case "running":
		return "运行中"
	case "repairing":
		return "自修复中"
	case "verifying":
		return "验收中"
	case "waiting_gate":
		return "待审批"
	case "queued_lease":
		return "排队等锁"
	case "stagnated":
		return "停滞"
	case "budget_exhausted":
		return "预算耗尽"
	case "done":
		return "已完成"
	case "failed":
		return "失败"
	case "cancelled":
		return "已取消"
	case "passed":
		return "通过"
	case "open":
		return "待处理"
	case "resolved":
		return "已处理"
	case "proposed":
		return "提议中"
	case "supported":
		return "已证实"
	case "rejected":
		return "已证伪"
	case "pending":
		return "待执行"
	case "skipped":
		return "已跳过"
	case "modified":
		return "已修改"
	case "added":
		return "新增"
	case "deleted":
		return "已删除"
	case "idle":
		return "空闲"
	case "leased":
		return "占用中"
	case "free":
		return "可租用"
	case "quarantined":
		return "隔离中"
	case "booted":
		return "已启动"
	case "shutdown":
		return "未启动"
	case "opened":
		return "开启中"
	case "merged":
		return "已合并"
	case "closed":
		return "已关闭"
	default:
		return status
	}
}

func TextLabel(txt string, size float32, color s.Color) ui.Element {
	return ui.Text(txt).Style(s.TextColor(color), s.FontSize(size))
}

func MonoText(txt string, size float32, color s.Color) ui.Element {
	return ui.Text(txt).Style(s.Font(MonoFont), s.TextColor(color), s.FontSize(size))
}

func Title(txt string) ui.Element {
	return ui.Text(txt).Style(s.TextColor(Text), s.FontSize(21), s.FontWeight(650))
}

func SectionTitle(txt string) ui.Element {
	return ui.Text(txt).Style(s.TextColor(Text), s.FontSize(14), s.FontWeight(600))
}

func Muted(txt string) ui.Element {
	return ui.Text(txt).Style(s.TextColor(TextSub), s.FontSize(12))
}

func Dim(txt string) ui.Element {
	return ui.Text(txt).Style(s.TextColor(TextMute), s.FontSize(11))
}

func Badge(label, tone string) ui.Element {
	fg, bg := ToneColors(tone)
	return ui.Row().Style(s.Background(bg), s.Radius(4), s.PaddingX(7), s.PaddingY(2), s.Align(s.Center), s.AlignSelf(s.Start)).Children(func() {
		ui.Text(label).Style(s.TextColor(fg), s.FontSize(11), s.FontWeight(600))
	})
}

func StatusBadge(status string) ui.Element {
	fg, bg := ToneColors(StatusTone(status))
	return ui.Row().Style(s.Background(bg), s.Radius(4), s.PaddingX(7), s.PaddingY(2), s.Align(s.Center), s.Gap(5), s.AlignSelf(s.Start)).Children(func() {
		ui.Column().Style(s.Width(6), s.Height(6), s.Radius(3), s.Background(fg)).Children(func() {})
		ui.Text(StatusCN(status)).Style(s.TextColor(fg), s.FontSize(11), s.FontWeight(600))
	})
}

func CodeChip(txt string) ui.Element {
	return ui.Row().Style(s.Background(Bg), s.BorderWidth(1), s.BorderColor(BorderSoft), s.Radius(4), s.PaddingX(6), s.PaddingY(2), s.Align(s.Center), s.AlignSelf(s.Start)).Children(func() {
		ui.Text(txt).Style(s.Font(MonoFont), s.TextColor(TextSub), s.FontSize(11))
	})
}

func Btn(label string, primary bool, onClick func()) ui.Element {
	if primary {
		return ui.Button(label).OnClick(onClick).Style(
			s.Background(Accent), s.TextColor(OnAccent), s.Radius(6),
			s.PaddingX(14), s.PaddingY(7), s.BorderWidth(0), s.FontSize(12), s.FontWeight(600),
			s.Hover(s.Background(AccentHover)), s.AlignSelf(s.Start),
		)
	}
	return ui.Button(label).OnClick(onClick).Style(
		s.Background(CardAlt), s.TextColor(Text), s.Radius(6),
		s.PaddingX(12), s.PaddingY(6), s.BorderWidth(1), s.BorderColor(Border), s.FontSize(12),
		s.Hover(s.Background(HoverBg), s.BorderColor(s.Hex("#384559"))), s.AlignSelf(s.Start),
	)
}

func BtnSmall(label string, primary bool, onClick func()) ui.Element {
	if primary {
		return ui.Button(label).OnClick(onClick).Style(
			s.Background(Accent), s.TextColor(OnAccent), s.Radius(5),
			s.PaddingX(10), s.PaddingY(4), s.BorderWidth(0), s.FontSize(11), s.FontWeight(600),
			s.Hover(s.Background(AccentHover)), s.AlignSelf(s.Start),
		)
	}
	return ui.Button(label).OnClick(onClick).Style(
		s.Background(Card), s.TextColor(TextSub), s.Radius(5),
		s.PaddingX(9), s.PaddingY(4), s.BorderWidth(1), s.BorderColor(Border), s.FontSize(11),
		s.Hover(s.Background(HoverBg), s.TextColor(Text)), s.AlignSelf(s.Start),
	)
}

func DangerBtn(label string, onClick func()) ui.Element {
	return ui.Button(label).OnClick(onClick).Style(
		s.Background(BadBg), s.TextColor(Bad), s.Radius(6),
		s.PaddingX(11), s.PaddingY(6), s.BorderWidth(1), s.BorderColor(s.Hex("#542A31")), s.FontSize(12),
		s.Hover(s.Background(s.Hex("#3E2228"))), s.AlignSelf(s.Start),
	)
}

func Pill(label string, active bool, onClick func()) ui.Element {
	bg := Bg
	fg := TextSub
	bd := Border
	if active {
		bg = AccentBg
		fg = AccentFg
		bd = s.Hex("#2E5E53")
	}
	return ui.Button(label).OnClick(onClick).Style(
		s.Background(bg), s.TextColor(fg), s.BorderColor(bd), s.BorderWidth(1),
		s.Radius(6), s.PaddingX(10), s.PaddingY(5), s.FontSize(12), s.AlignSelf(s.Start),
		s.Hover(s.BorderColor(s.Hex("#3D5E58"))),
	)
}

func NavItem(label string, active bool, onClick func()) ui.Element {
	return NavRow(label, active, onClick)
}

func NavRow(label string, active bool, onClick func()) ui.Element {
	if active {
		return ui.Button(label).OnClick(onClick).Style(
			s.Width(s.Fill), s.Background(AccentBg), s.TextColor(Text), s.Radius(0),
			s.BorderWidth(0, 0, 0, 3), s.BorderColor(Accent),
			s.PaddingX(15), s.PaddingY(8), s.FontSize(12), s.FontWeight(600), s.Justify(s.Start), s.Align(s.Center),
		)
	}
	return ui.Button(label).OnClick(onClick).Style(
		s.Width(s.Fill), s.Background(BgSide), s.TextColor(TextSub), s.Radius(0),
		s.BorderWidth(0, 0, 0, 3), s.BorderColor(BgSide),
		s.PaddingX(15), s.PaddingY(8), s.FontSize(12), s.Justify(s.Start), s.Align(s.Center),
		s.Hover(s.Background(s.Hex("#111821")), s.TextColor(Text)),
	)
}

func GroupLabel(txt string) ui.Element {
	return ui.Text(txt).Style(s.TextColor(TextMute), s.FontSize(11), s.PaddingX(14), s.PaddingY(4), s.AlignSelf(s.Start))
}

func Panel(build func()) ui.Element {
	return ui.Column().Style(CardBox, s.Width(s.Fill)).Children(build)
}

func Divider() ui.Element {
	return ui.Column().Style(s.Width(s.Fill), s.Height(1), s.Background(BorderSoft)).Children(func() {})
}

func ListRow(selected bool, onClick func(), build func()) ui.Element {
	bg := s.RGBA(0, 0, 0, 0)
	if selected {
		bg = s.Hex("#1A2A29")
	}
	col := ui.Column().Style(s.Width(s.Fill), s.Background(bg), s.BorderWidth(0, 0, 1, 0), s.BorderColor(BorderSoft), s.Hover(s.Background(HoverBg))).Children(build)
	return col.OnClick(onClick)
}

func KV(label, val string) ui.Element {
	return ui.Row().Style(s.Gap(10), s.Align(s.Start), s.Width(s.Fill)).Children(func() {
		ui.Column().Style(s.Width(84)).Children(func() { Muted(label) })
		ui.Column().Style(s.Grow(1)).Children(func() { TextLabel(val, 12, Text) })
	})
}

func KVMono(label, val string) ui.Element {
	return ui.Row().Style(s.Gap(10), s.Align(s.Start), s.Width(s.Fill)).Children(func() {
		ui.Column().Style(s.Width(84)).Children(func() { Muted(label) })
		ui.Column().Style(s.Grow(1)).Children(func() { MonoText(val, 11, TextSub) })
	})
}

func KpiTile(label string, val int, caption string, tone string) ui.Element {
	fg := Text
	if tone != "" {
		fg, _ = ToneColors(tone)
	}
	return ui.Column().Style(s.Background(Card), s.BorderWidth(1), s.BorderColor(Border), s.Radius(8), s.Padding(14), s.Gap(4), s.Grow(1)).Children(func() {
		ui.Text(label).Style(s.TextColor(TextSub), s.FontSize(12))
		ui.Text(intStr(val)).Style(s.TextColor(fg), s.FontSize(26), s.FontWeight(650))
		ui.Text(caption).Style(s.TextColor(TextMute), s.FontSize(11))
	})
}

func intStr(n int) string {
	if n == 0 {
		return "0"
	}
	neg := n < 0
	if neg {
		n = -n
	}
	var b [20]byte
	i := len(b)
	for n > 0 {
		i--
		b[i] = byte('0' + n%10)
		n /= 10
	}
	if neg {
		i--
		b[i] = '-'
	}
	return string(b[i:])
}

func EmptyState(title, body, actionLabel string, action func()) ui.Element {
	return ui.Column().Style(CardBox, s.Padding(28), s.Gap(10), s.Align(s.Start)).Children(func() {
		ui.Text(title).Style(s.TextColor(Text), s.FontSize(15), s.FontWeight(600))
		ui.Text(body).Style(s.TextColor(TextSub), s.FontSize(12))
		if actionLabel != "" && action != nil {
			ui.Column().Style(s.PaddingY(6)).Children(func() {
				Btn(actionLabel, true, action)
			})
		}
	})
}

// StageBar renders the real 4-stage Super-agent delivery sequence.
func StageBar(status string, attempt int64) ui.Element {
	stages := [4]string{"理解与设计", "代码实现", "独立验证", "交付完成"}
	kinds := stageKinds(status, attempt)
	return ui.Column().Style(s.Background(Card), s.BorderWidth(1), s.BorderColor(Border), s.Radius(8), s.PaddingX(18), s.PaddingY(12), s.Width(s.Fill)).Children(func() {
		ui.Row().Style(s.Width(s.Fill), s.Align(s.Center)).Children(func() {
			for i := 0; i < 4; i++ {
				idx := i
				fg, _ := ToneColors(kinds[idx])
				dotBg := CardAlt
				dotFg := TextMute
				if kinds[idx] == "ok" {
					dotBg = Ok
					dotFg = s.Hex("#081E17")
				} else if kinds[idx] == "accent" || kinds[idx] == "warn" {
					dotBg = Accent
					dotFg = OnAccent
				} else if kinds[idx] == "bad" {
					dotBg = Bad
					dotFg = s.Hex("#FFFFFF")
				}
				ui.Row().Style(s.Align(s.Center), s.Gap(8)).Children(func() {
					ui.Column().Style(s.Width(24), s.Height(24), s.Radius(12), s.Background(dotBg), s.Align(s.Center), s.Justify(s.Center)).Children(func() {
						ui.Text(stepSymbol(kinds[idx])).Style(s.TextColor(dotFg), s.FontSize(12), s.FontWeight(700))
					})
					ui.Text(stages[idx]).Style(s.TextColor(fg), s.FontSize(12), s.FontWeight(600))
				})
				if i < 3 {
					lineCol := Border
					if kinds[idx] == "ok" {
						lineCol = s.Hex("#2B6B54")
					}
					ui.Column().Style(s.Grow(1), s.Height(1), s.Background(lineCol), s.MarginX(12)).Children(func() {})
				}
			}
		})
	})
}

func stepSymbol(k string) string {
	switch k {
	case "ok":
		return "✓"
	case "bad":
		return "!"
	case "accent", "warn":
		return "●"
	default:
		return "·"
	}
}

func stageKinds(status string, attempt int64) [4]string {
	switch status {
	case "done":
		return [4]string{"ok", "ok", "ok", "ok"}
	case "verifying":
		return [4]string{"ok", "ok", "accent", "pending"}
	case "repairing":
		return [4]string{"ok", "warn", "pending", "pending"}
	case "waiting_gate":
		return [4]string{"ok", "warn", "pending", "pending"}
	case "failed":
		return [4]string{"ok", "bad", "pending", "pending"}
	case "stagnated", "budget_exhausted":
		return [4]string{"ok", "bad", "pending", "pending"}
	case "cancelled":
		return [4]string{"ok", "muted", "muted", "muted"}
	default:
		if attempt > 1 {
			return [4]string{"ok", "accent", "pending", "pending"}
		}
		return [4]string{"ok", "accent", "pending", "pending"}
	}
}
