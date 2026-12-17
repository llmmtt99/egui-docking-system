//! 布局投影：把 [`Tree`] + viewport + [`Style`] 算成一组矩形。
//!
//! [`project`] / [`project_with_min`] 是**纯函数**：只读树，不修改任何节点，也不
//! 把矩形写回节点或缓存到树里。上层通过 [`Layout::revision`] 判断能否复用上一次
//! 结果。
//!
//! # 投影规则
//!
//! 1. 每一层先扣掉分隔条：可用长度 = 父长度 − (孩子数 − 1) × `style.separator`，
//!    再按 `fraction` 分配；`fraction` 先夹到 `[0, 1]` 再归一化（和视为 1）。
//! 2. 若某层放不下孩子的**最小占位尺寸**（见内部 `min_size` 模块），改为按最小
//!    尺寸等比压缩，并把被压到最小值以下的节点记进 [`Layout::degraded`]；永不
//!    panic，也永不产生负尺寸矩形。
//! 3. 叶子的矩形是**内容区**（已经切掉顶部 tab 条），tab 条单独通过
//!    [`Layout::tab_bar_of`] 查询；两者拼起来才是叶子的完整占位。
//! 4. 空树得到 `rect_of == None` 的空布局；空叶子（`validate` 会报
//!    `EmptyLeaf`）被跳过，不产生矩形。

use std::collections::{HashMap, HashSet};

use crate::geom::{Rect, Vec2};
use crate::id::{NodeId, TabId};
use crate::min_size::MinSizes;
use crate::style::Style;
use crate::tree::{Axis, Node, Tree};

/// 一条可拖拽的分隔条。
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct SeparatorHit {
    /// 拥有这条分隔条的 split 节点。
    pub split: NodeId,
    /// 分隔条位于第 `index` 与第 `index + 1` 个孩子之间。
    pub index: usize,
    /// 分隔条在 viewport 坐标系里的矩形；空间不足时宽或高可能为 0。
    pub rect: Rect,
}

/// 一次布局投影的结果。
///
/// 除 `revision` / `viewport` / `degraded` 外，其余字段都是内部缓存，只能通过
/// 方法访问，避免上层拿到不一致的快照。
#[derive(Clone, Debug)]
pub struct Layout {
    /// 投影时的树版本：等于 `tree.revision()`，上层可据此判断能否复用。
    pub revision: u64,
    /// 本次投影使用的 viewport（已归一化、已清理非有限值）。
    pub viewport: Rect,
    /// 被压到最小占位尺寸以下的节点，按深度优先顺序、不重复。
    ///
    /// 常见原因：viewport 太小，或某个 split 的 fraction 把某个孩子分得过小。
    pub degraded: Vec<NodeId>,
    node_rects: HashMap<NodeId, Rect>,
    separators: Vec<SeparatorHit>,
    tab_bars: HashMap<NodeId, Rect>,
    leaf_frames: Vec<(NodeId, Rect)>,
}

impl Layout {
    /// 节点在 viewport 坐标系里的矩形。
    ///
    /// - Split：分到的整块区域（孩子 + 分隔条都在其中）；
    /// - Leaf：**去掉顶部 tab 条后的内容区**，完整占位是它和
    ///   [`Layout::tab_bar_of`] 的并集；
    /// - 不存在或没有分到空间的节点（空树的根、被跳过的空叶子）：`None`。
    pub fn rect_of(&self, node: NodeId) -> Option<Rect> {
        self.node_rects.get(&node).copied()
    }

    /// 全部分隔条，按深度优先顺序排列。
    pub fn separators(&self) -> &[SeparatorHit] {
        &self.separators
    }

    /// 叶子顶部 tab 条的矩形；`leaf` 不是本次投影里的叶子时返回 `None`。
    ///
    /// `style.tab_bar_height == 0` 时返回一个零高度的矩形。
    pub fn tab_bar_of(&self, leaf: NodeId) -> Option<Rect> {
        self.tab_bars.get(&leaf).copied()
    }

    /// 命中测试：返回包含该点的叶子（tab 条区域也算叶子的一部分）。
    ///
    /// 叶子之间被分隔条隔开，正常情况下不会重叠；点不在任何叶子上时返回 `None`。
    pub fn leaf_at(&self, point: Vec2) -> Option<NodeId> {
        self.leaf_frames
            .iter()
            .find(|(_, frame)| frame.contains(point))
            .map(|(leaf, _)| *leaf)
    }
}

