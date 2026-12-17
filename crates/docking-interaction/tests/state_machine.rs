//! 状态机：喂事件序列，断言状态转移与命令产出。

use docking_core::{project, Axis, Layout, NodeId, Rect, Style, TabId, Tree, Vec2};
use docking_interaction::{
    Command, Config, DragState, DropTarget, Event, HitConfig, Interaction, InteractionConfig,
    PointerHit, Scene, Side, SplitMetrics, SplitMetricsSource,
};

const LEFT_TAB_POINT: Vec2 = Vec2::new(50.0, 10.0);
const LEFT_CENTER: Vec2 = Vec2::new(98.0, 160.0);
const RIGHT_CENTER: Vec2 = Vec2::new(302.0, 160.0);
const RIGHT_TAB_BAR: Vec2 = Vec2::new(302.0, 10.0);

struct Fixture {
    tree: Tree,
    layout: Layout,
    left: NodeId,
    right: NodeId,
    split: NodeId,
    left_tab: TabId,
}

fn fixture() -> Fixture {
    let left_tab = TabId::mint();
    let mut tree = Tree::new_with_leaf(vec![left_tab]).expect("non-empty leaf");
    let split = tree.root().expect("tree has a root");
    let right_tab = TabId::mint();
    let right = tree
        .split_leaf(split, Axis::Horizontal, vec![right_tab], false)
        .expect("split succeeds");
    let left = tree.find_tab(left_tab).expect("tab still exists").0;
    let style = Style {
        separator: 8.0,
        min_leaf: Vec2::new(40.0, 30.0),
        tab_bar_height: 20.0,
    };
    let layout = project(
        &tree,
        Rect::from_min_max(Vec2::ZERO, Vec2::new(400.0, 300.0)),
        &style,
    );
    Fixture {
        tree,
        layout,
        left,
        right,
        split,
        left_tab,
    }
}

fn config() -> Config {
    Config {
        interaction: InteractionConfig {
            drag_threshold_x: 10.0,
            drag_threshold_y: 10.0,
        },
        hit: HitConfig {
            edge_ratio: 0.25,
            mode: docking_interaction::DropOverlayMode::EdgeBand,
            ..HitConfig::default()
        },
    }
}

fn press_tab(f: &Fixture, at: Vec2) -> Event {
    Event::PointerDown {
        at,
        hit: PointerHit::Tab {
            leaf: f.left,
            tab: f.left_tab,
        },
    }
}

#[test]
fn release_without_crossing_threshold_activates_tab() {
    let f = fixture();
    let scene = Scene::new(&f.layout, &f.tree);
    let mut machine = Interaction::new(config());

    assert!(machine
        .step(press_tab(&f, LEFT_TAB_POINT), &scene)
        .is_empty());
    assert!(matches!(
        machine.state(),
        DragState::Pending { tab, origin, leaf }
            if *tab == f.left_tab && *origin == LEFT_TAB_POINT && *leaf == f.left
    ));

    let commands = machine.step(Event::PointerUp { at: LEFT_TAB_POINT }, &scene);
    assert_eq!(
        commands,
        vec![Command::Activate {
            leaf: f.left,
            tab: f.left_tab
        }]
    );
    assert!(machine.is_idle());
}

#[test]
fn sub_threshold_move_stays_pending() {
    let f = fixture();
    let scene = Scene::new(&f.layout, &f.tree);
    let mut machine = Interaction::new(config());

    machine.step(press_tab(&f, LEFT_TAB_POINT), &scene);
    let commands = machine.step(
        Event::PointerMove {
            at: Vec2::new(55.0, 13.0),
        },
        &scene,
    );
    assert!(commands.is_empty());
    assert!(matches!(machine.state(), DragState::Pending { .. }));
}

#[test]
fn crossing_threshold_starts_tab_drag_and_tracks_target() {
    let f = fixture();
    let scene = Scene::new(&f.layout, &f.tree);
    let mut machine = Interaction::new(config());

    machine.step(press_tab(&f, LEFT_TAB_POINT), &scene);
    let commands = machine.step(Event::PointerMove { at: RIGHT_CENTER }, &scene);
    assert!(commands.is_empty());
    match machine.state() {
        DragState::DraggingTab {
            tab,
            cursor,
            target,
            ..
        } => {
            assert_eq!(*tab, f.left_tab);
            assert_eq!(*cursor, RIGHT_CENTER);
            assert_eq!(*target, Some(DropTarget::Append { leaf: f.right }));
        }
        other => panic!("expected DraggingTab, got {other:?}"),
    }

    let commands = machine.step(Event::PointerUp { at: RIGHT_CENTER }, &scene);
    assert_eq!(
        commands,
        vec![Command::Move {
            tab: f.left_tab,
            target: DropTarget::Append { leaf: f.right },
        }]
    );
    assert!(machine.is_idle());
}

