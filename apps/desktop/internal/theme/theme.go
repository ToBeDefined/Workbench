package theme

import (
	"strings"

	"github.com/egoist/mygo/ui"
	s "github.com/egoist/mygo/style"
)

var (
	Bg        = s.Hex("#0E1117")
	BgSide    = s.Hex("#131720")
	BgTop     = s.Hex("#151A24")
	Card      = s.Hex("#181E2A")
	CardAlt   = s.Hex("#1F2735")
	Border    = s.Hex("#283244")
	Text      = s.Hex("#EAEEF6")
	TextSub   = s.Hex("#9BA7BA")
	TextMute  = s.Hex("#6B778C")
	Accent    = s.Hex("#3B82F6")
	AccentFg  = s.Hex("#7EB6FF")
	AccentBg  = s.Hex("#1A2D4A")
	Ok        = s.Hex("#22C55E")
	OkBg      = s.Hex("#123026")
	Warn      = s.Hex("#F59E0B")
	WarnBg    = s.Hex("#332612")
	Bad       = s.Hex("#EF4444")
	BadBg     = s.Hex("#361A21")
)

var (
	RootStyle = s.Of(s.Background(Bg), s.TextColor(Text), s.FontSize(13), s.Width(s.Fill), s.Height(s.Fill))
	CardBox   = s.Of(s.Background(Card), s.BorderWidth(1), s.BorderColor(Border), s.Radius(10), s.Padding(14), s.Gap(8))
	PanelBox  = s.Of(s.Background(BgSide), s.BorderWidth(1), s.BorderColor(Border), s.Radius(8))
	InputBox  = s.Of(s.Background(Bg), s.BorderWidth(1), s.BorderColor(Border), s.Radius(7), s.TextColor(Text), s.PlaceholderColor(TextMute), s.Padding(8))
)

func ToneColors(tone string) (fg, bg s.Color) {
	switch strings.ToLower(tone) {
	case "ok", "passed", "done", "supported":
		return Ok, OkBg
	case "warn", "medium", "high", "verifying", "repairing", "running", "queued", "waiting_gate", "proposed":
		return Warn, WarnBg
	case "bad", "failed", "rejected", "critical", "stagnated":
		return Bad, BadBg
	case "accent":
		return AccentFg, AccentBg
	default:
		return TextSub, CardAlt
	}
}

func StatusTone(status string) string {
	switch status {
	case "done", "passed", "supported":
		return "ok"
	case "failed", "stagnated", "rejected":
		return "bad"
	case "running", "verifying", "repairing":
		return "accent"
	case "waiting_gate", "budget_exhausted", "queued_lease", "proposed":
		return "warn"
	default:
		return "muted"
	}
}

func StatusCN(status string) string {
	switch status {
	case "ready": return "就绪"
	case "running": return "运行中"
	case "repairing": return "自修复中"
	case "verifying": return "验收中"
	case "waiting_gate": return "待审批"
	case "queued_lease": return "排队等锁"
	case "stagnated": return "停滞"
	case "budget_exhausted": return "预算耗尽"
	case "done": return "已完成"
	case "failed": return "失败"
	case "cancelled": return "已取消"
	case "passed": return "通过"
	case "proposed": return "提议"
	case "supported": return "已证实"
	case "rejected": return "已证伪"
	case "pending": return "待执行"
	case "idle": return "空闲"
	case "leased": return "已租用"
	case "quarantined": return "隔离中"
	default: return status
	}
}

func TextLabel(txt string, size float32, color s.Color) ui.Element {
	return ui.Text(txt).Style(s.TextColor(color), s.FontSize(size))
}

func Title(txt string) ui.Element {
	return ui.Text(txt).Style(s.TextColor(Text), s.FontSize(20), s.FontWeight(650))
}

func SectionTitle(txt string) ui.Element {
	return ui.Text(txt).Style(s.TextColor(Text), s.FontSize(14), s.FontWeight(600))
}

func Muted(txt string) ui.Element {
	return ui.Text(txt).Style(s.TextColor(TextSub), s.FontSize(12))
}

func Badge(label, tone string) ui.Element {
	fg, bg := ToneColors(tone)
	return ui.Row().Style(s.Background(bg), s.Radius(5), s.PaddingX(8), s.PaddingY(2), s.Align(s.Center)).Children(func() {
		ui.Text(label).Style(s.TextColor(fg), s.FontSize(11), s.FontWeight(600))
	})
}

func StatusBadge(status string) ui.Element {
	return Badge(StatusCN(status), StatusTone(status))
}

func Btn(label string, primary bool, onClick func()) ui.Element {
	if primary {
		return ui.Button(label).OnClick(onClick).Style(
			s.Background(Accent), s.TextColor(s.Hex("#FFFFFF")), s.Radius(7),
			s.PaddingX(14), s.PaddingY(7), s.BorderWidth(0),
		)
	}
	return ui.Button(label).OnClick(onClick).Style(
		s.Background(CardAlt), s.TextColor(Text), s.Radius(7),
		s.PaddingX(12), s.PaddingY(7), s.BorderWidth(1), s.BorderColor(Border),
	)
}

func Pill(label string, active bool, onClick func()) ui.Element {
	bg := CardAlt
	fg := TextSub
	bd := Border
	if active {
		bg = AccentBg
		fg = AccentFg
		bd = Accent
	}
	return ui.Button(label).OnClick(onClick).Style(
		s.Background(bg), s.TextColor(fg), s.BorderColor(bd), s.BorderWidth(1),
		s.Radius(6), s.PaddingX(11), s.PaddingY(5), s.FontSize(12),
	)
}

func NavItem(label string, active bool, onClick func()) ui.Element {
	if active {
		return ui.Button(label).OnClick(onClick).Style(
			s.Width(s.Fill), s.Background(AccentBg), s.TextColor(AccentFg), s.Radius(7),
			s.PaddingX(12), s.PaddingY(9), s.FontSize(13), s.FontWeight(600), s.Align(s.Start),
		)
	}
	return ui.Button(label).OnClick(onClick).Style(
		s.Width(s.Fill), s.Background(BgSide), s.TextColor(TextSub), s.Radius(7),
		s.PaddingX(12), s.PaddingY(9), s.FontSize(13), s.Align(s.Start),
	)
}

func Panel(build func()) ui.Element {
	return ui.Column().Style(CardBox, s.Width(s.Fill)).Children(build)
}
