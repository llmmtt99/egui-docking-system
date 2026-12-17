//! 回归测试：NativeViewportHost 子视口局部坐标与输入回传、单 tab
//! 浮窗再浮出时宿主源窗销毁、同帧命令失败仍完成宿主同步。

use std::collections::HashMap;
use std::sync::{Arc, Mutex};

use docking_core::{
    project, Axis, ClosePolicy, DockSpace, Rect as CoreRect, SurfaceError, SurfaceId, TabId, Tree,
    Vec2, WindowState,
};
use docking_egui::window::{title_bar_rect, title_close_rect, window_frame};
use docking_egui::{
    DockArea, EguiStyle, FloatingWindowSpec, InViewportWindowHost, NativeViewportHost,
    PlatformHost, PlatformWindowRecord, TabViewer, ViewportMetrics, WindowFrameResult, WorkArea,
};
use docking_interaction::{
    Config, DragState, DropTarget, Event, Interaction, PointerHit, Scene, SpaceApplyEffect,
    SpaceApplyError, SurfaceDropTarget,
};

const SEED: u64 = 0x15F1_0001;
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

// ---------------------------------------------------------------------------
// NativeViewportHost 子视口 mock 渲染器：同步执行子视口 pass 并注入输入
// ---------------------------------------------------------------------------

#[derive(Default)]
struct ChildFrame {
    size: Vec2,
    events: Vec<egui::Event>,
}

#[derive(Clone, Debug)]
struct ChildRequest {
    viewport_id: egui::ViewportId,
    position: Option<egui::Pos2>,
    inner_size: Option<egui::Vec2>,
}

#[derive(Clone, Debug)]
struct ChildReport {
    viewport_id: egui::ViewportId,
    clip_rect: egui::Rect,
    max_rect: egui::Rect,
    shape_clip_rects: Vec<egui::Rect>,
    shape_bounds: egui::Rect,
}

