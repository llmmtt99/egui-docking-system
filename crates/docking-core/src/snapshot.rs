//! 快照 DTO、恢复校验与 schema 迁移（`serde` feature 下编译）。
//!
//! # 设计决定：快照只存结构与意图，不存任何几何
//!
//! 运行时类型（[`Tree`] / [`Node`] / [`Axis`] / [`Vec2`]）**不** derive
//! `Serialize`；本模块用一套独立的 DTO 镜像它们，`Tree` 与存档之间只通过
//! [`to_snapshot`] / [`from_snapshot`] 转换。这是对
//! `egui_dock` 的刻意反例：那边把 `rect` / `viewport` 一起序列化，存档里混入
//! 了渲染结果，布局一变旧存档就失真。
//!
//! 因此本模块的 DTO **不包含** `Rect`、视口、滚动偏移、像素尺寸；浮窗只保存
//! 用户意图（`pos` / `size` / `minimized`），不保存渲染后的矩形。
//!
//! # 恢复语义
//!
//! [`from_snapshot`] 永不 panic：可修复的问题进 [`RestoreOutcome::warnings`]，
//! 不可修复的问题进 [`RestoreOutcome::errors`] 且 `tree` 为 `None`（调用方应回退
//! 默认布局）。

use std::collections::HashSet;
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::arena::Arena;
use crate::geom::Vec2;
use crate::id::{GenerationalIndex, NodeId, SurfaceId, TabId};
use crate::policy::LeafPolicy;
use crate::surface::{ClosePolicy, DockSpace, FloatingSurface, WindowState};
use crate::tree::{Axis, Node, Tree};

/// 当前快照 schema 版本。
pub const SCHEMA_VERSION: u32 = 1;

/// 应用提供的稳定 tab 标识（例如文档路径、插件 id）。
///
/// 它是**应用域**的键，与运行时的 [`TabId`] 无关：运行时 id 只在进程内有效，
/// 不能进入存档。
pub type TabKey = String;

/// 存档的判定「比例和为 1」容差，与 [`crate::Tree::validate`] 保持一致。
const FRACTION_TOLERANCE: f32 = 1e-4;

/// 快照允许的最大嵌套深度，防止恶意 / 损坏存档在递归转换时爆栈。
const MAX_DEPTH: usize = 128;

/// 迁移链的最大步数，防止扩展表误写成环。
const MAX_MIGRATION_STEPS: usize = 64;

/// 一份完整存档：schema 版本 + 全部 surface。
///
/// **不含几何**：这里没有 `Rect`、viewport、滚动量或像素尺寸，只有结构
/// （[`NodeSnapshot`]）与浮窗的用户意图（[`Placement::Floating`]）。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Snapshot {
    /// schema 版本，写入时等于 [`SCHEMA_VERSION`]。
    pub schema: u32,
    /// 全部 surface（主窗口与各浮窗）。
    pub surfaces: Vec<SurfaceSnapshot>,
    /// 当前聚焦的 surface 下标；`docking-core` 本身没有多 surface 概念，
    /// 恢复时用它挑选要还原的那一个。
    pub focused: Option<usize>,
}

/// 一个 surface 的存档：摆放方式 + 布局树。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SurfaceSnapshot {
    /// 摆放方式。主窗口为 [`Placement::Main`]。
    pub placement: Placement,
    /// 布局树根；`None` 表示该 surface 没有任何 tab。
    pub root: Option<NodeSnapshot>,
}

/// surface 的摆放方式。
///
/// `Floating` 只记录用户意图（位置、尺寸、是否最小化），不记录渲染结果；
/// 这些字段在恢复时无法写回 [`Tree`]（core 没有浮窗几何），只会产生一条
/// [`RestoreWarning::FloatingPlacementDropped`]。
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Placement {
    /// 主窗口内的停靠布局。
    Main,
    /// 浮窗。
    Floating {
        /// 浮窗左上角（用户拖动后的意图位置）。
        pos: Vec2Snapshot,
        /// 浮窗尺寸（用户缩放后的意图尺寸）。
        size: Vec2Snapshot,
        /// 是否处于最小化状态。
        minimized: bool,
    },
}

/// [`Vec2`] 的 DTO 镜像。
///
/// 运行时 [`Vec2`] 不实现 `Serialize`（见模块文档），所以浮窗几何用这个纯数据
/// 副本表达。
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Vec2Snapshot {
    /// 水平分量。
    pub x: f32,
    /// 垂直分量。
    pub y: f32,
}

impl Vec2Snapshot {
    /// 逐分量构造。
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    /// 由运行时向量转换。
    pub fn from_vec2(value: Vec2) -> Self {
        Self::new(value.x, value.y)
    }

    /// 转回运行时向量。
    pub fn to_vec2(self) -> Vec2 {
        Vec2::new(self.x, self.y)
    }
}

/// [`Axis`] 的 DTO 镜像（运行时 [`Axis`] 不实现 `Serialize`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AxisSnapshot {
    /// 孩子左右排列。
    Horizontal,
    /// 孩子上下排列。
    Vertical,
}

impl From<Axis> for AxisSnapshot {
    fn from(axis: Axis) -> Self {
        match axis {
            Axis::Horizontal => AxisSnapshot::Horizontal,
            Axis::Vertical => AxisSnapshot::Vertical,
        }
    }
}

