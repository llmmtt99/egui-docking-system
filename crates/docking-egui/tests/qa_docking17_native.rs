//! QA 独立回归（egui 多窗口 `NativeViewportHost`）：
//! 根视口失焦不打断浮窗拖动、标题栏以 SplitOf 回停主面并同步罗盘/预览、
//! 单 tab 浮窗标签页反复再浮出与 Append 回停、以及 egui 独立 viewport 子窗局部罗盘落点一致性。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use docking_core::{
    project_with_min, Axis, DockSpace, Layout, Rect as CoreRect, SurfaceId, TabId, Tree, Vec2,
    WindowState,
};
use docking_egui::overlay::{compass_layout, CompassOption};
use docking_egui::render::HitMap;
use docking_egui::window::content_rect;
use docking_egui::{DockArea, EguiStyle, NativeViewportHost, PlatformHost, TabViewer, WorkArea};
use docking_interaction::{
    Config, DragState, DropTarget, Interaction, Side, SpaceApplyEffect, SpaceApplyError,
    SurfaceDropTarget,
};

const SEED: u64 = 0x0017_0A07;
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

fn fills_of(shapes: &[egui::epaint::ClippedShape]) -> Vec<Fill> {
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

fn has_fill(
    fills: &[(egui::Rect, egui::Color32)],
    color: egui::Color32,
    expected: egui::Rect,
) -> bool {
    let eps = 0.5;
    fills.iter().any(|(rect, fill)| {
        *fill == color
            && (rect.min.x - expected.min.x).abs() <= eps
            && (rect.min.y - expected.min.y).abs() <= eps
            && (rect.max.x - expected.max.x).abs() <= eps
            && (rect.max.y - expected.max.y).abs() <= eps
    })
}

#[derive(Default)]
struct ChildFrame {
    size: Vec2,
    events: Vec<egui::Event>,
}

#[derive(Clone, Debug)]
struct ChildReport {
    viewport_id: egui::ViewportId,
    shape_fills: Vec<(egui::Rect, egui::Color32)>,
}

#[derive(Default)]
struct ChildScript {
    time: f64,
    frames: HashMap<egui::ViewportId, ChildFrame>,
    reports: Vec<ChildReport>,
}

fn install_child_renderer(ctx: &egui::Context) -> Arc<Mutex<ChildScript>> {
    let script = Arc::new(Mutex::new(ChildScript::default()));
    let shared = Arc::clone(&script);
    ctx.set_embed_viewports(false);
    egui::Context::set_immediate_viewport_renderer(move |child_ctx, immediate| {
        let egui::ImmediateViewport {
            ids,
            builder,
            mut viewport_ui_cb,
        } = immediate;
        let id = ids.this;
        let (frame, time) = {
            let mut guard = shared.lock().expect("child script lock");
            let frame = guard.frames.remove(&id).unwrap_or_else(|| {
                let size = builder
                    .inner_size
                    .map(|size| Vec2::new(size.x, size.y))
                    .unwrap_or(Vec2::new(300.0, 200.0));
                ChildFrame {
                    size,
                    events: Vec::new(),
                }
            });
            (frame, guard.time)
        };
        let mut raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(frame.size.x, frame.size.y),
            )),
            events: frame.events,
            time: Some(time),
            focused: true,
            ..Default::default()
        };
        raw.viewport_id = id;
        raw.viewports.insert(id, egui::ViewportInfo::default());
        let mut output = child_ctx.run_ui(raw, |ui| {
            viewport_ui_cb(ui);
        });
        let shape_fills = fills_of(&output.shapes);
        output.textures_delta.clear();
        shared
            .lock()
            .expect("child script lock")
            .reports
            .push(ChildReport {
                viewport_id: id,
                shape_fills,
            });
    });
    script
}

struct NativeHarness {
    ctx: egui::Context,
    script: Arc<Mutex<ChildScript>>,
    space: DockSpace,
    interaction: Interaction,
    viewer: Tabs,
    style: EguiStyle,
    host: NativeViewportHost,
    time: f64,
    root_focused: bool,
}

impl NativeHarness {
    fn new(space: DockSpace, root_focused: bool) -> Self {
        let ctx = egui::Context::default();
        let script = install_child_renderer(&ctx);
        Self {
            ctx,
            script,
            space,
            interaction: Interaction::new(Config::default()),
            viewer: Tabs,
            style: EguiStyle::default(),
            host: NativeViewportHost::new(work_area()),
            time: 0.0,
            root_focused,
        }
    }

