//! QA 独立回归（交互层）：
//! 浮窗 tab 点击不污染 `pending_surface` / 不产出主树 Activate；单 tab 浮窗 tab
//! 以 SplitOf 回停主面产出新叶子；并固定当前核心 API 限制下跨已有浮窗 / 多 tab
//! 浮窗摘出的失败原子性（供验收缺口记录，不改变核心）。

use docking_core::{
    project, Axis, DockSpace, Layout, NodeId, Rect, Style, SurfaceId, TabId, Tree, Vec2,
    WindowState,
};
use docking_interaction::{
    apply_space_command, Config, DragState, DropOverlayMode, DropTarget, Event,
    FloatingSurfaceView, HitConfig, Interaction, PointerHit, SpaceApplyEffect, SpaceApplyError,
    SpaceCommand, SpaceScene, SurfaceDropTarget,
};

fn edge_band_config() -> Config {
    Config {
        hit: HitConfig {
            mode: DropOverlayMode::EdgeBand,
            ..HitConfig::default()
        },
        ..Config::default()
    }
}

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
    floating_layout: Layout,
    main_layout: Layout,
    main_leaf: NodeId,
    floating_leaf: NodeId,
}

impl Fixture {
    fn single_tab_floating() -> Self {
        let (a, b, c) = (TabId::mint(), TabId::mint(), TabId::mint());
        let mut space = DockSpace::new(two_leaves(vec![a], vec![b, c]));
        let window = WindowState::new(Vec2::new(300.0, 180.0), Vec2::new(280.0, 180.0));
        let floating = space.tear_out_tab(c, window).expect("tear out c");
        let main_leaf = space.main().find_tab(a).expect("left leaf").0;
        let style = Style::default();
        let main_layout = project(
            space.main(),
            Rect::from_min_max(Vec2::ZERO, Vec2::new(WIDTH, HEIGHT)),
            &style,
        );
        let floating_layout = project(
            space.floating(floating).expect("floating").tree(),
            Rect::from_origin_size(window.pos, window.size),
            &style,
        );
        let floating_leaf = space
            .floating(floating)
            .expect("floating")
            .tree()
            .root()
            .expect("floating root");
        Self {
            space,
            floating,
            floating_layout,
            main_layout,
            main_leaf,
            floating_leaf,
        }
    }

