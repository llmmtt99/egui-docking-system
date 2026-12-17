//! Stage 4 独立 QA：主↔浮、浮↔浮全向互合并、多 Tab 浮窗单 Tab 摘出、
//! 浮窗内 tab 激活 / 关闭 / 分隔条调整，以及 Stage 2 声明的组合兜底非单事务路径
//! （apply.rs:882 / :983）失败回滚与策略原子性。

use docking_core::{
    Axis, DockSpace, LeafDragPolicy, LeafDropPolicy, LeafPolicy, Node, NodeId, SurfaceId, TabId,
    Tree, Vec2, WindowState,
};
use docking_interaction::{
    apply_space_command, Command, DropTarget, SpaceApplyEffect, SpaceApplyError, SurfaceDropTarget,
};

fn two_leaves(left: Vec<TabId>, right: Vec<TabId>) -> (Tree, NodeId, NodeId) {
    let first_left = left[0];
    let mut tree = Tree::new_with_leaf(left).expect("tree");
    let root = tree.root().expect("root");
    let right_leaf = tree
        .split_leaf(root, Axis::Horizontal, right, false)
        .expect("split");
    let left_leaf = tree.find_tab(first_left).expect("left").0;
    (tree, left_leaf, right_leaf)
}

fn assert_valid(space: &DockSpace) {
    assert!(space.validate_all().is_ok(), "{:?}", space.validate_all());
}

fn only_leaf(tree: &Tree) -> NodeId {
    let mut leaves = tree.iter_leaves();
    let (leaf, _) = leaves.next().expect("at least one leaf");
    assert!(leaves.next().is_none(), "expected a single leaf");
    leaf
}

fn snapshot_counts(space: &DockSpace) -> (u64, usize, usize, u64) {
    let floating_revisions: u64 = space
        .floating_ids_by_z_order()
        .into_iter()
        .filter_map(|id| space.floating(id))
        .map(|surface| surface.tree().revision())
        .sum();
    (
        space.main().revision(),
        space.main().tab_count(),
        space.floating_count(),
        floating_revisions,
    )
}

fn make_floating(space: &mut DockSpace, tabs: Vec<TabId>, pos: Vec2) -> SurfaceId {
    let surface = space
        .tear_out_tab(tabs[0], WindowState::new(pos, Vec2::new(300.0, 200.0)))
        .expect("tear out first tab");
    let leaf = only_leaf(space.floating(surface).expect("surface").tree());
    for tab in &tabs[1..] {
        apply_space_command(
            space,
            SpaceCommand::MoveTab {
                tab: *tab,
                target: SurfaceDropTarget::Floating {
                    surface,
                    target: DropTarget::Append { leaf },
                },
            },
        )
        .expect("append to floating");
    }
    surface
}

use docking_interaction::SpaceCommand;

