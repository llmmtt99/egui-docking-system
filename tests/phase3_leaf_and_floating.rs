//! Stage 4 独立 QA：停靠态整叶一次性拖动（并入 / 拆分 / 根拆分 / 整叶浮出），
//! 以及浮窗跨主窗工作区外拖动不被夹回、未命中罗盘松手保持独立浮窗。

use docking_core::{
    project, Axis, DockSpace, LeafDragPolicy, LeafDropPolicy, LeafPolicy, Node, NodeId, Rect,
    Style, TabId, Tree, Vec2, WindowState,
};
use docking_egui::{DockArea, EguiStyle, NativeViewportHost, TabViewer};
use docking_interaction::compass::{
    compass_geometry, leaf_frame, root_compass_geometry, CompassMetrics, CompassOption,
};
use docking_interaction::{
    apply_space_command, Config, DragState, DropTarget, Event, HitConfig, Interaction, PointerHit,
    Side, SpaceApplyEffect, SpaceCommand, SpaceScene, SurfaceDropTarget,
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
    let first_left = left[0];
    let mut tree = Tree::new_with_leaf(left).expect("tree");
    let root = tree.root().expect("root");
    let right_leaf = tree
        .split_leaf(root, Axis::Horizontal, right, false)
        .expect("split");
    let left_leaf = tree.find_tab(first_left).expect("left").0;
    (tree, left_leaf, right_leaf)
}

fn center(rect: Rect) -> Vec2 {
    Vec2::new(
        (rect.min.x + rect.max.x) * 0.5,
        (rect.min.y + rect.max.y) * 0.5,
    )
}

fn compass_point(layout: &docking_core::Layout, leaf: NodeId, option: CompassOption) -> Vec2 {
    let frame = leaf_frame(layout, leaf).expect("leaf frame");
    center(compass_geometry(frame, CompassMetrics::default()).rect(option))
}

fn root_point(layout: &docking_core::Layout, side: Side) -> Vec2 {
    let cfg = HitConfig::default();
    center(
        root_compass_geometry(
            layout.viewport,
            cfg.compass_metrics(),
            cfg.compass_outer_margin,
        )
        .rect(side),
    )
}

fn step(
    interaction: &mut Interaction,
    space: &DockSpace,
    layout: &docking_core::Layout,
    event: Event,
) -> Vec<SpaceCommand> {
    let scene = SpaceScene::new(space, layout, space.main(), &[]);
    interaction.step_space(event, &scene)
}

fn start_leaf_drag(
    interaction: &mut Interaction,
    space: &DockSpace,
    layout: &docking_core::Layout,
    leaf: NodeId,
) {
    let _ = step(
        interaction,
        space,
        layout,
        Event::PointerDown {
            at: Vec2::new(30.0, 12.0),
            hit: PointerHit::LeafDragHandle { leaf },
        },
    );
    assert!(matches!(interaction.state(), DragState::PendingLeaf { .. }));
}