impl From<AxisSnapshot> for Axis {
    fn from(axis: AxisSnapshot) -> Self {
        match axis {
            AxisSnapshot::Horizontal => Axis::Horizontal,
            AxisSnapshot::Vertical => Axis::Vertical,
        }
    }
}

/// 布局树节点的存档形态。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NodeSnapshot {
    /// 分割节点。
    ///
    /// 恢复时要求 `fractions.len() == children.len()` 且 `children.len() >= 2`；
    /// 比例和在 `1 ± 1e-4` 之外（但可归一）时会被重新归一化并记 warning。
    Split {
        /// 分割方向。
        axis: AxisSnapshot,
        /// 每个孩子的占比，与 `children` 等长。
        fractions: Vec<f32>,
        /// 孩子节点，至少两个。
        children: Vec<NodeSnapshot>,
    },
    /// 叶子节点。
    Leaf {
        /// 叶子里的 tab（应用稳定 key），不允许在整份存档里重复。
        tabs: Vec<TabKey>,
        /// 激活 tab 的下标；越界时恢复会夹取并记 warning。
        active: usize,
        /// 叶子级策略；旧 v1 快照没有该字段时按全放行默认值恢复。
        #[serde(default)]
        policy: LeafPolicy,
    },
}

/// [`from_snapshot`] 的结果。
pub struct RestoreOutcome {
    /// 恢复出的树；存在不可修复的 [`RestoreError`] 时为 `None`。
    pub tree: Option<Tree>,
    /// 可修复的问题（未知 key、越界 active、可归一的比例等）。
    pub warnings: Vec<RestoreWarning>,
    /// 不可修复的问题，调用方应回退默认布局。
    pub errors: Vec<RestoreError>,
}

/// [`from_dock_snapshot`] 的结果。
pub struct DockRestoreOutcome {
    /// 恢复出的多 surface 空间；存在不可修复的 [`RestoreError`] 时为 `None`。
    pub space: Option<DockSpace>,
    /// 可修复的问题（未知 key、越界 active、可归一的比例、被跳过的空浮窗等）。
    pub warnings: Vec<RestoreWarning>,
    /// 不可修复的问题，调用方应回退默认布局。
    pub errors: Vec<RestoreError>,
}

/// 恢复过程中可修复的问题。
#[derive(Clone, Debug, PartialEq)]
pub enum RestoreWarning {
    /// 存档没有任何 surface，恢复为空树。
    NoSurfaces,
    /// `focused` 越界，改为恢复第 0 个 surface。
    FocusOutOfRange {
        /// 存档里的 `focused`。
        focused: usize,
        /// surface 数量。
        len: usize,
        /// 实际恢复的下标。
        restored: usize,
    },
    /// core 只还原一个 surface，其余被忽略。
    IgnoredSurface {
        /// 被忽略的 surface 下标。
        index: usize,
    },
    /// 浮窗的 `pos` / `size` / `minimized` 无法写回 core，只恢复其结构。
    FloatingPlacementDropped {
        /// 该 surface 的下标。
        index: usize,
    },
    /// 该 surface 的 `root` 为 `null`，恢复为空树。
    EmptySurface {
        /// 该 surface 的下标。
        index: usize,
    },
    /// tab key 无法通过 `resolve` 解析，已跳过。
    UnknownTabKey {
        /// 节点路径（`surface.child.child…` 形式的下标路径）。
        path: String,
        /// 未知的 key。
        key: TabKey,
    },
    /// 叶子里的 tab 全部被跳过（或原本为空），叶子被删除并 collapse 父节点。
    DroppedEmptyLeaf {
        /// 节点路径。
        path: String,
    },
    /// split 的孩子全部被删除，split 被删除并向上 collapse。
    DroppedEmptySplit {
        /// 节点路径。
        path: String,
    },
    /// split 只剩一个孩子，已上提（collapse）。
    CollapsedSplit {
        /// 节点路径。
        path: String,
    },
    /// `active` 越界，已夹取到合法范围。
    ActiveOutOfRange {
        /// 节点路径。
        path: String,
        /// 存档里的 `active`。
        requested: usize,
        /// 存档叶子的 tab 数。
        len: usize,
        /// 夹取后的值。
        resolved: usize,
    },
    /// `active` 指向的 tab 无法解析，已改指最近的合法下标。
    ActiveTabDropped {
        /// 节点路径。
        path: String,
        /// 被丢弃的 key。
        key: TabKey,
        /// 改指后的下标。
        resolved: usize,
    },
    /// 比例和不为 1，但可归一，已重新归一化。
    FractionsRenormalized {
        /// 节点路径。
        path: String,
        /// 归一化前的比例和。
        sum: f32,
    },
    /// 浮窗的 root 为空，或恢复后没有任何 tab，已跳过该浮窗。
    DroppedEmptyFloatingSurface {
        /// 该 surface 的下标。
        index: usize,
    },
    /// 浮窗几何非有限或尺寸为负，已清理为合法值。
    FloatingGeometrySanitized {
        /// 该 surface 的下标。
        index: usize,
    },
}

