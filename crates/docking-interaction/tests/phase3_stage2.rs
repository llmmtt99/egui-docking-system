//! Stage 2 交互层回归：双模式罗盘、根外缘 4 键、整叶拖动、
//! LeafPolicy 前置/兜底门控、全向跨浮窗与浮窗内部操作、纯窗口协议工作区语义。

use docking_core::{
    project, Axis, DockSpace, Layout, LeafDragPolicy, LeafDropPolicy, LeafPolicy, Node, NodeId,
    Rect, Style, SurfaceId, TabId, Tree, Vec2, WindowState,
};
use docking_interaction::platform::{ViewportMetrics, WindowHost, WorkArea};
use docking_interaction::{
    apply_command, apply_space_command, compass::leaf_frame, compass_geometry, hit_test,
    hit_test_filtered, hit_test_surfaces_filtered, root_compass_geometry, ApplyError,
    CompassMetrics, CompassOption, Config, DragPolicyContext, DragState, DropOverlayMode,
    DropTarget, Event, FloatingSurfaceView, HitConfig, Interaction, MainSurfaceView, PointerHit,
    Scene, SpaceApplyEffect, SpaceApplyError, SpaceCommand, SpaceScene, SurfaceDropTarget,
};

const WIDTH: f32 = 800.0;
const HEIGHT: f32 = 600.0;

fn viewport() -> Rect {
    Rect::from_min_max(Vec2::ZERO, Vec2::new(WIDTH, HEIGHT))
}

fn style() -> Style {
    Style {
        separator: 6.0,
        min_leaf: Vec2::new(80.0, 60.0),
        tab_bar_height: 26.0,
    }
}

fn two_leaves(left: Vec<TabId>, right: Vec<TabId>) -> (Tree, NodeId, NodeId) {
    let left_first = *left.first().expect("left non-empty");
    let mut tree = Tree::new_with_leaf(left).expect("tree");
    let root = tree.root().expect("root");
    let right_leaf = tree
        .split_leaf(root, Axis::Horizontal, right, false)
        .expect("split");
    let left_leaf = tree.find_tab(left_first).expect("left leaf").0;
    (tree, left_leaf, right_leaf)
}

fn assert_space_valid(space: &DockSpace) {
    assert!(space.validate_all().is_ok(), "{:?}", space.validate_all());
}

fn geometry_center(rect: Rect) -> Vec2 {
    Vec2::new(
        (rect.min.x + rect.max.x) * 0.5,
        (rect.min.y + rect.max.y) * 0.5,
    )
}

fn compass_center(layout: &Layout, leaf: NodeId, option: CompassOption) -> Vec2 {
    let frame = leaf_frame(layout, leaf).expect("leaf frame");
    geometry_center(compass_geometry(frame, CompassMetrics::default()).rect(option))
}

fn root_center(layout: &Layout, side: docking_interaction::Side) -> Vec2 {
    let cfg = HitConfig::default();
    let geometry = root_compass_geometry(
        layout.viewport,
        cfg.compass_metrics(),
        cfg.compass_outer_margin,
    );
    geometry_center(geometry.rect(side))
}

#[test]
fn compass_mode_is_default_and_hits_all_buttons_or_falls_back_to_float() {
    let (tree, left, right) = two_leaves(vec![TabId::mint()], vec![TabId::mint()]);
    let layout = project(&tree, viewport(), &style());
    let cfg = HitConfig::default();
    assert_eq!(cfg.mode, DropOverlayMode::Compass);
    assert!(cfg.root_outer_compass);

    for option in CompassOption::ALL {
        let point = compass_center(&layout, left, option);
        assert_eq!(
            hit_test(point, &layout, &tree, &cfg),
            Some(option.drop_target(left)),
            "compass {option:?} must hit"
        );
    }

    // 未命中任何按钮：Compass 默认回落 Float（单面 DropTarget::Window）。
    let miss = Vec2::new(
        compass_center(&layout, left, CompassOption::Center).x + 70.0,
        compass_center(&layout, left, CompassOption::Center).y + 60.0,
    );
    assert_eq!(
        hit_test(miss, &layout, &tree, &cfg),
        Some(DropTarget::Window { at: miss })
    );
    // 根外缘 4 键：两叶 surface 命中 RootSplit。
    for side in [
        docking_interaction::Side::Top,
        docking_interaction::Side::Bottom,
        docking_interaction::Side::Left,
        docking_interaction::Side::Right,
    ] {
        assert_eq!(
            hit_test(root_center(&layout, side), &layout, &tree, &cfg),
            Some(DropTarget::RootSplit { side })
        );
    }
    // root_outer_compass = false 时不再命中根外缘。
    let disabled = HitConfig {
        root_outer_compass: false,
        ..cfg
    };
    assert_ne!(
        hit_test(
            root_center(&layout, docking_interaction::Side::Top),
            &layout,
            &tree,
            &disabled
        ),
        Some(DropTarget::RootSplit {
            side: docking_interaction::Side::Top
        })
    );
    let _ = right;
}

