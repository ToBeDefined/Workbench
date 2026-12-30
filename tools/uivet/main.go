// Command uivet runs MyGo's official static UI analyzer (internal/uivet, what
// `mygo vet` runs) over the desktop module without pulling the mygo CLI's
// packaging dependencies into apps/desktop/go.mod.
//
// The module path is github.com/egoist/mygo/cmd/uivet-runner so Go's internal
// package visibility rule permits importing github.com/egoist/mygo/internal/uivet.
package main

import (
	"fmt"
	"os"

	"github.com/egoist/mygo/internal/uivet"
)

func main() {
	dir := "../../apps/desktop"
	if len(os.Args) > 1 {
		dir = os.Args[1]
	}
	n := 0
	err := uivet.Check(dir, []string{"./..."}, os.Stderr, func(_ string, d uivet.Diagnostic) {
		n++
		fmt.Fprintln(os.Stderr, d.String())
	})
	if err != nil {
		fmt.Fprintln(os.Stderr, "uivet check failed:", err)
		os.Exit(1)
	}
	fmt.Printf("uivet OK: %d native UI issues (%s)\n", n, dir)
	if n > 0 {
		os.Exit(1)
	}
}
