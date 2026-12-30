package app

import (
	"github.com/egoist/mygo/ui"
	"wb/desktop/internal/store"
	"wb/desktop/internal/theme"
)

// Mount returns the root view function used by both the real App and headless E2E.
// It guarantees ordering that MyGo's unguarded reactive graph requires:
//  1. Runs only on the window's main UI thread.
//  2. Installs st.SetPoster(ctx.Post) BEFORE startOnce can start RPC subscriptions,
//     timers, or background callbacks, so no Signal.Set ever runs inline on a worker goroutine.
//  3. Defers startOnce via uic.Post so it runs as a main-thread callback after the
//     component body finishes (MyGo forbids Signal.Set inside a component body).
func Mount(st *store.Store, startOnce func(), render func()) func() {
	started := false
	return func() {
		theme.EnsureWindowTheme()
		uic := ui.Current()
		st.SetPoster(uic.Post)
		if !started {
			started = true
			if startOnce != nil {
				uic.Post(startOnce)
			}
		}
		render()
	}
}