#[test]
fn bidirectional_cross_surface_tab_leaf_and_window_merges() {
    let tabs: Vec<TabId> = (0..8).map(|_| TabId::mint()).collect();
    let (main, _left, _right) = two_leaves(
        vec![tabs[0], tabs[1], tabs[4], tabs[5], tabs[6], tabs[7]],
        vec![tabs[2], tabs[3]],
    );
    let mut space = DockSpace::new(main);

    // f1：多 tab 浮窗（单叶）；f2：单 tab 浮窗。
    let f1 = make_floating(&mut space, vec![tabs[4], tabs[5]], Vec2::new(40.0, 40.0));
    let f2 = space
        .tear_out_tab(
            tabs[6],
            WindowState::new(Vec2::new(400.0, 40.0), Vec2::new(260.0, 180.0)),
        )
        .expect("f2");
    assert_valid(&space);

    // 1) 主 → 浮（单 Tab Append）：tabs[0] 并入 f1 叶子。
    let f1_leaf = only_leaf(space.floating(f1).expect("f1").tree());
    let effect = apply_space_command(
        &mut space,
        SpaceCommand::MoveTab {
            tab: tabs[0],
            target: SurfaceDropTarget::Floating {
                surface: f1,
                target: DropTarget::Append { leaf: f1_leaf },
            },
        },
    )
    .expect("main to floating append");
    assert_eq!(effect, SpaceApplyEffect::Updated);
    assert!(space.main().find_tab(tabs[0]).is_none());
    assert!(space
        .floating(f1)
        .expect("f1")
        .tree()
        .find_tab(tabs[0])
        .is_some());
    assert_valid(&space);

    // 2) 主 → 浮（单 Tab SplitOf）：tabs[1] 在 f1 左叶旁拆分。
    let effect = apply_space_command(
        &mut space,
        SpaceCommand::MoveTab {
            tab: tabs[1],
            target: SurfaceDropTarget::Floating {
                surface: f1,
                target: DropTarget::SplitOf {
                    leaf: f1_leaf,
                    side: docking_interaction::Side::Left,
                },
            },
        },
    )
    .expect("main to floating split");
    assert_eq!(effect, SpaceApplyEffect::Updated);
    assert_eq!(space.floating(f1).expect("f1").tree().tab_count(), 4);
    assert_eq!(space.floating(f1).expect("f1").tree().node_count(), 3);
    assert_valid(&space);

    // 3) 浮 → 主（多 Tab 浮窗中单 Tab 摘出 Append）：从 f1 摘出 tabs[5] 并入主右叶。
    let right = space.main().find_tab(tabs[2]).expect("right leaf").0;
    let effect = apply_space_command(
        &mut space,
        SpaceCommand::MoveTab {
            tab: tabs[5],
            target: SurfaceDropTarget::Main(DropTarget::Append { leaf: right }),
        },
    )
    .expect("floating to main append");
    assert_eq!(effect, SpaceApplyEffect::Updated);
    assert!(space
        .floating(f1)
        .expect("f1 survives")
        .tree()
        .find_tab(tabs[5])
        .is_none());
    assert_eq!(
        space.main().leaf_tabs(right),
        Some(&[tabs[2], tabs[3], tabs[5]][..])
    );
    assert_valid(&space);

    // 4) 浮 → 主（单 Tab SplitOf）：从 f1 摘出 tabs[0] 到主右叶下方。
    let right = space.main().find_tab(tabs[2]).expect("right leaf").0;
    let effect = apply_space_command(
        &mut space,
        SpaceCommand::MoveTab {
            tab: tabs[0],
            target: SurfaceDropTarget::Main(DropTarget::SplitOf {
                leaf: right,
                side: docking_interaction::Side::Bottom,
            }),
        },
    )
    .expect("floating to main split");
    assert_eq!(effect, SpaceApplyEffect::Updated);
    assert!(space.main().find_tab(tabs[0]).is_some());
    assert_valid(&space);

    // 5) 浮 → 浮（单 Tab Append）：f2 的 tabs[6] 并入 f1；f2 空壳自动销毁。
    let f1_root = space
        .floating(f1)
        .expect("f1")
        .tree()
        .root()
        .expect("f1 root");
    let f1_target_leaf = space
        .floating(f1)
        .expect("f1")
        .tree()
        .find_tab(tabs[4])
        .expect("tab 4")
        .0;
    let effect = apply_space_command(
        &mut space,
        SpaceCommand::MoveTab {
            tab: tabs[6],
            target: SurfaceDropTarget::Floating {
                surface: f1,
                target: DropTarget::Append {
                    leaf: f1_target_leaf,
                },
            },
        },
    )
    .expect("floating to floating append");
    assert_eq!(effect, SpaceApplyEffect::Updated);
    assert!(space.floating(f2).is_none(), "空源浮窗必须自动销毁");
    assert!(space
        .floating(f1)
        .expect("f1")
        .tree()
        .find_tab(tabs[6])
        .is_some());
    let _ = f1_root;
    assert_valid(&space);

    // 6) 主 → 浮整叶（MoveLeaf SplitOf）：主右叶整叶拆分到 f1。
    let right_leaf = space.main().find_tab(tabs[2]).expect("right leaf").0;
    let right_before = space
        .main()
        .leaf_tabs(right_leaf)
        .expect("right tabs")
        .to_vec();
    let effect = apply_space_command(
        &mut space,
        SpaceCommand::MoveLeaf {
            leaf: right_leaf,
            source: None,
            target: SurfaceDropTarget::Floating {
                surface: f1,
                target: DropTarget::SplitOf {
                    leaf: f1_target_leaf,
                    side: docking_interaction::Side::Top,
                },
            },
        },
    )
    .expect("main leaf to floating split");
    assert_eq!(effect, SpaceApplyEffect::Updated);
    assert!(space.main().find_tab(right_before[0]).is_none());
    assert!(space
        .floating(f1)
        .expect("f1")
        .tree()
        .find_tab(right_before[0])
        .is_some());
    assert_valid(&space);

    // 7) 浮 → 主整叶（MoveLeaf Append）：把 f1 中含 right_before 的叶子并入主面叶子。
    let (src_leaf, _) = space
        .floating(f1)
        .expect("f1")
        .tree()
        .find_tab(right_before[0])
        .expect("right tabs in f1");
    let src_tabs = space
        .floating(f1)
        .expect("f1")
        .tree()
        .leaf_tabs(src_leaf)
        .expect("src tabs")
        .to_vec();
    let main_left = space.main().find_tab(tabs[0]).expect("main has tab0").0;
    let main_left_before = space
        .main()
        .leaf_tabs(main_left)
        .expect("main tabs")
        .to_vec();
    let effect = apply_space_command(
        &mut space,
        SpaceCommand::MoveLeaf {
            leaf: src_leaf,
            source: Some(f1),
            target: SurfaceDropTarget::Main(DropTarget::Append { leaf: main_left }),
        },
    )
    .expect("floating leaf to main append");
    assert_eq!(effect, SpaceApplyEffect::Updated);
    let mut expected = main_left_before.clone();
    expected.extend(src_tabs.iter().copied());
    assert_eq!(
        space.main().leaf_tabs(main_left),
        Some(&expected[..]),
        "整叶并入保持源 tabs 顺序"
    );
    assert_valid(&space);

    // 8) 浮 → 浮整窗（DockBackWindow SplitOf）：为 f1 再放一个单 tab 浮窗 f3，整窗并入 f1。
    let f3 = space
        .tear_out_tab(
            tabs[7],
            WindowState::new(Vec2::new(500.0, 300.0), Vec2::new(240.0, 160.0)),
        )
        .expect("f3");
    assert!(space.floating(f3).is_some());
    let f1_any_leaf = space
        .floating(f1)
        .expect("f1")
        .tree()
        .find_tab(tabs[4])
        .expect("tab4 in f1")
        .0;
    let effect = apply_space_command(
        &mut space,
        SpaceCommand::DockBackWindow {
            surface: f3,
            target: SurfaceDropTarget::Floating {
                surface: f1,
                target: DropTarget::SplitOf {
                    leaf: f1_any_leaf,
                    side: docking_interaction::Side::Right,
                },
            },
        },
    );
    // f1 含主面搬来的整叶，可能是多叶树；SplitOf 需要目标叶子存在。
    match effect {
        Ok(SpaceApplyEffect::WindowDockedBack { surface, .. }) => {
            assert_eq!(surface, f3);
            assert!(space.floating(f3).is_none());
            assert!(space
                .floating(f1)
                .expect("f1")
                .tree()
                .find_tab(tabs[7])
                .is_some());
            assert_valid(&space);
        }
        Ok(other) => panic!("unexpected effect {other:?}"),
        Err(error) => panic!("dock floating window split failed atomically: {error:?}"),
    }

    // 9) 浮 → 主整窗（DockBackWindow Append）：f1 全部内容回停主面并销毁空壳。
    let f1_total = space.floating(f1).expect("f1").tree().tab_count();
    let main_total_before = space.main().tab_count();
    let main_any_leaf = space
        .main()
        .iter_leaves()
        .next()
        .map(|(id, _)| id)
        .expect("main has a leaf");
    let effect = apply_space_command(
        &mut space,
        SpaceCommand::DockBackWindow {
            surface: f1,
            target: SurfaceDropTarget::Main(DropTarget::Append {
                leaf: main_any_leaf,
            }),
        },
    )
    .expect("floating window back to main");
    assert!(matches!(
        effect,
        SpaceApplyEffect::WindowDockedBack { surface, .. } if surface == f1
    ));
    assert!(space.floating(f1).is_none());
    assert_eq!(space.main().tab_count(), main_total_before + f1_total);
    assert_eq!(space.floating_count(), 0);
    assert_valid(&space);
}

