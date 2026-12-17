//! [`DockSpace`] 的跨 surface 原子操作与浮窗一等操作。
//!
//! 所有跨 surface 操作都在原树的 clone 上完成校验与变更，只有全部成功后才把
//! 结果提交回空间；因此任何失败都不会改动主树、浮窗树或二者的 `revision`。

use crate::error::{SurfaceError, TreeError};
use crate::id::{GenerationalIndex, NodeId, SurfaceId, TabId};
use crate::policy::{forbidden, LeafPolicy, PolicyViolation};
use crate::surface::{collect_tabs_in_layout_order, ensure_floating_dockable, DockSpace};
use crate::tree::{Axis, LeafContent, Node, Tree};

impl DockSpace {
    /// 读取主树（`surface == None`）或指定浮窗中某片叶子的 [`LeafPolicy`]。
    ///
    /// `surface` 不存在、`leaf` 不存在或不是叶子时返回 `None`。
    pub fn leaf_policy(&self, surface: Option<SurfaceId>, leaf: NodeId) -> Option<LeafPolicy> {
        tree_ref(self, surface).ok()?.leaf_policy(leaf)
    }

    /// 设置主树（`surface == None`）或指定浮窗中某片叶子的 [`LeafPolicy`]。
    ///
    /// 策略实际变化时对应树的 `revision` 恰好加一；设置为相同策略是成功的
    /// 空操作。
    ///
    /// # Errors
    ///
    /// - `surface` 不存在或已失效：[`SurfaceError::SurfaceNotFound`]；
    /// - `leaf` 不存在 / 不是叶子：[`SurfaceError::Tree`] 包装的
    ///   `NodeNotFound` / `NotALeaf`。
    ///
    /// 失败时空间完全不变。
    pub fn set_leaf_policy(
        &mut self,
        surface: Option<SurfaceId>,
        leaf: NodeId,
        policy: LeafPolicy,
    ) -> Result<(), SurfaceError> {
        match surface {
            None => self
                .main
                .set_leaf_policy(leaf, policy)
                .map_err(SurfaceError::Tree),
            Some(id) => {
                let entry = self
                    .checked_surface_mut(id)
                    .ok_or(SurfaceError::SurfaceNotFound { surface: id })?;
                entry
                    .tree
                    .set_leaf_policy(leaf, policy)
                    .map_err(SurfaceError::Tree)
            }
        }
    }

    /// 把 `tab` 移到浮窗 `target_surface` 的 `target_leaf` 末尾并激活它。
    ///
    /// 源可以为主树或任意浮窗（含 `target_surface` 自身）；同浮窗同叶只做激活。
    /// 源浮窗因此变空时自动销毁外壳；若被销毁的浮窗正是焦点，焦点转到
    /// `target_surface`。目标叶子保留自己的策略。
    ///
    /// # Errors
    ///
    /// - 目标浮窗或源浮窗不存在：`SurfaceNotFound`；
    /// - 找不到 `tab`：`Tree(TabNotFound)`；
    /// - 源叶子 `tab_drag` 禁止移出，或目标叶子 `accept_drop != AllowAll`：
    ///   `Tree(OperationForbidden)`。
    ///
    /// 失败时空间与相关树的 `revision` 完全不变。
    pub fn move_tab_to_floating_leaf(
        &mut self,
        tab: TabId,
        target_surface: SurfaceId,
        target_leaf: NodeId,
    ) -> Result<(), SurfaceError> {
        tree_ref(self, Some(target_surface))?;
        let (source_surface, source_leaf) = locate_tab_owner(self, tab)?;
        if source_surface == Some(target_surface) {
            let mut tree = tree_ref(self, Some(target_surface))?.clone();
            tree.move_tab_to_leaf(tab, target_leaf)
                .map_err(SurfaceError::Tree)?;
            commit_tree(self, Some(target_surface), tree);
            return Ok(());
        }
        let source_tree_ref = tree_ref(self, source_surface)?;
        ensure_leaf_relocatable(source_tree_ref, source_leaf)?;
        let mut source_tree = source_tree_ref.clone();
        let mut target_tree = tree_ref(self, Some(target_surface))?.clone();
        source_tree.remove_tab(tab).map_err(SurfaceError::Tree)?;
        target_tree
            .append_tab(target_leaf, tab)
            .map_err(SurfaceError::Tree)?;
        commit_cross_move(
            self,
            Some(target_surface),
            target_tree,
            source_surface,
            source_tree,
        );
        Ok(())
    }

