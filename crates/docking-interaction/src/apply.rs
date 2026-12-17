//! 命令执行器：把 [`Command`] 映射到 `docking_core` 的原子变更原语。
//!
//! 本模块只做「命令 → 树 / 空间」这一步，不渲染、不依赖 egui。每条命令都通过
//! `docking-core` 的事务原语执行，并在执行前按 `LeafPolicy` 再次校验（兜底防绕过）：
//! 违规返回 [`ApplyError::Restricted`] / [`SpaceApplyError::Restricted`]，树与空间
//! 完全不变。

use std::fmt;

use docking_core::{
    Axis, ClosePolicy, DockSpace, LeafPolicy, Node, NodeId, SurfaceError, SurfaceId, TabId, Tree,
    TreeError, Vec2, WindowState,
};

use crate::command::{Command, SpaceCommand};
use crate::hit_test::{DropTarget, Side, SurfaceDropTarget};

/// 一条命令成功执行后的效果。
#[derive(Clone, PartialEq, Debug)]
pub enum ApplyEffect {
    /// 命令已生效，没有额外副作用需要上报。
    Applied,
    /// tab 已从树中移除（最后一个 tab 被关闭时可能使树变空）。
    Closed {
        /// 被关闭的 tab。
        tab: TabId,
    },
    /// 需要在单树之外创建一个浮窗；主树已经摘出这些 tabs。
    FloatRequested {
        /// 要放进新浮窗的 tabs（保持叶子内顺序）。
        tabs: Vec<TabId>,
        /// 新窗口在 viewport 坐标系里的左上角。
        at: Vec2,
    },
}

/// [`apply_command`] / [`apply_commands`] 的失败原因。
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum ApplyError {
    /// `docking-core` 原语拒绝了本次变更；树未被修改。
    Tree(TreeError),
    /// [`Command::Activate`] 指定的 tab 不在指定的叶子里。
    TabNotInLeaf {
        /// 命令声明的叶子。
        leaf: NodeId,
        /// 命令声明的 tab。
        tab: TabId,
    },
    /// 目标叶子 / 源叶子的 `LeafPolicy` 禁止了本次操作；树未被修改。
    Restricted,
}

impl From<TreeError> for ApplyError {
    fn from(error: TreeError) -> Self {
        match error {
            TreeError::OperationForbidden { .. } => Self::Restricted,
            other => Self::Tree(other),
        }
    }
}

impl fmt::Display for ApplyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ApplyError::Tree(error) => write!(formatter, "{error}"),
            ApplyError::TabNotInLeaf { leaf, tab } => {
                write!(formatter, "tab {tab:?} does not belong to leaf {leaf:?}")
            }
            ApplyError::Restricted => {
                write!(formatter, "operation restricted by leaf policy")
            }
        }
    }
}

impl std::error::Error for ApplyError {}

/// 执行一条单树命令（含 `LeafPolicy` 兜底校验）。
///
/// # Errors
///
/// 返回 [`ApplyError::Tree`] 包装的 [`TreeError`]、[`ApplyError::TabNotInLeaf`] 或
/// 策略违规时的 [`ApplyError::Restricted`]。失败时树完全不变（包括 `revision`）。
pub fn apply_command(tree: &mut Tree, cmd: Command) -> Result<ApplyEffect, ApplyError> {
    match cmd {
        Command::Activate { leaf, tab } => apply_activate(tree, leaf, tab),
        Command::Move { tab, target } => {
            check_single_move_policy(tree, tab, target)?;
            apply_move(tree, tab, target)
        }
        Command::MoveLeaf { leaf, target } => {
            check_single_move_leaf_policy(tree, leaf, target)?;
            apply_move_leaf(tree, leaf, target)
        }
        Command::Resize {
            split,
            index,
            fraction,
        } => {
            tree.set_fraction(split, index, fraction)?;
            Ok(ApplyEffect::Applied)
        }
        Command::Float { leaf, at } => {
            if let Some(policy) = tree.leaf_policy(leaf) {
                if !policy.allows_float() {
                    return Err(ApplyError::Restricted);
                }
            }
            let tabs = tree.extract_leaf(leaf)?;
            Ok(ApplyEffect::FloatRequested { tabs, at })
        }
        Command::Close { tab } => {
            tree.remove_tab(tab)?;
            Ok(ApplyEffect::Closed { tab })
        }
    }
}

/// 按顺序执行一组命令，返回与命令一一对应的效果。
pub fn apply_commands(tree: &mut Tree, cmds: &[Command]) -> Result<Vec<ApplyEffect>, ApplyError> {
    let mut effects = Vec::with_capacity(cmds.len());
    for cmd in cmds {
        effects.push(apply_command(tree, *cmd)?);
    }
    Ok(effects)
}

fn apply_activate(tree: &mut Tree, leaf: NodeId, tab: TabId) -> Result<ApplyEffect, ApplyError> {
    match tree.node(leaf) {
        None => return Err(TreeError::NodeNotFound { node: leaf }.into()),
        Some(Node::Split { .. }) => return Err(TreeError::NotALeaf { node: leaf }.into()),
        Some(Node::Leaf { tabs, .. }) => {
            if !tabs.contains(&tab) {
                return Err(ApplyError::TabNotInLeaf { leaf, tab });
            }
        }
    }
    tree.activate(tab)?;
    Ok(ApplyEffect::Applied)
}

