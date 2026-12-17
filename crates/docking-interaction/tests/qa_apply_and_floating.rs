//! 独立 QA 回归：`docking-interaction` 命令执行器全分支、z-order 遮挡命中与
//! 浮窗状态机。只使用公共 API。

use docking_core::{
    project, Axis, ClosePolicy, DockSpace, Layout, Node, NodeId, Rect, Style, SurfaceError,
    SurfaceId, TabId, Tree, TreeError, Vec2, WindowState,
};
use docking_interaction::{
    apply_command, apply_commands, apply_space_command, apply_space_commands, hit_test::PointerHit,
    hit_test_surfaces, hit_test_surfaces_excluding, ApplyEffect, ApplyError, Command, Config,
    DragState, DropTarget, Event, FloatingSurfaceView, HitConfig, Interaction, MainSurfaceView,
    Side, SpaceApplyEffect, SpaceApplyError, SpaceCommand, SpaceScene, SurfaceDropTarget,
};

const WIDTH: f32 = 800.0;
const HEIGHT: f32 = 600.0;

fn edge_band_hit() -> HitConfig {
    HitConfig {
        mode: docking_interaction::DropOverlayMode::EdgeBand,
        ..HitConfig::default()
    }
}
const WINDOW_TITLE_HEIGHT: f32 = 26.0;

fn leaf_tree(tabs: Vec<TabId>) -> Tree {
    Tree::new_with_leaf(tabs).expect("非空唯一 tabs")
}

fn two_leaves(left: Vec<TabId>, right: Vec<TabId>) -> (Tree, NodeId, NodeId) {
    let left_tab = *left.first().expect("左叶非空");
    let mut tree = leaf_tree(left);
    let root = tree.root().expect("root");
    let right_leaf = tree
        .split_leaf(root, Axis::Horizontal, right, false)
        .expect("split right");
    let left_leaf = tree.find_tab(left_tab).expect("left tab").0;
    (tree, left_leaf, right_leaf)
}

fn tree_signature(tree: &Tree) -> String {
    let mut out = format!(
        "rev={};nodes={};tabs={};root={:?};",
        tree.revision(),
        tree.node_count(),
        tree.tab_count(),
        tree.root()
    );
    let mut leaves: Vec<String> = tree
        .iter_leaves()
        .map(|(id, node)| format!("{id:?}={node:?}"))
        .collect();
    leaves.sort();
    out.push_str(&leaves.join("|"));
    if let Some(root) = tree.root() {
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            if let Some(Node::Split {
                axis,
                children,
                fractions,
            }) = tree.node(id)
            {
                out.push_str(&format!("S{id:?}:{axis:?}:{children:?}:{fractions:?};"));
                stack.extend(children.iter().copied());
            }
        }
    }
    out
}

fn space_signature(space: &DockSpace) -> String {
    let mut out = format!(
        "next_z={};focus={:?};main={};",
        space.next_z_order(),
        space.focused(),
        tree_signature(space.main())
    );
    for id in space.floating_ids_by_z_order() {
        if let Some(surface) = space.floating(id) {
            out.push_str(&format!(
                "F{id:?}={:?};{}",
                surface.window(),
                tree_signature(surface.tree())
            ));
        }
    }
    out
}

fn assert_space_valid(space: &DockSpace, context: &str) {
    if let Err(errors) = space.validate_all() {
        panic!("{context}: validate_all failed: {errors:?}");
    }
}

fn assert_tree_valid(tree: &Tree, context: &str) {
    if let Err(errors) = tree.validate() {
        panic!("{context}: validate failed: {errors:?}");
    }
}

fn all_tabs(space: &DockSpace) -> Vec<TabId> {
    let mut tabs = Vec::new();
    for (_, node) in space.main().iter_leaves() {
        if let Node::Leaf {
            tabs: leaf_tabs, ..
        } = node
        {
            tabs.extend(leaf_tabs.iter().copied());
        }
    }
    for id in space.floating_ids_by_z_order() {
        if let Some(surface) = space.floating(id) {
            for (_, node) in surface.tree().iter_leaves() {
                if let Node::Leaf {
                    tabs: leaf_tabs, ..
                } = node
                {
                    tabs.extend(leaf_tabs.iter().copied());
                }
            }
        }
    }
    tabs
}

fn assert_unique(space: &DockSpace, context: &str) {
    let tabs = all_tabs(space);
    let unique: std::collections::HashSet<TabId> = tabs.iter().copied().collect();
    assert_eq!(unique.len(), tabs.len(), "{context}: tab 重复");
}

// ---------------------------------------------------------------------------
// apply_command 全分支与失败原子性
// ---------------------------------------------------------------------------

