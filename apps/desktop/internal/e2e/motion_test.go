package e2e

import (
	"testing"

	"github.com/ELY-Open-Source/CrychicUI/agent"
	s "github.com/egoist/mygo/style"
	"github.com/egoist/mygo/ui"
	"wb/desktop/internal/app"
	"wb/desktop/internal/components"
	"wb/desktop/internal/model"
	"wb/desktop/internal/store"
	"wb/desktop/internal/theme"
	"wb/desktop/internal/views"
)

type motionNoopCaller struct{}

func (motionNoopCaller) Call(string, any, any) error { return nil }

type snapRGBA struct {
	w, h int
	pix  []byte
}

func snap(tst *ui.Tester) snapRGBA {
	im := tst.Image()
	p := make([]byte, len(im.Pix))
	copy(p, im.Pix)
	return snapRGBA{w: im.Bounds().Dx(), h: im.Bounds().Dy(), pix: p}
}

func (s snapRGBA) pixOff(x, y int) int { return (y*s.w + x) * 4 }

// diffPx counts pixels differing by more than tol in R, G or B inside optional clip rect.
func diffPx(a, b snapRGBA, tol int, x0, y0, x1, y1 int) int {
	if x0 < 0 {
		x0 = 0
	}
	if y0 < 0 {
		y0 = 0
	}
	if x1 > a.w {
		x1 = a.w
	}
	if y1 > a.h {
		y1 = a.h
	}
	n := 0
	for y := y0; y < y1; y++ {
		for x := x0; x < x1; x++ {
			i := a.pixOff(x, y)
			if absInt(int(a.pix[i])-int(b.pix[i])) > tol ||
				absInt(int(a.pix[i+1])-int(b.pix[i+1])) > tol ||
				absInt(int(a.pix[i+2])-int(b.pix[i+2])) > tol {
				n++
			}
		}
	}
	return n
}

func absInt(v int) int {
	if v < 0 {
		return -v
	}
	return v
}

func stepFrames(tst *ui.Tester, n int) {
	for i := 0; i < n; i++ {
		tst.Frame()
	}
}

// sampleFrames advances n frames (16ms each) capturing every frame after stepping.
func sampleFrames(tst *ui.Tester, n int) []snapRGBA {
	out := make([]snapRGBA, 0, n)
	for i := 0; i < n; i++ {
		tst.Frame()
		out = append(out, snap(tst))
	}
	return out
}

// assertSmoothMotion verifies a change animates over many consecutive frames and settles.
func assertSmoothMotion(t *testing.T, label string, start snapRGBA, frames []snapRGBA, endA, endB snapRGBA, clipX0, clipY0, clipX1, clipY1, minActivePairs, minPairDiff int) {
	t.Helper()
	prev := start
	activePairs := 0
	for _, f := range frames {
		if diffPx(prev, f, 8, clipX0, clipY0, clipX1, clipY1) > minPairDiff {
			activePairs++
		}
		prev = f
	}
	if activePairs < minActivePairs {
		t.Fatalf("%s: expected >=%d active animation frame-to-frame transitions, got %d (motion jumping or absent)", label, minActivePairs, activePairs)
	}
	if d := diffPx(endA, endB, 8, clipX0, clipY0, clipX1, clipY1); d > 30 {
		t.Fatalf("%s: motion did not settle to rest (endA vs endB still differ in %d pixels)", label, d)
	}
}