#[test]
fn floating_internal_tab_activate_close_and_split_resize() {
    let tabs: Vec<TabId> = (0..4).map(|_| TabId::mint()).collect();
    let (main, _l, _r) = two_leaves(vec![tabs[0], tabs[2], tabs[3]], vec![tabs[1]]);
    let mut space = DockSpace::new(main);
    let f = make_floating(&mut space, vec![tabs[2], tabs[3]], Vec2::new(120.0, 80.0));
    let leaf = only_leaf(space.floating(f).expect("f").tree());
    assert_eq!(
        space.floating(f).expect("f").tree().active_tab(leaf),
        Some(tabs[3])
    );
    // 激活
    let effect = apply_space_command(
        &mut space,
        SpaceCommand::ActivateInFloating {
            surface: f,
            leaf,
            tab: tabs[2],
        },
    )
    .expect("activate");
    assert_eq!(effect, SpaceApplyEffect::Updated);
    assert_eq!(
        space.floating(f).expect("f").tree().active_tab(leaf),
        Some(tabs[2])
    );
    assert_valid(&space);

    // 拆分成两叶并调整比例（含越界比例夹取）
    let effect = apply_space_command(
        &mut space,
        SpaceCommand::MoveTab {
            tab: tabs[3],
            target: SurfaceDropTarget::Floating {
                surface: f,
                target: DropTarget::SplitOf {
                    leaf,
                    side: docking_interaction::Side::Right,
                },
            },
        },
    )
    .expect("split inside floating");
    assert_eq!(effect, SpaceApplyEffect::Updated);
    let root = space.floating(f).expect("f").tree().root().expect("root");
    assert!(matches!(
        space.floating(f).expect("f").tree().node(root),
        Some(Node::Split {
            axis: Axis::Horizontal,
            ..
        })
    ));
    let effect = apply_space_command(
        &mut space,
        SpaceCommand::ResizeFloating {
            surface: f,
            split: root,
            index: 0,
            fraction: 0.3,
        },
    )
    .expect("resize floating");
    assert_eq!(effect, SpaceApplyEffect::Updated);
    match space.floating(f).expect("f").tree().node(root) {
        Some(Node::Split { fractions, .. }) => {
            assert!((fractions[0] - 0.3).abs() < 1e-5, "{fractions:?}");
        }
        other => panic!("expected split, got {other:?}"),
    }
    assert_valid(&space);

    // 关闭非最后一个 tab：浮窗保留。
    let effect = apply_space_command(
        &mut space,
        SpaceCommand::CloseFloatingTab {
            surface: f,
            tab: tabs[3],
        },
    )
    .expect("close one floating tab");
    assert_eq!(effect, SpaceApplyEffect::Updated);
    assert!(space.floating(f).is_some());
    assert_eq!(space.floating(f).expect("f").tree().tab_count(), 1);
    assert_valid(&space);

    // 关闭最后一个 tab：浮窗自动销毁。
    let effect = apply_space_command(
        &mut space,
        SpaceCommand::CloseFloatingTab {
            surface: f,
            tab: tabs[2],
        },
    )
    .expect("close last floating tab");
    assert_eq!(effect, SpaceApplyEffect::Updated);
    assert!(space.floating(f).is_none());
    assert_eq!(space.floating_count(), 0);
    assert_valid(&space);
}

