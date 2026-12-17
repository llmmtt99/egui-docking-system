//! Stage 4 独立 QA：`LeafPolicy` 全部组合拦截与防绕过（单树 + 跨 surface）、
//! 整叶继承 / 单 Tab 默认策略、浮窗含受限叶禁合并但可移动、罗盘未命中受
//! `NoFloat / StayInLeaf` 拦截，以及旧 v1 无 `policy` 快照兼容。

use std::collections::HashMap;

use docking_core::{
    from_dock_snapshot, migrate, project, to_dock_snapshot, Axis, DockSpace, LeafDragPolicy,
    LeafDropPolicy, LeafPolicy, Node, NodeId, Snapshot, Style, TabId, Tree, Vec2, WindowState,
};
use docking_interaction::{
    apply_command, apply_space_command, ApplyError, Command, Config, DragState, DropTarget, Event,
    HitConfig, Interaction, PointerHit, Scene, SpaceApplyEffect, SpaceApplyError, SpaceCommand,
    SpaceScene, SurfaceDropTarget,
};

const WIDTH: f32 = 800.0;
const HEIGHT: f32 = 600.0;

fn viewport() -> docking_core::Rect {
    docking_core::Rect::from_min_max(Vec2::ZERO, Vec2::new(WIDTH, HEIGHT))
}

fn style() -> Style {
    Style {
        separator: 6.0,
        min_leaf: Vec2::new(80.0, 60.0),
        tab_bar_height: 26.0,
    }
}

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

fn only_leaf(tree: &Tree) -> NodeId {
    let mut leaves = tree.iter_leaves();
    let (leaf, _) = leaves.next().expect("leaf");
    assert!(leaves.next().is_none());
    leaf
}

const DROPS: [LeafDropPolicy; 3] = [
    LeafDropPolicy::AllowAll,
    LeafDropPolicy::SplitOnly,
    LeafDropPolicy::DenyAll,
];
const DRAGS: [LeafDragPolicy; 4] = [
    LeafDragPolicy::Free,
    LeafDragPolicy::NoFloat,
    LeafDragPolicy::StayInLeaf,
    LeafDragPolicy::Locked,
];

