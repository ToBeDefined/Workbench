package main

import (
	"context"
	"encoding/json"
	"flag"
	"fmt"
	"os"
	"path/filepath"
	"time"

	"github.com/egoist/mygo"
	"github.com/egoist/mygo/ui"
	"wb/desktop/internal/app"
	"wb/desktop/internal/model"
	"wb/desktop/internal/rpc"
	"wb/desktop/internal/store"
	"wb/desktop/internal/views"
)

func defaultSocket() string {
	if v := os.Getenv("WORKBENCH_CORE_SOCKET"); v != "" {
		return v
	}
	if v := os.Getenv("WB_CORE_SOCKET"); v != "" {
		return v
	}
	home, _ := os.UserHomeDir()
	return filepath.Join(home, ".workbench", "wb.sock")
}

func runSelfTest(socketPath string) int {
	c := rpc.NewClient(socketPath)
	st := store.New(c)
	c.SetHandlers(
		func(conn bool) { st.Connected.Set(conn) },
		func(ch string, data json.RawMessage) { _ = ch },
		nil,
	)

	var health map[string]any
	if err := c.CallTimeout("system.health", map[string]any{}, &health, 5*time.Second); err != nil {
		fmt.Fprintf(os.Stderr, "self-test system.health failed: %v\n", err)
		return 1
	}
	engine, _ := health["engine"].(string)
	if engine != "rust-wb-server" {
		fmt.Fprintf(os.Stderr, "expected rust-wb-server engine, got %q\n", engine)
		return 1
	}

	// Read-only overview & resources & schemas
	var ov model.Overview
	if err := c.CallTimeout("workbench.overview", map[string]any{"limit": 10}, &ov, 5*time.Second); err != nil {
		fmt.Fprintf(os.Stderr, "self-test overview failed: %v\n", err)
		return 1
	}
	var res model.Resources
	if err := c.CallTimeout("workbench.resources", map[string]any{}, &res, 10*time.Second); err != nil {
		fmt.Fprintf(os.Stderr, "self-test resources failed: %v\n", err)
		return 1
	}

	mobCount := 0
	var mobRes struct {
		Devices []map[string]any `json:"devices"`
	}
	if err := c.CallTimeout("mobile.devices", map[string]any{"platform": "ios"}, &mobRes, 15*time.Second); err == nil {
		mobCount = len(mobRes.Devices)
	}
	out, _ := json.Marshal(map[string]any{
		"ok": true, "engine": engine, "pid": os.Getpid(),
		"tasks": len(ov.Missions), "attention": ov.Attention.Total,
		"poolSlots": len(res.PoolSlots), "mobileDevices": mobCount, "zeroWebView": true,
	})
	fmt.Println(string(out))
	c.Close()
	return 0
}

func main() {
	socket := flag.String("server-socket", defaultSocket(), "wb-server UDS socket path")
	selfTest := flag.Bool("self-test", false, "connect to wb-server over UDS, verify RPCs and exit without opening a window")
	version := flag.Bool("version", false, "print version and exit")
	flag.Parse()

	if *version {
		fmt.Println("workbench-desktop 1.0.0 (MyGo native GPU UI, zero WebView)")
		return
	}
	if *selfTest {
		os.Exit(runSelfTest(*socket))
	}

	c := rpc.NewClient(*socket)
	st := store.New(c)
	ctx, cancel := context.WithCancel(context.Background())

	mygo.App.WhenReady(func() {
		st.LocalSocket = *socket
		mygo.NewWindow(mygo.WindowOptions{
			Title:     "Workbench",
			Width:     1440,
			Height:    920,
			MinWidth:  1080,
			MinHeight: 720,
			// Native hidden title bar: real traffic lights sit inside our unified header,
			// keeping macOS window shadow, rounded corners, resize edges and drag/zoom.
			TitleBarStyle:        mygo.TitleBarHiddenInset,
			TrafficLightPosition: &mygo.Point{X: 14, Y: 14},
			Content: ui.View(app.Mount(st, func() {
				st.Settings.EndpointText.Set("本地 UDS · " + *socket)
				st.BindClient(ctx, c)
			}, func() {
				views.Shell(st)()
			})),
		})
	})
	if err := mygo.App.Run(); err != nil {
		cancel()
		c.Close()
		fmt.Fprintln(os.Stderr, "mygo app error:", err)
		os.Exit(1)
	}
	c.Close()
}