#[test]
fn multi_leaf_floating_single_tab_drag_extracts_only_that_tab() {
    // 多叶浮窗：两个叶子各含 1 个 tab（整窗共 2 个 tab）。
    let (a, b, c, x, y) = (
        TabId::mint(),
        TabId::mint(),
        TabId::mint(),
        TabId::mint(),
        TabId::mint(),
    );
    let (main, main_left, _right) = two_leaves(vec![a, b, x, y], vec![c]);
    let mut space = DockSpace::new(main);
    // 先造一个含 x、y 的浮窗，再把 y 拆成第二片叶子。
    let f = make_floating(&mut space, vec![x, y], Vec2::new(100.0, 100.0));
    let x_leaf = space
        .floating(f)
        .expect("f")
        .tree()
        .find_tab(x)
        .expect("x")
        .0;
    apply_space_command(
        &mut space,
        SpaceCommand::MoveTab {
            tab: y,
            target: SurfaceDropTarget::Floating {
                surface: f,
                target: DropTarget::SplitOf {
                    leaf: x_leaf,
                    side: docking_interaction::Side::Right,
                },
            },
        },
    )
    .expect("split floating into two leaves");
    {
        let f_tree = space.floating(f).expect("f").tree();
        assert_eq!(f_tree.tab_count(), 2);
        let leaves: Vec<NodeId> = f_tree.iter_leaves().map(|(id, _)| id).collect();
        assert_eq!(leaves.len(), 2, "浮窗应为多叶（每叶单 Tab）");
    }
    assert_valid(&space);

    // 拖出 y 到主面并入 main_left：只应摘出 y，x 必须留在浮窗里。
    let effect = apply_space_command(
        &mut space,
        SpaceCommand::MoveTab {
            tab: y,
            target: SurfaceDropTarget::Main(DropTarget::Append { leaf: main_left }),
        },
    )
    .expect("drag one tab out of multi-leaf floating");
    assert_eq!(effect, SpaceApplyEffect::Updated);
    assert!(
        space.floating(f).is_some(),
        "多叶浮窗只摘出 1 个 tab 后必须保留（x 仍在其中）"
    );
    assert_eq!(
        space.floating(f).expect("f").tree().tab_count(),
        1,
        "浮窗应只剩 x 一个 tab"
    );
    assert!(space.floating(f).expect("f").tree().find_tab(x).is_some());
    assert!(space.main().find_tab(y).is_some(), "y 应进入主面目标叶子");
    assert!(
        space.main().find_tab(x).is_none(),
        "x 不得被整窗一起回停进主面"
    );
    assert_valid(&space);
}

