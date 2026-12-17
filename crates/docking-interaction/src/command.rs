//! 布局命令：交互层只产出数据，**不在本 crate 执行**。
//!
//! 执行由上层用 `docking_core` 的变更原语完成（`activate` / `split_leaf` /
//! `set_fraction` / `remove_tab` …），因此同一份交互逻辑可以脱离窗口做测试，
//! 也便于在上层插入撤销栈与 `Tree::validate`。

use docking_core::{ClosePolicy, NodeId, SurfaceId, TabId, Vec2};

use crate::hit_test::{DropTarget, SurfaceDropTarget};

/// 一条待执行的布局命令。
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Command {
    /// 激活某个叶子里的 tab。
    Activate {
        /// tab 所属叶子。
        leaf: NodeId,
        /// 要激活的 tab。
        tab: TabId,
    },
    /// 把 tab 移动到落点（并入叶子、拆分叶子，或浮出成窗口）。
    ///
    /// 落点为 [`DropTarget::Window`] 时表示该 tab 应被摘出主树、放进新窗口；
    /// 整叶浮动请直接用 [`Command::Float`]。
    Move {
        /// 被拖动的 tab。
        tab: TabId,
        /// 命中的落点。
        target: DropTarget,
    },
    /// 调整某个 split 第 `index` 个孩子的比例。
    Resize {
        /// 拥有分隔条的 split 节点。
        split: NodeId,
        /// 分隔条左侧（或上侧）孩子的下标。
        index: usize,
        /// 夹取后的新比例，位于 `0.0..=1.0`。
        fraction: f32,
    },
    /// 把整片叶子移动到落点（并入 / 拆分 / 根拆分，或浮出成窗口）。
    ///
    /// 拖起叶子 tab 条右侧的手柄区超过阈值后由状态机产出。
    MoveLeaf {
        /// 被拖动的叶子。
        leaf: NodeId,
        /// 命中的落点；[`DropTarget::Window`] 表示整叶浮出。
        target: DropTarget,
    },
    /// 把整片叶子浮出成窗口。
    Float {
        /// 要浮出的叶子。
        leaf: NodeId,
        /// 新窗口在 viewport 坐标系里的左上角。
        at: Vec2,
    },
    /// 关闭 tab。
    ///
    /// 本状态机不产出该命令，保留给上层的关闭按钮 / 快捷键。
    Close {
        /// 要关闭的 tab。
        tab: TabId,
    },
}

/// 多 surface 场景下的一条待执行命令。
///
/// 由 [`crate::apply::apply_space_command`] 统一映射到 [`crate::apply::apply_commands`]
/// 与 [`docking_core::DockSpace`] 的事务原语；渲染阶段只读，绝不直接改树或窗口状态。
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum SpaceCommand {
    /// 对主 surface 的树执行一条单树 [`Command`]（激活 / 同面移动 / 调整比例 / 关闭）。
    Main(Command),
    /// 把 tab 移到跨 surface 落点：主面内移动、浮出为新窗，或单 tab 浮窗回停主面。
    MoveTab {
        /// 被移动的 tab。
        tab: TabId,
        /// 跨 surface 落点。
        target: SurfaceDropTarget,
    },
    /// 把单个 tab 摘出并放进新的浮动窗口。
    FloatTab {
        /// 要摘出的 tab（可在主面或任一浮窗中）。
        tab: TabId,
        /// 新窗口左上角（逻辑点）。
        at: Vec2,
        /// 新窗口尺寸（逻辑点）。
        size: Vec2,
    },
    /// 把主 surface 的整片叶子摘出并放进新的浮动窗口。
    FloatLeaf {
        /// 主 surface 树中的叶子。
        leaf: NodeId,
        /// 新窗口左上角（逻辑点）。
        at: Vec2,
        /// 新窗口尺寸（逻辑点）。
        size: Vec2,
    },
    /// 跨 surface 移动整片叶子（合并、叶拆分、根拆分，或从浮窗浮出为新窗）。
    MoveLeaf {
        /// 被移动的叶子。
        leaf: NodeId,
        /// 源 surface；`None` 为主 surface。
        source: Option<SurfaceId>,
        /// 目标落点。
        target: SurfaceDropTarget,
    },
    /// 激活浮窗内某个叶子中的 tab。
    ActivateInFloating {
        /// 目标浮窗。
        surface: SurfaceId,
        /// tab 所属叶子。
        leaf: NodeId,
        /// 要激活的 tab。
        tab: TabId,
    },
    /// 关闭浮窗内的某个 tab。
    CloseFloatingTab {
        /// 目标浮窗。
        surface: SurfaceId,
        /// 要关闭的 tab。
        tab: TabId,
    },
    /// 调整浮窗内某个 split 的孩子比例。
    ResizeFloating {
        /// 目标浮窗。
        surface: SurfaceId,
        /// 拥有分隔条的 split 节点。
        split: NodeId,
        /// 分隔条左侧（或上侧）孩子的下标。
        index: usize,
        /// 夹取后的新比例。
        fraction: f32,
    },
    /// 把浮窗的全部内容回停到主 surface 的落点并销毁空壳。
    DockBackWindow {
        /// 被回停的浮窗。
        surface: SurfaceId,
        /// 目标必须是主 surface 的叶子落点（`Append` / `SplitOf`）。
        target: SurfaceDropTarget,
    },
    /// 按浮窗当前的 [`ClosePolicy`] 关闭浮窗。
    CloseFloating {
        /// 要关闭的浮窗。
        surface: SurfaceId,
    },
    /// 把浮窗置顶并获得焦点。
    BringToFront {
        /// 要置顶的浮窗。
        surface: SurfaceId,
    },
    /// 把焦点切回主 surface（不改变 `z_order`）。
    FocusMain,
    /// 更新浮窗的位置与尺寸（逻辑点，由平台层按工作区夹取）。
    SetWindowGeometry {
        /// 目标浮窗。
        surface: SurfaceId,
        /// 左上角（逻辑点）。
        pos: Vec2,
        /// 尺寸（逻辑点）。
        size: Vec2,
    },
    /// 重新显示被 `ClosePolicy::Hide` 隐藏的浮窗（置顶并聚焦）。
    ReopenFloating {
        /// 要恢复的浮窗。
        surface: SurfaceId,
    },
    /// 修改浮窗的关闭策略。
    SetClosePolicy {
        /// 目标浮窗。
        surface: SurfaceId,
        /// 新的关闭策略。
        policy: ClosePolicy,
    },
    /// 设置或取消浮窗的最小化状态。
    SetMinimized {
        /// 目标浮窗。
        surface: SurfaceId,
        /// 是否最小化。
        minimized: bool,
    },
}