#[test]
fn dropping_on_an_edge_produces_split_target() {
    let f = fixture();
    let scene = Scene::new(&f.layout, &f.tree);
    let mut machine = Interaction::new(config());

    machine.step(press_tab(&f, LEFT_TAB_POINT), &scene);
    let top_edge = Vec2::new(302.0, 30.0);
    machine.step(Event::PointerMove { at: top_edge }, &scene);

    let commands = machine.step(Event::PointerUp { at: top_edge }, &scene);
    assert_eq!(
        commands,
        vec![Command::Move {
            tab: f.left_tab,
            target: DropTarget::SplitOf {
                leaf: f.right,
                side: Side::Top,
            },
        }]
    );
    assert!(machine.is_idle());
}

#[test]
fn dragging_outside_viewport_produces_window_target() {
    let f = fixture();
    let scene = Scene::new(&f.layout, &f.tree);
    let mut machine = Interaction::new(config());
    let outside = Vec2::new(-40.0, -40.0);

    machine.step(press_tab(&f, LEFT_TAB_POINT), &scene);
    machine.step(Event::PointerMove { at: outside }, &scene);
    match machine.state() {
        DragState::DraggingTab { target, .. } => {
            assert_eq!(*target, Some(DropTarget::Window { at: outside }));
        }
        other => panic!("expected DraggingTab, got {other:?}"),
    }

    let commands = machine.step(Event::PointerUp { at: outside }, &scene);
    assert_eq!(
        commands,
        vec![Command::Move {
            tab: f.left_tab,
            target: DropTarget::Window { at: outside },
        }]
    );
    assert!(machine.is_idle());
}

#[test]
fn releasing_on_tab_bar_commits_nothing() {
    let f = fixture();
    let scene = Scene::new(&f.layout, &f.tree);
    let mut machine = Interaction::new(config());

    machine.step(press_tab(&f, LEFT_TAB_POINT), &scene);
    machine.step(Event::PointerMove { at: RIGHT_TAB_BAR }, &scene);
    assert!(matches!(
        machine.state(),
        DragState::DraggingTab { target: None, .. }
    ));

    let commands = machine.step(Event::PointerUp { at: RIGHT_TAB_BAR }, &scene);
    assert!(commands.is_empty());
    assert!(machine.is_idle());
}

#[test]
fn escape_cancels_pending_without_commands() {
    let f = fixture();
    let scene = Scene::new(&f.layout, &f.tree);
    let mut machine = Interaction::new(config());

    machine.step(press_tab(&f, LEFT_TAB_POINT), &scene);
    let commands = machine.step(Event::Escape, &scene);
    assert!(commands.is_empty());
    assert!(machine.is_idle());
}

#[test]
fn escape_cancels_tab_drag_without_commands() {
    let f = fixture();
    let scene = Scene::new(&f.layout, &f.tree);
    let mut machine = Interaction::new(config());

    machine.step(press_tab(&f, LEFT_TAB_POINT), &scene);
    machine.step(Event::PointerMove { at: RIGHT_CENTER }, &scene);
    let commands = machine.step(Event::Escape, &scene);
    assert!(commands.is_empty());
    assert!(machine.is_idle());
}

#[test]
fn focusing_away_cancels_tab_drag_without_commands() {
    let f = fixture();
    let scene = Scene::new(&f.layout, &f.tree);
    let mut machine = Interaction::new(config());

    machine.step(press_tab(&f, LEFT_TAB_POINT), &scene);
    machine.step(Event::PointerMove { at: RIGHT_CENTER }, &scene);
    let commands = machine.step(Event::FocusLost, &scene);
    assert!(commands.is_empty());
    assert!(machine.is_idle());
}

#[test]
fn pressing_content_or_empty_space_stays_idle() {
    let f = fixture();
    let scene = Scene::new(&f.layout, &f.tree);
    let mut machine = Interaction::new(config());

    let content = Event::PointerDown {
        at: LEFT_CENTER,
        hit: PointerHit::Content { leaf: f.left },
    };
    assert!(machine.step(content, &scene).is_empty());
    assert!(machine.is_idle());

    let empty = Event::PointerDown {
        at: LEFT_CENTER,
        hit: PointerHit::None,
    };
    assert!(machine.step(empty, &scene).is_empty());
    assert!(machine.is_idle());
}

