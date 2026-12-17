//! 多 surface 交互与浮窗命令执行器集成测试：
//! 跨 surface 命中遮挡、`DraggingWindow` 状态转移、整窗回停原子性、命令执行器全分支
//! 与固定种子 2000 步 LCG 随机跨窗操作。

use docking_core::{
    project, Axis, ClosePolicy, DockSpace, Layout, Node, NodeId, Rect, Style, SurfaceError,
    SurfaceId, TabId, Tree, Vec2, WindowState,
};
use docking_interaction::{
    apply_space_command, apply_space_commands, hit_test::PointerHit, hit_test_surfaces,
    hit_test_surfaces_excluding, ApplyEffect, ApplyError, Config, DragState, DropTarget, Event,
    FloatingSurfaceView, Interaction, MainSurfaceView, Side, SpaceApplyEffect, SpaceApplyError,
    SpaceCommand, SpaceScene, SurfaceDropTarget,
};

const WIDTH: f32 = 800.0;
const HEIGHT: f32 = 600.0;

fn edge_band_hit() -> docking_interaction::HitConfig {
    docking_interaction::HitConfig {
        mode: docking_interaction::DropOverlayMode::EdgeBand,
        ..docking_interaction::HitConfig::default()
    }
}

fn edge_band_config() -> Config {
    Config {
        hit: edge_band_hit(),
        ..Config::default()
    }
}

fn viewport() -> Rect {
    Rect::from_min_max(Vec2::ZERO, Vec2::new(WIDTH, HEIGHT))
}

fn two_leaves(left: Vec<TabId>, right: Vec<TabId>) -> Tree {
    let mut tree = Tree::new_with_leaf(left).expect("non-empty left leaf");
    let root = tree.root().expect("root");
    tree.split_leaf(root, Axis::Horizontal, right, false)
        .expect("split right leaf");
    tree
}

fn assert_ok(space: &DockSpace, context: &str) {
    if let Err(errors) = space.validate_all() {
        panic!("{context}: validate_all failed: {errors:?}");
    }
}

/// 收集空间内全部 tab（主面 + 浮窗）。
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

fn main_leaves(space: &DockSpace) -> Vec<NodeId> {
    space.main().iter_leaves().map(|(id, _)| id).collect()
}

fn floating_ids(space: &DockSpace) -> Vec<SurfaceId> {
    space.floating_ids_by_z_order()
}

fn tree_signature(tree: &Tree) -> String {
    let mut out = format!(
        "rev={} nodes={} tabs={} [",
        tree.revision(),
        tree.node_count(),
        tree.tab_count()
    );
    for (leaf, node) in tree.iter_leaves() {
        if let Node::Leaf { tabs, active, .. } = node {
            out.push_str(&format!(
                "({}:{},{:?},{});",
                leaf.index(),
                leaf.generation(),
                tabs.iter().map(|tab| tab.index()).collect::<Vec<_>>(),
                active
            ));
        }
    }
    out.push(']');
    out
}

fn signature(space: &DockSpace) -> String {
    let mut out = format!(
        "next={} focus={:?} main={}",
        space.next_z_order(),
        space.focused(),
        tree_signature(space.main())
    );
    for id in space.floating_ids_by_z_order() {
        if let Some(surface) = space.floating(id) {
            let window = surface.window();
            out.push_str(&format!(
                " F({}:{}) z={} pos=({:.3},{:.3}) size=({:.3},{:.3}) vis={} min={} pol={:?} {}",
                id.index(),
                id.generation(),
                window.z_order,
                window.pos.x,
                window.pos.y,
                window.size.x,
                window.size.y,
                window.visible,
                window.minimized,
                window.close_policy,
                tree_signature(surface.tree())
            ));
        }
    }
    out
}

fn floating_views<'a>(
    space: &'a DockSpace,
    layouts: &'a [(SurfaceId, Layout)],
) -> Vec<FloatingSurfaceView<'a>> {
    layouts
        .iter()
        .filter_map(|(id, layout)| {
            space
                .floating(*id)
                .map(|surface| FloatingSurfaceView::new(*id, surface.tree(), layout))
        })
        .collect()
}

// ---------------------------------------------------------------------------
// 跨 surface 命中：z_order 遮挡
// ---------------------------------------------------------------------------