#[test]
fn single_leaf_hides_root_outer_compass_and_edge_band_stays_legacy() {
    let tree = Tree::new_with_leaf(vec![TabId::mint()]).expect("leaf");
    let leaf = tree.root().expect("root");
    let layout = project(&tree, viewport(), &style());
    let cfg = HitConfig::default();
    let top_outer = root_center(&layout, docking_interaction::Side::Top);
    assert!(!matches!(
        hit_test(top_outer, &layout, &tree, &cfg),
        Some(DropTarget::RootSplit { .. })
    ));

    // EdgeBand 不画 / 不命中罗盘，边缘带和移出 viewport 语义保持原样。
    let edge = HitConfig {
        mode: DropOverlayMode::EdgeBand,
        edge_ratio: 0.25,
        ..HitConfig::default()
    };
    let content = layout.rect_of(leaf).expect("content");
    let top_edge = Vec2::new(content.min.x + content.width() * 0.5, content.min.y + 1.0);
    assert_eq!(
        hit_test(top_edge, &layout, &tree, &edge),
        Some(DropTarget::SplitOf {
            leaf,
            side: docking_interaction::Side::Top
        })
    );
    let center = geometry_center(content);
    assert_eq!(
        hit_test(center, &layout, &tree, &edge),
        Some(DropTarget::Append { leaf })
    );
    let outside = Vec2::new(-20.0, 10.0);
    assert_eq!(
        hit_test(outside, &layout, &tree, &edge),
        Some(DropTarget::Window { at: outside })
    );
    // EdgeBand 命中 target DenyAll 返回 None（不回落浮动）。
    let mut denied = tree.clone();
    let denied_leaf = denied.root().expect("root");
    denied
        .set_leaf_policy(
            denied_leaf,
            LeafPolicy::new(LeafDropPolicy::DenyAll, LeafDragPolicy::Free),
        )
        .expect("set policy");
    let layout_denied = project(&denied, viewport(), &style());
    assert_eq!(hit_test(center, &layout_denied, &denied, &edge), None);
}

