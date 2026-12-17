//! 缺陷 2 / 缺陷 1 回归（egui 多窗口 `NativeViewportHost` 后端）：
//! 焦点在浮窗 egui 独立 viewport 子窗时根视口的 FocusLost 不得打断拖动；浮窗标题栏可反复
//! 拖动移动并回停主窗；浮窗里的标签页可再次拖起回停主窗；egui 独立 viewport 子窗内也能
//! 渲染目标停靠罗盘。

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

const SEED: u64 = 0x17_71;
const WIDTH: f32 = 800.0;
const HEIGHT: f32 = 600.0;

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

struct ChildFrame {
    size: Vec2,
    events: Vec<egui::Event>,
    focused: bool,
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
                    focused: true,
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
            focused: frame.focused,
            ..Default::default()
        };
        raw.viewport_id = id;
        raw.viewports.insert(id, egui::ViewportInfo::default());
        let mut output = child_ctx.run_ui(raw, |ui| {
            viewport_ui_cb(ui);
        });
        let mut shape_fills = Vec::new();
        for clipped in &output.shapes {
            collect_rect_fills(&clipped.shape, &mut shape_fills);
        }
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
        self.stage_child_focused(surface, size, events, true);
    }

    fn stage_child_focused(
        &self,
        surface: SurfaceId,
        size: Vec2,
        events: Vec<egui::Event>,
        focused: bool,
    ) {
        let id = NativeViewportHost::viewport_id(surface);
        self.script
            .lock()
            .expect("child script lock")
            .frames
            .insert(
                id,
                ChildFrame {
                    size,
                    events,
                    focused,
                },
            );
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

    fn frame(
        &mut self,
        root_events: Vec<egui::Event>,
    ) -> Result<Vec<SpaceApplyEffect>, SpaceApplyError> {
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
        output.textures_delta.clear();
        if outcome.is_ok() {
            assert!(
                self.space.validate_all().is_ok(),
                "show_space 成功后空间不变量必须保持: {:?}",
                self.space.validate_all()
            );
        }
        outcome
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
fn native_viewport_root_focus_loss_does_not_cancel_window_or_tab_drag() {
    let (a, b, c) = (TabId::mint(), TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(two_leaves(vec![a], vec![b, c]));
    let floating = space
        .tear_out_tab(
            c,
            WindowState::new(Vec2::new(450.0, 120.0), Vec2::new(280.0, 180.0)),
        )
        .expect("tear out c");
    let left_leaf = space.main().find_tab(a).expect("left leaf").0;
    let mut harness = NativeHarness::new(space, false);
    let size = harness.window_size(floating);
    harness.stage_child(floating, size, Vec::new());
    assert!(harness.frame(Vec::new()).expect("warmup").is_empty());
    assert_eq!(harness.space.focused(), Some(floating));
    assert!(harness.host.uses_native_viewports());

    // 1) 根视口 unfocused（焦点在 egui 独立 viewport 子窗）时拖动标题栏移到屏外：不能被打断。
    let title_local = egui::pos2(40.0, 13.0);
    harness.stage_child(floating, size, vec![press(title_local)]);
    assert!(harness.frame(Vec::new()).expect("press title").is_empty());
    assert!(matches!(
        harness.interaction.state(),
        DragState::DraggingWindow { surface, .. } if *surface == floating
    ));
    let far = egui::pos2(2000.0, 2000.0);
    let move_local = harness.local_for_global(floating, far);
    harness.stage_child(floating, size, vec![moved(move_local)]);
    let effects = harness.frame(Vec::new()).expect("move window far");
    assert_eq!(
        effects,
        vec![SpaceApplyEffect::Updated],
        "根视口 FocusLost 不应吞掉子视口拖动"
    );
    let expected_pos = Vec2::new(far.x - 40.0, far.y - 13.0);
    assert_eq!(harness.window_pos(floating), expected_pos);
    let release_local = harness.local_for_global(floating, far);
    harness.stage_child(floating, size, vec![release(release_local)]);
    assert!(harness.frame(Vec::new()).expect("release far").is_empty());
    assert_eq!(harness.interaction.state(), &DragState::Idle);
    assert!(harness.space.floating(floating).is_some());

    // 2) 从新位置再次拖起标题栏：回停主面左叶。
    assert!(harness.frame(vec![]).map(|_| ()).is_ok());
    let layout = main_layout(&harness.space, &harness.style);
    let left_frame = leaf_frame(&layout, left_leaf);
    let target = compass_layout(left_frame, &harness.style)
        .rect(CompassOption::Center)
        .center();
    harness.stage_child(floating, size, vec![press(title_local)]);
    assert!(harness
        .frame(Vec::new())
        .expect("press title again")
        .is_empty());
    let move_local = harness.local_for_global(floating, target);
    harness.stage_child(floating, size, vec![moved(move_local)]);
    let effects = harness.frame(Vec::new()).expect("move back");
    assert_eq!(effects, vec![SpaceApplyEffect::Updated]);
    assert!(matches!(
        harness.interaction.state(),
        DragState::DraggingWindow {
            target: Some(SurfaceDropTarget::Main(DropTarget::Append { leaf })),
            ..
        } if *leaf == left_leaf
    ));
    let release_local = harness.local_for_global(floating, target);
    harness.stage_child(floating, size, vec![release(release_local)]);
    let effects = harness.frame(Vec::new()).expect("release dock back");
    assert_eq!(
        effects,
        vec![SpaceApplyEffect::WindowDockedBack {
            surface: floating,
            target_leaf: left_leaf,
        }]
    );
    assert!(harness.space.floating(floating).is_none());
    assert!(harness.host.window_record(floating).is_none());
    assert_eq!(harness.interaction.state(), &DragState::Idle);
}

#[test]
fn native_viewport_floating_tab_drag_docks_back_to_main() {
    let (a, b, c) = (TabId::mint(), TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(two_leaves(vec![a], vec![b, c]));
    let floating = space
        .tear_out_tab(
            c,
            WindowState::new(Vec2::new(450.0, 120.0), Vec2::new(280.0, 180.0)),
        )
        .expect("tear out c");
    let left_leaf = space.main().find_tab(a).expect("left leaf").0;
    let mut harness = NativeHarness::new(space, false);
    let size = harness.window_size(floating);
    harness.stage_child(floating, size, Vec::new());
    assert!(harness.frame(Vec::new()).expect("warmup").is_empty());

    // 子视口局部 tab 条命中（标题栏 26px 之下的一行）。
    let style = harness.style.clone();
    let local_frame = docking_core::Rect::from_origin_size(Vec2::ZERO, size);
    let content = content_rect(local_frame, &style);
    let floating_tree = harness.space.floating(floating).expect("floating").tree();
    let local_layout = project_with_min(floating_tree, content, &style.core_style(), |_| {
        Vec2::new(60.0, 40.0)
    });
    let floating_leaf = floating_tree.root().expect("floating root");
    let bar = egui_rect(
        local_layout
            .tab_bar_of(floating_leaf)
            .expect("floating bar"),
    );
    let tab_local = egui::pos2(bar.left() + 30.0, bar.center().y);
    harness.stage_child(floating, size, vec![press(tab_local)]);
    assert!(harness.frame(Vec::new()).expect("press tab").is_empty());
    assert!(matches!(
        harness.interaction.state(),
        DragState::Pending { tab, .. } if *tab == c
    ));

    let layout = main_layout(&harness.space, &harness.style);
    let left_frame = leaf_frame(&layout, left_leaf);
    let target = compass_layout(left_frame, &harness.style)
        .rect(CompassOption::Center)
        .center();
    let move_local = harness.local_for_global(floating, target);
    harness.stage_child(floating, size, vec![moved(move_local)]);
    assert!(harness
        .frame(Vec::new())
        .expect("drag tab to main")
        .is_empty());
    assert!(matches!(
        harness.interaction.state(),
        DragState::DraggingTab {
            tab,
            surface_target: Some(SurfaceDropTarget::Main(DropTarget::Append { leaf })),
            ..
        } if *tab == c && *leaf == left_leaf
    ));
    let release_local = harness.local_for_global(floating, target);
    harness.stage_child(floating, size, vec![release(release_local)]);
    let effects = harness.frame(Vec::new()).expect("release tab");
    assert_eq!(
        effects,
        vec![SpaceApplyEffect::WindowDockedBack {
            surface: floating,
            target_leaf: left_leaf,
        }]
    );
    assert!(harness.space.floating(floating).is_none());
    assert!(harness.host.window_record(floating).is_none());
    assert!(harness.space.main().find_tab(c).is_some());
    assert_eq!(harness.interaction.state(), &DragState::Idle);
}

#[test]
fn native_viewport_child_draws_compass_when_targeted_by_dragged_tab() {
    let (a, b, c) = (TabId::mint(), TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(two_leaves(vec![a], vec![b, c]));
    let floating = space
        .tear_out_tab(
            c,
            WindowState::new(Vec2::new(450.0, 120.0), Vec2::new(280.0, 180.0)),
        )
        .expect("tear out c");
    let mut harness = NativeHarness::new(space, true);
    let size = harness.window_size(floating);
    harness.stage_child(floating, size, Vec::new());
    assert!(harness.frame(Vec::new()).expect("warmup").is_empty());

    // 从主面拖起 tab b，移到浮窗内容区中心（浮窗 egui 独立 viewport 子窗的局部坐标）。
    let hits = harness.probe_main_hits();
    let tab_rect = hits
        .tabs()
        .iter()
        .find(|hit| hit.tab == b)
        .expect("tab b hit")
        .rect;
    let _ = harness
        .frame(vec![press(tab_rect.center())])
        .expect("press main tab");
    let pos = harness.window_pos(floating);
    let over_floating = egui::pos2(
        pos.x + size.x * 0.5,
        pos.y
            + harness.style.window_title_height
            + (size.y - harness.style.window_title_height) * 0.5,
    );
    harness.stage_child(floating, size, Vec::new());
    let _ = harness
        .frame(vec![moved(over_floating)])
        .expect("move over floating");
    assert!(matches!(
        harness.interaction.state(),
        DragState::DraggingTab {
            surface_target: Some(SurfaceDropTarget::Floating { surface, target: DropTarget::Append { .. } }),
            ..
        } if *surface == floating
    ));

    // 拖动继续：下一帧指针移到浮窗罗盘 Right 指示器中心；同一帧的子视口
    // 绘制回调应基于当前指针命中 Right 并画出高亮/预览（不再滞后一帧）。
    let style = harness.style.clone();
    let local_frame = docking_core::Rect::from_origin_size(Vec2::ZERO, size);
    let content = content_rect(local_frame, &style);
    let floating_tree = harness.space.floating(floating).expect("floating").tree();
    let local_layout = project_with_min(floating_tree, content, &style.core_style(), |_| {
        Vec2::new(60.0, 40.0)
    });
    let leaf = floating_tree.root().expect("floating root");
    let frame = leaf_frame(&local_layout, leaf);
    let compass = compass_layout(frame, &style);
    let right_local = compass.rect(CompassOption::Right).center();
    let right_global = egui::pos2(pos.x + right_local.x, pos.y + right_local.y);
    harness.stage_child(floating, size, Vec::new());
    let _ = harness
        .frame(vec![moved(right_global)])
        .expect("move over floating right indicator");
    assert!(matches!(
        harness.interaction.state(),
        DragState::DraggingTab {
            surface_target: Some(SurfaceDropTarget::Floating {
                surface,
                target: DropTarget::SplitOf { side: Side::Right, .. }
            }),
            ..
        } if *surface == floating
    ));
    let report = harness.last_child_report(floating);
    let expected_hover = compass.rect(CompassOption::Right);
    let normal = report
        .shape_fills
        .iter()
        .filter(|(_, fill)| *fill == style.dock_compass_fill)
        .count();
    let hovered: Vec<egui::Rect> = report
        .shape_fills
        .iter()
        .filter(|(_, fill)| *fill == style.dock_compass_hover_fill)
        .map(|(rect, _)| *rect)
        .collect();
    assert!(
        normal >= 4,
        "子视口必须绘制 4 个未选中的方向指示器，实际 {normal}"
    );
    assert_eq!(hovered.len(), 1, "子视口应恰好高亮 1 个方向");
    let eps = 0.5;
    assert!(
        (hovered[0].min.x - expected_hover.min.x).abs() <= eps
            && (hovered[0].min.y - expected_hover.min.y).abs() <= eps
            && (hovered[0].max.x - expected_hover.max.x).abs() <= eps
            && (hovered[0].max.y - expected_hover.max.y).abs() <= eps,
        "子视口高亮应为 Right，期望 {expected_hover:?}，实际 {:?}",
        hovered[0]
    );
    let frame_center = frame.center();
    let preview_expected =
        egui::Rect::from_min_max(egui::pos2(frame_center.x, frame.top()), frame.max);
    let preview = report.shape_fills.iter().any(|(rect, fill)| {
        *fill == style.drop_preview_fill
            && (rect.min.x - preview_expected.min.x).abs() <= eps
            && (rect.min.y - preview_expected.min.y).abs() <= eps
            && (rect.max.x - preview_expected.max.x).abs() <= eps
            && (rect.max.y - preview_expected.max.y).abs() <= eps
    });
    assert!(preview, "子视口应绘制右半部预览框 {preview_expected:?}");
}

#[test]
fn native_viewport_floating_tab_release_over_own_window_is_noop() {
    let (a, b, c) = (TabId::mint(), TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(two_leaves(vec![a], vec![b, c]));
    let floating = space
        .tear_out_tab(
            c,
            WindowState::new(Vec2::new(200.0, 140.0), Vec2::new(280.0, 200.0)),
        )
        .expect("tear out c");
    let mut harness = NativeHarness::new(space, false);
    let size = harness.window_size(floating);
    harness.stage_child(floating, size, Vec::new());
    assert!(harness.frame(Vec::new()).expect("warmup").is_empty());

    let style = harness.style.clone();
    let local_frame = docking_core::Rect::from_origin_size(Vec2::ZERO, size);
    let content = content_rect(local_frame, &style);
    let floating_tree = harness.space.floating(floating).expect("floating").tree();
    let layout = project_with_min(floating_tree, content, &style.core_style(), |_| {
        Vec2::new(60.0, 40.0)
    });
    let leaf = floating_tree.root().expect("floating root");
    let bar = egui_rect(layout.tab_bar_of(leaf).expect("floating bar"));
    let leaf_frame = leaf_frame(&layout, leaf);
    let tab_local = egui::pos2(bar.left() + 30.0, bar.center().y);
    let inside_local = compass_layout(leaf_frame, &style)
        .rect(CompassOption::Center)
        .center();

    harness.stage_child(floating, size, vec![press(tab_local)]);
    assert!(harness
        .frame(Vec::new())
        .expect("press floating tab")
        .is_empty());
    assert!(matches!(
        harness.interaction.state(),
        DragState::Pending { tab, .. } if *tab == c
    ));
    harness.stage_child(floating, size, vec![moved(inside_local)]);
    assert!(harness
        .frame(Vec::new())
        .expect("drag within own window")
        .is_empty());
    assert!(matches!(
        harness.interaction.state(),
        DragState::DraggingTab {
            tab,
            surface_target: None,
            ..
        } if *tab == c
    ));
    harness.stage_child(floating, size, vec![release(inside_local)]);
    let result = harness.frame(Vec::new());
    assert!(
        result.is_ok(),
        "同源浮窗内容区松手必须无错归一为 no-op: {result:?}"
    );
    assert!(result.expect("noop release").is_empty());
    assert_eq!(harness.interaction.state(), &DragState::Idle);
    assert!(harness.space.floating(floating).is_some());
    assert!(harness.space.main().find_tab(c).is_none());
    assert!(harness.host.window_record(floating).is_some());
}

#[test]
fn native_viewport_app_focus_loss_cancels_drag_even_when_floating_was_focused() {
    let (a, b, c) = (TabId::mint(), TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(two_leaves(vec![a], vec![b, c]));
    let floating = space
        .tear_out_tab(
            c,
            WindowState::new(Vec2::new(450.0, 120.0), Vec2::new(280.0, 180.0)),
        )
        .expect("tear out c");
    let mut harness = NativeHarness::new(space, false);
    let size = harness.window_size(floating);
    harness.stage_child(floating, size, Vec::new());
    assert!(harness.frame(Vec::new()).expect("warmup").is_empty());

    harness.stage_child(floating, size, vec![press(egui::pos2(40.0, 13.0))]);
    assert!(harness.frame(Vec::new()).expect("press title").is_empty());
    assert!(matches!(
        harness.interaction.state(),
        DragState::DraggingWindow { surface, .. } if *surface == floating
    ));

    // 整个应用失焦：根视口与子视口同时 unfocused；不能再用"焦点在浮窗"
    // 推断而吞掉 FocusLost，否则拖动态会残留。
    harness.stage_child_focused(floating, size, Vec::new(), false);
    let effects = harness.frame(Vec::new()).expect("focus lost frame");
    assert!(effects.is_empty());
    assert_eq!(
        harness.interaction.state(),
        &DragState::Idle,
        "应用整体失焦必须取消进行中的窗口拖动"
    );
}

#[test]
fn native_viewport_prepare_frame_reports_native_before_first_show() {
    let mut host = NativeViewportHost::new(work_area());
    let ctx = egui::Context::default();
    ctx.set_embed_viewports(false);
    assert!(!host.uses_native_viewports());
    host.prepare_frame(&ctx);
    assert!(host.uses_native_viewports());
}
