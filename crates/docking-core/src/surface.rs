//! 多 Surface 与浮动窗口的纯数据模型。
//!
//! [`DockSpace`] 持有固定的主 [`Tree`]（主 surface）与一个
//! [`Arena<FloatingSurface>`](crate::Arena)。每个浮窗有显式的单调 `z_order`、
//! 独立于「关闭」的 [`ClosePolicy`]，以及事务化的摘出 / 回停原语。
//!
//! 本模块不包含任何平台窗口或 UI 概念：位置与尺寸只是逻辑点，真正的建窗、
//! DPI 换算与工作区夹取属于渲染 / 平台适配层。

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};

use crate::arena::Arena;
use crate::error::{SpaceValidationError, SurfaceError, TreeError};
use crate::geom::Vec2;
use crate::id::{GenerationalIndex, NodeId, SurfaceId, TabId};
use crate::tree::{Axis, Node, Tree};

/// 浮窗默认尺寸（逻辑点）。
const DEFAULT_FLOATING_SIZE: Vec2 = Vec2::new(480.0, 320.0);

/// 浮窗被关闭时的行为策略。
///
/// 关闭与销毁分离：默认 [`ClosePolicy::Hide`] 只隐藏窗口并保留内容，
/// [`ClosePolicy::Detach`] 把内容摘回主 surface 再销毁外壳，
/// [`ClosePolicy::Delete`] 才连同内容一起丢弃。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum ClosePolicy {
    /// 隐藏窗口：内容与浮窗槽位保留，可用 [`DockSpace::reopen_floating`] 恢复。
    #[default]
    Hide,
    /// 摘回：把浮窗内容迁回主 surface，随后销毁浮窗外壳。
    Detach,
    /// 销毁：连同浮窗内的 tab 一起丢弃。
    Delete,
}

/// 浮窗的窗口状态（纯数据，不含任何渲染几何）。
///
/// `z_order` 由 [`DockSpace`] 统一签发与维护，调用方构造 [`WindowState`] 时
/// 传入的值会被忽略；`visible` 在创建新浮窗时被置为 `true`。
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct WindowState {
    /// 浮窗左上角（逻辑点）。
    pub pos: Vec2,
    /// 浮窗尺寸（逻辑点，非负）。
    pub size: Vec2,
    /// 是否处于最小化状态。
    pub minimized: bool,
    /// 当前是否可见（关闭策略 `Hide` 会把它置为 `false`）。
    pub visible: bool,
    /// 显式层序号：数值越大越靠前，由 [`DockSpace`] 单调递增签发。
    pub z_order: u64,
    /// 关闭浮窗时采用的策略。
    pub close_policy: ClosePolicy,
}

impl Default for WindowState {
    fn default() -> Self {
        Self {
            pos: Vec2::ZERO,
            size: DEFAULT_FLOATING_SIZE,
            minimized: false,
            visible: true,
            z_order: 0,
            close_policy: ClosePolicy::Hide,
        }
    }
}

impl WindowState {
    /// 以给定左上角与尺寸构造窗口状态，其余字段取默认值
    /// （可见、未最小化、`ClosePolicy::Hide`）。
    pub fn new(pos: Vec2, size: Vec2) -> Self {
        Self {
            pos,
            size,
            ..Self::default()
        }
    }
}

/// 一个浮动 surface：独立的布局树 + 窗口状态。
pub struct FloatingSurface {
    pub(crate) tree: Tree,
    pub(crate) window: WindowState,
}

impl FloatingSurface {
    /// 该浮窗的布局树。
    pub fn tree(&self) -> &Tree {
        &self.tree
    }

    /// 该浮窗的窗口状态。
    pub fn window(&self) -> &WindowState {
        &self.window
    }

    /// 由已校验的恢复结果构造浮窗（crate 内部使用）。
    #[cfg(feature = "serde")]
    pub(crate) fn from_restored(tree: Tree, window: WindowState) -> Self {
        Self { tree, window }
    }
}

/// `tab` 当前所在的 surface。
enum TabSource {
    Main,
    Floating(SurfaceId),
}

/// 多 surface 容器：一个固定主 surface + 若干浮动 surface。
///
/// 不变量（由 [`DockSpace::validate_all`] 检查）：
/// - 主树与每个浮窗的树都满足 [`Tree::validate`]；
/// - 每个浮窗的树非空；
/// - 同一个 `TabId` 不在两个 surface 中重复出现；
/// - 浮窗的 `z_order` 互不相同且落在 `1..=next_z_order`；
/// - `focused` 若非 `None`，必须指向一个仍存在的浮窗；`None` 表示主 surface。
pub struct DockSpace {
    pub(crate) main: Tree,
    pub(crate) floating: Arena<FloatingSurface>,
    pub(crate) next_z_order: u64,
    pub(crate) focused: Option<SurfaceId>,
}

impl DockSpace {
    /// 用指定主树创建只含主 surface 的空 [`DockSpace`]。
    pub fn new(main: Tree) -> Self {
        Self {
            main,
            floating: Arena::new(),
            next_z_order: 0,
            focused: None,
        }
    }

    /// 主 surface 的布局树（只读）。
    pub fn main(&self) -> &Tree {
        &self.main
    }