#[test]
fn policy_filters_compass_options_and_float_fallback() {
    let (mut tree, left, right) = two_leaves(vec![TabId::mint()], vec![TabId::mint()]);
    tree.set_leaf_policy(
        right,
        LeafPolicy::new(LeafDropPolicy::SplitOnly, LeafDragPolicy::Free),
    )
    .expect("split only");
    let layout = project(&tree, viewport(), &style());
    let cfg = HitConfig::default();
    let right_center = compass_center(&layout, right, CompassOption::Center);
    // SplitOnly 禁用中心 Append：未命中任何启用按钮 -> Free 源回落 Float。
    assert_eq!(
        hit_test(right_center, &layout, &tree, &cfg),
        Some(DropTarget::Window { at: right_center })
    );
    // 四向拆分仍可用。
    let right_top = compass_center(&layout, right, CompassOption::Top);
    assert_eq!(
        hit_test(right_top, &layout, &tree, &cfg),
        Some(DropTarget::SplitOf {
            leaf: right,
            side: docking_interaction::Side::Top
        })
    );

    // DenyAll 禁用 Append 与 SplitOf，根外缘仍可用。
    tree.set_leaf_policy(
        right,
        LeafPolicy::new(LeafDropPolicy::DenyAll, LeafDragPolicy::Free),
    )
    .expect("deny all");
    assert_eq!(
        hit_test(right_top, &layout, &tree, &cfg),
        Some(DropTarget::Window { at: right_top })
    );
    let root_top = root_center(&layout, docking_interaction::Side::Top);
    assert_eq!(
        hit_test(root_top, &layout, &tree, &cfg),
        Some(DropTarget::RootSplit {
            side: docking_interaction::Side::Top
        })
    );

    // NoFloat 源：miss 时返回 None（取消），不支持 Float；根拆分仍可用。
    let no_float = DragPolicyContext::for_leaf(LeafDragPolicy::NoFloat, left, None, false);
    assert_eq!(
        hit_test_filtered(right_top, &layout, &tree, &cfg, None, &no_float),
        None
    );
    assert_eq!(
        hit_test_filtered(root_top, &layout, &tree, &cfg, None, &no_float),
        Some(DropTarget::RootSplit {
            side: docking_interaction::Side::Top
        })
    );
    // EdgeBand 下 NoFloat 移出 viewport 也被拦截。
    let edge = HitConfig {
        mode: DropOverlayMode::EdgeBand,
        ..HitConfig::default()
    };
    assert_eq!(
        hit_test_filtered(
            Vec2::new(-30.0, 20.0),
            &layout,
            &tree,
            &edge,
            None,
            &no_float
        ),
        None
    );

    // StayInLeaf 源：仅允许源叶内落点；其他叶/根拆分/Float 全部取消。
    let stay = DragPolicyContext::for_leaf(LeafDragPolicy::StayInLeaf, left, None, false);
    let left_center = compass_center(&layout, left, CompassOption::Center);
    assert_eq!(
        hit_test_filtered(left_center, &layout, &tree, &cfg, None, &stay),
        Some(DropTarget::Append { leaf: left })
    );
    assert_eq!(
        hit_test_filtered(right_top, &layout, &tree, &cfg, None, &stay),
        None
    );
    assert_eq!(
        hit_test_filtered(root_top, &layout, &tree, &cfg, None, &stay),
        None
    );
    // 整叶不可落到自身。
    let leaf_self = DragPolicyContext::for_leaf(LeafDragPolicy::Free, left, None, true);
    assert_eq!(
        hit_test_filtered(left_center, &layout, &tree, &cfg, None, &leaf_self),
        Some(DropTarget::Window { at: left_center })
    );
}

struct SpaceFixture {
    space: DockSpace,
    main_layout: Layout,
    floating_layouts: Vec<(SurfaceId, Layout)>,
    left: NodeId,
    right: NodeId,
}

impl SpaceFixture {
    fn new() -> Self {
        let (tree, left, right) = two_leaves(vec![TabId::mint()], vec![TabId::mint()]);
        let space = DockSpace::new(tree);
        let main_layout = project(space.main(), viewport(), &style());
        Self {
            space,
            main_layout,
            floating_layouts: Vec::new(),
            left,
            right,
        }
    }