#[test]
fn hit_test_surfaces_respects_z_order_occlusion() {
    let a = TabId::mint();
    let b = TabId::mint();
    let c = TabId::mint();
    let d = TabId::mint();
    let mut space = DockSpace::new(two_leaves(vec![a, c], vec![b, d]));
    let style = Style::default();

    let first = space
        .tear_out_tab(
            c,
            WindowState::new(Vec2::new(200.0, 150.0), Vec2::new(320.0, 220.0)),
        )
        .expect("tear out c");
    let second = space
        .tear_out_tab(
            d,
            WindowState::new(Vec2::new(260.0, 180.0), Vec2::new(320.0, 220.0)),
        )
        .expect("tear out d");
    assert!(space.is_in_front_of(second, first));

    let main_layout = project(space.main(), viewport(), &style);
    let layouts = vec![
        (
            first,
            project(
                space.floating(first).expect("first").tree(),
                Rect::from_origin_size(Vec2::new(200.0, 150.0), Vec2::new(320.0, 220.0)),
                &style,
            ),
        ),
        (
            second,
            project(
                space.floating(second).expect("second").tree(),
                Rect::from_origin_size(Vec2::new(260.0, 180.0), Vec2::new(320.0, 220.0)),
                &style,
            ),
        ),
    ];
    // 重叠区中心：高窗 second 命中即止，不会命中低窗 first。
    let overlap_center = Vec2::new(400.0, 280.0);
    let second_leaf = space
        .floating(second)
        .expect("second")
        .tree()
        .root()
        .expect("second root");
    let hit = hit_test_surfaces(
        overlap_center,
        &space,
        &MainSurfaceView {
            tree: space.main(),
            layout: &main_layout,
        },
        &floating_views(&space, &layouts),
        &edge_band_hit(),
    )
    .expect("hit second");
    assert_eq!(
        hit,
        SurfaceDropTarget::Floating {
            surface: second,
            target: DropTarget::Append { leaf: second_leaf }
        }
    );

    // 把 first 置顶后，同一位置命中 first。
    space.bring_to_front(first).expect("bring first to front");
    let first_leaf = space
        .floating(first)
        .expect("first")
        .tree()
        .root()
        .expect("first root");
    let hit = hit_test_surfaces(
        overlap_center,
        &space,
        &MainSurfaceView {
            tree: space.main(),
            layout: &main_layout,
        },
        &floating_views(&space, &layouts),
        &edge_band_hit(),
    )
    .expect("hit first");
    assert_eq!(
        hit,
        SurfaceDropTarget::Floating {
            surface: first,
            target: DropTarget::Append { leaf: first_leaf }
        }
    );

    // 高窗 tab 条（窗口顶部 26pt 内）命中为 None，且仍遮挡主面与低窗。
    let tab_bar_point = Vec2::new(400.0, 175.0 + 5.0);
    assert!(hit_test_surfaces(
        Vec2::new(210.0, 155.0 + 5.0),
        &space,
        &MainSurfaceView {
            tree: space.main(),
            layout: &main_layout,
        },
        &floating_views(&space, &layouts),
        &edge_band_hit(),
    )
    .is_none());
    let _ = tab_bar_point;

    // 排除正在拖动的 first 时，命中落到下方的 second。
    let hit = hit_test_surfaces_excluding(
        overlap_center,
        &space,
        &MainSurfaceView {
            tree: space.main(),
            layout: &main_layout,
        },
        &floating_views(&space, &layouts),
        &edge_band_hit(),
        Some(first),
    )
    .expect("hit second excluding first");
    assert_eq!(
        hit,
        SurfaceDropTarget::Floating {
            surface: second,
            target: DropTarget::Append { leaf: second_leaf }
        }
    );

    // 主面可见区域：命中 Main。
    let main_point = Vec2::new(198.0, 300.0);
    let left_leaf = space.main().find_tab(a).expect("a").0;
    let hit = hit_test_surfaces(
        main_point,
        &space,
        &MainSurfaceView {
            tree: space.main(),
            layout: &main_layout,
        },
        &floating_views(&space, &layouts),
        &edge_band_hit(),
    )
    .expect("main hit");
    assert_eq!(
        hit,
        SurfaceDropTarget::Main(DropTarget::Append { leaf: left_leaf })
    );

    // 所有 surface 之外：命中 Float。
    let outside = Vec2::new(-20.0, -10.0);
    let hit = hit_test_surfaces(
        outside,
        &space,
        &MainSurfaceView {
            tree: space.main(),
            layout: &main_layout,
        },
        &floating_views(&space, &layouts),
        &edge_band_hit(),
    )
    .expect("float outside");
    assert_eq!(hit, SurfaceDropTarget::Float { at: outside });

    // 隐藏 / 最小化的浮窗不参与命中。
    space.set_minimized(first, true).expect("minimize first");
    let hit = hit_test_surfaces(
        Vec2::new(210.0, 360.0),
        &space,
        &MainSurfaceView {
            tree: space.main(),
            layout: &main_layout,
        },
        &floating_views(&space, &layouts),
        &edge_band_hit(),
    )
    .expect("main behind minimized first");
    assert!(matches!(hit, SurfaceDropTarget::Main(_)));

    space
        .close_floating(first)
        .expect("hide first (default ClosePolicy::Hide)");
    space.close_floating(second).expect("hide second");
    let hit = hit_test_surfaces(
        Vec2::new(520.0, 300.0),
        &space,
        &MainSurfaceView {
            tree: space.main(),
            layout: &main_layout,
        },
        &floating_views(&space, &layouts),
        &edge_band_hit(),
    )
    .expect("main after hiding floats");
    assert!(matches!(hit, SurfaceDropTarget::Main(_)));
    assert_ok(&space, "after hit test setup mutations");
}

// ---------------------------------------------------------------------------
// DraggingWindow 状态转移
// ---------------------------------------------------------------------------

struct SpaceFixture {
    space: DockSpace,
    interaction: Interaction,
    floating: SurfaceId,
    main_leaf: NodeId,
    main_layout: Layout,
    floating_layout: Layout,
}

impl SpaceFixture {
    fn new() -> Self {
        let a = TabId::mint();
        let b = TabId::mint();
        let mut space = DockSpace::new(two_leaves(vec![a], vec![b]));
        let main_leaf = space.main().find_tab(a).expect("a").0;
        let floating = space
            .tear_out_tab(
                b,
                WindowState::new(Vec2::new(300.0, 200.0), Vec2::new(280.0, 180.0)),
            )
            .expect("tear out b");
        let style = Style::default();
        let main_layout = project(space.main(), viewport(), &style);
        let floating_layout = project(
            space.floating(floating).expect("float").tree(),
            Rect::from_origin_size(Vec2::new(300.0, 200.0), Vec2::new(280.0, 180.0)),
            &style,
        );
        Self {
            space,
            interaction: Interaction::new(edge_band_config()),
            floating,
            main_leaf,
            main_layout,
            floating_layout,
        }
    }

    fn step(&mut self, event: Event) -> Vec<SpaceCommand> {
        let layouts = [(self.floating, self.floating_layout.clone())];
        let views = floating_views(&self.space, &layouts);
        let scene = SpaceScene::new(&self.space, &self.main_layout, self.space.main(), &views);
        self.interaction.step_space(event, &scene)
    }
}

#[test]
fn dragging_window_moves_and_docks_back_on_release() {
    let mut fixture = SpaceFixture::new();
    let floating = fixture.floating;
    let main_leaf = fixture.main_leaf;
    let before = signature(&fixture.space);

    assert!(fixture
        .interaction
        .begin_window_drag(floating, Vec2::new(20.0, 10.0)));
    assert!(
        matches!(fixture.interaction.state(), DragState::DraggingWindow { surface, target: None, .. } if *surface == floating),
        "开始拖动时 target 应为 None"
    );
    assert_eq!(before, signature(&fixture.space), "状态机不修改空间");

    // 再次开始拖动应被拒绝。
    assert!(!fixture.interaction.begin_window_drag(floating, Vec2::ZERO));

    // 移到主面中心：产出 SetWindowGeometry，落点为主面 Append。
    let target_point = Vec2::new(400.0, 300.0);
    let commands = fixture.step(Event::PointerMove { at: target_point });
    assert_eq!(
        commands,
        vec![SpaceCommand::SetWindowGeometry {
            surface: floating,
            pos: Vec2::new(380.0, 290.0),
            size: Vec2::new(280.0, 180.0),
        }]
    );
    assert!(
        matches!(
            fixture.interaction.state(),
            DragState::DraggingWindow { target: Some(SurfaceDropTarget::Main(DropTarget::Append { leaf })), .. } if *leaf == main_leaf
        ),
        "移动后应命中主面叶子，实际 {:?}",
        fixture.interaction.state()
    );

    // 松手：产出整窗回停命令并回到 Idle；状态机自身仍未改空间。
    let commands = fixture.step(Event::PointerUp { at: target_point });
    assert_eq!(
        commands,
        vec![SpaceCommand::DockBackWindow {
            surface: floating,
            target: SurfaceDropTarget::Main(DropTarget::Append { leaf: main_leaf }),
        }]
    );
    assert_eq!(fixture.interaction.state(), &DragState::Idle);
    assert_eq!(before, signature(&fixture.space));
}

