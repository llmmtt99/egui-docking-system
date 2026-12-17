//! Stage 1 交互层回归：
//! - `DraggingWindow` 持续跟踪 `cursor` 并驱动整窗几何命令；
//! - 拖动结束后的回读稳定缓冲帧会抑制平台 `outer_rect` 回读；
//! - `SpaceScene::with_separator_grab_margin` 让分隔条边缘热区正常起拖。

use docking_core::{
    project, Axis, DockSpace, NodeId, Rect, Style, SurfaceId, TabId, Tree, Vec2, WindowState,
};
use docking_interaction::{
    Config, DragState, Event, FloatingSurfaceView, Interaction, PointerHit, SpaceCommand,
    SpaceScene, SplitMetrics, SplitMetricsSource,
};

struct AnySplit;

impl SplitMetricsSource for AnySplit {
    fn split_metrics(&self, _split: NodeId, _index: usize) -> Option<SplitMetrics> {
        Some(SplitMetrics {
            axis: Axis::Horizontal,
            parent_len: 800.0,
            fraction: 0.5,
            min_a: 0.0,
            min_b: 0.0,
            separator: 6.0,
        })
    }
}

fn main_viewport() -> Rect {
    Rect::from_min_max(Vec2::ZERO, Vec2::new(800.0, 600.0))
}

fn two_leaves(left: Vec<TabId>, right: Vec<TabId>) -> Tree {
    let mut tree = Tree::new_with_leaf(left).expect("left leaf");
    let root = tree.root().expect("root");
    tree.split_leaf(root, Axis::Horizontal, right, false)
        .expect("split");
    tree
}

fn floating_layout_for(space: &DockSpace, surface: SurfaceId) -> docking_core::Layout {
    let window = space.floating(surface).expect("floating").window();
    project(
        space.floating(surface).expect("floating").tree(),
        Rect::from_origin_size(window.pos, window.size),
        &Style::default(),
    )
}