    /// 把 `tab` 移到浮窗 `target_surface` 中 `target_leaf` 旁边的新叶子里。
    ///
    /// 支持同浮窗内重排 / 拆分；新叶子采用 [`LeafPolicy::default()`]，原目标
    /// 叶子保留自己的策略与激活项。源浮窗变空时自动销毁外壳。
    ///
    /// # Errors
    ///
    /// - 目标浮窗或源浮窗不存在：`SurfaceNotFound`；
    /// - 找不到 `tab`：`Tree(TabNotFound)`；
    /// - 目标不是叶子 / 不存在：`Tree(NodeNotFound)` / `Tree(NotALeaf)`；
    /// - 单 tab 叶子向自身拆分：`Tree(SingleTabSelfSplit)`；
    /// - 源叶子 `tab_drag` 禁止移出，或目标叶子 `accept_drop == DenyAll`：
    ///   `Tree(OperationForbidden)`。
    ///
    /// 失败时空间与相关树的 `revision` 完全不变。
    pub fn move_tab_to_floating_split(
        &mut self,
        tab: TabId,
        target_surface: SurfaceId,
        target_leaf: NodeId,
        axis: Axis,
        insert_before: bool,
    ) -> Result<NodeId, SurfaceError> {
        tree_ref(self, Some(target_surface))?;
        let (source_surface, source_leaf) = locate_tab_owner(self, tab)?;
        if source_surface == Some(target_surface) {
            let mut tree = tree_ref(self, Some(target_surface))?.clone();
            let new_leaf = tree
                .move_tab_to_split(tab, target_leaf, axis, insert_before)
                .map_err(SurfaceError::Tree)?;
            commit_tree(self, Some(target_surface), tree);
            return Ok(new_leaf);
        }
        let source_tree_ref = tree_ref(self, source_surface)?;
        ensure_leaf_relocatable(source_tree_ref, source_leaf)?;
        let mut source_tree = source_tree_ref.clone();
        let mut target_tree = tree_ref(self, Some(target_surface))?.clone();
        source_tree.remove_tab(tab).map_err(SurfaceError::Tree)?;
        let new_leaf = target_tree
            .split_leaf(target_leaf, axis, vec![tab], insert_before)
            .map_err(SurfaceError::Tree)?;
        commit_cross_move(
            self,
            Some(target_surface),
            target_tree,
            source_surface,
            source_tree,
        );
        Ok(new_leaf)
    }

    /// 把 `tab` 放到 `target_surface`（`None` 为主 surface）的根边缘新叶子中。
    ///
    /// 源可以为主树或任意单 / 多 tab 浮窗，支持同一 surface 内拆分；新叶子采用
    /// [`LeafPolicy::default()`]。源浮窗变空时自动销毁外壳。
    ///
    /// # Errors
    ///
    /// - 目标或源浮窗不存在：`SurfaceNotFound`；
    /// - 找不到 `tab`：`Tree(TabNotFound)`；
    /// - 源叶子 `tab_drag` 禁止移出：`Tree(OperationForbidden)`。
    ///
    /// 失败时空间与相关树的 `revision` 完全不变。
    pub fn move_tab_to_surface_root_split(
        &mut self,
        tab: TabId,
        target_surface: Option<SurfaceId>,
        axis: Axis,
        insert_before: bool,
    ) -> Result<NodeId, SurfaceError> {
        tree_ref(self, target_surface)?;
        let (source_surface, source_leaf) = locate_tab_owner(self, tab)?;
        if source_surface == target_surface {
            let mut tree = tree_ref(self, target_surface)?.clone();
            let new_leaf = tree
                .move_tab_to_root_split(tab, axis, insert_before)
                .map_err(SurfaceError::Tree)?;
            commit_tree(self, target_surface, tree);
            return Ok(new_leaf);
        }
        let source_tree_ref = tree_ref(self, source_surface)?;
        ensure_leaf_relocatable(source_tree_ref, source_leaf)?;
        let mut source_tree = source_tree_ref.clone();
        let mut target_tree = tree_ref(self, target_surface)?.clone();
        source_tree.remove_tab(tab).map_err(SurfaceError::Tree)?;
        let new_leaf = target_tree
            .split_root(axis, vec![tab], insert_before)
            .map_err(SurfaceError::Tree)?;
        commit_cross_move(
            self,
            target_surface,
            target_tree,
            source_surface,
            source_tree,
        );
        Ok(new_leaf)
    }