#[test]
fn dragging_window_click_without_move_does_not_dock() {
    let mut fixture = SpaceFixture::new();
    let floating = fixture.floating;
    let main_leaf = fixture.main_leaf;

    assert!(fixture
        .interaction
        .begin_window_drag(floating, Vec2::new(10.0, 10.0)));
    let commands = fixture.step(Event::PointerUp {
        at: Vec2::new(20.0, 20.0),
    });
    assert!(commands.is_empty(), "未移动直接抬起不应回停");
    assert_eq!(fixture.interaction.state(), &DragState::Idle);

    // 直接回停到主面 SplitOf 目标也产出对应落点。
    assert!(fixture
        .interaction
        .begin_window_drag(floating, Vec2::new(0.0, 0.0)));
    let edge_point = Vec2::new(5.0, 300.0);
    let _ = fixture.step(Event::PointerMove { at: edge_point });
    assert!(matches!(
        fixture.interaction.state(),
        DragState::DraggingWindow {
            target: Some(SurfaceDropTarget::Main(DropTarget::SplitOf { leaf, side: Side::Left })),
            ..
        } if *leaf == main_leaf
    ));
    let commands = fixture.step(Event::PointerUp { at: edge_point });
    assert_eq!(
        commands,
        vec![SpaceCommand::DockBackWindow {
            surface: floating,
            target: SurfaceDropTarget::Main(DropTarget::SplitOf {
                leaf: main_leaf,
                side: Side::Left
            }),
        }]
    );
}

#[test]
fn dragging_window_cancels_on_escape_and_focus_lost() {
    let mut fixture = SpaceFixture::new();
    let floating = fixture.floating;

    assert!(fixture
        .interaction
        .begin_window_drag(floating, Vec2::new(5.0, 5.0)));
    let _ = fixture.step(Event::PointerMove {
        at: Vec2::new(100.0, 100.0),
    });
    assert!(matches!(
        fixture.interaction.state(),
        DragState::DraggingWindow { .. }
    ));
    assert!(fixture.step(Event::Escape).is_empty());
    assert_eq!(fixture.interaction.state(), &DragState::Idle);

    assert!(fixture
        .interaction
        .begin_window_drag(floating, Vec2::new(5.0, 5.0)));
    let _ = fixture.step(Event::PointerMove {
        at: Vec2::new(100.0, 100.0),
    });
    assert!(fixture.step(Event::FocusLost).is_empty());
    assert_eq!(fixture.interaction.state(), &DragState::Idle);

    // 浮窗已失效时移动会干净地回到 Idle。
    assert!(fixture
        .interaction
        .begin_window_drag(floating, Vec2::new(5.0, 5.0)));
    fixture
        .space
        .set_close_policy(floating, ClosePolicy::Delete)
        .expect("set delete");
    fixture
        .space
        .close_floating(floating)
        .expect("destroy floating");
    let commands = fixture.step(Event::PointerMove {
        at: Vec2::new(100.0, 100.0),
    });
    assert!(commands.is_empty());
    assert_eq!(fixture.interaction.state(), &DragState::Idle);
}

#[test]
fn step_space_tab_drag_uses_cross_surface_targets() {
    let mut fixture = SpaceFixture::new();
    let floating = fixture.floating;
    let main_leaf = fixture.main_leaf;
    let main_tab = fixture
        .space
        .main()
        .leaf_tabs(main_leaf)
        .expect("main tabs")[0];

    // 在主面 tab 上按下：进入 Pending。
    let commands = fixture.step(Event::PointerDown {
        at: Vec2::new(20.0, 12.0),
        hit: PointerHit::Tab {
            leaf: main_leaf,
            tab: main_tab,
        },
    });
    assert!(commands.is_empty());
    assert!(matches!(
        fixture.interaction.state(),
        DragState::Pending { tab, .. } if *tab == main_tab
    ));

    // 拖动经过阈值并移到浮窗中心：命中浮窗。
    let floating_leaf = fixture
        .space
        .floating(floating)
        .expect("float")
        .tree()
        .root()
        .expect("float root");
    let commands = fixture.step(Event::PointerMove {
        at: Vec2::new(400.0, 300.0),
    });
    assert!(commands.is_empty());
    match fixture.interaction.state() {
        DragState::DraggingTab {
            surface_target,
            target,
            ..
        } => {
            assert_eq!(
                *surface_target,
                Some(SurfaceDropTarget::Floating {
                    surface: floating,
                    target: DropTarget::Append {
                        leaf: floating_leaf
                    }
                })
            );
            assert_eq!(*target, None, "跨面落点不写入单面 target");
        }
        other => panic!("expected DraggingTab, got {other:?}"),
    }

    // 移到主面之外：Float 落点。
    let outside = Vec2::new(-40.0, 50.0);
    let _ = fixture.step(Event::PointerMove { at: outside });
    match fixture.interaction.state() {
        DragState::DraggingTab { surface_target, .. } => {
            assert_eq!(
                *surface_target,
                Some(SurfaceDropTarget::Float { at: outside })
            );
        }
        other => panic!("expected DraggingTab, got {other:?}"),
    }

    let commands = fixture.step(Event::PointerUp { at: outside });
    assert_eq!(
        commands,
        vec![SpaceCommand::MoveTab {
            tab: main_tab,
            target: SurfaceDropTarget::Float { at: outside },
        }]
    );
    assert_eq!(fixture.interaction.state(), &DragState::Idle);

    // 点击主面 tab 直接抬起：产出 Main(Activate)。
    let commands = fixture.step(Event::PointerDown {
        at: Vec2::new(20.0, 12.0),
        hit: PointerHit::Tab {
            leaf: main_leaf,
            tab: main_tab,
        },
    });
    assert!(commands.is_empty());
    let commands = fixture.step(Event::PointerUp {
        at: Vec2::new(20.0, 12.0),
    });
    assert_eq!(
        commands,
        vec![SpaceCommand::Main(docking_interaction::Command::Activate {
            leaf: main_leaf,
            tab: main_tab
        })]
    );
}

// ---------------------------------------------------------------------------
// apply_space_command 分支
// ---------------------------------------------------------------------------