    /// 主 surface 的布局树（可变）。
    ///
    /// 调用方必须自行保证跨 surface 的 `TabId` 唯一性；破坏不变量会被
    /// [`DockSpace::validate_all`] 报告。
    pub fn main_mut(&mut self) -> &mut Tree {
        &mut self.main
    }

    /// 按 id 取浮窗；id 已失效时返回 `None`。
    pub fn floating(&self, surface: SurfaceId) -> Option<&FloatingSurface> {
        self.checked_surface(surface)
    }

    /// 当前浮窗数量。
    pub fn floating_count(&self) -> usize {
        self.floating.len()
    }

    /// 当前聚焦的浮窗；`None` 表示主 surface 聚焦。
    pub fn focused(&self) -> Option<SurfaceId> {
        self.focused
    }

    /// 当前 `next_z_order`（最近签发过的层序号；尚未创建浮窗时为 0）。
    pub fn next_z_order(&self) -> u64 {
        self.next_z_order
    }

    /// 把焦点切回主 surface（不改变任何浮窗的层序）。
    pub fn focus_main(&mut self) {
        self.focused = None;
    }

    /// 把指定浮窗置顶：签发新的单调递增 `z_order` 并聚焦它。
    ///
    /// # Errors
    ///
    /// - `surface` 不存在或已失效：`SurfaceNotFound`；
    /// - `next_z_order` 溢出：`ZOrderOverflow`。
    ///
    /// 失败时状态完全不变。
    pub fn bring_to_front(&mut self, surface: SurfaceId) -> Result<(), SurfaceError> {
        if self.checked_surface(surface).is_none() {
            return Err(SurfaceError::SurfaceNotFound { surface });
        }
        let new_z = self
            .next_z_order
            .checked_add(1)
            .ok_or(SurfaceError::ZOrderOverflow)?;
        if let Some(entry) = self.checked_surface_mut(surface) {
            entry.window.z_order = new_z;
        }
        self.next_z_order = new_z;
        self.focused = Some(surface);
        Ok(())
    }

    /// 判断浮窗 `a` 是否严格位于浮窗 `b` 之前。
    ///
    /// 任一 id 失效、两者相同或层序相等时返回 `false`。
    pub fn is_in_front_of(&self, a: SurfaceId, b: SurfaceId) -> bool {
        if a == b {
            return false;
        }
        let (Some(first), Some(second)) = (self.checked_surface(a), self.checked_surface(b)) else {
            return false;
        };
        first.window.z_order > second.window.z_order
    }

    /// 全部浮窗按 `z_order` 从前到后排列（层序号大者在前，相同序号按槽位索引
    /// 升序稳定排序）；包含当前隐藏的浮窗。
    pub fn floating_ids_by_z_order(&self) -> Vec<SurfaceId> {
        let mut entries: Vec<(SurfaceId, u64, u32)> = Vec::with_capacity(self.floating.len());
        for (index, surface) in self.floating.iter() {
            let Some(generation) = self.floating.generation(index) else {
                continue;
            };
            entries.push((
                SurfaceId::new(GenerationalIndex::new(index, generation)),
                surface.window.z_order,
                index,
            ));
        }
        entries.sort_by(|left, right| right.1.cmp(&left.1).then_with(|| left.2.cmp(&right.2)));
        entries.into_iter().map(|(id, _, _)| id).collect()
    }

    /// 把 `tab` 从它当前所在的 surface 摘出，放进一个新的浮动 surface。
    ///
    /// 语义：
    /// - `tab` 可以在主 surface 或任一浮窗中；是从主树还是浮窗中移除由查找决定；
    /// - 源叶子因此变空时按 [`Tree`] 的规则塌缩；若源浮窗因此变空，该空源浮窗
    ///   被销毁（旧 [`SurfaceId`] 失效）；
    /// - 新浮窗只含一个叶子、一个 tab；其 `pos` / `size` / `minimized` /
    ///   `close_policy` 取自 `window`，`visible` 强制为 `true`，`z_order` 由
    ///   空间签发并单调递增；
    /// - 新浮窗成为焦点。
    ///
    /// # Errors
    ///
    /// - `window` 的位置 / 尺寸非有限或尺寸为负：`InvalidGeometry`；
    /// - 找不到 `tab`：`SurfaceError::Tree(TreeError::TabNotFound)`；
    /// - `next_z_order` 溢出：`ZOrderOverflow`。
    ///
    /// 失败时状态完全不变。
    pub fn tear_out_tab(
        &mut self,
        tab: TabId,
        window: WindowState,
    ) -> Result<SurfaceId, SurfaceError> {
        validate_geometry(window.pos, window.size)?;
        let new_z = self
            .next_z_order
            .checked_add(1)
            .ok_or(SurfaceError::ZOrderOverflow)?;
        let source = self
            .locate_tab_source(tab)
            .ok_or(SurfaceError::Tree(TreeError::TabNotFound { tab }))?;
        let (source_leaf, source_policy) = match &source {
            TabSource::Main => {
                let (leaf, _) = self
                    .main
                    .find_tab(tab)
                    .ok_or(SurfaceError::Tree(TreeError::TabNotFound { tab }))?;
                let policy = self
                    .main
                    .leaf_policy(leaf)
                    .ok_or(SurfaceError::InvalidState(
                        "located tab must belong to a leaf",
                    ))?;
                (leaf, policy)
            }
            TabSource::Floating(source_id) => {
                let entry =
                    self.checked_surface(*source_id)
                        .ok_or(SurfaceError::SurfaceNotFound {
                            surface: *source_id,
                        })?;
                let (leaf, _) = entry
                    .tree
                    .find_tab(tab)
                    .ok_or(SurfaceError::Tree(TreeError::TabNotFound { tab }))?;
                let policy = entry
                    .tree
                    .leaf_policy(leaf)
                    .ok_or(SurfaceError::InvalidState(
                        "located tab must belong to a leaf",
                    ))?;
                (leaf, policy)
            }
        };
        if !source_policy.allows_float() {
            return Err(SurfaceError::Tree(crate::policy::forbidden(
                source_leaf,
                crate::policy::PolicyViolation::FloatForbidden,
            )));
        }
        let new_tree = Tree::new_with_leaf(vec![tab])?;

        match source {
            TabSource::Main => {
                self.main.remove_tab(tab)?;
            }
            TabSource::Floating(source_id) => {
                let entry = self
                    .checked_surface_mut(source_id)
                    .ok_or(SurfaceError::SurfaceNotFound { surface: source_id })?;
                entry.tree.remove_tab(tab)?;
                if entry.tree.root().is_none() {
                    self.remove_floating_shell(source_id);
                }
            }
        }

        Ok(self.insert_new_floating(new_tree, window, new_z))
    }