    /// 把 `source_surface` 中的整片叶子 `src_leaf` 并入 `target_surface` 的
    /// `dst_leaf`。
    ///
    /// 保持源叶子 tabs 顺序与 `active`（目标激活项落到被并入的源激活 tab 上）；
    /// 目标叶子保留自己的策略。源浮窗变空时自动销毁外壳。
    ///
    /// # Errors
    ///
    /// - 源或目标浮窗不存在：`SurfaceNotFound`；
    /// - 叶子不存在 / 不是叶子：`Tree(NodeNotFound)` / `Tree(NotALeaf)`；
    /// - 源与目标是同一片叶子：`Tree(SelfMove)`；
    /// - 源叶子 `tab_drag` 禁止移出，或目标叶子 `accept_drop != AllowAll`：
    ///   `Tree(OperationForbidden)`。
    ///
    /// 失败时空间与相关树的 `revision` 完全不变。
    pub fn move_leaf_to_surface_leaf(
        &mut self,
        source_surface: Option<SurfaceId>,
        src_leaf: NodeId,
        target_surface: Option<SurfaceId>,
        dst_leaf: NodeId,
    ) -> Result<(), SurfaceError> {
        tree_ref(self, source_surface)?;
        tree_ref(self, target_surface)?;
        if source_surface == target_surface {
            let mut tree = tree_ref(self, target_surface)?.clone();
            tree.move_leaf_to_leaf(src_leaf, dst_leaf)
                .map_err(SurfaceError::Tree)?;
            commit_tree(self, target_surface, tree);
            return Ok(());
        }
        let source_tree_ref = tree_ref(self, source_surface)?;
        ensure_leaf_relocatable(source_tree_ref, src_leaf)?;
        let mut source_tree = source_tree_ref.clone();
        let mut target_tree = tree_ref(self, target_surface)?.clone();
        let content = source_tree
            .take_leaf_content(src_leaf)
            .map_err(SurfaceError::Tree)?;
        target_tree
            .append_tabs_to_leaf(dst_leaf, &content.tabs, content.active)
            .map_err(SurfaceError::Tree)?;
        commit_cross_move(
            self,
            target_surface,
            target_tree,
            source_surface,
            source_tree,
        );
        Ok(())
    }

    /// 把 `source_surface` 中的整片叶子 `src_leaf` 搬到 `target_surface` 的
    /// `dst_leaf` 旁边的新叶子中。
    ///
    /// 新叶子继承源叶子的 tabs、`active` 与 [`LeafPolicy`]；目标叶子保留自己的
    /// 策略。源浮窗变空时自动销毁外壳。
    ///
    /// # Errors
    ///
    /// - 源或目标浮窗不存在：`SurfaceNotFound`；
    /// - 叶子不存在 / 不是叶子：`Tree(NodeNotFound)` / `Tree(NotALeaf)`；
    /// - 源与目标是同一片叶子：`Tree(SelfMove)`；
    /// - 源叶子 `tab_drag` 禁止移出，或目标叶子 `accept_drop == DenyAll`：
    ///   `Tree(OperationForbidden)`。
    ///
    /// 失败时空间与相关树的 `revision` 完全不变。
    pub fn move_leaf_to_surface_split(
        &mut self,
        source_surface: Option<SurfaceId>,
        src_leaf: NodeId,
        target_surface: Option<SurfaceId>,
        dst_leaf: NodeId,
        axis: Axis,
        insert_before: bool,
    ) -> Result<NodeId, SurfaceError> {
        tree_ref(self, source_surface)?;
        tree_ref(self, target_surface)?;
        if source_surface == target_surface {
            let mut tree = tree_ref(self, target_surface)?.clone();
            let new_leaf = tree
                .move_leaf_to_split(src_leaf, dst_leaf, axis, insert_before)
                .map_err(SurfaceError::Tree)?;
            commit_tree(self, target_surface, tree);
            return Ok(new_leaf);
        }
        let source_tree_ref = tree_ref(self, source_surface)?;
        ensure_leaf_relocatable(source_tree_ref, src_leaf)?;
        let mut source_tree = source_tree_ref.clone();
        let mut target_tree = tree_ref(self, target_surface)?.clone();
        let content = source_tree
            .take_leaf_content(src_leaf)
            .map_err(SurfaceError::Tree)?;
        let new_leaf = target_tree
            .split_leaf_with_content(dst_leaf, axis, content, insert_before)
            .map_err(SurfaceError::Tree)?;
        commit_cross_move(
            self,
            target_surface,
            target_tree,
            source_surface,
            source_tree,
        );
        Ok(new_leaf)
    }