#[test]
fn float_tab_and_leaf_create_floating_surfaces() {
    let a = TabId::mint();
    let b = TabId::mint();
    let c = TabId::mint();
    let mut space = DockSpace::new(two_leaves(vec![a, b], vec![c]));
    let main_revision = space.main().revision();
    let leaf_left = space.main().find_tab(a).expect("a").0;

    let effect = apply_space_command(
        &mut space,
        SpaceCommand::FloatTab {
            tab: b,
            at: Vec2::new(310.0, 220.0),
            size: Vec2::new(260.0, 180.0),
        },
    )
    .expect("float tab");
    let first = match effect {
        SpaceApplyEffect::FloatingCreated { surface, tabs } => {
            assert_eq!(tabs, vec![b]);
            surface
        }
        other => panic!("expected FloatingCreated, got {other:?}"),
    };
    assert_eq!(space.main().leaf_tabs(leaf_left), Some(&[a][..]));
    assert_eq!(space.main().revision(), main_revision + 1);
    let window = space.floating(first).expect("first").window();
    assert_eq!(window.pos, Vec2::new(310.0, 220.0));
    assert_eq!(window.size, Vec2::new(260.0, 180.0));
    assert_eq!(window.z_order, 1);
    assert_eq!(space.focused(), Some(first));
    assert_ok(&space, "after float tab");

    let effect = apply_space_command(
        &mut space,
        SpaceCommand::FloatLeaf {
            leaf: leaf_left,
            at: Vec2::new(40.0, 60.0),
            size: Vec2::new(200.0, 160.0),
        },
    )
    .expect("float leaf");
    let second = match effect {
        SpaceApplyEffect::FloatingCreated { surface, tabs } => {
            assert_eq!(tabs, vec![a]);
            surface
        }
        other => panic!("expected FloatingCreated, got {other:?}"),
    };
    assert_ne!(first, second);
    assert_eq!(
        space.main().tab_count(),
        1,
        "主面只剩右叶子的 c，原左叶子已摘出"
    );
    assert_eq!(
        space.main().leaf_tabs(leaf_left),
        None,
        "摘出的叶子节点已释放"
    );
    assert_eq!(space.floating(second).expect("second").window().z_order, 2);
    assert_eq!(space.focused(), Some(second));
    assert_ok(&space, "after float leaf");
}

#[test]
fn float_tab_and_leaf_reject_invalid_input_atomically() {
    let a = TabId::mint();
    let b = TabId::mint();
    let mut space = DockSpace::new(two_leaves(vec![a], vec![b]));
    let before = signature(&space);

    // 非法几何（NaN 位置）由核心 tear_out 拒绝。
    let err = apply_space_command(
        &mut space,
        SpaceCommand::FloatTab {
            tab: a,
            at: Vec2::new(f32::NAN, 10.0),
            size: Vec2::new(100.0, 100.0),
        },
    )
    .expect_err("nan pos");
    assert!(matches!(
        err,
        SpaceApplyError::Surface(SurfaceError::InvalidGeometry { .. })
    ));
    assert_eq!(before, signature(&space));

    // tab 不存在。
    let missing = TabId::mint();
    let err = apply_space_command(
        &mut space,
        SpaceCommand::FloatTab {
            tab: missing,
            at: Vec2::ZERO,
            size: Vec2::new(100.0, 100.0),
        },
    )
    .expect_err("missing tab");
    assert_eq!(
        err,
        SpaceApplyError::Surface(SurfaceError::Tree(docking_core::TreeError::TabNotFound {
            tab: missing
        }))
    );
    assert_eq!(before, signature(&space));

    // FloatLeaf 传 split 节点。
    let split = space.main().root().expect("split root");
    let err = apply_space_command(
        &mut space,
        SpaceCommand::FloatLeaf {
            leaf: split,
            at: Vec2::ZERO,
            size: Vec2::new(100.0, 100.0),
        },
    )
    .expect_err("split leaf");
    assert_eq!(
        err,
        SpaceApplyError::Surface(SurfaceError::Tree(docking_core::TreeError::NotALeaf {
            node: split
        }))
    );
    assert_eq!(before, signature(&space));

    // FloatLeaf 传已释放的节点：在独立空间关掉唯一 tab 后使用旧叶子 id。
    let ghost_space = DockSpace::new(Tree::new_with_leaf(vec![TabId::mint()]).expect("leaf"));
    let mut ghost_space = ghost_space;
    let ghost_leaf = ghost_space.main().root().expect("root");
    let ghost_tab = ghost_space.main().leaf_tabs(ghost_leaf).expect("tabs")[0];
    apply_space_command(
        &mut ghost_space,
        SpaceCommand::Main(docking_interaction::Command::Close { tab: ghost_tab }),
    )
    .expect("close only tab");
    let ghost_before = signature(&ghost_space);
    let err = apply_space_command(
        &mut ghost_space,
        SpaceCommand::FloatLeaf {
            leaf: ghost_leaf,
            at: Vec2::ZERO,
            size: Vec2::new(100.0, 100.0),
        },
    )
    .expect_err("missing leaf");
    assert_eq!(
        err,
        SpaceApplyError::Surface(SurfaceError::Tree(docking_core::TreeError::NodeNotFound {
            node: ghost_leaf
        }))
    );
    assert_eq!(ghost_before, signature(&ghost_space));
    assert_eq!(before, signature(&space));
}

#[test]
fn dock_back_window_append_and_split_merge_and_destroy_source() {
    for target_kind in ["append", "split"] {
        let a = TabId::mint();
        let b = TabId::mint();
        let c = TabId::mint();
        let mut space = DockSpace::new(two_leaves(vec![a, c], vec![b]));
        let main_leaf = space.main().find_tab(b).expect("b").0;
        let floating = space
            .tear_out_tab(c, WindowState::default())
            .expect("tear out c");
        assert!(space.floating(floating).is_some());

        let target = if target_kind == "append" {
            SurfaceDropTarget::Main(DropTarget::Append { leaf: main_leaf })
        } else {
            SurfaceDropTarget::Main(DropTarget::SplitOf {
                leaf: main_leaf,
                side: Side::Right,
            })
        };
        let effect = apply_space_command(
            &mut space,
            SpaceCommand::DockBackWindow {
                surface: floating,
                target,
            },
        )
        .expect("dock back");
        match effect {
            SpaceApplyEffect::WindowDockedBack {
                surface,
                target_leaf,
            } => {
                assert_eq!(surface, floating);
                assert!(space.main().node(target_leaf).is_some());
                if target_kind == "append" {
                    assert_eq!(target_leaf, main_leaf);
                }
            }
            other => panic!("expected WindowDockedBack, got {other:?}"),
        }
        assert!(space.floating(floating).is_none(), "源浮窗外壳必须被销毁");
        assert_eq!(space.floating_count(), 0);
        assert_eq!(space.focused(), None);
        assert!(space.main().find_tab(c).is_some(), "tab 已迁回主树");
        assert_ok(&space, "after dock back");
    }
}

