//! L3 领域纯展示组件：零 Store、零 RPC，仅纯 Props + 回调。
//!
//! 过渡期放在 `apps/desktop/src/widgets/`；未来可抽到独立 `workstation-ui-widgets` crate。

mod gate_approval_card;
mod timeline_user_card;

pub use gate_approval_card::{
    GateApprovalCardProps, GateChoiceVm, GateDisclosureChoiceVm, gate_approval_card,
    gate_prefix_chip,
};
pub use timeline_user_card::{TimelineUserCardProps, timeline_user_card};
