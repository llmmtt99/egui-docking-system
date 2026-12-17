//! `apply_command` / `apply_commands` 的行为、失败原子性与全链路随机测试。
//!
//! 随机测试使用手写 LCG（固定种子写在下方的常量里），每步都执行
//! `Event → Interaction::step → Command → apply_command → Tree::validate()`。

use docking_core::{
    project, Axis, Layout, Node, NodeId, Rect, Style, TabId, Tree, TreeError, Vec2,
};
use docking_interaction::{
    apply_command, apply_commands, hit_test::PointerHit, ApplyEffect, ApplyError, Command, Config,
    DragState, DropTarget, Event, Interaction, Scene, Side, SplitMetrics, SplitMetricsSource,
};

const WIDTH: f32 = 800.0;
const HEIGHT: f32 = 600.0;

fn viewport() -> Rect {
    Rect::from_min_max(Vec2::ZERO, Vec2::new(WIDTH, HEIGHT))
}

/// 两个叶子、各一个 tab 的树。
fn two_leaves(left_tab: TabId, right_tab: TabId) -> (Tree, NodeId, NodeId) {
    let mut tree = Tree::new_with_leaf(vec![left_tab]).expect("leaf");
    let root = tree.root().expect("root");
    let right = tree
        .split_leaf(root, Axis::Horizontal, vec![right_tab], false)
        .expect("split");
    let left = tree.find_tab(left_tab).expect("left tab").0;
    (tree, left, right)
}

/// 四 tab 的初始布局：左叶 [t0, t1]，右上 t2，右下 t3。
fn four_tab_tree(tabs: &[TabId; 4]) -> Tree {
    let mut tree = Tree::new_with_leaf(vec![tabs[0], tabs[1]]).expect("root leaf");
    let root = tree.root().expect("root");
    let top_right = tree
        .split_leaf(root, Axis::Horizontal, vec![tabs[2]], false)
        .expect("horizontal split");
    tree.split_leaf(top_right, Axis::Vertical, vec![tabs[3]], false)
        .expect("vertical split");
    tree.validate().expect("initial layout valid");
    tree
}

fn assert_unchanged(tree: &Tree, revision: u64, nodes: usize, tabs: usize) {
    assert_eq!(tree.revision(), revision, "失败后 revision 不应变化");
    assert_eq!(tree.node_count(), nodes, "失败后节点数不应变化");
    assert_eq!(tree.tab_count(), tabs, "失败后 tab 数不应变化");
    assert!(tree.validate().is_ok(), "失败后树仍应满足不变量");
}

#[test]
fn activate_sets_active_tab() {
    let first = TabId::mint();
    let second = TabId::mint();
    let mut tree = Tree::new_with_leaf(vec![first, second]).expect("leaf");
    let leaf = tree.root().unwrap();
    let before = tree.revision();

    let effect = apply_command(&mut tree, Command::Activate { leaf, tab: second }).expect("apply");
    assert_eq!(effect, ApplyEffect::Applied);
    assert_eq!(tree.active_tab(leaf), Some(second));
    assert_eq!(tree.revision(), before + 1);
    assert!(tree.validate().is_ok());

    // 再次激活同一个 tab：成功但无变化，revision 不增加。
    let effect = apply_command(&mut tree, Command::Activate { leaf, tab: second }).expect("apply");
    assert_eq!(effect, ApplyEffect::Applied);
    assert_eq!(tree.revision(), before + 1);
}