    /// 把 `source_surface` 中的整片叶子 `src_leaf` 放到 `target_surface` 的根
    /// 边缘。新叶子继承源叶子的 tabs、`active` 与 [`LeafPolicy`]；若目标主树为
    /// 空，则新叶子直接成为根叶子。
    ///
    /// # Errors
    ///
    /// - 源或目标浮窗不存在：`SurfaceNotFound`；
    /// - 叶子不存在 / 不是叶子：`Tree(NodeNotFound)` / `Tree(NotALeaf)`；
    /// - 源叶子 `tab_drag` 禁止移出：`Tree(OperationForbidden)`。
    ///
    /// 失败时空间与相关树的 `revision` 完全不变。
    pub fn move_leaf_to_surface_root_split(
        &mut self,
        source_surface: Option<SurfaceId>,
        src_leaf: NodeId,
        target_surface: Option<SurfaceId>,
        axis: Axis,
        insert_before: bool,
    ) -> Result<NodeId, SurfaceError> {
        tree_ref(self, source_surface)?;
        tree_ref(self, target_surface)?;
        if source_surface == target_surface {
            let mut tree = tree_ref(self, target_surface)?.clone();
            let new_leaf = tree
                .move_leaf_to_root_split(src_leaf, axis, insert_before)
                .map_err(SurfaceError::Tree)?;
            commit_tree(self, target_surface, tree);
            return Ok(new_leaf);
        }
        let source_tree_ref = tree_ref(self, source_surface)?;
        ensure_leaf_relocatable(source_tree_ref, src_leaf)?;
        let mut source_tree = source_tree_ref.clone();
        let mut target_tree = tree_ref(self, target_surface)?.clone();
        let content = source_tree
            .take_leaf_content(src_leaf)
            .map_err(SurfaceError::Tree)?;
        let new_leaf = target_tree
            .place_leaf_at_root_split(axis, content, insert_before)
            .map_err(SurfaceError::Tree)?;
        commit_cross_move(
            self,
            target_surface,
            target_tree,
            source_surface,
            source_tree,
        );
        Ok(new_leaf)
    }

    /// 把整个浮窗 `src` 的内容按布局顺序展平后并入浮窗 `dst` 的 `target_leaf`
    /// 末尾，并销毁 `src` 外壳。目标叶子保留自己的策略；`src` 为单叶时保留其
    /// `active`（偏移到追加段内），多叶展平时激活项为最后一个 tab；若 `src` 是
    /// 焦点，焦点转到 `dst`。
    ///
    /// # Errors
    ///
    /// - `src == dst`：`SelfDock`；
    /// - 源或目标浮窗不存在：`SurfaceNotFound`；
    /// - 源浮窗为空：`EmptySurface`；
    /// - 源浮窗含 `StayInLeaf` / `Locked` 叶：`Tree(OperationForbidden)`；
    /// - 目标叶子不存在 / 不是叶子 / 不接受并入：`Tree(...)`。
    ///
    /// 失败时空间与相关树的 `revision` 完全不变。
    pub fn dock_floating_to_floating_leaf(
        &mut self,
        src: SurfaceId,
        dst: SurfaceId,
        target_leaf: NodeId,
    ) -> Result<(), SurfaceError> {
        if src == dst {
            return Err(SurfaceError::SelfDock { surface: src });
        }
        let source_tree = tree_ref(self, Some(src))?.clone();
        tree_ref(self, Some(dst))?;
        let content = floating_source_content(&source_tree, src)?;
        let mut target_tree = tree_ref(self, Some(dst))?.clone();
        target_tree
            .append_tabs_to_leaf(target_leaf, &content.tabs, content.active)
            .map_err(SurfaceError::Tree)?;
        commit_tree(self, Some(dst), target_tree);
        remove_docked_source(self, src, Some(dst));
        Ok(())
    }