#[test]
fn dock_back_window_rejects_bad_targets_atomically() {
    let a = TabId::mint();
    let b = TabId::mint();
    let mut space = DockSpace::new(two_leaves(vec![a], vec![b]));
    let main_leaf = space.main().find_tab(a).expect("a").0;
    let floating = space
        .tear_out_tab(b, WindowState::default())
        .expect("tear out b");
    let before = signature(&space);

    for bad in [
        SurfaceDropTarget::Float { at: Vec2::ZERO },
        SurfaceDropTarget::Main(DropTarget::Window { at: Vec2::ZERO }),
    ] {
        let err = apply_space_command(
            &mut space,
            SpaceCommand::DockBackWindow {
                surface: floating,
                target: bad,
            },
        )
        .expect_err("invalid dock target");
        assert_eq!(err, SpaceApplyError::InvalidDockTarget { target: bad });
        assert_eq!(before, signature(&space));
    }

    // 向自身合并被核心拒绝（SelfDock）且空间不变。
    let self_dock = SurfaceDropTarget::Floating {
        surface: floating,
        target: DropTarget::Append { leaf: main_leaf },
    };
    let err = apply_space_command(
        &mut space,
        SpaceCommand::DockBackWindow {
            surface: floating,
            target: self_dock,
        },
    )
    .expect_err("self dock");
    assert_eq!(
        err,
        SpaceApplyError::Surface(SurfaceError::SelfDock { surface: floating })
    );
    assert_eq!(before, signature(&space));

    // 失效 / 不存在的浮窗。
    let stale = {
        let tmp = space
            .tear_out_tab(a, WindowState::default())
            .expect("tear out a");
        space
            .set_close_policy(tmp, ClosePolicy::Delete)
            .expect("delete policy");
        space.close_floating(tmp).expect("close tmp");
        tmp
    };
    let before = signature(&space);
    let err = apply_space_command(
        &mut space,
        SpaceCommand::DockBackWindow {
            surface: stale,
            target: SurfaceDropTarget::Main(DropTarget::Append { leaf: main_leaf }),
        },
    )
    .expect_err("stale surface");
    assert_eq!(
        err,
        SpaceApplyError::Surface(SurfaceError::SurfaceNotFound { surface: stale })
    );
    assert_eq!(before, signature(&space));

    // 目标叶子不是主面叶子（传 split 节点）：核心 ensure_main_leaf 拒绝且不改空间。
    let c = TabId::mint();
    let d = TabId::mint();
    let mut space3 = DockSpace::new({
        let mut tree = Tree::new_with_leaf(vec![a]).expect("leaf");
        let root = tree.root().expect("root");
        tree.split_leaf(root, Axis::Vertical, vec![c, d], false)
            .expect("split");
        tree
    });
    let split3 = space3.main().root().expect("split root");
    let float3 = space3
        .tear_out_tab(d, WindowState::default())
        .expect("tear out d");
    let before3 = signature(&space3);
    let err = apply_space_command(
        &mut space3,
        SpaceCommand::DockBackWindow {
            surface: float3,
            target: SurfaceDropTarget::Main(DropTarget::Append { leaf: split3 }),
        },
    )
    .expect_err("target split");
    assert_eq!(
        err,
        SpaceApplyError::Surface(SurfaceError::Tree(docking_core::TreeError::NotALeaf {
            node: split3
        }))
    );
    assert_eq!(before3, signature(&space3));
}

#[test]
fn close_floating_honours_all_close_policies() {
    // Hide：隐藏但保留槽位与内容。
    let a = TabId::mint();
    let b = TabId::mint();
    let mut hide_space = DockSpace::new(two_leaves(vec![a], vec![b]));
    let hide_surface = hide_space
        .tear_out_tab(b, WindowState::default())
        .expect("tear out b");
    let effect = apply_space_command(
        &mut hide_space,
        SpaceCommand::CloseFloating {
            surface: hide_surface,
        },
    )
    .expect("hide close");
    assert_eq!(
        effect,
        SpaceApplyEffect::FloatingClosed {
            surface: hide_surface,
            policy: ClosePolicy::Hide,
            destroyed: false,
        }
    );
    assert!(hide_space.floating(hide_surface).is_some());
    assert!(
        !hide_space
            .floating(hide_surface)
            .expect("still exists")
            .window()
            .visible
    );
    assert_eq!(hide_space.focused(), None);
    assert_ok(&hide_space, "after Hide close");

    // Detach：内容回停主面，外壳销毁。
    let c = TabId::mint();
    let d = TabId::mint();
    let mut detach_space = DockSpace::new(two_leaves(vec![c], vec![d]));
    let detach_surface = detach_space
        .tear_out_tab(d, WindowState::default())
        .expect("tear out d");
    detach_space
        .set_close_policy(detach_surface, ClosePolicy::Detach)
        .expect("set detach");
    let effect = apply_space_command(
        &mut detach_space,
        SpaceCommand::CloseFloating {
            surface: detach_surface,
        },
    )
    .expect("detach close");
    assert_eq!(
        effect,
        SpaceApplyEffect::FloatingClosed {
            surface: detach_surface,
            policy: ClosePolicy::Detach,
            destroyed: true,
        }
    );
    assert!(detach_space.floating(detach_surface).is_none());
    assert!(detach_space.main().find_tab(d).is_some());
    assert_ok(&detach_space, "after Detach close");

    // Delete：连同内容丢弃。
    let e = TabId::mint();
    let f = TabId::mint();
    let mut delete_space = DockSpace::new(two_leaves(vec![e], vec![f]));
    let delete_surface = delete_space
        .tear_out_tab(f, WindowState::default())
        .expect("tear out f");
    delete_space
        .set_close_policy(delete_surface, ClosePolicy::Delete)
        .expect("set delete");
    let effect = apply_space_command(
        &mut delete_space,
        SpaceCommand::CloseFloating {
            surface: delete_surface,
        },
    )
    .expect("delete close");
    assert_eq!(
        effect,
        SpaceApplyEffect::FloatingClosed {
            surface: delete_surface,
            policy: ClosePolicy::Delete,
            destroyed: true,
        }
    );
    assert!(delete_space.floating(delete_surface).is_none());
    assert!(delete_space.main().find_tab(f).is_none());
    assert!(all_tabs(&delete_space).iter().all(|tab| *tab != f));
    assert_ok(&delete_space, "after Delete close");

    // 关闭失败（失效 surface）保持空间不变。
    let before = signature(&delete_space);
    let err = apply_space_command(
        &mut delete_space,
        SpaceCommand::CloseFloating {
            surface: delete_surface,
        },
    )
    .expect_err("stale close");
    assert_eq!(
        err,
        SpaceApplyError::Surface(SurfaceError::SurfaceNotFound {
            surface: delete_surface
        })
    );
    assert_eq!(before, signature(&delete_space));
}