#[test]
fn failed_floating_tab_to_main_composite_path_rolls_back_space() {
    // 主树有 2 叶 -> root 是 Split 节点；用它作为非法目标叶子触发
    // apply.rs:882 组合兜底在第一次 move_tab_to_surface_root_split 之后失败。
    let (b, c, m1, m2) = (TabId::mint(), TabId::mint(), TabId::mint(), TabId::mint());
    let (main, _left, _right) = two_leaves(vec![b, c, m1], vec![m2]);
    let root_split = main.root().expect("root");
    assert!(matches!(main.node(root_split), Some(Node::Split { .. })));
    let mut space = DockSpace::new(main);
    let f = make_floating(&mut space, vec![b, c], Vec2::new(80.0, 80.0));
    let before_counts = snapshot_counts(&space);
    let before_main_tabs: Vec<TabId> = space
        .main()
        .iter_leaves()
        .flat_map(|(_, node)| match node {
            Node::Leaf { tabs, .. } => tabs.clone(),
            Node::Split { .. } => Vec::new(),
        })
        .collect();
    let before_floating_tabs = space.floating(f).expect("f").tree().tab_count();

    let err = apply_space_command(
        &mut space,
        SpaceCommand::MoveTab {
            tab: b,
            target: SurfaceDropTarget::Main(DropTarget::Append { leaf: root_split }),
        },
    )
    .expect_err("target Split node must fail");
    assert!(
        matches!(
            err,
            SpaceApplyError::Surface(docking_core::SurfaceError::Tree(
                docking_core::TreeError::NotALeaf { .. }
            )) | SpaceApplyError::Command(docking_interaction::ApplyError::Tree(
                docking_core::TreeError::NotALeaf { .. }
            ))
        ),
        "unexpected error variant: {err:?}"
    );
    assert_eq!(
        snapshot_counts(&space),
        before_counts,
        "失败后主树 / 浮窗 revision 与计数必须完全不变"
    );
    let after_main_tabs: Vec<TabId> = space
        .main()
        .iter_leaves()
        .flat_map(|(_, node)| match node {
            Node::Leaf { tabs, .. } => tabs.clone(),
            Node::Split { .. } => Vec::new(),
        })
        .collect();
    assert_eq!(
        after_main_tabs, before_main_tabs,
        "主树 tabs 不得被部分修改"
    );
    assert_eq!(
        space
            .floating(f)
            .expect("f still exists")
            .tree()
            .tab_count(),
        before_floating_tabs,
        "浮窗 tabs 不得被部分摘出"
    );
    assert!(space.floating(f).expect("f").tree().find_tab(b).is_some());
    assert_valid(&space);

    // 同一非法目标走 SplitOf 路径（apply.rs:894）也必须整体回滚。
    let err = apply_space_command(
        &mut space,
        SpaceCommand::MoveTab {
            tab: b,
            target: SurfaceDropTarget::Main(DropTarget::SplitOf {
                leaf: root_split,
                side: docking_interaction::Side::Top,
            }),
        },
    )
    .expect_err("split beside Split node must fail");
    let _ = err;
    assert_eq!(
        snapshot_counts(&space),
        before_counts,
        "SplitOf 失败后空间状态必须与调用前一致"
    );
    assert_valid(&space);
}