fn check_single_move_policy(tree: &Tree, tab: TabId, target: DropTarget) -> Result<(), ApplyError> {
    let Some((source_leaf, _)) = tree.find_tab(tab) else {
        return Ok(());
    };
    let Some(source_policy) = tree.leaf_policy(source_leaf) else {
        return Ok(());
    };
    match target {
        DropTarget::Append { leaf } => {
            if leaf == source_leaf {
                return Ok(());
            }
            if !source_policy.allows_relocate() {
                return Err(ApplyError::Restricted);
            }
            if let Some(target_policy) = tree.leaf_policy(leaf) {
                if !target_policy.allows_append() {
                    return Err(ApplyError::Restricted);
                }
            }
        }
        DropTarget::SplitOf { leaf, .. } => {
            if !source_policy.allows_relocate() {
                return Err(ApplyError::Restricted);
            }
            if let Some(target_policy) = tree.leaf_policy(leaf) {
                if !target_policy.allows_split() {
                    return Err(ApplyError::Restricted);
                }
            }
        }
        DropTarget::RootSplit { .. } => {
            if !source_policy.allows_relocate() {
                return Err(ApplyError::Restricted);
            }
        }
        DropTarget::Window { .. } => {
            if !source_policy.allows_float() {
                return Err(ApplyError::Restricted);
            }
        }
    }
    Ok(())
}

fn check_single_move_leaf_policy(
    tree: &Tree,
    leaf: NodeId,
    target: DropTarget,
) -> Result<(), ApplyError> {
    let Some(source_policy) = tree.leaf_policy(leaf) else {
        return Ok(());
    };
    match target {
        DropTarget::Append { leaf: dst } => {
            if dst == leaf {
                return Ok(());
            }
            if !source_policy.allows_relocate() {
                return Err(ApplyError::Restricted);
            }
            if let Some(target_policy) = tree.leaf_policy(dst) {
                if !target_policy.allows_append() {
                    return Err(ApplyError::Restricted);
                }
            }
        }
        DropTarget::SplitOf { leaf: dst, .. } => {
            if dst == leaf {
                return Ok(());
            }
            if !source_policy.allows_relocate() {
                return Err(ApplyError::Restricted);
            }
            if let Some(target_policy) = tree.leaf_policy(dst) {
                if !target_policy.allows_split() {
                    return Err(ApplyError::Restricted);
                }
            }
        }
        DropTarget::RootSplit { .. } => {
            if !source_policy.allows_relocate() {
                return Err(ApplyError::Restricted);
            }
        }
        DropTarget::Window { .. } => {
            if !source_policy.allows_float() {
                return Err(ApplyError::Restricted);
            }
        }
    }
    Ok(())
}

fn apply_move(tree: &mut Tree, tab: TabId, target: DropTarget) -> Result<ApplyEffect, ApplyError> {
    match target {
        DropTarget::Append { leaf } => {
            tree.move_tab_to_leaf(tab, leaf)?;
            Ok(ApplyEffect::Applied)
        }
        DropTarget::SplitOf { leaf, side } => {
            let (axis, insert_before) = side_to_axis_insert(side);
            tree.move_tab_to_split(tab, leaf, axis, insert_before)?;
            Ok(ApplyEffect::Applied)
        }
        DropTarget::RootSplit { side } => {
            let (axis, insert_before) = side_to_axis_insert(side);
            tree.move_tab_to_root_split(tab, axis, insert_before)?;
            Ok(ApplyEffect::Applied)
        }
        DropTarget::Window { at } => {
            tree.remove_tab(tab)?;
            Ok(ApplyEffect::FloatRequested {
                tabs: vec![tab],
                at: at.finite(),
            })
        }
    }
}

fn apply_move_leaf(
    tree: &mut Tree,
    leaf: NodeId,
    target: DropTarget,
) -> Result<ApplyEffect, ApplyError> {
    match target {
        DropTarget::Append { leaf: dst } => {
            tree.move_leaf_to_leaf(leaf, dst)?;
            Ok(ApplyEffect::Applied)
        }
        DropTarget::SplitOf { leaf: dst, side } => {
            let (axis, insert_before) = side_to_axis_insert(side);
            tree.move_leaf_to_split(leaf, dst, axis, insert_before)?;
            Ok(ApplyEffect::Applied)
        }
        DropTarget::RootSplit { side } => {
            let (axis, insert_before) = side_to_axis_insert(side);
            tree.move_leaf_to_root_split(leaf, axis, insert_before)?;
            Ok(ApplyEffect::Applied)
        }
        DropTarget::Window { at } => {
            let tabs = match tree.node(leaf) {
                None => return Err(TreeError::NodeNotFound { node: leaf }.into()),
                Some(Node::Split { .. }) => return Err(TreeError::NotALeaf { node: leaf }.into()),
                Some(Node::Leaf { tabs, .. }) => tabs.clone(),
            };
            tree.extract_leaf(leaf)?;
            Ok(ApplyEffect::FloatRequested {
                tabs,
                at: at.finite(),
            })
        }
    }
}

/// `Side` 到 `(axis, insert_before)` 的固定映射。
fn side_to_axis_insert(side: Side) -> (Axis, bool) {
    match side {
        Side::Top => (Axis::Vertical, true),
        Side::Bottom => (Axis::Vertical, false),
        Side::Left => (Axis::Horizontal, true),
        Side::Right => (Axis::Horizontal, false),
    }
}