    /// 把**主树**中的整片叶子摘出，放进一个新的浮动 surface。
    ///
    /// `leaf` 必须是主 surface 树的叶子；浮窗内的 `NodeId` 与主树不属于同一
    /// 命名空间，不能传给本方法。新浮窗的 tab 保持叶子内顺序、原 `active` 与
    /// 原 [`crate::LeafPolicy`]（规则：整叶浮出继承源 LeafPolicy）；窗口字段按
    /// [`DockSpace::tear_out_tab`] 的规则用 `window` 初始化并签发新 `z_order`。
    /// 主树若只剩这一片叶子，摘出后主树变为空树（合法状态）。
    ///
    /// # Errors
    ///
    /// - `window` 几何非法：`InvalidGeometry`；
    /// - `leaf` 不存在：`SurfaceError::Tree(TreeError::NodeNotFound)`；
    /// - `leaf` 不是叶子：`SurfaceError::Tree(TreeError::NotALeaf)`；
    /// - 源叶子 `tab_drag != Free`：`SurfaceError::Tree(TreeError::OperationForbidden)`；
    /// - `next_z_order` 溢出：`ZOrderOverflow`。
    ///
    /// 失败时状态完全不变（主树 `revision` 也不变）。
    pub fn tear_out_leaf(
        &mut self,
        leaf: NodeId,
        window: WindowState,
    ) -> Result<SurfaceId, SurfaceError> {
        validate_geometry(window.pos, window.size)?;
        let new_z = self
            .next_z_order
            .checked_add(1)
            .ok_or(SurfaceError::ZOrderOverflow)?;
        let content = self.main.leaf_content(leaf)?;
        if !content.policy.allows_float() {
            return Err(SurfaceError::Tree(crate::policy::forbidden(
                leaf,
                crate::policy::PolicyViolation::FloatForbidden,
            )));
        }
        // 先把新浮窗的树建好，再摘出主树叶子：即使建树失败也不会改动主树。
        let new_tree = Tree::new_with_leaf_parts(content.tabs, content.active, content.policy)?;
        self.main.extract_leaf(leaf)?;
        Ok(self.insert_new_floating(new_tree, window, new_z))
    }

    /// 把浮窗 `surface` 的全部 tabs 回停到主树的 `target_leaf` 末尾并销毁
    /// 该浮窗。
    ///
    /// 事务顺序：校验参数与唯一性 → 从源浮窗 `mem::take` 摘出整棵树（源浮窗
    /// 只剩空壳）→ 把 tabs 提交到主树目标叶子 → 确认成功后才移除空源浮窗。
    /// 若提交失败，主树已追加的 tab 会被撤回、源树被放回源浮窗，整体状态与
    /// 调用前一致。
    ///
    /// 多叶浮窗按布局顺序（先序遍历叶子，叶内按 tab 顺序）展平后追加；
    /// `target_leaf` 最终的激活项是最后追加的 tab。若 `surface` 是当前焦点，
    /// 回停后焦点切回主 surface。
    ///
    /// # Errors
    ///
    /// - `surface` 不存在或已失效：`SurfaceNotFound`；
    /// - `target_leaf` 不存在 / 不是叶子：`TreeError::NodeNotFound` /
    ///   `NotALeaf`；
    /// - 目标叶子 `accept_drop != AllowAll`，或源浮窗含 `StayInLeaf` /
    ///   `Locked` 叶：`TreeError::OperationForbidden`；
    /// - 浮窗为空或树损坏：`EmptySurface` / `InvalidState`；
    /// - 待迁入的 tab 与主树冲突：`TreeError::TabAlreadyExists` /
    ///   `DuplicateTab`。
    ///
    /// 失败时整个空间完全不变。
    pub fn dock_back_to_leaf(
        &mut self,
        surface: SurfaceId,
        target_leaf: NodeId,
    ) -> Result<(), SurfaceError> {
        if self.checked_surface(surface).is_none() {
            return Err(SurfaceError::SurfaceNotFound { surface });
        }
        self.ensure_main_leaf(target_leaf)?;
        ensure_main_append(&self.main, target_leaf)?;
        let source = self
            .checked_surface(surface)
            .ok_or(SurfaceError::SurfaceNotFound { surface })?;
        ensure_floating_dockable(&source.tree).map_err(SurfaceError::Tree)?;
        let tabs = self.source_tabs_for_dock(surface)?;
        self.validate_incoming_tabs(&tabs)?;

        let source_tree = self.take_surface_tree(surface)?;
        if let Err(error) = self.append_tabs_to_main(target_leaf, &tabs) {
            self.restore_surface_tree(surface, source_tree);
            return Err(SurfaceError::Tree(error));
        }
        drop(source_tree);
        self.remove_floating_shell(surface);
        if self.focused == Some(surface) {
            self.focused = None;
        }
        debug_assert!(self.validate_all().is_ok());
        Ok(())
    }