/// 用默认 tab 最小值（0）投影一棵树。
///
/// 等价于 [`project_with_min`] 传入 `|_| Vec2::ZERO`。
pub fn project(tree: &Tree, viewport: Rect, style: &Style) -> Layout {
    project_with_min(tree, viewport, style, |_| Vec2::ZERO)
}

/// 投影一棵树，并用 `min_of_tab` 注入每个 tab 的最小尺寸。
///
/// 核心库不认识 tab 负载，所以 tab 的最小尺寸只能由调用方通过闭包提供；叶子
/// 的最小尺寸取 `style.min_leaf` 与「该叶子所有 tab 的最小尺寸」的逐分量最大值。
///
/// # 不变量
///
/// - 不修改 `tree`：任何几何都不会写回节点，`tree.revision()` 前后不变；
/// - 返回的 [`Layout::revision`] 等于 `tree.revision()`；
/// - 所有矩形宽高非负，且都落在 [`Layout::viewport`] 内；
/// - 同一层相邻孩子之间恰好留一条 `style.separator` 宽的分隔条（空间不足时
///   收缩到 0），叶子之间不会重叠；
/// - 不 panic：空树、空叶子、悬空 id、环等非法输入只会让对应子树没有矩形。
pub fn project_with_min(
    tree: &Tree,
    viewport: Rect,
    style: &Style,
    min_of_tab: impl Fn(TabId) -> Vec2,
) -> Layout {
    let style = style.sanitized();
    let viewport = viewport.finite();
    let mins = MinSizes::compute(tree, &style, &min_of_tab);

    let mut builder = Builder {
        tree,
        style,
        mins,
        node_rects: HashMap::new(),
        separators: Vec::new(),
        tab_bars: HashMap::new(),
        leaf_frames: Vec::new(),
        degraded: Vec::new(),
        degraded_set: HashSet::new(),
        visited: HashSet::new(),
    };
    if let Some(root) = tree.root() {
        builder.allocate(root, viewport);
    }

    Layout {
        revision: tree.revision(),
        viewport,
        degraded: builder.degraded,
        node_rects: builder.node_rects,
        separators: builder.separators,
        tab_bars: builder.tab_bars,
        leaf_frames: builder.leaf_frames,
    }
}

/// 自顶向下分配的工作区。
struct Builder<'a> {
    tree: &'a Tree,
    style: Style,
    mins: MinSizes,
    node_rects: HashMap<NodeId, Rect>,
    separators: Vec<SeparatorHit>,
    tab_bars: HashMap<NodeId, Rect>,
    leaf_frames: Vec<(NodeId, Rect)>,
    degraded: Vec<NodeId>,
    degraded_set: HashSet<NodeId>,
    visited: HashSet<NodeId>,
}