/// 一条 [`SpaceCommand`] 成功执行后的效果。
#[derive(Clone, PartialEq, Debug)]
pub enum SpaceApplyEffect {
    /// 主 surface 上的单树命令已生效，携带其 [`ApplyEffect`]。
    Main(ApplyEffect),
    /// 摘出成功并创建了新的浮动 surface。
    FloatingCreated {
        /// 新浮窗 id。
        surface: SurfaceId,
        /// 放进新浮窗的 tabs（保持原有顺序）。
        tabs: Vec<TabId>,
    },
    /// 整窗回停成功，源浮窗外壳已由核心层销毁。
    WindowDockedBack {
        /// 被回停并销毁的浮窗 id。
        surface: SurfaceId,
        /// 承载回停内容的叶子（`Append` 时是目标叶子，`SplitOf` / `RootSplit` 时是新叶子）。
        target_leaf: NodeId,
    },
    /// 浮窗按 [`ClosePolicy`] 关闭；`destroyed` 为 `true` 表示外壳已不存在。
    FloatingClosed {
        /// 被关闭的浮窗 id。
        surface: SurfaceId,
        /// 关闭时生效的策略。
        policy: ClosePolicy,
        /// 外壳是否已被销毁（`Hide` 为 `false`，其余为 `true`）。
        destroyed: bool,
    },
    /// 隐藏的浮窗被重新显示并置顶。
    FloatingReopened {
        /// 被恢复的浮窗 id。
        surface: SurfaceId,
    },
    /// 焦点发生变化（`None` 表示焦点在主 surface）。
    FocusChanged {
        /// 新的焦点浮窗。
        focused: Option<SurfaceId>,
    },
    /// 几何 / 策略 / 最小化 / 跨面 tab 或整叶移动 / 浮窗内操作已更新。
    Updated,
}

/// [`apply_space_command`] / [`apply_space_commands`] 的失败原因。
#[derive(Clone, PartialEq, Debug)]
pub enum SpaceApplyError {
    /// 主 surface 的单树命令失败；主树未被修改。
    Command(ApplyError),
    /// `DockSpace` 原语失败；空间状态未被修改。
    Surface(SurfaceError),
    /// 目标操作需要把 tab 并入已有浮窗或从多 tab 浮窗拆出单个 tab，
    /// 核心层当前公开 API 不提供这类变更，失败时空间状态不变。
    UnsupportedCrossSurfaceMove {
        /// 被移动的 tab。
        tab: TabId,
        /// 请求的落点。
        target: SurfaceDropTarget,
    },
    /// 回停目标不是可停靠落点。
    InvalidDockTarget {
        /// 非法的落点。
        target: SurfaceDropTarget,
    },
    /// [`SpaceCommand::Main`] 收到了会摘出内容但不创建浮窗的单树命令。
    UnsupportedMainCommand {
        /// 被拒绝的命令。
        command: Command,
    },
    /// `LeafPolicy` 兜底校验拒绝；空间与树完全未修改。
    Restricted,
}

impl From<ApplyError> for SpaceApplyError {
    fn from(error: ApplyError) -> Self {
        Self::Command(error)
    }
}

impl From<SurfaceError> for SpaceApplyError {
    fn from(error: SurfaceError) -> Self {
        match error {
            SurfaceError::Tree(TreeError::OperationForbidden { .. }) => Self::Restricted,
            other => Self::Surface(other),
        }
    }
}

impl From<TreeError> for SpaceApplyError {
    fn from(error: TreeError) -> Self {
        match error {
            TreeError::OperationForbidden { .. } => Self::Restricted,
            other => Self::Surface(SurfaceError::Tree(other)),
        }
    }
}

impl fmt::Display for SpaceApplyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SpaceApplyError::Command(error) => write!(formatter, "{error}"),
            SpaceApplyError::Surface(error) => write!(formatter, "{error}"),
            SpaceApplyError::UnsupportedCrossSurfaceMove { tab, target } => write!(
                formatter,
                "cross-surface move of tab {tab:?} to {target:?} is not supported by the core API"
            ),
            SpaceApplyError::InvalidDockTarget { target } => {
                write!(formatter, "invalid dock target: {target:?}")
            }
            SpaceApplyError::UnsupportedMainCommand { command } => write!(
                formatter,
                "main-surface command {command:?} would detach content without creating a floating window"
            ),
            SpaceApplyError::Restricted => {
                write!(formatter, "operation restricted by leaf policy")
            }
        }
    }
}

impl std::error::Error for SpaceApplyError {}

