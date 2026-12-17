//! 叶子级策略模型：限制外部并入 / 拆分，以及叶子内 tab / 整叶的拖出行为。
//!
//! 策略直接挂在 [`crate::Node::Leaf`] 上，随叶子在结构操作中保留或继承：

use crate::id::NodeId;

/// 外部 tab / 整叶落到本叶子时的接受策略。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum LeafDropPolicy {
    /// 全部允许：并入（Append）与拆分（SplitOf）都可以落在本叶子旁。
    #[default]
    AllowAll,
    /// 只允许拆分：禁止把 tab / 整叶并入本叶子，但允许在本叶子旁拆分出新叶。
    SplitOnly,
    /// 全部禁止：外部既不能并入本叶子，也不能在本叶子旁拆分。
    DenyAll,
}

impl LeafDropPolicy {
    /// 是否允许外部内容并入（Append / 整叶合并到本叶子）。
    pub const fn allows_append(self) -> bool {
        matches!(self, Self::AllowAll)
    }

    /// 是否允许在本叶子旁拆出新叶。
    pub const fn allows_split(self) -> bool {
        !matches!(self, Self::DenyAll)
    }
}

/// 本叶子内的 tab / 整叶被拖动时的策略。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
pub enum LeafDragPolicy {
    /// 自由拖动：可移动、拆分、根级拆分，也可浮出成独立浮窗。
    #[default]
    Free,
    /// 禁止浮出：允许在停靠面内移动 / 拆分，但禁止 tear out 成浮窗。
    NoFloat,
    /// 只能停留在本叶子内：禁止移出、拆分出本叶或整叶搬迁 / 浮出。
    StayInLeaf,
    /// 完全锁定：其 tab 与整叶都不能被拖动或浮出。
    Locked,
}

impl LeafDragPolicy {
    /// 是否允许离开当前叶子做停靠态搬迁 / 拆分（不包含浮出）。
    pub const fn allows_relocate(self) -> bool {
        matches!(self, Self::Free | Self::NoFloat)
    }

    /// 是否允许浮出成独立浮窗。
    pub const fn allows_float(self) -> bool {
        matches!(self, Self::Free)
    }
}

/// 挂在每个 `Node::Leaf` 上的策略：接受外来内容的规则 + 自身拖出的规则。
///
/// 默认全部放行（[`LeafDropPolicy::AllowAll`] + [`LeafDragPolicy::Free`]）。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct LeafPolicy {
    /// 外部内容落到本叶子时的接受策略。
    pub accept_drop: LeafDropPolicy,
    /// 本叶子内 tab / 整叶被拖出时的策略。
    pub tab_drag: LeafDragPolicy,
}

impl LeafPolicy {
    /// 逐字段构造策略。
    pub const fn new(accept_drop: LeafDropPolicy, tab_drag: LeafDragPolicy) -> Self {
        Self {
            accept_drop,
            tab_drag,
        }
    }

    /// 是否允许外部内容并入本叶子。
    pub const fn allows_append(self) -> bool {
        self.accept_drop.allows_append()
    }

    /// 是否允许在本叶子旁拆出新叶。
    pub const fn allows_split(self) -> bool {
        self.accept_drop.allows_split()
    }

    /// 是否允许本叶子的 tab / 整叶在停靠态下搬迁或拆分。
    pub const fn allows_relocate(self) -> bool {
        self.tab_drag.allows_relocate()
    }

    /// 是否允许本叶子的 tab / 整叶浮出成独立浮窗。
    pub const fn allows_float(self) -> bool {
        self.tab_drag.allows_float()
    }
}

/// 被 `LeafPolicy` 拒绝的操作类别，挂在 [`crate::TreeError::OperationForbidden`] 上。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum PolicyViolation {
    /// 试图把 tab / 整叶并入一个 `accept_drop != AllowAll` 的叶子。
    AppendForbidden,
    /// 试图在一个 `accept_drop == DenyAll` 的叶子旁拆分。
    SplitForbidden,
    /// 源叶子的 `tab_drag` 禁止 tab / 整叶离开本叶。
    MoveForbidden,
    /// 源叶子的 `tab_drag` 禁止浮出成浮窗。
    FloatForbidden,
}

impl PolicyViolation {
    /// 人类可读的原因描述，用于错误展示。
    pub const fn reason(self) -> &'static str {
        match self {
            Self::AppendForbidden => "leaf drop policy forbids appending into this leaf",
            Self::SplitForbidden => "leaf drop policy forbids splitting beside this leaf",
            Self::MoveForbidden => "leaf drag policy forbids moving tabs or the leaf out",
            Self::FloatForbidden => "leaf drag policy forbids tearing out into a floating surface",
        }
    }
}

/// 构造一个指向 `node` 的 [`crate::TreeError::OperationForbidden`]。
pub(crate) fn forbidden(node: NodeId, violation: PolicyViolation) -> crate::error::TreeError {
    crate::error::TreeError::OperationForbidden { node, violation }
}