/// 恢复过程中不可修复的问题：出现任意一条时 `tree` 为 `None`。
#[derive(Clone, Debug, PartialEq)]
pub enum RestoreError {
    /// 存档 schema 与当前版本不一致（应先调用 [`migrate`]）。
    UnsupportedSchema {
        /// 存档里的版本。
        found: u32,
        /// 本 crate 支持的版本。
        supported: u32,
    },
    /// 嵌套深度超过 [`MAX_DEPTH`]。
    NestingTooDeep {
        /// 到达上限处的节点路径。
        path: String,
        /// 深度上限。
        limit: usize,
    },
    /// split 的孩子少于两个。
    SplitTooFewChildren {
        /// 节点路径。
        path: String,
        /// 实际孩子数。
        count: usize,
    },
    /// split 的 `fractions` 与 `children` 长度不一致。
    FractionArityMismatch {
        /// 节点路径。
        path: String,
        /// 孩子数。
        children: usize,
        /// 比例数。
        fractions: usize,
    },
    /// 比例不是有限值，或不在 `0.0..=1.0` 内。
    InvalidFraction {
        /// 节点路径。
        path: String,
        /// 越界比例的下标。
        index: usize,
        /// 越界比例的值。
        value: f32,
    },
    /// 剩余比例之和不是正数，无法归一化。
    FractionSumNotPositive {
        /// 节点路径。
        path: String,
        /// 比例和。
        sum: f32,
    },
    /// 同一个 tab key 在存档里出现了多次。
    DuplicateTabKey {
        /// 节点路径。
        path: String,
        /// 重复的 key。
        key: TabKey,
    },
    /// 不同的 key 被 `resolve` 映射到同一个 [`TabId`]。
    DuplicateResolvedTab {
        /// 节点路径。
        path: String,
        /// 引发冲突的 key。
        key: TabKey,
    },
    /// 恢复出的树没有通过 [`Tree::validate`]（防御性兜底，正常路径不会出现）。
    InvariantViolation {
        /// 全部违例的文本描述。
        detail: String,
    },
    /// 多 surface 快照里没有任何 `Placement::Main` surface。
    MissingMainSurface,
    /// 多 surface 快照里出现第二个 `Placement::Main` surface。
    MultipleMainSurfaces {
        /// 第二个主 surface 的下标。
        index: usize,
    },
}

impl fmt::Display for RestoreWarning {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RestoreWarning::NoSurfaces => write!(formatter, "snapshot has no surfaces"),
            RestoreWarning::FocusOutOfRange {
                focused,
                len,
                restored,
            } => write!(
                formatter,
                "focused surface {focused} out of range (len {len}), restored {restored}"
            ),
            RestoreWarning::IgnoredSurface { index } => {
                write!(
                    formatter,
                    "surface {index} ignored (core restores one surface)"
                )
            }
            RestoreWarning::FloatingPlacementDropped { index } => write!(
                formatter,
                "floating placement of surface {index} dropped (core stores no geometry)"
            ),
            RestoreWarning::EmptySurface { index } => {
                write!(
                    formatter,
                    "surface {index} has no root, restored empty tree"
                )
            }
            RestoreWarning::UnknownTabKey { path, key } => {
                write!(formatter, "unknown tab key {key:?} at {path}, skipped")
            }
            RestoreWarning::DroppedEmptyLeaf { path } => {
                write!(formatter, "leaf at {path} lost all tabs, removed")
            }
            RestoreWarning::DroppedEmptySplit { path } => {
                write!(formatter, "split at {path} lost all children, removed")
            }
            RestoreWarning::CollapsedSplit { path } => {
                write!(formatter, "split at {path} has one child left, collapsed")
            }
            RestoreWarning::ActiveOutOfRange {
                path,
                requested,
                len,
                resolved,
            } => write!(
                formatter,
                "active {requested} out of range at {path} (len {len}), clamped to {resolved}"
            ),
            RestoreWarning::ActiveTabDropped {
                path,
                key,
                resolved,
            } => write!(
                formatter,
                "active tab {key:?} at {path} was dropped, moved to {resolved}"
            ),
            RestoreWarning::FractionsRenormalized { path, sum } => {
                write!(
                    formatter,
                    "fractions at {path} summed to {sum}, renormalized"
                )
            }
            RestoreWarning::DroppedEmptyFloatingSurface { index } => write!(
                formatter,
                "floating surface {index} has no tabs left, dropped"
            ),
            RestoreWarning::FloatingGeometrySanitized { index } => write!(
                formatter,
                "floating surface {index} had invalid geometry, sanitized"
            ),
        }
    }
}

impl fmt::Display for RestoreError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RestoreError::UnsupportedSchema { found, supported } => write!(
                formatter,
                "unsupported snapshot schema {found} (supported: {supported})"
            ),
            RestoreError::NestingTooDeep { path, limit } => {
                write!(
                    formatter,
                    "snapshot nesting too deep at {path} (limit {limit})"
                )
            }
            RestoreError::SplitTooFewChildren { path, count } => {
                write!(formatter, "split at {path} has too few children: {count}")
            }
            RestoreError::FractionArityMismatch {
                path,
                children,
                fractions,
            } => write!(
                formatter,
                "split at {path} has {children} children but {fractions} fractions"
            ),
            RestoreError::InvalidFraction { path, index, value } => {
                write!(formatter, "invalid fraction {value} at {path}.{index}")
            }
            RestoreError::FractionSumNotPositive { path, sum } => {
                write!(
                    formatter,
                    "fractions at {path} sum to {sum}, cannot normalize"
                )
            }
            RestoreError::DuplicateTabKey { path, key } => {
                write!(formatter, "duplicate tab key {key:?} at {path}")
            }
            RestoreError::DuplicateResolvedTab { path, key } => {
                write!(
                    formatter,
                    "tab key {key:?} at {path} resolves to an id used twice"
                )
            }
            RestoreError::InvariantViolation { detail } => {
                write!(formatter, "restored tree violates invariants: {detail}")
            }
            RestoreError::MissingMainSurface => {
                write!(formatter, "snapshot has no main surface")
            }
            RestoreError::MultipleMainSurfaces { index } => {
                write!(
                    formatter,
                    "snapshot has an extra main surface at index {index}"
                )
            }
        }
    }
}