/// 执行一条多 surface 命令。
///
/// 跨面单 tab / 整叶 / 整窗的停靠、浮窗内 tab 激活 / 关闭与分隔条调整全部映射到
/// `docking-core` 的事务原语；任何 `LeafPolicy` 违规返回
/// [`SpaceApplyError::Restricted`] 且不修改空间。
///
/// # Errors
///
/// 见 [`SpaceApplyError`]；失败时 `space`（含全部树、浮窗表、`z_order` 与焦点）
/// 与调用前一致。
pub fn apply_space_command(
    space: &mut DockSpace,
    command: SpaceCommand,
) -> Result<SpaceApplyEffect, SpaceApplyError> {
    match command {
        SpaceCommand::Main(command) => {
            if matches!(
                command,
                Command::Float { .. }
                    | Command::Move {
                        target: DropTarget::Window { .. },
                        ..
                    }
                    | Command::MoveLeaf {
                        target: DropTarget::Window { .. },
                        ..
                    }
            ) {
                return Err(SpaceApplyError::UnsupportedMainCommand { command });
            }
            let effect = apply_command(space.main_mut(), command).map_err(SpaceApplyError::from)?;
            Ok(SpaceApplyEffect::Main(effect))
        }
        SpaceCommand::MoveTab { tab, target } => apply_space_move_tab(space, tab, target),
        SpaceCommand::FloatTab { tab, at, size } => {
            check_space_tab_float_policy(space, tab)?;
            let window = WindowState::new(at, size);
            let surface = space.tear_out_tab(tab, window)?;
            Ok(SpaceApplyEffect::FloatingCreated {
                surface,
                tabs: vec![tab],
            })
        }
        SpaceCommand::FloatLeaf { leaf, at, size } => {
            check_space_leaf_float_policy(space, None, leaf)?;
            let tabs = match space.main().node(leaf) {
                None => {
                    return Err(SurfaceError::Tree(TreeError::NodeNotFound { node: leaf }).into())
                }
                Some(Node::Split { .. }) => {
                    return Err(SurfaceError::Tree(TreeError::NotALeaf { node: leaf }).into())
                }
                Some(Node::Leaf { tabs, .. }) => tabs.clone(),
            };
            let window = WindowState::new(at, size);
            let surface = space.tear_out_leaf(leaf, window)?;
            Ok(SpaceApplyEffect::FloatingCreated { surface, tabs })
        }
        SpaceCommand::MoveLeaf {
            leaf,
            source,
            target,
        } => apply_space_move_leaf(space, leaf, source, target),
        SpaceCommand::ActivateInFloating { surface, leaf, tab } => {
            space.activate_in_floating(surface, leaf, tab)?;
            Ok(SpaceApplyEffect::Updated)
        }
        SpaceCommand::CloseFloatingTab { surface, tab } => {
            space.remove_tab_in_floating(surface, tab)?;
            Ok(SpaceApplyEffect::Updated)
        }
        SpaceCommand::ResizeFloating {
            surface,
            split,
            index,
            fraction,
        } => {
            space.set_fraction_in_floating(surface, split, index, fraction)?;
            Ok(SpaceApplyEffect::Updated)
        }
        SpaceCommand::DockBackWindow { surface, target } => {
            apply_space_dock_back(space, surface, target)
        }
        SpaceCommand::CloseFloating { surface } => {
            let policy = space
                .floating(surface)
                .ok_or(SurfaceError::SurfaceNotFound { surface })?
                .window()
                .close_policy;
            space.close_floating(surface)?;
            let destroyed = space.floating(surface).is_none();
            Ok(SpaceApplyEffect::FloatingClosed {
                surface,
                policy,
                destroyed,
            })
        }
        SpaceCommand::BringToFront { surface } => {
            space.bring_to_front(surface)?;
            Ok(SpaceApplyEffect::FocusChanged {
                focused: Some(surface),
            })
        }
        SpaceCommand::FocusMain => {
            space.focus_main();
            Ok(SpaceApplyEffect::FocusChanged { focused: None })
        }
        SpaceCommand::SetWindowGeometry { surface, pos, size } => {
            space.set_window_geometry(surface, pos, size)?;
            Ok(SpaceApplyEffect::Updated)
        }
        SpaceCommand::ReopenFloating { surface } => {
            space.reopen_floating(surface)?;
            Ok(SpaceApplyEffect::FloatingReopened { surface })
        }
        SpaceCommand::SetClosePolicy { surface, policy } => {
            space.set_close_policy(surface, policy)?;
            Ok(SpaceApplyEffect::Updated)
        }
        SpaceCommand::SetMinimized { surface, minimized } => {
            space.set_minimized(surface, minimized)?;
            Ok(SpaceApplyEffect::Updated)
        }
    }
}

/// 按顺序执行一组多 surface 命令，返回与命令一一对应的效果。
pub fn apply_space_commands(
    space: &mut DockSpace,
    commands: &[SpaceCommand],
) -> Result<Vec<SpaceApplyEffect>, SpaceApplyError> {
    let mut effects = Vec::with_capacity(commands.len());
    for command in commands {
        effects.push(apply_space_command(space, *command)?);
    }
    Ok(effects)
}

/// 在空间中定位 `tab`：返回 `(所属 surface, 叶子, 是否单 tab 浮窗)`。
fn locate_tab_owner(space: &DockSpace, tab: TabId) -> Option<(Option<SurfaceId>, NodeId, bool)> {
    if let Some((leaf, _)) = space.main().find_tab(tab) {
        return Some((None, leaf, false));
    }
    for id in space.floating_ids_by_z_order() {
        let Some(surface) = space.floating(id) else {
            continue;
        };
        if let Some((leaf, _)) = surface.tree().find_tab(tab) {
            // 只有整棵浮窗树仅含 1 个 tab 时，拖回主面才是整窗回停；多叶 / 多 tab
            // 浮窗中每叶只有一个 tab 也必须走单 tab 摘出。
            let single = surface.tree().tab_count() == 1;
            return Some((Some(id), leaf, single));
        }
    }
    None
}

