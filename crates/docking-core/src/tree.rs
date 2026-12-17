//! 布局树：分割方向、节点枚举、树本身，以及第一步要求的变更原语。

use std::collections::HashSet;

use crate::arena::Arena;
use crate::error::TreeError;
use crate::id::{GenerationalIndex, NodeId, TabId};
use crate::policy::{forbidden, LeafPolicy, PolicyViolation};

/// 一片叶子在跨 surface 搬迁时的完整内容（tabs + active + 策略）。
#[derive(Clone, Debug)]
pub(crate) struct LeafContent {
    /// 叶子内 tab，保持顺序。
    pub(crate) tabs: Vec<TabId>,
    /// 当前激活 tab 的下标。
    pub(crate) active: usize,
    /// 该叶子的策略。
    pub(crate) policy: LeafPolicy,
}

/// 分割方向。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Axis {
    /// 孩子左右排列（沿水平方向切分宽度）。
    Horizontal,
    /// 孩子上下排列（沿垂直方向切分高度）。
    Vertical,
}

/// 布局树节点。
///
/// [`Tree::validate`] 检查的不变量：
/// - `Split`：`children.len() >= 2`、`fractions.len() == children.len()`、每个
///   比例 ∈ `0.0..=1.0`、比例和与 1.0 的差不超过 `1e-4`、孩子互不相同且父节点唯一；
/// - `Leaf`：`tabs` 非空、`active < tabs.len()`。
#[derive(Clone, Debug, PartialEq)]
pub enum Node {
    /// 分割节点：把父矩形按 `fractions` 分给孩子。
    Split {
        /// 分割方向。
        axis: Axis,
        /// 孩子节点，至少两个且互不相同。
        children: Vec<NodeId>,
        /// 每个孩子占父矩形的比例，与 `children` 等长且和为 1（±1e-4）。
        fractions: Vec<f32>,
    },
    /// 叶子节点：承载一组 tab 与叶子级策略。
    Leaf {
        /// 该叶子里的 tab，非空。
        tabs: Vec<TabId>,
        /// 当前激活 tab 的下标，必须小于 `tabs.len()`。
        active: usize,
        /// 叶子级策略：外来内容接受规则与自身拖出规则。
        policy: LeafPolicy,
    },
}

/// 布局树。
///
/// 节点存放在 [`Arena`] 中、彼此用 [`NodeId`] 引用；`root` 为 `None` 即空树。
///
/// 所有变更方法遵循同一约定：**失败不改变任何状态**（包括 `revision`）；成功
/// 且实际产生变化时 `revision` 恰好加一（建树算一次变更，见
/// [`Tree::new_with_leaf`]）。
#[derive(Clone)]
pub struct Tree {
    pub(crate) nodes: Arena<Node>,
    pub(crate) root: Option<NodeId>,
    revision: u64,
}

impl Tree {
    /// 新建空树：`root()` 为 `None`，`revision()` 为 0。
    pub fn new() -> Self {
        Self {
            nodes: Arena::new(),
            root: None,
            revision: 0,
        }
    }

    /// 单调递增的版本号：任何成功的结构 / active / fraction 变更后加一。
    ///
    /// 渲染层可以用它判断是否需要在两帧之间重算布局。
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// 根节点；空树返回 `None`。
    pub fn root(&self) -> Option<NodeId> {
        self.root
    }

    /// 按 id 取节点；id 无效（已删除或 generation 不匹配）时返回 `None`。
    pub fn node(&self, id: NodeId) -> Option<&Node> {
        if self.nodes.generation(id.index()) != Some(id.generation()) {
            return None;
        }
        self.nodes.get(id.index())
    }