#[test]
fn activate_rejects_bad_leaf_or_tab_atomically() {
    let a = TabId::mint();
    let b = TabId::mint();
    let c = TabId::mint();
    let (mut tree, left, right) = two_leaves(a, b);
    let revision = tree.revision();
    let nodes = tree.node_count();
    let tabs = tree.tab_count();

    // tab 在别的叶子里
    let err = apply_command(&mut tree, Command::Activate { leaf: left, tab: b })
        .expect_err("tab not in leaf");
    assert_eq!(err, ApplyError::TabNotInLeaf { leaf: left, tab: b });
    assert_unchanged(&tree, revision, nodes, tabs);

    // tab 不存在
    let err = apply_command(&mut tree, Command::Activate { leaf: left, tab: c })
        .expect_err("missing tab");
    assert_eq!(err, ApplyError::TabNotInLeaf { leaf: left, tab: c });
    assert_unchanged(&tree, revision, nodes, tabs);

    // leaf 实际是 split
    let split = split_node_guard(&tree);
    let err = apply_command(
        &mut tree,
        Command::Activate {
            leaf: split,
            tab: a,
        },
    )
    .expect_err("not a leaf");
    assert_eq!(err, ApplyError::Tree(TreeError::NotALeaf { node: split }));
    assert_unchanged(&tree, revision, nodes, tabs);

    // 删空右叶后 right 失效，用旧 id 激活必须报 NodeNotFound。
    tree.remove_tab(b).expect("remove b");
    let revision = tree.revision();
    let nodes = tree.node_count();
    let tabs = tree.tab_count();
    let err = apply_command(
        &mut tree,
        Command::Activate {
            leaf: right,
            tab: a,
        },
    )
    .expect_err("stale leaf");
    assert_eq!(
        err,
        ApplyError::Tree(TreeError::NodeNotFound { node: right })
    );
    assert_unchanged(&tree, revision, nodes, tabs);
}

fn split_node_guard(tree: &Tree) -> NodeId {
    let root = tree.root().expect("root");
    assert!(matches!(tree.node(root), Some(Node::Split { .. })));
    root
}

#[test]
fn move_append_moves_and_activates_tab() {
    let a = TabId::mint();
    let b = TabId::mint();
    let (mut tree, left, right) = two_leaves(a, b);
    let before = tree.revision();

    let effect = apply_command(
        &mut tree,
        Command::Move {
            tab: a,
            target: DropTarget::Append { leaf: right },
        },
    )
    .expect("move append");
    assert_eq!(effect, ApplyEffect::Applied);
    assert_eq!(tree.revision(), before + 1);
    // 源叶只有一个 tab，迁移后塌缩；目标叶包含 [b, a] 且激活 a。
    assert_eq!(tree.leaf_tabs(right), Some(&[b, a][..]));
    assert_eq!(tree.active_tab(right), Some(a));
    assert!(tree.node(left).is_none(), "源叶应已塌缩释放");
    assert!(tree.validate().is_ok());

    // 同叶并入等价于激活，不增加 revision。
    apply_command(
        &mut tree,
        Command::Move {
            tab: b,
            target: DropTarget::Append { leaf: right },
        },
    )
    .expect("same leaf append");
    assert_eq!(tree.active_tab(right), Some(b));
    assert_eq!(tree.revision(), before + 2);
    assert!(tree.validate().is_ok());
}

#[test]
fn move_split_of_maps_all_four_sides() {
    let cases = [
        (Side::Left, Axis::Horizontal, true),
        (Side::Right, Axis::Horizontal, false),
        (Side::Top, Axis::Vertical, true),
        (Side::Bottom, Axis::Vertical, false),
    ];
    for (side, axis, insert_before) in cases {
        let a = TabId::mint();
        let b = TabId::mint();
        let (mut tree, left, right) = two_leaves(a, b);

        apply_command(
            &mut tree,
            Command::Move {
                tab: a,
                target: DropTarget::SplitOf { leaf: right, side },
            },
        )
        .expect("move split");
        let root = tree.root().expect("root");
        // 源叶塌缩后，right 所在叶变成新的 root 叶；对 right 拆分使其变成 Split。
        let _ = left;
        match tree.node(root) {
            Some(Node::Split {
                axis: got_axis,
                children,
                fractions,
            }) => {
                assert_eq!(*got_axis, axis, "side {side:?} 的分割轴");
                assert_eq!(fractions, &vec![0.5, 0.5]);
                assert_eq!(children.len(), 2);
                let new_leaf = if insert_before {
                    children[0]
                } else {
                    children[1]
                };
                let other_leaf = if insert_before {
                    children[1]
                } else {
                    children[0]
                };
                assert_eq!(tree.leaf_tabs(new_leaf), Some(&[a][..]));
                assert_eq!(tree.leaf_tabs(other_leaf), Some(&[b][..]));
            }
            other => panic!("根应为 split，实际 {other:?}"),
        }
        assert!(tree.validate().is_ok(), "side {side:?} 后树应合法");
    }
}