#[test]
fn qa_apply_command_activate_move_split_resize_float_close() {
    // Activate：有效 / 已是激活项 / 错误分支。
    let (a, b, c) = (TabId::mint(), TabId::mint(), TabId::mint());
    let (mut tree, left, right) = two_leaves(vec![a, b], vec![c]);
    let rev = tree.revision();
    assert_eq!(
        apply_command(&mut tree, Command::Activate { leaf: left, tab: b }),
        Ok(ApplyEffect::Applied)
    );
    assert_eq!(tree.revision(), rev + 1);
    assert_eq!(tree.active_tab(left), Some(b));
    let after = tree.revision();
    assert_eq!(
        apply_command(&mut tree, Command::Activate { leaf: left, tab: b }),
        Ok(ApplyEffect::Applied)
    );
    assert_eq!(tree.revision(), after, "激活已经是激活项不改 revision");
    let snapshot = tree_signature(&tree);
    assert_eq!(
        apply_command(&mut tree, Command::Activate { leaf: left, tab: c }),
        Err(ApplyError::TabNotInLeaf { leaf: left, tab: c })
    );
    let root_split = tree.root().expect("root split");
    assert_eq!(
        apply_command(
            &mut tree,
            Command::Activate {
                leaf: root_split,
                tab: a
            }
        ),
        Err(ApplyError::Tree(TreeError::NotALeaf { node: root_split }))
    );
    assert_eq!(tree_signature(&tree), snapshot);

    // Move -> Append 跨叶与同叶。
    let rev = tree.revision();
    assert_eq!(
        apply_command(
            &mut tree,
            Command::Move {
                tab: a,
                target: DropTarget::Append { leaf: right }
            }
        ),
        Ok(ApplyEffect::Applied)
    );
    assert_eq!(tree.revision(), rev + 1);
    assert_eq!(tree.leaf_tabs(left), Some(&[b][..]));
    assert_eq!(tree.leaf_tabs(right), Some(&[c, a][..]));
    assert_eq!(tree.active_tab(right), Some(a));
    assert_tree_valid(&tree, "move append");

    // Move -> SplitOf：四个方向的轴与前后顺序映射。
    for (side, expect_axis, expect_before) in [
        (Side::Top, Axis::Vertical, true),
        (Side::Bottom, Axis::Vertical, false),
        (Side::Left, Axis::Horizontal, true),
        (Side::Right, Axis::Horizontal, false),
    ] {
        let (x, y) = (TabId::mint(), TabId::mint());
        let (mut t, _, target_leaf) = two_leaves(vec![x], vec![y]);
        let rev = t.revision();
        assert_eq!(
            apply_command(
                &mut t,
                Command::Move {
                    tab: x,
                    target: DropTarget::SplitOf {
                        leaf: target_leaf,
                        side
                    }
                }
            ),
            Ok(ApplyEffect::Applied)
        );
        assert_eq!(t.revision(), rev + 1);
        let moved_leaf = t.find_tab(x).expect("x moved").0;
        match t.node(target_leaf) {
            Some(Node::Split {
                axis,
                children,
                fractions,
            }) => {
                assert_eq!(*axis, expect_axis, "side {side:?}");
                assert_eq!(fractions.as_slice(), [0.5, 0.5]);
                if expect_before {
                    assert_eq!(children[0], moved_leaf, "side {side:?}");
                } else {
                    assert_eq!(children[1], moved_leaf, "side {side:?}");
                }
            }
            other => panic!("side {side:?}: 目标应变成 Split，实际 {other:?}"),
        }
        assert_eq!(t.leaf_tabs(moved_leaf), Some(&[x][..]));
        assert_tree_valid(&t, "move split");
    }

    // Move -> Window：摘出并返回 FloatRequested，at 被有限化。
    let (d, e) = (TabId::mint(), TabId::mint());
    let mut t = leaf_tree(vec![d, e]);
    let rev = t.revision();
    assert_eq!(
        apply_command(
            &mut t,
            Command::Move {
                tab: d,
                target: DropTarget::Window {
                    at: Vec2::new(f32::NAN, 25.0)
                }
            }
        ),
        Ok(ApplyEffect::FloatRequested {
            tabs: vec![d],
            at: Vec2::new(0.0, 25.0)
        })
    );
    assert_eq!(t.revision(), rev + 1);
    assert_eq!(t.leaf_tabs(t.root().expect("root")), Some(&[e][..]));
    assert_tree_valid(&t, "move window");
    assert_eq!(
        apply_command(
            &mut t,
            Command::Move {
                tab: e,
                target: DropTarget::Window { at: Vec2::ZERO }
            }
        ),
        Ok(ApplyEffect::FloatRequested {
            tabs: vec![e],
            at: Vec2::ZERO
        })
    );
    assert_eq!(t.root(), None, "最后一个 tab 也可浮出，主树变空");

    // Float：摘出整片叶子 tabs 保序，at 透传。
    let (p, q, r) = (TabId::mint(), TabId::mint(), TabId::mint());
    let (mut f_tree, left, right) = two_leaves(vec![p, q], vec![r]);
    let rev = f_tree.revision();
    assert_eq!(
        apply_command(
            &mut f_tree,
            Command::Float {
                leaf: left,
                at: Vec2::new(12.0, 34.0)
            }
        ),
        Ok(ApplyEffect::FloatRequested {
            tabs: vec![p, q],
            at: Vec2::new(12.0, 34.0)
        })
    );
    assert_eq!(f_tree.revision(), rev + 1);
    assert!(f_tree.node(left).is_none());
    assert_eq!(f_tree.root(), Some(right));
    assert_eq!(f_tree.find_tab(r), Some((right, 0)));
    assert_tree_valid(&f_tree, "float leaf");

    // Resize：正向、相同值不加 revision、0 / 1 边界与错误分支。
    let (s, t2) = (TabId::mint(), TabId::mint());
    let (mut rtree, _, _) = two_leaves(vec![s], vec![t2]);
    let split = rtree.root().expect("split");
    let rev = rtree.revision();
    assert_eq!(
        apply_command(
            &mut rtree,
            Command::Resize {
                split,
                index: 0,
                fraction: 0.25
            }
        ),
        Ok(ApplyEffect::Applied)
    );
    assert_eq!(rtree.revision(), rev + 1);
    match rtree.node(split) {
        Some(Node::Split { fractions, .. }) => {
            assert!((fractions[0] - 0.25).abs() < 1e-6);
            assert!((fractions[1] - 0.75).abs() < 1e-6);
        }
        other => panic!("expected split, got {other:?}"),
    }
    let same_rev = rtree.revision();
    assert_eq!(
        apply_command(
            &mut rtree,
            Command::Resize {
                split,
                index: 0,
                fraction: 0.25
            }
        ),
        Ok(ApplyEffect::Applied)
    );
    assert_eq!(rtree.revision(), same_rev, "相同比例不加 revision");
    for edge in [0.0, 1.0, 0.0] {
        assert_eq!(
            apply_command(
                &mut rtree,
                Command::Resize {
                    split,
                    index: 0,
                    fraction: edge
                }
            ),
            Ok(ApplyEffect::Applied)
        );
        assert_tree_valid(&rtree, "resize edge");
    }
    let snapshot = tree_signature(&rtree);
    assert_eq!(
        apply_command(
            &mut rtree,
            Command::Resize {
                split,
                index: 2,
                fraction: 0.5
            }
        ),
        Err(ApplyError::Tree(TreeError::FractionIndexOutOfRange {
            node: split,
            index: 2,
            len: 2
        }))
    );
    assert!(matches!(
        apply_command(
            &mut rtree,
            Command::Resize {
                split,
                index: 0,
                fraction: f32::NAN
            }
        ),
        Err(ApplyError::Tree(TreeError::InvalidFraction { index: 0, value }))
            if value.is_nan()
    ));
    let leaf = rtree.find_tab(s).expect("s leaf").0;
    assert_eq!(
        apply_command(
            &mut rtree,
            Command::Resize {
                split: leaf,
                index: 0,
                fraction: 0.5
            }
        ),
        Err(ApplyError::Tree(TreeError::NotALeaf { node: leaf }))
    );
    assert_eq!(tree_signature(&rtree), snapshot);

    // Close：中间关闭调整 active，关闭最后一个 tab 变空树。
    let (u, v, w) = (TabId::mint(), TabId::mint(), TabId::mint());
    let mut ctree = leaf_tree(vec![u, v, w]);
    let leaf = ctree.root().expect("leaf");
    let rev = ctree.revision();
    assert_eq!(
        apply_command(&mut ctree, Command::Close { tab: v }),
        Ok(ApplyEffect::Closed { tab: v })
    );
    assert_eq!(ctree.revision(), rev + 1);
    assert_eq!(ctree.leaf_tabs(leaf), Some(&[u, w][..]));
    assert_eq!(ctree.active_tab(leaf), Some(u));
    assert_eq!(
        apply_command(&mut ctree, Command::Close { tab: u }),
        Ok(ApplyEffect::Closed { tab: u })
    );
    assert_eq!(
        apply_command(&mut ctree, Command::Close { tab: w }),
        Ok(ApplyEffect::Closed { tab: w })
    );
    assert_eq!(ctree.root(), None);
    assert_tree_valid(&ctree, "close all");
}

