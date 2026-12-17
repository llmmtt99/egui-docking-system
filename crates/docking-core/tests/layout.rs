//! `layout::project` 的定点测试：单叶子、两叶子、三层嵌套、降级、极端比例。

use docking_core::{
    project, project_with_min, Axis, Layout, Node, NodeId, Rect, Style, TabId, Tree, Vec2,
};

/// 几何比较容差：`f32` 累加误差远小于它。
const EPS: f32 = 1e-3;

fn viewport(width: f32, height: f32) -> Rect {
    Rect::from_min_max(Vec2::ZERO, Vec2::new(width, height))
}

fn leaf_ids(tree: &Tree) -> Vec<NodeId> {
    tree.iter_leaves().map(|(id, _)| id).collect()
}

fn split_ids(tree: &Tree) -> Vec<NodeId> {
    let mut splits = Vec::new();
    let mut stack: Vec<NodeId> = tree.root().into_iter().collect();
    while let Some(id) = stack.pop() {
        if let Some(Node::Split { children, .. }) = tree.node(id) {
            splits.push(id);
            stack.extend(children.iter().copied());
        }
    }
    splits
}

fn all_node_ids(tree: &Tree) -> Vec<NodeId> {
    let mut nodes = Vec::new();
    let mut stack: Vec<NodeId> = tree.root().into_iter().collect();
    while let Some(id) = stack.pop() {
        nodes.push(id);
        if let Some(Node::Split { children, .. }) = tree.node(id) {
            stack.extend(children.iter().copied());
        }
    }
    nodes
}

/// 叶子的完整占位 = 内容区 ∪ tab 条。
fn frame_of(layout: &Layout, leaf: NodeId) -> Rect {
    let content = layout.rect_of(leaf).expect("leaf must have a content rect");
    let bar = layout.tab_bar_of(leaf).expect("leaf must have a tab bar");
    Rect::from_min_max(content.min.min(bar.min), content.max.max(bar.max))
}

fn assert_close(actual: f32, expected: f32) {
    assert!(
        (actual - expected).abs() <= EPS,
        "expected {expected}, got {actual}"
    );
}

fn assert_rect(actual: Rect, min: (f32, f32), max: (f32, f32)) {
    assert_close(actual.min.x, min.0);
    assert_close(actual.min.y, min.1);
    assert_close(actual.max.x, max.0);
    assert_close(actual.max.y, max.1);
}

fn overlaps(first: Rect, second: Rect) -> bool {
    let overlap = first.intersect(&second);
    overlap.width() > EPS && overlap.height() > EPS
}

#[test]
fn single_leaf_content_equals_viewport_minus_tab_bar() {
    let tree = Tree::new_with_leaf(vec![TabId::mint(), TabId::mint()]).expect("one leaf");
    let root = tree.root().expect("root");
    let style = Style::default();
    let viewport = viewport(800.0, 600.0);

    let layout = project(&tree, viewport, &style);

    assert_eq!(layout.revision, tree.revision());
    assert_eq!(layout.viewport, viewport);
    assert!(layout.degraded.is_empty());
    assert!(layout.separators().is_empty());

    let content = layout.rect_of(root).expect("content rect");
    assert_rect(content, (0.0, style.tab_bar_height), (800.0, 600.0));
    let bar = layout.tab_bar_of(root).expect("tab bar");
    assert_rect(bar, (0.0, 0.0), (800.0, style.tab_bar_height));
    assert_rect(frame_of(&layout, root), (0.0, 0.0), (800.0, 600.0));

    assert_eq!(layout.leaf_at(Vec2::new(400.0, 300.0)), Some(root));
    assert_eq!(layout.leaf_at(Vec2::new(-1.0, 300.0)), None);
}