    /// 把浮窗 `surface` 的全部 tabs 回停到主树中 `target_leaf` 旁边的新叶子。
    ///
    /// `insert_before == true` 时新叶在 `target_leaf` 原内容之前，否则在后；
    /// 两者比例都是 `0.5`，返回承载这些 tab 的新叶子 `NodeId`。多叶浮窗与
    /// [`DockSpace::dock_back_to_leaf`] 一样按布局顺序展平。
    ///
    /// 事务顺序与失败回滚同 [`DockSpace::dock_back_to_leaf`]：先 `mem::take`
    /// 源树，提交到主树成功后再销毁空源浮窗。
    ///
    /// # Errors
    ///
    /// - `surface` 不存在或已失效：`SurfaceNotFound`；
    /// - `target_leaf` 不存在 / 不是叶子：`TreeError::NodeNotFound` /
    ///   `NotALeaf`；
    /// - 目标叶子 `accept_drop == DenyAll`，或源浮窗含 `StayInLeaf` /
    ///   `Locked` 叶：`TreeError::OperationForbidden`；
    /// - 浮窗为空或树损坏：`EmptySurface` / `InvalidState`；
    /// - 待迁入的 tab 与主树冲突：`TreeError::TabAlreadyExists` /
    ///   `DuplicateTab`。
    ///
    /// 失败时整个空间完全不变。
    pub fn dock_back_to_split(
        &mut self,
        surface: SurfaceId,
        target_leaf: NodeId,
        axis: Axis,
        insert_before: bool,
    ) -> Result<NodeId, SurfaceError> {
        if self.checked_surface(surface).is_none() {
            return Err(SurfaceError::SurfaceNotFound { surface });
        }
        self.ensure_main_leaf(target_leaf)?;
        let source = self
            .checked_surface(surface)
            .ok_or(SurfaceError::SurfaceNotFound { surface })?;
        ensure_floating_dockable(&source.tree).map_err(SurfaceError::Tree)?;
        let tabs = self.source_tabs_for_dock(surface)?;
        self.validate_incoming_tabs(&tabs)?;

        let source_tree = self.take_surface_tree(surface)?;
        match self.main.split_leaf(target_leaf, axis, tabs, insert_before) {
            Ok(new_leaf) => {
                drop(source_tree);
                self.remove_floating_shell(surface);
                if self.focused == Some(surface) {
                    self.focused = None;
                }
                debug_assert!(self.validate_all().is_ok());
                Ok(new_leaf)
            }
            Err(error) => {
                self.restore_surface_tree(surface, source_tree);
                Err(SurfaceError::Tree(error))
            }
        }
    }