fn policy_of(space: &DockSpace, surface: Option<SurfaceId>, leaf: NodeId) -> Option<LeafPolicy> {
    space.leaf_policy(surface, leaf)
}

fn check_space_tab_float_policy(space: &DockSpace, tab: TabId) -> Result<(), SpaceApplyError> {
    let Some((source, leaf, _)) = locate_tab_owner(space, tab) else {
        return Ok(());
    };
    let Some(policy) = policy_of(space, source, leaf) else {
        return Ok(());
    };
    if !policy.allows_float() {
        return Err(SpaceApplyError::Restricted);
    }
    Ok(())
}

fn check_space_leaf_float_policy(
    space: &DockSpace,
    source: Option<SurfaceId>,
    leaf: NodeId,
) -> Result<(), SpaceApplyError> {
    let Some(policy) = policy_of(space, source, leaf) else {
        return Ok(());
    };
    if !policy.allows_float() {
        return Err(SpaceApplyError::Restricted);
    }
    Ok(())
}

/// 校验跨 surface 的单个 tab 落点策略。
#[allow(clippy::too_many_arguments)]
fn check_space_target_policy(
    space: &DockSpace,
    source_surface: Option<SurfaceId>,
    source_leaf: NodeId,
    source_policy: LeafPolicy,
    target_surface: Option<SurfaceId>,
    target: DropTarget,
) -> Result<(), SpaceApplyError> {
    match target {
        DropTarget::Window { .. } => {
            if !source_policy.allows_float() {
                return Err(SpaceApplyError::Restricted);
            }
        }
        DropTarget::Append { leaf } => {
            if source_surface == target_surface && source_leaf == leaf {
                return Ok(());
            }
            if !source_policy.allows_relocate() {
                return Err(SpaceApplyError::Restricted);
            }
            if let Some(policy) = policy_of(space, target_surface, leaf) {
                if !policy.allows_append() {
                    return Err(SpaceApplyError::Restricted);
                }
            }
        }
        DropTarget::SplitOf { leaf, .. } => {
            if !source_policy.allows_relocate() {
                return Err(SpaceApplyError::Restricted);
            }
            if let Some(policy) = policy_of(space, target_surface, leaf) {
                if !policy.allows_split() {
                    return Err(SpaceApplyError::Restricted);
                }
            }
        }
        DropTarget::RootSplit { .. } => {
            if !source_policy.allows_relocate() {
                return Err(SpaceApplyError::Restricted);
            }
        }
    }
    Ok(())
}

fn check_space_move_tab_policy(
    space: &DockSpace,
    tab: TabId,
    target: SurfaceDropTarget,
) -> Result<(), SpaceApplyError> {
    let Some((source_surface, source_leaf, _)) = locate_tab_owner(space, tab) else {
        return Ok(());
    };
    let Some(source_policy) = policy_of(space, source_surface, source_leaf) else {
        return Ok(());
    };
    match target {
        SurfaceDropTarget::Float { .. } => {
            if !source_policy.allows_float() {
                return Err(SpaceApplyError::Restricted);
            }
        }
        SurfaceDropTarget::Main(drop) => {
            check_space_target_policy(
                space,
                source_surface,
                source_leaf,
                source_policy,
                None,
                drop,
            )?;
        }
        SurfaceDropTarget::Floating {
            surface,
            target: drop,
        } => {
            check_space_target_policy(
                space,
                source_surface,
                source_leaf,
                source_policy,
                Some(surface),
                drop,
            )?;
        }
    }
    Ok(())
}

fn check_space_move_leaf_policy(
    space: &DockSpace,
    leaf: NodeId,
    source: Option<SurfaceId>,
    target: SurfaceDropTarget,
) -> Result<(), SpaceApplyError> {
    let Some(source_policy) = policy_of(space, source, leaf) else {
        return Ok(());
    };
    match target {
        SurfaceDropTarget::Float { .. } => {
            if !source_policy.allows_float() {
                return Err(SpaceApplyError::Restricted);
            }
        }
        SurfaceDropTarget::Main(drop) => {
            check_leaf_target_policy(space, source, leaf, source_policy, None, drop)?;
        }
        SurfaceDropTarget::Floating {
            surface,
            target: drop,
        } => {
            check_leaf_target_policy(space, source, leaf, source_policy, Some(surface), drop)?;
        }
    }
    Ok(())
}

fn check_leaf_target_policy(
    space: &DockSpace,
    source_surface: Option<SurfaceId>,
    source_leaf: NodeId,
    source_policy: LeafPolicy,
    target_surface: Option<SurfaceId>,
    target: DropTarget,
) -> Result<(), SpaceApplyError> {
    match target {
        DropTarget::Window { .. } => {
            if !source_policy.allows_float() {
                return Err(SpaceApplyError::Restricted);
            }
        }
        DropTarget::Append { leaf } => {
            if source_surface == target_surface && source_leaf == leaf {
                return Ok(());
            }
            if !source_policy.allows_relocate() {
                return Err(SpaceApplyError::Restricted);
            }
            if let Some(policy) = policy_of(space, target_surface, leaf) {
                if !policy.allows_append() {
                    return Err(SpaceApplyError::Restricted);
                }
            }
        }
        DropTarget::SplitOf { leaf, .. } => {
            if source_surface == target_surface && source_leaf == leaf {
                return Ok(());
            }
            if !source_policy.allows_relocate() {
                return Err(SpaceApplyError::Restricted);
            }
            if let Some(policy) = policy_of(space, target_surface, leaf) {
                if !policy.allows_split() {
                    return Err(SpaceApplyError::Restricted);
                }
            }
        }
        DropTarget::RootSplit { .. } => {
            if !source_policy.allows_relocate() {
                return Err(SpaceApplyError::Restricted);
            }
        }
    }
    Ok(())
}