#[test]
fn qa_apply_command_errors_and_apply_commands_sequential_semantics() {
    let (a, b, c) = (TabId::mint(), TabId::mint(), TabId::mint());
    let (mut tree, left, _right) = two_leaves(vec![a, b], vec![c]);
    let root = tree.root().expect("root");
    let missing = TabId::mint();
    let snapshot = tree_signature(&tree);

    let cases: Vec<(Command, ApplyError)> = vec![
        (
            Command::Activate {
                leaf: left,
                tab: missing,
            },
            ApplyError::TabNotInLeaf {
                leaf: left,
                tab: missing,
            },
        ),
        (
            Command::Move {
                tab: missing,
                target: DropTarget::Append { leaf: left },
            },
            ApplyError::Tree(TreeError::TabNotFound { tab: missing }),
        ),
        (
            Command::Move {
                tab: a,
                target: DropTarget::Append { leaf: root },
            },
            ApplyError::Tree(TreeError::NotALeaf { node: root }),
        ),
        (
            Command::Move {
                tab: a,
                target: DropTarget::SplitOf {
                    leaf: root,
                    side: Side::Top,
                },
            },
            ApplyError::Tree(TreeError::NotALeaf { node: root }),
        ),
        (
            Command::Float {
                leaf: root,
                at: Vec2::ZERO,
            },
            ApplyError::Tree(TreeError::NotALeaf { node: root }),
        ),
        (
            Command::Close { tab: missing },
            ApplyError::Tree(TreeError::TabNotFound { tab: missing }),
        ),
        (
            Command::Resize {
                split: left,
                index: 0,
                fraction: 0.5,
            },
            ApplyError::Tree(TreeError::NotALeaf { node: left }),
        ),
    ];
    for (command, expected) in cases {
        assert_eq!(
            apply_command(&mut tree, command),
            Err(expected),
            "{command:?}"
        );
        assert_eq!(
            tree_signature(&tree),
            snapshot,
            "{command:?} 失败后树必须不变"
        );
    }

    // 单 tab 叶子向自身 split 的错误变体。
    let singleton = TabId::mint();
    let mut single = leaf_tree(vec![singleton]);
    let single_leaf = single.root().expect("leaf");
    assert_eq!(
        apply_command(
            &mut single,
            Command::Move {
                tab: singleton,
                target: DropTarget::SplitOf {
                    leaf: single_leaf,
                    side: Side::Right,
                },
            }
        ),
        Err(ApplyError::Tree(TreeError::SingleTabSelfSplit {
            node: single_leaf
        }))
    );

    // apply_commands：顺序提交，遇错即停，此前命令保留、失败与后续不生效。
    let (x, y, z) = (TabId::mint(), TabId::mint(), TabId::mint());
    let mut batch_tree = leaf_tree(vec![x, y, z]);
    let leaf = batch_tree.root().expect("leaf");
    let rev0 = batch_tree.revision();
    let err = apply_commands(
        &mut batch_tree,
        &[
            Command::Activate { leaf, tab: y },
            Command::Close { tab: missing },
            Command::Close { tab: x },
        ],
    );
    assert_eq!(
        err,
        Err(ApplyError::Tree(TreeError::TabNotFound { tab: missing }))
    );
    assert_eq!(batch_tree.revision(), rev0 + 1, "仅第一条成功命令生效");
    assert_eq!(batch_tree.active_tab(leaf), Some(y));
    assert_eq!(batch_tree.leaf_tabs(leaf), Some(&[x, y, z][..]));
    assert_tree_valid(&batch_tree, "batch error");

    let effects = apply_commands(
        &mut batch_tree,
        &[
            Command::Activate { leaf, tab: z },
            Command::Close { tab: y },
        ],
    )
    .expect("successful batch");
    assert_eq!(
        effects,
        vec![ApplyEffect::Applied, ApplyEffect::Closed { tab: y }]
    );
    assert_eq!(batch_tree.leaf_tabs(leaf), Some(&[x, z][..]));
    assert_eq!(batch_tree.active_tab(leaf), Some(z));
    assert_tree_valid(&batch_tree, "batch success");
}

// ---------------------------------------------------------------------------
// apply_space_command 全分支
// ---------------------------------------------------------------------------

#[test]
fn qa_apply_space_command_main_and_float_leaf_branches() {
    let (a, b, c) = (TabId::mint(), TabId::mint(), TabId::mint());
    let (tree, left, _right) = two_leaves(vec![a, b], vec![c]);
    let mut space = DockSpace::new(tree);

    // Main(Command::Float) 与 Main(Move->Window) 必须拒绝且不改空间。
    let snapshot = space_signature(&space);
    let float_cmd = Command::Float {
        leaf: left,
        at: Vec2::new(10.0, 20.0),
    };
    assert_eq!(
        apply_space_command(&mut space, SpaceCommand::Main(float_cmd)),
        Err(SpaceApplyError::UnsupportedMainCommand { command: float_cmd })
    );
    let move_window = Command::Move {
        tab: a,
        target: DropTarget::Window { at: Vec2::ZERO },
    };
    assert_eq!(
        apply_space_command(&mut space, SpaceCommand::Main(move_window)),
        Err(SpaceApplyError::UnsupportedMainCommand {
            command: move_window
        })
    );
    assert_eq!(space_signature(&space), snapshot);

    // Main(Activate) 与错误路径。
    assert_eq!(
        apply_space_command(
            &mut space,
            SpaceCommand::Main(Command::Activate { leaf: left, tab: b })
        ),
        Ok(SpaceApplyEffect::Main(ApplyEffect::Applied))
    );
    assert_eq!(space.main().active_tab(left), Some(b));
    let after = space_signature(&space);
    let missing = TabId::mint();
    assert_eq!(
        apply_space_command(
            &mut space,
            SpaceCommand::Main(Command::Close { tab: missing })
        ),
        Err(SpaceApplyError::Command(ApplyError::Tree(
            TreeError::TabNotFound { tab: missing }
        )))
    );
    assert_eq!(space_signature(&space), after);

    // FloatTab：从主面摘出成浮窗，几何与焦点正确。
    let effects = apply_space_command(
        &mut space,
        SpaceCommand::FloatTab {
            tab: a,
            at: Vec2::new(50.0, 60.0),
            size: Vec2::new(300.0, 200.0),
        },
    )
    .expect("float tab");
    let surface = match effects {
        SpaceApplyEffect::FloatingCreated { surface, tabs } => {
            assert_eq!(tabs, vec![a]);
            surface
        }
        other => panic!("expected FloatingCreated, got {other:?}"),
    };
    let window = *space.floating(surface).expect("floating").window();
    assert_eq!(window.pos, Vec2::new(50.0, 60.0));
    assert_eq!(window.size, Vec2::new(300.0, 200.0));
    assert!(window.visible);
    assert_eq!(space.focused(), Some(surface));
    assert_eq!(space.main().find_tab(a), None);
    assert_space_valid(&space, "FloatTab");

    // FloatTab 错误路径：非法几何 / 缺失 tab，均不改空间。
    let before = space_signature(&space);
    assert!(matches!(
        apply_space_command(
            &mut space,
            SpaceCommand::FloatTab {
                tab: b,
                at: Vec2::new(f32::NAN, 0.0),
                size: Vec2::new(100.0, 100.0),
            }
        ),
        Err(SpaceApplyError::Surface(
            SurfaceError::InvalidGeometry { .. }
        ))
    ));
    assert_eq!(
        apply_space_command(
            &mut space,
            SpaceCommand::FloatTab {
                tab: missing,
                at: Vec2::ZERO,
                size: Vec2::new(100.0, 100.0),
            }
        ),
        Err(SpaceApplyError::Surface(SurfaceError::Tree(
            TreeError::TabNotFound { tab: missing }
        )))
    );
    assert_eq!(space_signature(&space), before);

    // FloatLeaf：主树多 tab 叶子整叶浮出。
    let (x, y, z) = (TabId::mint(), TabId::mint(), TabId::mint());
    let (tree2, _left2, right2) = two_leaves(vec![x, y], vec![z]);
    let leaf2 = tree2.find_tab(x).expect("x leaf").0;
    let mut space2 = DockSpace::new(tree2);
    let effect = apply_space_command(
        &mut space2,
        SpaceCommand::FloatLeaf {
            leaf: leaf2,
            at: Vec2::new(10.0, 20.0),
            size: Vec2::new(220.0, 140.0),
        },
    )
    .expect("float leaf");
    let new_float = match effect {
        SpaceApplyEffect::FloatingCreated { surface, tabs } => {
            assert_eq!(tabs, vec![x, y]);
            surface
        }
        other => panic!("expected FloatingCreated, got {other:?}"),
    };
    assert_eq!(space2.main().root(), Some(right2));
    assert_eq!(space2.main().find_tab(z), Some((right2, 0)));
    assert_eq!(space2.focused(), Some(new_float));
    assert_space_valid(&space2, "FloatLeaf");

    // FloatLeaf 错误路径：目标为 Split / 失效叶 / 非法几何，均不改空间。
    let split_space = {
        let (x2, y2) = (TabId::mint(), TabId::mint());
        let (tree3, _, _) = two_leaves(vec![x2], vec![y2]);
        DockSpace::new(tree3)
    };
    let mut split_space = split_space;
    let split_root = split_space.main().root().expect("split root");
    let before = space_signature(&split_space);
    assert_eq!(
        apply_space_command(
            &mut split_space,
            SpaceCommand::FloatLeaf {
                leaf: split_root,
                at: Vec2::ZERO,
                size: Vec2::new(100.0, 100.0),
            }
        ),
        Err(SpaceApplyError::Surface(SurfaceError::Tree(
            TreeError::NotALeaf { node: split_root }
        )))
    );
    assert_eq!(space_signature(&split_space), before);
    let before2 = space_signature(&space2);
    assert_eq!(
        apply_space_command(
            &mut space2,
            SpaceCommand::FloatLeaf {
                leaf: leaf2,
                at: Vec2::ZERO,
                size: Vec2::new(100.0, 100.0),
            }
        ),
        Err(SpaceApplyError::Surface(SurfaceError::Tree(
            TreeError::NodeNotFound { node: leaf2 }
        )))
    );
    assert_eq!(space_signature(&space2), before2);
}

