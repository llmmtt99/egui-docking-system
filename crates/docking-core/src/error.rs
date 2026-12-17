//! 树操作错误与校验错误类型（手写 `Display` / `Error`，零外部依赖）。

use std::fmt;

use crate::id::{NodeId, SurfaceId, TabId};
use crate::policy::PolicyViolation;

/// [`crate::Tree`] 变更操作的错误。
///
/// 任何返回 `Err` 的操作都保证树完全未被修改（包括 `revision`）。
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum TreeError {
    /// 目标节点不存在，或 id 已失效（generation 不匹配）。
    NodeNotFound {
        /// 找不到的节点 id。
        node: NodeId,
    },
    /// 目标节点存在，但不是叶子。
    NotALeaf {
        /// 目标节点 id。
        node: NodeId,
    },
    /// 树中找不到该 tab。
    TabNotFound {
        /// 找不到的 tab id。
        tab: TabId,
    },
    /// 该 tab 已经存在于树中的某个叶子里。
    TabAlreadyExists {
        /// 已存在的 tab id。
        tab: TabId,
    },
    /// 同一次输入中同一个 tab 出现了多次。
    DuplicateTab {
        /// 重复出现的 tab id。
        tab: TabId,
    },
    /// 试图把叶子唯一的 tab 拆分到该叶子自身；这会在原位置留下空叶子，因而被拒绝。
    SingleTabSelfSplit {
        /// 发生冲突的叶子节点 id。
        node: NodeId,
    },
    /// 比例不是有限值，或不在 `0.0..=1.0` 内。
    InvalidFraction {
        /// 被拒绝的比例下标。
        index: usize,
        /// 被拒绝的比例值。
        value: f32,
    },
    /// 比例下标超过该 split 的比例数量。
    FractionIndexOutOfRange {
        /// 目标 split 的节点 id。
        node: NodeId,
        /// 请求的比例下标。
        index: usize,
        /// 该 split 实际的比例数量。
        len: usize,
    },
    /// 目标叶子或源叶子的 [`crate::LeafPolicy`] 禁止了本次操作。
    OperationForbidden {
        /// 触发限制的叶子节点 id。
        node: NodeId,
        /// 被拒绝的操作类别。
        violation: PolicyViolation,
    },
    /// 试图把叶子与自身合并或拆分到自身旁边。
    SelfMove {
        /// 被同时当作源与目标的叶子。
        node: NodeId,
    },
    /// 指定的 tab 不在指定的叶子中。
    TabNotInLeaf {
        /// 指定的叶子节点 id。
        leaf: NodeId,
        /// 不在该叶子中的 tab id。
        tab: TabId,
    },
    /// 其它非法状态，字符串说明具体原因。
    InvalidState(&'static str),
}

impl fmt::Display for TreeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TreeError::NodeNotFound { node } => write!(formatter, "node not found: {node:?}"),
            TreeError::NotALeaf { node } => write!(formatter, "node is not a leaf: {node:?}"),
            TreeError::TabNotFound { tab } => write!(formatter, "tab not found: {tab:?}"),
            TreeError::TabAlreadyExists { tab } => {
                write!(formatter, "tab already exists: {tab:?}")
            }
            TreeError::DuplicateTab { tab } => write!(formatter, "duplicate tab: {tab:?}"),
            TreeError::SingleTabSelfSplit { node } => write!(
                formatter,
                "cannot split single-tab leaf {node:?} against itself"
            ),
            TreeError::InvalidFraction { index, value } => {
                write!(formatter, "invalid fraction at index {index}: {value}")
            }
            TreeError::FractionIndexOutOfRange { node, index, len } => write!(
                formatter,
                "fraction index {index} out of range (len {len}) for {node:?}"
            ),
            TreeError::OperationForbidden { node, violation } => write!(
                formatter,
                "operation forbidden for {node:?}: {}",
                violation.reason()
            ),
            TreeError::SelfMove { node } => {
                write!(formatter, "cannot move leaf {node:?} onto itself")
            }
            TreeError::TabNotInLeaf { leaf, tab } => {
                write!(formatter, "tab {tab:?} is not in leaf {leaf:?}")
            }
            TreeError::InvalidState(message) => write!(formatter, "invalid state: {message}"),
        }
    }
}

impl std::error::Error for TreeError {}