impl std::error::Error for RestoreWarning {}
impl std::error::Error for RestoreError {}

/// 把树投影成快照：只遍历结构，几何一律不参与。
///
/// `key_of` 由应用提供，把运行时 [`TabId`] 映射成稳定的 [`TabKey`]。core 只产出
/// 一个 [`Placement::Main`] surface（当前 core 没有多 surface 模型）。
pub fn to_snapshot(tree: &Tree, key_of: impl Fn(TabId) -> TabKey) -> Snapshot {
    let root = tree
        .root()
        .map(|root| node_to_snapshot(tree, root, &key_of));
    Snapshot {
        schema: SCHEMA_VERSION,
        surfaces: vec![SurfaceSnapshot {
            placement: Placement::Main,
            root,
        }],
        focused: Some(0),
    }
}

/// 把多 surface 空间投影成快照。
///
/// `surfaces` 顺序固定为：主 surface（`Placement::Main`）在前，随后是全部浮动
/// surface 按 `z_order` 从后到前（升序）排列；恢复时按同一顺序重建单调
/// `z_order`，因此相对层序保持不变。`focused` 是当前焦点 surface 在该列表中的
/// 下标（主 surface 记为 0）。
///
/// v1 schema 只保存浮窗的 `pos` / `size` / `minimized`，不保存 `visible`、
/// `close_policy` 与 `z_order` 数值本身；恢复时这些字段回到默认值
/// （可见、`ClosePolicy::Hide`、按 surfaces 顺序签发 `z_order`）。
pub fn to_dock_snapshot(space: &DockSpace, key_of: impl Fn(TabId) -> TabKey) -> Snapshot {
    let main = space.main();
    let main_root = main
        .root()
        .map(|root| node_to_snapshot(main, root, &key_of));
    let mut surfaces = vec![SurfaceSnapshot {
        placement: Placement::Main,
        root: main_root,
    }];

    let mut floating_order = space.floating_ids_by_z_order();
    floating_order.reverse();
    let mut focused = Some(0);
    for id in floating_order {
        let Some(surface) = space.floating(id) else {
            continue;
        };
        if space.focused() == Some(id) {
            focused = Some(surfaces.len());
        }
        let window = surface.window();
        let root = surface
            .tree()
            .root()
            .map(|root| node_to_snapshot(surface.tree(), root, &key_of));
        surfaces.push(SurfaceSnapshot {
            placement: Placement::Floating {
                pos: Vec2Snapshot::from_vec2(window.pos),
                size: Vec2Snapshot::from_vec2(window.size),
                minimized: window.minimized,
            },
            root,
        });
    }

    Snapshot {
        schema: SCHEMA_VERSION,
        surfaces,
        focused,
    }
}

/// 从快照恢复树，并把可修复 / 不可修复的问题分类收集。
///
/// 语义：
/// - 未知 tab key：跳过并记 warning；叶子因此为空则删除并向上 collapse；
/// - `active` 越界：夹取到合法范围并记 warning；
/// - 结构不可修复（split 孩子 < 2、比例与孩子不等长、比例非法、重复 key）：
///   记 error，`tree` 为 `None`；
/// - core 只有一个 surface：按 `focused` 挑选要恢复的 surface（越界时取第 0 个），
///   其余 surface 记 warning 后忽略。
///
/// 任何输入都不会 panic。
pub fn from_snapshot(
    snap: &Snapshot,
    resolve: impl Fn(&TabKey) -> Option<TabId>,
) -> RestoreOutcome {
    let mut warnings = Vec::new();
    let mut errors = Vec::new();

    if snap.schema != SCHEMA_VERSION {
        errors.push(RestoreError::UnsupportedSchema {
            found: snap.schema,
            supported: SCHEMA_VERSION,
        });
        return RestoreOutcome {
            tree: None,
            warnings,
            errors,
        };
    }

    if snap.surfaces.is_empty() {
        warnings.push(RestoreWarning::NoSurfaces);
        return RestoreOutcome {
            tree: Some(Tree::new()),
            warnings,
            errors,
        };
    }

    let restored = match snap.focused {
        Some(index) if index < snap.surfaces.len() => index,
        Some(index) => {
            warnings.push(RestoreWarning::FocusOutOfRange {
                focused: index,
                len: snap.surfaces.len(),
                restored: 0,
            });
            0
        }
        None => 0,
    };
    for index in 0..snap.surfaces.len() {
        if index != restored {
            warnings.push(RestoreWarning::IgnoredSurface { index });
        }
    }

    let surface = &snap.surfaces[restored];
    if matches!(surface.placement, Placement::Floating { .. }) {
        warnings.push(RestoreWarning::FloatingPlacementDropped { index: restored });
    }

    let Some(root) = surface.root.as_ref() else {
        warnings.push(RestoreWarning::EmptySurface { index: restored });
        return RestoreOutcome {
            tree: Some(Tree::new()),
            warnings,
            errors,
        };
    };

    let mut restorer = Restorer {
        resolve: &resolve,
        used_keys: HashSet::new(),
        used_tabs: HashSet::new(),
        warnings: Vec::new(),
        errors: Vec::new(),
    };
    let built = restorer.node(root, &restored.to_string(), 0);
    warnings.extend(restorer.warnings);
    errors.extend(restorer.errors);

    if !errors.is_empty() {
        return RestoreOutcome {
            tree: None,
            warnings,
            errors,
        };
    }

    let Some(built) = built else {
        // 所有叶子都被删除：合法的空布局，不是错误。
        return RestoreOutcome {
            tree: Some(Tree::new()),
            warnings,
            errors,
        };
    };

    let tree = build_tree(built);
    match tree.validate() {
        Ok(()) => RestoreOutcome {
            tree: Some(tree),
            warnings,
            errors,
        },
        Err(violations) => {
            let detail = violations
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("; ");
            errors.push(RestoreError::InvariantViolation { detail });
            RestoreOutcome {
                tree: None,
                warnings,
                errors,
            }
        }
    }
}

