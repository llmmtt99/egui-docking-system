//! 随机树 × 随机 viewport 的投影性质测试。
//!
//! 随机数用手写 LCG（crate 零依赖，不引入 rand / proptest）；固定 3 个种子，
//! 每个种子生成 500 棵树。断言：任意两叶不重叠、叶子都在 viewport 内、
//! `rect_of` 对每个节点都有值、无 panic。

use docking_core::{project, Axis, Layout, Node, NodeId, Rect, Style, TabId, Tree, Vec2};

/// 固定三个种子。
const SEEDS: [u64; 3] = [
    0x0000_0000_0000_0001,
    0xDEAD_BEEF_CAFE_F00D,
    0x1234_5678_9ABC_DEF0,
];
/// 每个种子生成的随机树数量。
const TREES_PER_SEED: usize = 500;
/// 几何比较容差。
const EPS: f32 = 1e-2;

/// 手写 64 位 LCG（Knuth / MMIX 参数），与 `randomized_ops.rs` 保持一致。
struct Lcg {
    state: u64,
}

impl Lcg {
    fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self
            .state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.state
    }

    fn next_u32(&mut self) -> u32 {
        (self.next_u64() >> 33) as u32
    }

    fn below(&mut self, upper: usize) -> usize {
        assert!(upper > 0, "upper bound must be positive");
        (self.next_u32() as usize) % upper
    }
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
    let content = layout.rect_of(leaf).expect("leaf content rect");
    let bar = layout.tab_bar_of(leaf).expect("leaf tab bar");
    Rect::from_min_max(content.min.min(bar.min), content.max.max(bar.max))
}

fn overlaps(first: Rect, second: Rect) -> bool {
    let overlap = first.intersect(&second);
    overlap.width() > EPS && overlap.height() > EPS
}

#[test]
fn random_trees_project_without_overlap() {
    for seed in SEEDS {
        let mut rng = Lcg::new(seed);
        for case in 0..TREES_PER_SEED {
            let tree = random_tree(&mut rng);
            let viewport = random_viewport(&mut rng);
            let style = random_style(&mut rng);
            check_projection(&tree, viewport, &style, seed, case);
        }
    }
}

fn random_tree(rng: &mut Lcg) -> Tree {
    let mut tree = Tree::new_with_leaf(vec![TabId::mint()]).expect("one leaf");
    let splits = rng.below(12);
    for _ in 0..splits {
        let leaves = leaf_ids(&tree);
        let leaf = leaves[rng.below(leaves.len())];
        let axis = if rng.below(2) == 0 {
            Axis::Horizontal
        } else {
            Axis::Vertical
        };
        let before = rng.below(2) == 0;
        tree.split_leaf(leaf, axis, vec![TabId::mint()], before)
            .expect("split on a live leaf");
    }

    // 三分之二的 split 随机改一次比例，覆盖 0 / 1 与偏斜值。
    for split in split_ids(&tree) {
        if rng.below(3) == 0 {
            continue;
        }
        let arity = match tree.node(split) {
            Some(Node::Split { children, .. }) => children.len(),
            _ => continue,
        };
        let index = rng.below(arity);
        let value = (rng.below(1_001) as f32) / 1_000.0;
        let _ = tree.set_fraction(split, index, value);
    }
    tree
}

fn random_style(rng: &mut Lcg) -> Style {
    match rng.below(4) {
        0 => Style::default(),
        1 => Style {
            separator: 0.0,
            min_leaf: Vec2::ZERO,
            tab_bar_height: 0.0,
        },
        2 => Style {
            separator: 12.0,
            min_leaf: Vec2::new(60.0, 40.0),
            tab_bar_height: 18.0,
        },
        _ => Style {
            separator: 2.5,
            min_leaf: Vec2::new(200.0, 150.0),
            tab_bar_height: 30.0,
        },
    }
}

fn random_viewport(rng: &mut Lcg) -> Rect {
    let origin = Vec2::new(rng.below(400) as f32 - 200.0, rng.below(300) as f32 - 150.0);
    let (width, height) = match rng.below(6) {
        0 => (0.0, 0.0),
        1 => (rng.below(40) as f32, rng.below(40) as f32),
        _ => (rng.below(1_600) as f32, rng.below(1_200) as f32),
    };
    Rect::from_min_max(origin, origin + Vec2::new(width, height))
}

fn check_projection(tree: &Tree, viewport: Rect, style: &Style, seed: u64, case: usize) {
    let layout = project(tree, viewport, style);
    let context = format!("seed {seed} case {case}");
    assert_eq!(layout.revision, tree.revision(), "{context}: revision");
    let area = layout.viewport;

    // 每个节点都有矩形，且尺寸非负。
    for node in all_node_ids(tree) {
        let rect = layout
            .rect_of(node)
            .unwrap_or_else(|| panic!("{context}: node {node:?} has no rect"));
        assert!(
            rect.width() >= 0.0 && rect.height() >= 0.0,
            "{context}: negative size {rect:?}"
        );
    }

    let leaves = leaf_ids(tree);
    let frames: Vec<Rect> = leaves.iter().map(|leaf| frame_of(&layout, *leaf)).collect();

    for (leaf, frame) in leaves.iter().zip(&frames) {
        assert!(
            frame.min.x >= area.min.x - EPS
                && frame.min.y >= area.min.y - EPS
                && frame.max.x <= area.max.x + EPS
                && frame.max.y <= area.max.y + EPS,
            "{context}: leaf {leaf:?} {frame:?} escapes viewport {area:?}"
        );
        let content = layout.rect_of(*leaf).expect("content");
        let bar = layout.tab_bar_of(*leaf).expect("bar");
        assert!(
            (bar.height() - style.tab_bar_height.min(frame.height())).abs() <= EPS,
            "{context}: tab bar height mismatch"
        );
        assert!(
            (content.min.y - (frame.min.y + bar.height())).abs() <= EPS,
            "{context}: content must start below the tab bar"
        );
        assert!(
            (content.width() - frame.width()).abs() <= EPS,
            "{context}: content width must equal leaf width"
        );
    }

    for (index, first) in frames.iter().enumerate() {
        for second in frames.iter().skip(index + 1) {
            assert!(
                !overlaps(*first, *second),
                "{context}: leaves overlap {first:?} / {second:?}"
            );
        }
    }

    for separator in layout.separators() {
        let rect = separator.rect;
        assert!(
            rect.width() >= 0.0 && rect.height() >= 0.0,
            "{context}: negative separator {rect:?}"
        );
        assert!(
            rect.min.x >= area.min.x - EPS
                && rect.min.y >= area.min.y - EPS
                && rect.max.x <= area.max.x + EPS
                && rect.max.y <= area.max.y + EPS,
            "{context}: separator {rect:?} escapes viewport"
        );
        for frame in &frames {
            assert!(
                !overlaps(rect, *frame),
                "{context}: separator {rect:?} overlaps leaf {frame:?}"
            );
        }
    }

    // 命中测试：非退化叶子的中心必须命中它自己。
    for (leaf, frame) in leaves.iter().zip(&frames) {
        if frame.is_empty() {
            continue;
        }
        let center = Vec2::new(
            (frame.min.x + frame.max.x) / 2.0,
            (frame.min.y + frame.max.y) / 2.0,
        );
        assert_eq!(
            layout.leaf_at(center),
            Some(*leaf),
            "{context}: leaf_at center must hit {leaf:?}"
        );
    }
}
