package theme

import (
	"strings"
	"time"

	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
	"github.com/egoist/mygo/ui/markdown"
)

var (
	Bg         = s.Hex("#0E131A")
	BgSide     = s.Hex("#0B0F15")
	BgTop      = s.Hex("#111822")
	Card       = s.Hex("#141B24")
	CardAlt    = s.Hex("#1B2430")
	CodeWell   = s.Hex("#0F151D")
	HoverBg    = s.Hex("#17202B")
	Border     = s.Hex("#202A37")
	BorderSoft = s.Hex("#19212D")

	Text     = s.Hex("#ECEFF5")
	TextSub  = s.Hex("#97A4B8")
	TextMute = s.Hex("#5E6B80")

	Accent      = s.Hex("#3B7EF6")
	AccentHover = s.Hex("#5591FF")
	AccentFg    = s.Hex("#6FA6FF")
	AccentBg    = s.Hex("#182842")
	AccentSoft  = s.RGBA(59, 126, 246, 0.13)

	Ok       = s.Hex("#3BC48D")
	OkBg     = s.Hex("#132A22")
	Warn     = s.Hex("#E6B35A")
	WarnBg   = s.Hex("#2C2313")
	Bad      = s.Hex("#F06C75")
	BadBg    = s.Hex("#2F1A20")
	Violet   = s.Hex("#9D92FF")
	VioletBg = s.Hex("#231F38")

	MonoFont = "Menlo"
)

var EditorTheme = buildEditorTheme()
var MarkdownTheme = buildMarkdownTheme()
var windowTheme = buildWindowTheme()

// EnsureWindowTheme installs our dark palette on the MyGo window context so
// style.Palette tokens (buttons, dialogs, markdown, inputs) never fall back to light.
func EnsureWindowTheme() {
	c := ui.Current()
	curTheme := ui.Untrack(func() *ui.Theme { return c.Theme() })
	if curTheme != windowTheme {
		c.SetTheme(windowTheme)
	}
}

func buildWindowTheme() *ui.Theme {
	t := ui.DarkTheme()
	t.Background = Bg
	t.Surface = Card
	t.SurfaceHover = CardAlt
	t.SurfacePressed = HoverBg
	t.Border = Border
	t.Text = Text
	t.TextMuted = TextSub
	t.Accent = Accent
	t.AccentHover = AccentHover
	t.AccentPressed = s.Hex("#2B6CE0")
	t.AccentText = s.Hex("#FFFFFF")
	t.Danger = Bad
	t.Warning = Warn
	t.Success = Ok
	t.Selection = s.RGBA(59, 126, 246, 0.28)
	t.Focus = s.RGBA(59, 126, 246, 0.4)
	t.FocusRingWidth = 1
	t.FocusRingOffset = 1
	t.Scrollbar = s.RGBA(151, 164, 184, 0.22)
	t.Inverse = s.Hex("#1E2C40")
	t.InverseText = s.Hex("#EEF3FC")
	t.Radius = 6
	t.FontSize = 12.5
	return t
}

var (
	RootStyle = s.Of(s.Background(Bg), s.TextColor(Text), s.FontSize(12.5), s.Width(s.Fill), s.Height(s.Fill))
	CardBox   = s.Of(s.Background(Card), s.BorderWidth(1), s.BorderColor(BorderSoft), s.Radius(10), s.Padding(14), s.Gap(10))
	PanelBox  = s.Of(s.Background(Card), s.BorderWidth(1), s.BorderColor(BorderSoft), s.Radius(10))
	InputBox  = s.Of(s.Background(s.Hex("#0D1219")), s.BorderWidth(1), s.BorderColor(Border), s.Radius(7), s.TextColor(Text), s.FontWeight(400), s.PlaceholderColor(TextMute), s.PaddingX(10), s.PaddingY(7), s.Hover(s.BorderColor(s.Hex("#2C394B"))), s.Focused(s.BorderColor(Accent)))
)

func buildEditorTheme() *editor.Theme {
	ct := editor.DefaultTheme(ui.DarkTheme())
	ct.Background = CodeWell
	ct.Text = s.Hex("#DCE3EE")
	ct.LineNumber = s.Hex("#556378")
	ct.ActiveLineNumber = TextSub
	ct.ActiveLine = s.RGBA(255, 255, 255, 0.03)
	ct.Selection = s.Hex("#203A5E")
	ct.Added = Ok
	ct.Deleted = Bad
	ct.Modified = AccentFg
	ct.IndentGuide = BorderSoft
	ct.GutterBorder = BorderSoft
	return ct
}