    /// 把整个浮窗 `src` 的内容按布局顺序放到浮窗 `dst` 的 `target_leaf` 旁边的
    /// 新叶子中，并销毁 `src` 外壳。
    ///
    /// 若 `src` 的树只有一片叶子，新叶子继承该叶子的 tabs、`active` 与
    /// [`LeafPolicy`]；多叶来源展平后采用 [`LeafPolicy::default()`]，激活项为
    /// 最后一个 tab。
    ///
    /// # Errors
    ///
    /// - `src == dst`：`SelfDock`；
    /// - 源或目标浮窗不存在：`SurfaceNotFound`；
    /// - 源浮窗为空：`EmptySurface`；
    /// - 源浮窗含 `StayInLeaf` / `Locked` 叶：`Tree(OperationForbidden)`；
    /// - 目标叶子不存在 / 不是叶子 / 不接受拆分：`Tree(...)`。
    ///
    /// 失败时空间与相关树的 `revision` 完全不变。
    pub fn dock_floating_to_floating_split(
        &mut self,
        src: SurfaceId,
        dst: SurfaceId,
        target_leaf: NodeId,
        axis: Axis,
        insert_before: bool,
    ) -> Result<NodeId, SurfaceError> {
        if src == dst {
            return Err(SurfaceError::SelfDock { surface: src });
        }
        let source_tree = tree_ref(self, Some(src))?.clone();
        tree_ref(self, Some(dst))?;
        let content = floating_source_content(&source_tree, src)?;
        let mut target_tree = tree_ref(self, Some(dst))?.clone();
        let new_leaf = target_tree
            .split_leaf_with_content(target_leaf, axis, content, insert_before)
            .map_err(SurfaceError::Tree)?;
        commit_tree(self, Some(dst), target_tree);
        remove_docked_source(self, src, Some(dst));
        Ok(new_leaf)
    }

    /// 把整个浮窗 `src` 的内容放到 `dst_or_main`（`None` 为主 surface）的根边缘
    /// 新叶子中，并销毁 `src` 外壳。
    ///
    /// 叶子继承 / 展平规则同 [`DockSpace::dock_floating_to_floating_split`]；
    /// 目标主树为空时新叶子直接成为根叶子。若 `src` 是焦点，焦点转到目标
    /// surface。
    ///
    /// # Errors
    ///
    /// - `dst_or_main == Some(src)`：`SelfDock`；
    /// - 源或目标浮窗不存在：`SurfaceNotFound`；
    /// - 源浮窗为空：`EmptySurface`；
    /// - 源浮窗含 `StayInLeaf` / `Locked` 叶：`Tree(OperationForbidden)`。
    ///
    /// 失败时空间与相关树的 `revision` 完全不变。
    pub fn dock_floating_to_root_split(
        &mut self,
        src: SurfaceId,
        dst_or_main: Option<SurfaceId>,
        axis: Axis,
        insert_before: bool,
    ) -> Result<NodeId, SurfaceError> {
        if dst_or_main == Some(src) {
            return Err(SurfaceError::SelfDock { surface: src });
        }
        let source_tree = tree_ref(self, Some(src))?.clone();
        tree_ref(self, dst_or_main)?;
        let content = floating_source_content(&source_tree, src)?;
        let mut target_tree = tree_ref(self, dst_or_main)?.clone();
        let new_leaf = target_tree
            .place_leaf_at_root_split(axis, content, insert_before)
            .map_err(SurfaceError::Tree)?;
        commit_tree(self, dst_or_main, target_tree);
        remove_docked_source(self, src, dst_or_main);
        Ok(new_leaf)
    }