#[test]
fn two_leaves_split_evenly_with_one_separator() {
    let mut tree = Tree::new_with_leaf(vec![TabId::mint()]).expect("one leaf");
    let root = tree.root().expect("root");
    let second = tree
        .split_leaf(root, Axis::Horizontal, vec![TabId::mint()], false)
        .expect("split");
    let style = Style::default();
    let viewport = viewport(800.0, 600.0);

    let layout = project(&tree, viewport, &style);

    let mut leaves = leaf_ids(&tree);
    assert_eq!(leaves.len(), 2);
    assert!(leaves.contains(&second));
    leaves.sort_by(|left, right| {
        let left = layout.rect_of(*left).expect("rect");
        let right = layout.rect_of(*right).expect("rect");
        left.min
            .x
            .partial_cmp(&right.min.x)
            .expect("finite coordinates")
    });

    let left = layout.rect_of(leaves[0]).expect("rect");
    let right = layout.rect_of(leaves[1]).expect("rect");
    assert_close(left.width(), right.width());
    assert_close(left.width(), (800.0 - style.separator) / 2.0);

    let separators = layout.separators();
    assert_eq!(separators.len(), 1);
    let separator = separators[0];
    assert_eq!(separator.split, root);
    assert_eq!(separator.index, 0);
    assert_close(separator.rect.width(), style.separator);
    assert_rect(separator.rect, (left.max.x, 0.0), (right.min.x, 600.0));

    // 三块横向拼接正好铺满 viewport。
    assert_close(left.width() + separator.rect.width() + right.width(), 800.0);
    assert_close(left.max.x, separator.rect.min.x);
    assert_close(separator.rect.max.x, right.min.x);
    assert_close(frame_of(&layout, leaves[0]).height(), 600.0);
    assert_close(frame_of(&layout, leaves[1]).height(), 600.0);

    // 根节点本身是 split，拿到整块 viewport。
    assert_rect(
        layout.rect_of(root).expect("split rect"),
        (0.0, 0.0),
        (800.0, 600.0),
    );
    assert!(layout.degraded.is_empty());
}

#[test]
fn nested_horizontal_and_vertical_leaves_tile_the_content_area() {
    let mut tree = Tree::new_with_leaf(vec![TabId::mint()]).expect("one leaf");
    let horizontal = tree.root().expect("root");
    tree.split_leaf(horizontal, Axis::Horizontal, vec![TabId::mint()], false)
        .expect("horizontal split");
    let first_child = match tree.node(horizontal) {
        Some(Node::Split { children, .. }) => children[0],
        _ => panic!("root must be a split after split_leaf"),
    };
    tree.split_leaf(first_child, Axis::Vertical, vec![TabId::mint()], false)
        .expect("vertical split");
    assert!(tree.validate().is_ok(), "test tree must be valid");

    let style = Style::default();
    let viewport = viewport(1000.0, 800.0);
    let layout = project(&tree, viewport, &style);

    for node in all_node_ids(&tree) {
        let rect = layout.rect_of(node).expect("every node gets a rect");
        assert!(rect.width() >= 0.0 && rect.height() >= 0.0);
    }

    let leaves = leaf_ids(&tree);
    assert_eq!(leaves.len(), 3);
    let frames: Vec<Rect> = leaves.iter().map(|leaf| frame_of(&layout, *leaf)).collect();
    for frame in &frames {
        assert!(frame.width() > EPS, "no zero-width leaf");
        assert!(frame.height() > EPS, "no zero-height leaf");
        assert!(frame.min.x >= viewport.min.x - EPS);
        assert!(frame.min.y >= viewport.min.y - EPS);
        assert!(frame.max.x <= viewport.max.x + EPS);
        assert!(frame.max.y <= viewport.max.y + EPS);
    }
    for (index, first) in frames.iter().enumerate() {
        for second in frames.iter().skip(index + 1) {
            assert!(!overlaps(*first, *second), "leaves must not overlap");
        }
    }

    // 叶子面积 + 分隔条面积 == viewport 面积（无重叠、无空洞）。
    let leaf_area: f32 = frames.iter().map(Rect::area).sum();
    let separator_area: f32 = layout.separators().iter().map(|hit| hit.rect.area()).sum();
    assert_close(leaf_area + separator_area, viewport.area());
    assert_eq!(layout.separators().len(), 2);
}

#[test]
fn tiny_viewport_degrades_without_negative_rects() {
    let mut tree = Tree::new_with_leaf(vec![TabId::mint()]).expect("one leaf");
    let root = tree.root().expect("root");
    tree.split_leaf(root, Axis::Horizontal, vec![TabId::mint()], false)
        .expect("split");
    let style = Style::default();
    // 宽度小于两倍 min_leaf，高度也放不下内容 + tab 条。
    let viewport = viewport(200.0, 60.0);

    let layout = project(&tree, viewport, &style);

    assert!(
        !layout.degraded.is_empty(),
        "degraded must report squeezed nodes"
    );
    for node in all_node_ids(&tree) {
        let rect = layout.rect_of(node).expect("every node still gets a rect");
        assert!(rect.width() >= 0.0, "no negative width");
        assert!(rect.height() >= 0.0, "no negative height");
    }
    let leaves = leaf_ids(&tree);
    for leaf in &leaves {
        assert!(
            layout.degraded.contains(leaf),
            "squeezed leaf {leaf:?} must be reported"
        );
        let frame = frame_of(&layout, *leaf);
        assert!(frame.width() < style.min_leaf.x);
        assert!(frame.max.x <= viewport.max.x + EPS);
    }
    // 压缩后仍严格按最小尺寸等比分配（两块等宽）。
    let width = layout.rect_of(leaves[0]).expect("rect").width();
    assert_close(width, layout.rect_of(leaves[1]).expect("rect").width());
}