#[test]
fn move_split_same_leaf_single_tab_is_rejected_atomically() {
    let only = TabId::mint();
    let mut tree = Tree::new_with_leaf(vec![only]).expect("leaf");
    let leaf = tree.root().unwrap();
    let revision = tree.revision();
    let nodes = tree.node_count();
    let tabs = tree.tab_count();

    let err = apply_command(
        &mut tree,
        Command::Move {
            tab: only,
            target: DropTarget::SplitOf {
                leaf,
                side: Side::Right,
            },
        },
    )
    .expect_err("single tab self split");
    assert_eq!(
        err,
        ApplyError::Tree(TreeError::SingleTabSelfSplit { node: leaf })
    );
    assert_unchanged(&tree, revision, nodes, tabs);
}

#[test]
fn move_split_same_leaf_multi_tab_splits_in_place() {
    let first = TabId::mint();
    let second = TabId::mint();
    let mut tree = Tree::new_with_leaf(vec![first, second]).expect("leaf");
    let leaf = tree.root().unwrap();

    apply_command(
        &mut tree,
        Command::Move {
            tab: first,
            target: DropTarget::SplitOf {
                leaf,
                side: Side::Bottom,
            },
        },
    )
    .expect("self split multi tab");
    assert_eq!(tree.node_count(), 3);
    assert_eq!(tree.tab_count(), 2);
    let second_leaf = tree.find_tab(second).expect("second tab").0;
    assert_eq!(tree.active_tab(second_leaf), Some(second));
    assert!(tree.validate().is_ok());
}

#[test]
fn move_errors_are_atomic() {
    let a = TabId::mint();
    let b = TabId::mint();
    let missing = TabId::mint();
    let (mut tree, left, right) = two_leaves(a, b);
    let revision = tree.revision();
    let nodes = tree.node_count();
    let tabs = tree.tab_count();
    let root = tree.root().unwrap();

    // 目标不是叶子
    let err = apply_command(
        &mut tree,
        Command::Move {
            tab: a,
            target: DropTarget::Append { leaf: root },
        },
    )
    .expect_err("target not leaf");
    assert_eq!(err, ApplyError::Tree(TreeError::NotALeaf { node: root }));
    assert_unchanged(&tree, revision, nodes, tabs);

    // 被拖的 tab 不存在
    let err = apply_command(
        &mut tree,
        Command::Move {
            tab: missing,
            target: DropTarget::Append { leaf: right },
        },
    )
    .expect_err("missing tab");
    assert_eq!(
        err,
        ApplyError::Tree(TreeError::TabNotFound { tab: missing })
    );
    assert_unchanged(&tree, revision, nodes, tabs);

    let err = apply_command(
        &mut tree,
        Command::Move {
            tab: missing,
            target: DropTarget::Window {
                at: Vec2::new(900.0, 10.0),
            },
        },
    )
    .expect_err("missing tab window");
    assert_eq!(
        err,
        ApplyError::Tree(TreeError::TabNotFound { tab: missing })
    );
    assert_unchanged(&tree, revision, nodes, tabs);

    // 目标叶子不存在：删掉右叶后，原 root split 被释放，旧 root id 失效。
    let _ = left;
    tree.remove_tab(b).expect("remove b");
    let revision = tree.revision();
    let nodes = tree.node_count();
    let tabs = tree.tab_count();
    let err = apply_command(
        &mut tree,
        Command::Move {
            tab: a,
            target: DropTarget::Append { leaf: root },
        },
    )
    .expect_err("stale target");
    assert_eq!(
        err,
        ApplyError::Tree(TreeError::NodeNotFound { node: root })
    );
    assert_unchanged(&tree, revision, nodes, tabs);
}

#[test]
fn move_to_window_detaches_tab_and_requests_float() {
    let a = TabId::mint();
    let b = TabId::mint();
    let (mut tree, _left, right) = two_leaves(a, b);
    let before = tree.revision();
    let at = Vec2::new(950.0, 40.0);

    let effect = apply_command(
        &mut tree,
        Command::Move {
            tab: a,
            target: DropTarget::Window { at },
        },
    )
    .expect("move to window");
    assert_eq!(effect, ApplyEffect::FloatRequested { tabs: vec![a], at });
    assert_eq!(tree.revision(), before + 1);
    assert_eq!(tree.tab_count(), 1);
    assert_eq!(tree.leaf_tabs(right), Some(&[b][..]));
    assert!(tree.find_tab(a).is_none(), "tab 应已从主树摘出");
    assert!(tree.validate().is_ok());

    // 非有限坐标被收敛为 0，不影响摘出语义。
    let effect = apply_command(
        &mut tree,
        Command::Move {
            tab: b,
            target: DropTarget::Window {
                at: Vec2::new(f32::NAN, f32::INFINITY),
            },
        },
    )
    .expect("move last tab to window");
    assert_eq!(
        effect,
        ApplyEffect::FloatRequested {
            tabs: vec![b],
            at: Vec2::ZERO
        }
    );
    assert_eq!(tree.root(), None);
    assert!(tree.validate().is_ok());
}