struct FixedSplits {
    split: NodeId,
    metrics: SplitMetrics,
}

impl SplitMetricsSource for FixedSplits {
    fn split_metrics(&self, split: NodeId, index: usize) -> Option<SplitMetrics> {
        if split == self.split && index == 0 {
            Some(self.metrics)
        } else {
            None
        }
    }
}

fn split_metrics(f: &Fixture) -> FixedSplits {
    FixedSplits {
        split: f.split,
        metrics: SplitMetrics {
            axis: Axis::Horizontal,
            parent_len: 400.0,
            fraction: 0.5,
            min_a: 40.0,
            min_b: 40.0,
            separator: 8.0,
        },
    }
}

#[test]
fn dragging_separator_emits_clamped_resize_commands() {
    let f = fixture();
    let splits = split_metrics(&f);
    let scene = Scene::new(&f.layout, &f.tree).with_splits(&splits);
    let mut machine = Interaction::new(config());

    let down = Event::PointerDown {
        at: Vec2::new(200.0, 160.0),
        hit: PointerHit::Separator {
            split: f.split,
            index: 0,
        },
    };
    assert!(machine.step(down, &scene).is_empty());
    assert!(matches!(machine.state(), DragState::DraggingSplit { .. }));

    // 向右 100 点：available = 392。
    let commands = machine.step(
        Event::PointerMove {
            at: Vec2::new(300.0, 160.0),
        },
        &scene,
    );
    match commands.as_slice() {
        [Command::Resize {
            split,
            index,
            fraction,
        }] => {
            assert_eq!(*split, f.split);
            assert_eq!(*index, 0);
            assert!((fraction - (0.5 + 100.0 / 392.0)).abs() < 1e-5);
        }
        other => panic!("expected one Resize, got {other:?}"),
    }
    assert!(matches!(machine.state(), DragState::DraggingSplit { .. }));

    // 向左 400 点：夹到 min_a / available。
    let commands = machine.step(
        Event::PointerMove {
            at: Vec2::new(-200.0, 160.0),
        },
        &scene,
    );
    match commands.as_slice() {
        [Command::Resize { fraction, .. }] => {
            assert!((fraction - 40.0 / 392.0).abs() < 1e-5);
        }
        other => panic!("expected one Resize, got {other:?}"),
    }

    let commands = machine.step(Event::PointerUp { at: Vec2::ZERO }, &scene);
    assert!(commands.is_empty());
    assert!(machine.is_idle());
}

#[test]
fn separator_press_without_metrics_stays_idle() {
    let f = fixture();
    let scene = Scene::new(&f.layout, &f.tree);
    let mut machine = Interaction::new(config());

    let down = Event::PointerDown {
        at: Vec2::new(200.0, 160.0),
        hit: PointerHit::Separator {
            split: f.split,
            index: 0,
        },
    };
    assert!(machine.step(down, &scene).is_empty());
    assert!(machine.is_idle());
}

#[test]
fn escape_cancels_separator_drag_without_commands() {
    let f = fixture();
    let splits = split_metrics(&f);
    let scene = Scene::new(&f.layout, &f.tree).with_splits(&splits);
    let mut machine = Interaction::new(config());

    let down = Event::PointerDown {
        at: Vec2::new(200.0, 160.0),
        hit: PointerHit::Separator {
            split: f.split,
            index: 0,
        },
    };
    machine.step(down, &scene);
    machine.step(
        Event::PointerMove {
            at: Vec2::new(220.0, 160.0),
        },
        &scene,
    );
    let commands = machine.step(Event::Escape, &scene);
    assert!(commands.is_empty());
    assert!(machine.is_idle());
}

#[test]
fn step_never_leaves_committing_state_behind() {
    let f = fixture();
    let scene = Scene::new(&f.layout, &f.tree);
    let mut machine = Interaction::new(config());

    machine.step(press_tab(&f, LEFT_TAB_POINT), &scene);
    for event in [
        Event::PointerMove { at: RIGHT_CENTER },
        Event::PointerUp { at: RIGHT_CENTER },
        Event::Escape,
    ] {
        machine.step(event, &scene);
        assert!(
            !matches!(machine.state(), DragState::Committing(_)),
            "Committing must not survive a step"
        );
    }
    assert!(!matches!(machine.state(), DragState::Committing(_)));
}