#[test]
fn dragging_window_tracks_cursor_and_settles_readback() {
    let (main_tab, float_tab) = (TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(Tree::new_with_leaf(vec![main_tab, float_tab]).expect("leaf"));
    let floating = space
        .tear_out_tab(
            float_tab,
            WindowState::new(Vec2::new(200.0, 120.0), Vec2::new(260.0, 180.0)),
        )
        .expect("tear out");

    let main_layout = project(space.main(), main_viewport(), &Style::default());
    let floating_layout = floating_layout_for(&space, floating);
    let views = [FloatingSurfaceView::new(
        floating,
        space.floating(floating).expect("floating").tree(),
        &floating_layout,
    )];

    let mut interaction = Interaction::new(Config::default());
    let grab = Vec2::new(20.0, 10.0);
    let press = Vec2::new(220.0, 130.0);
    assert!(interaction.begin_window_drag_at(floating, grab, press));
    match interaction.state() {
        DragState::DraggingWindow {
            surface,
            cursor,
            target: None,
            ..
        } => {
            assert_eq!(*surface, floating);
            assert_eq!(*cursor, press);
        }
        other => panic!("expected DraggingWindow, got {other:?}"),
    }
    assert!(interaction.suppresses_window_readback(floating));

    let scene = SpaceScene::new(&space, &main_layout, space.main(), &views);
    let moved = Vec2::new(310.0, 205.0);
    let commands = interaction.step_space(Event::PointerMove { at: moved }, &scene);
    assert_eq!(
        commands,
        vec![SpaceCommand::SetWindowGeometry {
            surface: floating,
            pos: Vec2::new(290.0, 195.0),
            size: Vec2::new(260.0, 180.0),
        }]
    );
    match interaction.state() {
        DragState::DraggingWindow { cursor, .. } => assert_eq!(*cursor, moved),
        other => panic!("expected DraggingWindow after move, got {other:?}"),
    }

    // 松手后进入稳定缓冲帧：回读仍被抑制，经过两个帧节拍后恢复。
    let commands = interaction.step_space(Event::PointerUp { at: moved }, &scene);
    assert!(commands.is_empty());
    assert_eq!(interaction.state(), &DragState::Idle);
    assert!(interaction.suppresses_window_readback(floating));
    interaction.tick_frame();
    assert!(interaction.suppresses_window_readback(floating));
    interaction.tick_frame();
    assert!(!interaction.suppresses_window_readback(floating));
}

#[test]
fn space_scene_separator_grab_margin_starts_split_drag() {
    let style = Style::default();
    let margin = 6.0_f32;

    // 主 surface：指针落在布局分隔条矩形之外、但仍在渲染扩展热区之内。
    let (a, b) = (TabId::mint(), TabId::mint());
    let main_space = DockSpace::new(two_leaves(vec![a], vec![b]));
    let main_layout = project(main_space.main(), main_viewport(), &style);
    let separator = main_layout.separators()[0];
    assert_eq!(separator.split, main_space.main().root().expect("root"));
    assert_eq!(separator.index, 0);
    let edge_point = Vec2::new(
        separator.rect.max.x + margin * 0.5,
        (separator.rect.min.y + separator.rect.max.y) * 0.5,
    );
    assert!(!separator.rect.contains(edge_point));
    let mut main_interaction = Interaction::new(Config::default());
    let splits = AnySplit;
    let main_scene = SpaceScene::new(&main_space, &main_layout, main_space.main(), &[])
        .with_splits(&splits)
        .with_separator_grab_margin(margin);
    let commands = main_interaction.step_space(
        Event::PointerDown {
            at: edge_point,
            hit: PointerHit::Separator {
                split: separator.split,
                index: separator.index,
            },
        },
        &main_scene,
    );
    assert!(commands.is_empty());
    assert!(matches!(
        main_interaction.state(),
        DragState::DraggingSplit {
            split,
            index: 0,
            surface: None,
            ..
        } if *split == separator.split
    ));

    // 浮窗 surface：同样在扩展热区边缘起拖，并归属到该浮窗。
    let (fa, fb, fc) = (TabId::mint(), TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(Tree::new_with_leaf(vec![fa, fb, fc]).expect("leaf"));
    let floating = space
        .tear_out_tab(
            fa,
            WindowState::new(Vec2::new(120.0, 80.0), Vec2::new(360.0, 240.0)),
        )
        .expect("tear out fa");
    let main_layout = project(space.main(), main_viewport(), &style);
    let leaf = space
        .floating(floating)
        .expect("floating")
        .tree()
        .find_tab(fa)
        .expect("fa leaf")
        .0;
    space
        .move_tab_to_floating_split(fb, floating, leaf, Axis::Vertical, false)
        .expect("split floating");
    let floating_layout = floating_layout_for(&space, floating);
    let separator = floating_layout.separators()[0];
    let edge_point = Vec2::new(
        (separator.rect.min.x + separator.rect.max.x) * 0.5,
        separator.rect.max.y + margin * 0.5,
    );
    assert!(!separator.rect.contains(edge_point));
    let views = [FloatingSurfaceView::new(
        floating,
        space.floating(floating).expect("floating").tree(),
        &floating_layout,
    )];
    let mut interaction = Interaction::new(Config::default());
    let scene = SpaceScene::new(&space, &main_layout, space.main(), &views)
        .with_splits(&splits)
        .with_separator_grab_margin(margin);
    let commands = interaction.step_space(
        Event::PointerDown {
            at: edge_point,
            hit: PointerHit::Separator {
                split: separator.split,
                index: separator.index,
            },
        },
        &scene,
    );
    assert!(commands.is_empty());
    assert!(matches!(
        interaction.state(),
        DragState::DraggingSplit {
            split,
            index: 0,
            surface: Some(id),
            ..
        } if *split == separator.split && *id == floating
    ));
}

#[allow(dead_code)]
fn _unused_node_id(_: NodeId) {}