func TestNativeTransitionsAnimatePixelsAndShortcuts(t *testing.T) {
	st := store.New(motionNoopCaller{})
	st.Overview.Set(model.Overview{Missions: []model.TaskSummary{
		{ID: "task_motion_1", Title: "Motion test task", Status: "running", DriverKind: "omp-rpc", EffectiveCWD: "/tmp/demo"},
	}})
	st.Ledger.Set(model.Mission{Task: model.TaskRecord{ID: "task_motion_1", Title: "Motion test task", Status: "running", Objective: "Verify native animations"}})

	tst := ui.NewTester(app.Mount(st, nil, func() { views.Shell(st)() }), 1280, 860)
	defer tst.Close()
	tst.SetReduceMotion(false)
	st.Connected.Set(true)
	st.ActiveTab.Set("task")
	st.DetailTab.Set("session")
	st.SelectedID.Set("task_motion_1")
	stepFrames(tst, 80)

	// 1. Sub-tab switch (underline glide + pane fade) runs across consecutive frames and settles.
	tabRect, found := tst.Find("代码变更")
	if !found {
		t.Fatal("代码变更 tab not found")
	}
	tStart := snap(tst)
	uy0, uy1 := int(tabRect.Y+tabRect.H-12), int(tabRect.Y+tabRect.H+2)
	st.DetailTab.Set("changes")
	tFrames := sampleFrames(tst, 16)
	stepFrames(tst, 50)
	tEndA := snap(tst)
	stepFrames(tst, 20)
	tEndB := snap(tst)
	// Check underline strip alone has multi-frame interpolation (not a 1-frame jump).
	assertSmoothMotion(t, "underline strip glide", tStart, tFrames, tEndA, tEndB, 270, uy0, 1100, uy1, 5, 12)
	assertSmoothMotion(t, "sub-tab pane transition", tStart, tFrames, tEndA, tEndB, 270, 190, 1240, 820, 8, 800)

	// 2. Cmd+B toggles sidebar; width springs smoothly while main pane widens.
	st.DetailTab.Set("session")
	stepFrames(tst, 60)
	sbStart := snap(tst)
	goalBefore, _ := tst.Find("任务目标")

	tst.Key(ui.Cmd, ui.KeyB)
	if st.TV.SidebarOpen.Get() {
		t.Fatal("Cmd+B did not toggle SidebarOpen to false")
	}
	sbFrames := sampleFrames(tst, 18)
	stepFrames(tst, 40)
	sbEndA := snap(tst)
	stepFrames(tst, 20)
	sbEndB := snap(tst)
	assertSmoothMotion(t, "Cmd+B sidebar width spring", sbStart, sbFrames, sbEndA, sbEndB, 0, 46, 295, 800, 6, 300)
	goalAfter, _ := tst.Find("任务目标")
	if goalAfter.X >= goalBefore.X-200 {
		t.Fatalf("main workspace did not expand left after sidebar collapsed (goal x before=%v after=%v)", goalBefore.X, goalAfter.X)
	}

	tst.Key(ui.Cmd, ui.KeyB)
	if !st.TV.SidebarOpen.Get() {
		t.Fatal("second Cmd+B did not reopen sidebar")
	}
	stepFrames(tst, 60)

	// 3. Cmd+K opens Omni modal with spring entrance; Esc closes it via DialogBase.
	mStart := snap(tst)
	tst.Key(ui.Cmd, ui.KeyK)
	if !st.OmniOpen.Get() {
		stepFrames(tst, 3)
	}
	if !st.OmniOpen.Get() {
		t.Fatal("Cmd+K did not open Omni modal")
	}
	mFrames := sampleFrames(tst, 16)
	stepFrames(tst, 60)
	mEndA := snap(tst)
	stepFrames(tst, 20)
	mEndB := snap(tst)
	assertSmoothMotion(t, "Cmd+K modal spring entrance", mStart, mFrames, mEndA, mEndB, 0, 0, 1280, 860, 6, 1500)

	tst.Key(0, ui.KeyEscape)
	for i := 0; i < 40 && st.OmniOpen.Get(); i++ {
		tst.Frame()
	}
	if st.OmniOpen.Get() {
		t.Fatal("Esc did not close Omni modal")
	}
}

func TestToolCardSpringCollapseAnimation(t *testing.T) {
	tst := ui.NewTester(func() {
		theme.EnsureWindowTheme()
		ui.Column().Style(s.Background(theme.Bg), s.Padding(20), s.Width(640), s.Height(480)).Children(func() {
			components.ToolCard("bash", "cargo test --workspace", func() agent.StepState { return agent.StepDone }, false)
		})
	}, 640, 480)
	defer tst.Close()
	tst.SetReduceMotion(false)
	stepFrames(tst, 70)

	c0 := snap(tst)
	if err := tst.Click("bash"); err != nil {
		t.Fatalf("click ToolCard head failed: %v", err)
	}
	cFrames := sampleFrames(tst, 20)
	stepFrames(tst, 40)
	cEndA := snap(tst)
	stepFrames(tst, 20)
	cEndB := snap(tst)
	assertSmoothMotion(t, "ToolCard expand height", c0, cFrames, cEndA, cEndB, 0, 0, 640, 480, 4, 40)
	if _, found := tst.Find("参数 / 输入"); !found {
		t.Fatal("ToolCard expanded body label not rendered after animation settled")
	}
}
