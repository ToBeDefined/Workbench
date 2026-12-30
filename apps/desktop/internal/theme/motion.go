package theme

import (
	"time"

	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
)

// Motion curves and durations adapted from yetone/magpie's frontend CSS tokens:
//   - cubic-bezier(.23, 1, .32, 1): magpie's dominant expo-out curve (72 uses)
//   - cubic-bezier(.22, 1, .36, 1): magpie's soft ease-out (19 uses)
//   - 120–150 ms color/background hovers, 150–180 ms opacity fades, 200–220 ms transform entrances
var (
	EaseExpoOut = ui.CubicBezier(0.23, 1, 0.32, 1)
	EaseSoftOut = ui.CubicBezier(0.22, 1, 0.36, 1)
)

var (
	AnimFast  = ui.Animation{Duration: 120 * time.Millisecond, Ease: EaseExpoOut}
	AnimHover = ui.Animation{Duration: 150 * time.Millisecond, Ease: EaseSoftOut}
	AnimEnter = ui.Animation{Duration: 210 * time.Millisecond, Ease: EaseExpoOut}
	AnimFade  = ui.Animation{Duration: 160 * time.Millisecond, Ease: EaseSoftOut, NonMotion: true}
)

var (
	// TransHover smoothly crossfades colors and springs micro-poses on hover/press.
	TransHover = ui.Animate(&ui.Transition{Animation: AnimHover, Colors: true, Opacity: true, Pose: true})
	// TransColor is colors-only (for text/icon/underline property bindings that never move layout).
	TransColor = ui.Animate(&ui.Transition{Animation: ui.Animation{Duration: 150 * time.Millisecond, Ease: EaseSoftOut, NonMotion: true}, Colors: true, Opacity: true})
	// TransPop is a fast tactile scale/press transition.
	TransPop = ui.Animate(&ui.Transition{Animation: AnimFast, Colors: true, Pose: true, Opacity: true})
	// TransSmooth uses MyGo's physics spring for position/pose/width changes.
	TransSmooth = ui.Animate(&ui.Transition{Animation: ui.Smooth, Colors: true, Opacity: true, Pose: true})
	// TransWidth animates sidebar/panel width changes on the main thread via layout spring.
	TransWidth = ui.Animate(&ui.Transition{Animation: ui.Animation{Duration: 260 * time.Millisecond, Ease: EaseSoftOut}, Width: true, Opacity: true})
	// TransEnterItem animates newly appended timeline rows into place.
	TransEnterItem = ui.Animate(&ui.Transition{Animation: AnimEnter, Opacity: true, Pose: true})
	// TransRowMove glides keyed list rows to their new layout positions.
	TransRowMove = ui.Animate(&ui.Transition{Animation: ui.Animation{Duration: 240 * time.Millisecond, Ease: EaseExpoOut}, Position: true, Colors: true, Opacity: true})
	// TransTabContent fades and gently slides task sub-tab content in and out.
	TransTabContent = ui.Animate(&ui.Transition{
		Animation:    AnimEnter,
		Opacity:      true,
		Pose:         true,
		ExitDuration: 120 * time.Millisecond,
		ExitEase:     ui.EaseIn,
	})
)

// Pressable adds hover/press color interpolation and a spring scale-down on press.
func Pressable(e ui.Element) ui.Element {
	return e.Style(TransHover, s.Pressed(s.Scale(0.97)))
}

// TabPaneMotion wraps a tab pane root so switching sub-tabs crossfades instead of snapping.
func TabPaneMotion(build func()) ui.Element {
	return ui.Column().Style(
		s.Width(s.Fill), s.Height(s.Fill),
		s.Enter(s.Opacity(0), s.Y(6)),
		s.Exit(s.Opacity(0)),
		TransTabContent,
	).Children(build)
}