    /// arena 中占用的节点总数（split 与 leaf 都算）。
    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }

    /// 全树 tab 总数。
    pub fn tab_count(&self) -> usize {
        self.nodes
            .iter()
            .map(|(_, node)| match node {
                Node::Leaf { tabs, .. } => tabs.len(),
                Node::Split { .. } => 0,
            })
            .sum()
    }

    /// 建一棵只有一个叶子、根即该叶子的树。
    ///
    /// 新叶子的 `active` 为 0，`revision` 为 1（建树计一次变更）。
    ///
    /// # Errors
    ///
    /// - `tabs` 为空：返回 [`TreeError::InvalidState`]（叶子必须至少有一个 tab）；
    /// - `tabs` 内出现重复 id：返回 [`TreeError::DuplicateTab`]。
    pub fn new_with_leaf(tabs: Vec<TabId>) -> Result<Self, TreeError> {
        if tabs.is_empty() {
            return Err(TreeError::InvalidState(
                "a leaf must contain at least one tab",
            ));
        }
        let mut seen = HashSet::new();
        for tab in &tabs {
            if !seen.insert(*tab) {
                return Err(TreeError::DuplicateTab { tab: *tab });
            }
        }

        let mut nodes = Arena::new();
        let (index, generation) = nodes.insert(Node::Leaf {
            tabs,
            active: 0,
            policy: LeafPolicy::default(),
        });
        Ok(Self {
            nodes,
            root: Some(NodeId::new(GenerationalIndex::new(index, generation))),
            revision: 1,
        })
    }

    /// 建一棵只有一个叶子的树，叶子携带指定的 `active` 与 `policy`（crate 内部使用）。
    ///
    /// 用于 `tear_out_leaf` 等整叶跨 surface 搬迁时保留源叶子的激活项与策略。
    ///
    /// # Errors
    ///
    /// - `tabs` 为空：`InvalidState`；
    /// - `tabs` 内出现重复 id：`DuplicateTab`；
    /// - `active >= tabs.len()`：`InvalidState`。
    pub(crate) fn new_with_leaf_parts(
        tabs: Vec<TabId>,
        active: usize,
        policy: LeafPolicy,
    ) -> Result<Self, TreeError> {
        if tabs.is_empty() {
            return Err(TreeError::InvalidState(
                "a leaf must contain at least one tab",
            ));
        }
        if active >= tabs.len() {
            return Err(TreeError::InvalidState(
                "active index out of range for new leaf",
            ));
        }
        let mut seen = HashSet::new();
        for tab in &tabs {
            if !seen.insert(*tab) {
                return Err(TreeError::DuplicateTab { tab: *tab });
            }
        }

        let mut nodes = Arena::new();
        let (index, generation) = nodes.insert(Node::Leaf {
            tabs,
            active,
            policy,
        });
        Ok(Self {
            nodes,
            root: Some(NodeId::new(GenerationalIndex::new(index, generation))),
            revision: 1,
        })
    }

    /// 读取叶子当前的 [`LeafPolicy`]；`leaf` 不存在或不是叶子时返回 `None`。
    pub fn leaf_policy(&self, leaf: NodeId) -> Option<LeafPolicy> {
        match self.node(leaf)? {
            Node::Leaf { policy, .. } => Some(*policy),
            Node::Split { .. } => None,
        }
    }

    /// 设置叶子的 [`LeafPolicy`]。
    ///
    /// 策略实际发生变化时 `revision` 恰好加一；设置为相同策略是成功的空操作。
    ///
    /// # Errors
    ///
    /// - `leaf` 不存在或已失效：[`TreeError::NodeNotFound`]；
    /// - `leaf` 不是叶子：[`TreeError::NotALeaf`]。
    ///
    /// 失败时树完全不变。
    pub fn set_leaf_policy(&mut self, leaf: NodeId, policy: LeafPolicy) -> Result<(), TreeError> {
        let current = match self.node(leaf) {
            None => return Err(TreeError::NodeNotFound { node: leaf }),
            Some(Node::Split { .. }) => return Err(TreeError::NotALeaf { node: leaf }),
            Some(Node::Leaf { policy, .. }) => *policy,
        };
        if current == policy {
            return Ok(());
        }
        match self.nodes.get_mut(leaf.index()) {
            Some(Node::Leaf {
                policy: slot_policy,
                ..
            }) => {
                *slot_policy = policy;
            }
            _ => {
                return Err(TreeError::InvalidState(
                    "leaf disappeared during set_leaf_policy",
                ))
            }
        }
        self.revision += 1;
        Ok(())
    }

    /// 把 `target` 叶子换成一个 [`Node::Split`]，并在其孩子列表的 `index` 位置
    /// 放上新的叶子；返回**新叶子**（承载 `new_tabs`）的 id。
    ///
    /// 语义细节：
    /// - `target` 必须是叶子：`target` 自身的 `NodeId` 在调用后变成 Split，原叶子的
    ///   内容（原 `tabs` 与原 `active`）被移到新分配的叶子节点上；
    /// - `before == false` 时孩子顺序为 `[原叶, 新叶]`，`before == true` 时为
    ///   `[新叶, 原叶]`；两个比例都是 `0.5`；
    /// - 新叶子的 `active = 0`、策略为 [`LeafPolicy::default()`]；原叶子的
    ///   `active` 与策略保持不变；
    /// - 树规模从 1 个节点变成 3 个节点（target 变成 Split，再加两个叶子）。
    ///
    /// # Errors
    ///
    /// - `target` 不存在或已失效：`NodeNotFound`；
    /// - `target` 不是叶子：`NotALeaf`；
    /// - `target` 的 `accept_drop == DenyAll`：`OperationForbidden`；
    /// - `new_tabs` 为空：`InvalidState`；
    /// - `new_tabs` 内部重复：`DuplicateTab`；
    /// - `new_tabs` 中任一 tab 已存在于树中：`TabAlreadyExists`。
    ///
    /// 失败时树完全不变。
    pub fn split_leaf(
        &mut self,
        target: NodeId,
        axis: Axis,
        new_tabs: Vec<TabId>,
        before: bool,
    ) -> Result<NodeId, TreeError> {
        let target_policy = match self.node(target) {
            None => return Err(TreeError::NodeNotFound { node: target }),
            Some(Node::Split { .. }) => return Err(TreeError::NotALeaf { node: target }),
            Some(Node::Leaf { policy, .. }) => *policy,
        };
        if !target_policy.allows_split() {
            return Err(forbidden(target, PolicyViolation::SplitForbidden));
        }

        if new_tabs.is_empty() {
            return Err(TreeError::InvalidState(
                "new leaf must contain at least one tab",
            ));
        }
        let mut seen = HashSet::new();
        for tab in &new_tabs {
            if !seen.insert(*tab) {
                return Err(TreeError::DuplicateTab { tab: *tab });
            }
        }
        for tab in &new_tabs {
            if self.find_tab(*tab).is_some() {
                return Err(TreeError::TabAlreadyExists { tab: *tab });
            }
        }

        let new_leaf =
            self.replace_leaf_with_split(target, axis, new_tabs, 0, LeafPolicy::default(), before)?;
        self.revision += 1;
        Ok(new_leaf)
    }

    /// 删除一个 tab 并返回它。
    ///
    /// 叶子因此变空时会 collapse：兄弟节点上提到父节点的位置，父 Split 被释放；
    /// 若被删的是根叶子的最后一个 tab，则整棵树变空（`root() == None`、
    /// `node_count() == 0`）。
    ///
    /// 叶子内部的 `active` 下标会自动调整，保证始终指向一个存在的 tab
    /// （删除激活项时选择后一个，没有了就选前一个）。
    ///
    /// # Errors
    ///
    /// 树中不存在该 tab 时返回 [`TreeError::TabNotFound`]，且树完全不变。
    pub fn remove_tab(&mut self, tab: TabId) -> Result<TabId, TreeError> {
        let (leaf_id, tab_index) = self.find_tab(tab).ok_or(TreeError::TabNotFound { tab })?;
        self.detach_tab_at(leaf_id, tab_index)?;
        self.revision += 1;
        Ok(tab)
    }

    /// 向 `leaf` 末尾追加一个 tab，并把该叶子的激活项切到新追加的 tab。
    ///
    /// 语义：
    /// - 新 tab 追加在 `tabs` 末尾，`active` 指向它；
    /// - 该叶子原有 tab 的顺序与策略保持不变；
    /// - 成功时 `revision` 恰好加一。
    ///
    /// 用于 `Command::Move` 的「并入叶子」（`DropTarget::Append`）落点。
    ///
    /// # Errors
    ///
    /// - `leaf` 不存在或已失效：[`TreeError::NodeNotFound`]；
    /// - `leaf` 不是叶子：[`TreeError::NotALeaf`]；
    /// - `leaf` 的 `accept_drop != AllowAll`：[`TreeError::OperationForbidden`]；
    /// - `tab` 已存在于树中：[`TreeError::TabAlreadyExists`]。
    ///
    /// 失败时树完全不变（包括 `revision`）。
    pub fn append_tab(&mut self, leaf: NodeId, tab: TabId) -> Result<(), TreeError> {
        let leaf_policy = match self.node(leaf) {
            None => return Err(TreeError::NodeNotFound { node: leaf }),
            Some(Node::Split { .. }) => return Err(TreeError::NotALeaf { node: leaf }),
            Some(Node::Leaf { policy, .. }) => *policy,
        };
        if !leaf_policy.allows_append() {
            return Err(forbidden(leaf, PolicyViolation::AppendForbidden));
        }
        if self.find_tab(tab).is_some() {
            return Err(TreeError::TabAlreadyExists { tab });
        }
        match self.nodes.get_mut(leaf.index()) {
            Some(Node::Leaf { tabs, active, .. }) => {
                tabs.push(tab);
                *active = tabs.len() - 1;
            }
            _ => {
                return Err(TreeError::InvalidState(
                    "leaf disappeared during append_tab",
                ))
            }
        }
        self.revision += 1;
        Ok(())
    }

    /// 把 `tab` 原子地移动到 `target_leaf` 的末尾并激活它。
    ///
    /// 语义：
    /// - `tab` 已在 `target_leaf` 中：只把它设为该叶子的激活项；它本来就是
    ///   激活项时视为成功空操作，`revision` 不变；
    /// - 跨叶子迁移：先从源叶子移除 `tab`（源叶子的 `active` 按与
    ///   [`Tree::remove_tab`] 相同的规则调整）；源叶子因此变空时立即塌缩、
    ///   兄弟上提，但不会使 `target_leaf` 悬垂；随后把 `tab` 追加到
    ///   `target_leaf` 末尾并激活；
    /// - 跨叶子迁移成功时 `revision` 恰好加一；目标叶子保留自己的策略；
    /// - 同叶激活不受源叶子 `tab_drag` 限制（不是搬出叶子）。
    ///
    /// 校验顺序：先校验 `target_leaf`，再查找 `tab`。
    ///
    /// # Errors
    ///
    /// - `target_leaf` 不存在或已失效：[`TreeError::NodeNotFound`]；
    /// - `target_leaf` 不是叶子：[`TreeError::NotALeaf`]；
    /// - 树中找不到 `tab`：[`TreeError::TabNotFound`]；
    /// - 跨叶子迁移时源叶子 `tab_drag` 禁止移出：`OperationForbidden`；
    /// - 跨叶子迁移时目标叶子 `accept_drop != AllowAll`：`OperationForbidden`。
    ///
    /// 失败时树完全不变（包括 `revision`）。
    pub fn move_tab_to_leaf(&mut self, tab: TabId, target_leaf: NodeId) -> Result<(), TreeError> {
        let target_policy = match self.node(target_leaf) {
            None => return Err(TreeError::NodeNotFound { node: target_leaf }),
            Some(Node::Split { .. }) => return Err(TreeError::NotALeaf { node: target_leaf }),
            Some(Node::Leaf { policy, .. }) => *policy,
        };
        let (source_leaf, tab_index) = self.find_tab(tab).ok_or(TreeError::TabNotFound { tab })?;
        if source_leaf == target_leaf {
            return self.activate(tab);
        }
        let Some(source_policy) = self.leaf_policy(source_leaf) else {
            return Err(TreeError::InvalidState(
                "a located tab must belong to a leaf",
            ));
        };
        if !source_policy.allows_relocate() {
            return Err(forbidden(source_leaf, PolicyViolation::MoveForbidden));
        }
        if !target_policy.allows_append() {
            return Err(forbidden(target_leaf, PolicyViolation::AppendForbidden));
        }

        self.detach_tab_at(source_leaf, tab_index)?;
        match self.nodes.get_mut(target_leaf.index()) {
            Some(Node::Leaf { tabs, active, .. }) => {
                tabs.push(tab);
                *active = tabs.len() - 1;
            }
            _ => {
                return Err(TreeError::InvalidState(
                    "target leaf disappeared during move_tab_to_leaf",
                ))
            }
        }
        self.revision += 1;
        Ok(())
    }

    /// 把 `tab` 原子地移动到 `target_leaf` 旁边的新叶子中：把 `target_leaf`
    /// 原地换成 Split，并用新叶子承载 `tab`。
    ///
    /// 语义：
    /// - `insert_before == true` 时孩子顺序为 `[新叶(承载 tab), 原叶内容]`，
    ///   否则为 `[原叶内容, 新叶(承载 tab)]`；两个比例都是 `0.5`；
    /// - 与 [`Tree::split_leaf`] 一致，`target_leaf` 自身的 `NodeId` 变成
    ///   Split，原叶子的 tabs 与 active 搬到一个新分配的叶子节点；跨叶迁移时
    ///   原 active 保持不变，同叶多 tab 时按移除后的下标调整；
    /// - 返回承载 `tab` 的**新叶子** `NodeId`，其 `active = 0`、策略为
    ///   [`LeafPolicy::default()`]；原目标叶子的策略保持不变；
    /// - 跨叶子迁移时先从源叶子移除 `tab`；源叶子因此变空时立即塌缩，但不会
    ///   使 `target_leaf` 悬垂；
    /// - 同叶多 tab：先从该叶子移除 `tab`，再对原叶子执行上述拆分；
    /// - 成功时 `revision` 恰好加一。
    ///
    /// 校验顺序：先校验 `target_leaf`，再查找 `tab`，最后检查单 tab 自拆。
    ///
    /// # Errors
    ///
    /// - `target_leaf` 不存在或已失效：[`TreeError::NodeNotFound`]；
    /// - `target_leaf` 不是叶子：[`TreeError::NotALeaf`]；
    /// - 树中找不到 `tab`：[`TreeError::TabNotFound`]；
    /// - `tab` 是 `target_leaf` 唯一的 tab（向自身 split 会留下空叶子）：
    ///   [`TreeError::SingleTabSelfSplit`]；
    /// - 源叶子 `tab_drag` 禁止移出：`OperationForbidden`；
    /// - 目标叶子 `accept_drop == DenyAll`：`OperationForbidden`。
    ///
    /// 失败时树完全不变（包括 `revision`）。
    pub fn move_tab_to_split(
        &mut self,
        tab: TabId,
        target_leaf: NodeId,
        axis: Axis,
        insert_before: bool,
    ) -> Result<NodeId, TreeError> {
        let (target_len, target_policy) = match self.node(target_leaf) {
            None => return Err(TreeError::NodeNotFound { node: target_leaf }),
            Some(Node::Split { .. }) => return Err(TreeError::NotALeaf { node: target_leaf }),
            Some(Node::Leaf { tabs, policy, .. }) => (tabs.len(), *policy),
        };
        let (source_leaf, tab_index) = self.find_tab(tab).ok_or(TreeError::TabNotFound { tab })?;
        if source_leaf == target_leaf && target_len == 1 {
            return Err(TreeError::SingleTabSelfSplit { node: target_leaf });
        }
        let Some(source_policy) = self.leaf_policy(source_leaf) else {
            return Err(TreeError::InvalidState(
                "a located tab must belong to a leaf",
            ));
        };
        if !source_policy.allows_relocate() {
            return Err(forbidden(source_leaf, PolicyViolation::MoveForbidden));
        }
        if !target_policy.allows_split() {
            return Err(forbidden(target_leaf, PolicyViolation::SplitForbidden));
        }

        self.detach_tab_at(source_leaf, tab_index)?;
        let new_leaf = self.replace_leaf_with_split(
            target_leaf,
            axis,
            vec![tab],
            0,
            LeafPolicy::default(),
            insert_before,
        )?;
        self.revision += 1;
        Ok(new_leaf)
    }

    /// 原子地摘出整片叶子：返回它的 tabs 列表（保持叶子内顺序），并释放该叶子。
    ///
    /// 塌缩规则与 [`Tree::remove_tab`] 删空叶子相同：
    /// - 被摘出的是根叶子：整棵树变空（`root() == None`、`node_count() == 0`）；
    /// - 父 split 仍有至少两个孩子（例如来自快照恢复的多叉 split）：只移除该
    ///   孩子并归一化剩余比例；
    /// - 父 split 只剩一个孩子：兄弟上提到祖父（或成为新的 root），父 split
    ///   与被摘出的叶子一起释放；
    /// - 成功时 `revision` 恰好加一。
    ///
    /// 为 `Command::Float` / 后续 `tear_out` 提供底座：摘出成功后由调用方把
    /// 返回的 tabs 放进新 surface。
    ///
    /// # Errors
    ///
    /// - `leaf` 不存在或已失效：[`TreeError::NodeNotFound`]；
    /// - `leaf` 不是叶子：[`TreeError::NotALeaf`]。
    ///
    /// 失败时树完全不变（包括 `revision`）。
    pub fn extract_leaf(&mut self, leaf: NodeId) -> Result<Vec<TabId>, TreeError> {
        let content = self.leaf_content(leaf)?;
        self.collapse_leaf(leaf)?;
        self.revision += 1;
        Ok(content.tabs)
    }

    /// 激活一个 tab（把所属叶子的 `active` 指向它）。
    ///
    /// 它已经是激活项时视为成功的空操作，`revision` 不变。
    ///
    /// # Errors
    ///
    /// 树中不存在该 tab 时返回 [`TreeError::TabNotFound`]，树不变。
    pub fn activate(&mut self, tab: TabId) -> Result<(), TreeError> {
        let (leaf_id, tab_index) = self.find_tab(tab).ok_or(TreeError::TabNotFound { tab })?;
        let changed = match self.nodes.get_mut(leaf_id.index()) {
            Some(Node::Leaf { active, .. }) => {
                let previous = *active;
                *active = tab_index;
                previous != tab_index
            }
            _ => {
                return Err(TreeError::InvalidState(
                    "a located tab must belong to a leaf",
                ))
            }
        };
        if changed {
            self.revision += 1;
        }
        Ok(())
    }

    /// 把 `split` 的第 `index` 个孩子的比例设为 `fraction`。
    ///
    /// 其余孩子的比例按原有相对大小缩放，使比例和保持为 1；`fraction` 必须是有
    /// 限值且位于 `0.0..=1.0`（`0` 和 `1` 都允许）。
    ///
    /// # Errors
    ///
    /// - `split` 不存在或已失效：`NodeNotFound`；
    /// - `split` 不是 Split：`NotALeaf`；
    /// - `index` 越界：`FractionIndexOutOfRange`；
    /// - `fraction` 非有限或不在 `0.0..=1.0`：`InvalidFraction`。
    ///
    /// 失败时树完全不变；比例实际没有变化时 `revision` 也不变。
    pub fn set_fraction(
        &mut self,
        split: NodeId,
        index: usize,
        fraction: f32,
    ) -> Result<(), TreeError> {
        let fractions_len = match self.node(split) {
            None => return Err(TreeError::NodeNotFound { node: split }),
            Some(Node::Leaf { .. }) => return Err(TreeError::NotALeaf { node: split }),
            Some(Node::Split { fractions, .. }) => fractions.len(),
        };
        if index >= fractions_len {
            return Err(TreeError::FractionIndexOutOfRange {
                node: split,
                index,
                len: fractions_len,
            });
        }
        if !fraction.is_finite() || !(0.0..=1.0).contains(&fraction) {
            return Err(TreeError::InvalidFraction {
                index,
                value: fraction,
            });
        }

        let Some(Node::Split { fractions, .. }) = self.nodes.get_mut(split.index()) else {
            return Err(TreeError::InvalidState(
                "split disappeared during set_fraction",
            ));
        };
        let previous = fractions.clone();
        fractions[index] = fraction;
        rescale_others(fractions, index);
        normalize_fractions(fractions);
        if *fractions == previous {
            return Ok(());
        }
        self.revision += 1;
        Ok(())
    }

    /// 在整棵树的根边缘加入新的叶子：把原根包进一个新的根 Split，孩子顺序由
    /// `insert_before` 决定（`true` 时新叶在前），两个比例都是 `0.5`。
    ///
    /// 返回新叶子的 `NodeId`，其 `active = 0`、策略为 [`LeafPolicy::default()`]。
    /// 空树没有可拆分的根，此时直接把 `tabs` 作为唯一根叶子建立（等价于仅含一个
    /// 叶子的树），`revision` 仍从 0 变为 1。
    ///
    /// # Errors
    ///
    /// - `tabs` 为空：`InvalidState`；
    /// - `tabs` 内部重复：`DuplicateTab`；
    /// - `tabs` 中任一 tab 已存在于树中：`TabAlreadyExists`。
    ///
    /// 失败时树完全不变。
    pub fn split_root(
        &mut self,
        axis: Axis,
        tabs: Vec<TabId>,
        insert_before: bool,
    ) -> Result<NodeId, TreeError> {
        self.validate_new_tabs(&tabs)?;
        let new_leaf =
            self.insert_root_split_raw(axis, tabs, 0, LeafPolicy::default(), insert_before);
        self.revision += 1;
        Ok(new_leaf)
    }

    /// 把 `tab` 从当前叶子摘下，放到整棵树根边缘的新叶子里。
    ///
    /// 源叶子因此变空时立即塌缩；新叶子采用 [`LeafPolicy::default()`]、
    /// `active = 0`。若整棵树原本只有这一个叶子且只有这一个 tab，则目标状态与
    /// 当前状态相同，返回原叶子 id 且 `revision` 不变。
    ///
    /// # Errors
    ///
    /// - 树中找不到 `tab`：`TabNotFound`；
    /// - 源叶子 `tab_drag` 禁止移出：`OperationForbidden`。
    ///
    /// 失败时树完全不变。
    pub fn move_tab_to_root_split(
        &mut self,
        tab: TabId,
        axis: Axis,
        insert_before: bool,
    ) -> Result<NodeId, TreeError> {
        let (source_leaf, tab_index) = self.find_tab(tab).ok_or(TreeError::TabNotFound { tab })?;
        let Some(source_policy) = self.leaf_policy(source_leaf) else {
            return Err(TreeError::InvalidState(
                "a located tab must belong to a leaf",
            ));
        };
        if !source_policy.allows_relocate() {
            return Err(forbidden(source_leaf, PolicyViolation::MoveForbidden));
        }
        if self.root == Some(source_leaf) && self.node_count() == 1 {
            let only_tab = self
                .leaf_tabs(source_leaf)
                .is_some_and(|tabs| tabs.len() == 1);
            if only_tab {
                return Ok(source_leaf);
            }
        }

        self.detach_tab_at(source_leaf, tab_index)?;
        let new_leaf =
            self.insert_root_split_raw(axis, vec![tab], 0, LeafPolicy::default(), insert_before);
        self.revision += 1;
        Ok(new_leaf)
    }

    /// 把整片叶子 `src_leaf` 并入已有叶子 `dst_leaf`。
    ///
    /// 语义：
    /// - 源叶子的 tabs 按原顺序追加到目标叶子末尾；目标叶子激活项改为被并入的
    ///   源激活 tab（偏移 `dst_len + src_active`）；
    /// - 目标叶子保留自己的 [`LeafPolicy`]；源叶子随后释放并塌缩父节点；
    /// - 拒绝把叶子并入自身（[`TreeError::SelfMove`]）。
    ///
    /// # Errors
    ///
    /// - `src_leaf` / `dst_leaf` 不存在或已失效：`NodeNotFound`；
    /// - 任一目标不是叶子：`NotALeaf`；
    /// - `src_leaf == dst_leaf`：`SelfMove`；
    /// - 源叶子 `tab_drag` 禁止移出：`OperationForbidden`；
    /// - 目标叶子 `accept_drop != AllowAll`：`OperationForbidden`。
    ///
    /// 失败时树完全不变（包括 `revision`）。
    pub fn move_leaf_to_leaf(
        &mut self,
        src_leaf: NodeId,
        dst_leaf: NodeId,
    ) -> Result<(), TreeError> {
        let (source_policy, target_policy) = self.two_leaf_policies(src_leaf, dst_leaf)?;
        if !source_policy.allows_relocate() {
            return Err(forbidden(src_leaf, PolicyViolation::MoveForbidden));
        }
        if !target_policy.allows_append() {
            return Err(forbidden(dst_leaf, PolicyViolation::AppendForbidden));
        }
        let content = self.leaf_content(src_leaf)?;
        self.collapse_leaf(src_leaf)?;
        self.append_leaf_contents_raw(dst_leaf, &content.tabs, content.active)?;
        self.revision += 1;
        Ok(())
    }

    /// 把整片叶子 `src_leaf` 搬到 `dst_leaf` 旁边的新叶子里（在 `dst_leaf` 的
    /// 位置拆成 Split）。
    ///
    /// 语义：
    /// - 新叶子完整继承源叶子的 tabs、`active` 与 [`LeafPolicy`]；
    /// - 原 `dst_leaf` 的内容（与其策略）搬到另一个新分配的孩子上，`dst_leaf`
    ///   自身的 `NodeId` 变成 Split；`insert_before` 决定孩子在 Split 里的先后；
    /// - 返回承载源叶子内容的新叶子 `NodeId`；
    /// - 拒绝把叶子拆分到自身旁边（[`TreeError::SelfMove`]）。
    ///
    /// # Errors
    ///
    /// - `src_leaf` / `dst_leaf` 不存在或已失效：`NodeNotFound`；
    /// - 任一目标不是叶子：`NotALeaf`；
    /// - `src_leaf == dst_leaf`：`SelfMove`；
    /// - 源叶子 `tab_drag` 禁止移出：`OperationForbidden`；
    /// - 目标叶子 `accept_drop == DenyAll`：`OperationForbidden`。
    ///
    /// 失败时树完全不变（包括 `revision`）。
    pub fn move_leaf_to_split(
        &mut self,
        src_leaf: NodeId,
        dst_leaf: NodeId,
        axis: Axis,
        insert_before: bool,
    ) -> Result<NodeId, TreeError> {
        let (source_policy, target_policy) = self.two_leaf_policies(src_leaf, dst_leaf)?;
        if !source_policy.allows_relocate() {
            return Err(forbidden(src_leaf, PolicyViolation::MoveForbidden));
        }
        if !target_policy.allows_split() {
            return Err(forbidden(dst_leaf, PolicyViolation::SplitForbidden));
        }
        let content = self.leaf_content(src_leaf)?;
        self.collapse_leaf(src_leaf)?;
        let new_leaf = self.replace_leaf_with_split(
            dst_leaf,
            axis,
            content.tabs,
            content.active,
            content.policy,
            insert_before,
        )?;
        self.revision += 1;
        Ok(new_leaf)
    }

    /// 把整片叶子搬到整棵树的根边缘（根 Split）：新叶子完整继承源叶子的
    /// tabs、`active` 与 [`LeafPolicy`]。
    ///
    /// 若源叶子本来就是整棵树的唯一根叶子，目标布局与当前相同：返回原叶子 id
    /// 且 `revision` 不变。
    ///
    /// # Errors
    ///
    /// - `src_leaf` 不存在或已失效：`NodeNotFound`；
    /// - `src_leaf` 不是叶子：`NotALeaf`；
    /// - 源叶子 `tab_drag` 禁止移出：`OperationForbidden`。
    ///
    /// 失败时树完全不变（包括 `revision`）。
    pub fn move_leaf_to_root_split(
        &mut self,
        src_leaf: NodeId,
        axis: Axis,
        insert_before: bool,
    ) -> Result<NodeId, TreeError> {
        let source_policy = match self.node(src_leaf) {
            None => return Err(TreeError::NodeNotFound { node: src_leaf }),
            Some(Node::Split { .. }) => return Err(TreeError::NotALeaf { node: src_leaf }),
            Some(Node::Leaf { policy, .. }) => *policy,
        };
        if !source_policy.allows_relocate() {
            return Err(forbidden(src_leaf, PolicyViolation::MoveForbidden));
        }
        if self.root == Some(src_leaf) {
            return Ok(src_leaf);
        }
        let content = self.leaf_content(src_leaf)?;
        self.collapse_leaf(src_leaf)?;
        let new_leaf = self.insert_root_split_raw(
            axis,
            content.tabs,
            content.active,
            content.policy,
            insert_before,
        );
        self.revision += 1;
        Ok(new_leaf)
    }

    /// 读取叶子的完整内容（tabs + active + policy），供跨 surface 搬迁使用。
    pub(crate) fn leaf_content(&self, leaf: NodeId) -> Result<LeafContent, TreeError> {
        match self.node(leaf) {
            None => Err(TreeError::NodeNotFound { node: leaf }),
            Some(Node::Split { .. }) => Err(TreeError::NotALeaf { node: leaf }),
            Some(Node::Leaf {
                tabs,
                active,
                policy,
            }) => Ok(LeafContent {
                tabs: tabs.clone(),
                active: *active,
                policy: *policy,
            }),
        }
    }

    /// 整叶摘出并返回完整内容，随后塌缩父节点；`revision` 恰好加一。
    pub(crate) fn take_leaf_content(&mut self, leaf: NodeId) -> Result<LeafContent, TreeError> {
        let content = self.leaf_content(leaf)?;
        self.collapse_leaf(leaf)?;
        self.revision += 1;
        Ok(content)
    }

    /// 把一组 tabs 追加到 `dst_leaf` 末尾并激活其中第 `active_within` 个；
    /// 保留目标叶子策略，`revision` 恰好加一。
    pub(crate) fn append_tabs_to_leaf(
        &mut self,
        dst_leaf: NodeId,
        tabs: &[TabId],
        active_within: usize,
    ) -> Result<(), TreeError> {
        self.append_leaf_contents_raw(dst_leaf, tabs, active_within)?;
        self.revision += 1;
        Ok(())
    }

    /// 在 `target_leaf` 旁拆出承载 `content` 的新叶子（继承内容里的 active 与
    /// policy）；目标叶子策略必须允许拆分，`revision` 恰好加一。
    pub(crate) fn split_leaf_with_content(
        &mut self,
        target_leaf: NodeId,
        axis: Axis,
        content: LeafContent,
        insert_before: bool,
    ) -> Result<NodeId, TreeError> {
        let target_policy = match self.node(target_leaf) {
            None => return Err(TreeError::NodeNotFound { node: target_leaf }),
            Some(Node::Split { .. }) => return Err(TreeError::NotALeaf { node: target_leaf }),
            Some(Node::Leaf { policy, .. }) => *policy,
        };
        if !target_policy.allows_split() {
            return Err(forbidden(target_leaf, PolicyViolation::SplitForbidden));
        }
        self.validate_new_tabs(&content.tabs)?;
        if content.active >= content.tabs.len() {
            return Err(TreeError::InvalidState(
                "active index out of range for split leaf",
            ));
        }
        let new_leaf = self.replace_leaf_with_split(
            target_leaf,
            axis,
            content.tabs,
            content.active,
            content.policy,
            insert_before,
        )?;
        self.revision += 1;
        Ok(new_leaf)
    }

    /// 把 `content` 作为新叶子放到整棵树根边缘（空树则成为根叶子），保留其
    /// active 与 policy；`revision` 恰好加一。
    pub(crate) fn place_leaf_at_root_split(
        &mut self,
        axis: Axis,
        content: LeafContent,
        insert_before: bool,
    ) -> Result<NodeId, TreeError> {
        self.validate_new_tabs(&content.tabs)?;
        if content.active >= content.tabs.len() {
            return Err(TreeError::InvalidState(
                "active index out of range for root split leaf",
            ));
        }
        let new_leaf = self.insert_root_split_raw(
            axis,
            content.tabs,
            content.active,
            content.policy,
            insert_before,
        );
        self.revision += 1;
        Ok(new_leaf)
    }

    /// 校验两片叶子都存在且为叶子、且互不相同，返回 `(source_policy, target_policy)`。
    fn two_leaf_policies(
        &self,
        src_leaf: NodeId,
        dst_leaf: NodeId,
    ) -> Result<(LeafPolicy, LeafPolicy), TreeError> {
        let source_policy = match self.node(src_leaf) {
            None => return Err(TreeError::NodeNotFound { node: src_leaf }),
            Some(Node::Split { .. }) => return Err(TreeError::NotALeaf { node: src_leaf }),
            Some(Node::Leaf { policy, .. }) => *policy,
        };
        let target_policy = match self.node(dst_leaf) {
            None => return Err(TreeError::NodeNotFound { node: dst_leaf }),
            Some(Node::Split { .. }) => return Err(TreeError::NotALeaf { node: dst_leaf }),
            Some(Node::Leaf { policy, .. }) => *policy,
        };
        if src_leaf == dst_leaf {
            return Err(TreeError::SelfMove { node: src_leaf });
        }
        Ok((source_policy, target_policy))
    }

    /// 校验一组准备进入本树的 tabs：非空、内部不重复、尚未存在于树中。
    fn validate_new_tabs(&self, tabs: &[TabId]) -> Result<(), TreeError> {
        if tabs.is_empty() {
            return Err(TreeError::InvalidState(
                "a leaf must contain at least one tab",
            ));
        }
        let mut seen = HashSet::new();
        for tab in tabs {
            if !seen.insert(*tab) {
                return Err(TreeError::DuplicateTab { tab: *tab });
            }
        }
        for tab in tabs {
            if self.find_tab(*tab).is_some() {
                return Err(TreeError::TabAlreadyExists { tab: *tab });
            }
        }
        Ok(())
    }

    /// 在根边缘分配新叶子（必要时分配新的根 Split）；不修改 `revision`。
    fn insert_root_split_raw(
        &mut self,
        axis: Axis,
        tabs: Vec<TabId>,
        active: usize,
        policy: LeafPolicy,
        insert_before: bool,
    ) -> NodeId {
        let (new_index, new_generation) = self.nodes.insert(Node::Leaf {
            tabs,
            active,
            policy,
        });
        let new_leaf = NodeId::new(GenerationalIndex::new(new_index, new_generation));
        match self.root {
            Some(old_root) => {
                let (children, fractions) = if insert_before {
                    (vec![new_leaf, old_root], vec![0.5, 0.5])
                } else {
                    (vec![old_root, new_leaf], vec![0.5, 0.5])
                };
                let (split_index, split_generation) = self.nodes.insert(Node::Split {
                    axis,
                    children,
                    fractions,
                });
                self.root = Some(NodeId::new(GenerationalIndex::new(
                    split_index,
                    split_generation,
                )));
            }
            None => {
                self.root = Some(new_leaf);
            }
        }
        new_leaf
    }

    /// 把 `tabs` 追加到 `dst_leaf` 末尾并设置相对激活项；不修改 `revision`。
    fn append_leaf_contents_raw(
        &mut self,
        dst_leaf: NodeId,
        tabs: &[TabId],
        active_within: usize,
    ) -> Result<(), TreeError> {
        let target_policy = match self.node(dst_leaf) {
            None => return Err(TreeError::NodeNotFound { node: dst_leaf }),
            Some(Node::Split { .. }) => return Err(TreeError::NotALeaf { node: dst_leaf }),
            Some(Node::Leaf { policy, .. }) => *policy,
        };
        if !target_policy.allows_append() {
            return Err(forbidden(dst_leaf, PolicyViolation::AppendForbidden));
        }
        if tabs.is_empty() {
            return Err(TreeError::InvalidState(
                "appended content must contain at least one tab",
            ));
        }
        if active_within >= tabs.len() {
            return Err(TreeError::InvalidState(
                "active index out of range for appended content",
            ));
        }
        let mut seen = HashSet::new();
        for tab in tabs {
            if !seen.insert(*tab) {
                return Err(TreeError::DuplicateTab { tab: *tab });
            }
            if self.find_tab(*tab).is_some() {
                return Err(TreeError::TabAlreadyExists { tab: *tab });
            }
        }
        let Some(Node::Leaf {
            tabs: target_tabs,
            active,
            ..
        }) = self.nodes.get_mut(dst_leaf.index())
        else {
            return Err(TreeError::InvalidState(
                "target leaf disappeared while appending content",
            ));
        };
        let previous_len = target_tabs.len();
        target_tabs.extend_from_slice(tabs);
        *active = previous_len + active_within;
        Ok(())
    }

    /// 由快照恢复得到的、已经校验过的 arena 内容构造树（crate 内部使用）。
    ///
    /// 调用方负责保证 `nodes` / `root` 满足 [`Tree::validate`] 的全部不变式；
    /// 恢复是一次建树变更，因此非空树的 `revision` 为 1，空树为 0。
    ///
    /// 该方法不通过公开变更原语重建，因为原语只能「把一个叶子换成两个叶子」，
    /// 无法表达任意深度的快照结构。
    #[cfg(feature = "serde")]
    pub(crate) fn from_restored_parts(nodes: Arena<Node>, root: Option<NodeId>) -> Self {
        let revision = if root.is_some() { 1 } else { 0 };
        Self {
            nodes,
            root,
            revision,
        }
    }

    /// 查找 tab 所在的叶子及它在叶子里的下标。
    pub fn find_tab(&self, tab: TabId) -> Option<(NodeId, usize)> {
        for (index, node) in self.nodes.iter() {
            if let Node::Leaf { tabs, .. } = node {
                if let Some(position) = tabs.iter().position(|candidate| *candidate == tab) {
                    let generation = self
                        .nodes
                        .generation(index)
                        .expect("an occupied slot always has a generation");
                    return Some((
                        NodeId::new(GenerationalIndex::new(index, generation)),
                        position,
                    ));
                }
            }
        }
        None
    }

    /// 叶子的 tab 列表；`leaf` 不是有效叶子时返回 `None`。
    pub fn leaf_tabs(&self, leaf: NodeId) -> Option<&[TabId]> {
        match self.node(leaf) {
            Some(Node::Leaf { tabs, .. }) => Some(tabs),
            _ => None,
        }
    }

    /// 叶子当前激活的 tab；`leaf` 不是有效叶子时返回 `None`。
    pub fn active_tab(&self, leaf: NodeId) -> Option<TabId> {
        match self.node(leaf)? {
            Node::Leaf { tabs, active, .. } => tabs.get(*active).copied(),
            Node::Split { .. } => None,
        }
    }

    /// 遍历所有叶子，产出 `(NodeId, &Node)`。
    pub fn iter_leaves(&self) -> impl Iterator<Item = (NodeId, &Node)> + '_ {
        self.nodes
            .iter()
            .filter_map(move |(index, node)| match node {
                Node::Leaf { .. } => {
                    let generation = self.nodes.generation(index)?;
                    Some((NodeId::new(GenerationalIndex::new(index, generation)), node))
                }
                Node::Split { .. } => None,
            })
    }

    /// 把已校验为叶子的 `target` 原地换成 Split，原叶子内容（含策略）搬到新分配
    /// 的叶子节点，`new_tabs`（含指定 `active` 与 `policy`）放进另一个新叶子；
    /// 不修改 `revision`。
    ///
    /// 调用方负责保证 `new_tabs` 非空、`new_active < new_tabs.len()`，且不与树中
    /// 已有 tab 重复。
    fn replace_leaf_with_split(
        &mut self,
        target: NodeId,
        axis: Axis,
        new_tabs: Vec<TabId>,
        new_active: usize,
        new_policy: LeafPolicy,
        before: bool,
    ) -> Result<NodeId, TreeError> {
        let (old_tabs, old_active, old_policy) = match self.node(target) {
            Some(Node::Leaf {
                tabs,
                active,
                policy,
            }) => (tabs.clone(), *active, *policy),
            Some(Node::Split { .. }) => return Err(TreeError::NotALeaf { node: target }),
            None => return Err(TreeError::NodeNotFound { node: target }),
        };
        debug_assert!(
            !new_tabs.is_empty(),
            "caller must validate that new_tabs is non-empty"
        );
        debug_assert!(
            new_active < new_tabs.len(),
            "caller must validate that new_active is in range"
        );

        let (old_index, old_generation) = self.nodes.insert(Node::Leaf {
            tabs: old_tabs,
            active: old_active,
            policy: old_policy,
        });
        let old_leaf = NodeId::new(GenerationalIndex::new(old_index, old_generation));

        let (new_index, new_generation) = self.nodes.insert(Node::Leaf {
            tabs: new_tabs,
            active: new_active,
            policy: new_policy,
        });
        let new_leaf = NodeId::new(GenerationalIndex::new(new_index, new_generation));

        let (children, fractions) = if before {
            (vec![new_leaf, old_leaf], vec![0.5, 0.5])
        } else {
            (vec![old_leaf, new_leaf], vec![0.5, 0.5])
        };

        let slot = self
            .nodes
            .get_mut(target.index())
            .expect("target was validated as an occupied leaf");
        *slot = Node::Split {
            axis,
            children,
            fractions,
        };
        Ok(new_leaf)
    }

    /// 从已知属于 `leaf_id` 的叶子移除 `tab_index`，叶子变空时塌缩；不修改
    /// `revision`。调用方负责 `leaf_id` 是有效叶子且 `tab_index` 在范围内。
    fn detach_tab_at(&mut self, leaf_id: NodeId, tab_index: usize) -> Result<(), TreeError> {
        let leaf_len = match self.node(leaf_id) {
            Some(Node::Leaf { tabs, .. }) => {
                if tab_index >= tabs.len() {
                    return Err(TreeError::InvalidState("tab index out of range for leaf"));
                }
                tabs.len()
            }
            Some(Node::Split { .. }) => {
                return Err(TreeError::InvalidState(
                    "a located tab must belong to a leaf",
                ))
            }
            None => return Err(TreeError::InvalidState("located leaf disappeared")),
        };
        if leaf_len == 1 {
            return self.collapse_leaf(leaf_id);
        }
        match self.nodes.get_mut(leaf_id.index()) {
            Some(Node::Leaf { tabs, active, .. }) => {
                tabs.remove(tab_index);
                if *active > tab_index {
                    *active -= 1;
                } else if *active == tab_index {
                    *active = tab_index.min(tabs.len() - 1);
                }
                Ok(())
            }
            _ => Err(TreeError::InvalidState(
                "leaf disappeared while detaching a tab",
            )),
        }
    }

    /// 移除叶子本身并塌缩父 split（父仍有至少两个孩子时只移除该孩子并归一化
    /// 剩余比例）；不修改 `revision`。
    fn collapse_leaf(&mut self, leaf_id: NodeId) -> Result<(), TreeError> {
        // 根叶子：整棵树直接变空。
        if self.root == Some(leaf_id) {
            self.root = None;
            self.nodes.remove(leaf_id.index());
            return Ok(());
        }

        let (parent_id, child_index) = self
            .parent_link(leaf_id)
            .ok_or(TreeError::InvalidState("non-root leaf has no parent split"))?;
        let (parent_children, parent_fractions) = match self.node(parent_id) {
            Some(Node::Split {
                children,
                fractions,
                ..
            }) => (children.clone(), fractions.clone()),
            _ => return Err(TreeError::InvalidState("parent of a leaf must be a split")),
        };
        if parent_children.len() <= 1 || child_index >= parent_children.len() {
            return Err(TreeError::InvalidState(
                "split does not contain the leaf as a child",
            ));
        }

        let mut remaining_children = parent_children;
        remaining_children.remove(child_index);
        let mut remaining_fractions = parent_fractions;
        if child_index < remaining_fractions.len() {
            remaining_fractions.remove(child_index);
        }
        normalize_fractions(&mut remaining_fractions);
        if remaining_children.is_empty() {
            return Err(TreeError::InvalidState(
                "split left no children after removing a leaf",
            ));
        }

        // 父 split 仍然有 >= 2 个孩子：只更新它的孩子/比例，再释放叶子。
        if remaining_children.len() >= 2 {
            match self.nodes.get_mut(parent_id.index()) {
                Some(Node::Split {
                    children,
                    fractions,
                    ..
                }) => {
                    *children = remaining_children;
                    *fractions = remaining_fractions;
                }
                _ => {
                    return Err(TreeError::InvalidState(
                        "parent disappeared while collapsing a leaf",
                    ))
                }
            }
            self.nodes.remove(leaf_id.index());
            return Ok(());
        }

        // 父 split 只剩一个孩子：兄弟上提到祖父（或成为新的 root），父节点释放。
        let sibling = remaining_children[0];
        if sibling == leaf_id {
            return Err(TreeError::InvalidState(
                "split child unexpectedly references the removed leaf",
            ));
        }
        if let Some((grandparent_id, grandparent_index)) = self.parent_link(parent_id) {
            match self.node(grandparent_id) {
                Some(Node::Split { children, .. }) if grandparent_index < children.len() => {}
                _ => {
                    return Err(TreeError::InvalidState(
                        "grandparent link index out of range",
                    ))
                }
            }
            match self.nodes.get_mut(grandparent_id.index()) {
                Some(Node::Split { children, .. }) => {
                    children[grandparent_index] = sibling;
                }
                _ => {
                    return Err(TreeError::InvalidState(
                        "grandparent of a split must be a split",
                    ))
                }
            }
        } else if self.root == Some(parent_id) {
            self.root = Some(sibling);
        } else {
            return Err(TreeError::InvalidState(
                "promoted split has no parent or root link",
            ));
        }

        self.nodes.remove(parent_id.index());
        self.nodes.remove(leaf_id.index());
        Ok(())
    }

    /// 返回引用 `child` 的父 split 及它在父 `children` 里的下标。
    fn parent_link(&self, child: NodeId) -> Option<(NodeId, usize)> {
        for (index, node) in self.nodes.iter() {
            let Node::Split { children, .. } = node else {
                continue;
            };
            let Some(position) = children.iter().position(|candidate| *candidate == child) else {
                continue;
            };
            let generation = self.nodes.generation(index)?;
            return Some((
                NodeId::new(GenerationalIndex::new(index, generation)),
                position,
            ));
        }
        None
    }
}

