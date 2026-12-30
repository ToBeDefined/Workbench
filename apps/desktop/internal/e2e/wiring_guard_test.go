package e2e

import (
	"os"
	"path/filepath"
	"strings"
	"testing"
)

// Guards against regressing to the crash root cause: starting RPC subscriptions
// without first installing the window's main-thread Context.Post signal poster.
func TestMainAndMountPosterOrderingGuards(t *testing.T) {
	mainSrc, err := os.ReadFile(filepath.Join("..", "..", "cmd", "desktop", "main.go"))
	if err != nil {
		t.Fatal(err)
	}
	ms := string(mainSrc)
	idxMount := strings.Index(ms, "ui.View(app.Mount(")
	idxBind := strings.Index(ms, "st.BindClient(")
	if idxMount < 0 || idxBind < idxMount {
		t.Fatalf("main.go must start BindClient inside app.Mount(startOnce) so poster is installed first (mount=%d bind=%d)", idxMount, idxBind)
	}
	if strings.Contains(ms, "func(f func()) { f() }") {
		t.Fatal("main.go must never use inline poster func(f){f()} for signal updates")
	}

	rootSrc, err := os.ReadFile(filepath.Join("..", "..", "internal", "app", "root.go"))
	if err != nil {
		t.Fatal(err)
	}
	rs := string(rootSrc)
	iPoster := strings.Index(rs, "st.SetPoster(uic.Post)")
	iStart := strings.Index(rs, "uic.Post(startOnce)")
	if iPoster < 0 || iStart < iPoster {
		t.Fatalf("app.Mount must call st.SetPoster(uic.Post) before posting startOnce (poster=%d start=%d)", iPoster, iStart)
	}
}
