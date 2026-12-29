package store

import (
	"encoding/json"
	"strconv"
	"strings"
	"time"

	"github.com/egoist/mygo/ui"
	"wb/desktop/internal/model"
)

func jsonUnmarshal(b []byte, v any) error { return json.Unmarshal(b, v) }

type MRUIState struct {
	ProjectID   *ui.Signal[string]
	StateFilter *ui.Signal[string]
	Search      *ui.Signal[string]
	List        *ui.Signal[[]model.MRItem]
	Projects    *ui.Signal[[]model.GitLabProject]
	SelIdx      *ui.Signal[int]
	Loading     *ui.Signal[bool]
	Files       *ui.Signal[[]model.DiffFile]
	DiffSelIdx  *ui.Signal[int]
	DiffLayout  *ui.Signal[string]
	DetailTitle *ui.Signal[string]
	DetailDesc  *ui.Signal[string]
	WebURL      *ui.Signal[string]
	Config      *ui.Signal[model.GitLabConfig]

	DraftSource *ui.Signal[string]
	DraftTarget *ui.Signal[string]
	DraftTitle  *ui.Signal[string]
	DraftDesc   *ui.Signal[string]
	DraftBusy   *ui.Signal[bool]
	DraftResult *ui.Signal[string]
}

func newMRUIState() *MRUIState {
	return &MRUIState{
		ProjectID:   Sig(""),
		StateFilter: Sig("opened"),
		Search:      Sig(""),
		List:        Sig([]model.MRItem{}),
		Projects:    Sig([]model.GitLabProject{}),
		SelIdx:      Sig(0),
		Loading:     Sig(false),
		Files:       Sig([]model.DiffFile{}),
		DiffSelIdx:  Sig(0),
		DiffLayout:  Sig("split"),
		DetailTitle: Sig(""),
		DetailDesc:  Sig(""),
		WebURL:      Sig(""),
		Config:      Sig(model.GitLabConfig{}),
		DraftSource: Sig(""),
		DraftTarget: Sig("main"),
		DraftTitle:  Sig(""),
		DraftDesc:   Sig(""),
		DraftBusy:   Sig(false),
		DraftResult: Sig(""),
	}
}

func (s *Store) InitMRDefaults() {
	go func() {
		var c model.GitLabConfig
		if err := s.getCaller().Call("gitlab.getConfig", map[string]any{}, &c); err == nil {
			s.onUI(func() { s.MR.Config.Set(c) })
		}
		var sv struct {
			Value *string `json:"value"`
		}
		if err := s.getCaller().Call("settings.get", map[string]any{"key": "gitlab.projectId"}, &sv); err == nil {
			if sv.Value != nil && *sv.Value != "" {
				pid := *sv.Value
				s.onUI(func() {
					if s.MR.ProjectID.Get() == "" {
						s.MR.ProjectID.Set(pid)
					}
				})
			}
		}
	}()
}

func (s *Store) SaveMRProjectID() {
	pid := strings.TrimSpace(s.MR.ProjectID.Get())
	go func() {
		_ = s.getCaller().Call("settings.set", map[string]any{"key": "gitlab.projectId", "value": pid}, nil)
	}()
}

func (s *Store) LoadGitLabMrs() {
	pid := strings.TrimSpace(s.MR.ProjectID.Get())
	if pid == "" {
		s.setNotice("请先输入 GitLab 项目 ID（可用「搜索项目」查找）", "warn")
		return
	}
	s.SaveMRProjectID()
	s.MR.Loading.Set(true)
	st := s.MR.StateFilter.Get()
	if st == "" {
		st = "opened"
	}
	go func() {
		defer s.onUI(func() { s.MR.Loading.Set(false) })
		var res struct {
			MRs []model.MRItem `json:"mrs"`
		}
		if err := s.callWithTimeout("gitlab.listMrs", map[string]any{"projectId": pid, "state": st}, &res, 35*time.Second); err != nil {
			s.setNotice("获取 MR 列表失败: "+err.Error(), "bad")
			return
		}
		s.onUI(func() {
			s.MR.List.Set(res.MRs)
			s.MR.SelIdx.Set(0)
			if len(res.MRs) > 0 {
				s.loadMRFiles(res.MRs[0].IID)
			} else {
				s.MR.Files.Set([]model.DiffFile{})
				s.MR.DetailTitle.Set("")
			}
		})
	}()
}