/// [`crate::Tree::validate`] 发现的不变式违例。
///
/// `validate` 收集**全部**违例而不是在第一个处停止。`DuplicateTab` 中
/// `first == second` 表示重复发生在同一个叶子内部。
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum ValidationError {
    /// `root` 的 generation 与 arena 中该索引的当前 generation 不一致（root 已失效）。
    RootGenerationMismatch {
        /// 失效的 root 节点 id。
        node: NodeId,
    },
    /// 节点被 arena 占用（或残留），但从 root 不可达。
    UnreachableNode {
        /// 不可达的节点 id。
        node: NodeId,
    },
    /// DFS 时再次遇到仍在当前路径上的节点，说明存在环。
    CycleDetected {
        /// 成环处再次遇到的节点 id。
        node: NodeId,
    },
    /// split 的孩子指向一个不存在（或 generation 已失效）的节点。
    DanglingChild {
        /// 发出该引用的父节点 id。
        parent: NodeId,
        /// 指向的无效孩子 id。
        child: NodeId,
    },
    /// split 的孩子少于两个。
    SplitTooFewChildren {
        /// 违规的 split 节点 id。
        node: NodeId,
        /// 实际孩子数量。
        count: usize,
    },
    /// split 的 `fractions` 与 `children` 长度不一致。
    FractionArityMismatch {
        /// 违规的 split 节点 id。
        node: NodeId,
    },
    /// 某个比例不是有限值，或不在 `0.0..=1.0` 内。
    FractionOutOfRange {
        /// 违规的 split 节点 id。
        node: NodeId,
        /// 越界比例的下标。
        index: usize,
        /// 越界的比例值。
        value: f32,
    },
    /// 比例之和与 1.0 的差超过 `1e-4`。
    FractionsNotNormalized {
        /// 违规的 split 节点 id。
        node: NodeId,
        /// 该 split 的比例之和。
        sum: f32,
    },
    /// 同一个 split 内重复出现同一个孩子。
    DuplicateChild {
        /// 违规的 split 节点 id。
        node: NodeId,
        /// 重复出现的孩子 id。
        child: NodeId,
    },
    /// 节点被多个 split 引用（父节点不唯一）。
    MultipleParents {
        /// 拥有多个父节点的节点 id。
        node: NodeId,
    },
    /// 叶子没有任何 tab。
    EmptyLeaf {
        /// 空叶子的节点 id。
        node: NodeId,
    },
    /// `active` 下标越界。
    ActiveOutOfRange {
        /// 违规的叶子节点 id。
        node: NodeId,
        /// 越界的 active 下标。
        active: usize,
        /// 该叶子的 tab 数量。
        len: usize,
    },
    /// 同一个 `TabId` 出现在两个叶子里（`first == second` 即同一叶子内部重复）。
    DuplicateTab {
        /// 重复出现的 tab id。
        tab: TabId,
        /// 第一次出现该 tab 的叶子。
        first: NodeId,
        /// 再次出现该 tab 的叶子（与 `first` 相同表示叶子内部重复）。
        second: NodeId,
    },
}

impl fmt::Display for ValidationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ValidationError::RootGenerationMismatch { node } => {
                write!(formatter, "root generation mismatch: {node:?}")
            }
            ValidationError::UnreachableNode { node } => {
                write!(formatter, "unreachable node: {node:?}")
            }
            ValidationError::CycleDetected { node } => {
                write!(formatter, "cycle detected at: {node:?}")
            }
            ValidationError::DanglingChild { parent, child } => {
                write!(formatter, "dangling child {child:?} under {parent:?}")
            }
            ValidationError::SplitTooFewChildren { node, count } => {
                write!(formatter, "split {node:?} has too few children: {count}")
            }
            ValidationError::FractionArityMismatch { node } => {
                write!(formatter, "split {node:?} has mismatched fractions arity")
            }
            ValidationError::FractionOutOfRange { node, index, value } => {
                write!(
                    formatter,
                    "split {node:?} fraction {index} out of range: {value}"
                )
            }
            ValidationError::FractionsNotNormalized { node, sum } => {
                write!(formatter, "split {node:?} fractions sum to {sum}")
            }
            ValidationError::DuplicateChild { node, child } => {
                write!(formatter, "split {node:?} repeats child {child:?}")
            }
            ValidationError::MultipleParents { node } => {
                write!(formatter, "node {node:?} has multiple parents")
            }
            ValidationError::EmptyLeaf { node } => write!(formatter, "leaf {node:?} is empty"),
            ValidationError::ActiveOutOfRange { node, active, len } => {
                write!(
                    formatter,
                    "leaf {node:?} active index {active} out of range (len {len})"
                )
            }
            ValidationError::DuplicateTab { tab, first, second } => {
                write!(
                    formatter,
                    "tab {tab:?} duplicated in {first:?} and {second:?}"
                )
            }
        }
    }
}

impl std::error::Error for ValidationError {}