#[test]
fn bring_to_front_focus_geometry_policy_and_reopen() {
    let a = TabId::mint();
    let b = TabId::mint();
    let c = TabId::mint();
    let mut space = DockSpace::new(Tree::new_with_leaf(vec![a, b, c]).expect("leaf"));
    let first = space
        .tear_out_tab(a, WindowState::new(Vec2::ZERO, Vec2::new(200.0, 150.0)))
        .expect("first");
    let second = space
        .tear_out_tab(
            b,
            WindowState::new(Vec2::new(50.0, 50.0), Vec2::new(200.0, 150.0)),
        )
        .expect("second");

    assert_eq!(
        apply_space_command(&mut space, SpaceCommand::BringToFront { surface: first })
            .expect("bring"),
        SpaceApplyEffect::FocusChanged {
            focused: Some(first)
        }
    );
    assert_eq!(space.focused(), Some(first));
    assert!(space.is_in_front_of(first, second));
    assert!(space.floating(first).expect("first").window().z_order > 2);

    assert_eq!(
        apply_space_command(&mut space, SpaceCommand::FocusMain).expect("focus main"),
        SpaceApplyEffect::FocusChanged { focused: None }
    );
    assert_eq!(space.focused(), None);

    assert_eq!(
        apply_space_command(
            &mut space,
            SpaceCommand::SetWindowGeometry {
                surface: second,
                pos: Vec2::new(120.0, 140.0),
                size: Vec2::new(320.0, 210.0),
            }
        )
        .expect("geometry"),
        SpaceApplyEffect::Updated
    );
    let window = space.floating(second).expect("second").window();
    assert_eq!(window.pos, Vec2::new(120.0, 140.0));
    assert_eq!(window.size, Vec2::new(320.0, 210.0));

    // 非法几何被拒绝且状态不变。
    let before = signature(&space);
    let err = apply_space_command(
        &mut space,
        SpaceCommand::SetWindowGeometry {
            surface: second,
            pos: Vec2::ZERO,
            size: Vec2::new(-1.0, 10.0),
        },
    )
    .expect_err("negative size");
    assert!(matches!(
        err,
        SpaceApplyError::Surface(SurfaceError::InvalidGeometry { .. })
    ));
    assert_eq!(before, signature(&space));

    assert_eq!(
        apply_space_command(
            &mut space,
            SpaceCommand::SetClosePolicy {
                surface: second,
                policy: ClosePolicy::Detach,
            }
        )
        .expect("set policy"),
        SpaceApplyEffect::Updated
    );
    assert_eq!(
        space
            .floating(second)
            .expect("second")
            .window()
            .close_policy,
        ClosePolicy::Detach
    );

    assert_eq!(
        apply_space_command(
            &mut space,
            SpaceCommand::SetMinimized {
                surface: second,
                minimized: true,
            }
        )
        .expect("minimize"),
        SpaceApplyEffect::Updated
    );
    assert!(space.floating(second).expect("second").window().minimized);

    // Hide 后 reopen：恢复可见、置顶并聚焦。
    apply_space_command(&mut space, SpaceCommand::CloseFloating { surface: first })
        .expect("hide first");
    let before_z = space.floating(first).expect("first").window().z_order;
    assert_eq!(
        apply_space_command(&mut space, SpaceCommand::ReopenFloating { surface: first })
            .expect("reopen"),
        SpaceApplyEffect::FloatingReopened { surface: first }
    );
    let window = space.floating(first).expect("first").window();
    assert!(window.visible);
    assert!(window.z_order > before_z);
    assert_eq!(space.focused(), Some(first));
    assert_ok(&space, "after misc commands");
}

#[test]
fn move_tab_covers_main_float_and_single_tab_floating() {
    let a = TabId::mint();
    let b = TabId::mint();
    let c = TabId::mint();
    let mut space = DockSpace::new(two_leaves(vec![a], vec![b, c]));
    let left = space.main().find_tab(a).expect("a").0;
    let right = space.main().find_tab(b).expect("b").0;

    // 主面内移动：Append。
    let effect = apply_space_command(
        &mut space,
        SpaceCommand::MoveTab {
            tab: a,
            target: SurfaceDropTarget::Main(DropTarget::Append { leaf: right }),
        },
    )
    .expect("main append");
    assert_eq!(effect, SpaceApplyEffect::Main(ApplyEffect::Applied));
    assert_eq!(space.main().leaf_tabs(right), Some(&[b, c, a][..]));
    assert!(space.main().node(left).is_none());
    assert_ok(&space, "after main move");

    // 主面内移动：SplitOf。
    let effect = apply_space_command(
        &mut space,
        SpaceCommand::MoveTab {
            tab: c,
            target: SurfaceDropTarget::Main(DropTarget::SplitOf {
                leaf: right,
                side: Side::Top,
            }),
        },
    )
    .expect("main split");
    assert_eq!(effect, SpaceApplyEffect::Main(ApplyEffect::Applied));
    assert_ok(&space, "after main split");

    // 浮出为新窗。
    let effect = apply_space_command(
        &mut space,
        SpaceCommand::MoveTab {
            tab: a,
            target: SurfaceDropTarget::Float {
                at: Vec2::new(300.0, 200.0),
            },
        },
    )
    .expect("float via move");
    let floating = match effect {
        SpaceApplyEffect::FloatingCreated { surface, tabs } => {
            assert_eq!(tabs, vec![a]);
            surface
        }
        other => panic!("expected FloatingCreated, got {other:?}"),
    };
    assert!(space.main().find_tab(a).is_none());
    assert_ok(&space, "after float via move");

    // 单 tab 浮窗回停主面：MoveTab 以主面叶子为目标。
    let target_leaf = space.main().find_tab(b).expect("main leaf b").0;
    let effect = apply_space_command(
        &mut space,
        SpaceCommand::MoveTab {
            tab: a,
            target: SurfaceDropTarget::Main(DropTarget::Append { leaf: target_leaf }),
        },
    )
    .expect("single tab floating dock back");
    assert!(
        matches!(effect, SpaceApplyEffect::WindowDockedBack { surface, .. } if surface == floating)
    );
    assert!(space.floating(floating).is_none());
    assert!(space.main().find_tab(a).is_some());
    assert_ok(&space, "after single tab dock back");

    // 主面 tab 并入已有浮窗：Stage 2 起跨浮窗互合并打通。
    let big = space
        .tear_out_tab(a, WindowState::default())
        .expect("tear out a");
    let big_leaf = space
        .floating(big)
        .expect("big")
        .tree()
        .root()
        .expect("root");
    let main_tab = b;
    let effect = apply_space_command(
        &mut space,
        SpaceCommand::MoveTab {
            tab: main_tab,
            target: SurfaceDropTarget::Floating {
                surface: big,
                target: DropTarget::Append { leaf: big_leaf },
            },
        },
    )
    .expect("main tab into existing floating");
    assert_eq!(effect, SpaceApplyEffect::Updated);
    assert!(space
        .floating(big)
        .expect("big")
        .tree()
        .find_tab(main_tab)
        .is_some());
    assert!(space.main().find_tab(main_tab).is_none());
    assert_ok(&space, "after main tab into floating");

    // 不存在的 tab：TabNotFound。
    let missing = TabId::mint();
    let err = apply_space_command(
        &mut space,
        SpaceCommand::MoveTab {
            tab: missing,
            target: SurfaceDropTarget::Float { at: Vec2::ZERO },
        },
    )
    .expect_err("missing tab");
    assert_eq!(
        err,
        SpaceApplyError::Surface(SurfaceError::Tree(docking_core::TreeError::TabNotFound {
            tab: missing
        }))
    );

    // 主面命令失败包装成 SpaceApplyError::Command。
    let err = apply_space_command(
        &mut space,
        SpaceCommand::Main(docking_interaction::Command::Close { tab: missing }),
    )
    .expect_err("missing close");
    assert_eq!(
        err,
        SpaceApplyError::Command(ApplyError::Tree(docking_core::TreeError::TabNotFound {
            tab: missing
        }))
    );
}