    /// 按浮窗当前的 [`ClosePolicy`] 关闭浮窗。
    ///
    /// - [`ClosePolicy::Hide`]：置 `visible = false`，保留树与槽位；若它正是
    ///   焦点，焦点改为最靠前的其它可见浮窗，没有则回到主 surface；
    /// - [`ClosePolicy::Detach`]：把内容摘回主 surface（主树为空时用全部 tabs
    ///   建新主树；否则追加到主树最左侧叶子）后销毁浮窗外壳；焦点若在它身上
    ///   则回到主 surface；源浮窗含 `StayInLeaf` / `Locked` 叶时拒绝（防止绕过
    ///   禁止合并的策略）；
    /// - [`ClosePolicy::Delete`]：直接销毁浮窗并丢弃其内容；焦点转移规则同
    ///   `Hide`。
    ///
    /// # Errors
    ///
    /// - `surface` 不存在或已失效：`SurfaceNotFound`；
    /// - `Detach` 时浮窗为空 / 树损坏，或内容与主树冲突：`EmptySurface` /
    ///   `InvalidState` / `TreeError`。
    ///
    /// 失败时整个空间完全不变。
    pub fn close_floating(&mut self, surface: SurfaceId) -> Result<(), SurfaceError> {
        let policy = self
            .checked_surface(surface)
            .ok_or(SurfaceError::SurfaceNotFound { surface })?
            .window
            .close_policy;
        match policy {
            ClosePolicy::Hide => {
                if let Some(entry) = self.checked_surface_mut(surface) {
                    entry.window.visible = false;
                }
                if self.focused == Some(surface) {
                    self.focused = self.frontmost_visible_floating();
                }
                Ok(())
            }
            ClosePolicy::Detach => {
                let source = self
                    .checked_surface(surface)
                    .ok_or(SurfaceError::SurfaceNotFound { surface })?;
                ensure_floating_dockable(&source.tree).map_err(SurfaceError::Tree)?;
                let tabs = self.source_tabs_for_dock(surface)?;
                self.validate_incoming_tabs(&tabs)?;
                let replacement = if self.main.root().is_none() {
                    Some(Tree::new_with_leaf(tabs.clone())?)
                } else {
                    None
                };
                let target_leaf = if replacement.is_none() {
                    Some(first_leaf(&self.main).ok_or(SurfaceError::InvalidState(
                        "main tree has no leaf to detach into",
                    ))?)
                } else {
                    None
                };

                let source_tree = self.take_surface_tree(surface)?;
                if let Some(tree) = replacement {
                    self.main = tree;
                } else if let Some(leaf) = target_leaf {
                    if let Err(error) = self.append_tabs_to_main(leaf, &tabs) {
                        self.restore_surface_tree(surface, source_tree);
                        return Err(SurfaceError::Tree(error));
                    }
                }
                drop(source_tree);
                self.remove_floating_shell(surface);
                if self.focused == Some(surface) {
                    self.focused = None;
                }
                debug_assert!(self.validate_all().is_ok());
                Ok(())
            }
            ClosePolicy::Delete => {
                self.remove_floating_shell(surface);
                if self.focused == Some(surface) {
                    self.focused = self.frontmost_visible_floating();
                }
                Ok(())
            }
        }
    }

    /// 重新显示一个被 `ClosePolicy::Hide` 隐藏的浮窗，并把它置顶、聚焦。
    ///
    /// 签发新的单调递增 `z_order`；`minimized` 与 `close_policy` 保持不变。
    ///
    /// # Errors
    ///
    /// - `surface` 不存在或已失效：`SurfaceNotFound`；
    /// - 浮窗树为空：`EmptySurface`；
    /// - `next_z_order` 溢出：`ZOrderOverflow`。
    ///
    /// 失败时状态完全不变。
    pub fn reopen_floating(&mut self, surface: SurfaceId) -> Result<(), SurfaceError> {
        if self.checked_surface(surface).is_none() {
            return Err(SurfaceError::SurfaceNotFound { surface });
        }
        let new_z = self
            .next_z_order
            .checked_add(1)
            .ok_or(SurfaceError::ZOrderOverflow)?;
        let entry = self
            .checked_surface_mut(surface)
            .ok_or(SurfaceError::SurfaceNotFound { surface })?;
        if entry.tree.root().is_none() {
            return Err(SurfaceError::EmptySurface { surface });
        }
        entry.window.visible = true;
        entry.window.z_order = new_z;
        self.next_z_order = new_z;
        self.focused = Some(surface);
        Ok(())
    }

    /// 设置浮窗的位置与尺寸（逻辑点）。
    ///
    /// 位置允许为负的有限值（例如副屏在左侧）；尺寸必须有限且非负。
    ///
    /// # Errors
    ///
    /// - `surface` 不存在或已失效：`SurfaceNotFound`；
    /// - 位置 / 尺寸非有限，或尺寸为负：`InvalidGeometry`。
    ///
    /// 失败时状态完全不变。
    pub fn set_window_geometry(
        &mut self,
        surface: SurfaceId,
        pos: Vec2,
        size: Vec2,
    ) -> Result<(), SurfaceError> {
        if self.checked_surface(surface).is_none() {
            return Err(SurfaceError::SurfaceNotFound { surface });
        }
        validate_geometry(pos, size)?;
        if let Some(entry) = self.checked_surface_mut(surface) {
            entry.window.pos = pos;
            entry.window.size = size;
        }
        Ok(())
    }

    /// 修改浮窗的关闭策略。
    ///
    /// # Errors
    ///
    /// `surface` 不存在或已失效时返回 `SurfaceNotFound`。
    pub fn set_close_policy(
        &mut self,
        surface: SurfaceId,
        policy: ClosePolicy,
    ) -> Result<(), SurfaceError> {
        let entry = self
            .checked_surface_mut(surface)
            .ok_or(SurfaceError::SurfaceNotFound { surface })?;
        entry.window.close_policy = policy;
        Ok(())
    }

    /// 设置或取消浮窗的最小化状态。
    ///
    /// # Errors
    ///
    /// `surface` 不存在或已失效时返回 `SurfaceNotFound`。
    pub fn set_minimized(
        &mut self,
        surface: SurfaceId,
        minimized: bool,
    ) -> Result<(), SurfaceError> {
        let entry = self
            .checked_surface_mut(surface)
            .ok_or(SurfaceError::SurfaceNotFound { surface })?;
        entry.window.minimized = minimized;
        Ok(())
    }