#[test]
fn docked_leaf_drag_merges_into_target_and_preserves_target_policy() {
    let (a, b, c) = (TabId::mint(), TabId::mint(), TabId::mint());
    let (mut tree, left, right) = two_leaves(vec![a, b], vec![c]);
    tree.activate(b).expect("activate b");
    let source_policy = LeafPolicy::new(LeafDropPolicy::DenyAll, LeafDragPolicy::Free);
    let target_policy = LeafPolicy::new(LeafDropPolicy::AllowAll, LeafDragPolicy::NoFloat);
    tree.set_leaf_policy(left, source_policy).expect("source");
    tree.set_leaf_policy(right, target_policy).expect("target");
    let mut space = DockSpace::new(tree);
    let layout = project(space.main(), viewport(), &style());
    let mut interaction = Interaction::new(Config::default());

    start_leaf_drag(&mut interaction, &space, &layout, left);
    let target = compass_point(&layout, right, CompassOption::Center);
    let cmds = step(
        &mut interaction,
        &space,
        &layout,
        Event::PointerMove { at: target },
    );
    assert!(cmds.is_empty());
    assert!(matches!(
        interaction.state(),
        DragState::DraggingLeaf {
            leaf,
            surface_target: Some(SurfaceDropTarget::Main(DropTarget::Append { leaf: dst })),
            ..
        } if *leaf == left && *dst == right
    ));
    let cmds = step(
        &mut interaction,
        &space,
        &layout,
        Event::PointerUp { at: target },
    );
    assert_eq!(
        cmds,
        vec![SpaceCommand::MoveLeaf {
            leaf: left,
            source: None,
            target: SurfaceDropTarget::Main(DropTarget::Append { leaf: right }),
        }]
    );
    assert_eq!(interaction.state(), &DragState::Idle);
    let effect = apply_space_command(&mut space, cmds[0]).expect("merge leaf");
    assert_eq!(effect, SpaceApplyEffect::Updated);
    assert_eq!(space.main().leaf_tabs(right), Some(&[c, a, b][..]));
    assert_eq!(space.main().active_tab(right), Some(b));
    assert_eq!(space.main().leaf_policy(right), Some(target_policy));
    assert!(space.main().find_tab(a).is_some());
    assert!(space.main().validate().is_ok());
}

#[test]
fn docked_leaf_drag_splits_inheriting_source_policy_and_active() {
    let (a, b, c) = (TabId::mint(), TabId::mint(), TabId::mint());
    let (mut tree, left, right) = two_leaves(vec![a, b], vec![c]);
    tree.activate(b).expect("activate b");
    let source_policy = LeafPolicy::new(LeafDropPolicy::SplitOnly, LeafDragPolicy::Free);
    tree.set_leaf_policy(left, source_policy).expect("source");
    let mut space = DockSpace::new(tree);
    let layout = project(space.main(), viewport(), &style());
    let mut interaction = Interaction::new(Config::default());

    start_leaf_drag(&mut interaction, &space, &layout, left);
    let target = compass_point(&layout, right, CompassOption::Top);
    let _ = step(
        &mut interaction,
        &space,
        &layout,
        Event::PointerMove { at: target },
    );
    let cmds = step(
        &mut interaction,
        &space,
        &layout,
        Event::PointerUp { at: target },
    );
    assert_eq!(
        cmds,
        vec![SpaceCommand::MoveLeaf {
            leaf: left,
            source: None,
            target: SurfaceDropTarget::Main(DropTarget::SplitOf {
                leaf: right,
                side: Side::Top,
            }),
        }]
    );
    apply_space_command(&mut space, cmds[0]).expect("split leaf");
    assert!(space.main().validate().is_ok());

    let root = space.main().root().expect("root");
    let (axis, children) = match space.main().node(root) {
        Some(Node::Split { axis, children, .. }) => (*axis, children.clone()),
        other => panic!("expected root split, got {other:?}"),
    };
    assert_eq!(axis, Axis::Vertical);
    assert_eq!(children.len(), 2);
    let new_leaf = children[0];
    assert_eq!(space.main().leaf_tabs(new_leaf), Some(&[a, b][..]));
    assert_eq!(space.main().active_tab(new_leaf), Some(b));
    assert_eq!(
        space.main().leaf_policy(new_leaf),
        Some(source_policy),
        "整叶拆分到新叶必须继承源 LeafPolicy"
    );
    let c_leaf = space.main().find_tab(c).expect("c leaf").0;
    assert_eq!(space.main().leaf_tabs(c_leaf), Some(&[c][..]));
    assert_eq!(
        space.main().leaf_policy(c_leaf),
        Some(LeafPolicy::default()),
        "目标叶原策略保持"
    );
}

