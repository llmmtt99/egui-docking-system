//! Stage 1 适配层无头回归：
//! - 非零 `main_viewport_origin` 下浮窗拖动 / 回停坐标一致；
//! - 主窗切浮窗首帧不误发 `FocusLost`；
//! - `DraggingWindow` 悬停目标叶非按钮区仍绘制罗盘；
//! - 多 Surface 分隔条 `separator_grab_margin` 边缘热区可以起拖。

use docking_core::{
    project_with_min, Axis, DockSpace, Layout, LeafDragPolicy, NodeId, Rect, SurfaceId, TabId,
    Tree, Vec2, WindowState,
};
use docking_egui::overlay::{
    compass_layout, draw_floating_target_with_global_scale, OverlayContext,
};
use docking_egui::window::{content_rect, title_bar_rect};
use docking_egui::{
    DockArea, EguiStyle, FloatingWindowSpec, InViewportWindowHost, PlatformHost, TabViewer,
    ViewportMetrics, WindowFrameResult, WorkArea,
};
use docking_interaction::{Config, DragState, HitConfig, Interaction, SurfaceDropTarget};

const SEED: u64 = 0xD025_0001;
const WIDTH: f32 = 900.0;
const HEIGHT: f32 = 700.0;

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

/// 可注入主视口原点与浮窗焦点状态的最小 `PlatformHost`（嵌入 `egui::Window` 渲染）。
struct TestHost {
    inner: InViewportWindowHost,
    origin: Vec2,
    floating_focused: bool,
    allow_outside: bool,
}

impl TestHost {
    fn new(origin: Vec2) -> Self {
        Self {
            inner: InViewportWindowHost::new(work_area()),
            origin,
            floating_focused: false,
            allow_outside: true,
        }
    }
}

impl PlatformHost for TestHost {
    fn viewport_metrics(&self) -> ViewportMetrics {
        self.inner.viewport_metrics()
    }

    fn work_area(&self) -> WorkArea {
        self.inner.work_area()
    }

    fn allow_outside_main(&self) -> bool {
        self.allow_outside
    }

    fn set_allow_outside_main(&mut self, allow: bool) {
        self.allow_outside = allow;
    }

    fn main_viewport_origin(&self) -> Vec2 {
        self.origin
    }

    fn floating_viewport_has_focus(&self) -> bool {
        self.floating_focused
    }

    fn clamp_geometry(&self, pos: Vec2, size: Vec2) -> (Vec2, Vec2) {
        if self.allow_outside {
            (pos.finite(), size.sanitized())
        } else {
            self.inner.work_area().clamp_geometry(pos, size)
        }
    }

    fn ensure_window(&mut self, spec: &FloatingWindowSpec) {
        self.inner.ensure_window(spec);
    }

    fn set_window_geometry(&mut self, surface: SurfaceId, pos: Vec2, size: Vec2) {
        self.inner.set_window_geometry(surface, pos, size);
    }

    fn hide_window(&mut self, surface: SurfaceId) {
        self.inner.hide_window(surface);
    }

    fn show_window(&mut self, surface: SurfaceId) {
        self.inner.show_window(surface);
    }

    fn destroy_window(&mut self, surface: SurfaceId) {
        self.inner.destroy_window(surface);
    }

    fn sync_z_order(&mut self, order_front_to_back: &[SurfaceId], focused: Option<SurfaceId>) {
        self.inner.sync_z_order(order_front_to_back, focused);
    }

    fn take_close_requests(&mut self) -> Vec<SurfaceId> {
        self.inner.take_close_requests()
    }

    fn take_window_events(&mut self) -> Vec<docking_interaction::Event> {
        self.inner.take_window_events()
    }

    fn take_geometry_updates(&mut self) -> Vec<(SurfaceId, Vec2, Vec2)> {
        self.inner.take_geometry_updates()
    }

    fn show_windows(
        &mut self,
        ctx: &egui::Context,
        windows: &[FloatingWindowSpec],
        draw: &mut dyn FnMut(&mut egui::Ui, &FloatingWindowSpec, &mut WindowFrameResult),
    ) {
        self.inner.show_windows(ctx, windows, draw);
    }
}

struct Harness {
    ctx: egui::Context,
    space: DockSpace,
    interaction: Interaction,
    viewer: Tabs,
    style: EguiStyle,
    host: TestHost,
    time: f64,
}