    fn multi_tab_floating() -> Self {
        let (a, b, c) = (TabId::mint(), TabId::mint(), TabId::mint());
        let tree = two_leaves(vec![a], vec![b, c]);
        let right_leaf = tree.find_tab(b).expect("right leaf").0;
        let mut space = DockSpace::new(tree);
        let window = WindowState::new(Vec2::new(300.0, 180.0), Vec2::new(280.0, 180.0));
        let floating = space
            .tear_out_leaf(right_leaf, window)
            .expect("tear out leaf");
        let main_leaf = space.main().find_tab(a).expect("left leaf").0;
        let style = Style::default();
        let main_layout = project(
            space.main(),
            Rect::from_min_max(Vec2::ZERO, Vec2::new(WIDTH, HEIGHT)),
            &style,
        );
        let floating_layout = project(
            space.floating(floating).expect("floating").tree(),
            Rect::from_origin_size(window.pos, window.size),
            &style,
        );
        let floating_leaf = space
            .floating(floating)
            .expect("floating")
            .tree()
            .root()
            .expect("floating root");
        Self {
            space,
            floating,
            floating_layout,
            main_layout,
            main_leaf,
            floating_leaf,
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

#[test]
fn qa_pending_surface_does_not_leak_from_floating_click_to_main_click() {
    let mut fixture = Fixture::single_tab_floating();
    let mut interaction = Interaction::new(edge_band_config());
    let floating_tab = fixture
        .space
        .floating(fixture.floating)
        .expect("floating")
        .tree()
        .leaf_tabs(fixture.floating_leaf)
        .expect("tabs")[0];
    let main_tab = fixture
        .space
        .main()
        .leaf_tabs(fixture.main_leaf)
        .expect("main tabs")[0];

    // 点击浮窗 tab：不产出会打到主树的 Activate。
    let _ = fixture.step(
        &mut interaction,
        Event::PointerDown {
            at: Vec2::new(320.0, 200.0),
            hit: PointerHit::Tab {
                leaf: fixture.floating_leaf,
                tab: floating_tab,
            },
        },
    );
    let commands = fixture.step(
        &mut interaction,
        Event::PointerUp {
            at: Vec2::new(320.0, 200.0),
        },
    );
    assert_eq!(
        commands,
        vec![SpaceCommand::ActivateInFloating {
            surface: fixture.floating,
            leaf: fixture.floating_leaf,
            tab: floating_tab,
        }],
        "浮窗 tab 点击只产出浮窗内激活，不得打到主树"
    );
    assert_eq!(interaction.state(), &DragState::Idle);

    // 紧接着点击主面 tab：必须正常产出主树 Activate（pending_surface 已清空）。
    let _ = fixture.step(
        &mut interaction,
        Event::PointerDown {
            at: Vec2::new(120.0, 300.0),
            hit: PointerHit::Tab {
                leaf: fixture.main_leaf,
                tab: main_tab,
            },
        },
    );
    let commands = fixture.step(
        &mut interaction,
        Event::PointerUp {
            at: Vec2::new(120.0, 300.0),
        },
    );
    assert_eq!(
        commands,
        vec![SpaceCommand::Main(docking_interaction::Command::Activate {
            leaf: fixture.main_leaf,
            tab: main_tab,
        })]
    );
    assert_eq!(interaction.state(), &DragState::Idle);
}

#[test]
fn qa_single_tab_floating_split_to_main_creates_new_leaf() {
    let mut fixture = Fixture::single_tab_floating();
    let mut interaction = Interaction::new(edge_band_config());
    let tab = fixture
        .space
        .floating(fixture.floating)
        .expect("floating")
        .tree()
        .leaf_tabs(fixture.floating_leaf)
        .expect("tabs")[0];
    let left_rect = fixture
        .main_layout
        .rect_of(fixture.main_leaf)
        .expect("left rect");
    let top_edge = Vec2::new(
        (left_rect.min.x + left_rect.max.x) * 0.5,
        left_rect.min.y + 2.0,
    );

    let _ = fixture.step(
        &mut interaction,
        Event::PointerDown {
            at: Vec2::new(320.0, 200.0),
            hit: PointerHit::Tab {
                leaf: fixture.floating_leaf,
                tab,
            },
        },
    );
    let _ = fixture.step(&mut interaction, Event::PointerMove { at: top_edge });
    assert!(matches!(
        interaction.state(),
        DragState::DraggingTab {
            tab: dragged,
            surface_target: Some(SurfaceDropTarget::Main(DropTarget::SplitOf {
                leaf,
                side: docking_interaction::Side::Top,
            })),
            ..
        } if *dragged == tab && *leaf == fixture.main_leaf
    ));
    let commands = fixture.step(&mut interaction, Event::PointerUp { at: top_edge });
    assert_eq!(
        commands,
        vec![SpaceCommand::MoveTab {
            tab,
            target: SurfaceDropTarget::Main(DropTarget::SplitOf {
                leaf: fixture.main_leaf,
                side: docking_interaction::Side::Top,
            }),
        }]
    );
    assert_eq!(interaction.state(), &DragState::Idle);

    let effects = docking_interaction::apply_space_commands(&mut fixture.space, &commands)
        .expect("split dock back");
    match effects.as_slice() {
        [docking_interaction::SpaceApplyEffect::WindowDockedBack {
            surface,
            target_leaf,
        }] => {
            assert_eq!(*surface, fixture.floating);
            assert_ne!(*target_leaf, fixture.main_leaf);
            assert_eq!(
                fixture.space.main().find_tab(tab).expect("tab in main").0,
                *target_leaf
            );
        }
        other => panic!("expected WindowDockedBack, got {other:?}"),
    }
    assert!(fixture.space.floating(fixture.floating).is_none());
    assert!(fixture.space.validate_all().is_ok());
}

#[test]
fn qa_cross_floating_and_multi_tab_extract_are_supported_after_stage2() {
    // 1) 主面 tab 并入已有浮窗：Stage 2 起支持。
    let mut fixture = Fixture::single_tab_floating();
    let main_tab = fixture
        .space
        .main()
        .leaf_tabs(fixture.main_leaf)
        .expect("main tabs")[0];
    let target = SurfaceDropTarget::Floating {
        surface: fixture.floating,
        target: DropTarget::Append {
            leaf: fixture.floating_leaf,
        },
    };
    let effect = apply_space_command(
        &mut fixture.space,
        SpaceCommand::MoveTab {
            tab: main_tab,
            target,
        },
    )
    .expect("main tab into existing floating");
    assert_eq!(effect, SpaceApplyEffect::Updated);
    assert!(fixture
        .space
        .floating(fixture.floating)
        .expect("floating")
        .tree()
        .find_tab(main_tab)
        .is_some());
    assert!(fixture.space.main().find_tab(main_tab).is_none());
    assert!(fixture.space.validate_all().is_ok());

    // 2) 向自身合并仍被拒绝且空间不变。
    let before = fixture.space.main().revision();
    let error = apply_space_command(
        &mut fixture.space,
        SpaceCommand::DockBackWindow {
            surface: fixture.floating,
            target,
        },
    )
    .expect_err("self dock remains rejected");
    assert!(matches!(error, SpaceApplyError::Surface(_)));
    assert_eq!(fixture.space.main().revision(), before);
    assert!(fixture.space.validate_all().is_ok());

    // 3) 从多 tab 浮窗只摘一个 tab 回停主面：Stage 2 起支持。
    let mut multi = Fixture::multi_tab_floating();
    let floating_tab = multi
        .space
        .floating(multi.floating)
        .expect("floating")
        .tree()
        .leaf_tabs(multi.floating_leaf)
        .expect("tabs")[0];
    let effect = apply_space_command(
        &mut multi.space,
        SpaceCommand::MoveTab {
            tab: floating_tab,
            target: SurfaceDropTarget::Main(DropTarget::Append {
                leaf: multi.main_leaf,
            }),
        },
    )
    .expect("multi tab floating extract to main");
    assert_eq!(effect, SpaceApplyEffect::Updated);
    assert!(multi.space.main().find_tab(floating_tab).is_some());
    assert!(
        multi
            .space
            .floating(multi.floating)
            .expect("source floating kept")
            .tree()
            .tab_count()
            == 1
    );
    assert!(multi.space.validate_all().is_ok());
}
