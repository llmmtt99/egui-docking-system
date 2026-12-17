//! QA 独立回归（单视口 `InViewportWindowHost`）：
//! 多次拖出 / 浮窗反复移动 / SplitOf 与 Append 回停 / 单 tab 浮窗标签页再浮出与回停，
//! 以及浮窗目标罗盘五向高亮与预览几何一致性。

use docking_core::{
    project_with_min, Axis, DockSpace, Layout, Rect as CoreRect, SurfaceId, TabId, Tree, Vec2,
    WindowState,
};
use docking_egui::overlay::{compass_layout, CompassOption};
use docking_egui::render::HitMap;
use docking_egui::window::content_rect;
use docking_egui::{DockArea, EguiStyle, InViewportWindowHost, TabViewer, WorkArea};
use docking_interaction::{
    Config, DragState, DropTarget, Interaction, Side, SpaceApplyEffect, SpaceApplyError,
    SurfaceDropTarget,
};

const SEED: u64 = 0x0017_0A01;
const WIDTH: f32 = 800.0;
const HEIGHT: f32 = 600.0;

type Fill = (egui::Rect, egui::Color32);
type FrameOutcome = (Result<Vec<SpaceApplyEffect>, SpaceApplyError>, Vec<Fill>);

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

fn work_area() -> WorkArea {
    WorkArea::from_origin_size(Vec2::ZERO, Vec2::new(WIDTH, HEIGHT))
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

fn two_leaves(left: Vec<TabId>, right: Vec<TabId>) -> Tree {
    let mut tree = Tree::new_with_leaf(left).expect("left leaf");
    let root = tree.root().expect("root");
    tree.split_leaf(root, Axis::Horizontal, right, false)
        .expect("split");
    tree
}

fn main_layout(space: &DockSpace, style: &EguiStyle) -> Layout {
    project_with_min(
        space.main(),
        CoreRect::from_min_max(Vec2::ZERO, Vec2::new(WIDTH, HEIGHT)),
        &style.core_style(),
        |_| Vec2::new(60.0, 40.0),
    )
}

fn egui_rect(rect: docking_core::Rect) -> egui::Rect {
    egui::Rect::from_min_max(
        egui::pos2(rect.min.x, rect.min.y),
        egui::pos2(rect.max.x, rect.max.y),
    )
}

fn leaf_frame(layout: &Layout, leaf: docking_core::NodeId) -> egui::Rect {
    let content = egui_rect(layout.rect_of(leaf).expect("content"));
    let bar = egui_rect(layout.tab_bar_of(leaf).expect("tab bar"));
    content.union(bar)
}

fn split_half(frame: egui::Rect, side: Side) -> egui::Rect {
    let center = frame.center();
    match side {
        Side::Top => egui::Rect::from_min_max(frame.min, egui::pos2(frame.right(), center.y)),
        Side::Bottom => egui::Rect::from_min_max(egui::pos2(frame.left(), center.y), frame.max),
        Side::Left => egui::Rect::from_min_max(frame.min, egui::pos2(center.x, frame.bottom())),
        Side::Right => egui::Rect::from_min_max(egui::pos2(center.x, frame.top()), frame.max),
    }
}

fn collect_rect_fills(shape: &egui::Shape, out: &mut Vec<(egui::Rect, egui::Color32)>) {
    match shape {
        egui::Shape::Rect(rect_shape) => out.push((rect_shape.rect, rect_shape.fill)),
        egui::Shape::Vec(shapes) => {
            for shape in shapes {
                collect_rect_fills(shape, out);
            }
        }
        _ => {}
    }
}

fn rect_fills(shapes: &[egui::epaint::ClippedShape]) -> Vec<Fill> {
    let mut out = Vec::new();
    for clipped in shapes {
        collect_rect_fills(&clipped.shape, &mut out);
    }
    out
}

fn assert_close(a: egui::Rect, b: egui::Rect, context: &str) {
    let eps = 0.5;
    assert!(
        (a.min.x - b.min.x).abs() <= eps
            && (a.min.y - b.min.y).abs() <= eps
            && (a.max.x - b.max.x).abs() <= eps
            && (a.max.y - b.max.y).abs() <= eps,
        "{context}: 期望 {b:?}，实际 {a:?}"
    );
}

struct Harness {
    ctx: egui::Context,
    space: DockSpace,
    interaction: Interaction,
    viewer: Tabs,
    style: EguiStyle,
    host: InViewportWindowHost,
    time: f64,
}

impl Harness {
    fn new(space: DockSpace) -> Self {
        Self {
            ctx: egui::Context::default(),
            space,
            interaction: Interaction::new(Config::default()),
            viewer: Tabs,
            style: EguiStyle::default(),
            host: InViewportWindowHost::new(work_area()),
            time: 0.0,
        }
    }

    fn raw(&mut self, events: Vec<egui::Event>) -> egui::RawInput {
        self.time += 0.016;
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_max(
                egui::pos2(0.0, 0.0),
                egui::pos2(WIDTH, HEIGHT),
            )),
            events,
            time: Some(self.time),
            focused: true,
            ..Default::default()
        }
    }

    fn frame_full(&mut self, events: Vec<egui::Event>) -> FrameOutcome {
        let raw = self.raw(events);
        let ctx = self.ctx.clone();
        let style = self.style.clone();
        let mut outcome = Ok(Vec::new());
        let mut output = ctx.run_ui(raw, |ui| {
            outcome = DockArea::new(SEED, &style).show_space(
                ui,
                &mut self.space,
                &mut self.interaction,
                &mut self.host,
                &mut self.viewer,
            );
        });
        let fills = rect_fills(&output.shapes);
        output.textures_delta.clear();
        if outcome.is_ok() {
            assert!(
                self.space.validate_all().is_ok(),
                "show_space 成功后空间不变量必须保持: {:?}",
                self.space.validate_all()
            );
        }
        (outcome, fills)
    }

    fn frame(
        &mut self,
        events: Vec<egui::Event>,
    ) -> Result<Vec<SpaceApplyEffect>, SpaceApplyError> {
        self.frame_full(events).0
    }

    fn probe_main_hits(&mut self) -> HitMap {
        let raw = self.raw(Vec::new());
        let ctx = self.ctx.clone();
        let style = self.style.clone();
        let space = &self.space;
        let viewer = &mut self.viewer;
        let mut hits = HitMap::default();
        let mut output = ctx.run_ui(raw, |ui| {
            let viewport = ui.available_rect_before_wrap();
            let core_viewport = CoreRect::from_min_max(
                Vec2::new(viewport.min.x, viewport.min.y),
                Vec2::new(viewport.max.x, viewport.max.y),
            );
            let layout =
                project_with_min(space.main(), core_viewport, &style.core_style(), |tab| {
                    viewer.min_size(tab)
                });
            hits =
                docking_egui::render::render(ui, space.main(), &layout, &style, viewer, SEED).hits;
        });
        output.textures_delta.clear();
        hits
    }

    fn window_pos(&self, surface: SurfaceId) -> Vec2 {
        self.space
            .floating(surface)
            .expect("floating surface")
            .window()
            .pos
    }

    fn floating_title_point(&self, surface: SurfaceId) -> egui::Pos2 {
        let pos = self.window_pos(surface);
        egui::pos2(pos.x + 40.0, pos.y + self.style.window_title_height * 0.5)
    }

    fn floating_tab_point(&self, surface: SurfaceId) -> egui::Pos2 {
        let floating = self.space.floating(surface).expect("floating surface");
        let window = *floating.window();
        let frame = docking_core::Rect::from_origin_size(window.pos, window.size);
        let content = content_rect(frame, &self.style);
        let layout = project_with_min(floating.tree(), content, &self.style.core_style(), |_| {
            Vec2::new(60.0, 40.0)
        });
        let leaf = floating.tree().root().expect("floating root");
        let bar = layout.tab_bar_of(leaf).expect("floating tab bar");
        egui::pos2(bar.min.x + 30.0, (bar.min.y + bar.max.y) * 0.5)
    }

    fn drag_main_tab_out(&mut self, tab: TabId, outside: egui::Pos2) -> SurfaceId {
        let hits = self.probe_main_hits();
        let tab_rect = hits
            .tabs()
            .iter()
            .find(|hit| hit.tab == tab)
            .expect("tab hit")
            .rect;
        assert!(self
            .frame(vec![press(tab_rect.center())])
            .expect("press tab")
            .is_empty());
        assert!(self
            .frame(vec![moved(outside)])
            .expect("drag tab out")
            .is_empty());
        let effects = self.frame(vec![release(outside)]).expect("release tab out");
        match effects.as_slice() {
            [SpaceApplyEffect::FloatingCreated { surface, tabs }] => {
                assert_eq!(tabs, &vec![tab]);
                *surface
            }
            other => panic!("expected FloatingCreated, got {other:?}"),
        }
    }
}