/// 从快照恢复多 surface 空间，并把可修复 / 不可修复的问题分类收集。
///
/// 语义：
/// - schema 不一致、缺少主 surface 或有多个 `Placement::Main`：记 error，
///   `space` 为 `None`；
/// - 结构与 tab 恢复复用单树规则：未知 tab key、越界 active、可归一比例等
///   修复后记 warning；叶子被删空时向上 collapse；
/// - 跨 surface 重复的 tab key，或不同 key 解析到同一个 [`TabId`]：记 error；
/// - 主 surface 的 root 为空：记 `EmptySurface` warning 并恢复为空主树；
/// - 浮窗的 root 为空或恢复后没有任何 tab：跳过该浮窗并记
///   [`RestoreWarning::DroppedEmptyFloatingSurface`]；
/// - 浮窗几何非有限或尺寸为负：清理后记
///   [`RestoreWarning::FloatingGeometrySanitized`]；
/// - `focused` 越界或指向被跳过的浮窗：记 `FocusOutOfRange` 并把焦点落回主
///   surface；
/// - 恢复完成后统一跑 [`DockSpace::validate_all`]，失败记
///   [`RestoreError::InvariantViolation`] 且 `space` 为 `None`。
///
/// 任何输入都不会 panic；出现任意 error 时不会返回半恢复的空间。
pub fn from_dock_snapshot(
    snap: &Snapshot,
    resolve: impl Fn(&TabKey) -> Option<TabId>,
) -> DockRestoreOutcome {
    let mut warnings = Vec::new();
    let mut errors = Vec::new();

    if snap.schema != SCHEMA_VERSION {
        errors.push(RestoreError::UnsupportedSchema {
            found: snap.schema,
            supported: SCHEMA_VERSION,
        });
        return DockRestoreOutcome {
            space: None,
            warnings,
            errors,
        };
    }

    if snap.surfaces.is_empty() {
        warnings.push(RestoreWarning::NoSurfaces);
        return DockRestoreOutcome {
            space: Some(DockSpace::new(Tree::new())),
            warnings,
            errors,
        };
    }

    let mut main_indices = snap
        .surfaces
        .iter()
        .enumerate()
        .filter_map(|(index, surface)| {
            matches!(surface.placement, Placement::Main).then_some(index)
        });
    let Some(main_index) = main_indices.next() else {
        errors.push(RestoreError::MissingMainSurface);
        return DockRestoreOutcome {
            space: None,
            warnings,
            errors,
        };
    };
    if let Some(extra) = main_indices.next() {
        errors.push(RestoreError::MultipleMainSurfaces { index: extra });
        return DockRestoreOutcome {
            space: None,
            warnings,
            errors,
        };
    }

    let mut restorer = Restorer {
        resolve: &resolve,
        used_keys: HashSet::new(),
        used_tabs: HashSet::new(),
        warnings: Vec::new(),
        errors: Vec::new(),
    };

    let mut main_tree: Option<Tree> = None;
    let mut floating_arena: Arena<FloatingSurface> = Arena::new();
    let mut index_to_surface: Vec<Option<SurfaceId>> = vec![None; snap.surfaces.len()];
    let mut next_z_order: u64 = 0;

    for (index, surface_snap) in snap.surfaces.iter().enumerate() {
        let path = index.to_string();
        let built = match surface_snap.root.as_ref() {
            Some(root) => restorer.node(root, &path, 0),
            None => None,
        };

        if index == main_index {
            match built {
                Some(built) => {
                    main_tree = Some(build_tree(built));
                }
                None => {
                    if surface_snap.root.is_none() {
                        restorer
                            .warnings
                            .push(RestoreWarning::EmptySurface { index });
                    }
                    main_tree = Some(Tree::new());
                }
            }
            continue;
        }

        let Placement::Floating {
            pos,
            size,
            minimized,
        } = surface_snap.placement
        else {
            continue;
        };

        if surface_snap.root.is_none() {
            restorer
                .warnings
                .push(RestoreWarning::DroppedEmptyFloatingSurface { index });
            continue;
        }
        let Some(built) = built else {
            restorer
                .warnings
                .push(RestoreWarning::DroppedEmptyFloatingSurface { index });
            continue;
        };

        let tree = build_tree(built);
        let mut raw_pos = pos.to_vec2();
        let mut raw_size = size.to_vec2();
        if !raw_pos.is_finite() || !raw_size.is_finite() || raw_size.x < 0.0 || raw_size.y < 0.0 {
            raw_pos = raw_pos.finite();
            raw_size = raw_size.sanitized();
            restorer
                .warnings
                .push(RestoreWarning::FloatingGeometrySanitized { index });
        }

        next_z_order = next_z_order.saturating_add(1);
        let mut window = WindowState::new(raw_pos, raw_size);
        window.minimized = minimized;
        window.visible = true;
        window.close_policy = ClosePolicy::Hide;
        window.z_order = next_z_order;

        let (slot_index, generation) =
            floating_arena.insert(FloatingSurface::from_restored(tree, window));
        index_to_surface[index] = Some(SurfaceId::new(GenerationalIndex::new(
            slot_index, generation,
        )));
    }

    warnings.extend(restorer.warnings);
    errors.extend(restorer.errors);
    if !errors.is_empty() {
        return DockRestoreOutcome {
            space: None,
            warnings,
            errors,
        };
    }

    let main_tree = main_tree.unwrap_or_default();
    let focused = match snap.focused {
        None => None,
        Some(index) if index == main_index => None,
        Some(index) if index < snap.surfaces.len() => {
            match index_to_surface.get(index).copied().flatten() {
                Some(id) => Some(id),
                None => {
                    warnings.push(RestoreWarning::FocusOutOfRange {
                        focused: index,
                        len: snap.surfaces.len(),
                        restored: main_index,
                    });
                    None
                }
            }
        }
        Some(index) => {
            warnings.push(RestoreWarning::FocusOutOfRange {
                focused: index,
                len: snap.surfaces.len(),
                restored: main_index,
            });
            None
        }
    };

    let space = DockSpace::from_restored_parts(main_tree, floating_arena, next_z_order, focused);
    match space.validate_all() {
        Ok(()) => DockRestoreOutcome {
            space: Some(space),
            warnings,
            errors,
        },
        Err(violations) => {
            let detail = violations
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("; ");
            errors.push(RestoreError::InvariantViolation { detail });
            DockRestoreOutcome {
                space: None,
                warnings,
                errors,
            }
        }
    }
}