#[test]
fn resize_updates_fraction_and_rejects_invalid_atomically() {
    let a = TabId::mint();
    let b = TabId::mint();
    let (mut tree, _left, _right) = two_leaves(a, b);
    let root = tree.root().unwrap();
    let before = tree.revision();

    let effect = apply_command(
        &mut tree,
        Command::Resize {
            split: root,
            index: 0,
            fraction: 0.25,
        },
    )
    .expect("resize");
    assert_eq!(effect, ApplyEffect::Applied);
    assert_eq!(tree.revision(), before + 1);
    match tree.node(root) {
        Some(Node::Split { fractions, .. }) => {
            assert!((fractions[0] - 0.25).abs() < 1e-4);
            assert!((fractions[1] - 0.75).abs() < 1e-4);
        }
        other => panic!("应为 split，实际 {other:?}"),
    }
    assert!(tree.validate().is_ok());

    let revision = tree.revision();
    let nodes = tree.node_count();
    let tabs = tree.tab_count();
    // NaN 比例
    let err = apply_command(
        &mut tree,
        Command::Resize {
            split: root,
            index: 0,
            fraction: f32::NAN,
        },
    )
    .expect_err("nan fraction");
    assert!(matches!(
        err,
        ApplyError::Tree(TreeError::InvalidFraction { index: 0, .. })
    ));
    assert_unchanged(&tree, revision, nodes, tabs);

    // index 越界
    let err = apply_command(
        &mut tree,
        Command::Resize {
            split: root,
            index: 2,
            fraction: 0.5,
        },
    )
    .expect_err("index out of range");
    assert_eq!(
        err,
        ApplyError::Tree(TreeError::FractionIndexOutOfRange {
            node: root,
            index: 2,
            len: 2,
        })
    );
    assert_unchanged(&tree, revision, nodes, tabs);

    // 目标不是 split
    let leaf = tree.find_tab(a).unwrap().0;
    let err = apply_command(
        &mut tree,
        Command::Resize {
            split: leaf,
            index: 0,
            fraction: 0.5,
        },
    )
    .expect_err("not a split");
    assert_eq!(err, ApplyError::Tree(TreeError::NotALeaf { node: leaf }));
    assert_unchanged(&tree, revision, nodes, tabs);
}

#[test]
fn float_extracts_leaf_and_requests_float() {
    let a = TabId::mint();
    let b = TabId::mint();
    let (mut tree, left, right) = two_leaves(a, b);
    let at = Vec2::new(10.0, 20.0);

    let effect = apply_command(&mut tree, Command::Float { leaf: left, at }).expect("float left");
    assert_eq!(effect, ApplyEffect::FloatRequested { tabs: vec![a], at });
    assert_eq!(tree.tab_count(), 1);
    assert_eq!(tree.leaf_tabs(right), Some(&[b][..]));
    assert!(tree.validate().is_ok());

    // 摘出最后一片叶子：树变空。
    let effect = apply_command(&mut tree, Command::Float { leaf: right, at }).expect("float right");
    assert_eq!(effect, ApplyEffect::FloatRequested { tabs: vec![b], at });
    assert_eq!(tree.root(), None);
    assert!(tree.validate().is_ok());

    // 空树上继续 Float：返回 NodeNotFound 且不变。
    let revision = tree.revision();
    let err = apply_command(&mut tree, Command::Float { leaf: right, at }).expect_err("stale leaf");
    assert_eq!(
        err,
        ApplyError::Tree(TreeError::NodeNotFound { node: right })
    );
    assert_eq!(tree.root(), None);
    assert_eq!(tree.revision(), revision);
}