#[test]
fn qa_single_viewport_multi_cycle_tear_out_move_split_append_and_single_tab_refloat() {
    let (a, b, c, d) = (TabId::mint(), TabId::mint(), TabId::mint(), TabId::mint());
    let mut harness = Harness::new(DockSpace::new(two_leaves(vec![a], vec![b, c, d])));
    assert!(harness.frame(Vec::new()).expect("warmup").is_empty());

    // 1) 拖出 c -> 浮窗 f1；反复拖动标题栏（含越界夹取）且不锁死、不漂移。
    let f1 = harness.drag_main_tab_out(c, egui::pos2(-30.0, 80.0));
    assert!(harness.space.floating(f1).is_some());
    assert!(harness.host.window_record(f1).is_some());
    assert!(harness
        .frame(Vec::new())
        .expect("idle after tear")
        .is_empty());

    for far in [egui::pos2(2000.0, 2000.0), egui::pos2(-80.0, -60.0)] {
        let title = harness.floating_title_point(f1);
        let _ = harness.frame(vec![press(title)]).expect("press title");
        assert!(matches!(
            harness.interaction.state(),
            DragState::DraggingWindow { surface, .. } if *surface == f1
        ));
        let effects = harness.frame(vec![moved(far)]).expect("move window");
        assert_eq!(effects, vec![SpaceApplyEffect::Updated]);
        let window = *harness.space.floating(f1).expect("still floating").window();
        let record = harness.host.window_record(f1).expect("host record").clone();
        assert_eq!(record.pos, window.pos, "宿主位置必须与核心一致");
        assert_eq!(record.size, window.size);
        let clamped = work_area().clamp_geometry(window.pos, window.size).0;
        assert_eq!(window.pos, clamped, "移动必须被工作区夹取");
        let effects = harness.frame(vec![release(far)]).expect("release outside");
        assert!(
            effects.is_empty(),
            "落在所有 surface 之外不应回停: {effects:?}"
        );
        assert_eq!(harness.interaction.state(), &DragState::Idle);
        assert!(harness.space.floating(f1).is_some());
    }

    // 2) 浮窗 f1 以 SplitOf(Top) 回停到主面右叶：产出新叶子，原叶保留。
    let style = harness.style.clone();
    let layout = main_layout(&harness.space, &style);
    let right_leaf = harness.space.main().find_tab(b).expect("right leaf").0;
    let right_frame_early = leaf_frame(&layout, right_leaf);
    let right_compass_early = compass_layout(right_frame_early, &style);
    let top_edge = right_compass_early.rect(CompassOption::Top).center();
    let title = harness.floating_title_point(f1);
    let _ = harness.frame(vec![press(title)]).expect("press title");
    let (moved_result, fills) = harness.frame_full(vec![moved(top_edge)]);
    assert!(moved_result.is_ok());
    assert!(matches!(
        harness.interaction.state(),
        DragState::DraggingWindow {
            target: Some(SurfaceDropTarget::Main(DropTarget::SplitOf { leaf, side: Side::Top })),
            ..
        } if *leaf == right_leaf
    ));
    let right_frame = leaf_frame(&layout, right_leaf);
    let compass = compass_layout(right_frame, &style);
    let hovered: Vec<egui::Rect> = fills
        .iter()
        .filter(|(_, fill)| *fill == style.dock_compass_hover_fill)
        .map(|(rect, _)| *rect)
        .collect();
    assert_eq!(hovered.len(), 1);
    assert_close(hovered[0], compass.rect(CompassOption::Top), "Top 高亮");
    let preview = fills.iter().any(|(rect, fill)| {
        *fill == style.drop_preview_fill && {
            let expected = split_half(right_frame, Side::Top);
            (rect.min.x - expected.min.x).abs() <= 0.5
                && (rect.min.y - expected.min.y).abs() <= 0.5
                && (rect.max.x - expected.max.x).abs() <= 0.5
                && (rect.max.y - expected.max.y).abs() <= 0.5
        }
    });
    assert!(preview, "SplitOf(Top) 预览必须覆盖右叶上半部");
    let effects = harness.frame(vec![release(top_edge)]).expect("dock split");
    match effects.as_slice() {
        [SpaceApplyEffect::WindowDockedBack {
            surface,
            target_leaf,
        }] => {
            assert_eq!(*surface, f1);
            assert_eq!(
                harness.space.main().find_tab(c).expect("c in main").0,
                *target_leaf,
                "SplitOf 回停应把 c 放到新建叶子"
            );
            assert_ne!(*target_leaf, right_leaf);
        }
        other => panic!("expected WindowDockedBack, got {other:?}"),
    }
    assert!(harness.space.floating(f1).is_none());
    assert!(harness.host.window_record(f1).is_none());

    // 3) 再拖出 d -> 浮窗 f2，以 Append 回停到主面左叶。
    let f2 = harness.drag_main_tab_out(d, egui::pos2(-20.0, 40.0));
    let layout = main_layout(&harness.space, &style);
    let left_leaf = harness.space.main().find_tab(a).expect("left leaf").0;
    let left_frame = leaf_frame(&layout, left_leaf);
    let left_center = compass_layout(left_frame, &style)
        .rect(CompassOption::Center)
        .center();
    let title = harness.floating_title_point(f2);
    let _ = harness.frame(vec![press(title)]).expect("press f2 title");
    let _ = harness.frame(vec![moved(left_center)]).expect("move f2");
    assert!(matches!(
        harness.interaction.state(),
        DragState::DraggingWindow {
            target: Some(SurfaceDropTarget::Main(DropTarget::Append { leaf })),
            ..
        } if *leaf == left_leaf
    ));
    let effects = harness
        .frame(vec![release(left_center)])
        .expect("dock append");
    assert_eq!(
        effects,
        vec![SpaceApplyEffect::WindowDockedBack {
            surface: f2,
            target_leaf: left_leaf,
        }]
    );
    assert!(harness.space.floating(f2).is_none());
    assert_eq!(
        harness
            .space
            .main()
            .leaf_tabs(left_leaf)
            .expect("left tabs"),
        &vec![a, d]
    );

    // 4) 再次拖出 c -> 单 tab 浮窗 f3；从 f3 自身 tab 再拖出成 f4（旧窗销毁）；
    //    最后把 f4 的 tab 回停到左叶，验证多次拖出 / 回停后不残留外壳。
    let f3 = harness.drag_main_tab_out(c, egui::pos2(-40.0, 300.0));
    let tab_point = harness.floating_tab_point(f3);
    assert!(harness
        .frame(vec![press(tab_point)])
        .expect("press f3 tab")
        .is_empty());
    assert!(matches!(
        harness.interaction.state(),
        DragState::Pending { tab, .. } if *tab == c
    ));
    let outside = egui::pos2(830.0, 420.0);
    let _ = harness
        .frame(vec![moved(outside)])
        .expect("drag f3 tab out");
    assert!(matches!(
        harness.interaction.state(),
        DragState::DraggingTab {
            tab,
            surface_target: Some(SurfaceDropTarget::Float { .. }),
            ..
        } if *tab == c
    ));
    let effects = harness
        .frame(vec![release(outside)])
        .expect("release f3 tab out");
    let f4 = match effects.as_slice() {
        [SpaceApplyEffect::FloatingCreated { surface, tabs }] => {
            assert_eq!(tabs, &vec![c]);
            *surface
        }
        other => panic!("expected FloatingCreated, got {other:?}"),
    };
    assert_ne!(f4, f3);
    assert!(harness.space.floating(f3).is_none());
    assert!(harness.host.window_record(f3).is_none());
    assert!(harness.space.floating(f4).is_some());
    assert!(harness.host.window_record(f4).is_some());

    let layout = main_layout(&harness.space, &style);
    let left_frame = leaf_frame(&layout, left_leaf);
    let left_center = compass_layout(left_frame, &style)
        .rect(CompassOption::Center)
        .center();
    let tab_point = harness.floating_tab_point(f4);
    assert!(harness
        .frame(vec![press(tab_point)])
        .expect("press f4 tab")
        .is_empty());
    let _ = harness
        .frame(vec![moved(left_center)])
        .expect("move f4 tab to main");
    assert!(
        matches!(
            harness.interaction.state(),
            DragState::DraggingTab {
                tab,
                surface_target: Some(SurfaceDropTarget::Main(DropTarget::Append { leaf })),
                ..
            } if *tab == c && *leaf == left_leaf
        ),
        "实际状态: {:?}",
        harness.interaction.state()
    );
    let effects = harness
        .frame(vec![release(left_center)])
        .expect("release f4 tab");
    assert_eq!(
        effects,
        vec![SpaceApplyEffect::WindowDockedBack {
            surface: f4,
            target_leaf: left_leaf,
        }]
    );
    assert_eq!(harness.space.floating_count(), 0);
    assert!(harness.host.window_record(f4).is_none());
    assert_eq!(
        harness
            .space
            .main()
            .leaf_tabs(left_leaf)
            .expect("left tabs"),
        &vec![a, d, c]
    );
    assert_eq!(harness.interaction.state(), &DragState::Idle);
    assert!(harness.frame(Vec::new()).expect("idle final").is_empty());
}