#[test]
fn main_space_command_rejects_detaching_single_tree_commands_atomically() {
    let a = TabId::mint();
    let b = TabId::mint();
    let mut space = DockSpace::new(two_leaves(vec![a], vec![b]));
    let left = space.main().find_tab(a).expect("a").0;
    let before = signature(&space);

    let float = docking_interaction::Command::Float {
        leaf: left,
        at: Vec2::new(10.0, 20.0),
    };
    let err = apply_space_command(&mut space, SpaceCommand::Main(float))
        .expect_err("Main(Float) must be rejected in multi-surface mode");
    assert_eq!(
        err,
        SpaceApplyError::UnsupportedMainCommand { command: float }
    );
    assert_eq!(before, signature(&space));

    let move_window = docking_interaction::Command::Move {
        tab: a,
        target: DropTarget::Window {
            at: Vec2::new(30.0, 40.0),
        },
    };
    let err = apply_space_command(&mut space, SpaceCommand::Main(move_window))
        .expect_err("Main(Move -> Window) must be rejected");
    assert_eq!(
        err,
        SpaceApplyError::UnsupportedMainCommand {
            command: move_window
        }
    );
    assert_eq!(before, signature(&space));
    assert!(space.floating_count() == 0);
}

#[test]
fn apply_space_commands_runs_in_order_and_stops_at_error() {
    let a = TabId::mint();
    let b = TabId::mint();
    let c = TabId::mint();
    let mut space = DockSpace::new(Tree::new_with_leaf(vec![a, b, c]).expect("leaf"));

    let effects = apply_space_commands(
        &mut space,
        &[
            SpaceCommand::FloatTab {
                tab: b,
                at: Vec2::new(100.0, 100.0),
                size: Vec2::new(240.0, 160.0),
            },
            SpaceCommand::FocusMain,
        ],
    )
    .expect("batch succeeds");
    let created = match &effects[0] {
        SpaceApplyEffect::FloatingCreated { surface, tabs } => {
            assert_eq!(tabs, &vec![b]);
            *surface
        }
        other => panic!("expected FloatingCreated, got {other:?}"),
    };
    assert_eq!(effects[1], SpaceApplyEffect::FocusChanged { focused: None });
    assert_eq!(floating_ids(&space), vec![created]);

    // 在同一个空间里创建并 Delete 掉另一个浮窗，得到必然失效的 SurfaceId。
    let stale = match apply_space_command(
        &mut space,
        SpaceCommand::FloatTab {
            tab: c,
            at: Vec2::new(300.0, 150.0),
            size: Vec2::new(200.0, 120.0),
        },
    )
    .expect("second float")
    {
        SpaceApplyEffect::FloatingCreated { surface, .. } => surface,
        other => panic!("expected FloatingCreated, got {other:?}"),
    };
    apply_space_command(
        &mut space,
        SpaceCommand::SetClosePolicy {
            surface: stale,
            policy: ClosePolicy::Delete,
        },
    )
    .expect("set delete");
    apply_space_command(&mut space, SpaceCommand::CloseFloating { surface: stale })
        .expect("destroy stale");

    let before = signature(&space);
    let err = apply_space_commands(
        &mut space,
        &[
            SpaceCommand::SetMinimized {
                surface: created,
                minimized: true,
            },
            SpaceCommand::CloseFloating { surface: stale },
            SpaceCommand::FocusMain,
        ],
    )
    .expect_err("second fails");
    assert!(matches!(
        err,
        SpaceApplyError::Surface(SurfaceError::SurfaceNotFound { .. })
    ));
    // 第一条已生效（minimized=true），第二条失败后第三条不执行。
    assert!(
        space
            .floating(created)
            .expect("floating")
            .window()
            .minimized
    );
    assert_ne!(before, signature(&space));
    assert_eq!(
        apply_space_commands(&mut space, &[]).expect("empty"),
        Vec::new()
    );
    assert_ok(&space, "after batch");
}

// ---------------------------------------------------------------------------
// 2000 步 LCG 随机跨窗操作
// ---------------------------------------------------------------------------

struct Lcg(u64);

impl Lcg {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u32(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 32) as u32
    }

    fn below(&mut self, bound: usize) -> usize {
        if bound == 0 {
            0
        } else {
            (self.next_u32() as usize) % bound
        }
    }

    fn unit(&mut self) -> f32 {
        (self.next_u32() as f32) / (u32::MAX as f32)
    }

    fn pos(&mut self) -> Vec2 {
        Vec2::new(self.unit() * 700.0, self.unit() * 500.0)
    }

    fn size(&mut self) -> Vec2 {
        Vec2::new(120.0 + self.unit() * 260.0, 100.0 + self.unit() * 200.0)
    }
}

fn random_side(rng: &mut Lcg) -> Side {
    match rng.below(4) {
        0 => Side::Top,
        1 => Side::Bottom,
        2 => Side::Left,
        _ => Side::Right,
    }
}

fn random_policy(rng: &mut Lcg) -> ClosePolicy {
    match rng.below(3) {
        0 => ClosePolicy::Hide,
        1 => ClosePolicy::Detach,
        _ => ClosePolicy::Delete,
    }
}