#[test]
fn float_rejects_split_and_missing_leaf_atomically() {
    let a = TabId::mint();
    let b = TabId::mint();
    let (mut tree, left, _right) = two_leaves(a, b);
    let root = tree.root().unwrap();
    let revision = tree.revision();
    let nodes = tree.node_count();
    let tabs = tree.tab_count();

    let err = apply_command(
        &mut tree,
        Command::Float {
            leaf: root,
            at: Vec2::ZERO,
        },
    )
    .expect_err("split not leaf");
    assert_eq!(err, ApplyError::Tree(TreeError::NotALeaf { node: root }));
    assert_unchanged(&tree, revision, nodes, tabs);

    // 删掉 left 后 left 失效
    tree.remove_tab(a).expect("remove a");
    let revision = tree.revision();
    let nodes = tree.node_count();
    let tabs = tree.tab_count();
    let err = apply_command(
        &mut tree,
        Command::Float {
            leaf: left,
            at: Vec2::ZERO,
        },
    )
    .expect_err("stale leaf");
    assert_eq!(
        err,
        ApplyError::Tree(TreeError::NodeNotFound { node: left })
    );
    assert_unchanged(&tree, revision, nodes, tabs);
}

#[test]
fn close_removes_tab_and_collapses_leaf() {
    let a = TabId::mint();
    let b = TabId::mint();
    let (mut tree, left, right) = two_leaves(a, b);
    let before = tree.revision();

    let effect = apply_command(&mut tree, Command::Close { tab: a }).expect("close a");
    assert_eq!(effect, ApplyEffect::Closed { tab: a });
    assert_eq!(tree.revision(), before + 1);
    assert_eq!(tree.tab_count(), 1);
    assert!(tree.node(left).is_none(), "空叶子应塌缩释放");
    assert_eq!(tree.root(), Some(right));
    assert!(tree.validate().is_ok());

    let effect = apply_command(&mut tree, Command::Close { tab: b }).expect("close b");
    assert_eq!(effect, ApplyEffect::Closed { tab: b });
    assert_eq!(tree.root(), None);
    assert_eq!(tree.node_count(), 0);
    assert!(tree.validate().is_ok());
}

#[test]
fn close_missing_tab_is_atomic() {
    let a = TabId::mint();
    let b = TabId::mint();
    let missing = TabId::mint();
    let (mut tree, _left, _right) = two_leaves(a, b);
    let revision = tree.revision();
    let nodes = tree.node_count();
    let tabs = tree.tab_count();

    let err = apply_command(&mut tree, Command::Close { tab: missing }).expect_err("missing tab");
    assert_eq!(
        err,
        ApplyError::Tree(TreeError::TabNotFound { tab: missing })
    );
    assert_unchanged(&tree, revision, nodes, tabs);
}

#[test]
fn apply_commands_reports_effects_in_order_and_stops_at_error() {
    let a = TabId::mint();
    let b = TabId::mint();
    let missing = TabId::mint();
    let (mut tree, left, right) = two_leaves(a, b);

    let split = tree.root().unwrap();
    let effects = apply_commands(
        &mut tree,
        &[
            Command::Activate { leaf: left, tab: a },
            Command::Resize {
                split,
                index: 0,
                fraction: 0.4,
            },
        ],
    )
    .expect("batch succeeds");
    assert_eq!(effects, vec![ApplyEffect::Applied, ApplyEffect::Applied]);

    let revision = tree.revision();
    let tabs = tree.tab_count();
    let err = apply_commands(
        &mut tree,
        &[
            Command::Close { tab: a },
            Command::Close { tab: missing },
            Command::Close { tab: b },
        ],
    )
    .expect_err("second command fails");
    assert_eq!(
        err,
        ApplyError::Tree(TreeError::TabNotFound { tab: missing })
    );
    // 第一条已经生效，第二条失败后第三条不再执行。
    assert_eq!(tree.tab_count(), tabs - 1);
    assert_eq!(tree.revision(), revision + 1);
    assert_eq!(tree.root(), Some(right));
    assert!(tree.validate().is_ok());

    // 空命令列表返回空效果列表且不改树。
    let revision = tree.revision();
    assert_eq!(apply_commands(&mut tree, &[]).expect("empty"), Vec::new());
    assert_eq!(tree.revision(), revision);
}

#[test]
fn apply_error_display_is_descriptive() {
    let tab = TabId::mint();
    let leaf = Tree::new_with_leaf(vec![tab]).unwrap().root().unwrap();
    let err = ApplyError::TabNotInLeaf { leaf, tab };
    let text = err.to_string();
    assert!(text.contains("does not belong"), "实际文案：{text}");
    let tree_err = ApplyError::Tree(TreeError::TabNotFound { tab });
    assert!(tree_err.to_string().contains("tab not found"));
}