fn apply_space_move_tab(
    space: &mut DockSpace,
    tab: TabId,
    target: SurfaceDropTarget,
) -> Result<SpaceApplyEffect, SpaceApplyError> {
    let Some((source, _source_leaf, single_tab)) = locate_tab_owner(space, tab) else {
        return Err(SurfaceError::Tree(TreeError::TabNotFound { tab }).into());
    };
    check_space_move_tab_policy(space, tab, target)?;

    match target {
        SurfaceDropTarget::Float { at } => {
            let window = WindowState::new(at, WindowState::default().size);
            let surface = space.tear_out_tab(tab, window)?;
            Ok(SpaceApplyEffect::FloatingCreated {
                surface,
                tabs: vec![tab],
            })
        }
        SurfaceDropTarget::Main(drop) => {
            if let DropTarget::Window { at } = drop {
                let window = WindowState::new(at, WindowState::default().size);
                let surface = space.tear_out_tab(tab, window)?;
                return Ok(SpaceApplyEffect::FloatingCreated {
                    surface,
                    tabs: vec![tab],
                });
            }
            match source {
                None => {
                    let effect =
                        apply_command(space.main_mut(), Command::Move { tab, target: drop })
                            .map_err(SpaceApplyError::from)?;
                    Ok(SpaceApplyEffect::Main(effect))
                }
                Some(surface) => {
                    if single_tab {
                        // 单 tab 浮窗回停：保持既有 WindowDockedBack 效果。
                        return apply_space_dock_back(
                            space,
                            surface,
                            SurfaceDropTarget::Main(drop),
                        );
                    }
                    match drop {
                        DropTarget::Append { leaf } => {
                            move_tab_floating_to_main_leaf(space, tab, leaf)?;
                        }
                        DropTarget::SplitOf { leaf, side } => {
                            let (axis, insert_before) = side_to_axis_insert(side);
                            move_tab_floating_to_main_split(space, tab, leaf, axis, insert_before)?;
                        }
                        DropTarget::RootSplit { side } => {
                            let (axis, insert_before) = side_to_axis_insert(side);
                            space.move_tab_to_surface_root_split(tab, None, axis, insert_before)?;
                        }
                        DropTarget::Window { .. } => {
                            return Err(SpaceApplyError::Surface(SurfaceError::InvalidState(
                                "window target must be handled before main dock target",
                            )))
                        }
                    }
                    Ok(SpaceApplyEffect::Updated)
                }
            }
        }
        SurfaceDropTarget::Floating {
            surface: dst,
            target: drop,
        } => match drop {
            DropTarget::Append { leaf } => {
                space.move_tab_to_floating_leaf(tab, dst, leaf)?;
                Ok(SpaceApplyEffect::Updated)
            }
            DropTarget::SplitOf { leaf, side } => {
                let (axis, insert_before) = side_to_axis_insert(side);
                space.move_tab_to_floating_split(tab, dst, leaf, axis, insert_before)?;
                Ok(SpaceApplyEffect::Updated)
            }
            DropTarget::RootSplit { side } => {
                let (axis, insert_before) = side_to_axis_insert(side);
                space.move_tab_to_surface_root_split(tab, Some(dst), axis, insert_before)?;
                Ok(SpaceApplyEffect::Updated)
            }
            DropTarget::Window { at } => {
                let window = WindowState::new(at, WindowState::default().size);
                let new_surface = space.tear_out_tab(tab, window)?;
                Ok(SpaceApplyEffect::FloatingCreated {
                    surface: new_surface,
                    tabs: vec![tab],
                })
            }
        },
    }
}

/// 把多 tab 浮窗中的单个 tab 并入主 surface 的目标叶子。
///
/// `docking-core` 当前只公开了 `move_tab_to_floating_leaf`（目标必须是浮窗 id）
/// 与 `move_tab_to_surface_root_split`；这里先用根拆分把 tab 摘到主树的新叶，
/// 再借 `move_leaf_to_surface_leaf` 把该叶并入目标叶，等价于跨面 Append。
fn ensure_main_leaf(space: &DockSpace, leaf: NodeId) -> Result<(), SpaceApplyError> {
    match space.main().node(leaf) {
        None => Err(SurfaceError::Tree(TreeError::NodeNotFound { node: leaf }).into()),
        Some(Node::Split { .. }) => {
            Err(SurfaceError::Tree(TreeError::NotALeaf { node: leaf }).into())
        }
        Some(Node::Leaf { .. }) => Ok(()),
    }
}