#[test]
fn extreme_fractions_do_not_produce_negative_rects() {
    let mut tree = Tree::new_with_leaf(vec![TabId::mint()]).expect("one leaf");
    let root = tree.root().expect("root");
    tree.split_leaf(root, Axis::Horizontal, vec![TabId::mint()], false)
        .expect("split");
    let style = Style::default();

    for fraction in [0.0, 1.0] {
        tree.set_fraction(root, 0, fraction)
            .expect("valid fraction");
        let layout = project(&tree, viewport(800.0, 600.0), &style);
        let mut widths = Vec::new();
        for node in all_node_ids(&tree) {
            let rect = layout.rect_of(node).expect("rect");
            assert!(rect.width() >= 0.0 && rect.height() >= 0.0);
            widths.push(rect.width());
        }
        let mut leaf_widths: Vec<f32> = leaf_ids(&tree)
            .iter()
            .map(|leaf| layout.rect_of(*leaf).expect("rect").width())
            .collect();
        leaf_widths.sort_by(|left, right| left.partial_cmp(right).expect("finite"));
        // 一个孩子占 0，另一个吃掉全部可用宽度（总宽 = viewport - separator）。
        assert_close(leaf_widths[0], 0.0);
        assert_close(leaf_widths[1], 800.0 - style.separator);
        assert_close(
            layout
                .separators()
                .first()
                .expect("one separator")
                .rect
                .width(),
            style.separator,
        );
    }
}

#[test]
fn injected_tab_minimum_drives_degradation() {
    let mut tree = Tree::new_with_leaf(vec![TabId::mint()]).expect("one leaf");
    let root = tree.root().expect("root");
    tree.split_leaf(root, Axis::Horizontal, vec![TabId::mint()], false)
        .expect("split");
    let style = Style::default();

    // 800 宽足够容纳两个 300 宽的最小内容区：不降级。
    let roomy = project_with_min(&tree, viewport(800.0, 600.0), &style, |_| {
        Vec2::new(300.0, 200.0)
    });
    assert!(roomy.degraded.is_empty(), "800 宽应当放得下两倍 300");

    // 400 宽放不下 2 × 300：按最小尺寸等比压缩并全部记进 degraded。
    let tight = project_with_min(&tree, viewport(400.0, 600.0), &style, |_| {
        Vec2::new(300.0, 200.0)
    });
    assert!(!tight.degraded.is_empty());
    for leaf in leaf_ids(&tree) {
        assert!(tight.degraded.contains(&leaf));
        let rect = tight.rect_of(leaf).expect("rect");
        assert!(rect.width() >= 0.0 && rect.height() >= 0.0);
        assert!(rect.width() < 300.0);
    }
}

#[test]
fn zero_tab_bar_style_gives_full_viewport_content() {
    let tree = Tree::new_with_leaf(vec![TabId::mint()]).expect("one leaf");
    let root = tree.root().expect("root");
    let style = Style {
        tab_bar_height: 0.0,
        ..Style::default()
    };
    let layout = project(&tree, viewport(320.0, 240.0), &style);
    assert_rect(
        layout.rect_of(root).expect("content"),
        (0.0, 0.0),
        (320.0, 240.0),
    );
    assert_rect(
        layout.tab_bar_of(root).expect("bar"),
        (0.0, 0.0),
        (320.0, 0.0),
    );
}

#[test]
fn empty_tree_projects_to_empty_layout() {
    let tree = Tree::new();
    let layout = project(&tree, viewport(100.0, 100.0), &Style::default());
    assert_eq!(layout.revision, 0);
    assert_eq!(layout.viewport, viewport(100.0, 100.0));
    assert!(layout.degraded.is_empty());
    assert!(layout.separators().is_empty());
    assert_eq!(layout.leaf_at(Vec2::new(50.0, 50.0)), None);
    assert!(!split_ids(&tree)
        .iter()
        .any(|node| layout.rect_of(*node).is_some()));
}

#[test]
fn projection_does_not_touch_the_tree() {
    let mut tree = Tree::new_with_leaf(vec![TabId::mint()]).expect("one leaf");
    let root = tree.root().expect("root");
    tree.split_leaf(root, Axis::Vertical, vec![TabId::mint()], true)
        .expect("split");
    let before = tree.revision();
    let layout = project(&tree, viewport(640.0, 480.0), &Style::default());
    assert_eq!(tree.revision(), before);
    assert_eq!(layout.revision, before);
    assert!(tree.validate().is_ok());
}