/// [`crate::DockSpace`] 变更操作的错误。
///
/// 任何返回 `Err` 的操作都保证整个 [`crate::DockSpace`]（主树、浮窗表、
/// `next_z_order` 与焦点）完全未被修改。
#[derive(Clone, Debug, PartialEq)]
pub enum SurfaceError {
    /// 目标浮窗不存在，或 [`SurfaceId`] 已失效（generation 不匹配）。
    SurfaceNotFound {
        /// 找不到的浮窗 id。
        surface: SurfaceId,
    },
    /// 底层布局树操作失败。
    Tree(TreeError),
    /// 浮窗的布局树为空，没有可迁移 / 可停靠的内容。
    EmptySurface {
        /// 内容为空的浮窗 id。
        surface: SurfaceId,
    },
    /// 窗口几何非法：位置或尺寸非有限，或尺寸为负。
    InvalidGeometry {
        /// 具体拒绝原因。
        reason: &'static str,
    },
    /// `next_z_order` 已到达 `u64::MAX`，无法再签发新的层序号。
    ZOrderOverflow,
    /// 试图把一个浮动 surface 并入它自身。
    SelfDock {
        /// 被同时当作源与目标的浮动 surface。
        surface: SurfaceId,
    },
    /// 其它非法状态，字符串说明具体原因。
    InvalidState(&'static str),
}

impl fmt::Display for SurfaceError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SurfaceError::SurfaceNotFound { surface } => {
                write!(formatter, "floating surface not found: {surface:?}")
            }
            SurfaceError::Tree(error) => write!(formatter, "{error}"),
            SurfaceError::EmptySurface { surface } => {
                write!(formatter, "floating surface is empty: {surface:?}")
            }
            SurfaceError::InvalidGeometry { reason } => {
                write!(formatter, "invalid window geometry: {reason}")
            }
            SurfaceError::ZOrderOverflow => write!(formatter, "z_order counter overflowed"),
            SurfaceError::SelfDock { surface } => {
                write!(
                    formatter,
                    "cannot dock floating surface {surface:?} into itself"
                )
            }
            SurfaceError::InvalidState(message) => write!(formatter, "invalid state: {message}"),
        }
    }
}

impl std::error::Error for SurfaceError {}

impl From<TreeError> for SurfaceError {
    fn from(error: TreeError) -> Self {
        Self::Tree(error)
    }
}

/// [`crate::DockSpace::validate_all`] 发现的不变式违例。
///
/// 与 [`ValidationError`] 一样，校验一次性收集全部违例而不是在第一个处停止。
/// `surface: None` 表示固定的主 surface，`Some(id)` 表示对应浮窗。
#[derive(Clone, Debug, PartialEq)]
pub enum SpaceValidationError {
    /// 某个 surface 的布局树违反 [`crate::Tree::validate`] 的不变量。
    InvalidTree {
        /// 出问题的 surface；`None` 为主 surface。
        surface: Option<SurfaceId>,
        /// 该树报告的全部树级违例。
        errors: Vec<ValidationError>,
    },
    /// 浮窗的布局树为空（浮窗应始终携带至少一个 tab）。
    EmptyFloatingSurface {
        /// 为空的浮窗 id。
        surface: SurfaceId,
    },
    /// 同一个 `TabId` 出现在两个不同 surface 中。
    DuplicateTabAcrossSurfaces {
        /// 重复的 tab id。
        tab: TabId,
        /// 第一次出现该 tab 的 surface（`None` 为主 surface）。
        first: Option<SurfaceId>,
        /// 再次出现该 tab 的 surface。
        second: Option<SurfaceId>,
    },
    /// 两个浮窗持有相同的 `z_order`。
    DuplicateZOrder {
        /// 重复的层序号。
        z_order: u64,
        /// 先占用该层序号的浮窗。
        first: SurfaceId,
        /// 后占用该层序号的浮窗。
        second: SurfaceId,
    },
    /// 浮窗的 `z_order` 不在 `1..=next_z_order` 范围内。
    InvalidZOrder {
        /// 违例的浮窗。
        surface: SurfaceId,
        /// 该浮窗当前的 `z_order`。
        z_order: u64,
        /// 空间当前的 `next_z_order`。
        next_z_order: u64,
    },
    /// `focused` 指向不存在的浮窗。
    FocusNotFound {
        /// 失效的焦点浮窗 id。
        surface: SurfaceId,
    },
}

impl fmt::Display for SpaceValidationError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SpaceValidationError::InvalidTree { surface, errors } => {
                write!(
                    formatter,
                    "{} tree violates invariants: ",
                    surface_label(*surface)
                )?;
                for (index, error) in errors.iter().enumerate() {
                    if index > 0 {
                        write!(formatter, "; ")?;
                    }
                    write!(formatter, "{error}")?;
                }
                Ok(())
            }
            SpaceValidationError::EmptyFloatingSurface { surface } => {
                write!(formatter, "floating surface {surface:?} has an empty tree")
            }
            SpaceValidationError::DuplicateTabAcrossSurfaces { tab, first, second } => write!(
                formatter,
                "tab {tab:?} duplicated across {} and {}",
                surface_label(*first),
                surface_label(*second)
            ),
            SpaceValidationError::DuplicateZOrder {
                z_order,
                first,
                second,
            } => write!(
                formatter,
                "floating surfaces {first:?} and {second:?} share z_order {z_order}"
            ),
            SpaceValidationError::InvalidZOrder {
                surface,
                z_order,
                next_z_order,
            } => write!(
                formatter,
                "floating surface {surface:?} has z_order {z_order} outside 1..={next_z_order}"
            ),
            SpaceValidationError::FocusNotFound { surface } => {
                write!(formatter, "focused floating surface not found: {surface:?}")
            }
        }
    }
}

impl std::error::Error for SpaceValidationError {}

/// 把 `Option<SurfaceId>` 渲染成人类可读的 surface 名称。
fn surface_label(surface: Option<SurfaceId>) -> String {
    match surface {
        None => "main".to_owned(),
        Some(id) => format!("surface {id:?}"),
    }
}