#[test]
fn failed_floating_leaf_float_and_invalid_targets_are_atomic() {
    let (b, c, m1, m2) = (TabId::mint(), TabId::mint(), TabId::mint(), TabId::mint());
    let (main, _left, _right) = two_leaves(vec![b, c, m1], vec![m2]);
    let root_split = main.root().expect("root");
    let mut space = DockSpace::new(main);
    let f = make_floating(&mut space, vec![b, c], Vec2::new(60.0, 60.0));
    let main_leaf_id = space
        .main()
        .iter_leaves()
        .next()
        .map(|(id, _)| id)
        .expect("main leaf");
    let before = snapshot_counts(&space);

    // MoveLeaf（浮窗整叶浮出）源叶子在浮窗树里不存在：必须在任何变更前拒绝。
    let err = apply_space_command(
        &mut space,
        SpaceCommand::MoveLeaf {
            leaf: main_leaf_id,
            source: Some(f),
            target: SurfaceDropTarget::Float {
                at: Vec2::new(500.0, 400.0),
            },
        },
    )
    .expect_err("main leaf id is not a leaf of floating tree");
    assert!(
        matches!(
            err,
            SpaceApplyError::Surface(docking_core::SurfaceError::Tree(
                docking_core::TreeError::NotALeaf { .. }
            )) | SpaceApplyError::Surface(docking_core::SurfaceError::Tree(
                docking_core::TreeError::NodeNotFound { .. }
            ))
        ),
        "unexpected error variant: {err:?}"
    );
    assert_eq!(snapshot_counts(&space), before);
    assert_valid(&space);

    // MoveLeaf 浮→主非法目标叶子：core 原语原子失败。
    let f_leaf = only_leaf(space.floating(f).expect("f").tree());
    let err = apply_space_command(
        &mut space,
        SpaceCommand::MoveLeaf {
            leaf: f_leaf,
            source: Some(f),
            target: SurfaceDropTarget::Main(DropTarget::Append { leaf: root_split }),
        },
    )
    .expect_err("target split node must fail");
    let _ = err;
    assert_eq!(snapshot_counts(&space), before);
    assert_valid(&space);

    // 策略限制（浮窗含 StayInLeaf）在组合路径之前被拦截且不改空间。
    space
        .set_leaf_policy(
            Some(f),
            f_leaf,
            LeafPolicy::new(LeafDropPolicy::AllowAll, LeafDragPolicy::StayInLeaf),
        )
        .expect("set policy");
    let before_stay = snapshot_counts(&space);
    let main_m1_leaf = space.main().find_tab(m1).expect("m1").0;
    let err = apply_space_command(
        &mut space,
        SpaceCommand::MoveLeaf {
            leaf: f_leaf,
            source: Some(f),
            target: SurfaceDropTarget::Main(DropTarget::Append { leaf: main_m1_leaf }),
        },
    )
    .expect_err("StayInLeaf float/relocate restricted");
    assert_eq!(err, SpaceApplyError::Restricted);
    assert_eq!(snapshot_counts(&space), before_stay);
    assert_valid(&space);

    // 浮出整叶成功路径：多 tab 保持顺序、active 与 LeafPolicy；源浮窗销毁。
    let mut space2 = {
        let (main, _l, _r) = two_leaves(vec![b, c, m1], vec![m2]);
        DockSpace::new(main)
    };
    let f2 = make_floating(&mut space2, vec![b, c], Vec2::new(50.0, 50.0));
    let f2_leaf = only_leaf(space2.floating(f2).expect("f2").tree());
    // 激活第二 tab 以验证 active 保持。
    apply_space_command(
        &mut space2,
        SpaceCommand::ActivateInFloating {
            surface: f2,
            leaf: f2_leaf,
            tab: b,
        },
    )
    .expect("activate b");
    let policy = LeafPolicy::new(LeafDropPolicy::SplitOnly, LeafDragPolicy::Free);
    space2
        .set_leaf_policy(Some(f2), f2_leaf, policy)
        .expect("set policy");
    let effect = apply_space_command(
        &mut space2,
        SpaceCommand::MoveLeaf {
            leaf: f2_leaf,
            source: Some(f2),
            target: SurfaceDropTarget::Float {
                at: Vec2::new(400.0, 300.0),
            },
        },
    )
    .expect("float floating leaf");
    match effect {
        SpaceApplyEffect::FloatingCreated { surface, tabs } => {
            assert_eq!(tabs, vec![b, c]);
            assert!(space2.floating(surface).is_some());
            assert!(space2.floating(f2).is_none(), "源浮窗外壳应已销毁");
        }
        other => panic!("expected FloatingCreated, got {other:?}"),
    }
    // 新浮窗存在且旧浮窗（若不同 id）已销毁；检查总浮窗数为 1 且保留 tabs/active/policy。
    assert_eq!(space2.floating_count(), 1);
    let new_id = space2
        .floating_ids_by_z_order()
        .into_iter()
        .next()
        .expect("new floating");
    let new_tree = space2.floating(new_id).expect("new floating").tree();
    let new_leaf = only_leaf(new_tree);
    assert_eq!(new_tree.leaf_tabs(new_leaf), Some(&[b, c][..]));
    assert_eq!(new_tree.active_tab(new_leaf), Some(b));
    assert_eq!(new_tree.leaf_policy(new_leaf), Some(policy));
    assert_valid(&space2);
}

#[test]
fn space_main_move_leaf_window_should_be_rejected_atomically() {
    let (a, b) = (TabId::mint(), TabId::mint());
    let (main, left, _right) = two_leaves(vec![a], vec![b]);
    let mut space = DockSpace::new(main);
    let before = snapshot_counts(&space);
    let result = apply_space_command(
        &mut space,
        SpaceCommand::Main(Command::MoveLeaf {
            leaf: left,
            target: DropTarget::Window {
                at: Vec2::new(500.0, 400.0),
            },
        }),
    );
    assert_eq!(
        result,
        Err(SpaceApplyError::UnsupportedMainCommand {
            command: Command::MoveLeaf {
                leaf: left,
                target: DropTarget::Window {
                    at: Vec2::new(500.0, 400.0),
                },
            },
        }),
        "SpaceCommand::Main 不得静默摘下整叶而不创建浮窗"
    );
    assert_eq!(snapshot_counts(&space), before);
    assert_valid(&space);
}