    /// 校验整个空间：全部 surface 的树不变式、浮窗非空、跨 surface 无重复
    /// `TabId`、`z_order` 唯一且落在合法范围、焦点指向存在的浮窗。
    ///
    /// 与 [`Tree::validate`] 一样一次性收集**全部**违例。
    pub fn validate_all(&self) -> Result<(), Vec<SpaceValidationError>> {
        let mut errors = Vec::new();
        if let Err(tree_errors) = self.main.validate() {
            errors.push(SpaceValidationError::InvalidTree {
                surface: None,
                errors: tree_errors,
            });
        }
        let mut owners: HashMap<TabId, Option<SurfaceId>> = HashMap::new();
        push_tab_owners(&self.main, None, &mut owners, &mut errors);

        let mut z_orders: HashMap<u64, SurfaceId> = HashMap::new();
        for (index, surface) in self.floating.iter() {
            let Some(generation) = self.floating.generation(index) else {
                continue;
            };
            let id = SurfaceId::new(GenerationalIndex::new(index, generation));
            if surface.tree.root().is_none() {
                errors.push(SpaceValidationError::EmptyFloatingSurface { surface: id });
            } else if let Err(tree_errors) = surface.tree.validate() {
                errors.push(SpaceValidationError::InvalidTree {
                    surface: Some(id),
                    errors: tree_errors,
                });
            }
            let z_order = surface.window.z_order;
            if z_order == 0 || z_order > self.next_z_order {
                errors.push(SpaceValidationError::InvalidZOrder {
                    surface: id,
                    z_order,
                    next_z_order: self.next_z_order,
                });
            }
            match z_orders.entry(z_order) {
                Entry::Vacant(entry) => {
                    entry.insert(id);
                }
                Entry::Occupied(entry) => {
                    errors.push(SpaceValidationError::DuplicateZOrder {
                        z_order,
                        first: *entry.get(),
                        second: id,
                    });
                }
            }
            push_tab_owners(&surface.tree, Some(id), &mut owners, &mut errors);
        }

        if let Some(surface) = self.focused {
            let exists = self.floating.generation(surface.index()) == Some(surface.generation())
                && self.floating.get(surface.index()).is_some();
            if !exists {
                errors.push(SpaceValidationError::FocusNotFound { surface });
            }
        }

        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }

    /// 由已校验的快照恢复结果构造空间（crate 内部使用）。
    #[cfg(feature = "serde")]
    pub(crate) fn from_restored_parts(
        main: Tree,
        floating: Arena<FloatingSurface>,
        next_z_order: u64,
        focused: Option<SurfaceId>,
    ) -> Self {
        Self {
            main,
            floating,
            next_z_order,
            focused,
        }
    }

    /// 按 id 查找浮窗并校验 generation。
    fn checked_surface(&self, surface: SurfaceId) -> Option<&FloatingSurface> {
        if self.floating.generation(surface.index()) != Some(surface.generation()) {
            return None;
        }
        self.floating.get(surface.index())
    }

    /// 可变的按 id 查找 + generation 校验。
    pub(crate) fn checked_surface_mut(
        &mut self,
        surface: SurfaceId,
    ) -> Option<&mut FloatingSurface> {
        if self.floating.generation(surface.index()) != Some(surface.generation()) {
            return None;
        }
        self.floating.get_mut(surface.index())
    }

    /// 定位 tab 当前所在的 surface（主 surface 优先，随后按槽位索引扫描浮窗）。
    fn locate_tab_source(&self, tab: TabId) -> Option<TabSource> {
        if self.main.find_tab(tab).is_some() {
            return Some(TabSource::Main);
        }
        for (index, surface) in self.floating.iter() {
            if surface.tree.find_tab(tab).is_some() {
                let generation = self.floating.generation(index)?;
                return Some(TabSource::Floating(SurfaceId::new(GenerationalIndex::new(
                    index, generation,
                ))));
            }
        }
        None
    }

    /// 为新浮窗签发窗口字段并插入 arena，返回新 id；更新焦点与 `next_z_order`。
    fn insert_new_floating(
        &mut self,
        tree: Tree,
        mut window: WindowState,
        z_order: u64,
    ) -> SurfaceId {
        window.visible = true;
        window.z_order = z_order;
        let (index, generation) = self.floating.insert(FloatingSurface { tree, window });
        let id = SurfaceId::new(GenerationalIndex::new(index, generation));
        self.next_z_order = z_order;
        self.focused = Some(id);
        id
    }

    /// 校验 `leaf` 是主树中的有效叶子。
    fn ensure_main_leaf(&self, target_leaf: NodeId) -> Result<(), SurfaceError> {
        match self.main.node(target_leaf) {
            None => Err(SurfaceError::Tree(TreeError::NodeNotFound {
                node: target_leaf,
            })),
            Some(Node::Split { .. }) => Err(SurfaceError::Tree(TreeError::NotALeaf {
                node: target_leaf,
            })),
            Some(Node::Leaf { .. }) => Ok(()),
        }
    }