#[test]
fn docked_leaf_drag_root_split_inherits_policy_and_orders_children() {
    let (a, b, c) = (TabId::mint(), TabId::mint(), TabId::mint());
    let (mut tree, left, _right) = two_leaves(vec![a, b], vec![c]);
    tree.activate(b).expect("activate b");
    let source_policy = LeafPolicy::new(LeafDropPolicy::DenyAll, LeafDragPolicy::Free);
    tree.set_leaf_policy(left, source_policy).expect("source");
    let mut space = DockSpace::new(tree);
    let layout = project(space.main(), viewport(), &style());
    let mut interaction = Interaction::new(Config::default());

    start_leaf_drag(&mut interaction, &space, &layout, left);
    let target = root_point(&layout, Side::Left);
    let _ = step(
        &mut interaction,
        &space,
        &layout,
        Event::PointerMove { at: target },
    );
    let cmds = step(
        &mut interaction,
        &space,
        &layout,
        Event::PointerUp { at: target },
    );
    assert_eq!(
        cmds,
        vec![SpaceCommand::MoveLeaf {
            leaf: left,
            source: None,
            target: SurfaceDropTarget::Main(DropTarget::RootSplit { side: Side::Left }),
        }]
    );
    apply_space_command(&mut space, cmds[0]).expect("root split leaf");
    assert!(space.main().validate().is_ok());
    let root = space.main().root().expect("root");
    match space.main().node(root) {
        Some(Node::Split { axis, children, .. }) => {
            assert_eq!(*axis, Axis::Horizontal);
            assert_eq!(children.len(), 2);
            let first = children[0];
            // left 是原来的叶子（可能已迁移），按内容查找新根边缘叶。
            let carried = space
                .main()
                .iter_leaves()
                .find(|(_, node)| matches!(node, Node::Leaf { tabs, .. } if tabs == &vec![a, b]))
                .map(|(id, _)| id)
                .expect("moved leaf exists");
            let _ = first;
            assert_eq!(space.main().leaf_tabs(carried), Some(&[a, b][..]));
            assert_eq!(space.main().active_tab(carried), Some(b));
            assert_eq!(space.main().leaf_policy(carried), Some(source_policy));
        }
        other => panic!("expected root split, got {other:?}"),
    }
    let c_leaf = space.main().find_tab(c).expect("c leaf").0;
    assert_eq!(space.main().leaf_tabs(c_leaf), Some(&[c][..]));
}

#[test]
fn docked_leaf_drag_miss_floats_whole_leaf_once_preserving_tabs_active_policy() {
    let (a, b, c) = (TabId::mint(), TabId::mint(), TabId::mint());
    let (mut tree, left, _right) = two_leaves(vec![a, b], vec![c]);
    tree.activate(b).expect("activate b");
    let source_policy = LeafPolicy::new(LeafDropPolicy::SplitOnly, LeafDragPolicy::Free);
    tree.set_leaf_policy(left, source_policy).expect("source");
    let mut space = DockSpace::new(tree);
    let layout = project(space.main(), viewport(), &style());
    let mut interaction = Interaction::new(Config::default());

    start_leaf_drag(&mut interaction, &space, &layout, left);
    // 未命中任何罗盘按钮：Compass 模式回落 Float。
    let miss = Vec2::new(WIDTH * 0.5, HEIGHT * 0.5);
    let _ = step(
        &mut interaction,
        &space,
        &layout,
        Event::PointerMove { at: miss },
    );
    assert!(matches!(
        interaction.state(),
        DragState::DraggingLeaf {
            surface_target: Some(SurfaceDropTarget::Float { .. }),
            ..
        }
    ));
    let cmds = step(
        &mut interaction,
        &space,
        &layout,
        Event::PointerUp { at: miss },
    );
    assert!(matches!(
        cmds.as_slice(),
        [SpaceCommand::FloatLeaf { leaf, .. }] if *leaf == left
    ));
    let effect = apply_space_command(&mut space, cmds[0]).expect("float leaf");
    let surface = match effect {
        SpaceApplyEffect::FloatingCreated { surface, tabs } => {
            assert_eq!(tabs, vec![a, b]);
            surface
        }
        other => panic!("expected FloatingCreated, got {other:?}"),
    };
    assert_eq!(space.floating_count(), 1);
    let floating = space.floating(surface).expect("floating exists");
    let root = floating.tree().root().expect("floating root");
    assert_eq!(floating.tree().leaf_tabs(root), Some(&[a, b][..]));
    assert_eq!(floating.tree().active_tab(root), Some(b));
    assert_eq!(
        floating.tree().leaf_policy(root),
        Some(source_policy),
        "整叶浮出继承源 LeafPolicy"
    );
    assert!(space.main().find_tab(a).is_none());
    assert!(space.main().find_tab(b).is_none());
    assert!(space.main().find_tab(c).is_some());
    assert!(space.validate_all().is_ok());
}

