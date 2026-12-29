package views

import (
	"github.com/egoist/mygo/ui"
	s "github.com/egoist/mygo/style"
	"wb/desktop/internal/store"
	"wb/desktop/internal/theme"
)

func PoolView(st *store.Store) {
	ui.Column().Style(s.Gap(12), s.Width(s.Fill)).Children(func() {
		ui.Row().Style(s.Justify(s.SpaceBetween), s.Align(s.Center)).Children(func() {
			theme.Title("工作区、目录池与设备互斥")
			theme.Btn("刷新资源", false, func() { st.RefreshResources() })
		})
		theme.Muted("FutuClient1..N 等多目录并行工程：导入独立本地目录槽位，任务租约独占槽位；全局加锁顺序固定为 writer lease → 目录槽位 → 设备租约。")

		theme.Panel(func() {
			theme.SectionTitle("导入目录池槽位")
			ui.Row().Style(s.Gap(8), s.Align(s.Center)).Children(func() {
				ui.TextInput(st.PoolPath).Placeholder("输入本地工程目录绝对路径，如 /Users/you/Git/FutuClient1").Style(theme.InputBox, s.Grow(1), s.Height(34))
				theme.Btn("导入槽位", true, func() { st.ImportPool() })
			})
		})

		ui.Dynamic(func() {
			r := st.Resources.Get()
			ui.Column().Style(theme.CardBox).Children(func() {
				theme.SectionTitle("目录池槽位 ("+itoa(len(r.PoolSlots))+")")
				if len(r.PoolSlots) == 0 { theme.Muted("尚未导入槽位。导入 FutuClient1..N 等本地目录后，pool 隔离模式任务会从这里自动领取空闲槽位。") }
				for _, sl := range r.PoolSlots {
					si := sl
					ui.Row().Style(s.Justify(s.SpaceBetween), s.PaddingY(4)).Children(func() {
						ui.Row().Style(s.Gap(8)).Children(func() {
							theme.TextLabel(si.ID, 12, theme.Text)
							theme.Badge(theme.StatusCN(si.State), theme.StatusTone(si.State))
						})
						theme.Muted(si.RootPath)
					})
				}
			})

			ui.Column().Style(theme.CardBox).Children(func() {
				theme.SectionTitle("移动设备租约 (iOS / Android) ("+itoa(len(r.Devices))+")")
				if len(r.Devices) == 0 { theme.Muted("当前无登记模拟器设备或租约。") }
				for _, d := range r.Devices {
					di := d
					ui.Row().Style(s.Justify(s.SpaceBetween), s.PaddingY(4)).Children(func() {
						theme.Muted(di.Name)
						theme.Badge(di.Platform+" · "+theme.StatusCN(di.State), theme.StatusTone(di.State))
					})
				}
			})
		})
	})
}
