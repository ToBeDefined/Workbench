package views

import "github.com/egoist/mygo/ui/editor"

func diffLayoutOf(l string) editor.DiffLayout {
	if l == "unified" {
		return editor.DiffUnified
	}
	return editor.DiffSplit
}