#[derive(Default)]
struct ChildScript {
    time: f64,
    frames: HashMap<egui::ViewportId, ChildFrame>,
    requests: Vec<ChildRequest>,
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
            guard.requests.push(ChildRequest {
                viewport_id: id,
                position: builder.position,
                inner_size: builder.inner_size,
            });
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
        let mut clip_rect = egui::Rect::NOTHING;
        let mut max_rect = egui::Rect::NOTHING;
        let mut output = child_ctx.run_ui(raw, |ui| {
            clip_rect = ui.clip_rect();
            max_rect = ui.max_rect();
            viewport_ui_cb(ui);
        });
        let mut shape_clip_rects = Vec::new();
        let mut shape_bounds = egui::Rect::NOTHING;
        for clipped in &output.shapes {
            let bounds = clipped.shape.visual_bounding_rect();
            if bounds.is_positive() {
                shape_bounds = shape_bounds.union(bounds);
            }
            shape_clip_rects.push(clipped.clip_rect);
        }
        output.textures_delta.clear();
        shared
            .lock()
            .expect("child script lock")
            .reports
            .push(ChildReport {
                viewport_id: id,
                clip_rect,
                max_rect,
                shape_clip_rects,
                shape_bounds,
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
}

impl NativeHarness {
    fn new(space: DockSpace) -> Self {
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
            focused: true,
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
}

// ---------------------------------------------------------------------------
// Blocking #1：NativeViewportHost 子视口局部坐标与裁剪
// ---------------------------------------------------------------------------

#[test]
fn native_viewport_child_draws_and_clips_in_local_viewport_coordinates() {
    let (main_tab, float_tab) = (TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(Tree::new_with_leaf(vec![main_tab, float_tab]).expect("leaf"));
    let pos = Vec2::new(300.0, 120.0);
    let size = Vec2::new(260.0, 180.0);
    let floating = space
        .tear_out_tab(float_tab, WindowState::new(pos, size))
        .expect("tear out");
    let viewport_id = NativeViewportHost::viewport_id(floating);

    let mut harness = NativeHarness::new(space);
    harness.stage_child(floating, size, Vec::new());
    assert!(harness.frame(Vec::new()).expect("frame").is_empty());

    let guard = harness.script.lock().expect("child script lock");
    let request = guard
        .requests
        .iter()
        .find(|request| request.viewport_id == viewport_id)
        .expect("child viewport requested");
    assert_eq!(request.position, Some(egui::pos2(pos.x, pos.y)));
    assert_eq!(request.inner_size, Some(egui::vec2(size.x, size.y)));

    let report = guard
        .reports
        .iter()
        .find(|report| report.viewport_id == viewport_id)
        .expect("child viewport rendered");
    let eps = 0.5;
    for rect in [report.clip_rect, report.max_rect] {
        assert!(
            rect.min.x >= -eps
                && rect.min.y >= -eps
                && rect.max.x <= size.x + eps
                && rect.max.y <= size.y + eps,
            "子视口 Ui 坐标/裁剪必须落在局部 (0,0)..size，实际 {rect:?}"
        );
    }
    for rect in &report.shape_clip_rects {
        assert!(
            rect.min.x >= -eps
                && rect.min.y >= -eps
                && rect.max.x <= size.x + eps
                && rect.max.y <= size.y + eps,
            "子视口绘制裁剪必须局限在局部窗口矩形内，实际 {rect:?}"
        );
    }
    let bounds = report.shape_bounds;
    assert!(
        bounds.is_positive(),
        "浮窗内容必须实际绘制，bounds={bounds:?}"
    );
    assert!(
        bounds.min.x >= -eps
            && bounds.min.y >= -eps
            && bounds.max.x <= size.x + eps
            && bounds.max.y <= size.y + eps,
        "子视口绘制形状不得再偏移全局 spec.pos={pos:?}，实际 bounds={bounds:?}"
    );
    assert!(
        (bounds.width() - size.x).abs() <= 2.0 && (bounds.height() - size.y).abs() <= 2.0,
        "外框应覆盖局部矩形 (0,0)..size，实际 bounds={bounds:?}"
    );
}

#[test]
fn native_viewport_embedded_fallback_uses_global_spec_without_double_offset() {
    let ctx = egui::Context::default();
    assert!(
        ctx.embed_viewports(),
        "测试前提：默认无头 Context 启用嵌入回退"
    );
    let mut host = NativeViewportHost::new(work_area());
    let surface = {
        let mut space = DockSpace::new(Tree::new_with_leaf(vec![TabId::mint()]).expect("leaf"));
        let extra = TabId::mint();
        let root = space.main().root().expect("root");
        space
            .main_mut()
            .split_leaf(root, Axis::Horizontal, vec![extra], false)
            .expect("split");
        space
            .tear_out_tab(extra, WindowState::default())
            .expect("tear out")
    };
    let pos = Vec2::new(300.0, 120.0);
    let size = Vec2::new(260.0, 180.0);
    let specs = vec![FloatingWindowSpec {
        surface,
        title: "floating".to_owned(),
        pos,
        size,
        z_order: 1,
        focused: true,
    }];
    let mut drawn_positions = Vec::new();
    let mut shapes = Vec::new();
    // egui::Window 的 Area 有淡入动画：第一帧只建立图层，第二帧时间推进后
    // 才输出不透明形状，因此跑两帧再检查实际绘制位置。
    for time in [0.0_f64, 1.0_f64] {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_max(
                egui::pos2(0.0, 0.0),
                egui::pos2(WIDTH, HEIGHT),
            )),
            time: Some(time),
            ..Default::default()
        };
        let mut output = ctx.run_ui(raw, |ui| {
            let ctx = ui.ctx().clone();
            let mut draw =
                |ui: &mut egui::Ui, spec: &FloatingWindowSpec, result: &mut WindowFrameResult| {
                    drawn_positions.push(spec.pos);
                    let frame = window_frame(spec);
                    ui.painter().rect_filled(frame, 0.0, egui::Color32::RED);
                    *result = WindowFrameResult {
                        frame: Some(frame),
                        ..WindowFrameResult::default()
                    };
                };
            host.show_windows(&ctx, &specs, &mut draw);
        });
        output.textures_delta.clear();
        shapes = output.shapes;
    }
    assert!(!drawn_positions.is_empty(), "嵌入回退必须调用 draw");
    assert!(
        drawn_positions.iter().all(|drawn| *drawn == pos),
        "嵌入回退必须传全局 spec，实际 {drawn_positions:?}"
    );
    assert!(
        host.take_window_events().is_empty(),
        "嵌入回退的输入由主视口采集，宿主不得重复回传"
    );
    let shape_rects: Vec<egui::Rect> = shapes
        .iter()
        .map(|clipped| clipped.shape.visual_bounding_rect())
        .filter(|rect| rect.is_positive())
        .collect();
    let bounds = shape_rects
        .iter()
        .copied()
        .fold(egui::Rect::NOTHING, |acc, rect| acc.union(rect));
    assert!(
        (bounds.min.x - pos.x).abs() <= 1.0
            && (bounds.min.y - pos.y).abs() <= 1.0
            && (bounds.max.x - (pos.x + size.x)).abs() <= 1.0
            && (bounds.max.y - (pos.y + size.y)).abs() <= 1.0,
        "嵌入回退窗口应绘制在全局 pos..pos+size，实际 bounds={bounds:?}, shapes={shape_rects:?}"
    );
}

// ---------------------------------------------------------------------------
// Blocking #2：egui 独立 viewport 子窗输入回传驱动置顶 / 关闭 / 标题栏拖动
// ---------------------------------------------------------------------------

#[test]
fn native_viewport_child_pointer_events_bring_window_to_front() {
    let (a, b, c) = (TabId::mint(), TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(Tree::new_with_leaf(vec![a, b, c]).expect("leaf"));
    let first = space
        .tear_out_tab(
            a,
            WindowState::new(Vec2::new(80.0, 80.0), Vec2::new(260.0, 180.0)),
        )
        .expect("tear out a");
    let second = space
        .tear_out_tab(
            b,
            WindowState::new(Vec2::new(400.0, 80.0), Vec2::new(260.0, 180.0)),
        )
        .expect("tear out b");
    assert_eq!(space.focused(), Some(second));
    let size = Vec2::new(260.0, 180.0);
    let mut harness = NativeHarness::new(space);
    harness.stage_child(first, size, Vec::new());
    harness.stage_child(second, size, Vec::new());
    assert!(harness.frame(Vec::new()).expect("warmup").is_empty());
    assert_eq!(harness.host.z_order(), vec![second, first]);

    // 点击低层窗口 first 的内容区（局部坐标），经宿主换算为全局坐标驱动置顶。
    let local = egui::pos2(130.0, 120.0);
    harness.stage_child(first, size, vec![press(local)]);
    harness.stage_child(second, size, Vec::new());
    let effects = harness.frame(Vec::new()).expect("press first body");
    assert_eq!(
        effects,
        vec![SpaceApplyEffect::FocusChanged {
            focused: Some(first)
        }]
    );
    assert_eq!(harness.space.focused(), Some(first));
    assert!(harness.space.is_in_front_of(first, second));
    assert_eq!(harness.host.z_order(), vec![first, second]);
    assert_eq!(harness.host.focused(), Some(first));

    harness.stage_child(first, size, vec![release(local)]);
    harness.stage_child(second, size, Vec::new());
    assert!(harness.frame(Vec::new()).expect("release body").is_empty());
}

#[test]
fn native_viewport_child_close_button_drives_close_policy() {
    let (a, b, c) = (TabId::mint(), TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(Tree::new_with_leaf(vec![a, b, c]).expect("leaf"));
    let pos = Vec2::new(300.0, 120.0);
    let size = Vec2::new(260.0, 180.0);
    let floating = space
        .tear_out_tab(c, WindowState::new(pos, size))
        .expect("tear out c");
    space
        .set_close_policy(floating, ClosePolicy::Delete)
        .expect("delete policy");
    let mut harness = NativeHarness::new(space);
    harness.stage_child(floating, size, Vec::new());
    assert!(harness.frame(Vec::new()).expect("warmup").is_empty());
    assert!(harness.host.window_record(floating).is_some());

    let style = harness.style.clone();
    let local_frame = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(size.x, size.y));
    let close = title_close_rect(title_bar_rect(local_frame, &style), &style).center();
    harness.stage_child(floating, size, vec![press(close)]);
    let effects = harness.frame(Vec::new()).expect("press close");
    assert_eq!(
        effects,
        vec![SpaceApplyEffect::FloatingClosed {
            surface: floating,
            policy: ClosePolicy::Delete,
            destroyed: true,
        }]
    );
    assert!(harness.space.floating(floating).is_none());
    assert!(
        harness.host.window_record(floating).is_none(),
        "关闭删除后宿主记录必须移除"
    );
    assert_eq!(harness.space.floating_count(), 0);
}

#[test]
fn native_viewport_child_title_drag_moves_window_and_docks_back() {
    let (a, b, c) = (TabId::mint(), TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(two_leaves(vec![a], vec![b, c]));
    let pos = Vec2::new(450.0, 120.0);
    let size = Vec2::new(280.0, 180.0);
    let floating = space
        .tear_out_tab(c, WindowState::new(pos, size))
        .expect("tear out c");
    let left_leaf = space.main().find_tab(a).expect("a leaf").0;
    let mut harness = NativeHarness::new(space);
    harness.stage_child(floating, size, Vec::new());
    assert!(harness.frame(Vec::new()).expect("warmup").is_empty());

    let press_local = egui::pos2(40.0, 13.0);
    harness.stage_child(floating, size, vec![press(press_local)]);
    assert!(harness.frame(Vec::new()).expect("press title").is_empty());
    assert!(matches!(
        harness.interaction.state(),
        DragState::DraggingWindow { surface, .. } if *surface == floating
    ));

    // 子视口局部指针换算到全局 (198, 300)，落在主面左叶上。
    let target_global = egui::pos2(198.0, 300.0);
    let move_local = egui::pos2(target_global.x - pos.x, target_global.y - pos.y);
    harness.stage_child(floating, size, vec![moved(move_local)]);
    let effects = harness.frame(Vec::new()).expect("move window");
    assert_eq!(effects, vec![SpaceApplyEffect::Updated]);
    let window = harness
        .space
        .floating(floating)
        .expect("still floating")
        .window();
    assert!((window.pos.x - 158.0).abs() < 1e-4 && (window.pos.y - 287.0).abs() < 1e-4);
    assert!(matches!(
        harness.interaction.state(),
        DragState::DraggingWindow {
            target: Some(SurfaceDropTarget::Main(DropTarget::Append { leaf })),
            ..
        } if *leaf == left_leaf
    ));

    // 窗口已移动到 (158, 287)：同一全局落点对应子视口局部抓取点 (40, 13)。
    harness.stage_child(floating, size, vec![release(press_local)]);
    let effects = harness.frame(Vec::new()).expect("release dock");
    assert_eq!(
        effects,
        vec![SpaceApplyEffect::WindowDockedBack {
            surface: floating,
            target_leaf: left_leaf,
        }]
    );
    assert!(harness.space.floating(floating).is_none());
    assert!(harness.host.window_record(floating).is_none());
    assert_eq!(harness.space.main().leaf_tabs(left_leaf), Some(&[a, c][..]));
}

// ---------------------------------------------------------------------------
// 通用宿主 wrapper：记录生命周期调用并支持脚本化平台关闭请求
// ---------------------------------------------------------------------------

struct SinkHost {
    inner: InViewportWindowHost,
    pending_close: Vec<SurfaceId>,
    destroyed: Vec<SurfaceId>,
    hidden: Vec<SurfaceId>,
    ensured: Vec<SurfaceId>,
    synced: Vec<(Vec<SurfaceId>, Option<SurfaceId>)>,
}

impl SinkHost {
    fn new() -> Self {
        Self {
            inner: InViewportWindowHost::new(work_area()),
            pending_close: Vec::new(),
            destroyed: Vec::new(),
            hidden: Vec::new(),
            ensured: Vec::new(),
            synced: Vec::new(),
        }
    }

    fn record(&self, surface: SurfaceId) -> Option<&PlatformWindowRecord> {
        self.inner.window_record(surface)
    }

    fn reset_log(&mut self) {
        self.destroyed.clear();
        self.hidden.clear();
        self.ensured.clear();
        self.synced.clear();
    }
}

impl PlatformHost for SinkHost {
    fn viewport_metrics(&self) -> ViewportMetrics {
        self.inner.viewport_metrics()
    }

    fn work_area(&self) -> WorkArea {
        self.inner.work_area()
    }

    fn ensure_window(&mut self, spec: &FloatingWindowSpec) {
        self.ensured.push(spec.surface);
        self.inner.ensure_window(spec);
    }

    fn set_window_geometry(&mut self, surface: SurfaceId, pos: Vec2, size: Vec2) {
        self.inner.set_window_geometry(surface, pos, size);
    }

    fn hide_window(&mut self, surface: SurfaceId) {
        self.hidden.push(surface);
        self.inner.hide_window(surface);
    }

    fn show_window(&mut self, surface: SurfaceId) {
        self.inner.show_window(surface);
    }

    fn destroy_window(&mut self, surface: SurfaceId) {
        self.destroyed.push(surface);
        self.inner.destroy_window(surface);
    }

    fn sync_z_order(&mut self, order_front_to_back: &[SurfaceId], focused: Option<SurfaceId>) {
        self.synced.push((order_front_to_back.to_vec(), focused));
        self.inner.sync_z_order(order_front_to_back, focused);
    }

    fn take_close_requests(&mut self) -> Vec<SurfaceId> {
        let mut requests = std::mem::take(&mut self.pending_close);
        requests.extend(self.inner.take_close_requests());
        requests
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

struct HeadlessHarness<H: PlatformHost> {
    ctx: egui::Context,
    space: DockSpace,
    interaction: Interaction,
    viewer: Tabs,
    style: EguiStyle,
    host: H,
    time: f64,
}

impl<H: PlatformHost> HeadlessHarness<H> {
    fn new(space: DockSpace, host: H) -> Self {
        Self {
            ctx: egui::Context::default(),
            space,
            interaction: Interaction::new(Config::default()),
            viewer: Tabs,
            style: EguiStyle::default(),
            host,
            time: 0.0,
        }
    }

    fn frame(
        &mut self,
        events: Vec<egui::Event>,
    ) -> Result<Vec<SpaceApplyEffect>, SpaceApplyError> {
        self.time += 0.016;
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_max(
                egui::pos2(0.0, 0.0),
                egui::pos2(WIDTH, HEIGHT),
            )),
            events,
            time: Some(self.time),
            focused: true,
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
}

// ---------------------------------------------------------------------------
// Blocking #3：单 tab 浮窗再浮出后旧源窗口在宿主被精确销毁
// ---------------------------------------------------------------------------

#[test]
fn single_tab_refloat_destroys_old_source_window_once_without_residual_record() {
    let (a, b) = (TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(Tree::new_with_leaf(vec![a, b]).expect("leaf"));
    let old = space
        .tear_out_tab(
            b,
            WindowState::new(Vec2::new(120.0, 100.0), Vec2::new(260.0, 180.0)),
        )
        .expect("tear out b");
    let main_leaf = space.main().find_tab(a).expect("a leaf").0;
    let mut harness = HeadlessHarness::new(space, SinkHost::new());
    assert!(harness.frame(Vec::new()).expect("warmup").is_empty());
    assert!(harness.host.record(old).is_some(), "宿主应已记录旧浮窗");
    harness.host.reset_log();

    // 准备状态机：下一帧松手落在主视口外，会产出 MoveTab { tab: b, target: Float }。
    let layout = project(
        harness.space.main(),
        CoreRect::from_min_max(Vec2::ZERO, Vec2::new(WIDTH, HEIGHT)),
        &harness.style.core_style(),
    );
    let scene = Scene::new(&layout, harness.space.main());
    let origin = Vec2::new(100.0, 20.0);
    let _ = harness.interaction.step(
        Event::PointerDown {
            at: origin,
            hit: PointerHit::Tab {
                leaf: main_leaf,
                tab: b,
            },
        },
        &scene,
    );
    let _ = harness.interaction.step(
        Event::PointerMove {
            at: Vec2::new(160.0, 160.0),
        },
        &scene,
    );
    assert!(matches!(
        harness.interaction.state(),
        DragState::DraggingTab { tab, .. } if *tab == b
    ));

    let outside = egui::pos2(-40.0, 30.0);
    let effects = harness
        .frame(vec![release(outside)])
        .expect("refloat frame");
    let new = match effects.as_slice() {
        [SpaceApplyEffect::FloatingCreated { surface, tabs }] => {
            assert_eq!(tabs, &vec![b]);
            *surface
        }
        other => panic!("expected single FloatingCreated, got {other:?}"),
    };
    assert_ne!(new, old);
    assert!(harness.space.floating(old).is_none());
    assert!(harness.space.floating(new).is_some());
    assert!(harness
        .space
        .floating(new)
        .expect("new floating")
        .tree()
        .find_tab(b)
        .is_some());
    assert_eq!(
        harness.host.destroyed,
        vec![old],
        "宿主必须且只能对旧源 SurfaceId 调用一次 destroy_window"
    );
    assert!(harness.host.record(old).is_none(), "旧源宿主记录不得残留");
    assert!(
        harness.host.record(new).is_some(),
        "新浮窗必须 ensure_window"
    );
    assert!(harness.host.ensured.contains(&new));
    assert_eq!(harness.host.inner.z_order(), vec![new]);
    assert_eq!(harness.space.floating_count(), 1);
}

// ---------------------------------------------------------------------------
// non-blocking #5：同帧首条成功、第二条失败仍完成宿主同步并返回错误
// ---------------------------------------------------------------------------

#[test]
fn same_frame_success_then_failure_still_syncs_host_and_returns_error() {
    let (a, b, c, d) = (TabId::mint(), TabId::mint(), TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(Tree::new_with_leaf(vec![a, b, c, d]).expect("leaf"));
    let hide = space
        .tear_out_tab(
            a,
            WindowState::new(Vec2::new(60.0, 80.0), Vec2::new(260.0, 180.0)),
        )
        .expect("tear out a");
    let visible = space
        .tear_out_tab(
            b,
            WindowState::new(Vec2::new(400.0, 80.0), Vec2::new(260.0, 180.0)),
        )
        .expect("tear out b");
    let temp = space
        .tear_out_tab(
            d,
            WindowState::new(Vec2::new(60.0, 300.0), Vec2::new(180.0, 120.0)),
        )
        .expect("tear out d");
    space
        .set_close_policy(temp, ClosePolicy::Delete)
        .expect("delete policy");
    space.close_floating(temp).expect("close temp");
    let missing = temp;
    assert!(space.floating(missing).is_none());

    let mut harness = HeadlessHarness::new(space, SinkHost::new());
    assert!(harness.frame(Vec::new()).expect("warmup").is_empty());
    assert!(harness.host.record(hide).is_some());
    assert!(harness.host.record(visible).is_some());
    harness.host.reset_log();
    harness.host.pending_close = vec![hide, missing];

    let outcome = harness.frame(Vec::new());
    assert_eq!(
        outcome,
        Err(SpaceApplyError::Surface(SurfaceError::SurfaceNotFound {
            surface: missing
        }))
    );
    // 首条 CloseFloating(Hide) 保持生效。
    assert!(harness.space.floating(hide).is_some());
    assert!(
        !harness
            .space
            .floating(hide)
            .expect("hidden surface")
            .window()
            .visible
    );
    assert!(harness.host.hidden.contains(&hide));
    assert!(harness.host.destroyed.is_empty());

    // 即使第二条失败，存活可见窗口仍 ensure_window，并执行 sync_z_order。
    assert!(
        harness.host.ensured.contains(&visible),
        "存活可见窗口必须 ensure_window，实际 {:?}",
        harness.host.ensured
    );
    assert!(
        !harness.host.ensured.contains(&hide),
        "隐藏浮窗不应进入 ensure_window"
    );
    let expected_order = harness.space.floating_ids_by_z_order();
    let expected_focused = harness.space.focused();
    assert_eq!(
        harness.host.synced.last(),
        Some(&(expected_order, expected_focused)),
        "失败帧仍须把最新 z_order 与焦点同步到宿主"
    );
    assert!(harness.host.record(visible).is_some());
    assert!(!harness.host.record(hide).expect("hide record kept").visible);
}