/// 递归把 `id` 转成 DTO；`tree` 应已通过 [`Tree::validate`]。
fn node_to_snapshot(tree: &Tree, id: NodeId, key_of: &impl Fn(TabId) -> TabKey) -> NodeSnapshot {
    match tree.node(id) {
        Some(Node::Split {
            axis,
            children,
            fractions,
        }) => NodeSnapshot::Split {
            axis: AxisSnapshot::from(*axis),
            fractions: fractions.clone(),
            children: children
                .iter()
                .map(|child| node_to_snapshot(tree, *child, key_of))
                .collect(),
        },
        Some(Node::Leaf {
            tabs,
            active,
            policy,
        }) => NodeSnapshot::Leaf {
            tabs: tabs.iter().map(|tab| key_of(*tab)).collect(),
            active: *active,
            policy: *policy,
        },
        // 失效的 id 只可能出现在未经 validate 的树上；快照是尽力投影，
        // 用一个空叶子占位而不是 panic。
        None => {
            debug_assert!(false, "snapshot projection saw an invalid node id");
            NodeSnapshot::Leaf {
                tabs: Vec::new(),
                active: 0,
                policy: LeafPolicy::default(),
            }
        }
    }
}

/// 恢复中的临时结构：只知道真正的 [`TabId`]，几何与 DTO 无关。
enum Built {
    Leaf {
        tabs: Vec<TabId>,
        active: usize,
        policy: LeafPolicy,
    },
    Split {
        axis: Axis,
        fractions: Vec<f32>,
        children: Vec<Built>,
    },
}

/// 恢复状态：去重集合 + 收集到的问题。
struct Restorer<'a, F> {
    resolve: &'a F,
    used_keys: HashSet<TabKey>,
    used_tabs: HashSet<TabId>,
    warnings: Vec<RestoreWarning>,
    errors: Vec<RestoreError>,
}