    /// 收集要从浮窗回停到主树的 tabs，并校验源树非空且合法。
    fn source_tabs_for_dock(&self, surface: SurfaceId) -> Result<Vec<TabId>, SurfaceError> {
        let source = self
            .checked_surface(surface)
            .ok_or(SurfaceError::SurfaceNotFound { surface })?;
        if source.tree.root().is_none() {
            return Err(SurfaceError::EmptySurface { surface });
        }
        if source.tree.validate().is_err() {
            return Err(SurfaceError::InvalidState(
                "floating surface tree violates invariants",
            ));
        }
        let tabs = collect_tabs_in_layout_order(&source.tree);
        if tabs.is_empty() {
            return Err(SurfaceError::EmptySurface { surface });
        }
        Ok(tabs)
    }

    /// 校验待迁入主树的 tabs 内部无重复、且主树中尚不存在。
    fn validate_incoming_tabs(&self, tabs: &[TabId]) -> Result<(), SurfaceError> {
        let mut seen = HashSet::new();
        for tab in tabs {
            if !seen.insert(*tab) {
                return Err(SurfaceError::Tree(TreeError::DuplicateTab { tab: *tab }));
            }
            if self.main.find_tab(*tab).is_some() {
                return Err(SurfaceError::Tree(TreeError::TabAlreadyExists {
                    tab: *tab,
                }));
            }
        }
        Ok(())
    }

    /// 用 `mem::take` 把源浮窗的树摘出，源浮窗只留下空壳。
    fn take_surface_tree(&mut self, surface: SurfaceId) -> Result<Tree, SurfaceError> {
        let entry = self
            .checked_surface_mut(surface)
            .ok_or(SurfaceError::SurfaceNotFound { surface })?;
        Ok(std::mem::take(&mut entry.tree))
    }

    /// 提交失败时把摘出的源树放回浮窗。
    fn restore_surface_tree(&mut self, surface: SurfaceId, tree: Tree) {
        if let Some(entry) = self.checked_surface_mut(surface) {
            entry.tree = tree;
        }
    }

    /// 从浮窗表中移除空壳（或按 `Delete` 销毁浮窗）。
    pub(crate) fn remove_floating_shell(&mut self, surface: SurfaceId) {
        if self.floating.generation(surface.index()) == Some(surface.generation()) {
            self.floating.remove(surface.index());
        }
    }

    /// 把 `tabs` 依次追加到主树 `target_leaf`；中途失败时撤回已追加的 tab
    /// 并恢复原激活项，保证主树状态不变。
    fn append_tabs_to_main(
        &mut self,
        target_leaf: NodeId,
        tabs: &[TabId],
    ) -> Result<(), TreeError> {
        let old_active = self.main.active_tab(target_leaf);
        let mut appended = Vec::new();
        for tab in tabs {
            match self.main.append_tab(target_leaf, *tab) {
                Ok(()) => appended.push(*tab),
                Err(error) => {
                    for appended_tab in appended {
                        let _ = self.main.remove_tab(appended_tab);
                    }
                    if let Some(old) = old_active {
                        let _ = self.main.activate(old);
                    }
                    return Err(error);
                }
            }
        }
        Ok(())
    }

    /// 当前最靠前的可见浮窗。
    pub(crate) fn frontmost_visible_floating(&self) -> Option<SurfaceId> {
        self.floating_ids_by_z_order().into_iter().find(|id| {
            self.checked_surface(*id)
                .is_some_and(|surface| surface.window.visible)
        })
    }
}

/// 校验浮窗可整窗合并进其他 surface：任一叶子的 `tab_drag` 禁止离开本叶时
/// （`StayInLeaf` / `Locked`）拒绝；`NoFloat` 仍允许合并回停靠面。
pub(crate) fn ensure_floating_dockable(tree: &Tree) -> Result<(), TreeError> {
    for (leaf, node) in tree.iter_leaves() {
        if let Node::Leaf { policy, .. } = node {
            if !policy.allows_relocate() {
                return Err(crate::policy::forbidden(
                    leaf,
                    crate::policy::PolicyViolation::MoveForbidden,
                ));
            }
        }
    }
    Ok(())
}

/// 校验主树目标叶子存在、是叶子且 `accept_drop` 允许并入（Append）。
fn ensure_main_append(main: &Tree, target_leaf: NodeId) -> Result<(), SurfaceError> {
    let policy = match main.node(target_leaf) {
        None => {
            return Err(SurfaceError::Tree(TreeError::NodeNotFound {
                node: target_leaf,
            }))
        }
        Some(Node::Split { .. }) => {
            return Err(SurfaceError::Tree(TreeError::NotALeaf {
                node: target_leaf,
            }))
        }
        Some(Node::Leaf { policy, .. }) => *policy,
    };
    if !policy.allows_append() {
        return Err(SurfaceError::Tree(crate::policy::forbidden(
            target_leaf,
            crate::policy::PolicyViolation::AppendForbidden,
        )));
    }
    Ok(())
}

/// 校验窗口几何：位置有限，尺寸有限且非负。
fn validate_geometry(pos: Vec2, size: Vec2) -> Result<(), SurfaceError> {
    if !pos.is_finite() {
        return Err(SurfaceError::InvalidGeometry {
            reason: "window position must be finite",
        });
    }
    if !size.is_finite() || size.x < 0.0 || size.y < 0.0 {
        return Err(SurfaceError::InvalidGeometry {
            reason: "window size must be finite and non-negative",
        });
    }
    Ok(())
}