// ---------------------------------------------------------------------------
// 全链路随机测试：Event → Interaction::step → Command → apply_command → validate
// ---------------------------------------------------------------------------

/// LCG 参数（与 `tests/randomized.rs` 同一组数值，手写避免引入 rand）。
struct Lcg(u64);

impl Lcg {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) as u32
    }

    fn below(&mut self, bound: usize) -> usize {
        if bound == 0 {
            0
        } else {
            (self.next() as usize) % bound
        }
    }

    fn unit(&mut self) -> f32 {
        (self.next() as f32) / (u32::MAX as f32)
    }
}

/// 随机测试用的分割条几何来源：只从 `Layout` 与 `Tree` 的公开值换算。
struct Metrics<'a> {
    layout: &'a Layout,
    tree: &'a Tree,
    style: &'a Style,
}

impl SplitMetricsSource for Metrics<'_> {
    fn split_metrics(&self, split: NodeId, index: usize) -> Option<SplitMetrics> {
        let Some(Node::Split {
            axis,
            children,
            fractions,
        }) = self.tree.node(split)
        else {
            return None;
        };
        let _ = children.get(index)?;
        let parent = self.layout.rect_of(split)?;
        let parent_len = match axis {
            Axis::Horizontal => parent.width(),
            Axis::Vertical => parent.height(),
        };
        Some(SplitMetrics {
            axis: *axis,
            parent_len,
            fraction: fractions.get(index).copied().unwrap_or(0.5),
            min_a: 0.0,
            min_b: 0.0,
            separator: self.style.separator,
        })
    }
}

fn random_point(rng: &mut Lcg, allow_outside: bool) -> Vec2 {
    if allow_outside && rng.below(8) == 0 {
        return Vec2::new(-20.0 - rng.unit() * 100.0, rng.unit() * HEIGHT);
    }
    Vec2::new(rng.unit() * WIDTH, rng.unit() * HEIGHT)
}

fn pick_pointer_hit(rng: &mut Lcg, tree: &Tree, layout: &Layout, style: &Style) -> PointerHit {
    let mut leaves: Vec<(NodeId, Vec<TabId>)> = Vec::new();
    for (leaf, node) in tree.iter_leaves() {
        if let Node::Leaf { tabs, .. } = node {
            leaves.push((leaf, tabs.clone()));
        }
    }
    let separators = layout.separators();
    let roll = rng.below(10);
    if roll < 5 && !leaves.is_empty() {
        let (leaf, tabs) = &leaves[rng.below(leaves.len())];
        let tab = tabs[rng.below(tabs.len())];
        PointerHit::Tab { leaf: *leaf, tab }
    } else if roll < 7 && !separators.is_empty() {
        let separator = &separators[rng.below(separators.len())];
        let _ = style;
        PointerHit::Separator {
            split: separator.split,
            index: separator.index,
        }
    } else if roll < 9 && !leaves.is_empty() {
        PointerHit::Content {
            leaf: leaves[rng.below(leaves.len())].0,
        }
    } else {
        PointerHit::None
    }
}

