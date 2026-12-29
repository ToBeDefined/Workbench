package store

import (
	"path/filepath"
	"strings"
	"time"

	"github.com/egoist/mygo/ui"
	"github.com/egoist/mygo/ui/editor"
	"wb/desktop/internal/model"
)

type CodeUIState struct {
	Root        *ui.Signal[string]
	Subdir      *ui.Signal[string]
	Parent      *ui.Signal[*string]
	Entries     *ui.Signal[[]model.RepoEntry]
	SelPath     *ui.Signal[string]
	FileInfo    *ui.Signal[string]
	Truncated   *ui.Signal[bool]
	EditorState *ui.Signal[*editor.State]
	Loading     *ui.Signal[bool]
	TreeErr     *ui.Signal[string]
}

func newCodeUIState() *CodeUIState {
	return &CodeUIState{
		Root:        Sig(""),
		Subdir:      Sig(""),
		Parent:      Sig[*string](nil),
		Entries:     Sig([]model.RepoEntry{}),
		SelPath:     Sig(""),
		FileInfo:    Sig(""),
		Truncated:   Sig(false),
		EditorState: Sig[*editor.State](nil),
		Loading:     Sig(false),
		TreeErr:     Sig(""),
	}
}

func (s *Store) OpenCodeRoot(path string) {
	p := strings.TrimSpace(path)
	if p == "" {
		// Default to currently selected task's effective cwd
		t := s.Ledger.Get().Task
		if t.EffectiveCWD != "" {
			p = t.EffectiveCWD
		} else if t.CWD != "" {
			p = t.CWD
		}
		if p == "" {
			p = s.LaunchCwd.Get()
		}
	}
	if p == "" {
		s.setNotice("请输入要浏览的工程目录路径（或先选择一个任务）", "warn")
		return
	}
	s.Code.Root.Set(p)
	s.Code.Subdir.Set("")
	s.Code.SelPath.Set("")
	s.Code.EditorState.Set(nil)
	s.LoadCodeTree("")
}

func (s *Store) LoadCodeTree(subdir string) {
	root := strings.TrimSpace(s.Code.Root.Get())
	if root == "" {
		s.OpenCodeRoot("")
		return
	}
	s.Code.Loading.Set(true)
	s.Code.Subdir.Set(subdir)
	go func() {
		defer s.onUI(func() { s.Code.Loading.Set(false) })
		var res model.RepoTree
		err := s.callWithTimeout("repo.tree", map[string]any{"cwd": root, "subdir": subdir, "limit": 500}, &res, 15*time.Second)
		s.onUI(func() {
			if err != nil {
				s.Code.TreeErr.Set(err.Error())
				return
			}
			s.Code.TreeErr.Set("")
			s.Code.Entries.Set(res.Entries)
			s.Code.Parent.Set(res.Parent)
		})
	}()
}

func (s *Store) EnterCodeEntry(e model.RepoEntry) {
	if e.IsDir {
		s.LoadCodeTree(e.Path)
		return
	}
	s.SelectCodeFile(e.Path)
}

func (s *Store) UpCodeDir() {
	p := s.Code.Parent.Get()
	if p != nil {
		s.LoadCodeTree(*p)
	} else {
		s.LoadCodeTree("")
	}
}

func (s *Store) SelectCodeFile(relPath string) {
	root := s.Code.Root.Get()
	s.Code.SelPath.Set(relPath)
	go func() {
		var res model.RepoFile
		err := s.callWithTimeout("repo.file", map[string]any{"cwd": root, "path": relPath}, &res, 20*time.Second)
		s.onUI(func() {
			if err != nil {
				s.setNotice("读取文件失败: "+err.Error(), "bad")
				return
			}
			buf := editor.NewBuffer(res.Content)
			if lang := editor.LanguageForText(relPath, res.Content); lang != nil {
				buf.SetLanguage(lang)
			}
			es := &editor.State{
				Buffer:        buf,
				ReadOnly:      true,
				LineNumbers:   editor.LineNumbersOn,
				BracketColors: true,
			}
			s.Code.EditorState.Set(es)
			info := res.Path
			if res.Lines > 0 {
				info = info + "  |  行数 " + itoaStr(res.Lines)
			}
			s.Code.FileInfo.Set(info)
			s.Code.Truncated.Set(res.Truncated)
		})
	}()
}

func codeBreadcrumb(cwd, sub string) string {
	if sub == "" {
		return filepath.Base(cwd)
	}
	return filepath.Base(cwd) + "/" + sub
}

func itoaStr(n int) string {
	if n == 0 {
		return "0"
	}
	digits := []byte{}
	for n > 0 {
		digits = append([]byte{byte('0' + n%10)}, digits...)
		n /= 10
	}
	return string(digits)
}