impl<F> Restorer<'_, F>
where
    F: Fn(&TabKey) -> Option<TabId>,
{
    fn node(&mut self, snap: &NodeSnapshot, path: &str, depth: usize) -> Option<Built> {
        if depth > MAX_DEPTH {
            self.errors.push(RestoreError::NestingTooDeep {
                path: path.to_owned(),
                limit: MAX_DEPTH,
            });
            return None;
        }
        match snap {
            NodeSnapshot::Leaf {
                tabs,
                active,
                policy,
            } => self.leaf(tabs, *active, *policy, path),
            NodeSnapshot::Split {
                axis,
                fractions,
                children,
            } => self.split(*axis, fractions, children, path, depth),
        }
    }

    fn leaf(
        &mut self,
        tabs: &[TabKey],
        active: usize,
        policy: LeafPolicy,
        path: &str,
    ) -> Option<Built> {
        for key in tabs {
            if !self.used_keys.insert(key.clone()) {
                self.errors.push(RestoreError::DuplicateTabKey {
                    path: path.to_owned(),
                    key: key.clone(),
                });
            }
        }

        let mut resolved: Vec<(usize, TabId)> = Vec::new();
        for (index, key) in tabs.iter().enumerate() {
            match (self.resolve)(key) {
                Some(tab) => {
                    if !self.used_tabs.insert(tab) {
                        self.errors.push(RestoreError::DuplicateResolvedTab {
                            path: path.to_owned(),
                            key: key.clone(),
                        });
                        continue;
                    }
                    resolved.push((index, tab));
                }
                None => self.warnings.push(RestoreWarning::UnknownTabKey {
                    path: path.to_owned(),
                    key: key.clone(),
                }),
            }
        }

        if resolved.is_empty() {
            self.warnings.push(RestoreWarning::DroppedEmptyLeaf {
                path: path.to_owned(),
            });
            return None;
        }

        let resolved_active =
            if let Some(position) = resolved.iter().position(|(index, _)| *index == active) {
                position
            } else if active >= tabs.len() {
                let clamped = resolved.len() - 1;
                self.warnings.push(RestoreWarning::ActiveOutOfRange {
                    path: path.to_owned(),
                    requested: active,
                    len: tabs.len(),
                    resolved: clamped,
                });
                clamped
            } else {
                let clamped = active.min(resolved.len() - 1);
                self.warnings.push(RestoreWarning::ActiveTabDropped {
                    path: path.to_owned(),
                    key: tabs[active].clone(),
                    resolved: clamped,
                });
                clamped
            };

        Some(Built::Leaf {
            tabs: resolved.into_iter().map(|(_, tab)| tab).collect(),
            active: resolved_active,
            policy,
        })
    }

    fn split(
        &mut self,
        axis: AxisSnapshot,
        fractions: &[f32],
        children: &[NodeSnapshot],
        path: &str,
        depth: usize,
    ) -> Option<Built> {
        if children.len() < 2 {
            self.errors.push(RestoreError::SplitTooFewChildren {
                path: path.to_owned(),
                count: children.len(),
            });
            return None;
        }
        if fractions.len() != children.len() {
            self.errors.push(RestoreError::FractionArityMismatch {
                path: path.to_owned(),
                children: children.len(),
                fractions: fractions.len(),
            });
            return None;
        }

        let mut invalid_fraction = false;
        for (index, value) in fractions.iter().enumerate() {
            if !value.is_finite() || !(0.0..=1.0).contains(value) {
                self.errors.push(RestoreError::InvalidFraction {
                    path: path.to_owned(),
                    index,
                    value: *value,
                });
                invalid_fraction = true;
            }
        }
        if invalid_fraction {
            return None;
        }

        let mut kept = Vec::new();
        let mut kept_fractions = Vec::new();
        for (index, child) in children.iter().enumerate() {
            let child_path = format!("{path}.{index}");
            if let Some(built) = self.node(child, &child_path, depth + 1) {
                kept.push(built);
                kept_fractions.push(fractions[index]);
            }
        }

        let surviving = kept.len();
        if surviving == 0 {
            self.warnings.push(RestoreWarning::DroppedEmptySplit {
                path: path.to_owned(),
            });
            return None;
        }
        if surviving == 1 {
            self.warnings.push(RestoreWarning::CollapsedSplit {
                path: path.to_owned(),
            });
            return kept.pop();
        }

        let sum: f32 = kept_fractions.iter().sum();
        if !sum.is_finite() || sum <= 0.0 {
            self.errors.push(RestoreError::FractionSumNotPositive {
                path: path.to_owned(),
                sum,
            });
            return None;
        }
        if (sum - 1.0).abs() > FRACTION_TOLERANCE {
            for value in kept_fractions.iter_mut() {
                *value = (*value / sum).clamp(0.0, 1.0);
            }
            // 把最后一个设为 `1 - 其余之和`，消除 f32 舍入漂移。
            if let Some((last, rest)) = kept_fractions.split_last_mut() {
                let rest_sum: f32 = rest.iter().sum();
                *last = (1.0 - rest_sum).clamp(0.0, 1.0);
            }
            self.warnings.push(RestoreWarning::FractionsRenormalized {
                path: path.to_owned(),
                sum,
            });
        }

        Some(Built::Split {
            axis: axis.into(),
            fractions: kept_fractions,
            children: kept,
        })
    }
}

/// 把恢复出的结构写入 arena 并构造 [`Tree`]。
fn build_tree(built: Built) -> Tree {
    let mut nodes = Arena::new();
    let root = insert_built(&built, &mut nodes);
    Tree::from_restored_parts(nodes, Some(root))
}

fn insert_built(built: &Built, nodes: &mut Arena<Node>) -> NodeId {
    match built {
        Built::Leaf {
            tabs,
            active,
            policy,
        } => {
            let (index, generation) = nodes.insert(Node::Leaf {
                tabs: tabs.clone(),
                active: *active,
                policy: *policy,
            });
            NodeId::new(GenerationalIndex::new(index, generation))
        }
        Built::Split {
            axis,
            fractions,
            children,
        } => {
            let child_ids = children
                .iter()
                .map(|child| insert_built(child, nodes))
                .collect();
            let (index, generation) = nodes.insert(Node::Split {
                axis: *axis,
                children: child_ids,
                fractions: fractions.clone(),
            });
            NodeId::new(GenerationalIndex::new(index, generation))
        }
    }
}