impl Default for Tree {
    fn default() -> Self {
        Self::new()
    }
}

/// 把 `index` 之外的比例按原有相对大小缩放到总和 `1 - fractions[index]`。
fn rescale_others(fractions: &mut [f32], index: usize) {
    let target = fractions[index];
    let remaining = 1.0 - target;
    let others_sum: f32 = fractions
        .iter()
        .enumerate()
        .filter(|(position, _)| *position != index)
        .map(|(_, value)| *value)
        .sum();
    if others_sum.is_finite() && others_sum > 0.0 {
        let scale = remaining / others_sum;
        for (position, value) in fractions.iter_mut().enumerate() {
            if position != index {
                *value *= scale;
            }
        }
    } else {
        let others = fractions.len().saturating_sub(1);
        if others > 0 {
            let share = remaining / others as f32;
            for (position, value) in fractions.iter_mut().enumerate() {
                if position != index {
                    *value = share;
                }
            }
        }
    }
}

/// 把比例归一化到和为 1，并夹取到 `0.0..=1.0`。
///
/// 先把所有值按总和缩放；再把最后一个元素设为 `1 - 其余元素之和`，消除 f32
/// 舍入带来的漂移。
fn normalize_fractions(fractions: &mut [f32]) {
    if fractions.is_empty() {
        return;
    }
    let sum: f32 = fractions.iter().sum();
    if !(sum.is_finite() && sum > 0.0) {
        let share = 1.0 / fractions.len() as f32;
        fractions.fill(share);
        return;
    }
    for fraction in fractions.iter_mut() {
        *fraction = (*fraction * (1.0 / sum)).clamp(0.0, 1.0);
    }
    let (last, rest) = fractions
        .split_last_mut()
        .expect("fractions is non-empty here");
    let rest_sum: f32 = rest.iter().sum();
    *last = (1.0 - rest_sum).clamp(0.0, 1.0);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ValidationError;

    fn leaf_node(tabs: &[TabId], active: usize) -> Node {
        Node::Leaf {
            tabs: tabs.to_vec(),
            active,
            policy: LeafPolicy::default(),
        }
    }

    #[test]
    fn validate_reports_unnormalized_fractions() {
        let mut tree = Tree::new();
        let (first_index, first_generation) = tree.nodes.insert(leaf_node(&[TabId::mint()], 0));
        let (second_index, second_generation) = tree.nodes.insert(leaf_node(&[TabId::mint()], 0));
        let first = NodeId::new(GenerationalIndex::new(first_index, first_generation));
        let second = NodeId::new(GenerationalIndex::new(second_index, second_generation));
        let (root_index, root_generation) = tree.nodes.insert(Node::Split {
            axis: Axis::Vertical,
            children: vec![first, second],
            fractions: vec![0.4, 0.4],
        });
        tree.root = Some(NodeId::new(GenerationalIndex::new(
            root_index,
            root_generation,
        )));

        let errors = tree.validate().expect_err("bad fractions must be reported");
        assert!(
            errors
                .iter()
                .any(|error| matches!(error, ValidationError::FractionsNotNormalized { .. })),
            "expected FractionsNotNormalized, got {errors:?}"
        );
    }

    #[test]
    fn validate_reports_active_out_of_range() {
        let mut tree = Tree::new();
        let (index, generation) = tree.nodes.insert(leaf_node(&[TabId::mint()], 3));
        tree.root = Some(NodeId::new(GenerationalIndex::new(index, generation)));

        let errors = tree.validate().expect_err("bad active must be reported");
        assert!(
            errors.iter().any(|error| matches!(
                error,
                ValidationError::ActiveOutOfRange {
                    active: 3,
                    len: 1,
                    ..
                }
            )),
            "expected ActiveOutOfRange, got {errors:?}"
        );
    }
}