    fn stage_child(&self, surface: SurfaceId, size: Vec2, events: Vec<egui::Event>) {
        let id = NativeViewportHost::viewport_id(surface);
        self.script
            .lock()
            .expect("child script lock")
            .frames
            .insert(id, ChildFrame { size, events });
    }

    fn window_pos(&self, surface: SurfaceId) -> Vec2 {
        self.space
            .floating(surface)
            .expect("floating surface")
            .window()
            .pos
    }

    fn window_size(&self, surface: SurfaceId) -> Vec2 {
        self.space
            .floating(surface)
            .expect("floating surface")
            .window()
            .size
    }

    fn local_for_global(&self, surface: SurfaceId, global: egui::Pos2) -> egui::Pos2 {
        let pos = self.window_pos(surface);
        egui::pos2(global.x - pos.x, global.y - pos.y)
    }

    fn frame_full(&mut self, root_events: Vec<egui::Event>) -> FrameOutcome {
        self.time += 0.016;
        self.script.lock().expect("child script lock").time = self.time;
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_max(
                egui::pos2(0.0, 0.0),
                egui::pos2(WIDTH, HEIGHT),
            )),
            events: root_events,
            time: Some(self.time),
            focused: self.root_focused,
            ..Default::default()
        };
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
        let fills = fills_of(&output.shapes);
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
        root_events: Vec<egui::Event>,
    ) -> Result<Vec<SpaceApplyEffect>, SpaceApplyError> {
        self.frame_full(root_events).0
    }

    fn probe_main_hits(&mut self) -> HitMap {
        self.time += 0.016;
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_max(
                egui::pos2(0.0, 0.0),
                egui::pos2(WIDTH, HEIGHT),
            )),
            time: Some(self.time),
            focused: true,
            ..Default::default()
        };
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

    fn last_child_report(&self, surface: SurfaceId) -> ChildReport {
        let id = NativeViewportHost::viewport_id(surface);
        self.script
            .lock()
            .expect("child script lock")
            .reports
            .iter()
            .rev()
            .find(|report| report.viewport_id == id)
            .cloned()
            .expect("child viewport report")
    }

    fn floating_tab_local(&self, surface: SurfaceId) -> egui::Pos2 {
        let floating = self.space.floating(surface).expect("floating surface");
        let size = floating.window().size;
        let local_frame = docking_core::Rect::from_origin_size(Vec2::ZERO, size);
        let content = content_rect(local_frame, &self.style);
        let layout = project_with_min(floating.tree(), content, &self.style.core_style(), |_| {
            Vec2::new(60.0, 40.0)
        });
        let leaf = floating.tree().root().expect("floating root");
        let bar = egui_rect(layout.tab_bar_of(leaf).expect("floating bar"));
        egui::pos2(bar.left() + 30.0, bar.center().y)
    }
}

fn main_layout(space: &DockSpace, style: &EguiStyle) -> Layout {
    project_with_min(
        space.main(),
        CoreRect::from_min_max(Vec2::ZERO, Vec2::new(WIDTH, HEIGHT)),
        &style.core_style(),
        |_| Vec2::new(60.0, 40.0),
    )
}