#[test]
fn lcg_2000_steps_full_chain_keeps_tree_valid() {
    // 固定种子：任何失败都可以用同一个种子复现。
    const SEED: u64 = 0x5EED_D0C1_0000_0001;
    const STEPS: usize = 2000;

    let tabs = [TabId::mint(), TabId::mint(), TabId::mint(), TabId::mint()];
    let mut tree = four_tab_tree(&tabs);
    let style = Style::default();
    let mut interaction = Interaction::new(Config {
        hit: docking_interaction::HitConfig {
            mode: docking_interaction::DropOverlayMode::EdgeBand,
            ..docking_interaction::HitConfig::default()
        },
        ..Config::default()
    });
    let mut rng = Lcg::new(SEED);

    let mut applied = 0usize;
    let mut rejected = 0usize;
    let mut float_requests = 0usize;
    let mut closed = 0usize;

    for step in 0..STEPS {
        let layout = project(&tree, viewport(), &style);
        let event = match interaction.state() {
            DragState::Idle => {
                let at = random_point(&mut rng, false);
                let hit = pick_pointer_hit(&mut rng, &tree, &layout, &style);
                Event::PointerDown { at, hit }
            }
            DragState::Pending { origin, .. } => {
                let roll = rng.below(10);
                if roll < 4 {
                    Event::PointerMove {
                        at: Vec2::new(origin.x + 20.0, origin.y + 8.0),
                    }
                } else if roll < 8 {
                    Event::PointerUp { at: *origin }
                } else if roll == 8 {
                    Event::Escape
                } else {
                    Event::FocusLost
                }
            }
            DragState::DraggingTab { .. } => {
                let roll = rng.below(10);
                if roll < 6 {
                    Event::PointerMove {
                        at: random_point(&mut rng, true),
                    }
                } else if roll < 9 {
                    Event::PointerUp {
                        at: random_point(&mut rng, true),
                    }
                } else {
                    Event::Escape
                }
            }
            DragState::DraggingSplit { .. } => {
                let roll = rng.below(10);
                if roll < 6 {
                    let point = random_point(&mut rng, false);
                    Event::PointerMove { at: point }
                } else if roll < 9 {
                    Event::PointerUp {
                        at: Vec2::new(WIDTH * 0.5, HEIGHT * 0.5),
                    }
                } else {
                    Event::Escape
                }
            }
            // 单 surface 路径不会进入 DraggingWindow（由 step_space 驱动）。
            DragState::DraggingWindow { .. } => unreachable!("单 surface 路径不产生窗口拖动"),
            DragState::PendingLeaf { origin, .. } => {
                let roll = rng.below(10);
                if roll < 4 {
                    Event::PointerMove {
                        at: Vec2::new(origin.x + 20.0, origin.y + 8.0),
                    }
                } else if roll < 8 {
                    Event::PointerUp { at: *origin }
                } else if roll == 8 {
                    Event::Escape
                } else {
                    Event::FocusLost
                }
            }
            DragState::DraggingLeaf { .. } => {
                let roll = rng.below(10);
                if roll < 6 {
                    Event::PointerMove {
                        at: random_point(&mut rng, true),
                    }
                } else if roll < 9 {
                    Event::PointerUp {
                        at: random_point(&mut rng, true),
                    }
                } else {
                    Event::Escape
                }
            }
            DragState::Committing(_) => unreachable!("step 返回前一定会离开 Committing"),
        };

        let metrics = Metrics {
            layout: &layout,
            tree: &tree,
            style: &style,
        };
        let scene = Scene::new(&layout, &tree).with_splits(&metrics);
        let commands = interaction.step(event, &scene);
        assert!(
            !matches!(interaction.state(), DragState::Committing(_)),
            "step {step}: Committing 不应泄漏到外部"
        );

        for command in commands {
            let revision = tree.revision();
            let nodes = tree.node_count();
            let tab_count = tree.tab_count();
            match apply_command(&mut tree, command) {
                Ok(effect) => {
                    applied += 1;
                    match effect {
                        ApplyEffect::Applied => {}
                        ApplyEffect::Closed { .. } => closed += 1,
                        ApplyEffect::FloatRequested { tabs, .. } => {
                            float_requests += 1;
                            assert!(!tabs.is_empty(), "step {step}: FloatRequested 不应为空");
                        }
                    }
                }
                Err(err) => {
                    rejected += 1;
                    assert_eq!(
                        tree.revision(),
                        revision,
                        "step {step}: 失败命令 {command:?} ({err}) 不应改动 revision"
                    );
                    assert_eq!(tree.node_count(), nodes, "step {step}: 失败不应改动节点数");
                    assert_eq!(
                        tree.tab_count(),
                        tab_count,
                        "step {step}: 失败不应改动 tab 数"
                    );
                }
            }
            assert!(
                tree.validate().is_ok(),
                "step {step}: 命令 {command:?} 后树违反不变量：{:?}",
                tree.validate()
            );
        }
        // 布局快照必须与树保持同步（revision 相等）。
        let check_layout = project(&tree, viewport(), &style);
        assert_eq!(check_layout.revision, tree.revision());
    }

    assert!(
        applied > 0,
        "随机序列应至少成功应用一些命令（applied={applied}, rejected={rejected}）"
    );
    assert!(
        rejected > 0,
        "随机序列应覆盖到被原子拒绝的路径（applied={applied}, rejected={rejected}）"
    );
    assert!(float_requests > 0, "应覆盖到窗口浮出请求");
    assert_eq!(closed, 0, "状态机不产出 Close，closed 计数应保持 0");
    assert!(tree.validate().is_ok());
}