    /// 在浮窗 `surface` 的 `leaf` 中激活 `tab`。
    ///
    /// `tab` 必须确实位于该浮窗的该叶子中；它已经是激活项时 `revision` 不变。
    ///
    /// # Errors
    ///
    /// - 浮窗不存在或已失效：`SurfaceNotFound`；
    /// - `leaf` 不存在 / 不是叶子：`Tree(NodeNotFound)` / `Tree(NotALeaf)`；
    /// - `tab` 不在该叶子中：`Tree(TabNotInLeaf)`。
    ///
    /// 失败时空间与浮窗树的 `revision` 完全不变。
    pub fn activate_in_floating(
        &mut self,
        surface: SurfaceId,
        leaf: NodeId,
        tab: TabId,
    ) -> Result<(), SurfaceError> {
        let mut tree = tree_ref(self, Some(surface))?.clone();
        match tree.node(leaf) {
            None => return Err(SurfaceError::Tree(TreeError::NodeNotFound { node: leaf })),
            Some(Node::Split { .. }) => {
                return Err(SurfaceError::Tree(TreeError::NotALeaf { node: leaf }))
            }
            Some(Node::Leaf { tabs, .. }) => {
                if !tabs.contains(&tab) {
                    return Err(SurfaceError::Tree(TreeError::TabNotInLeaf { leaf, tab }));
                }
            }
        }
        tree.activate(tab).map_err(SurfaceError::Tree)?;
        commit_tree(self, Some(surface), tree);
        Ok(())
    }

    /// 从浮窗 `surface` 中移除 `tab`；浮窗清空时自动销毁外壳。
    ///
    /// 若被销毁的浮窗正是焦点，焦点转给最靠前的其它可见浮窗，没有则回到主
    /// surface。
    ///
    /// # Errors
    ///
    /// - 浮窗不存在或已失效：`SurfaceNotFound`；
    /// - 该浮窗中找不到 `tab`：`Tree(TabNotFound)`。
    ///
    /// 失败时空间与浮窗树的 `revision` 完全不变。
    pub fn remove_tab_in_floating(
        &mut self,
        surface: SurfaceId,
        tab: TabId,
    ) -> Result<(), SurfaceError> {
        let mut tree = tree_ref(self, Some(surface))?.clone();
        tree.remove_tab(tab).map_err(SurfaceError::Tree)?;
        if tree.root().is_none() {
            self.remove_floating_shell(surface);
            if self.focused == Some(surface) {
                self.focused = self.frontmost_visible_floating();
            }
        } else {
            commit_tree(self, Some(surface), tree);
        }
        Ok(())
    }

    /// 设置浮窗 `surface` 中 `split` 的第 `index` 个孩子的比例。
    ///
    /// 语义与 [`Tree::set_fraction`] 相同；失败时浮窗树完全不变。
    ///
    /// # Errors
    ///
    /// - 浮窗不存在或已失效：`SurfaceNotFound`；
    /// - `Tree::set_fraction` 的任意错误包装在 `SurfaceError::Tree` 中。
    pub fn set_fraction_in_floating(
        &mut self,
        surface: SurfaceId,
        split: NodeId,
        index: usize,
        fraction: f32,
    ) -> Result<(), SurfaceError> {
        let entry = self
            .checked_surface_mut(surface)
            .ok_or(SurfaceError::SurfaceNotFound { surface })?;
        entry
            .tree
            .set_fraction(split, index, fraction)
            .map_err(SurfaceError::Tree)
    }
}

/// 读取主树或指定浮窗的树。
fn tree_ref(space: &DockSpace, surface: Option<SurfaceId>) -> Result<&Tree, SurfaceError> {
    match surface {
        None => Ok(&space.main),
        Some(id) => space
            .floating(id)
            .map(|floating| &floating.tree)
            .ok_or(SurfaceError::SurfaceNotFound { surface: id }),
    }
}