#[test]
fn qa_native_root_unfocused_title_drag_split_dock_back_with_compass() {
    let (a, b, c) = (TabId::mint(), TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(two_leaves(vec![a], vec![b, c]));
    let floating = space
        .tear_out_tab(
            c,
            WindowState::new(Vec2::new(440.0, 110.0), Vec2::new(240.0, 170.0)),
        )
        .expect("tear out c");
    let left_leaf = space.main().find_tab(a).expect("left leaf").0;
    let style = EguiStyle::default();
    let mut harness = NativeHarness::new(space, false);
    let size = harness.window_size(floating);
    harness.stage_child(floating, size, Vec::new());
    assert!(harness.frame(Vec::new()).expect("warmup").is_empty());
    assert!(harness.host.uses_native_viewports());
    assert_eq!(harness.space.focused(), Some(floating));

    let layout = main_layout(&harness.space, &style);
    let left_frame = leaf_frame(&layout, left_leaf);
    let left_compass = compass_layout(left_frame, &style);
    let top_edge = left_compass.rect(CompassOption::Top).center();

    // 焦点在 egui 独立 viewport 子窗（根视口 unfocused）时拖动标题栏到左叶上边缘。
    let title_local = egui::pos2(40.0, style.window_title_height * 0.5);
    harness.stage_child(floating, size, vec![press(title_local)]);
    let _ = harness.frame(Vec::new()).expect("press title");
    assert!(matches!(
        harness.interaction.state(),
        DragState::DraggingWindow { surface, .. } if *surface == floating
    ));

    let move_local = harness.local_for_global(floating, top_edge);
    harness.stage_child(floating, size, vec![moved(move_local)]);
    let (result, fills) = harness.frame_full(Vec::new());
    assert!(result.is_ok());
    assert!(matches!(
        harness.interaction.state(),
        DragState::DraggingWindow {
            target: Some(SurfaceDropTarget::Main(DropTarget::SplitOf { leaf, side: Side::Top })),
            ..
        } if *leaf == left_leaf
    ));
    assert!(
        has_fill(
            &fills,
            style.dock_compass_hover_fill,
            left_compass.rect(CompassOption::Top)
        ),
        "根视口 Overlay 应高亮 Top 指示器"
    );
    assert!(
        has_fill(
            &fills,
            style.drop_preview_fill,
            split_half(left_frame, Side::Top)
        ),
        "根视口 Overlay 应预览左叶上半部"
    );

    // 窗口已移动到新位置，按新的窗口原点换算松手局部坐标。
    let release_local = harness.local_for_global(floating, top_edge);
    harness.stage_child(floating, size, vec![release(release_local)]);
    let effects = harness.frame(Vec::new()).expect("release dock back");
    match effects.as_slice() {
        [SpaceApplyEffect::WindowDockedBack {
            surface,
            target_leaf,
        }] => {
            assert_eq!(*surface, floating);
            assert_eq!(
                harness.space.main().find_tab(c).expect("c in main").0,
                *target_leaf
            );
            assert_ne!(*target_leaf, left_leaf);
        }
        other => panic!("expected WindowDockedBack, got {other:?}"),
    }
    assert!(harness.space.floating(floating).is_none());
    assert!(harness.host.window_record(floating).is_none());
    assert_eq!(harness.interaction.state(), &DragState::Idle);
}

#[test]
fn qa_native_floating_tab_refloat_and_dock_back_append() {
    let (a, b, c) = (TabId::mint(), TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(two_leaves(vec![a], vec![b, c]));
    let old = space
        .tear_out_tab(
            c,
            WindowState::new(Vec2::new(430.0, 120.0), Vec2::new(250.0, 180.0)),
        )
        .expect("tear out c");
    let right_leaf = space.main().find_tab(b).expect("right leaf").0;
    let mut harness = NativeHarness::new(space, false);
    let old_size = harness.window_size(old);
    harness.stage_child(old, old_size, Vec::new());
    assert!(harness.frame(Vec::new()).expect("warmup").is_empty());

    // 从单 tab 浮窗自身 tab 再拖出成新浮窗：旧外壳销毁、新外壳建立。
    let tab_local = harness.floating_tab_local(old);
    harness.stage_child(old, old_size, vec![press(tab_local)]);
    let _ = harness.frame(Vec::new()).expect("press floating tab");
    assert!(matches!(
        harness.interaction.state(),
        DragState::Pending { tab, .. } if *tab == c
    ));
    let outside = egui::pos2(-40.0, 280.0);
    let move_local = harness.local_for_global(old, outside);
    harness.stage_child(old, old_size, vec![moved(move_local)]);
    let _ = harness.frame(Vec::new()).expect("drag floating tab out");
    assert!(matches!(
        harness.interaction.state(),
        DragState::DraggingTab {
            tab,
            surface_target: Some(SurfaceDropTarget::Float { .. }),
            ..
        } if *tab == c
    ));
    let release_local = harness.local_for_global(old, outside);
    harness.stage_child(old, old_size, vec![release(release_local)]);
    let effects = harness
        .frame(Vec::new())
        .expect("release floating tab outside");
    let new = match effects.as_slice() {
        [SpaceApplyEffect::FloatingCreated { surface, tabs }] => {
            assert_eq!(tabs, &vec![c]);
            *surface
        }
        other => panic!("expected FloatingCreated, got {other:?}"),
    };
    assert_ne!(new, old);
    assert!(harness.space.floating(old).is_none());
    assert!(harness.host.window_record(old).is_none());
    assert!(harness.space.floating(new).is_some());
    assert!(harness.host.window_record(new).is_some());

    // 再把新浮窗 tab 回停到主面右叶并合并。
    let new_size = harness.window_size(new);
    let tab_local = harness.floating_tab_local(new);
    harness.stage_child(new, new_size, vec![press(tab_local)]);
    let _ = harness.frame(Vec::new()).expect("press new tab");
    assert!(matches!(
        harness.interaction.state(),
        DragState::Pending { tab, .. } if *tab == c
    ));
    let layout = main_layout(&harness.space, &harness.style);
    let right_frame = leaf_frame(&layout, right_leaf);
    let target = compass_layout(right_frame, &harness.style)
        .rect(CompassOption::Center)
        .center();
    let move_local = harness.local_for_global(new, target);
    harness.stage_child(new, new_size, vec![moved(move_local)]);
    let _ = harness.frame(Vec::new()).expect("drag tab to main");
    assert!(matches!(
        harness.interaction.state(),
        DragState::DraggingTab {
            tab,
            surface_target: Some(SurfaceDropTarget::Main(DropTarget::Append { leaf })),
            ..
        } if *tab == c && *leaf == right_leaf
    ));
    let release_local = harness.local_for_global(new, target);
    harness.stage_child(new, new_size, vec![release(release_local)]);
    let effects = harness.frame(Vec::new()).expect("release tab on main");
    assert_eq!(
        effects,
        vec![SpaceApplyEffect::WindowDockedBack {
            surface: new,
            target_leaf: right_leaf,
        }]
    );
    assert_eq!(harness.space.floating_count(), 0);
    assert!(harness.host.window_record(new).is_none());
    assert!(harness.space.main().find_tab(c).is_some());
    assert_eq!(harness.interaction.state(), &DragState::Idle);
}

#[test]
fn qa_native_child_local_compass_matches_floating_split_right_target() {
    let (a, b, c) = (TabId::mint(), TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(two_leaves(vec![a], vec![b, c]));
    let floating = space
        .tear_out_tab(
            c,
            WindowState::new(Vec2::new(430.0, 120.0), Vec2::new(280.0, 180.0)),
        )
        .expect("tear out c");
    let mut harness = NativeHarness::new(space, true);
    let size = harness.window_size(floating);
    harness.stage_child(floating, size, Vec::new());
    assert!(harness.frame(Vec::new()).expect("warmup").is_empty());

    let hits = harness.probe_main_hits();
    let b_rect = hits
        .tabs()
        .iter()
        .find(|hit| hit.tab == b)
        .expect("tab b hit")
        .rect;
    let _ = harness
        .frame(vec![press(b_rect.center())])
        .expect("press main tab b");

    let pos = harness.window_pos(floating);
    let style = harness.style.clone();
    let local_frame = docking_core::Rect::from_origin_size(Vec2::ZERO, size);
    let content = content_rect(local_frame, &style);
    let local_layout = project_with_min(
        harness.space.floating(floating).expect("floating").tree(),
        content,
        &style.core_style(),
        |_| Vec2::new(60.0, 40.0),
    );
    let leaf = harness
        .space
        .floating(floating)
        .expect("floating")
        .tree()
        .root()
        .expect("floating root");
    let frame = leaf_frame(&local_layout, leaf);
    let compass = compass_layout(frame, &style);
    let right_local = compass.rect(CompassOption::Right).center();
    let global_right_edge = egui::pos2(pos.x + right_local.x, pos.y + right_local.y);
    harness.stage_child(floating, size, Vec::new());
    let _ = harness
        .frame(vec![moved(global_right_edge)])
        .expect("move over floating right edge");
    assert!(matches!(
        harness.interaction.state(),
        DragState::DraggingTab {
            surface_target: Some(SurfaceDropTarget::Floating {
                surface,
                target: DropTarget::SplitOf { side: Side::Right, .. },
            }),
            ..
        } if *surface == floating
    ));

    // 下一帧子视口绘制读取上一帧目标并画局部罗盘 / 预览。
    harness.stage_child(floating, size, Vec::new());
    let _ = harness.frame(Vec::new()).expect("child overlay frame");
    let report = harness.last_child_report(floating);
    let hovered: Vec<egui::Rect> = report
        .shape_fills
        .iter()
        .filter(|(_, fill)| *fill == style.dock_compass_hover_fill)
        .map(|(rect, _)| *rect)
        .collect();
    assert_eq!(hovered.len(), 1, "子视口应恰好高亮一个方向");
    assert_close(
        hovered[0],
        compass.rect(CompassOption::Right),
        "子视口 Right 高亮",
    );
    assert!(
        has_fill(
            &report.shape_fills,
            style.drop_preview_fill,
            split_half(frame, Side::Right)
        ),
        "子视口应预览浮窗右半部"
    );

    // 松手回主面左叶，结束手势。
    let layout = main_layout(&harness.space, &harness.style);
    let left_leaf = harness.space.main().find_tab(a).expect("left leaf").0;
    let left_rect = layout.rect_of(left_leaf).expect("left rect");
    let target = egui::pos2(
        (left_rect.min.x + left_rect.max.x) * 0.5,
        (left_rect.min.y + left_rect.max.y) * 0.5,
    );
    let _ = harness.frame(vec![moved(target)]);
    let _ = harness.frame(vec![release(target)]);
}