impl Builder<'_> {
    /// 把 `rect` 分配给 `node`，并按需继续向下分配。
    fn allocate(&mut self, node: NodeId, rect: Rect) {
        if !self.visited.insert(node) {
            // 树被别的 split 共享或出现环：`validate` 会报错，这里只跳过。
            return;
        }

        let minimum = self.mins.of(node);
        if rect.width() < minimum.x || rect.height() < minimum.y {
            self.mark_degraded(node);
        }

        match self.tree.node(node) {
            Some(Node::Leaf { tabs, .. }) => {
                if tabs.is_empty() {
                    // 空叶子是非法状态（`validate` 报 `EmptyLeaf`），跳过该子树。
                    return;
                }
                self.place_leaf(node, rect);
            }
            Some(Node::Split {
                axis,
                children,
                fractions,
            }) => {
                self.node_rects.insert(node, rect);
                match children.len() {
                    0 => {}
                    1 => self.allocate(children[0], rect),
                    _ => self.allocate_children(node, *axis, children, fractions, rect),
                }
            }
            None => {
                // 悬空 id：`validate` 会报 `DanglingChild`，这里只跳过。
            }
        }
    }

    /// 记录叶子的内容区与 tab 条。
    fn place_leaf(&mut self, leaf: NodeId, rect: Rect) {
        let bar_height = self.style.tab_bar_height.min(rect.height());
        let bar_min = rect.min;
        let bar_max = Vec2::new(rect.max.x, rect.min.y + bar_height);
        let content_min = Vec2::new(rect.min.x, rect.min.y + bar_height);
        self.tab_bars
            .insert(leaf, Rect::from_min_max(bar_min, bar_max));
        self.node_rects
            .insert(leaf, Rect::from_min_max(content_min, rect.max));
        self.leaf_frames.push((leaf, rect));
    }

    /// 把一个 split 的矩形分给孩子，并在孩子之间放分隔条。
    fn allocate_children(
        &mut self,
        split: NodeId,
        axis: Axis,
        children: &[NodeId],
        fractions: &[f32],
        rect: Rect,
    ) {
        // 孩子数 >= 2，下面 `len() - 1` 不会下溢。
        let (start, end) = match axis {
            Axis::Horizontal => (rect.min.x, rect.max.x),
            Axis::Vertical => (rect.min.y, rect.max.y),
        };
        let length = (end - start).max(0.0);
        let separator = self.style.separator;
        let gaps = separator * (children.len() - 1) as f32;
        let available = (length - gaps).max(0.0);

        let weights = normalized_weights(fractions, children.len());
        let child_mins: Vec<f32> = children
            .iter()
            .map(|child| self.mins.extent(*child, axis))
            .collect();
        let total_min: f32 = child_mins.iter().sum();
        // 放不下所有孩子的最小尺寸时按最小值等比压缩；否则严格按 fraction 分配。
        let sizes: Vec<f32> = if total_min > available && total_min > 0.0 {
            child_mins
                .iter()
                .map(|minimum| available * (minimum / total_min))
                .collect()
        } else {
            weights.iter().map(|weight| available * weight).collect()
        };

        let mut cursor = start;
        for (index, child) in children.iter().enumerate() {
            let is_last = index + 1 == children.len();
            let size = if is_last {
                // 最后一个孩子吃掉 f32 舍入误差，保证铺满父矩形。
                (end - cursor).max(0.0)
            } else {
                sizes[index].max(0.0)
            };
            let child_start = cursor.min(end);
            let child_end = (child_start + size).min(end);
            let child_rect = match axis {
                Axis::Horizontal => Rect::from_min_max(
                    Vec2::new(child_start, rect.min.y),
                    Vec2::new(child_end, rect.max.y),
                ),
                Axis::Vertical => Rect::from_min_max(
                    Vec2::new(rect.min.x, child_start),
                    Vec2::new(rect.max.x, child_end),
                ),
            };
            cursor = child_end;

            if !is_last {
                let gap_start = cursor.min(end);
                let gap_end = (gap_start + separator).min(end);
                let gap_rect = match axis {
                    Axis::Horizontal => Rect::from_min_max(
                        Vec2::new(gap_start, rect.min.y),
                        Vec2::new(gap_end, rect.max.y),
                    ),
                    Axis::Vertical => Rect::from_min_max(
                        Vec2::new(rect.min.x, gap_start),
                        Vec2::new(rect.max.x, gap_end),
                    ),
                };
                self.separators.push(SeparatorHit {
                    split,
                    index,
                    rect: gap_rect,
                });
                cursor = gap_end;
            }

            self.allocate(*child, child_rect);
        }
    }

    /// 把节点记进 `degraded`，同一个节点只记一次。
    fn mark_degraded(&mut self, node: NodeId) {
        if self.degraded_set.insert(node) {
            self.degraded.push(node);
        }
    }
}

/// 把 fraction 夹到 `[0, 1]` 并归一化到和为 1。
///
/// 非法值（非有限、缺失）按 0 处理；总和为 0 时退化为均分。最后一个权重吸收
/// f32 舍入误差，保证归一化后总和精确为 1。
fn normalized_weights(fractions: &[f32], count: usize) -> Vec<f32> {
    let mut weights: Vec<f32> = (0..count)
        .map(|index| {
            let value = fractions.get(index).copied().unwrap_or(0.0);
            if value.is_finite() {
                value.clamp(0.0, 1.0)
            } else {
                0.0
            }
        })
        .collect();
    let sum: f32 = weights.iter().sum();
    if sum.is_finite() && sum > 0.0 {
        for weight in &mut weights {
            *weight /= sum;
        }
    } else {
        weights.fill(1.0 / count as f32);
    }
    if let Some((last, rest)) = weights.split_last_mut() {
        let rest_sum: f32 = rest.iter().sum();
        *last = (1.0 - rest_sum).max(0.0);
    }
    weights
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn weights_are_clamped_and_normalized() {
        let weights = normalized_weights(&[-1.0, f32::NAN, 0.5, 0.25], 4);
        let sum: f32 = weights.iter().sum();
        assert!((sum - 1.0).abs() < 1e-6);
        assert_eq!(weights[0], 0.0);
        assert_eq!(weights[1], 0.0);
        assert!((weights[2] - 2.0 / 3.0).abs() < 1e-5);
    }

    #[test]
    fn zero_sum_weights_degrade_to_even_split() {
        let weights = normalized_weights(&[0.0, 0.0, 0.0], 3);
        for weight in weights {
            assert!((weight - 1.0 / 3.0).abs() < 1e-5);
        }
    }
}