#[test]
fn qa_apply_space_command_move_tab_matrix() {
    // 1) 主面源：MoveTab -> Main(Append / SplitOf) 与 Float / Window。
    let (a, b) = (TabId::mint(), TabId::mint());
    let (tree, _left, right) = two_leaves(vec![a], vec![b]);
    let mut space = DockSpace::new(tree);
    assert_eq!(
        apply_space_command(
            &mut space,
            SpaceCommand::MoveTab {
                tab: a,
                target: SurfaceDropTarget::Main(DropTarget::Append { leaf: right }),
            }
        ),
        Ok(SpaceApplyEffect::Main(ApplyEffect::Applied))
    );
    assert_eq!(space.main().leaf_tabs(right), Some(&[b, a][..]));
    assert_eq!(space.main().active_tab(right), Some(a));
    assert_space_valid(&space, "main MoveTab Append");

    for side in [Side::Top, Side::Left] {
        let (x, y) = (TabId::mint(), TabId::mint());
        let (tree, _, target_leaf) = two_leaves(vec![x], vec![y]);
        let mut s = DockSpace::new(tree);
        assert_eq!(
            apply_space_command(
                &mut s,
                SpaceCommand::MoveTab {
                    tab: x,
                    target: SurfaceDropTarget::Main(DropTarget::SplitOf {
                        leaf: target_leaf,
                        side,
                    }),
                }
            ),
            Ok(SpaceApplyEffect::Main(ApplyEffect::Applied))
        );
        let moved = s.main().find_tab(x).expect("x").0;
        match s.main().node(target_leaf) {
            Some(Node::Split {
                axis,
                children,
                fractions,
            }) => {
                assert_eq!(
                    *axis,
                    if side == Side::Top {
                        Axis::Vertical
                    } else {
                        Axis::Horizontal
                    }
                );
                assert_eq!(fractions.as_slice(), [0.5, 0.5]);
                assert_eq!(children[0], moved);
            }
            other => panic!("expected split, got {other:?}"),
        }
        assert_space_valid(&s, "main MoveTab SplitOf");
    }

    for target in [
        SurfaceDropTarget::Float {
            at: Vec2::new(5.0, 6.0),
        },
        SurfaceDropTarget::Main(DropTarget::Window {
            at: Vec2::new(7.0, 8.0),
        }),
    ] {
        let (x, y) = (TabId::mint(), TabId::mint());
        let (tree, _, _) = two_leaves(vec![x], vec![y]);
        let mut s = DockSpace::new(tree);
        let effect = apply_space_command(&mut s, SpaceCommand::MoveTab { tab: x, target })
            .expect("move tab to float");
        match effect {
            SpaceApplyEffect::FloatingCreated { surface, tabs } => {
                assert_eq!(tabs, vec![x]);
                let window = *s.floating(surface).expect("float").window();
                assert_eq!(
                    window.pos,
                    match target {
                        SurfaceDropTarget::Float { at } => at,
                        SurfaceDropTarget::Main(DropTarget::Window { at }) => at,
                        _ => unreachable!(),
                    }
                );
                assert_eq!(window.size, WindowState::default().size);
            }
            other => panic!("expected FloatingCreated, got {other:?}"),
        }
        assert_space_valid(&s, "main MoveTab float");
    }

    // 2) 单 tab 浮窗源：回停主面按 Append / SplitOf，或重新 Float。
    let (a, b) = (TabId::mint(), TabId::mint());
    let (tree, _, right) = two_leaves(vec![a], vec![b]);
    let mut space = DockSpace::new(tree);
    let floating = space
        .tear_out_tab(b, WindowState::default())
        .expect("tear out b");
    let main_leaf = space.main().find_tab(a).expect("a leaf").0;
    assert_eq!(
        space.main().root(),
        Some(main_leaf),
        "right 叶塌缩后 left 上提"
    );
    assert_eq!(
        apply_space_command(
            &mut space,
            SpaceCommand::MoveTab {
                tab: b,
                target: SurfaceDropTarget::Main(DropTarget::Append { leaf: main_leaf }),
            }
        ),
        Ok(SpaceApplyEffect::WindowDockedBack {
            surface: floating,
            target_leaf: main_leaf
        })
    );
    assert!(space.floating(floating).is_none());
    assert_eq!(space.main().leaf_tabs(main_leaf), Some(&[a, b][..]));
    assert_eq!(space.focused(), None);
    assert_space_valid(&space, "single floating MoveTab Append");
    let _ = right;

    let (a, b) = (TabId::mint(), TabId::mint());
    let (tree, _, _) = two_leaves(vec![a], vec![b]);
    let mut space = DockSpace::new(tree);
    let floating = space
        .tear_out_tab(b, WindowState::default())
        .expect("tear out b");
    let main_leaf = space.main().find_tab(a).expect("a leaf").0;
    let effect = apply_space_command(
        &mut space,
        SpaceCommand::MoveTab {
            tab: b,
            target: SurfaceDropTarget::Main(DropTarget::SplitOf {
                leaf: main_leaf,
                side: Side::Bottom,
            }),
        },
    )
    .expect("single floating MoveTab SplitOf");
    let new_leaf = match effect {
        SpaceApplyEffect::WindowDockedBack {
            surface,
            target_leaf,
        } => {
            assert_eq!(surface, floating);
            assert_ne!(target_leaf, main_leaf);
            target_leaf
        }
        other => panic!("expected WindowDockedBack, got {other:?}"),
    };
    assert!(space.floating(floating).is_none());
    assert_eq!(space.main().leaf_tabs(new_leaf), Some(&[b][..]));
    match space.main().node(main_leaf) {
        Some(Node::Split {
            axis,
            children,
            fractions,
        }) => {
            assert_eq!(*axis, Axis::Vertical);
            assert_eq!(fractions.as_slice(), [0.5, 0.5]);
            assert_eq!(children[1], new_leaf, "Bottom 在目标叶之后");
        }
        other => panic!("expected split, got {other:?}"),
    }
    assert_space_valid(&space, "single floating MoveTab SplitOf");

    // 单 tab 浮窗 MoveTab -> Float：旧外壳销毁、新浮窗创建（效果只报告新浮窗）。
    let (a, b) = (TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(leaf_tree(vec![a, b]));
    let old_float = space
        .tear_out_tab(b, WindowState::default())
        .expect("tear out b");
    let effect = apply_space_command(
        &mut space,
        SpaceCommand::MoveTab {
            tab: b,
            target: SurfaceDropTarget::Float {
                at: Vec2::new(30.0, 40.0),
            },
        },
    )
    .expect("single floating MoveTab Float");
    let new_float = match effect {
        SpaceApplyEffect::FloatingCreated { surface, tabs } => {
            assert_eq!(tabs, vec![b]);
            surface
        }
        other => panic!("expected FloatingCreated, got {other:?}"),
    };
    assert!(space.floating(old_float).is_none(), "空源浮窗外壳必须销毁");
    assert!(space.floating(new_float).is_some());
    assert_ne!(old_float, new_float);
    assert_eq!(space.focused(), Some(new_float));
    assert_eq!(
        space.floating(new_float).expect("new").window().pos,
        Vec2::new(30.0, 40.0)
    );
    assert_space_valid(&space, "single floating MoveTab Float");

    // 3) 多 tab 浮窗源：回停主面 / 并入已有浮窗被拒绝；摘出单个 tab 成新浮窗允许。
    let (a, b, c) = (TabId::mint(), TabId::mint(), TabId::mint());
    let (tree, _left, right) = two_leaves(vec![a], vec![b, c]);
    let mut space = DockSpace::new(tree);
    let floating = space
        .tear_out_leaf(right, WindowState::default())
        .expect("tear out [b,c]");
    let main_leaf = space.main().find_tab(a).expect("a leaf").0;
    let floating_leaf = space
        .floating(floating)
        .expect("float")
        .tree()
        .root()
        .expect("float root");
    let _ = floating_leaf;

    let effect = apply_space_command(
        &mut space,
        SpaceCommand::MoveTab {
            tab: b,
            target: SurfaceDropTarget::Float {
                at: Vec2::new(15.0, 25.0),
            },
        },
    )
    .expect("split single tab out of multi-tab floating");
    let new_float = match effect {
        SpaceApplyEffect::FloatingCreated { surface, tabs } => {
            assert_eq!(tabs, vec![b]);
            surface
        }
        other => panic!("expected FloatingCreated, got {other:?}"),
    };
    assert_ne!(new_float, floating);
    assert!(space.floating(floating).is_some(), "源浮窗仍有 c，必须保留");
    assert_eq!(
        space.floating(floating).expect("source").tree().tab_count(),
        1
    );
    assert!(space
        .floating(floating)
        .expect("source")
        .tree()
        .find_tab(c)
        .is_some());
    assert_eq!(space.focused(), Some(new_float));
    assert_space_valid(&space, "multi floating MoveTab Float");
    assert_unique(&space, "multi floating MoveTab Float");

    // 多 tab 浮窗摘出单 tab 回停主面：Stage 2 起支持。
    let source_floating = floating;
    let effect = apply_space_command(
        &mut space,
        SpaceCommand::MoveTab {
            tab: c,
            target: SurfaceDropTarget::Main(DropTarget::Append { leaf: main_leaf }),
        },
    )
    .expect("move c from floating back to main");
    assert!(matches!(
        effect,
        SpaceApplyEffect::WindowDockedBack { .. } | SpaceApplyEffect::Updated
    ));
    assert!(space.main().find_tab(c).is_some());
    assert!(
        space.floating(source_floating).is_none(),
        "源浮窗清空后自动销毁外壳"
    );
    assert_space_valid(&space, "multi floating MoveTab back to main");
    assert_unique(&space, "multi floating MoveTab back to main");

    // 不存在的 tab。
    let missing = TabId::mint();
    let before = space_signature(&space);
    assert_eq!(
        apply_space_command(
            &mut space,
            SpaceCommand::MoveTab {
                tab: missing,
                target: SurfaceDropTarget::Float { at: Vec2::ZERO },
            }
        ),
        Err(SpaceApplyError::Surface(SurfaceError::Tree(
            TreeError::TabNotFound { tab: missing }
        )))
    );
    assert_eq!(space_signature(&space), before);
}

#[test]
fn qa_apply_space_command_dock_back_close_and_state_ops() {
    // DockBackWindow -> Append / SplitOf / InvalidDockTarget / 失效 surface。
    let (a, b) = (TabId::mint(), TabId::mint());
    let (tree, _, _) = two_leaves(vec![a], vec![b]);
    let mut space = DockSpace::new(tree);
    let floating = space
        .tear_out_tab(b, WindowState::default())
        .expect("tear out b");
    let main_leaf = space.main().find_tab(a).expect("a leaf").0;
    assert_eq!(
        apply_space_command(
            &mut space,
            SpaceCommand::DockBackWindow {
                surface: floating,
                target: SurfaceDropTarget::Main(DropTarget::Append { leaf: main_leaf }),
            }
        ),
        Ok(SpaceApplyEffect::WindowDockedBack {
            surface: floating,
            target_leaf: main_leaf
        })
    );
    assert!(space.floating(floating).is_none());
    assert_eq!(space.main().leaf_tabs(main_leaf), Some(&[a, b][..]));
    assert_space_valid(&space, "DockBackWindow Append");

    // SplitOf 回停。
    let (a, b) = (TabId::mint(), TabId::mint());
    let (tree, _, _) = two_leaves(vec![a], vec![b]);
    let mut space = DockSpace::new(tree);
    let floating = space
        .tear_out_tab(b, WindowState::default())
        .expect("tear out b");
    let main_leaf = space.main().find_tab(a).expect("a leaf").0;
    let effect = apply_space_command(
        &mut space,
        SpaceCommand::DockBackWindow {
            surface: floating,
            target: SurfaceDropTarget::Main(DropTarget::SplitOf {
                leaf: main_leaf,
                side: Side::Right,
            }),
        },
    )
    .expect("DockBackWindow SplitOf");
    let new_leaf = match effect {
        SpaceApplyEffect::WindowDockedBack {
            surface,
            target_leaf,
        } => {
            assert_eq!(surface, floating);
            target_leaf
        }
        other => panic!("expected WindowDockedBack, got {other:?}"),
    };
    assert_eq!(space.main().leaf_tabs(new_leaf), Some(&[b][..]));
    match space.main().node(main_leaf) {
        Some(Node::Split { axis, children, .. }) => {
            assert_eq!(*axis, Axis::Horizontal);
            assert_eq!(children[1], new_leaf, "Right 在目标叶之后");
        }
        other => panic!("expected split, got {other:?}"),
    }
    assert_space_valid(&space, "DockBackWindow SplitOf");

    // 非法回停目标与缺失/失效 surface。
    let (c, d, e) = (TabId::mint(), TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(leaf_tree(vec![c, d, e]));
    let f1 = space.tear_out_tab(c, WindowState::default()).expect("f1");
    let f2 = space.tear_out_tab(d, WindowState::default()).expect("f2");
    let main_leaf = space.main().root().expect("main leaf");
    let before = space_signature(&space);
    for target in [
        SurfaceDropTarget::Main(DropTarget::Window { at: Vec2::ZERO }),
        SurfaceDropTarget::Float { at: Vec2::ZERO },
    ] {
        assert_eq!(
            apply_space_command(
                &mut space,
                SpaceCommand::DockBackWindow {
                    surface: f1,
                    target
                }
            ),
            Err(SpaceApplyError::InvalidDockTarget { target })
        );
        assert_eq!(space_signature(&space), before);
    }
    let self_dock = SurfaceDropTarget::Floating {
        surface: f1,
        target: DropTarget::Append {
            leaf: space
                .floating(f1)
                .expect("f1 exists")
                .tree()
                .root()
                .expect("f1 root"),
        },
    };
    assert_eq!(
        apply_space_command(
            &mut space,
            SpaceCommand::DockBackWindow {
                surface: f1,
                target: self_dock
            }
        ),
        Err(SpaceApplyError::Surface(SurfaceError::SelfDock {
            surface: f1
        }))
    );
    assert_eq!(space_signature(&space), before);
    let _ = main_leaf;

    // CloseFloating：Hide（焦点转移 + 保留外壳）、Reopen、SetClosePolicy Detach/Delete。
    let effects = apply_space_command(&mut space, SpaceCommand::CloseFloating { surface: f2 })
        .expect("Hide f2");
    assert_eq!(
        effects,
        SpaceApplyEffect::FloatingClosed {
            surface: f2,
            policy: ClosePolicy::Hide,
            destroyed: false
        }
    );
    assert!(space.floating(f2).is_some());
    assert!(!space.floating(f2).expect("f2").window().visible);
    assert_eq!(space.focused(), Some(f1), "Hide 焦点转移到 f1");
    assert_space_valid(&space, "CloseFloating Hide");

    let z_before = space.next_z_order();
    assert_eq!(
        apply_space_command(&mut space, SpaceCommand::ReopenFloating { surface: f2 }),
        Ok(SpaceApplyEffect::FloatingReopened { surface: f2 })
    );
    assert!(space.floating(f2).expect("f2").window().visible);
    assert_eq!(space.next_z_order(), z_before + 1);
    assert_eq!(space.focused(), Some(f2));

    assert_eq!(
        apply_space_command(
            &mut space,
            SpaceCommand::SetClosePolicy {
                surface: f2,
                policy: ClosePolicy::Detach
            }
        ),
        Ok(SpaceApplyEffect::Updated)
    );
    let main_before = tree_signature(space.main());
    assert_eq!(
        apply_space_command(&mut space, SpaceCommand::CloseFloating { surface: f2 }),
        Ok(SpaceApplyEffect::FloatingClosed {
            surface: f2,
            policy: ClosePolicy::Detach,
            destroyed: true
        })
    );
    assert!(space.floating(f2).is_none());
    assert_eq!(space.focused(), None, "Detach 后焦点回主面");
    assert_ne!(tree_signature(space.main()), main_before);
    assert!(space.main().find_tab(d).is_some());
    assert_space_valid(&space, "CloseFloating Detach");

    assert_eq!(
        apply_space_command(
            &mut space,
            SpaceCommand::SetClosePolicy {
                surface: f1,
                policy: ClosePolicy::Delete
            }
        ),
        Ok(SpaceApplyEffect::Updated)
    );
    assert_eq!(
        apply_space_command(&mut space, SpaceCommand::CloseFloating { surface: f1 }),
        Ok(SpaceApplyEffect::FloatingClosed {
            surface: f1,
            policy: ClosePolicy::Delete,
            destroyed: true
        })
    );
    assert!(space.floating(f1).is_none());
    assert_eq!(space.main().find_tab(c), None);
    assert_space_valid(&space, "CloseFloating Delete");

    // 失效 SurfaceId 的各个命令都报 SurfaceNotFound 且空间不变。
    let stale = f1;
    let snapshot = space_signature(&space);
    let invalids = [
        SpaceCommand::CloseFloating { surface: stale },
        SpaceCommand::ReopenFloating { surface: stale },
        SpaceCommand::BringToFront { surface: stale },
        SpaceCommand::SetWindowGeometry {
            surface: stale,
            pos: Vec2::ZERO,
            size: Vec2::new(10.0, 10.0),
        },
        SpaceCommand::SetClosePolicy {
            surface: stale,
            policy: ClosePolicy::Hide,
        },
        SpaceCommand::SetMinimized {
            surface: stale,
            minimized: true,
        },
        SpaceCommand::DockBackWindow {
            surface: stale,
            target: SurfaceDropTarget::Main(DropTarget::Append {
                leaf: space.main().root().expect("main leaf"),
            }),
        },
    ];
    for command in invalids {
        assert!(matches!(
            apply_space_command(&mut space, command),
            Err(SpaceApplyError::Surface(
                SurfaceError::SurfaceNotFound { .. }
            ))
        ));
        assert_eq!(space_signature(&space), snapshot, "{command:?}");
    }

    // BringToFront / FocusMain / SetWindowGeometry / SetMinimized 正向与非法几何。
    let (x, y, z) = (TabId::mint(), TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(leaf_tree(vec![x, y, z]));
    let first = space
        .tear_out_tab(x, WindowState::default())
        .expect("first");
    let second = space
        .tear_out_tab(y, WindowState::default())
        .expect("second");
    let z_before = space.next_z_order();
    assert_eq!(
        apply_space_command(&mut space, SpaceCommand::FocusMain),
        Ok(SpaceApplyEffect::FocusChanged { focused: None })
    );
    assert_eq!(space.focused(), None);
    assert_eq!(space.next_z_order(), z_before, "FocusMain 不改 z_order");
    assert_eq!(
        apply_space_command(&mut space, SpaceCommand::BringToFront { surface: first }),
        Ok(SpaceApplyEffect::FocusChanged {
            focused: Some(first)
        })
    );
    assert!(space.is_in_front_of(first, second));
    assert_eq!(space.focused(), Some(first));
    assert_eq!(
        apply_space_command(
            &mut space,
            SpaceCommand::SetWindowGeometry {
                surface: first,
                pos: Vec2::new(-10.0, 20.0),
                size: Vec2::new(200.0, 150.0)
            }
        ),
        Ok(SpaceApplyEffect::Updated)
    );
    let window = *space.floating(first).expect("first").window();
    assert_eq!(window.pos, Vec2::new(-10.0, 20.0));
    assert_eq!(window.size, Vec2::new(200.0, 150.0));
    assert_eq!(
        apply_space_command(
            &mut space,
            SpaceCommand::SetMinimized {
                surface: first,
                minimized: true
            }
        ),
        Ok(SpaceApplyEffect::Updated)
    );
    assert!(space.floating(first).expect("first").window().minimized);
    let before_bad = space_signature(&space);
    assert!(matches!(
        apply_space_command(
            &mut space,
            SpaceCommand::SetWindowGeometry {
                surface: first,
                pos: Vec2::new(f32::INFINITY, 0.0),
                size: Vec2::new(10.0, 10.0),
            }
        ),
        Err(SpaceApplyError::Surface(
            SurfaceError::InvalidGeometry { .. }
        ))
    ));
    assert_eq!(space_signature(&space), before_bad);
    assert_space_valid(&space, "state ops");

    // apply_space_commands 成功批量与顺序提交失败语义。
    assert_eq!(
        apply_space_commands(
            &mut space,
            &[
                SpaceCommand::FocusMain,
                SpaceCommand::SetMinimized {
                    surface: second,
                    minimized: true,
                },
                SpaceCommand::BringToFront { surface: second },
            ]
        ),
        Ok(vec![
            SpaceApplyEffect::FocusChanged { focused: None },
            SpaceApplyEffect::Updated,
            SpaceApplyEffect::FocusChanged {
                focused: Some(second)
            },
        ])
    );
    assert_eq!(space.focused(), Some(second));
    assert!(space.floating(second).expect("second").window().minimized);

    let before_batch = space_signature(&space);
    let z_batch = space.next_z_order();
    assert!(matches!(
        apply_space_commands(
            &mut space,
            &[
                SpaceCommand::BringToFront { surface: first },
                SpaceCommand::SetWindowGeometry {
                    surface: first,
                    pos: Vec2::new(f32::NAN, 0.0),
                    size: Vec2::new(10.0, 10.0),
                },
                SpaceCommand::FocusMain,
            ]
        ),
        Err(SpaceApplyError::Surface(
            SurfaceError::InvalidGeometry { .. }
        ))
    ));
    assert_eq!(
        space.next_z_order(),
        z_batch + 1,
        "第一条 BringToFront 已生效"
    );
    assert_eq!(space.focused(), Some(first), "失败后的 FocusMain 不生效");
    assert_ne!(space_signature(&space), before_batch);
    assert_space_valid(&space, "batch failure partial apply");
}

// ---------------------------------------------------------------------------
// z-order 遮挡命中与排除
// ---------------------------------------------------------------------------

fn floating_layout(space: &DockSpace, id: SurfaceId, style: &Style) -> Layout {
    let surface = space.floating(id).expect("floating exists");
    let window = *surface.window();
    let content = Rect::from_min_max(
        Vec2::new(window.pos.x, window.pos.y + WINDOW_TITLE_HEIGHT),
        Vec2::new(window.pos.x + window.size.x, window.pos.y + window.size.y),
    );
    project(surface.tree(), content, style)
}

#[test]
fn qa_hit_test_surfaces_respects_z_order_occlusion_hidden_minimized_exclusion() {
    let (m, x, y) = (TabId::mint(), TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(leaf_tree(vec![m, x, y]));
    let low = space
        .tear_out_tab(
            x,
            WindowState::new(Vec2::new(100.0, 100.0), Vec2::new(300.0, 200.0)),
        )
        .expect("tear out x");
    let high = space
        .tear_out_tab(
            y,
            WindowState::new(Vec2::new(150.0, 150.0), Vec2::new(300.0, 200.0)),
        )
        .expect("tear out y");
    assert_eq!(space.focused(), Some(high));
    let style = Style::default();
    let viewport = Rect::from_min_max(Vec2::ZERO, Vec2::new(WIDTH, HEIGHT));
    let main_layout = project(space.main(), viewport, &style);
    let low_layout = floating_layout(&space, low, &style);
    let high_layout = floating_layout(&space, high, &style);
    let main_root = space.main().root().expect("main root leaf");
    let low_leaf = space
        .floating(low)
        .expect("low")
        .tree()
        .root()
        .expect("low root");
    let high_leaf = space
        .floating(high)
        .expect("high")
        .tree()
        .root()
        .expect("high root");

    let call = |point: Vec2,
                exclude: Option<SurfaceId>,
                space: &DockSpace,
                layouts: &[(SurfaceId, Layout)]|
     -> Option<SurfaceDropTarget> {
        let views: Vec<FloatingSurfaceView<'_>> = layouts
            .iter()
            .filter_map(|(id, layout)| {
                space
                    .floating(*id)
                    .map(|surface| FloatingSurfaceView::new(*id, surface.tree(), layout))
            })
            .collect();
        let main_view = MainSurfaceView {
            tree: space.main(),
            layout: &main_layout,
        };
        if let Some(exclude) = exclude {
            hit_test_surfaces_excluding(
                point,
                space,
                &main_view,
                &views,
                &edge_band_hit(),
                Some(exclude),
            )
        } else {
            hit_test_surfaces(point, space, &main_view, &views, &edge_band_hit())
        }
    };
    let layouts = [(low, low_layout.clone()), (high, high_layout.clone())];

    // 重叠区：高层 high 命中即止，不穿透到 low 或主面。
    let overlap = Vec2::new(250.0, 250.0);
    assert_eq!(
        call(overlap, None, &space, &layouts),
        Some(SurfaceDropTarget::Floating {
            surface: high,
            target: DropTarget::Append { leaf: high_leaf }
        })
    );
    // 只有高层标题栏覆盖的位置：遮挡下层且返回 None。
    let high_title_only = Vec2::new(160.0, 155.0);
    assert_eq!(call(high_title_only, None, &space, &layouts), None);

    // 把 low 置顶后，同一重叠区命中 low。
    space.bring_to_front(low).expect("bring low front");
    assert_eq!(
        call(overlap, None, &space, &layouts),
        Some(SurfaceDropTarget::Floating {
            surface: low,
            target: DropTarget::Append { leaf: low_leaf }
        })
    );
    // 排除被拖动窗口自身后，重叠区应命中下层 high。
    assert_eq!(
        call(overlap, Some(low), &space, &layouts),
        Some(SurfaceDropTarget::Floating {
            surface: high,
            target: DropTarget::Append { leaf: high_leaf }
        })
    );

    // low 隐藏：命中穿透到 high；low 重新显示并置顶后最小化：跳过 low 命中 high。
    space.close_floating(low).expect("hide low");
    assert_eq!(
        call(overlap, None, &space, &layouts),
        Some(SurfaceDropTarget::Floating {
            surface: high,
            target: DropTarget::Append { leaf: high_leaf }
        })
    );
    space.reopen_floating(low).expect("reopen low");
    space.set_minimized(low, true).expect("minimize low");
    assert_eq!(
        call(overlap, None, &space, &layouts),
        Some(SurfaceDropTarget::Floating {
            surface: high,
            target: DropTarget::Append { leaf: high_leaf }
        })
    );
    space.set_minimized(low, false).expect("restore low");

    // 高层内容边缘带仍按 SplitOf 命中高层；不落到低层或主面。
    let high_rect = Rect::from_min_max(
        Vec2::new(150.0, 150.0 + WINDOW_TITLE_HEIGHT),
        Vec2::new(450.0, 350.0),
    );
    let inner_point = Vec2::new(
        high_rect.min.x + 5.0,
        (high_rect.min.y + high_rect.max.y) * 0.5,
    );
    match call(inner_point, None, &space, &layouts) {
        Some(SurfaceDropTarget::Floating { surface, target }) => {
            assert_eq!(surface, low, "此时 low 已 reopen 置顶且未最小化");
            assert!(matches!(target, DropTarget::SplitOf { .. }));
        }
        other => panic!("expected low SplitOf, got {other:?}"),
    }

    // 主面空白内容区命中主面；视口外命中提升为 Float。
    assert_eq!(
        call(Vec2::new(400.0, 450.0), None, &space, &layouts),
        Some(SurfaceDropTarget::Main(DropTarget::Append {
            leaf: main_root
        }))
    );
    assert_eq!(
        call(Vec2::new(-10.0, 300.0), None, &space, &layouts),
        Some(SurfaceDropTarget::Float {
            at: Vec2::new(-10.0, 300.0)
        })
    );
}

// ---------------------------------------------------------------------------
// Interaction::step_space：DraggingWindow 与 tab 拖拽 / 点击
// ---------------------------------------------------------------------------

struct SceneFixture {
    space: DockSpace,
    main_layout: Layout,
    floating_layouts: Vec<(SurfaceId, Layout)>,
}

impl SceneFixture {
    fn new(space: DockSpace) -> Self {
        let style = Style::default();
        let viewport = Rect::from_min_max(Vec2::ZERO, Vec2::new(WIDTH, HEIGHT));
        let main_layout = project(space.main(), viewport, &style);
        let floating_layouts: Vec<(SurfaceId, Layout)> = space
            .floating_ids_by_z_order()
            .into_iter()
            .map(|id| (id, floating_layout(&space, id, &style)))
            .collect();
        Self {
            space,
            main_layout,
            floating_layouts,
        }
    }

    fn step(&self, interaction: &mut Interaction, event: Event) -> Vec<SpaceCommand> {
        let views: Vec<FloatingSurfaceView<'_>> = self
            .floating_layouts
            .iter()
            .filter_map(|(id, layout)| {
                self.space
                    .floating(*id)
                    .map(|surface| FloatingSurfaceView::new(*id, surface.tree(), layout))
            })
            .collect();
        let scene = SpaceScene::new(&self.space, &self.main_layout, self.space.main(), &views);
        interaction.step_space(event, &scene)
    }
}

#[test]
fn qa_interaction_step_space_dragging_window_and_tab_commands() {
    // 1) DraggingWindow：非有限 grab_offset 收敛为 0；移动产出几何命令；松手回停。
    let (a, b) = (TabId::mint(), TabId::mint());
    let (tree, _, _) = two_leaves(vec![a], vec![b]);
    let mut space = DockSpace::new(tree);
    let floating = space
        .tear_out_tab(b, WindowState::default())
        .expect("tear out b");
    let main_leaf = space.main().find_tab(a).expect("a leaf").0;
    let fixture = SceneFixture::new(space);
    let mut interaction = Interaction::new(Config::default());
    assert!(interaction.begin_window_drag(floating, Vec2::new(f32::NAN, 5.0)));
    match interaction.state() {
        DragState::DraggingWindow {
            surface,
            grab_offset,
            target,
            ..
        } => {
            assert_eq!(*surface, floating);
            assert_eq!(*grab_offset, Vec2::new(0.0, 5.0));
            assert_eq!(*target, None);
        }
        other => panic!("expected DraggingWindow, got {other:?}"),
    }
    assert!(
        !interaction.begin_window_drag(floating, Vec2::ZERO),
        "非 Idle 状态不能再开始窗口拖动"
    );
    let move_point = Vec2::new(400.0, 300.0);
    let commands = fixture.step(&mut interaction, Event::PointerMove { at: move_point });
    assert_eq!(
        commands,
        vec![SpaceCommand::SetWindowGeometry {
            surface: floating,
            pos: Vec2::new(400.0, 295.0),
            size: WindowState::default().size,
        }]
    );
    assert!(matches!(
        interaction.state(),
        DragState::DraggingWindow {
            target: Some(SurfaceDropTarget::Main(DropTarget::Append { leaf })),
            ..
        } if *leaf == main_leaf
    ));
    let release_commands = fixture.step(&mut interaction, Event::PointerUp { at: move_point });
    assert_eq!(
        release_commands,
        vec![SpaceCommand::DockBackWindow {
            surface: floating,
            target: SurfaceDropTarget::Main(DropTarget::Append { leaf: main_leaf }),
        }]
    );
    assert_eq!(interaction.state(), &DragState::Idle);

    // 2) 按标题栏但不移动即松手：不回停。
    let (a, b) = (TabId::mint(), TabId::mint());
    let (tree, _, _) = two_leaves(vec![a], vec![b]);
    let mut space = DockSpace::new(tree);
    let floating = space
        .tear_out_tab(b, WindowState::default())
        .expect("tear out b");
    let fixture = SceneFixture::new(space);
    let mut interaction = Interaction::new(Config::default());
    assert!(interaction.begin_window_drag(floating, Vec2::new(10.0, 10.0)));
    let commands = fixture.step(
        &mut interaction,
        Event::PointerUp {
            at: Vec2::new(400.0, 300.0),
        },
    );
    assert!(commands.is_empty(), "未移动过不应回停");
    assert_eq!(interaction.state(), &DragState::Idle);

    // 3) Escape / FocusLost 取消拖动，不产命令。
    assert!(interaction.begin_window_drag(floating, Vec2::new(10.0, 10.0)));
    assert!(fixture.step(&mut interaction, Event::Escape).is_empty());
    assert_eq!(interaction.state(), &DragState::Idle);
    assert!(interaction.begin_window_drag(floating, Vec2::new(10.0, 10.0)));
    assert!(fixture.step(&mut interaction, Event::FocusLost).is_empty());
    assert_eq!(interaction.state(), &DragState::Idle);

    // 4) tab 点击（Pending -> 原地抬起）产出 Activate；拖出 viewport 产出 MoveTab->Float。
    let (a, b) = (TabId::mint(), TabId::mint());
    let tree = leaf_tree(vec![a, b]);
    let left = tree.root().expect("root leaf");
    let fixture = SceneFixture::new(DockSpace::new(tree));
    let mut interaction = Interaction::new(Config::default());
    let tab_point = Vec2::new(40.0, 10.0);
    let outside = Vec2::new(-20.0, 80.0);
    let down = fixture.step(
        &mut interaction,
        Event::PointerDown {
            at: tab_point,
            hit: PointerHit::Tab { leaf: left, tab: a },
        },
    );
    assert!(down.is_empty());
    assert!(matches!(interaction.state(), DragState::Pending { .. }));
    let click_up = fixture.step(&mut interaction, Event::PointerUp { at: tab_point });
    assert_eq!(
        click_up,
        vec![SpaceCommand::Main(Command::Activate { leaf: left, tab: a })]
    );
    assert_eq!(interaction.state(), &DragState::Idle);

    let _ = fixture.step(
        &mut interaction,
        Event::PointerDown {
            at: tab_point,
            hit: PointerHit::Tab { leaf: left, tab: b },
        },
    );
    let dragging = fixture.step(&mut interaction, Event::PointerMove { at: outside });
    assert!(dragging.is_empty());
    match interaction.state() {
        DragState::DraggingTab {
            tab,
            surface_target: Some(SurfaceDropTarget::Float { at }),
            ..
        } => {
            assert_eq!(*tab, b);
            assert_eq!(*at, outside);
        }
        other => panic!("expected DraggingTab -> Float, got {other:?}"),
    }
    let drop_commands = fixture.step(&mut interaction, Event::PointerUp { at: outside });
    assert_eq!(
        drop_commands,
        vec![SpaceCommand::MoveTab {
            tab: b,
            target: SurfaceDropTarget::Float { at: outside },
        }]
    );
}