fn move_tab_floating_to_main_leaf(
    space: &mut DockSpace,
    tab: TabId,
    target_leaf: NodeId,
) -> Result<(), SpaceApplyError> {
    // 组合原语不是单事务：先校验目标叶与策略，确保后续步骤不会失败。
    ensure_main_leaf(space, target_leaf)?;
    let new_leaf = space.move_tab_to_surface_root_split(tab, None, Axis::Vertical, false)?;
    space
        .move_leaf_to_surface_leaf(None, new_leaf, None, target_leaf)
        .map_err(SpaceApplyError::from)
}

/// 把多 tab 浮窗中的单个 tab 放到主 surface 目标叶子旁的新叶。
fn move_tab_floating_to_main_split(
    space: &mut DockSpace,
    tab: TabId,
    target_leaf: NodeId,
    axis: Axis,
    insert_before: bool,
) -> Result<(), SpaceApplyError> {
    // 组合原语不是单事务：先校验目标叶与策略，确保后续步骤不会失败。
    ensure_main_leaf(space, target_leaf)?;
    let new_leaf = space.move_tab_to_surface_root_split(tab, None, Axis::Vertical, false)?;
    space
        .move_leaf_to_surface_split(None, new_leaf, None, target_leaf, axis, insert_before)
        .map(|_| ())
        .map_err(SpaceApplyError::from)
}

fn apply_space_move_leaf(
    space: &mut DockSpace,
    leaf: NodeId,
    source: Option<SurfaceId>,
    target: SurfaceDropTarget,
) -> Result<SpaceApplyEffect, SpaceApplyError> {
    // 源 surface 必须存在。
    if let Some(id) = source {
        if space.floating(id).is_none() {
            return Err(SurfaceError::SurfaceNotFound { surface: id }.into());
        }
    }
    check_space_move_leaf_policy(space, leaf, source, target)?;
    match target {
        SurfaceDropTarget::Float { at } => float_space_leaf(space, leaf, source, at),
        SurfaceDropTarget::Main(drop) => match drop {
            DropTarget::Append { leaf: dst } => {
                space.move_leaf_to_surface_leaf(source, leaf, None, dst)?;
                Ok(SpaceApplyEffect::Updated)
            }
            DropTarget::SplitOf { leaf: dst, side } => {
                let (axis, insert_before) = side_to_axis_insert(side);
                space.move_leaf_to_surface_split(source, leaf, None, dst, axis, insert_before)?;
                Ok(SpaceApplyEffect::Updated)
            }
            DropTarget::RootSplit { side } => {
                let (axis, insert_before) = side_to_axis_insert(side);
                space.move_leaf_to_surface_root_split(source, leaf, None, axis, insert_before)?;
                Ok(SpaceApplyEffect::Updated)
            }
            DropTarget::Window { at } => float_space_leaf(space, leaf, source, at),
        },
        SurfaceDropTarget::Floating {
            surface: dst,
            target: drop,
        } => match drop {
            DropTarget::Append { leaf: target_leaf } => {
                space.move_leaf_to_surface_leaf(source, leaf, Some(dst), target_leaf)?;
                Ok(SpaceApplyEffect::Updated)
            }
            DropTarget::SplitOf {
                leaf: target_leaf,
                side,
            } => {
                let (axis, insert_before) = side_to_axis_insert(side);
                space.move_leaf_to_surface_split(
                    source,
                    leaf,
                    Some(dst),
                    target_leaf,
                    axis,
                    insert_before,
                )?;
                Ok(SpaceApplyEffect::Updated)
            }
            DropTarget::RootSplit { side } => {
                let (axis, insert_before) = side_to_axis_insert(side);
                space.move_leaf_to_surface_root_split(
                    source,
                    leaf,
                    Some(dst),
                    axis,
                    insert_before,
                )?;
                Ok(SpaceApplyEffect::Updated)
            }
            DropTarget::Window { .. } => Err(SpaceApplyError::Surface(SurfaceError::InvalidState(
                "leaf window target must use a Float drop target",
            ))),
        },
    }
}

/// 把整片叶子浮出成新窗：主树走核心 `tear_out_leaf`；浮窗走公开原语组合，
/// 保持源叶 tabs 顺序、active 与 `LeafPolicy`。
fn float_space_leaf(
    space: &mut DockSpace,
    leaf: NodeId,
    source: Option<SurfaceId>,
    at: Vec2,
) -> Result<SpaceApplyEffect, SpaceApplyError> {
    let window = WindowState::new(at, WindowState::default().size);
    if let Some(source_id) = source {
        // 组合原语不是单事务：在第一次 tear_out_tab 之前完整校验源浮窗、源叶、
        // 策略与 tabs 非空；之后每步只操作仍有效的新浮窗且只剩不会失败的路径。
        let (tabs, active, policy) = match space
            .floating(source_id)
            .ok_or(SurfaceError::SurfaceNotFound { surface: source_id })?
            .tree()
            .node(leaf)
        {
            None => return Err(SurfaceError::Tree(TreeError::NodeNotFound { node: leaf }).into()),
            Some(Node::Split { .. }) => {
                return Err(SurfaceError::Tree(TreeError::NotALeaf { node: leaf }).into())
            }
            Some(Node::Leaf {
                tabs,
                active,
                policy,
            }) => (tabs.clone(), *active, *policy),
        };
        let Some((first, rest)) = tabs.split_first() else {
            return Err(SpaceApplyError::Surface(SurfaceError::InvalidState(
                "floating leaf has no tabs",
            )));
        };
        let new_surface = space.tear_out_tab(*first, window)?;
        let new_leaf = space
            .floating(new_surface)
            .and_then(|surface| surface.tree().root())
            .ok_or(SpaceApplyError::Surface(SurfaceError::InvalidState(
                "new floating surface has no leaf",
            )))?;
        for tab in rest {
            space.move_tab_to_floating_leaf(*tab, new_surface, new_leaf)?;
        }
        if let Some(active_tab) = tabs.get(active) {
            space.activate_in_floating(new_surface, new_leaf, *active_tab)?;
        }
        space.set_leaf_policy(Some(new_surface), new_leaf, policy)?;
        return Ok(SpaceApplyEffect::FloatingCreated {
            surface: new_surface,
            tabs,
        });
    }
    let tabs = match space.main().node(leaf) {
        None => return Err(SurfaceError::Tree(TreeError::NodeNotFound { node: leaf }).into()),
        Some(Node::Split { .. }) => {
            return Err(SurfaceError::Tree(TreeError::NotALeaf { node: leaf }).into())
        }
        Some(Node::Leaf { tabs, .. }) => tabs.clone(),
    };
    let surface = space.tear_out_leaf(leaf, window)?;
    Ok(SpaceApplyEffect::FloatingCreated { surface, tabs })
}

