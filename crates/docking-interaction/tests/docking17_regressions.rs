//! 交互层回归：浮窗内标签页点击不产出主树 Activate，拖起后可产出
//! 跨 surface 的 MoveTab（回停主面 / 再浮出）。

use docking_core::{
    project, Axis, DockSpace, Rect, Style, SurfaceId, TabId, Tree, Vec2, WindowState,
};
use docking_interaction::{
    compass::leaf_frame, compass_geometry, hit_test_surfaces_excluding_with_compass,
    hit_test_with_compass, CompassMetrics, CompassOption, Config, DragState, DropTarget, Event,
    FloatingSurfaceView, HitConfig, Interaction, MainSurfaceView, PointerHit, SpaceCommand,
    SpaceScene, SurfaceDropTarget,
};

const WIDTH: f32 = 800.0;
const HEIGHT: f32 = 600.0;

fn two_leaves(left: Vec<TabId>, right: Vec<TabId>) -> Tree {
    let mut tree = Tree::new_with_leaf(left).expect("left leaf");
    let root = tree.root().expect("root");
    tree.split_leaf(root, Axis::Horizontal, right, false)
        .expect("split");
    tree
}

struct Fixture {
    space: DockSpace,
    floating: SurfaceId,
    floating_layout: docking_core::Layout,
    main_layout: docking_core::Layout,
    main_leaf: docking_core::NodeId,
}

impl Fixture {
    fn new() -> Self {
        let (a, b, c) = (TabId::mint(), TabId::mint(), TabId::mint());
        let mut space = DockSpace::new(two_leaves(vec![a], vec![b, c]));
        let floating = space
            .tear_out_tab(
                c,
                WindowState::new(Vec2::new(300.0, 180.0), Vec2::new(280.0, 180.0)),
            )
            .expect("tear out c");
        let main_leaf = space.main().find_tab(a).expect("left leaf").0;
        let style = Style::default();
        let main_layout = project(
            space.main(),
            Rect::from_min_max(Vec2::ZERO, Vec2::new(WIDTH, HEIGHT)),
            &style,
        );
        let floating_layout = project(
            space.floating(floating).expect("floating").tree(),
            Rect::from_origin_size(Vec2::new(300.0, 180.0), Vec2::new(280.0, 180.0)),
            &style,
        );
        Self {
            space,
            floating,
            floating_layout,
            main_layout,
            main_leaf,
        }
    }

    fn step(&mut self, interaction: &mut Interaction, event: Event) -> Vec<SpaceCommand> {
        let layouts = [(self.floating, self.floating_layout.clone())];
        let floating_views: Vec<FloatingSurfaceView<'_>> = layouts
            .iter()
            .filter_map(|(id, layout)| {
                self.space
                    .floating(*id)
                    .map(|surface| FloatingSurfaceView::new(*id, surface.tree(), layout))
            })
            .collect();
        let scene = SpaceScene::new(
            &self.space,
            &self.main_layout,
            self.space.main(),
            &floating_views,
        );
        interaction.step_space(event, &scene)
    }
}

fn edge_band_config() -> Config {
    Config {
        hit: HitConfig {
            mode: docking_interaction::DropOverlayMode::EdgeBand,
            ..HitConfig::default()
        },
        ..Config::default()
    }
}

#[test]
fn floating_tab_click_does_not_emit_main_activate() {
    let mut fixture = Fixture::new();
    let mut interaction = Interaction::new(edge_band_config());
    let floating_tree = fixture
        .space
        .floating(fixture.floating)
        .expect("floating")
        .tree();
    let leaf = floating_tree.root().expect("floating root");
    let tab = floating_tree.leaf_tabs(leaf).expect("tabs")[0];

    let down = fixture.step(
        &mut interaction,
        Event::PointerDown {
            at: Vec2::new(320.0, 200.0),
            hit: PointerHit::Tab { leaf, tab },
        },
    );
    assert!(down.is_empty());
    assert!(matches!(
        interaction.state(),
        DragState::Pending { tab: pending, .. } if *pending == tab
    ));
    let up = fixture.step(
        &mut interaction,
        Event::PointerUp {
            at: Vec2::new(320.0, 200.0),
        },
    );
    assert!(
        !matches!(up.as_slice(), [SpaceCommand::Main(_)]),
        "浮窗 tab 原地点击不得产出会打到主树的 Activate: {up:?}"
    );
    assert_eq!(
        up,
        vec![SpaceCommand::ActivateInFloating {
            surface: fixture.floating,
            leaf,
            tab,
        }]
    );
    assert_eq!(interaction.state(), &DragState::Idle);
}