#[test]
fn leaf_policy_matrix_single_tree_intercepts_every_combination_atomically() {
    type TargetBuilder = fn(NodeId) -> DropTarget;
    type ExpectedAllowed = fn(LeafDragPolicy, LeafDropPolicy) -> bool;
    type TargetSpec = (&'static str, TargetBuilder, ExpectedAllowed);

    let targets: [TargetSpec; 4] = [
        (
            "Append",
            |leaf| DropTarget::Append { leaf },
            |drag, drop_policy| drag.allows_relocate() && drop_policy.allows_append(),
        ),
        (
            "SplitOf",
            |leaf| DropTarget::SplitOf {
                leaf,
                side: docking_interaction::Side::Top,
            },
            |drag, drop_policy| drag.allows_relocate() && drop_policy.allows_split(),
        ),
        (
            "RootSplit",
            |_| DropTarget::RootSplit {
                side: docking_interaction::Side::Top,
            },
            |drag, _| drag.allows_relocate(),
        ),
        (
            "Window",
            |_| DropTarget::Window {
                at: Vec2::new(10.0, 20.0),
            },
            |drag, _| drag.allows_float(),
        ),
    ];

    for source_drag in DRAGS {
        for target_drop in DROPS {
            for (name, make_target, allowed) in targets {
                let (a, b) = (TabId::mint(), TabId::mint());
                let (mut tree, left, right) = two_leaves(vec![a], vec![b]);
                tree.set_leaf_policy(left, LeafPolicy::new(LeafDropPolicy::AllowAll, source_drag))
                    .expect("source policy");
                tree.set_leaf_policy(right, LeafPolicy::new(target_drop, LeafDragPolicy::Free))
                    .expect("target policy");
                let before = (
                    tree.revision(),
                    tree.node_count(),
                    tree.tab_count(),
                    tree.leaf_tabs(left).map(|t| t.to_vec()),
                    tree.leaf_tabs(right).map(|t| t.to_vec()),
                );
                let should_allow = allowed(source_drag, target_drop);

                // 单个 tab 移动
                let mut tab_tree = tree.clone();
                let target = make_target(right);
                let result = apply_command(&mut tab_tree, Command::Move { tab: a, target });
                if should_allow {
                    assert!(
                        result.is_ok(),
                        "tab {name}: drag={source_drag:?} target={target_drop:?} 应允许，实际 {result:?}"
                    );
                    assert!(tab_tree.validate().is_ok());
                } else {
                    assert_eq!(
                        result,
                        Err(ApplyError::Restricted),
                        "tab {name}: drag={source_drag:?} target={target_drop:?}"
                    );
                    assert_eq!(
                        (
                            tab_tree.revision(),
                            tab_tree.node_count(),
                            tab_tree.tab_count(),
                            tab_tree.leaf_tabs(left).map(|t| t.to_vec()),
                            tab_tree.leaf_tabs(right).map(|t| t.to_vec()),
                        ),
                        before,
                        "tab {name}: 失败后树必须完全不变"
                    );
                }

                // 整叶移动
                let mut leaf_tree = tree.clone();
                let target = make_target(right);
                let result =
                    apply_command(&mut leaf_tree, Command::MoveLeaf { leaf: left, target });
                if should_allow {
                    assert!(
                        result.is_ok(),
                        "leaf {name}: drag={source_drag:?} target={target_drop:?} 应允许，实际 {result:?}"
                    );
                    assert!(leaf_tree.validate().is_ok());
                } else {
                    assert_eq!(
                        result,
                        Err(ApplyError::Restricted),
                        "leaf {name}: drag={source_drag:?} target={target_drop:?}"
                    );
                    assert_eq!(
                        (
                            leaf_tree.revision(),
                            leaf_tree.node_count(),
                            leaf_tree.tab_count(),
                            leaf_tree.leaf_tabs(left).map(|t| t.to_vec()),
                            leaf_tree.leaf_tabs(right).map(|t| t.to_vec()),
                        ),
                        before,
                        "leaf {name}: 失败后树必须完全不变"
                    );
                }
            }
        }
    }
}

#[test]
fn leaf_policy_matrix_cross_surface_intercepts_tab_and_leaf_bypasses() {
    for source_drag in DRAGS {
        for target_drop in DROPS {
            let cases: [(&str, bool); 4] = [
                (
                    "Append",
                    source_drag.allows_relocate() && target_drop.allows_append(),
                ),
                (
                    "SplitOf",
                    source_drag.allows_relocate() && target_drop.allows_split(),
                ),
                ("RootSplit", source_drag.allows_relocate()),
                ("Float", source_drag.allows_float()),
            ];
            for (case_name, should_allow) in cases {
                // tab 跨 surface
                let (a, b) = (TabId::mint(), TabId::mint());
                let (main, left, right) = two_leaves(vec![a], vec![b]);
                let mut space = DockSpace::new(main);
                let f = space
                    .tear_out_tab(
                        b,
                        WindowState::new(Vec2::new(50.0, 50.0), Vec2::new(300.0, 200.0)),
                    )
                    .expect("floating");
                let _ = right;
                space
                    .set_leaf_policy(
                        None,
                        left,
                        LeafPolicy::new(LeafDropPolicy::AllowAll, source_drag),
                    )
                    .expect("main source policy");
                let f_leaf = only_leaf(space.floating(f).expect("f").tree());
                space
                    .set_leaf_policy(
                        Some(f),
                        f_leaf,
                        LeafPolicy::new(target_drop, LeafDragPolicy::Free),
                    )
                    .expect("floating target policy");
                let target = match case_name {
                    "Append" => SurfaceDropTarget::Floating {
                        surface: f,
                        target: DropTarget::Append { leaf: f_leaf },
                    },
                    "SplitOf" => SurfaceDropTarget::Floating {
                        surface: f,
                        target: DropTarget::SplitOf {
                            leaf: f_leaf,
                            side: docking_interaction::Side::Top,
                        },
                    },
                    "RootSplit" => SurfaceDropTarget::Floating {
                        surface: f,
                        target: DropTarget::RootSplit {
                            side: docking_interaction::Side::Right,
                        },
                    },
                    "Float" => SurfaceDropTarget::Float {
                        at: Vec2::new(400.0, 300.0),
                    },
                    other => panic!("unexpected case {other}"),
                };
                let before = (
                    space.main().revision(),
                    space.main().tab_count(),
                    space.floating_count(),
                    space.floating(f).expect("f").tree().revision(),
                    space.floating(f).expect("f").tree().tab_count(),
                );
                let result =
                    apply_space_command(&mut space, SpaceCommand::MoveTab { tab: a, target });
                if should_allow {
                    assert!(
                        result.is_ok(),
                        "space tab {case_name}: drag={source_drag:?} target={target_drop:?} 应允许，实际 {result:?}"
                    );
                    assert!(space.validate_all().is_ok());
                } else {
                    assert_eq!(
                        result,
                        Err(SpaceApplyError::Restricted),
                        "space tab {case_name}: drag={source_drag:?} target={target_drop:?}"
                    );
                    assert_eq!(
                        (
                            space.main().revision(),
                            space.main().tab_count(),
                            space.floating_count(),
                            space.floating(f).expect("f").tree().revision(),
                            space.floating(f).expect("f").tree().tab_count(),
                        ),
                        before,
                        "space tab {case_name}: 失败后空间必须完全不变"
                    );
                    assert!(space.main().find_tab(a).is_some());
                }

                // 整叶跨 surface
                let (a, b) = (TabId::mint(), TabId::mint());
                let (main, left, _right) = two_leaves(vec![a], vec![b]);
                let mut space = DockSpace::new(main);
                let f = space
                    .tear_out_tab(
                        b,
                        WindowState::new(Vec2::new(70.0, 70.0), Vec2::new(300.0, 200.0)),
                    )
                    .expect("floating");
                space
                    .set_leaf_policy(
                        None,
                        left,
                        LeafPolicy::new(LeafDropPolicy::AllowAll, source_drag),
                    )
                    .expect("main source policy");
                let f_leaf = only_leaf(space.floating(f).expect("f").tree());
                space
                    .set_leaf_policy(
                        Some(f),
                        f_leaf,
                        LeafPolicy::new(target_drop, LeafDragPolicy::Free),
                    )
                    .expect("floating target policy");
                let before = (
                    space.main().revision(),
                    space.main().tab_count(),
                    space.floating_count(),
                    space.floating(f).expect("f").tree().revision(),
                    space.floating(f).expect("f").tree().tab_count(),
                );
                let result = apply_space_command(
                    &mut space,
                    SpaceCommand::MoveLeaf {
                        leaf: left,
                        source: None,
                        target,
                    },
                );
                if should_allow {
                    assert!(
                        result.is_ok(),
                        "space leaf {case_name}: drag={source_drag:?} target={target_drop:?} 应允许，实际 {result:?}"
                    );
                    assert!(space.validate_all().is_ok());
                } else {
                    assert_eq!(
                        result,
                        Err(SpaceApplyError::Restricted),
                        "space leaf {case_name}: drag={source_drag:?} target={target_drop:?}"
                    );
                    assert_eq!(
                        (
                            space.main().revision(),
                            space.main().tab_count(),
                            space.floating_count(),
                            space.floating(f).expect("f").tree().revision(),
                            space.floating(f).expect("f").tree().tab_count(),
                        ),
                        before,
                        "space leaf {case_name}: 失败后空间必须完全不变"
                    );
                    assert!(space.main().find_tab(a).is_some());
                }
            }
        }
    }
}

#[test]
fn leaf_policy_inheritance_rules_for_tree_and_surface_primitives() {
    let (a, b, c) = (TabId::mint(), TabId::mint(), TabId::mint());
    let source_policy = LeafPolicy::new(LeafDropPolicy::SplitOnly, LeafDragPolicy::Free);
    let target_policy = LeafPolicy::new(LeafDropPolicy::AllowAll, LeafDragPolicy::NoFloat);

    // 1) Tree::move_leaf_to_split：新叶继承源策略 + active；目标叶保留策略。
    let (mut tree, left, right) = two_leaves(vec![a, b], vec![c]);
    tree.activate(b).expect("activate");
    tree.set_leaf_policy(left, source_policy).expect("source");
    tree.set_leaf_policy(right, target_policy).expect("target");
    let new_leaf = tree
        .move_leaf_to_split(left, right, Axis::Vertical, true)
        .expect("split");
    assert_eq!(tree.leaf_tabs(new_leaf), Some(&[a, b][..]));
    assert_eq!(tree.active_tab(new_leaf), Some(b));
    assert_eq!(tree.leaf_policy(new_leaf), Some(source_policy));
    let c_leaf = tree.find_tab(c).expect("c").0;
    assert_eq!(tree.leaf_policy(c_leaf), Some(target_policy));
    assert!(tree.validate().is_ok());

    // 2) Tree::move_leaf_to_root_split：新叶继承源策略 + active。
    let (mut tree, left, right) = two_leaves(vec![a, b], vec![c]);
    tree.activate(b).expect("activate");
    tree.set_leaf_policy(left, source_policy).expect("source");
    tree.set_leaf_policy(right, target_policy).expect("target");
    let new_leaf = tree
        .move_leaf_to_root_split(left, Axis::Horizontal, false)
        .expect("root split");
    assert_eq!(tree.leaf_tabs(new_leaf), Some(&[a, b][..]));
    assert_eq!(tree.active_tab(new_leaf), Some(b));
    assert_eq!(tree.leaf_policy(new_leaf), Some(source_policy));
    assert_eq!(
        tree.leaf_policy(tree.find_tab(c).expect("c").0),
        Some(target_policy)
    );
    assert!(tree.validate().is_ok());

    // 3) 整叶 Append 并入已有目标叶：保留目标叶策略。
    let (mut tree, left, right) = two_leaves(vec![a, b], vec![c]);
    tree.activate(b).expect("activate");
    tree.set_leaf_policy(left, source_policy).expect("source");
    tree.set_leaf_policy(right, target_policy).expect("target");
    tree.move_leaf_to_leaf(left, right).expect("append leaf");
    assert_eq!(tree.leaf_tabs(right), Some(&[c, a, b][..]));
    assert_eq!(tree.active_tab(right), Some(b));
    assert_eq!(tree.leaf_policy(right), Some(target_policy));
    assert!(tree.validate().is_ok());

    // 4) 单 Tab 拆出成新叶：源叶保留自身策略，新叶默认策略。
    let (mut tree, left, right) = two_leaves(vec![a, b], vec![c]);
    tree.set_leaf_policy(left, source_policy).expect("source");
    tree.set_leaf_policy(right, target_policy).expect("target");
    let new_leaf = tree
        .move_tab_to_split(a, right, Axis::Vertical, false)
        .expect("tab split");
    assert_eq!(tree.leaf_policy(new_leaf), Some(LeafPolicy::default()));
    assert_eq!(tree.leaf_policy(left), Some(source_policy));
    // `move_tab_to_split` 会把目标叶子 id 原地变成 Split，原内容迁移到新分配的叶子。
    let target_content_leaf = tree.find_tab(c).expect("c").0;
    assert_eq!(tree.leaf_policy(target_content_leaf), Some(target_policy));
    assert!(tree.validate().is_ok());

    // 5) 整叶 tear_out_leaf（主）：浮窗新叶继承源策略 + active。
    let (mut tree, left, _right) = two_leaves(vec![a, b], vec![c]);
    tree.activate(b).expect("activate");
    tree.set_leaf_policy(left, source_policy).expect("source");
    let mut space = DockSpace::new(tree);
    let surface = space
        .tear_out_leaf(
            left,
            WindowState::new(Vec2::new(10.0, 10.0), Vec2::new(300.0, 200.0)),
        )
        .expect("tear out leaf");
    let fl_root = only_leaf(space.floating(surface).expect("f").tree());
    let f_tree = space.floating(surface).expect("f").tree();
    assert_eq!(f_tree.leaf_tabs(fl_root), Some(&[a, b][..]));
    assert_eq!(f_tree.active_tab(fl_root), Some(b));
    assert_eq!(f_tree.leaf_policy(fl_root), Some(source_policy));
    assert!(space.validate_all().is_ok());

    // 6) 单 Tab tear_out_tab（主）：新浮窗叶默认策略；源叶保留自身策略。
    let (a2, b2) = (TabId::mint(), TabId::mint());
    let (mut tree, left, _right) = two_leaves(vec![a2, b2], vec![c]);
    tree.set_leaf_policy(left, source_policy).expect("source");
    let mut space = DockSpace::new(tree);
    let surface = space
        .tear_out_tab(
            a2,
            WindowState::new(Vec2::new(20.0, 20.0), Vec2::new(260.0, 180.0)),
        )
        .expect("tear out tab");
    let fl_root = only_leaf(space.floating(surface).expect("f").tree());
    assert_eq!(
        space
            .floating(surface)
            .expect("f")
            .tree()
            .leaf_policy(fl_root),
        Some(LeafPolicy::default())
    );
    let src_leaf = space.main().find_tab(b2).expect("b2").0;
    assert_eq!(space.main().leaf_policy(src_leaf), Some(source_policy));
    assert!(space.validate_all().is_ok());

    // 7) Cross-surface MoveLeaf SplitOf：新叶继承源策略。
    let (a3, b3, c3) = (TabId::mint(), TabId::mint(), TabId::mint());
    let (main, main_left, _right) = two_leaves(vec![a3, b3], vec![c3]);
    let mut space = DockSpace::new(main);
    space
        .set_leaf_policy(None, main_left, target_policy)
        .expect("main target");
    let f = space
        .tear_out_tab(
            c3,
            WindowState::new(Vec2::new(80.0, 80.0), Vec2::new(300.0, 200.0)),
        )
        .expect("f");
    let f_leaf = only_leaf(space.floating(f).expect("f").tree());
    space
        .set_leaf_policy(Some(f), f_leaf, source_policy)
        .expect("floating source");
    let new_main_leaf = space
        .move_leaf_to_surface_split(Some(f), f_leaf, None, main_left, Axis::Vertical, false)
        .expect("move leaf split");
    assert_eq!(space.main().leaf_policy(new_main_leaf), Some(source_policy));
    // 目标叶子 id 在 split 后变成 Split，原内容与新策略迁移到新分配的孩子。
    let main_target_content = space.main().find_tab(a3).expect("a3").0;
    assert_eq!(
        space.main().leaf_policy(main_target_content),
        Some(target_policy)
    );
    assert!(space.floating(f).is_none(), "空源浮窗外壳自动清理");
    assert!(space.validate_all().is_ok());
}

fn snapshot_counts(space: &DockSpace) -> (u64, usize, usize, u64) {
    let float_rev: u64 = space
        .floating_ids_by_z_order()
        .into_iter()
        .filter_map(|id| space.floating(id))
        .map(|f| f.tree().revision())
        .sum();
    (
        space.main().revision(),
        space.main().tab_count(),
        space.floating_count(),
        float_rev,
    )
}

#[test]
fn floating_with_restricted_leaf_cannot_merge_but_can_move() {
    let (a, b, c, m) = (TabId::mint(), TabId::mint(), TabId::mint(), TabId::mint());
    let (main, _main_left, _right) = two_leaves(vec![a, b, m], vec![c]);
    let mut space = DockSpace::new(main);
    // 造一个多叶浮窗：a 在 f，b 追加到 f，c 拆成 f 的第二片叶子。
    let f = space
        .tear_out_tab(
            a,
            WindowState::new(Vec2::new(700.0, 500.0), Vec2::new(300.0, 200.0)),
        )
        .expect("f");
    let f_leaf_a = only_leaf(space.floating(f).expect("f").tree());
    apply_space_command(
        &mut space,
        SpaceCommand::MoveTab {
            tab: b,
            target: SurfaceDropTarget::Floating {
                surface: f,
                target: DropTarget::Append { leaf: f_leaf_a },
            },
        },
    )
    .expect("b to floating");
    apply_space_command(
        &mut space,
        SpaceCommand::MoveTab {
            tab: c,
            target: SurfaceDropTarget::Floating {
                surface: f,
                target: DropTarget::SplitOf {
                    leaf: f_leaf_a,
                    side: docking_interaction::Side::Right,
                },
            },
        },
    )
    .expect("c split floating");
    let f_tree = space.floating(f).expect("f").tree();
    let f_leaves: Vec<NodeId> = f_tree.iter_leaves().map(|(id, _)| id).collect();
    assert_eq!(f_leaves.len(), 2);
    let restricted_leaf = space
        .floating(f)
        .expect("f")
        .tree()
        .find_tab(a)
        .expect("a")
        .0;
    let _free_leaf = space
        .floating(f)
        .expect("f")
        .tree()
        .find_tab(c)
        .expect("c")
        .0;
    space
        .set_leaf_policy(
            Some(f),
            restricted_leaf,
            LeafPolicy::new(LeafDropPolicy::AllowAll, LeafDragPolicy::StayInLeaf),
        )
        .expect("set StayInLeaf");
    assert_valid(&space);

    // 1) 整窗合并到主面：源浮窗含 StayInLeaf -> Restricted 且完全不变。
    let main_leaf = space.main().iter_leaves().next().expect("main leaf").0;
    let before = snapshot_counts(&space);
    let err = apply_space_command(
        &mut space,
        SpaceCommand::DockBackWindow {
            surface: f,
            target: SurfaceDropTarget::Main(DropTarget::Append { leaf: main_leaf }),
        },
    )
    .expect_err("restricted floating window cannot dock back");
    assert_eq!(err, SpaceApplyError::Restricted);
    assert_eq!(snapshot_counts(&space), before);
    assert_valid(&space);

    // 2) 受限叶中的 tab 不能拖出（即使目标是主面）。
    let err = apply_space_command(
        &mut space,
        SpaceCommand::MoveTab {
            tab: a,
            target: SurfaceDropTarget::Main(DropTarget::Append { leaf: main_leaf }),
        },
    )
    .expect_err("StayInLeaf tab cannot move out");
    assert_eq!(err, SpaceApplyError::Restricted);
    assert_eq!(snapshot_counts(&space), before);
    assert_valid(&space);

    // 3) 置为 Locked：同样禁止移动；Free 叶仍可拖出/移动。
    space
        .set_leaf_policy(
            Some(f),
            restricted_leaf,
            LeafPolicy::new(LeafDropPolicy::AllowAll, LeafDragPolicy::Locked),
        )
        .expect("set Locked");
    let before_locked = snapshot_counts(&space);
    let err = apply_space_command(
        &mut space,
        SpaceCommand::MoveLeaf {
            leaf: restricted_leaf,
            source: Some(f),
            target: SurfaceDropTarget::Main(DropTarget::Append { leaf: main_leaf }),
        },
    )
    .expect_err("Locked leaf cannot move out");
    assert_eq!(err, SpaceApplyError::Restricted);
    assert_eq!(snapshot_counts(&space), before_locked);

    // 4) 浮窗仍可移动位置（SetWindowGeometry）。
    let new_pos = Vec2::new(930.0, 640.0);
    let effect = apply_space_command(
        &mut space,
        SpaceCommand::SetWindowGeometry {
            surface: f,
            pos: new_pos,
            size: Vec2::new(300.0, 200.0),
        },
    )
    .expect("restricted window can still move");
    assert_eq!(effect, SpaceApplyEffect::Updated);
    assert_eq!(space.floating(f).expect("f").window().pos, new_pos);
    assert_valid(&space);

    // 5) 交互层标题栏拖动：浮窗含 Locked 叶时 window_dockable=false，拖到主叶罗盘中心也
    //    只能移动位置，松手不产生 DockBackWindow。
    let main_layout = project(space.main(), viewport(), &style());
    let main_leaf_now = space.main().iter_leaves().next().expect("main leaf").0;
    let frame =
        docking_interaction::compass::leaf_frame(&main_layout, main_leaf_now).expect("frame");
    let geom = docking_interaction::compass::compass_geometry(
        frame,
        docking_interaction::compass::CompassMetrics::default(),
    );
    let center = Vec2::new(
        (geom.center.min.x + geom.center.max.x) * 0.5,
        (geom.center.min.y + geom.center.max.y) * 0.5,
    );
    let mut interaction = Interaction::new(Config::default());
    assert!(interaction.begin_window_drag(f, Vec2::new(20.0, 10.0)));
    let scene = SpaceScene::new(&space, &main_layout, space.main(), &[]);
    let cmds = interaction.step_space(Event::PointerMove { at: center }, &scene);
    assert!(
        cmds.iter().all(|cmd| matches!(
            cmd,
            SpaceCommand::SetWindowGeometry { surface, .. } if *surface == f
        )),
        "受限浮窗拖动只能产生 SetWindowGeometry，不能停靠: {cmds:?}"
    );
    assert!(matches!(space.floating(f).expect("f").window().pos, _));
    let cmds = interaction.step_space(Event::PointerUp { at: center }, &scene);
    assert!(
        !cmds
            .iter()
            .any(|cmd| matches!(cmd, SpaceCommand::DockBackWindow { .. })),
        "含 Locked 叶的浮窗不得整窗合并: {cmds:?}"
    );
    assert_eq!(interaction.state(), &DragState::Idle);
    // 移动命令可正常应用且浮窗仍在。
    let move_cmd = SpaceCommand::SetWindowGeometry {
        surface: f,
        pos: center,
        size: Vec2::new(300.0, 200.0),
    };
    apply_space_command(&mut space, move_cmd).expect("move still allowed");
    assert!(space.floating(f).is_some());
    assert_eq!(space.floating(f).expect("f").tree().tab_count(), 3);
    assert!(space.floating(f).expect("f").tree().find_tab(c).is_some());
    assert_valid(&space);
}

fn assert_valid(space: &DockSpace) {
    assert!(space.validate_all().is_ok(), "{:?}", space.validate_all());
}

#[test]
fn compass_miss_blocked_by_no_float_and_stay_in_leaf_in_drag_state_machine() {
    for drag in [LeafDragPolicy::NoFloat, LeafDragPolicy::StayInLeaf] {
        let (a, b) = (TabId::mint(), TabId::mint());
        let (mut tree, left, right) = two_leaves(vec![a], vec![b]);
        tree.set_leaf_policy(left, LeafPolicy::new(LeafDropPolicy::AllowAll, drag))
            .expect("source policy");
        let layout = project(&tree, viewport(), &style());
        let scene = Scene::new(&layout, &tree);
        let mut interaction = Interaction::new(Config::default());
        let before = (tree.revision(), tree.node_count(), tree.tab_count());
        let _ = interaction.step(
            Event::PointerDown {
                at: Vec2::new(20.0, 12.0),
                hit: PointerHit::Tab { leaf: left, tab: a },
            },
            &scene,
        );
        let right_frame = docking_interaction::compass::leaf_frame(&layout, right).expect("frame");
        let miss = Vec2::new(right_frame.min.x + 4.0, right_frame.max.y - 4.0);
        let _ = interaction.step(Event::PointerMove { at: miss }, &scene);
        match interaction.state() {
            DragState::DraggingTab {
                target,
                surface_target,
                ..
            } => {
                assert_ne!(drag, LeafDragPolicy::Free);
                assert_eq!(*target, None, "{drag:?} 未命中必须无落点");
                assert_eq!(*surface_target, None);
            }
            other => panic!("expected DraggingTab, got {other:?}"),
        }
        let commands = interaction.step(Event::PointerUp { at: miss }, &scene);
        assert!(commands.is_empty(), "{drag:?} 松手不得产出 Float 命令");
        assert_eq!(interaction.state(), &DragState::Idle);
        assert_eq!(
            (tree.revision(), tree.node_count(), tree.tab_count()),
            before
        );
        assert!(tree.find_tab(a).is_some());

        // 直接 apply_command 兜底也返回 Restricted 且不改树。
        let mut copy = tree.clone();
        let err = apply_command(
            &mut copy,
            Command::Move {
                tab: a,
                target: DropTarget::Window { at: miss },
            },
        )
        .expect_err("Window target restricted");
        assert_eq!(err, ApplyError::Restricted);
        assert_eq!(
            (copy.revision(), copy.node_count(), copy.tab_count()),
            before
        );
        let _ = HitConfig::default();
    }
}

#[test]
fn legacy_v1_snapshot_without_policy_restores_default_policies_and_new_snapshot_keeps_them() {
    let (a, b, f_tab, main_tab) = (TabId::mint(), TabId::mint(), TabId::mint(), TabId::mint());
    let (main, left, _r) = two_leaves(vec![a, b, f_tab], vec![main_tab]);
    let mut space = DockSpace::new(main);
    space
        .set_leaf_policy(
            None,
            left,
            LeafPolicy::new(LeafDropPolicy::SplitOnly, LeafDragPolicy::Free),
        )
        .expect("left");
    let floating = space
        .tear_out_leaf(
            left,
            WindowState::new(Vec2::new(80.0, 80.0), Vec2::new(320.0, 220.0)),
        )
        .expect("floating");
    let fl_leaf = only_leaf(space.floating(floating).expect("f").tree());
    let fl_policy = LeafPolicy::new(LeafDropPolicy::DenyAll, LeafDragPolicy::Free);
    space
        .set_leaf_policy(Some(floating), fl_leaf, fl_policy)
        .expect("floating policy");

    let tabs = [a, b, f_tab, main_tab];
    let keys: HashMap<TabId, String> = tabs
        .iter()
        .map(|tab| (*tab, format!("key-{}", tab.index())))
        .collect();
    let snapshot = to_dock_snapshot(&space, |tab| {
        keys.get(&tab)
            .cloned()
            .unwrap_or_else(|| "unknown".to_owned())
    });
    let value = serde_json::to_value(&snapshot).expect("serialize snapshot");
    let json = serde_json::to_string(&value).expect("json");
    assert!(json.contains("\"policy\""), "新快照必须写出 policy");
    assert!(json.contains("deny_all"), "policy enum 应序列化: {json}");

    // 往返恢复（带 policy）。
    let parsed: Snapshot = serde_json::from_value(value.clone()).expect("parse snapshot");
    let restored_keys = keys.clone();
    let resolve = |key: &String| -> Option<TabId> {
        restored_keys
            .iter()
            .find_map(|(tab, k)| (k == key).then_some(*tab))
    };
    let outcome = from_dock_snapshot(&parsed, resolve);
    assert!(outcome.errors.is_empty(), "{:?}", outcome.errors);
    let restored = outcome.space.expect("space");
    assert!(restored.validate_all().is_ok());
    assert_eq!(restored.floating_count(), 1);
    let restored_surface = restored
        .floating_ids_by_z_order()
        .into_iter()
        .next()
        .expect("floating");
    let restored_fl_leaf = only_leaf(restored.floating(restored_surface).expect("f").tree());
    assert_eq!(
        restored
            .floating(restored_surface)
            .expect("f")
            .tree()
            .leaf_policy(restored_fl_leaf),
        Some(fl_policy),
        "新快照恢复必须保留浮窗 LeafPolicy"
    );

    // 模拟旧 v1 存档：递归删除所有 policy 字段后反序列化 + 迁移 + 恢复。
    fn strip_policy(value: &mut serde_json::Value) {
        match value {
            serde_json::Value::Object(map) => {
                map.remove("policy");
                for child in map.values_mut() {
                    strip_policy(child);
                }
            }
            serde_json::Value::Array(items) => {
                for item in items {
                    strip_policy(item);
                }
            }
            _ => {}
        }
    }
    let mut legacy_value = value.clone();
    strip_policy(&mut legacy_value);
    let legacy_json = serde_json::to_string(&legacy_value).expect("legacy json");
    assert!(
        !legacy_json.contains("\"policy\""),
        "legacy 应无 policy 字段"
    );

    let legacy: Snapshot = serde_json::from_value(legacy_value.clone()).expect("legacy parse");
    let migrated = migrate(1, legacy_value).expect("migrate v1");
    assert_eq!(legacy.schema, docking_core::SCHEMA_VERSION);
    assert_eq!(migrated.schema, docking_core::SCHEMA_VERSION);
    let legacy_keys = keys.clone();
    let legacy_outcome = from_dock_snapshot(&migrated, |key| {
        legacy_keys
            .iter()
            .find_map(|(tab, k)| (k == key).then_some(*tab))
    });
    assert!(
        legacy_outcome.errors.is_empty(),
        "legacy restore errors: {:?}",
        legacy_outcome.errors
    );
    let mut legacy_space = legacy_outcome.space.expect("legacy space");
    assert!(legacy_space.validate_all().is_ok());
    assert!(legacy_space.main().find_tab(main_tab).is_some());
    assert_eq!(legacy_space.main().tab_count(), 1);
    assert_eq!(legacy_space.floating_count(), 1);
    let legacy_fl = legacy_space
        .floating_ids_by_z_order()
        .into_iter()
        .next()
        .expect("legacy floating");
    let legacy_fl_leaf = only_leaf(legacy_space.floating(legacy_fl).expect("f").tree());
    assert_eq!(
        legacy_space
            .floating(legacy_fl)
            .expect("f")
            .tree()
            .leaf_policy(legacy_fl_leaf),
        Some(LeafPolicy::default()),
        "旧 v1 快照缺 policy 字段必须回落默认 AllowAll + Free"
    );
    for (_, node) in legacy_space.main().iter_leaves() {
        let Node::Leaf { policy, .. } = node else {
            panic!("iter_leaves yielded split");
        };
        assert_eq!(*policy, LeafPolicy::default());
    }
    // 恢复后默认策略允许原本受限的操作（互补验证）。
    let legacy_fl_tab = legacy_space
        .floating(legacy_fl)
        .expect("f")
        .tree()
        .active_tab(legacy_fl_leaf)
        .expect("active");
    let legacy_main_leaf = legacy_space
        .main()
        .iter_leaves()
        .next()
        .expect("main leaf")
        .0;
    apply_space_command(
        &mut legacy_space,
        SpaceCommand::MoveTab {
            tab: legacy_fl_tab,
            target: SurfaceDropTarget::Main(DropTarget::Append {
                leaf: legacy_main_leaf,
            }),
        },
    )
    .expect("default policy allows append after legacy restore");
    assert!(legacy_space.validate_all().is_ok());
}