#[test]
fn lcg_2000_steps_cross_surface_operations_keep_space_valid() {
    // 固定种子（手写 LCG，不引 rand）。
    const SEED: u64 = 0x5EED_F10A_0000_0002;
    const STEPS: usize = 2000;

    let tabs = [TabId::mint(), TabId::mint(), TabId::mint(), TabId::mint()];
    let mut space = DockSpace::new(two_leaves(vec![tabs[0], tabs[1]], vec![tabs[2], tabs[3]]));
    let mut rng = Lcg::new(SEED);
    let mut applied = 0usize;
    let mut rejected = 0usize;
    let mut policies_seen = [0usize; 3];

    for step in 0..STEPS {
        let before = signature(&space);
        let all = all_tabs(&space);
        let floats = floating_ids(&space);
        let leaves = main_leaves(&space);
        let main_tabs: Vec<TabId> = leaves
            .iter()
            .flat_map(|leaf| {
                space
                    .main()
                    .leaf_tabs(*leaf)
                    .map(|tabs| tabs.to_vec())
                    .unwrap_or_default()
            })
            .collect();

        let command = match rng.below(14) {
            0 | 1 => {
                if all.is_empty() {
                    SpaceCommand::FocusMain
                } else {
                    let tab = all[rng.below(all.len())];
                    SpaceCommand::FloatTab {
                        tab,
                        at: rng.pos(),
                        size: rng.size(),
                    }
                }
            }
            2 => {
                if leaves.is_empty() {
                    SpaceCommand::FocusMain
                } else {
                    let leaf = leaves[rng.below(leaves.len())];
                    SpaceCommand::FloatLeaf {
                        leaf,
                        at: rng.pos(),
                        size: rng.size(),
                    }
                }
            }
            3 => {
                // 非法几何路径：NaN 位置（即使 tab 不存在也会因几何校验先行失败）。
                let tab = all.first().copied().unwrap_or_else(TabId::mint);
                SpaceCommand::FloatTab {
                    tab,
                    at: Vec2::new(f32::NAN, 0.0),
                    size: rng.size(),
                }
            }
            4 | 5 => {
                if floats.is_empty() || leaves.is_empty() {
                    SpaceCommand::FocusMain
                } else {
                    let surface = floats[rng.below(floats.len())];
                    let leaf = leaves[rng.below(leaves.len())];
                    let target = if rng.below(2) == 0 {
                        SurfaceDropTarget::Main(DropTarget::Append { leaf })
                    } else {
                        SurfaceDropTarget::Main(DropTarget::SplitOf {
                            leaf,
                            side: random_side(&mut rng),
                        })
                    };
                    SpaceCommand::DockBackWindow { surface, target }
                }
            }
            6 => {
                if floats.is_empty() {
                    SpaceCommand::FocusMain
                } else {
                    let surface = floats[rng.below(floats.len())];
                    SpaceCommand::CloseFloating { surface }
                }
            }
            7 => {
                if floats.is_empty() {
                    SpaceCommand::FocusMain
                } else {
                    let surface = floats[rng.below(floats.len())];
                    SpaceCommand::SetClosePolicy {
                        surface,
                        policy: random_policy(&mut rng),
                    }
                }
            }
            8 => {
                if floats.is_empty() {
                    SpaceCommand::FloatTab {
                        tab: TabId::mint(),
                        at: rng.pos(),
                        size: rng.size(),
                    }
                } else {
                    let surface = floats[rng.below(floats.len())];
                    SpaceCommand::BringToFront { surface }
                }
            }
            9 => {
                if floats.is_empty() {
                    SpaceCommand::FocusMain
                } else {
                    let surface = floats[rng.below(floats.len())];
                    let invalid = rng.below(6) == 0;
                    let (pos, size) = if invalid {
                        (Vec2::new(10.0, 10.0), Vec2::new(-4.0, 30.0))
                    } else {
                        (rng.pos(), rng.size())
                    };
                    SpaceCommand::SetWindowGeometry { surface, pos, size }
                }
            }
            10 => {
                if floats.is_empty() {
                    SpaceCommand::FocusMain
                } else {
                    let surface = floats[rng.below(floats.len())];
                    if rng.below(2) == 0 {
                        SpaceCommand::ReopenFloating { surface }
                    } else {
                        SpaceCommand::SetMinimized {
                            surface,
                            minimized: rng.below(2) == 0,
                        }
                    }
                }
            }
            11 => {
                if main_tabs.is_empty() || leaves.is_empty() {
                    SpaceCommand::FocusMain
                } else {
                    let tab = main_tabs[rng.below(main_tabs.len())];
                    let leaf = leaves[rng.below(leaves.len())];
                    let target = match rng.below(4) {
                        0 => SurfaceDropTarget::Main(DropTarget::Append { leaf }),
                        1 => SurfaceDropTarget::Main(DropTarget::SplitOf {
                            leaf,
                            side: random_side(&mut rng),
                        }),
                        2 => SurfaceDropTarget::Float { at: rng.pos() },
                        _ => {
                            if floats.is_empty() {
                                SurfaceDropTarget::Float { at: rng.pos() }
                            } else {
                                SurfaceDropTarget::Floating {
                                    surface: floats[rng.below(floats.len())],
                                    target: DropTarget::Append { leaf },
                                }
                            }
                        }
                    };
                    SpaceCommand::MoveTab { tab, target }
                }
            }
            12 => {
                if floats.is_empty() {
                    SpaceCommand::FocusMain
                } else {
                    let surface = floats[rng.below(floats.len())];
                    SpaceCommand::DockBackWindow {
                        surface,
                        target: SurfaceDropTarget::Float { at: rng.pos() },
                    }
                }
            }
            _ => {
                if all.is_empty() {
                    SpaceCommand::FocusMain
                } else {
                    let tab = all[rng.below(all.len())];
                    SpaceCommand::Main(docking_interaction::Command::Close { tab })
                }
            }
        };

        match apply_space_command(&mut space, command) {
            Ok(effect) => {
                applied += 1;
                if let SpaceApplyEffect::FloatingClosed { policy, .. } = effect {
                    let slot = match policy {
                        ClosePolicy::Hide => 0,
                        ClosePolicy::Detach => 1,
                        ClosePolicy::Delete => 2,
                    };
                    policies_seen[slot] += 1;
                }
                assert!(
                    space.validate_all().is_ok(),
                    "step {step}: 命令 {command:?} 成功后空间不变量被破坏: {:?}",
                    space.validate_all()
                );
            }
            Err(error) => {
                rejected += 1;
                assert_eq!(
                    before,
                    signature(&space),
                    "step {step}: 失败命令 {command:?} ({error}) 不应修改空间"
                );
            }
        }
    }

    assert!(applied > 0, "随机序列应至少成功执行一些命令");
    assert!(rejected > 0, "随机序列应覆盖失败原子性路径");
    assert_details(&policies_seen);
    assert!(space.validate_all().is_ok());
}

fn assert_details(policies_seen: &[usize; 3]) {
    // 3 种 ClosePolicy 都应被实际执行到（Detach 需要主面存在；随机序列会覆盖）。
    assert!(
        policies_seen.iter().all(|count| *count > 0),
        "三种 ClosePolicy 都应被执行到，实际 {policies_seen:?}"
    );
}