/// 按布局顺序收集树的全部 tabs：先序遍历叶子（左右 / 上下顺序），叶内按 tabs
/// 顺序。
pub(crate) fn collect_tabs_in_layout_order(tree: &Tree) -> Vec<TabId> {
    let mut tabs = Vec::new();
    let Some(root) = tree.root() else {
        return tabs;
    };
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        match tree.node(id) {
            Some(Node::Leaf {
                tabs: leaf_tabs, ..
            }) => tabs.extend(leaf_tabs.iter().copied()),
            Some(Node::Split { children, .. }) => {
                for child in children.iter().rev() {
                    stack.push(*child);
                }
            }
            None => {}
        }
    }
    tabs
}

/// 返回树中最左侧（先序第一个）叶子。
fn first_leaf(tree: &Tree) -> Option<NodeId> {
    let root = tree.root()?;
    let mut current = root;
    loop {
        match tree.node(current) {
            Some(Node::Leaf { .. }) => return Some(current),
            Some(Node::Split { children, .. }) => current = *children.first()?,
            None => return None,
        }
    }
}

/// 记录某棵树里的 tab 归属，发现跨 surface 重复时报告违例。
fn push_tab_owners(
    tree: &Tree,
    surface: Option<SurfaceId>,
    owners: &mut HashMap<TabId, Option<SurfaceId>>,
    errors: &mut Vec<SpaceValidationError>,
) {
    for (_, node) in tree.iter_leaves() {
        let Node::Leaf { tabs, .. } = node else {
            continue;
        };
        for tab in tabs {
            match owners.get(tab).copied() {
                None => {
                    owners.insert(*tab, surface);
                }
                Some(first) if first != surface => {
                    errors.push(SpaceValidationError::DuplicateTabAcrossSurfaces {
                        tab: *tab,
                        first,
                        second: surface,
                    });
                }
                Some(_) => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn leaf_tree(tabs: Vec<TabId>) -> Tree {
        Tree::new_with_leaf(tabs).expect("non-empty unique tabs")
    }

    #[test]
    fn validate_all_reports_duplicate_z_order_and_invalid_focus() {
        let first_tab = TabId::mint();
        let second_tab = TabId::mint();
        let mut space = DockSpace::new(leaf_tree(vec![first_tab, second_tab]));
        let first = space
            .tear_out_tab(first_tab, WindowState::default())
            .expect("tear out succeeds");
        let second = space
            .tear_out_tab(second_tab, WindowState::default())
            .expect("second tear out succeeds");
        if let Some(entry) = space.floating.get_mut(first.index()) {
            entry.window.z_order = 7;
        }
        if let Some(entry) = space.floating.get_mut(second.index()) {
            entry.window.z_order = 7;
        }
        space.focused = Some(SurfaceId::new(GenerationalIndex::new(99, 0)));

        let errors = space
            .validate_all()
            .expect_err("corrupted z-order and focus must be reported");
        assert!(errors.iter().any(|error| matches!(
            error,
            SpaceValidationError::DuplicateZOrder { z_order: 7, .. }
        )));
        assert!(errors
            .iter()
            .any(|error| matches!(error, SpaceValidationError::FocusNotFound { .. })));
    }

    #[test]
    fn validate_all_reports_empty_floating_and_cross_surface_duplicate() {
        let shared = TabId::mint();
        let other = TabId::mint();
        let mut space = DockSpace::new(leaf_tree(vec![shared, other]));
        space
            .tear_out_tab(shared, WindowState::default())
            .expect("tear out succeeds");
        let main_leaf = space.main().root().expect("main root");
        space
            .main_mut()
            .append_tab(main_leaf, shared)
            .expect("append duplicate across surfaces is allowed by Tree");
        let errors = space
            .validate_all()
            .expect_err("duplicate tab across surfaces");
        assert!(errors.iter().any(|error| matches!(
            error,
            SpaceValidationError::DuplicateTabAcrossSurfaces { tab, .. } if *tab == shared
        )));

        let only = TabId::mint();
        let mut empty_space = DockSpace::new(leaf_tree(vec![only]));
        let floating = empty_space
            .tear_out_tab(only, WindowState::default())
            .expect("tear out succeeds");
        if let Some(entry) = empty_space.floating.get_mut(floating.index()) {
            entry.tree = Tree::new();
        }
        let errors = empty_space.validate_all().expect_err("invalid space");
        assert!(errors
            .iter()
            .any(|error| matches!(error, SpaceValidationError::EmptyFloatingSurface { .. })));
    }

    #[test]
    fn validate_all_reports_invalid_tree_errors() {
        let tab = TabId::mint();
        let mut space = DockSpace::new(leaf_tree(vec![tab]));
        let floating = space
            .tear_out_tab(tab, WindowState::default())
            .expect("tear out succeeds");
        if let Some(entry) = space.floating.get_mut(floating.index()) {
            entry.window.z_order = 0;
        }
        let errors = space.validate_all().expect_err("invalid z-order");
        assert!(errors.iter().any(|error| matches!(
            error,
            SpaceValidationError::InvalidZOrder { z_order: 0, .. }
        )));

        let valid = DockSpace::new(leaf_tree(vec![TabId::mint()]));
        assert!(valid.validate_all().is_ok());
    }
}