/// 单个版本迁移步骤：把 `from` 版本的 JSON 改写成 `from + 1` 的形状。
type MigrationStep = fn(serde_json::Value) -> Result<serde_json::Value, MigrateError>;

/// 相邻版本迁移表，元素为 `(from, to, step)`，`to` 必须等于 `from + 1`。
///
/// # 扩展点
///
/// 新增版本 `v(n+1)` 时只需要两步：
/// 1. 把 [`SCHEMA_VERSION`] 改成 `n + 1`；
/// 2. 在本表追加 `(n, n + 1, migrate_vn_to_vn1)`，函数只负责把 `Value` 从旧形状
///    改写成新形状（可以读旧字段、补默认值、删废弃字段）。
///
/// [`migrate`] 会自动沿本表把链走完，例如 `migrate(2, ..)` 会依次执行
/// `2 -> 3 -> 4`，调用方不需要知道中间版本。当前只有 v1，因此表为空，
/// `1 -> 1` 是原样返回。
const MIGRATION_STEPS: &[(u32, u32, MigrationStep)] = &[];

/// 迁移错误。
#[derive(Clone, Debug, PartialEq)]
pub enum MigrateError {
    /// 没有从 `found` 到 [`SCHEMA_VERSION`] 的迁移路径（版本过旧或来自未来）。
    Unsupported {
        /// 存档里的版本。
        found: u32,
        /// 本 crate 支持的版本。
        supported: u32,
    },
    /// 迁移后（或 v1 原样）的 JSON 不符合 [`Snapshot`] 形状。
    InvalidSnapshot {
        /// `serde_json` 的错误文本。
        message: String,
    },
    /// 迁移步数超过 [`MAX_MIGRATION_STEPS`]（迁移表写成环时的保护）。
    TooManySteps {
        /// 步数上限。
        limit: usize,
    },
}

impl fmt::Display for MigrateError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MigrateError::Unsupported { found, supported } => write!(
                formatter,
                "no migration path from schema {found} to {supported}"
            ),
            MigrateError::InvalidSnapshot { message } => {
                write!(formatter, "snapshot payload is invalid: {message}")
            }
            MigrateError::TooManySteps { limit } => {
                write!(formatter, "migration chain exceeded {limit} steps")
            }
        }
    }
}

impl std::error::Error for MigrateError {}

/// 把任意支持版本的 JSON 迁移到当前 [`SCHEMA_VERSION`] 并解析成 [`Snapshot`]。
///
/// `schema` 是调用方从文件头 / 元数据读到的版本；`value` 是该版本的 JSON 主体。
/// 未知版本返回 [`MigrateError::Unsupported`]，形状不符返回
/// [`MigrateError::InvalidSnapshot`]，两者都不会 panic。
pub fn migrate(schema: u32, value: serde_json::Value) -> Result<Snapshot, MigrateError> {
    let mut current = schema;
    let mut value = value;
    let mut steps = 0;
    while current != SCHEMA_VERSION {
        let Some((_, to, step)) = MIGRATION_STEPS
            .iter()
            .copied()
            .find(|(from, _, _)| *from == current)
        else {
            return Err(MigrateError::Unsupported {
                found: schema,
                supported: SCHEMA_VERSION,
            });
        };
        value = step(value)?;
        current = to;
        steps += 1;
        if steps > MAX_MIGRATION_STEPS {
            return Err(MigrateError::TooManySteps {
                limit: MAX_MIGRATION_STEPS,
            });
        }
    }
    serde_json::from_value(value).map_err(|error| MigrateError::InvalidSnapshot {
        message: error.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_snapshot() -> serde_json::Value {
        serde_json::json!({
            "schema": SCHEMA_VERSION,
            "surfaces": [],
            "focused": null,
        })
    }

    #[test]
    fn migrate_accepts_current_schema() {
        let snapshot = migrate(SCHEMA_VERSION, empty_snapshot()).expect("current schema migrates");
        assert_eq!(snapshot.schema, SCHEMA_VERSION);
        assert!(snapshot.surfaces.is_empty());
        assert_eq!(snapshot.focused, None);
    }

    #[test]
    fn migrate_rejects_unknown_schema_without_panicking() {
        for schema in [0, 2, 99, u32::MAX] {
            let error = migrate(schema, empty_snapshot()).expect_err("unknown schema is rejected");
            assert!(matches!(error, MigrateError::Unsupported { .. }));
        }
    }

    #[test]
    fn migrate_reports_invalid_payload() {
        let error = migrate(SCHEMA_VERSION, serde_json::json!({"schema": 1}))
            .expect_err("missing fields are rejected");
        assert!(matches!(error, MigrateError::InvalidSnapshot { .. }));
    }

    #[test]
    fn snapshots_carry_no_geometry_fields() {
        let mut tree = Tree::new_with_leaf(vec![TabId::mint(), TabId::mint()]).expect("leaf");
        let root = tree.root().expect("root");
        tree.split_leaf(root, Axis::Vertical, vec![TabId::mint()], false)
            .expect("split");
        let snapshot = to_snapshot(&tree, |tab| format!("tab-{}", tab.index()));
        let json = serde_json::to_string(&snapshot).expect("serialize");
        for forbidden in ["\"rect\"", "\"viewport\"", "\"scroll\""] {
            assert!(
                !json.contains(forbidden),
                "snapshot JSON contains {forbidden}: {json}"
            );
        }
        assert!(json.contains("\"fractions\""));
    }
}