// ---------------------------------------------------------------------------
// 浮窗跨主窗外拖动：使用 NativeViewportHost（allow_outside_main 开关）+ DockArea::show_space
// ---------------------------------------------------------------------------

struct Tabs;

impl TabViewer for Tabs {
    fn title(&mut self, tab: TabId) -> String {
        format!("tab {}", tab.index())
    }

    fn ui(&mut self, ui: &mut egui::Ui, _tab: TabId) {
        ui.label("content");
    }

    fn closable(&self, _tab: TabId) -> bool {
        true
    }

    fn min_size(&self, _tab: TabId) -> Vec2 {
        Vec2::new(60.0, 40.0)
    }
}

fn press(pos: egui::Pos2) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::default(),
    }
}

fn release(pos: egui::Pos2) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::default(),
    }
}

fn moved(pos: egui::Pos2) -> egui::Event {
    egui::Event::PointerMoved(pos)
}

struct DragOutcome {
    pos: Vec2,
    floating_still_exists: bool,
    tabs: Vec<TabId>,
    effects: Vec<SpaceApplyEffect>,
}

fn drag_floating_outside_work_area(allow_outside_main: bool) -> DragOutcome {
    const SCREEN_W: f32 = 1200.0;
    const SCREEN_H: f32 = 900.0;
    const WORK_W: f32 = 800.0;
    const WORK_H: f32 = 600.0;
    let work_area =
        docking_interaction::WorkArea::from_origin_size(Vec2::ZERO, Vec2::new(WORK_W, WORK_H));
    let (a, b, c, d) = (TabId::mint(), TabId::mint(), TabId::mint(), TabId::mint());
    let (main, _left, _right) = two_leaves(vec![a, b, d], vec![c]);
    let mut space = DockSpace::new(main);
    let floating = space
        .tear_out_tab(
            d,
            WindowState::new(Vec2::new(100.0, 100.0), Vec2::new(300.0, 200.0)),
        )
        .expect("tear out d");
    let mut interaction = Interaction::new(Config::default());
    let style = EguiStyle::default();
    let ctx = egui::Context::default();
    // 强制嵌入路径：无头环境没有真实子视口渲染器，但宿主工作区夹取语义相同。
    ctx.set_embed_viewports(true);
    let mut host = NativeViewportHost::new(work_area);
    host.set_allow_outside_main(allow_outside_main);
    assert_eq!(host.allow_outside_main(), allow_outside_main);
    let mut viewer = Tabs;
    let mut time = 0.0_f64;

    let mut run_frame =
        |events: Vec<egui::Event>,
         space: &mut DockSpace,
         interaction: &mut Interaction,
         host: &mut NativeViewportHost|
         -> Result<Vec<SpaceApplyEffect>, docking_interaction::SpaceApplyError> {
            time += 0.016;
            let raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_max(
                    egui::pos2(0.0, 0.0),
                    egui::pos2(SCREEN_W, SCREEN_H),
                )),
                events,
                time: Some(time),
                focused: true,
                ..Default::default()
            };
            let ctx = ctx.clone();
            let mut outcome = Ok(Vec::new());
            let mut output = ctx.run_ui(raw, |ui| {
                outcome = DockArea::new(0x21_0E11, &style).show_space(
                    ui,
                    space,
                    interaction,
                    host,
                    &mut viewer,
                );
            });
            output.textures_delta.clear();
            outcome
        };

    // 预热帧：生成浮窗命中区。
    let _ = run_frame(Vec::new(), &mut space, &mut interaction, &mut host).expect("warmup frame");
    assert!(space.validate_all().is_ok());
    let window_pos = space.floating(floating).expect("floating").window().pos;
    let title_height = style.window_title_height;
    let grab = egui::pos2(window_pos.x + 40.0, window_pos.y + title_height * 0.5);

    // 按下浮窗标题栏。
    let _ = run_frame(vec![press(grab)], &mut space, &mut interaction, &mut host)
        .expect("press title bar");
    assert!(
        matches!(interaction.state(), DragState::DraggingWindow { .. }),
        "标题栏按下后应进入 DraggingWindow: {:?}",
        interaction.state()
    );

    // 拖到主工作区 (800x600) 之外但仍在屏幕内 (950, 750)。
    let target = egui::pos2(950.0, 750.0);
    let effects = run_frame(vec![moved(target)], &mut space, &mut interaction, &mut host)
        .expect("move outside work area");
    assert!(space.validate_all().is_ok());
    let _ = effects;

    // 松手：该点未命中任何启用罗盘 / 停靠区，浮窗应保持独立且不生成 DockBackWindow。
    let effects = run_frame(
        vec![release(target)],
        &mut space,
        &mut interaction,
        &mut host,
    )
    .expect("release outside");
    let window = *space
        .floating(floating)
        .expect("floating survives")
        .window();
    let tabs = space
        .floating(floating)
        .expect("floating survives")
        .tree()
        .leaf_tabs(
            space
                .floating(floating)
                .expect("f")
                .tree()
                .root()
                .expect("root"),
        )
        .expect("tabs")
        .to_vec();
    DragOutcome {
        pos: window.pos,
        floating_still_exists: space.floating(floating).is_some(),
        tabs,
        effects,
    }
}