/// 把 clone 上完成的结果提交回对应 surface 的树。
fn commit_tree(space: &mut DockSpace, surface: Option<SurfaceId>, tree: Tree) {
    match surface {
        None => space.main = tree,
        Some(id) => {
            if let Some(entry) = space.checked_surface_mut(id) {
                entry.tree = tree;
            }
        }
    }
}

/// 跨 surface 搬迁成功后的提交：先提交目标树，再提交源树或销毁空源浮窗外壳。
fn commit_cross_move(
    space: &mut DockSpace,
    target_surface: Option<SurfaceId>,
    target_tree: Tree,
    source_surface: Option<SurfaceId>,
    source_tree: Tree,
) {
    commit_tree(space, target_surface, target_tree);
    match source_surface {
        None => space.main = source_tree,
        Some(id) => {
            if source_tree.root().is_none() {
                remove_docked_source(space, id, target_surface);
            } else {
                commit_tree(space, Some(id), source_tree);
            }
        }
    }
}

/// 销毁已合并进其它 surface 的源浮窗外壳，并在必要时转移焦点。
fn remove_docked_source(space: &mut DockSpace, src: SurfaceId, target: Option<SurfaceId>) {
    space.remove_floating_shell(src);
    if space.focused == Some(src) {
        space.focused = target;
    }
}

/// 定位 `tab` 所在的 surface（`None` 为主 surface）与叶子。
fn locate_tab_owner(
    space: &DockSpace,
    tab: TabId,
) -> Result<(Option<SurfaceId>, NodeId), SurfaceError> {
    if let Some((leaf, _)) = space.main.find_tab(tab) {
        return Ok((None, leaf));
    }
    for (index, surface) in space.floating.iter() {
        if let Some((leaf, _)) = surface.tree.find_tab(tab) {
            let generation = space
                .floating
                .generation(index)
                .ok_or(SurfaceError::InvalidState(
                    "floating slot disappeared while locating tab",
                ))?;
            return Ok((
                Some(SurfaceId::new(GenerationalIndex::new(index, generation))),
                leaf,
            ));
        }
    }
    Err(SurfaceError::Tree(TreeError::TabNotFound { tab }))
}

/// 校验源叶子存在、是叶子且 `tab_drag` 允许停靠态搬迁。
fn ensure_leaf_relocatable(tree: &Tree, leaf: NodeId) -> Result<(), SurfaceError> {
    let policy = match tree.node(leaf) {
        None => return Err(SurfaceError::Tree(TreeError::NodeNotFound { node: leaf })),
        Some(Node::Split { .. }) => {
            return Err(SurfaceError::Tree(TreeError::NotALeaf { node: leaf }))
        }
        Some(Node::Leaf { policy, .. }) => *policy,
    };
    if !policy.allows_relocate() {
        return Err(SurfaceError::Tree(forbidden(
            leaf,
            PolicyViolation::MoveForbidden,
        )));
    }
    Ok(())
}

/// 校验源浮窗非空、可整窗合并，返回按布局顺序展平的 tab 列表。
fn flatten_floating_source(tree: &Tree, src: SurfaceId) -> Result<Vec<TabId>, SurfaceError> {
    if tree.root().is_none() {
        return Err(SurfaceError::EmptySurface { surface: src });
    }
    ensure_floating_dockable(tree).map_err(SurfaceError::Tree)?;
    let flat = collect_tabs_in_layout_order(tree);
    if flat.is_empty() {
        return Err(SurfaceError::EmptySurface { surface: src });
    }
    Ok(flat)
}

/// 校验源浮窗并把内容转换成新叶子的 [`LeafContent`]。
fn floating_source_content(tree: &Tree, src: SurfaceId) -> Result<LeafContent, SurfaceError> {
    let flat = flatten_floating_source(tree, src)?;
    let mut leaves = tree.iter_leaves();
    let single_policy = match (leaves.next(), leaves.next()) {
        (Some((_, Node::Leaf { active, policy, .. })), None) => Some((*active, *policy)),
        _ => None,
    };
    match single_policy {
        Some((active, policy)) if active < flat.len() => Ok(LeafContent {
            tabs: flat,
            active,
            policy,
        }),
        _ => Ok(LeafContent {
            active: flat.len() - 1,
            tabs: flat,
            policy: LeafPolicy::default(),
        }),
    }
}