fn apply_space_dock_back(
    space: &mut DockSpace,
    surface: SurfaceId,
    target: SurfaceDropTarget,
) -> Result<SpaceApplyEffect, SpaceApplyError> {
    let Some(floating) = space.floating(surface) else {
        return Err(SurfaceError::SurfaceNotFound { surface }.into());
    };
    // 源浮窗含 StayInLeaf / Locked 时禁止合并（仍可移动位置）。
    for (leaf, node) in floating.tree().iter_leaves() {
        if let Node::Leaf { policy, .. } = node {
            if !policy.allows_relocate() {
                let _ = leaf;
                return Err(SpaceApplyError::Restricted);
            }
        }
    }

    match target {
        SurfaceDropTarget::Main(drop) => match drop {
            DropTarget::Append { leaf } => {
                if let Some(policy) = policy_of(space, None, leaf) {
                    if !policy.allows_append() {
                        return Err(SpaceApplyError::Restricted);
                    }
                }
                space.dock_back_to_leaf(surface, leaf)?;
                Ok(SpaceApplyEffect::WindowDockedBack {
                    surface,
                    target_leaf: leaf,
                })
            }
            DropTarget::SplitOf { leaf, side } => {
                if let Some(policy) = policy_of(space, None, leaf) {
                    if !policy.allows_split() {
                        return Err(SpaceApplyError::Restricted);
                    }
                }
                let (axis, insert_before) = side_to_axis_insert(side);
                let target_leaf = space.dock_back_to_split(surface, leaf, axis, insert_before)?;
                Ok(SpaceApplyEffect::WindowDockedBack {
                    surface,
                    target_leaf,
                })
            }
            DropTarget::RootSplit { side } => {
                let (axis, insert_before) = side_to_axis_insert(side);
                let target_leaf =
                    space.dock_floating_to_root_split(surface, None, axis, insert_before)?;
                Ok(SpaceApplyEffect::WindowDockedBack {
                    surface,
                    target_leaf,
                })
            }
            DropTarget::Window { .. } => Err(SpaceApplyError::InvalidDockTarget {
                target: SurfaceDropTarget::Main(drop),
            }),
        },
        SurfaceDropTarget::Floating {
            surface: dst,
            target: drop,
        } => {
            if dst == surface {
                return Err(SurfaceError::SelfDock { surface }.into());
            }
            match drop {
                DropTarget::Append { leaf } => {
                    if let Some(policy) = policy_of(space, Some(dst), leaf) {
                        if !policy.allows_append() {
                            return Err(SpaceApplyError::Restricted);
                        }
                    }
                    space.dock_floating_to_floating_leaf(surface, dst, leaf)?;
                    Ok(SpaceApplyEffect::WindowDockedBack {
                        surface,
                        target_leaf: leaf,
                    })
                }
                DropTarget::SplitOf { leaf, side } => {
                    if let Some(policy) = policy_of(space, Some(dst), leaf) {
                        if !policy.allows_split() {
                            return Err(SpaceApplyError::Restricted);
                        }
                    }
                    let (axis, insert_before) = side_to_axis_insert(side);
                    let target_leaf = space.dock_floating_to_floating_split(
                        surface,
                        dst,
                        leaf,
                        axis,
                        insert_before,
                    )?;
                    Ok(SpaceApplyEffect::WindowDockedBack {
                        surface,
                        target_leaf,
                    })
                }
                DropTarget::RootSplit { side } => {
                    let (axis, insert_before) = side_to_axis_insert(side);
                    let target_leaf = space.dock_floating_to_root_split(
                        surface,
                        Some(dst),
                        axis,
                        insert_before,
                    )?;
                    Ok(SpaceApplyEffect::WindowDockedBack {
                        surface,
                        target_leaf,
                    })
                }
                DropTarget::Window { .. } => Err(SpaceApplyError::InvalidDockTarget {
                    target: SurfaceDropTarget::Floating {
                        surface: dst,
                        target: drop,
                    },
                }),
            }
        }
        SurfaceDropTarget::Float { .. } => Err(SpaceApplyError::InvalidDockTarget { target }),
    }
}