func (s *Store) LoadGitLabProjects() {
	q := strings.TrimSpace(s.MR.Search.Get())
	go func() {
		var res struct {
			Projects []model.GitLabProject `json:"projects"`
		}
		if err := s.callWithTimeout("gitlab.listProjects", map[string]any{"search": q}, &res, 35*time.Second); err != nil {
			s.setNotice("搜索 GitLab 项目失败: "+err.Error(), "bad")
			return
		}
		s.onUI(func() {
			s.MR.Projects.Set(res.Projects)
			if len(res.Projects) == 0 {
				s.setNotice("未找到相关项目（检查 GitLab 地址与 Token 配置）", "info")
			}
		})
	}()
}

func (s *Store) SelectMR(idx int) {
	list := s.MR.List.Get()
	if idx < 0 || idx >= len(list) {
		return
	}
	s.MR.SelIdx.Set(idx)
	pid := strings.TrimSpace(s.MR.ProjectID.Get())
	iid := list[idx].IID
	s.MR.DetailTitle.Set(list[idx].Title)
	s.MR.DetailDesc.Set(list[idx].Description)
	s.MR.WebURL.Set(list[idx].WebURL)
	go func() {
		var mr struct {
			Title       string `json:"title"`
			Description string `json:"description"`
			WebURL      string `json:"webUrl"`
		}
		if err := s.callWithTimeout("gitlab.getMr", map[string]any{"projectId": pid, "iid": iid}, &mr, 30*time.Second); err == nil {
			s.onUI(func() {
				s.MR.DetailTitle.Set(mr.Title)
				s.MR.DetailDesc.Set(mr.Description)
				s.MR.WebURL.Set(mr.WebURL)
			})
		}
	}()
	s.loadMRFiles(iid)
}

func (s *Store) loadMRFiles(iid int64) {
	pid := strings.TrimSpace(s.MR.ProjectID.Get())
	go func() {
		var res struct {
			Files []model.DiffFile `json:"files"`
		}
		if err := s.callWithTimeout("gitlab.getMrDiff", map[string]any{"projectId": pid, "iid": iid}, &res, 60*time.Second); err != nil {
			s.setNotice("加载 MR Diff 失败: "+err.Error(), "bad")
			return
		}
		s.onUI(func() {
			s.MR.Files.Set(res.Files)
			s.MR.DiffSelIdx.Set(0)
		})
	}()
}

func (s *Store) CreateDraftMR() {
	pid := strings.TrimSpace(s.MR.ProjectID.Get())
	sb := strings.TrimSpace(s.MR.DraftSource.Get())
	tb := strings.TrimSpace(s.MR.DraftTarget.Get())
	title := strings.TrimSpace(s.MR.DraftTitle.Get())
	if pid == "" || sb == "" || title == "" {
		s.setNotice("创建 Draft MR 需要项目 ID、源分支和标题", "warn")
		return
	}
	if tb == "" {
		tb = "main"
	}
	desc := s.MR.DraftDesc.Get()
	s.MR.DraftBusy.Set(true)
	go func() {
		defer s.onUI(func() { s.MR.DraftBusy.Set(false) })
		var res struct {
			IID        int64  `json:"iid"`
			WebURL     string `json:"webUrl"`
			PolicyNote string `json:"policyNote"`
		}
		err := s.callWithTimeout("gitlab.createDraftMr", map[string]any{
			"projectId": pid, "sourceBranch": sb, "targetBranch": tb, "title": title, "description": desc,
		}, &res, 35*time.Second)
		s.onUI(func() {
			if err != nil {
				s.MR.DraftResult.Set("创建失败: " + err.Error())
				return
			}
			s.MR.DraftResult.Set("已创建 Draft MR !" + strconv.FormatInt(res.IID, 10) + "  " + res.WebURL)
			s.setNotice("Draft MR 已创建（策略禁止自动合并，请到 GitLab 人工合并）", "ok")
			s.LoadGitLabMrs()
		})
	}()
}