#[test]
fn floating_tab_drag_emits_cross_surface_move_for_main_and_float() {
    let mut fixture = Fixture::new();
    let mut interaction = Interaction::new(edge_band_config());
    let floating_tree = fixture
        .space
        .floating(fixture.floating)
        .expect("floating")
        .tree();
    let leaf = floating_tree.root().expect("floating root");
    let tab = floating_tree.leaf_tabs(leaf).expect("tabs")[0];
    let center = Vec2::new(100.0, 300.0);

    let _ = fixture.step(
        &mut interaction,
        Event::PointerDown {
            at: Vec2::new(320.0, 200.0),
            hit: PointerHit::Tab { leaf, tab },
        },
    );
    assert!(fixture
        .step(&mut interaction, Event::PointerMove { at: center })
        .is_empty());
    assert!(matches!(
        interaction.state(),
        DragState::DraggingTab {
            tab: dragged,
            surface_target: Some(SurfaceDropTarget::Main(DropTarget::Append { leaf: target })),
            ..
        } if *dragged == tab && *target == fixture.main_leaf
    ));
    let commands = fixture.step(&mut interaction, Event::PointerUp { at: center });
    assert_eq!(
        commands,
        vec![SpaceCommand::MoveTab {
            tab,
            target: SurfaceDropTarget::Main(DropTarget::Append {
                leaf: fixture.main_leaf
            }),
        }]
    );
    assert_eq!(interaction.state(), &DragState::Idle);

    // 再拖出到所有 surface 之外：产出 Float 落点，供上层拆成新浮窗。
    let _ = fixture.step(
        &mut interaction,
        Event::PointerDown {
            at: Vec2::new(320.0, 200.0),
            hit: PointerHit::Tab { leaf, tab },
        },
    );
    let outside = Vec2::new(-40.0, 120.0);
    let _ = fixture.step(&mut interaction, Event::PointerMove { at: outside });
    let commands = fixture.step(&mut interaction, Event::PointerUp { at: outside });
    assert_eq!(
        commands,
        vec![SpaceCommand::MoveTab {
            tab,
            target: SurfaceDropTarget::Float { at: outside },
        }]
    );
}

fn rect_center(rect: Rect) -> Vec2 {
    Vec2::new(
        (rect.min.x + rect.max.x) * 0.5,
        (rect.min.y + rect.max.y) * 0.5,
    )
}

#[test]
fn compass_indicator_centers_map_to_all_drop_targets_on_main_and_floating() {
    let metrics = CompassMetrics::default();
    let style = Style::default();
    let (a, b) = (TabId::mint(), TabId::mint());
    let tree = two_leaves(vec![a], vec![b]);
    let layout = project(
        &tree,
        Rect::from_min_max(Vec2::ZERO, Vec2::new(WIDTH, HEIGHT)),
        &style,
    );
    let leaf = tree.find_tab(b).expect("right leaf").0;
    let frame = leaf_frame(&layout, leaf).expect("right frame");
    let geometry = compass_geometry(frame, metrics);
    for option in CompassOption::ALL {
        let point = rect_center(geometry.rect(option));
        assert_eq!(
            hit_test_with_compass(point, &layout, &tree, &HitConfig::default(), metrics),
            Some(option.drop_target(leaf)),
            "主面罗盘 {option:?} 指示器中心 {point:?} 应命中对应落点"
        );
    }

    let fixture = Fixture::new();
    let floating_leaf = fixture
        .space
        .floating(fixture.floating)
        .expect("floating")
        .tree()
        .root()
        .expect("floating root");
    let frame = leaf_frame(&fixture.floating_layout, floating_leaf).expect("floating frame");
    let geometry = compass_geometry(frame, metrics);
    let views = [FloatingSurfaceView::new(
        fixture.floating,
        fixture
            .space
            .floating(fixture.floating)
            .expect("floating")
            .tree(),
        &fixture.floating_layout,
    )];
    let main_view = MainSurfaceView {
        tree: fixture.space.main(),
        layout: &fixture.main_layout,
    };
    for option in CompassOption::ALL {
        let point = rect_center(geometry.rect(option));
        assert_eq!(
            hit_test_surfaces_excluding_with_compass(
                point,
                &fixture.space,
                &main_view,
                &views,
                &HitConfig::default(),
                metrics,
                None,
            ),
            Some(SurfaceDropTarget::Floating {
                surface: fixture.floating,
                target: option.drop_target(floating_leaf),
            }),
            "浮窗罗盘 {option:?} 指示器中心 {point:?} 应命中对应落点"
        );
    }
}