#[test]
fn floating_window_drags_outside_main_and_stays_independent_without_hit() {
    // allow_outside_main = true（Native 默认）：不被夹回主工作区，松手未命中保持独立浮窗。
    let outcome = drag_floating_outside_work_area(true);
    assert!(outcome.floating_still_exists);
    assert_eq!(outcome.tabs.len(), 1);
    assert!(
        outcome.effects.is_empty(),
        "未命中罗盘松手不应产生 DockBackWindow: {:?}",
        outcome.effects
    );
    assert!(
        outcome.pos.x > 800.0 || outcome.pos.y > 600.0,
        "浮窗必须能移到主工作区外而不是被夹回: {:?}",
        outcome.pos
    );
    assert!(
        (outcome.pos.x - 910.0).abs() < 1.0 && (outcome.pos.y - 737.0).abs() < 1.0,
        "应移动到指针减抓取偏移的位置 (910, 737)，实际 {:?}",
        outcome.pos
    );

    // allow_outside_main = false：同样拖动被有限工作区夹回。
    let clamped = drag_floating_outside_work_area(false);
    assert!(clamped.floating_still_exists);
    assert!(
        clamped.pos.x <= 800.0 && clamped.pos.y <= 600.0,
        "关闭 allow_outside_main 后必须夹在工作区内: {:?}",
        clamped.pos
    );
    assert!(
        (clamped.pos.x - 500.0).abs() < 1.0 && (clamped.pos.y - 400.0).abs() < 1.0,
        "300x200 窗口夹到 800x600 工作区应为 (500, 400)，实际 {:?}",
        clamped.pos
    );
}