func buildMarkdownTheme() *markdown.Theme {
	mt := markdown.DefaultTheme(ui.DarkTheme())
	mt.FontSize = 12.5
	mt.LineHeight = 1.62
	mt.BlockSpacing = 0.7
	mt.ItemSpacing = 0.3
	mt.Text = Text
	mt.Muted = TextSub
	mt.Strong = s.Hex("#FFFFFF")
	mt.Link = AccentFg
	mt.Code = s.Hex("#9CCBFF")
	mt.CodeBackground = s.Hex("#1B2635")
	mt.QuoteBar = Accent
	mt.QuoteText = TextSub
	mt.Rule = Border
	mt.CodeBlockBackground = CodeWell
	mt.CodeBlockBorder = Border
	mt.CodeBlockRadius = 6
	mt.TableBorder = Border
	mt.TableHeader = CardAlt
	mt.CodeColors.Text = Text
	return mt
}

// Modal shows a single clean dark card on a dimmed backdrop with spring enter/exit motion.
func Modal(open *ui.Signal[bool], width float32, build func()) {
	ui.DialogBase(open, func(backdrop, panel ui.Element) {
		backdrop.Style(
			s.Background(s.RGBA(4, 7, 12, 0.68)),
			s.Align(s.Center), s.Justify(s.Center), s.Padding(24),
			s.Enter(s.Opacity(0)), s.Exit(s.Opacity(0)),
			ui.Animate(&ui.Transition{Animation: AnimFade, Opacity: true, ExitDuration: 110 * time.Millisecond}),
		)
		panel.Style(
			s.Width(width), s.MaxWidth(width),
			s.Background(Card), s.BorderWidth(1), s.BorderColor(s.Hex("#2B384A")),
			s.Radius(14), s.Padding(22), s.Gap(14),
			s.Shadow(s.BoxShadow{Y: 24, Blur: 64, Color: s.RGBA(0, 0, 0, 0.55)}),
			s.Enter(s.Opacity(0), s.Scale(0.96), s.Y(14)),
			s.Exit(s.Opacity(0), s.Scale(0.98), s.Y(8)),
			ui.Animate(&ui.Transition{Animation: ui.Snappy, Colors: true, Opacity: true, Pose: true, ExitDuration: 130 * time.Millisecond, ExitEase: ui.EaseIn}),
		)
		build()
	})
}

