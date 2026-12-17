//! 两遍最小尺寸求解的第一遍：自底向上算出每个节点的最小占位尺寸。
//!
//! 第二遍（自顶向下分配与降级）在 [`crate::project`] / [`crate::project_with_min`]
//! 里完成；本模块是纯计算，只读树，不写回任何矩形。
//!
//! 尺寸语义：
//! - 叶子：内容区最小尺寸 = `style.min_leaf` 与「该叶子所有 tab 的最小尺寸」
//!   逐分量取大；再在高度方向加上 `style.tab_bar_height` 得到叶子的**占位**
//!   最小尺寸（tab 条要从同一块矩形里切出来）；
//! - Split：孩子占位最小尺寸之和，加上 `(孩子数 - 1) * style.separator`。

use std::collections::{HashMap, HashSet};

use crate::geom::Vec2;
use crate::id::{NodeId, TabId};
use crate::style::Style;
use crate::tree::{Axis, Node, Tree};

/// 每个节点的最小占位尺寸。
///
/// 只包含从 `root` 可达的节点；缺失的节点（悬空 id、环）按 [`Vec2::ZERO`] 处理，
/// 保证调用方不需要 `unwrap` 也不会 panic。
pub(crate) struct MinSizes {
    sizes: HashMap<NodeId, Vec2>,
}

impl MinSizes {
    /// 自底向上计算整棵树的最小占位尺寸。
    ///
    /// `min_of_tab` 注入单个 tab 的最小尺寸；核心库不认识 tab 负载，因此这里
    /// 只接受闭包。`style` 会先经过 [`Style::sanitized`]。
    pub(crate) fn compute(tree: &Tree, style: &Style, min_of_tab: &dyn Fn(TabId) -> Vec2) -> Self {
        let style = style.sanitized();
        let mut sizes: HashMap<NodeId, Vec2> = HashMap::new();
        let Some(root) = tree.root() else {
            return Self { sizes };
        };

        // 显式后序 DFS：展开标记 + `on_path` 环保护，避免递归与无限循环。
        let mut pending: Vec<(NodeId, bool)> = vec![(root, false)];
        let mut on_path: HashSet<NodeId> = HashSet::new();
        while let Some((node, expanded)) = pending.pop() {
            if expanded {
                on_path.remove(&node);
                let Some(value) = node_minimum(tree, &style, &sizes, node, min_of_tab) else {
                    continue;
                };
                sizes.insert(node, value);
                continue;
            }
            if sizes.contains_key(&node) || !on_path.insert(node) {
                // 已经算过（共享孩子），或重新走进当前路径（环，`validate` 会报
                // `CycleDetected`）：跳过，不 panic。
                continue;
            }
            pending.push((node, true));
            if let Some(Node::Split { children, .. }) = tree.node(node) {
                for child in children.iter().rev() {
                    pending.push((*child, false));
                }
            }
        }

        Self { sizes }
    }

    /// 节点的最小占位尺寸；未知节点返回 [`Vec2::ZERO`]。
    pub(crate) fn of(&self, node: NodeId) -> Vec2 {
        self.sizes.get(&node).copied().unwrap_or(Vec2::ZERO)
    }

    /// 节点最小占位尺寸在某个轴上的长度。
    pub(crate) fn extent(&self, node: NodeId, axis: Axis) -> f32 {
        let size = self.of(node);
        match axis {
            Axis::Horizontal => size.x,
            Axis::Vertical => size.y,
        }
    }
}

/// 单个节点的最小值：叶子看 `min_leaf` 与 tab 注入值，Split 累加孩子。
fn node_minimum(
    tree: &Tree,
    style: &Style,
    sizes: &HashMap<NodeId, Vec2>,
    node: NodeId,
    min_of_tab: &dyn Fn(TabId) -> Vec2,
) -> Option<Vec2> {
    match tree.node(node)? {
        Node::Leaf { tabs, .. } => Some(leaf_minimum(style, tabs, min_of_tab)),
        Node::Split { axis, children, .. } => {
            // 沿分割轴累加（孩子要排开），垂直于分割轴取最大值（孩子共用同一高度/宽度）。
            let mut along = 0.0_f32;
            let mut across = 0.0_f32;
            for child in children {
                let size = sizes.get(child).copied().unwrap_or(Vec2::ZERO);
                match axis {
                    Axis::Horizontal => {
                        along += size.x;
                        across = across.max(size.y);
                    }
                    Axis::Vertical => {
                        along += size.y;
                        across = across.max(size.x);
                    }
                }
            }
            along += style.separator * children.len().saturating_sub(1) as f32;
            Some(match axis {
                Axis::Horizontal => Vec2::new(along, across),
                Axis::Vertical => Vec2::new(across, along),
            })
        }
    }
}

/// 叶子的占位最小尺寸：内容区最小尺寸 + tab 条预留高度。
fn leaf_minimum(style: &Style, tabs: &[TabId], min_of_tab: &dyn Fn(TabId) -> Vec2) -> Vec2 {
    let mut content = style.min_leaf;
    for tab in tabs {
        content = content.max(min_of_tab(*tab).sanitized());
    }
    Vec2::new(content.x, content.y + style.tab_bar_height)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn single_leaf_tree() -> (Tree, NodeId) {
        let tree = Tree::new_with_leaf(vec![TabId::mint(), TabId::mint()]).expect("one leaf");
        let root = tree.root().expect("root");
        (tree, root)
    }

    #[test]
    fn leaf_minimum_covers_tab_bar_and_tab_minima() {
        let (tree, root) = single_leaf_tree();
        let style = Style::default();
        let mins = MinSizes::compute(&tree, &style, &|_| Vec2::new(300.0, 200.0));
        let value = mins.of(root);
        assert_eq!(value.x, 300.0);
        assert_eq!(value.y, 200.0 + style.tab_bar_height);
    }

    #[test]
    fn split_minimum_sums_children_and_separators() {
        let mut tree = Tree::new_with_leaf(vec![TabId::mint()]).expect("one leaf");
        let root = tree.root().expect("root");
        tree.split_leaf(root, Axis::Horizontal, vec![TabId::mint()], false)
            .expect("split");
        let style = Style::default();
        let mins = MinSizes::compute(&tree, &style, &|_| Vec2::ZERO);
        let value = mins.of(root);
        assert_eq!(value.x, style.min_leaf.x * 2.0 + style.separator);
        assert_eq!(value.y, style.min_leaf.y + style.tab_bar_height);
    }

    #[test]
    fn empty_tree_has_no_minimums() {
        let tree = Tree::new();
        let mins = MinSizes::compute(&tree, &Style::default(), &|_| Vec2::ZERO);
        assert!(mins.sizes.is_empty());
    }
}