impl Harness {
    fn new(space: DockSpace, style: EguiStyle) -> Self {
        Self {
            ctx: egui::Context::default(),
            space,
            interaction: Interaction::new(Config::default()),
            viewer: Tabs,
            style,
            host: TestHost::new(Vec2::ZERO),
            time: 0.0,
        }
    }

    fn raw(&mut self, events: Vec<egui::Event>, focused: bool) -> egui::RawInput {
        self.time += 0.016;
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_max(
                egui::pos2(0.0, 0.0),
                egui::pos2(WIDTH, HEIGHT),
            )),
            events,
            time: Some(self.time),
            focused,
            ..Default::default()
        }
    }

    fn frame_full(
        &mut self,
        events: Vec<egui::Event>,
        focused: bool,
    ) -> (
        egui::FullOutput,
        Result<Vec<docking_interaction::SpaceApplyEffect>, docking_interaction::SpaceApplyError>,
    ) {
        let raw = self.raw(events, focused);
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
        (output, outcome)
    }

    fn frame(
        &mut self,
        events: Vec<egui::Event>,
    ) -> Result<Vec<docking_interaction::SpaceApplyEffect>, docking_interaction::SpaceApplyError>
    {
        self.frame_full(events, true).1
    }

    fn frame_scoped(
        &mut self,
        events: Vec<egui::Event>,
        main_rect: egui::Rect,
    ) -> Result<Vec<docking_interaction::SpaceApplyEffect>, docking_interaction::SpaceApplyError>
    {
        let raw = self.raw(events, true);
        let ctx = self.ctx.clone();
        let style = self.style.clone();
        let mut outcome = Ok(Vec::new());
        let mut output = ctx.run_ui(raw, |ui| {
            ui.scope_builder(egui::UiBuilder::new().max_rect(main_rect), |ui| {
                outcome = DockArea::new(SEED, &style).show_space(
                    ui,
                    &mut self.space,
                    &mut self.interaction,
                    &mut self.host,
                    &mut self.viewer,
                );
            });
        });
        output.textures_delta.clear();
        outcome
    }
}