func ToneColors(tone string) (fg, bg s.Color) {
	switch strings.ToLower(tone) {
	case "ok", "passed", "done", "supported", "ready", "booted":
		return Ok, OkBg
	case "warn", "medium", "high", "verifying", "repairing", "queued", "waiting_gate", "proposed", "queued_lease", "budget_exhausted", "open", "working", "leased":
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
	case "failed", "stagnated", "rejected", "critical", "high", "abandoned", "cancelled":
		return "bad"
	case "running", "implementing":
		return "accent"
	case "verifying", "repairing":
		return "accent"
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
		return "验证中"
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

func StatusIcon(status string) string {
	switch status {
	case "done", "passed", "supported", "resolved":
		return "check-circle"
	case "failed", "rejected":
		return "x"
	case "stagnated", "waiting_gate", "budget_exhausted":
		return "alert"
	case "cancelled":
		return "x"
	case "running", "repairing", "verifying":
		return "zap"
	case "proposed":
		return "clock"
	default:
		return "clock"
	}
}

func TextLabel(txt string, size float32, color s.Color) ui.Element {
	return ui.Text(txt).Style(s.TextColor(color), s.FontSize(size))
}

func MonoText(txt string, size float32, color s.Color) ui.Element {
	return ui.Text(txt).Style(s.Font(MonoFont), s.TextColor(color), s.FontSize(size))
}

func Title(txt string) ui.Element {
	return ui.Text(txt).Style(s.TextColor(Text), s.FontSize(17), s.FontWeight(600))
}

func SectionTitle(txt string) ui.Element {
	return ui.Text(txt).Style(s.TextColor(Text), s.FontSize(12.5), s.FontWeight(600))
}

func Muted(txt string) ui.Element {
	return ui.Text(txt).Style(s.TextColor(TextSub), s.FontSize(12))
}

func Dim(txt string) ui.Element {
	return ui.Text(txt).Style(s.TextColor(TextMute), s.FontSize(11))
}

func Badge(label, tone string) ui.Element {
	fg, bg := ToneColors(tone)
	return ui.Row().Style(s.Background(bg), s.Radius(4), s.PaddingX(6), s.PaddingY(1.5), s.Align(s.Center), s.AlignSelf(s.Start)).Children(func() {
		ui.Text(label).Style(s.TextColor(fg), s.FontSize(10.5), s.FontWeight(600))
	})
}

func StatusBadge(status string) ui.Element {
	fg, bg := ToneColors(StatusTone(status))
	return ui.Row().Style(s.Background(bg), s.Radius(4), s.PaddingX(7), s.PaddingY(2), s.Align(s.Center), s.Gap(4), s.AlignSelf(s.Start)).Children(func() {
		Icon(StatusIcon(status), 11, fg)
		ui.Text(StatusCN(status)).Style(s.TextColor(fg), s.FontSize(11), s.FontWeight(500))
	})
}

func CodeChip(txt string) ui.Element {
	return ui.Row().Style(s.Background(BgSide), s.BorderWidth(1), s.BorderColor(BorderSoft), s.Radius(4), s.PaddingX(6), s.PaddingY(2), s.Align(s.Center), s.AlignSelf(s.Start)).Children(func() {
		ui.Text(txt).Style(s.Font(MonoFont), s.TextColor(TextSub), s.FontSize(10.5))
	})
}

// BtnIcon builds a native accessible button with optional SVG icon + text.
func BtnIcon(iconName, label string, primary bool, onClick func()) ui.Element {
	return BtnIconStyle(iconName, label, primary, false, onClick)
}

func BtnIconStyle(iconName, label string, primary bool, danger bool, onClick func()) ui.Element {
	var bg, fg, bd s.Color
	padY := float32(5.5)
	fsize := float32(12)
	if primary {
		bg = Accent
		fg = s.Hex("#FFFFFF")
		bd = Accent
	} else if danger {
		bg = BadBg
		fg = Bad
		bd = s.Hex("#4A262D")
	} else {
		bg = CardAlt
		fg = Text
		bd = Border
	}
	bw := float32(1)
	if primary {
		bw = 0
	}
	b := ui.Button("").Label(label).OnClick(onClick).Style(
		s.Background(bg), s.BorderWidth(bw), s.BorderColor(bd), s.Radius(6),
		s.PaddingX(11), s.PaddingY(padY), s.AlignSelf(s.Start), s.Align(s.Center), s.Justify(s.Center),
		TransHover, s.Pressed(s.Scale(0.97)),
	)
	b = b.Children(func() {
		ui.Row().Style(s.Align(s.Center), s.Justify(s.Center), s.Gap(6)).Children(func() {
			if iconName != "" {
				Icon(iconName, 13.5, fg)
			}
			if label != "" {
				ui.Text(label).Style(s.TextColor(fg), s.FontSize(fsize), s.FontWeight(500), s.NoWrap(true))
			}
		})
	})
	if primary {
		return b.Style(s.Hover(s.Background(AccentHover)))
	}
	if danger {
		return b.Style(s.Hover(s.Background(s.Hex("#3D222A"))))
	}
	return b.Style(s.Hover(s.Background(HoverBg), s.BorderColor(s.Hex("#2E3B4D"))))
}

// BtnGhost is a quiet borderless toolbar button (used for header actions and icon-only close buttons).
func BtnGhost(iconName, label string, onClick func()) ui.Element {
	return BtnGhostToggle(iconName, label, false, onClick)
}

func BtnGhostToggle(iconName, label string, active bool, onClick func()) ui.Element {
	bg := s.RGBA(0, 0, 0, 0)
	fg := TextSub
	if active {
		bg = AccentSoft
		fg = AccentFg
	}
	return ui.Button("").Label(label).OnClick(onClick).Style(
		s.Background(bg), s.BorderWidth(0), s.Radius(6),
		s.PaddingX(8), s.PaddingY(5), s.AlignSelf(s.Start), s.Align(s.Center), s.Justify(s.Center),
		s.Hover(s.Background(HoverBg)), TransHover, s.Pressed(s.Scale(0.96)),
	).Children(func() {
		ui.Row().Style(s.Align(s.Center), s.Justify(s.Center), s.Gap(6)).Children(func() {
			if iconName != "" {
				Icon(iconName, 14, fg)
			}
			if label != "" {
				ui.Text(label).Style(s.TextColor(fg), s.FontSize(12), s.FontWeight(500), s.NoWrap(true))
			}
		})
	})
}

func BtnGhostDanger(iconName, label string, onClick func()) ui.Element {
	return ui.Button("").Label(label).OnClick(onClick).Style(
		s.Background(s.RGBA(0, 0, 0, 0)), s.BorderWidth(0), s.Radius(6),
		s.PaddingX(8), s.PaddingY(5), s.AlignSelf(s.Start), s.Align(s.Center), s.Justify(s.Center),
		s.Hover(s.Background(BadBg)), TransHover, s.Pressed(s.Scale(0.96)),
	).Children(func() {
		ui.Row().Style(s.Align(s.Center), s.Justify(s.Center), s.Gap(5)).Children(func() {
			if iconName != "" {
				Icon(iconName, 13.5, Bad)
			}
			if label != "" {
				ui.Text(label).Style(s.TextColor(Bad), s.FontSize(12), s.FontWeight(500), s.NoWrap(true))
			}
		})
	})
}

func Btn(label string, primary bool, onClick func()) ui.Element {
	return BtnIcon("", label, primary, onClick)
}

func BtnSmall(label string, primary bool, onClick func()) ui.Element {
	return BtnIcon("", label, primary, onClick).Style(s.PaddingX(8), s.PaddingY(3.5), s.FontSize(11))
}

func SmallIconBtn(iconName, label string, active bool, onClick func()) ui.Element {
	bg := s.RGBA(255, 255, 255, 0.035)
	fg := TextSub
	if active {
		bg = AccentSoft
		fg = AccentFg
	}
	return ui.Button("").Label(label).OnClick(onClick).Style(
		s.Background(bg), s.BorderWidth(0), s.Radius(5),
		s.PaddingX(8), s.PaddingY(4), s.AlignSelf(s.Start), s.Align(s.Center),
		s.Hover(s.Background(HoverBg)), TransHover, s.Pressed(s.Scale(0.97)),
	).Children(func() {
		ui.Row().Style(s.Align(s.Center), s.Justify(s.Center), s.Gap(5)).Children(func() {
			if iconName != "" {
				Icon(iconName, 12.5, fg)
			}
			if label != "" {
				ui.Text(label).Style(s.TextColor(fg), s.FontSize(11), s.FontWeight(500), s.NoWrap(true))
			}
		})
	})
}

func Pill(label string, active bool, onClick func()) ui.Element {
	return PillFn(label, func() bool { return active }, onClick)
}

// PillFn binds active colors via property closures so toggling animates colors on the same node.
func PillFn(label string, activeFn func() bool, onClick func()) ui.Element {
	bgFn := func() s.Color {
		if activeFn() {
			return s.RGBA(59, 126, 246, 0.2)
		}
		return s.RGBA(255, 255, 255, 0.04)
	}
	fgFn := func() s.Color {
		if activeFn() {
			return s.Hex("#8BB8FF")
		}
		return TextSub
	}
	return ui.Button("").Label(label).OnClick(onClick).Style(
		s.Background(bgFn), s.BorderWidth(0), s.Radius(5),
		s.PaddingX(9), s.PaddingY(4), s.AlignSelf(s.Start), s.Hover(s.Background(CardAlt)),
		TransColor,
	).Children(func() {
		ui.Text(label).Style(s.TextColor(fgFn), s.FontSize(11.5), s.FontWeight(500), s.NoWrap(true), TransColor)
	})
}

// BtnIconOnly renders a square icon button with an explicit accessible label.
func BtnIconOnly(iconName, ariaLabel string, onClick func()) ui.Element {
	return ui.Button("").Label(ariaLabel).OnClick(onClick).Style(
		s.Background(s.RGBA(0, 0, 0, 0)), s.BorderWidth(0), s.Radius(6),
		s.Width(30), s.Height(28), s.AlignSelf(s.Start), s.Align(s.Center), s.Justify(s.Center),
		s.Hover(s.Background(HoverBg)), TransHover, s.Pressed(s.Scale(0.93)),
	).Children(func() {
		Icon(iconName, 15, TextSub)
	})
}

// UnderlineTab is a task-scoped tab with a crisp bottom indicator.
func UnderlineTab(iconName, label string, active bool, onClick func()) ui.Element {
	fg := TextMute
	bar := s.RGBA(0, 0, 0, 0)
	bw := 0.0
	if active {
		fg = Text
		bar = Accent
		bw = 2
	}
	_ = bw
	return ui.Button("").Label(label).OnClick(onClick).Style(
		s.Background(s.RGBA(0, 0, 0, 0)), s.BorderWidth(0, 0, 2, 0), s.BorderColor(bar),
		s.Radius(0), s.PaddingX(12), s.PaddingY(9), s.AlignSelf(s.Start),
		s.Hover(s.Background(HoverBg)),
	).Children(func() {
		ui.Row().Style(s.Align(s.Center), s.Gap(6)).Children(func() {
			if iconName != "" {
				Icon(iconName, 14, fg)
			}
			ui.Text(label).Style(s.TextColor(fg), s.FontSize(12.5), s.FontWeight(map[bool]int{true: 600, false: 500}[active]), s.NoWrap(true))
		})
	})
}

func GroupLabel(txt string) ui.Element {
	return ui.Text(txt).Style(s.TextColor(TextMute), s.FontSize(11), s.FontWeight(500), s.PaddingX(12), s.PaddingY(4), s.AlignSelf(s.Start))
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
		bg = AccentSoft
	}
	col := ui.Column().Style(s.Width(s.Fill), s.Background(bg), s.BorderWidth(0, 0, 1, 0), s.BorderColor(BorderSoft), s.Hover(s.Background(HoverBg))).Children(build)
	return col.OnClick(onClick)
}

func KV(label, val string) ui.Element {
	return ui.Row().Style(s.Gap(10), s.Align(s.Start), s.Width(s.Fill)).Children(func() {
		ui.Column().Style(s.Width(72)).Children(func() { Dim(label) })
		ui.Column().Style(s.Grow(1)).Children(func() { TextLabel(val, 12, Text) })
	})
}

func KVMono(label, val string) ui.Element {
	return ui.Row().Style(s.Gap(10), s.Align(s.Start), s.Width(s.Fill)).Children(func() {
		ui.Column().Style(s.Width(72)).Children(func() { Dim(label) })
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
		ui.Text(intStr(val)).Style(s.TextColor(fg), s.FontSize(24), s.FontWeight(650))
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

func EmptyState(iconName, title, body, actionLabel string, action func()) ui.Element {
	return ui.Column().Style(s.Align(s.Center), s.Justify(s.Center), s.Padding(32), s.Gap(12), s.Width(s.Fill), s.MinHeight(260)).Children(func() {
		ui.Column().Style(s.Width(46), s.Height(46), s.Radius(12), s.Background(CardAlt), s.Align(s.Center), s.Justify(s.Center)).Children(func() {
			Icon(iconName, 24, AccentFg)
		})
		ui.Text(title).Style(s.TextColor(Text), s.FontSize(15), s.FontWeight(600))
		ui.Text(body).Style(s.TextColor(TextSub), s.FontSize(12))
		if actionLabel != "" && action != nil {
			ui.Column().Style(s.PaddingY(6)).Children(func() {
				BtnIcon("plus", actionLabel, true, action)
			})
		}
	})
}

// SlimProgress renders a thin 4-stage pipeline progress strip (not bulky boxes).
func SlimProgress(status string, attempt int64) ui.Element {
	labels := [4]string{"理解设计", "实现", "独立验证", "交付"}
	done := [4]bool{}
	cur := 1
	switch status {
	case "done":
		cur = 4
	case "verifying":
		cur = 2
	case "repairing", "waiting_gate":
		cur = 1
	case "failed", "stagnated", "budget_exhausted":
		cur = 1
	case "cancelled":
		cur = 0
	default:
		cur = 0
	}
	for i := 0; i < 4; i++ {
		done[i] = i < cur || cur == 4
	}
	isBad := status == "failed" || status == "stagnated"

	return ui.Row().Style(s.Align(s.Center), s.Gap(0), s.Width(s.Fill)).Children(func() {
		for i := 0; i < 4; i++ {
			idx := i
			isCur := idx == cur && cur < 4
			dotC := s.Hex("#2A3646")
			lblC := TextMute
			lineC := s.Hex("#222D3C")
			if done[i] {
				dotC = Ok
				lblC = TextSub
				lineC = s.Hex("#285849")
			} else if isCur {
				dotC = Accent
				lblC = AccentFg
			}
			if isCur && isBad {
				dotC = Bad
				lblC = Bad
			}
			ui.Row().Style(s.Align(s.Center), s.Gap(6)).Children(func() {
				icName := "clock"
				if done[i] {
					icName = "check"
				} else if isCur {
					icName = "zap"
					if isBad {
						icName = "alert"
					}
				}
				Icon(icName, 13, dotC)
				ui.Text(labels[idx]).Style(s.TextColor(lblC), s.FontSize(11.5), s.FontWeight(500))
			})
			if i < 3 {
				ui.Column().Style(s.Width(28), s.Height(1.5), s.Background(lineC), s.MarginX(10)).Children(func() {})
			}
		}
	})
}