#[test]
fn qa_single_viewport_compass_matches_all_five_floating_target_options() {
    let (a, b, c) = (TabId::mint(), TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(two_leaves(vec![a], vec![b, c]));
    let floating = space
        .tear_out_tab(
            c,
            WindowState::new(Vec2::new(470.0, 140.0), Vec2::new(260.0, 180.0)),
        )
        .expect("tear out c");
    let style = EguiStyle::default();
    let mut harness = Harness::new(space);
    assert!(harness.frame(Vec::new()).expect("warmup").is_empty());

    // 浮窗全局坐标下的布局与叶子框。
    let floating_state = harness.space.floating(floating).expect("floating");
    let window = *floating_state.window();
    let window_rect = docking_core::Rect::from_origin_size(window.pos, window.size);
    let content = content_rect(window_rect, &style);
    let floating_layout =
        project_with_min(floating_state.tree(), content, &style.core_style(), |_| {
            Vec2::new(60.0, 40.0)
        });
    let floating_leaf = floating_state.tree().root().expect("floating root");
    let floating_frame = leaf_frame(&floating_layout, floating_leaf);
    let compass = compass_layout(floating_frame, &style);

    let hits = harness.probe_main_hits();
    let b_rect = hits
        .tabs()
        .iter()
        .find(|hit| hit.tab == b)
        .expect("tab b hit")
        .rect;
    // 按下主面 tab 时焦点可能从浮窗切回主面，产出 FocusChanged 属正常。
    let _ = harness
        .frame(vec![press(b_rect.center())])
        .expect("press b");

    let left_leaf = harness.space.main().find_tab(a).expect("left leaf").0;
    let left_layout = main_layout(&harness.space, &style);
    let left_frame = leaf_frame(&left_layout, left_leaf);
    let left_center = compass_layout(left_frame, &style)
        .rect(CompassOption::Center)
        .center();

    let probes: [(Option<Side>, egui::Pos2, CompassOption); 5] = [
        (
            None,
            compass.rect(CompassOption::Center).center(),
            CompassOption::Center,
        ),
        (
            Some(Side::Top),
            compass.rect(CompassOption::Top).center(),
            CompassOption::Top,
        ),
        (
            Some(Side::Bottom),
            compass.rect(CompassOption::Bottom).center(),
            CompassOption::Bottom,
        ),
        (
            Some(Side::Left),
            compass.rect(CompassOption::Left).center(),
            CompassOption::Left,
        ),
        (
            Some(Side::Right),
            compass.rect(CompassOption::Right).center(),
            CompassOption::Right,
        ),
    ];
    for (side, point, option) in probes {
        let (result, fills) = harness.frame_full(vec![moved(point)]);
        assert!(result.is_ok());
        let expected = match side {
            None => SurfaceDropTarget::Floating {
                surface: floating,
                target: DropTarget::Append {
                    leaf: floating_leaf,
                },
            },
            Some(side) => SurfaceDropTarget::Floating {
                surface: floating,
                target: DropTarget::SplitOf {
                    leaf: floating_leaf,
                    side,
                },
            },
        };
        assert!(
            matches!(
                harness.interaction.state(),
                DragState::DraggingTab {
                    surface_target: Some(actual),
                    ..
                } if *actual == expected
            ),
            "option {option:?} 期望 {expected:?}，实际 {:?}",
            harness.interaction.state()
        );
        let hovered: Vec<egui::Rect> = fills
            .iter()
            .filter(|(_, fill)| *fill == style.dock_compass_hover_fill)
            .map(|(rect, _)| *rect)
            .collect();
        assert_eq!(hovered.len(), 1, "浮窗目标应恰好高亮一个方向");
        assert_close(
            hovered[0],
            compass.rect(option),
            &format!("浮窗罗盘高亮应为 {option:?}"),
        );
        let preview_expected = match side {
            None => floating_frame,
            Some(side) => split_half(floating_frame, side),
        };
        let preview = fills.iter().any(|(rect, fill)| {
            *fill == style.drop_preview_fill && {
                let expected = preview_expected;
                (rect.min.x - expected.min.x).abs() <= 0.5
                    && (rect.min.y - expected.min.y).abs() <= 0.5
                    && (rect.max.x - expected.max.x).abs() <= 0.5
                    && (rect.max.y - expected.max.y).abs() <= 0.5
            }
        });
        assert!(preview, "浮窗 {option:?} 预览几何必须一致");
    }

    // 松手回主面左叶，避免触发跨已有浮窗停靠（该路径属核心 API 缺口）。
    let effects = harness
        .frame(vec![release(left_center)])
        .expect("release on main");
    assert_eq!(
        effects,
        vec![SpaceApplyEffect::Main(
            docking_interaction::ApplyEffect::Applied
        )]
    );
    assert_eq!(harness.interaction.state(), &DragState::Idle);
}

#[test]
fn qa_floating_tab_release_over_own_window_is_noop_without_error() {
    let (a, b, c) = (TabId::mint(), TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(two_leaves(vec![a], vec![b, c]));
    let floating = space
        .tear_out_tab(
            c,
            WindowState::new(Vec2::new(200.0, 140.0), Vec2::new(280.0, 200.0)),
        )
        .expect("tear out c");
    let style = EguiStyle::default();
    let mut harness = Harness::new(space);
    assert!(harness.frame(Vec::new()).expect("warmup").is_empty());

    let floating_state = harness.space.floating(floating).expect("floating");
    let window = *floating_state.window();
    let window_rect = docking_core::Rect::from_origin_size(window.pos, window.size);
    let content = content_rect(window_rect, &style);
    let layout = project_with_min(floating_state.tree(), content, &style.core_style(), |_| {
        Vec2::new(60.0, 40.0)
    });
    let leaf = floating_state.tree().root().expect("floating root");
    let leaf_frame = leaf_frame(&layout, leaf);
    let inside = compass_layout(leaf_frame, &style)
        .rect(CompassOption::Center)
        .center();

    let tab_point = harness.floating_tab_point(floating);
    assert!(harness
        .frame(vec![press(tab_point)])
        .expect("press floating tab")
        .is_empty());
    let _ = harness
        .frame(vec![moved(inside)])
        .expect("drag within own window");
    let result = harness.frame(vec![release(inside)]);
    assert!(
        result.is_ok(),
        "浮窗内拖动 tab 并在自身内容区松手不应向宿主抛错: {result:?}"
    );
    assert_eq!(harness.interaction.state(), &DragState::Idle);
    assert!(harness.space.floating(floating).is_some());
    assert!(harness.space.main().find_tab(c).is_none());
    assert!(harness.space.validate_all().is_ok());
}

#[test]
fn qa_compass_indicator_hover_selects_corresponding_drop_target() {
    let (a, b) = (TabId::mint(), TabId::mint());
    let style = EguiStyle::default();
    let mut harness = Harness::new(DockSpace::new(two_leaves(vec![a], vec![b])));
    assert!(harness.frame(Vec::new()).expect("warmup").is_empty());
    let layout = main_layout(&harness.space, &style);
    let right_leaf = harness.space.main().find_tab(b).expect("right").0;
    let frame = leaf_frame(&layout, right_leaf);
    let compass = compass_layout(frame, &style);

    let hits = harness.probe_main_hits();
    let a_rect = hits
        .tabs()
        .iter()
        .find(|hit| hit.tab == a)
        .expect("tab a hit")
        .rect;
    assert!(harness
        .frame(vec![press(a_rect.center())])
        .expect("press a")
        .is_empty());

    for option in CompassOption::ALL {
        let point = compass.rect(option).center();
        let (result, _) = harness.frame_full(vec![moved(point)]);
        assert!(result.is_ok());
        let expected = match option.side() {
            None => DropTarget::Append { leaf: right_leaf },
            Some(side) => DropTarget::SplitOf {
                leaf: right_leaf,
                side,
            },
        };
        assert!(
            matches!(
                harness.interaction.state(),
                DragState::DraggingTab {
                    surface_target: Some(SurfaceDropTarget::Main(actual)),
                    ..
                } if *actual == expected
            ),
            "指针悬停在罗盘 {option:?} 指示器中心 {point:?} 时应命中 {expected:?}，实际 {:?}",
            harness.interaction.state()
        );
    }
    // 取消手势，保持测试结束状态干净。
    let release_point = egui::pos2(5.0, 5.0);
    let _ = harness.frame(vec![moved(release_point)]);
    let _ = harness.frame(vec![release(release_point)]);
}