fn global_leaf_frame(layout: &Layout, leaf: NodeId) -> egui::Rect {
    let content = layout.rect_of(leaf).expect("content");
    let bar = layout.tab_bar_of(leaf).expect("tab bar");
    let to_rect = |rect: Rect| {
        egui::Rect::from_min_max(
            egui::pos2(rect.min.x, rect.min.y),
            egui::pos2(rect.max.x, rect.max.y),
        )
    };
    to_rect(content).union(to_rect(bar))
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

fn rect_fills(shapes: &[egui::epaint::ClippedShape]) -> Vec<(egui::Rect, egui::Color32)> {
    let mut out = Vec::new();
    for clipped in shapes {
        collect_rect_fills(&clipped.shape, &mut out);
    }
    out
}

#[test]
fn non_zero_main_origin_drag_and_dock_back_use_screen_logical_coordinates() {
    let origin = Vec2::new(100.0, 50.0);
    let (a, b, c) = (TabId::mint(), TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(two_leaves(vec![a], vec![b, c]));
    let pos = Vec2::new(640.0, 300.0);
    let size = Vec2::new(220.0, 160.0);
    let floating = space
        .tear_out_tab(c, WindowState::new(pos, size))
        .expect("tear out c");
    let style = EguiStyle::default();
    let mut harness = Harness::new(space, style.clone());
    harness.host.origin = origin;
    let _ = harness.frame(Vec::new()).expect("warmup");

    // 标题栏按下：根视口局部坐标 (550, 260) → 屏幕逻辑 (650, 310)。
    let press_local = egui::pos2(550.0, 260.0);
    let _ = harness
        .frame(vec![press(press_local)])
        .expect("press title");
    assert!(matches!(
        harness.interaction.state(),
        DragState::DraggingWindow { surface, cursor, .. }
            if *surface == floating
                && (cursor.x - 650.0).abs() < 1e-4
                && (cursor.y - 310.0).abs() < 1e-4
    ));

    // 拖到屏幕逻辑 (300, 200)（根视口局部 (200, 150)）：窗口左上角应落在 (290, 190)。
    let _ = harness
        .frame(vec![moved(egui::pos2(200.0, 150.0))])
        .expect("move title");
    let window = *harness.space.floating(floating).expect("floating").window();
    assert!(
        (window.pos.x - 290.0).abs() < 0.01 && (window.pos.y - 190.0).abs() < 0.01,
        "非零主视口原点下浮窗拖动位置必须落在屏幕逻辑坐标 (290,190)，实际 {:?}",
        window.pos
    );

    // 移到主面左叶罗盘中心并松手：整窗应回停主面并销毁浮窗。
    let main_global_viewport = Rect::from_min_max(
        Vec2::new(origin.x, origin.y),
        Vec2::new(origin.x + WIDTH, origin.y + HEIGHT),
    );
    let main_layout = project_with_min(
        harness.space.main(),
        main_global_viewport,
        &style.core_style(),
        |_| Vec2::new(60.0, 40.0),
    );
    let left_leaf = harness.space.main().find_tab(a).expect("left leaf").0;
    let left_frame = global_leaf_frame(&main_layout, left_leaf);
    let compass = compass_layout(left_frame, &style);
    let center_global = compass.center.center();
    let center_local = egui::pos2(center_global.x - origin.x, center_global.y - origin.y);
    let _ = harness
        .frame(vec![moved(center_local)])
        .expect("move over compass");
    assert!(matches!(
        harness.interaction.state(),
        DragState::DraggingWindow {
            target: Some(SurfaceDropTarget::Main(_)),
            ..
        }
    ));
    let effects = harness
        .frame(vec![release(center_local)])
        .expect("release dock");
    assert!(
        effects.iter().any(|effect| matches!(
            effect,
            docking_interaction::SpaceApplyEffect::WindowDockedBack { surface, .. }
                if *surface == floating
        )),
        "期望 WindowDockedBack，实际 {effects:?}"
    );
    assert!(harness.space.floating(floating).is_none());
    assert!(harness.space.main().find_tab(c).is_some());
    assert!(harness.space.validate_all().is_ok());
}

#[test]
fn non_zero_main_origin_tear_out_places_floating_window_in_screen_coordinates() {
    let origin = Vec2::new(100.0, 50.0);
    let (a, b) = (TabId::mint(), TabId::mint());
    let space = DockSpace::new(Tree::new_with_leaf(vec![a, b]).expect("leaf"));
    let style = EguiStyle::default();
    let mut harness = Harness::new(space, style.clone());
    harness.host.origin = origin;
    let main_rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(500.0, 400.0));
    let _ = harness.frame_scoped(Vec::new(), main_rect).expect("warmup");

    // 主面 tab 在局部坐标 (20, 10)（屏幕逻辑 (120, 60)）；拖到局部 (750, 600)
    // 即屏幕逻辑 (850, 650)，位于主面全局矩形 [100..600, 50..450] 之外。
    let _ = harness
        .frame_scoped(vec![press(egui::pos2(20.0, 10.0))], main_rect)
        .expect("press tab");
    let _ = harness
        .frame_scoped(vec![moved(egui::pos2(750.0, 600.0))], main_rect)
        .expect("drag outside");
    let effects = harness
        .frame_scoped(vec![release(egui::pos2(750.0, 600.0))], main_rect)
        .expect("release outside");
    assert!(
        effects.iter().any(|effect| matches!(
            effect,
            docking_interaction::SpaceApplyEffect::FloatingCreated { .. }
        )),
        "期望 FloatingCreated，实际 {effects:?}"
    );
    let floating = harness
        .space
        .floating_ids_by_z_order()
        .into_iter()
        .next()
        .expect("floating surface");
    let window = *harness.space.floating(floating).expect("floating").window();
    assert!(
        (window.pos.x - 850.0).abs() < 0.01 && (window.pos.y - 650.0).abs() < 0.01,
        "非零原点拖出浮窗应落在屏幕逻辑坐标 (850,650)，实际 {:?}",
        window.pos
    );
    assert!(harness.space.validate_all().is_ok());
}

#[test]
fn root_focus_lost_is_suppressed_when_floating_viewport_has_focus() {
    let (a, b) = (TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(Tree::new_with_leaf(vec![a, b]).expect("leaf"));
    let floating = space
        .tear_out_tab(
            b,
            WindowState::new(Vec2::new(300.0, 120.0), Vec2::new(220.0, 160.0)),
        )
        .expect("tear out b");
    // 让主 surface 焦点为 None（尚未在帧末更新 focused 的“主窗切浮窗首帧”）。
    space.focus_main();
    let mut harness = Harness::new(space, EguiStyle::default());
    harness.host.floating_focused = true;
    assert!(harness.interaction.begin_window_drag_at(
        floating,
        Vec2::new(10.0, 10.0),
        Vec2::new(310.0, 130.0)
    ));
    let _ = harness
        .frame_full(Vec::new(), false)
        .1
        .expect("unfocused frame");
    assert!(
        matches!(
            harness.interaction.state(),
            DragState::DraggingWindow { surface, .. } if *surface == floating
        ),
        "主窗失焦但浮窗子视口持焦时不得误发 FocusLost 取消浮窗拖动，实际 {:?}",
        harness.interaction.state()
    );
}

#[test]
fn dragging_window_hover_over_non_button_leaf_area_paints_compass() {
    let (a, b, c) = (TabId::mint(), TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(two_leaves(vec![a], vec![b, c]));
    let floating = space
        .tear_out_tab(
            c,
            WindowState::new(Vec2::new(520.0, 120.0), Vec2::new(240.0, 170.0)),
        )
        .expect("tear out c");
    let style = EguiStyle::default();
    let mut harness = Harness::new(space, style.clone());
    let _ = harness.frame(Vec::new()).expect("warmup");

    let window = *harness.space.floating(floating).expect("floating").window();
    let frame = egui::Rect::from_min_size(
        egui::pos2(window.pos.x, window.pos.y),
        egui::vec2(window.size.x, window.size.y),
    );
    let title = title_bar_rect(frame, &style).center();
    let _ = harness.frame(vec![press(title)]).expect("press title");
    assert!(matches!(
        harness.interaction.state(),
        DragState::DraggingWindow { surface, .. } if *surface == floating
    ));

    let local_viewport = Rect::from_min_max(Vec2::ZERO, Vec2::new(WIDTH, HEIGHT));
    let main_layout = project_with_min(
        harness.space.main(),
        local_viewport,
        &style.core_style(),
        |_| Vec2::new(60.0, 40.0),
    );
    let left_leaf = harness.space.main().find_tab(a).expect("left leaf").0;
    let left_frame = global_leaf_frame(&main_layout, left_leaf);
    let compass = compass_layout(left_frame, &style);
    // 选一个在左叶内、但不在任何罗盘指示器上的点（非按钮区）。
    let mut candidate = None;
    for x in [0.25_f32, 0.35, 0.5, 0.65, 0.75] {
        for y in [0.2_f32, 0.3, 0.5, 0.7, 0.8] {
            let point = egui::pos2(
                left_frame.left() + left_frame.width() * x,
                left_frame.top() + left_frame.height() * y,
            );
            if left_frame.contains(point) && compass.option_at(point).is_none() {
                candidate = Some(point);
                break;
            }
        }
        if candidate.is_some() {
            break;
        }
    }
    let point = candidate.expect("应能找到左叶内非按钮区落点");
    let (output, outcome) = harness.frame_full(vec![moved(point)], true);
    outcome.expect("move over leaf");
    assert!(
        matches!(
            harness.interaction.state(),
            DragState::DraggingWindow { target: None, cursor, .. }
                if (cursor.x - point.x).abs() < 1e-4
                    && (cursor.y - point.y).abs() < 1e-4
        ),
        "非按钮区悬停 target=None，实际 {:?}",
        harness.interaction.state()
    );
    let fills = rect_fills(&output.shapes);
    let compass_count = fills
        .iter()
        .filter(|(_, fill)| *fill == style.dock_compass_fill)
        .count();
    assert!(
        compass_count >= 5,
        "DraggingWindow 悬停目标叶非按钮区仍应绘制罗盘（至少 5 个按钮），实际 {compass_count}，fills={fills:?}"
    );
}

#[test]
fn floating_target_float_fallback_paints_compass_preview_and_ghost() {
    let style = EguiStyle::default();
    let tab = TabId::mint();
    let mut space = DockSpace::new(Tree::new_with_leaf(vec![tab]).expect("leaf"));
    let root = space.main().root().expect("root");
    let active = space.main().active_tab(root).expect("active");
    let size = Vec2::new(260.0, 180.0);
    let floating = space
        .tear_out_tab(active, WindowState::new(Vec2::ZERO, size))
        .expect("tear out");
    let tree = space.floating(floating).expect("floating").tree();
    let leaf = tree.root().expect("float root");
    let content = content_rect(Rect::from_origin_size(Vec2::ZERO, size), &style);
    let layout = project_with_min(tree, content, &style.core_style(), |_| {
        Vec2::new(60.0, 40.0)
    });
    let leaf_frame = global_leaf_frame(&layout, leaf);
    let local_cursor = Vec2::new(leaf_frame.min.x + 12.0, leaf_frame.min.y + 20.0);
    let global_pos = Vec2::new(100.0, 80.0);
    // main_ppp=1.0 / child_ppp=1.25：子视口局部点 → 主逻辑点放大 1.25。
    let main_to_child_scale = 0.8_f32;
    let global_cursor = Vec2::new(
        global_pos.x + local_cursor.x * 1.25,
        global_pos.y + local_cursor.y * 1.25,
    );
    let hit = HitConfig {
        compass_button_size: style.dock_compass_size,
        compass_button_spacing: style.dock_compass_gap,
        ..HitConfig::default()
    };
    let floating_trees = [(floating, tree)];
    let context = OverlayContext {
        hit,
        main_tree: None,
        floating_trees: &floating_trees,
        source_policy: LeafDragPolicy::Free,
        source_leaf: Some(leaf),
        source_surface: None,
        dragging_window: false,
        window_dockable: true,
        dragging_leaf: false,
    };
    let tab_state = DragState::DraggingTab {
        tab,
        origin: global_cursor,
        cursor: global_cursor,
        target: None,
        surface_target: Some(SurfaceDropTarget::Float { at: global_cursor }),
    };
    let leaf_state = DragState::DraggingLeaf {
        leaf,
        origin: global_cursor,
        cursor: global_cursor,
        target: None,
        surface_target: Some(SurfaceDropTarget::Float { at: global_cursor }),
    };
    for state in [tab_state, leaf_state] {
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(WIDTH, HEIGHT),
            )),
            ..Default::default()
        };
        let mut output = ctx.run_ui(raw, |ui| {
            draw_floating_target_with_global_scale(
                ui,
                &state,
                floating,
                &layout,
                &style,
                global_pos,
                Some("floating tab"),
                &context,
                main_to_child_scale,
            );
        });
        output.textures_delta.clear();
        let fills = rect_fills(&output.shapes);
        let compass_count = fills
            .iter()
            .filter(|(_, fill)| *fill == style.dock_compass_fill)
            .count();
        assert!(
            compass_count >= 5,
            "Float 回落也应绘制悬停罗盘，实际 {compass_count}，fills={fills:?}"
        );
        assert!(
            fills
                .iter()
                .any(|(_, fill)| *fill == style.drop_preview_fill),
            "Float 回落应绘制落点预览"
        );
        assert!(
            fills.iter().any(|(_, fill)| *fill == style.ghost_fill),
            "Float 回落应绘制拖拽 ghost"
        );
        assert!(
            fills.iter().any(|(rect, fill)| {
                *fill == style.dock_compass_fill
                    && rect.width() > 0.0
                    && rect.height() > 0.0
                    && egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(size.x, size.y))
                        .contains_rect(*rect)
            }),
            "罗盘应绘制在目标浮窗子视口局部坐标内"
        );
    }
}

#[test]
fn separator_grab_margin_wires_into_space_scene_for_space_backend() {
    let (a, b) = (TabId::mint(), TabId::mint());
    let space = DockSpace::new(two_leaves(vec![a], vec![b]));
    let style = EguiStyle {
        separator_grab_margin: 6.0,
        ..EguiStyle::default()
    };
    let mut harness = Harness::new(space, style.clone());
    let _ = harness.frame(Vec::new()).expect("warmup");
    let layout = project_with_min(
        harness.space.main(),
        Rect::from_min_max(Vec2::ZERO, Vec2::new(WIDTH, HEIGHT)),
        &style.core_style(),
        |_| Vec2::new(60.0, 40.0),
    );
    let separator = layout.separators()[0];
    let edge = egui::pos2(
        separator.rect.max.x + 3.0,
        (separator.rect.min.y + separator.rect.max.y) * 0.5,
    );
    assert!(!separator.rect.contains(Vec2::new(edge.x, edge.y)));
    let _ = harness.frame(vec![press(edge)]).expect("press margin edge");
    assert!(matches!(
        harness.interaction.state(),
        DragState::DraggingSplit {
            split,
            index: 0,
            surface: None,
            ..
        } if *split == separator.split
    ));
}