    fn step(
        &self,
        interaction: &mut Interaction,
        event: docking_interaction::Event,
    ) -> Vec<SpaceCommand> {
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
fn dragging_leaf_from_handle_emits_move_or_float_and_applies() {
    let fixture = SpaceFixture::new();
    let mut interaction = Interaction::new(Config::default());
    let right_append = compass_center(&fixture.main_layout, fixture.right, CompassOption::Center);
    let root_top = root_center(&fixture.main_layout, docking_interaction::Side::Top);

    // 1) 整叶合并到另一叶。
    let down = Event::PointerDown {
        at: Vec2::new(30.0, 12.0),
        hit: PointerHit::LeafDragHandle { leaf: fixture.left },
    };
    assert!(fixture.step(&mut interaction, down).is_empty());
    assert!(matches!(
        interaction.state(),
        DragState::PendingLeaf { leaf, .. } if *leaf == fixture.left
    ));
    let _ = fixture.step(&mut interaction, Event::PointerMove { at: right_append });
    assert!(matches!(
        interaction.state(),
        DragState::DraggingLeaf {
            surface_target: Some(SurfaceDropTarget::Main(DropTarget::Append { leaf })),
            ..
        } if *leaf == fixture.right
    ));
    let commands = fixture.step(&mut interaction, Event::PointerUp { at: right_append });
    assert_eq!(
        commands,
        vec![SpaceCommand::MoveLeaf {
            leaf: fixture.left,
            source: None,
            target: SurfaceDropTarget::Main(DropTarget::Append {
                leaf: fixture.right
            }),
        }]
    );
    assert_eq!(interaction.state(), &DragState::Idle);

    // 2) 整叶根拆分。
    let mut space_two = SpaceFixture::new();
    let mut interaction = Interaction::new(Config::default());
    let _ = space_two.step(
        &mut interaction,
        Event::PointerDown {
            at: Vec2::new(30.0, 12.0),
            hit: PointerHit::LeafDragHandle {
                leaf: space_two.left,
            },
        },
    );
    let _ = space_two.step(&mut interaction, Event::PointerMove { at: root_top });
    let commands = space_two.step(&mut interaction, Event::PointerUp { at: root_top });
    assert_eq!(
        commands,
        vec![SpaceCommand::MoveLeaf {
            leaf: space_two.left,
            source: None,
            target: SurfaceDropTarget::Main(DropTarget::RootSplit {
                side: docking_interaction::Side::Top
            }),
        }]
    );
    let effect = apply_space_command(&mut space_two.space, commands[0]).expect("root split leaf");
    assert_eq!(effect, SpaceApplyEffect::Updated);
    assert_space_valid(&space_two.space);

    // 3) 整叶一次性浮出（多 Tab 保持顺序与 active）。
    let (mut tree, left, _right) =
        two_leaves(vec![TabId::mint(), TabId::mint()], vec![TabId::mint()]);
    let left_tabs = tree.leaf_tabs(left).expect("left tabs").to_vec();
    let active_tab = left_tabs[1];
    tree.activate(active_tab).expect("activate");
    let mut space = DockSpace::new(tree);
    let layout = project(space.main(), viewport(), &style());
    let miss_point = Vec2::new(400.0, 300.0);
    let mut interaction = Interaction::new(Config::default());
    let views: Vec<FloatingSurfaceView<'_>> = Vec::new();
    let scene = SpaceScene::new(&space, &layout, space.main(), &views);
    let _ = interaction.step_space(
        Event::PointerDown {
            at: Vec2::new(30.0, 12.0),
            hit: PointerHit::LeafDragHandle { leaf: left },
        },
        &scene,
    );
    let _ = interaction.step_space(Event::PointerMove { at: miss_point }, &scene);
    let commands = interaction.step_space(Event::PointerUp { at: miss_point }, &scene);
    let expected_target = match commands.as_slice() {
        [SpaceCommand::FloatLeaf { leaf, at, .. }] => {
            assert_eq!(*leaf, left);
            *at
        }
        other => panic!("expected FloatLeaf, got {other:?}"),
    };
    assert_eq!(
        commands[0],
        SpaceCommand::FloatLeaf {
            leaf: left,
            at: expected_target,
            size: WindowState::default().size,
        }
    );
    let effect = apply_space_command(&mut space, commands[0]).expect("float leaf");
    match effect {
        SpaceApplyEffect::FloatingCreated { surface, tabs } => {
            assert_eq!(tabs, left_tabs);
            let new_tree = space.floating(surface).expect("new floating").tree();
            let root = new_tree.root().expect("new root");
            assert_eq!(new_tree.active_tab(root), Some(active_tab));
        }
        other => panic!("expected FloatingCreated, got {other:?}"),
    }
    assert_space_valid(&space);
}

#[test]
fn policy_pre_drag_gating_and_restricted_apply_are_atomic() {
    let (mut tree, left, _right) =
        two_leaves(vec![TabId::mint(), TabId::mint()], vec![TabId::mint()]);
    tree.set_leaf_policy(
        left,
        LeafPolicy::new(LeafDropPolicy::AllowAll, LeafDragPolicy::Locked),
    )
    .expect("locked");
    let layout = project(&tree, viewport(), &style());
    let scene = Scene::new(&layout, &tree);
    let mut interaction = Interaction::new(Config::default());
    let tab = tree.leaf_tabs(left).expect("tabs")[0];
    let _ = interaction.step(
        Event::PointerDown {
            at: Vec2::new(20.0, 12.0),
            hit: PointerHit::Tab { leaf: left, tab },
        },
        &scene,
    );
    assert!(matches!(interaction.state(), DragState::Pending { .. }));
    assert!(interaction
        .step(
            Event::PointerMove {
                at: Vec2::new(300.0, 300.0)
            },
            &scene
        )
        .is_empty());
    assert_eq!(interaction.state(), &DragState::Idle);

    // 整叶手柄在 Locked / StayInLeaf 下按下即拦截。
    let _ = interaction.step(
        Event::PointerDown {
            at: Vec2::new(20.0, 12.0),
            hit: PointerHit::LeafDragHandle { leaf: left },
        },
        &scene,
    );
    assert_eq!(interaction.state(), &DragState::Idle);
    let mut stay_tree = tree.clone();
    stay_tree
        .set_leaf_policy(
            left,
            LeafPolicy::new(LeafDropPolicy::AllowAll, LeafDragPolicy::StayInLeaf),
        )
        .expect("stay");
    let stay_layout = project(&stay_tree, viewport(), &style());
    let stay_scene = Scene::new(&stay_layout, &stay_tree);
    let _ = interaction.step(
        Event::PointerDown {
            at: Vec2::new(20.0, 12.0),
            hit: PointerHit::LeafDragHandle { leaf: left },
        },
        &stay_scene,
    );
    assert_eq!(interaction.state(), &DragState::Idle);

    // 兜底：apply_command 违规返回 Restricted 且不改树 / revision。
    let no_float_tree = {
        let mut t = Tree::new_with_leaf(vec![TabId::mint()]).expect("leaf");
        let leaf = t.root().expect("root");
        t.set_leaf_policy(
            leaf,
            LeafPolicy::new(LeafDropPolicy::AllowAll, LeafDragPolicy::NoFloat),
        )
        .expect("no float");
        t
    };
    let tab = no_float_tree
        .leaf_tabs(no_float_tree.root().expect("root"))
        .expect("tabs")[0];
    let mut tree_copy = no_float_tree.clone();
    let before = (
        tree_copy.revision(),
        tree_copy.node_count(),
        tree_copy.tab_count(),
    );
    let err = apply_command(
        &mut tree_copy,
        docking_interaction::Command::Move {
            tab,
            target: DropTarget::Window { at: Vec2::ZERO },
        },
    )
    .expect_err("NoFloat move window restricted");
    assert_eq!(err, ApplyError::Restricted);
    assert_eq!(
        (
            tree_copy.revision(),
            tree_copy.node_count(),
            tree_copy.tab_count()
        ),
        before
    );

    // 目标 DenyAll 兜底：即使直接构造动作也被拒。
    let (src_tab_acc, dst_tab) = (TabId::mint(), TabId::mint());
    let (mut policy_tree, src_leaf, dst_leaf) = two_leaves(vec![src_tab_acc], vec![dst_tab]);
    policy_tree
        .set_leaf_policy(
            src_leaf,
            LeafPolicy::new(LeafDropPolicy::AllowAll, LeafDragPolicy::Free),
        )
        .expect("src");
    policy_tree
        .set_leaf_policy(
            dst_leaf,
            LeafPolicy::new(LeafDropPolicy::DenyAll, LeafDragPolicy::Free),
        )
        .expect("deny");
    let before_policy = (
        policy_tree.revision(),
        policy_tree.node_count(),
        policy_tree.tab_count(),
    );
    let err = apply_command(
        &mut policy_tree,
        docking_interaction::Command::Move {
            tab: src_tab_acc,
            target: DropTarget::Append { leaf: dst_leaf },
        },
    )
    .expect_err("DenyAll target restricted");
    assert_eq!(err, ApplyError::Restricted);
    assert_eq!(
        (
            policy_tree.revision(),
            policy_tree.node_count(),
            policy_tree.tab_count()
        ),
        before_policy
    );

    // 空间命令：NoFloat 源 MoveTab -> Float 返回 Restricted 且不改空间。
    let mut space = DockSpace::new(no_float_tree);
    let before = format!("{:?}", space.main().revision());
    let err = apply_space_command(
        &mut space,
        SpaceCommand::MoveTab {
            tab,
            target: SurfaceDropTarget::Float {
                at: Vec2::new(10.0, 20.0),
            },
        },
    )
    .expect_err("space NoFloat restricted");
    assert_eq!(err, SpaceApplyError::Restricted);
    assert_eq!(format!("{:?}", space.main().revision()), before);
    assert!(space.main().find_tab(tab).is_some());
}

#[test]
fn space_apply_supports_cross_floating_and_floating_internal_ops() {
    // 三个浮窗 + 主面单叶。
    let tabs: Vec<TabId> = (0..5).map(|_| TabId::mint()).collect();
    let mut space = DockSpace::new(Tree::new_with_leaf(tabs.clone()).expect("main"));
    let f1 = space
        .tear_out_tab(
            tabs[1],
            WindowState::new(Vec2::new(10.0, 10.0), Vec2::new(200.0, 150.0)),
        )
        .expect("f1");
    let f2 = space
        .tear_out_tab(
            tabs[2],
            WindowState::new(Vec2::new(250.0, 10.0), Vec2::new(200.0, 150.0)),
        )
        .expect("f2");
    let f3 = space
        .tear_out_tab(
            tabs[3],
            WindowState::new(Vec2::new(500.0, 10.0), Vec2::new(200.0, 150.0)),
        )
        .expect("f3");

    // f2 的 tab 并入 f1（浮→浮单 Tab 合并，源 float 销毁）。
    let f1_leaf = space
        .floating(f1)
        .expect("f1")
        .tree()
        .root()
        .expect("f1 root");
    let effect = apply_space_command(
        &mut space,
        SpaceCommand::MoveTab {
            tab: tabs[2],
            target: SurfaceDropTarget::Floating {
                surface: f1,
                target: DropTarget::Append { leaf: f1_leaf },
            },
        },
    )
    .expect("cross floating append");
    assert_eq!(effect, SpaceApplyEffect::Updated);
    assert!(space.floating(f2).is_none());
    assert!(space
        .floating(f1)
        .expect("f1")
        .tree()
        .find_tab(tabs[2])
        .is_some());
    assert_space_valid(&space);

    // f1 的 tab 拆到 f3 旁边（浮→浮 SplitOf）。
    let f3_leaf = space
        .floating(f3)
        .expect("f3")
        .tree()
        .root()
        .expect("f3 root");
    let effect = apply_space_command(
        &mut space,
        SpaceCommand::MoveTab {
            tab: tabs[2],
            target: SurfaceDropTarget::Floating {
                surface: f3,
                target: DropTarget::SplitOf {
                    leaf: f3_leaf,
                    side: docking_interaction::Side::Top,
                },
            },
        },
    )
    .expect("cross floating split");
    assert_eq!(effect, SpaceApplyEffect::Updated);
    assert_eq!(space.floating(f3).expect("f3").tree().tab_count(), 2);
    assert_space_valid(&space);

    // 浮窗内部：激活、调整比例、关闭单 tab。
    let f3_tree = space.floating(f3).expect("f3").tree();
    let root = f3_tree.root().expect("f3 root");
    let split = match f3_tree.node(root) {
        Some(Node::Split { .. }) => root,
        other => panic!("expected split, got {other:?}"),
    };
    let target_leaf = f3_tree.find_tab(tabs[2]).expect("tab in f3").0;
    apply_space_command(
        &mut space,
        SpaceCommand::ActivateInFloating {
            surface: f3,
            leaf: target_leaf,
            tab: tabs[2],
        },
    )
    .expect("activate floating");
    apply_space_command(
        &mut space,
        SpaceCommand::ResizeFloating {
            surface: f3,
            split,
            index: 0,
            fraction: 0.3,
        },
    )
    .expect("resize floating");
    assert_space_valid(&space);
    apply_space_command(
        &mut space,
        SpaceCommand::CloseFloatingTab {
            surface: f3,
            tab: tabs[3],
        },
    )
    .expect("close floating tab");
    assert!(space
        .floating(f3)
        .expect("f3")
        .tree()
        .find_tab(tabs[3])
        .is_none());
    assert_space_valid(&space);

    // 整窗互合并：f3 -> f1 Append，f3 外壳销毁。
    let f1_leaf = space
        .floating(f1)
        .expect("f1")
        .tree()
        .root()
        .expect("f1 root");
    let effect = apply_space_command(
        &mut space,
        SpaceCommand::DockBackWindow {
            surface: f3,
            target: SurfaceDropTarget::Floating {
                surface: f1,
                target: DropTarget::Append { leaf: f1_leaf },
            },
        },
    )
    .expect("window dock floating to floating");
    assert!(matches!(effect, SpaceApplyEffect::WindowDockedBack { surface, .. } if surface == f3));
    assert!(space.floating(f3).is_none());
    assert!(space
        .floating(f1)
        .expect("f1")
        .tree()
        .find_tab(tabs[2])
        .is_some());
    assert_space_valid(&space);

    // 整窗根拆分到另一浮窗：f1 -> f3? f3 gone；用 f2 重新拆出窗再 root split 到 f1。
    let f4 = space
        .tear_out_tab(tabs[4], WindowState::default())
        .expect("f4");
    let effect = apply_space_command(
        &mut space,
        SpaceCommand::DockBackWindow {
            surface: f4,
            target: SurfaceDropTarget::Floating {
                surface: f1,
                target: DropTarget::RootSplit {
                    side: docking_interaction::Side::Left,
                },
            },
        },
    )
    .expect("window dock root split floating");
    assert!(matches!(effect, SpaceApplyEffect::WindowDockedBack { surface, .. } if surface == f4));
    assert!(space.floating(f4).is_none());
    assert_space_valid(&space);
}

#[test]
fn floating_leaf_tear_out_preserves_tabs_active_and_policy() {
    let (b, c, a) = (TabId::mint(), TabId::mint(), TabId::mint());
    let mut tree = Tree::new_with_leaf(vec![a]).expect("leaf");
    let root = tree.root().expect("root");
    let right = tree
        .split_leaf(root, Axis::Horizontal, vec![b, c], false)
        .expect("split");
    tree.activate(c).expect("activate c");
    let policy = LeafPolicy::new(LeafDropPolicy::SplitOnly, LeafDragPolicy::Free);
    tree.set_leaf_policy(right, policy).expect("policy");
    let mut space = DockSpace::new(tree);
    let floating = space
        .tear_out_leaf(
            right,
            WindowState::new(Vec2::new(200.0, 100.0), Vec2::new(300.0, 200.0)),
        )
        .expect("tear out leaf");
    let floating_leaf = space
        .floating(floating)
        .expect("floating")
        .tree()
        .root()
        .expect("root");
    let effect = apply_space_command(
        &mut space,
        SpaceCommand::MoveLeaf {
            leaf: floating_leaf,
            source: Some(floating),
            target: SurfaceDropTarget::Float {
                at: Vec2::new(420.0, 180.0),
            },
        },
    )
    .expect("floating leaf tear out");
    let new_surface = match effect {
        SpaceApplyEffect::FloatingCreated { surface, tabs } => {
            assert_eq!(tabs, vec![b, c]);
            surface
        }
        other => panic!("expected FloatingCreated, got {other:?}"),
    };
    assert_ne!(new_surface, floating);
    assert!(space.floating(floating).is_none());
    let new_tree = space.floating(new_surface).expect("new floating").tree();
    let new_leaf = new_tree.root().expect("new root");
    assert_eq!(new_tree.leaf_tabs(new_leaf), Some(&[b, c][..]));
    assert_eq!(new_tree.active_tab(new_leaf), Some(c));
    assert_eq!(new_tree.leaf_policy(new_leaf), Some(policy));
    assert_space_valid(&space);
}

#[test]
fn window_drag_policy_blocks_docking_but_allows_moving() {
    // 浮窗包含 StayInLeaf 叶：不能合并到主面，但仍可移动几何。
    let (a, b) = (TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(Tree::new_with_leaf(vec![a, b]).expect("main"));
    let floating = space
        .tear_out_tab(
            b,
            WindowState::new(Vec2::new(300.0, 150.0), Vec2::new(200.0, 150.0)),
        )
        .expect("floating");
    let f_leaf = space
        .floating(floating)
        .expect("floating")
        .tree()
        .root()
        .expect("root");
    space
        .set_leaf_policy(
            Some(floating),
            f_leaf,
            LeafPolicy::new(LeafDropPolicy::AllowAll, LeafDragPolicy::StayInLeaf),
        )
        .expect("stay");
    let main_layout = project(space.main(), viewport(), &style());
    let floating_layout = project(
        space.floating(floating).expect("floating").tree(),
        Rect::from_origin_size(Vec2::new(300.0, 150.0), Vec2::new(200.0, 150.0)),
        &style(),
    );
    let views = [FloatingSurfaceView::new(
        floating,
        space.floating(floating).expect("floating").tree(),
        &floating_layout,
    )];
    let main_view = MainSurfaceView {
        tree: space.main(),
        layout: &main_layout,
    };
    let target_center = compass_center(
        &main_layout,
        space.main().root().expect("root"),
        CompassOption::Center,
    );
    let ctx = DragPolicyContext::for_window(floating, false);
    let hit = hit_test_surfaces_filtered(
        target_center,
        &space,
        &main_view,
        &views,
        &HitConfig::default(),
        None,
        &ctx,
        Some(floating),
    );
    assert_eq!(hit, None);

    // 状态机仍产出 SetWindowGeometry，但松手不产出 DockBackWindow。
    let mut interaction = Interaction::new(Config::default());
    assert!(interaction.begin_window_drag(floating, Vec2::new(20.0, 10.0)));
    let views = [FloatingSurfaceView::new(
        floating,
        space.floating(floating).expect("floating").tree(),
        &floating_layout,
    )];
    let scene = SpaceScene::new(&space, &main_layout, space.main(), &views);
    let commands = interaction.step_space(Event::PointerMove { at: target_center }, &scene);
    assert!(commands.iter().any(
        |cmd| matches!(cmd, SpaceCommand::SetWindowGeometry { surface, .. } if *surface == floating)
    ));
    let commands = interaction.step_space(Event::PointerUp { at: target_center }, &scene);
    assert!(commands.is_empty());
}

struct PureHost {
    work_area: WorkArea,
    metrics: ViewportMetrics,
}

impl WindowHost for PureHost {
    fn viewport_metrics(&self) -> ViewportMetrics {
        self.metrics
    }
    fn work_area(&self) -> WorkArea {
        self.work_area
    }
    fn allow_outside_main(&self) -> bool {
        true
    }
}

#[test]
fn pure_window_protocol_work_area_unbounded_and_host_defaults() {
    let mut host = PureHost {
        work_area: WorkArea::unbounded(),
        metrics: ViewportMetrics::new(2.0),
    };
    let outside = Vec2::new(-2500.0, 1400.0);
    assert_eq!(
        host.clamp_geometry(outside, Vec2::new(300.0, 200.0)),
        (outside, Vec2::new(300.0, 200.0))
    );
    assert_eq!(
        host.screen_to_logical(Vec2::new(20.0, 40.0)),
        Vec2::new(10.0, 20.0)
    );
    assert_eq!(
        host.logical_to_screen(Vec2::new(10.0, 20.0)),
        Vec2::new(20.0, 40.0)
    );
    assert!(WorkArea::unbounded().is_unbounded());
    let dyn_host: &dyn WindowHost = &host;
    assert!(dyn_host.allow_outside_main());
    assert!(host.take_close_requests().is_empty());
    assert!(host.take_window_events().is_empty());
    let bounded = WorkArea::from_origin_size(Vec2::ZERO, Vec2::new(800.0, 600.0));
    assert_eq!(
        bounded
            .clamp_geometry(Vec2::new(-50.0, 650.0), Vec2::new(200.0, 150.0))
            .0,
        Vec2::new(0.0, 450.0)
    );
}
