//! Stage 2 独立 QA 跨 crate 回归：
//! 只通过三个 crate 的公开 API 验证 Stage 1 的 8 项缺陷根因已消除：
//! - 非零主视口原点与多屏负坐标下浮窗拖出 / 回停坐标一致；
//! - 多屏负坐标不被裁剪，1.0x↔1.25x 混合 DPI 连续拖动写入/回读不动点、无乒乓；
//! - egui 独立 viewport 子窗（浮窗）内点击 / 跨 DPI 命中换算一致；
//! - `sync_z_order` 焦点边沿触发、跨窗拖动不被根视口 FocusLost 取消、浮窗外拖后键盘输入可用；
//! - `DraggingWindow` 悬停目标浮窗叶非按钮区仍绘制罗盘；
//! - 分隔条 `separator_grab_margin` 主面 / 浮窗边缘热区起拖；
//! - 浮窗外框在内容之后绘制；
//! - `demo.rs` 的 `NativeViewports` 使用视口全局工作区而非局部 `content_rect`。

#[path = "../crates/docking-egui/examples/demo.rs"]
#[allow(dead_code)]
mod demo;

use std::sync::{Arc, Mutex};

use docking_core::{
    project_with_min, Axis, DockSpace, Layout, NodeId, Rect, SurfaceId, TabId, Tree, Vec2,
    WindowState,
};
use docking_egui::overlay::compass_layout;
use docking_egui::window::content_rect;
use docking_egui::{
    DockArea, EguiStyle, FloatingWindowSpec, InViewportWindowHost, NativeViewportHost,
    PlatformHost, TabViewer, WindowFrameResult, WorkArea,
};
use docking_interaction::{
    Config, DragState, Event, Interaction, SpaceApplyEffect, SurfaceDropTarget,
};

const SEED: u64 = 0xD025_0002;
const WIDTH: f32 = 900.0;
const HEIGHT: f32 = 700.0;
const TAB_MIN: Vec2 = Vec2::new(60.0, 40.0);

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
        TAB_MIN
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

fn leaf_frame_in_layout(layout: &Layout, leaf: NodeId) -> egui::Rect {
    let content = layout.rect_of(leaf).expect("leaf content");
    let bar = layout.tab_bar_of(leaf).expect("leaf tab bar");
    let to_rect = |rect: Rect| {
        egui::Rect::from_min_max(
            egui::pos2(rect.min.x, rect.min.y),
            egui::pos2(rect.max.x, rect.max.y),
        )
    };
    to_rect(content).union(to_rect(bar))
}

/// 注入主视口原点 / 浮窗焦点状态 / 越界策略的最小 `PlatformHost`（嵌入 `egui::Window` 渲染）。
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
    fn viewport_metrics(&self) -> docking_interaction::platform::ViewportMetrics {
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

    fn take_window_events(&mut self) -> Vec<Event> {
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
    fn new(space: DockSpace, style: EguiStyle, origin: Vec2) -> Self {
        Self {
            ctx: egui::Context::default(),
            space,
            interaction: Interaction::new(Config::default()),
            viewer: Tabs,
            style,
            host: TestHost::new(origin),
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
    ) -> (
        egui::FullOutput,
        Result<Vec<SpaceApplyEffect>, docking_interaction::SpaceApplyError>,
    ) {
        let raw = self.raw(events, true);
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
    ) -> Result<Vec<SpaceApplyEffect>, docking_interaction::SpaceApplyError> {
        self.frame_full(events).1
    }
}

fn collect_rect_shapes(
    shape: &egui::Shape,
    out: &mut Vec<(egui::Rect, egui::Color32, egui::Stroke)>,
) {
    match shape {
        egui::Shape::Rect(rect_shape) => {
            out.push((rect_shape.rect, rect_shape.fill, rect_shape.stroke));
        }
        egui::Shape::Vec(shapes) => {
            for shape in shapes {
                collect_rect_shapes(shape, out);
            }
        }
        _ => {}
    }
}

fn output_rect_shapes(
    shapes: &[egui::epaint::ClippedShape],
) -> Vec<(egui::Rect, egui::Color32, egui::Stroke)> {
    let mut out = Vec::new();
    for clipped in shapes {
        collect_rect_shapes(&clipped.shape, &mut out);
    }
    out
}

fn root_raw_with_viewport(
    main_ppp: f32,
    focused: bool,
    time: f64,
    size: egui::Vec2,
) -> egui::RawInput {
    egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
        focused,
        time: Some(time),
        viewports: std::iter::once((
            egui::ViewportId::ROOT,
            egui::ViewportInfo {
                inner_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                outer_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                native_pixels_per_point: Some(main_ppp),
                ..Default::default()
            },
        ))
        .collect(),
        ..Default::default()
    }
}

struct ImmediateSim {
    outer: Option<egui::Rect>,
    inner: Option<egui::Rect>,
    child_ppp: f32,
    focused: bool,
    default_size: egui::Vec2,
    scripted: Vec<Vec<egui::Event>>,
    child_call: usize,
}

impl ImmediateSim {
    fn new(child_ppp: f32, focused: bool, default_size: egui::Vec2) -> Self {
        Self {
            outer: None,
            inner: None,
            child_ppp,
            focused,
            default_size,
            scripted: Vec::new(),
            child_call: 0,
        }
    }
}

/// 安装最小即时子视口渲染器：按 `ImmediateSim` 模拟 OS 回送的 outer/inner rect。
fn install_immediate_renderer(sim: Arc<Mutex<ImmediateSim>>) {
    egui::Context::set_immediate_viewport_renderer(move |child_ctx, immediate| {
        let egui::ImmediateViewport {
            ids,
            builder,
            mut viewport_ui_cb,
        } = immediate;
        let (size, outer, inner, child_ppp, focused, events) = {
            let mut guard = sim.lock().expect("sim lock");
            let size = builder.inner_size.unwrap_or(guard.default_size);
            if guard.outer.is_none() {
                let pos = builder.position.unwrap_or(egui::pos2(0.0, 0.0));
                guard.outer = Some(egui::Rect::from_min_size(pos, size));
            }
            if guard.inner.is_none() {
                let outer = guard.outer.expect("outer rect");
                guard.inner = Some(egui::Rect::from_min_size(outer.min, size));
            }
            let events = guard
                .scripted
                .get(guard.child_call)
                .cloned()
                .unwrap_or_default();
            let values = (
                size,
                guard.outer,
                guard.inner,
                guard.child_ppp,
                guard.focused,
                events,
            );
            guard.child_call += 1;
            values
        };
        let mut raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            events,
            time: Some(1.0),
            focused,
            ..Default::default()
        };
        raw.viewport_id = ids.this;
        raw.viewports.insert(
            ids.this,
            egui::ViewportInfo {
                outer_rect: outer,
                inner_rect: inner,
                native_pixels_per_point: Some(child_ppp),
                ..Default::default()
            },
        );
        let mut output = child_ctx.run_ui(raw, |ui| {
            viewport_ui_cb(ui);
        });
        output.textures_delta.clear();
    });
}

fn dump_textures(mut output: egui::FullOutput) -> egui::FullOutput {
    output.textures_delta.clear();
    output
}

fn viewport_commands(
    output: &egui::FullOutput,
    id: egui::ViewportId,
) -> Vec<egui::ViewportCommand> {
    output
        .viewport_output
        .get(&id)
        .map(|viewport| viewport.commands.clone())
        .unwrap_or_default()
}

fn outer_positions(output: &egui::FullOutput, id: egui::ViewportId) -> Vec<egui::Pos2> {
    viewport_commands(output, id)
        .into_iter()
        .filter_map(|command| match command {
            egui::ViewportCommand::OuterPosition(pos) => Some(pos),
            _ => None,
        })
        .collect()
}

#[test]
fn nonzero_origin_negative_coords_floating_drag_and_dock_back_stay_in_screen_space() {
    let origin = Vec2::new(-600.0, -400.0);
    let (a, b, c) = (TabId::mint(), TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(two_leaves(vec![a], vec![b, c]));
    let float_pos = Vec2::new(-460.0, -320.0);
    let float_size = Vec2::new(260.0, 180.0);
    let floating = space
        .tear_out_tab(c, WindowState::new(float_pos, float_size))
        .expect("tear out c");
    let style = EguiStyle::default();
    let mut harness = Harness::new(space, style.clone(), origin);
    let _ = harness.frame(Vec::new()).expect("warmup");

    let grab = Vec2::new(30.0, 12.0);
    let press_global = Vec2::new(float_pos.x + grab.x, float_pos.y + grab.y);
    let press_local = egui::pos2(press_global.x - origin.x, press_global.y - origin.y);
    let _ = harness
        .frame(vec![press(press_local)])
        .expect("press title");
    assert!(
        matches!(
            harness.interaction.state(),
            DragState::DraggingWindow { surface, cursor, .. }
                if *surface == floating
                    && (cursor.x - press_global.x).abs() < 1e-3
                    && (cursor.y - press_global.y).abs() < 1e-3
        ),
        "标题栏按下的屏幕逻辑坐标应与 main_viewport_origin 平移一致，实际 {:?}",
        harness.interaction.state()
    );

    // 拖到主窗左上方之外的负坐标区域（仍保持单一屏幕逻辑坐标系，禁止夹到 >= 0）。
    let target_global = Vec2::new(-580.0, -380.0);
    let target_local = egui::pos2(target_global.x - origin.x, target_global.y - origin.y);
    let _ = harness.frame(vec![moved(target_local)]).expect("move");
    let window = *harness.space.floating(floating).expect("floating").window();
    assert!(
        (window.pos.x - (target_global.x - grab.x)).abs() < 0.01
            && (window.pos.y - (target_global.y - grab.y)).abs() < 0.01
            && window.pos.x < 0.0
            && window.pos.y < 0.0,
        "负主屏原点下浮窗拖到负坐标必须保持屏幕逻辑坐标 ({}, {})，实际 {:?}",
        target_global.x - grab.x,
        target_global.y - grab.y,
        window.pos
    );

    // 空帧不得把负坐标夹回 0（无滞后回读震荡）。
    let _ = harness.frame(Vec::new()).expect("idle frame");
    let window_after = *harness.space.floating(floating).expect("floating").window();
    assert_eq!(window_after.pos, window.pos, "空帧不得改写浮窗位置");

    // 移到主面左叶罗盘中心并松手：整窗应回停主面并销毁浮窗。
    let main_global_viewport = Rect::from_min_max(
        Vec2::new(origin.x, origin.y),
        Vec2::new(origin.x + WIDTH, origin.y + HEIGHT),
    );
    let main_layout = project_with_min(
        harness.space.main(),
        main_global_viewport,
        &style.core_style(),
        |_| TAB_MIN,
    );
    let left_leaf = harness.space.main().find_tab(a).expect("left leaf").0;
    let left_frame = leaf_frame_in_layout(&main_layout, left_leaf);
    let center_global = compass_layout(left_frame, &style).center.center();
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
            SpaceApplyEffect::WindowDockedBack { surface, .. } if *surface == floating
        )),
        "期望 WindowDockedBack，实际 {effects:?}"
    );
    assert!(harness.space.floating(floating).is_none());
    assert!(harness.space.main().find_tab(c).is_some());
    assert!(harness.space.validate_all().is_ok());
}

#[test]
fn native_platform_preserves_negative_multimonitor_coordinates_when_allowing_outside() {
    let work = WorkArea::from_origin_size(Vec2::ZERO, Vec2::new(1920.0, 1080.0));
    let mut host = NativeViewportHost::new(work);
    assert!(host.allow_outside_main());
    let size = Vec2::new(260.0, 180.0);
    for pos in [
        Vec2::new(-420.0, -260.0),
        Vec2::new(-1920.0, -1080.0),
        Vec2::new(3200.0, 760.0),
    ] {
        let (clamped_pos, clamped_size) = PlatformHost::clamp_geometry(&host, pos, size);
        assert_eq!(clamped_pos, pos, "allow_outside_main 时不得裁剪多屏负坐标");
        assert_eq!(clamped_size, size);
    }

    let tree = Tree::new_with_leaf(vec![TabId::mint()]).expect("tree");
    let mut space = DockSpace::new(tree);
    let root = space.main().root().expect("root");
    let tab = space.main().active_tab(root).expect("tab");
    let surface = space
        .tear_out_tab(tab, WindowState::new(Vec2::new(-420.0, -260.0), size))
        .expect("tear out");
    let spec = FloatingWindowSpec {
        surface,
        title: "neg".to_owned(),
        pos: Vec2::new(-420.0, -260.0),
        size,
        z_order: 1,
        focused: true,
    };
    PlatformHost::ensure_window(&mut host, &spec);
    assert_eq!(
        host.window_record(surface).expect("record").pos,
        Vec2::new(-420.0, -260.0)
    );
    PlatformHost::set_window_geometry(&mut host, surface, Vec2::new(-700.0, -500.0), size);
    assert_eq!(
        host.window_record(surface).expect("record").pos,
        Vec2::new(-700.0, -500.0)
    );

    // 关闭 allow_outside_main 后恢复有限工作区夹取语义。
    host.set_allow_outside_main(false);
    let (clamped_pos, _) = PlatformHost::clamp_geometry(&host, Vec2::new(-700.0, -500.0), size);
    assert_eq!(clamped_pos, Vec2::ZERO);
}

#[test]
fn native_mixed_dpi_continuous_drag_has_no_ping_pong_or_redundant_geometry_commands() {
    let sim = Arc::new(Mutex::new(ImmediateSim::new(
        1.0,
        true,
        egui::vec2(220.0, 160.0),
    )));
    install_immediate_renderer(Arc::clone(&sim));

    for (main_ppp, child_ppp) in [(1.0_f32, 1.25_f32), (1.25_f32, 1.0_f32)] {
        let initial = Vec2::new(300.0, 120.0);
        let size = Vec2::new(220.0, 160.0);
        let initial_child = egui::pos2(
            initial.x * main_ppp / child_ppp,
            initial.y * main_ppp / child_ppp,
        );
        {
            let mut guard = sim.lock().expect("sim lock");
            guard.outer = Some(egui::Rect::from_min_size(
                initial_child,
                egui::vec2(size.x, size.y),
            ));
            guard.inner = Some(egui::Rect::from_min_size(
                initial_child,
                egui::vec2(size.x, size.y),
            ));
            guard.child_ppp = child_ppp;
            guard.focused = true;
            guard.scripted.clear();
            guard.child_call = 0;
        }

        let ctx = egui::Context::default();
        ctx.set_embed_viewports(false);
        let tab = TabId::mint();
        let mut space = DockSpace::new(Tree::new_with_leaf(vec![tab]).expect("leaf"));
        let root = space.main().root().expect("root");
        let active = space.main().active_tab(root).expect("active");
        let floating = space
            .tear_out_tab(active, WindowState::new(initial, size))
            .expect("tear out");
        let mut host = NativeViewportHost::new(WorkArea::unbounded());
        let mut spec = FloatingWindowSpec {
            surface: floating,
            title: "Mixed DPI".to_owned(),
            pos: initial,
            size,
            z_order: 1,
            focused: true,
        };
        PlatformHost::ensure_window(&mut host, &spec);
        let viewport_id = NativeViewportHost::viewport_id(floating);
        let mut time = 0.0_f64;

        // 第 0 帧：首次观察子视口 DPI；首帧校正坐标应等于 main_ppp/child_ppp 换算值。
        time += 0.016;
        let output = ctx.run_ui(
            root_raw_with_viewport(main_ppp, true, time, egui::vec2(WIDTH, HEIGHT)),
            |ui| {
                PlatformHost::prepare_frame(&mut host, ui.ctx());
                PlatformHost::show_windows(
                    &mut host,
                    ui.ctx(),
                    std::slice::from_ref(&spec),
                    &mut |_ui, _spec, _result| {},
                );
            },
        );
        let output = dump_textures(output);
        let first = outer_positions(&output, viewport_id);
        let first_commands = viewport_commands(&output, viewport_id);
        let child_size = egui::vec2(size.x * main_ppp / child_ppp, size.y * main_ppp / child_ppp);
        if (main_ppp - child_ppp).abs() > 1e-4 {
            assert_eq!(
                first.len(),
                1,
                "main={main_ppp} child={child_ppp}: 首帧应发一次换算后的 OuterPosition，实际 {first:?}"
            );
            assert!(
                (first[0].x - initial_child.x).abs() < 0.01
                    && (first[0].y - initial_child.y).abs() < 0.01,
                "main={main_ppp} child={child_ppp}: 期望 {initial_child:?}，实际 {:?}",
                first[0]
            );
            let first_inner = first_commands
                .iter()
                .find_map(|command| match command {
                    egui::ViewportCommand::InnerSize(size) => Some(*size),
                    _ => None,
                })
                .unwrap_or_else(|| {
                    panic!(
                        "main={main_ppp} child={child_ppp}: 首帧应同时发换算后的 InnerSize，实际 {first_commands:?}"
                    )
                });
            assert!(
                (first_inner.x - child_size.x).abs() < 0.01
                    && (first_inner.y - child_size.y).abs() < 0.01,
                "main={main_ppp} child={child_ppp}: 期望子视口逻辑尺寸 {child_size:?}，实际 {first_inner:?}"
            );
            {
                let mut guard = sim.lock().expect("sim lock");
                let settled_outer = first[0];
                guard.outer = Some(egui::Rect::from_min_size(settled_outer, child_size));
                guard.inner = Some(egui::Rect::from_min_size(settled_outer, first_inner));
            }
        } else {
            let mut guard = sim.lock().expect("sim lock");
            let settled_outer = first.last().copied().unwrap_or(initial_child);
            guard.outer = Some(egui::Rect::from_min_size(settled_outer, child_size));
            guard.inner = Some(egui::Rect::from_min_size(settled_outer, child_size));
        }
        assert!(
            PlatformHost::take_geometry_updates(&mut host).is_empty(),
            "main={main_ppp} child={child_ppp}: 正确换算的初始 outer_rect 不应产生回读更新"
        );

        let mut current = initial;
        for target in [
            Vec2::new(-420.0, -260.0),
            Vec2::new(40.0, 35.0),
            Vec2::new(1400.0, 900.0),
            Vec2::new(760.0, 480.0),
        ] {
            // 拖动帧：本帧 spec 仍为旧位置（show_windows 先读旧几何），帧末才由适配器写出新位置。
            time += 0.016;
            spec.pos = current;
            let output = ctx.run_ui(
                root_raw_with_viewport(main_ppp, true, time, egui::vec2(WIDTH, HEIGHT)),
                |ui| {
                    PlatformHost::prepare_frame(&mut host, ui.ctx());
                    PlatformHost::show_windows(
                        &mut host,
                        ui.ctx(),
                        std::slice::from_ref(&spec),
                        &mut |_ui, _spec, _result| {},
                    );
                    PlatformHost::set_window_geometry(&mut host, floating, target, spec.size);
                },
            );
            let output = dump_textures(output);
            let positions = outer_positions(&output, viewport_id);
            let expected = egui::pos2(
                target.x * main_ppp / child_ppp,
                target.y * main_ppp / child_ppp,
            );
            assert_eq!(
                positions.len(),
                1,
                "main={main_ppp} child={child_ppp} target={target:?}: 每次位置变化只应发一条 OuterPosition，实际 {positions:?}"
            );
            assert!(
                (positions[0].x - expected.x).abs() < 0.01
                    && (positions[0].y - expected.y).abs() < 0.01,
                "main={main_ppp} child={child_ppp}: 期望 {expected:?}，实际 {:?}",
                positions[0]
            );
            assert!(
                viewport_commands(&output, viewport_id)
                    .iter()
                    .all(|command| !matches!(command, egui::ViewportCommand::InnerSize(_))),
                "尺寸未变化时不得重发 InnerSize"
            );
            assert!(
                PlatformHost::take_geometry_updates(&mut host).is_empty(),
                "拖动写入帧不应引入滞后回读更新"
            );
            {
                let mut guard = sim.lock().expect("sim lock");
                let inner = guard
                    .inner
                    .map(|rect| egui::vec2(rect.width(), rect.height()))
                    .unwrap_or(child_size);
                guard.outer = Some(egui::Rect::from_min_size(positions[0], child_size));
                guard.inner = Some(egui::Rect::from_min_size(positions[0], inner));
            }

            // 稳定帧：操作系统回读刚写入的坐标；不得再写回新几何，也不得产生回读更新。
            time += 0.016;
            spec.pos = target;
            let output = ctx.run_ui(
                root_raw_with_viewport(main_ppp, true, time, egui::vec2(WIDTH, HEIGHT)),
                |ui| {
                    PlatformHost::prepare_frame(&mut host, ui.ctx());
                    PlatformHost::show_windows(
                        &mut host,
                        ui.ctx(),
                        std::slice::from_ref(&spec),
                        &mut |_ui, _spec, _result| {},
                    );
                    PlatformHost::set_window_geometry(&mut host, floating, target, spec.size);
                },
            );
            let output = dump_textures(output);
            let updates = PlatformHost::take_geometry_updates(&mut host);
            assert!(
                updates.is_empty(),
                "main={main_ppp} child={child_ppp} target={target:?}: 写出坐标与回读坐标必须严格一致，残留更新 {updates:?}"
            );
            assert!(
                viewport_commands(&output, viewport_id).is_empty(),
                "main={main_ppp} child={child_ppp} target={target:?}: 不动点帧不得重复下发几何命令，实际 {:?}",
                viewport_commands(&output, viewport_id)
            );
            current = target;
        }

        // 尺寸变更：只发一次 InnerSize；下一稳定帧不再重发。
        let new_size = Vec2::new(300.0, 210.0);
        time += 0.016;
        spec.pos = current;
        let output = ctx.run_ui(
            root_raw_with_viewport(main_ppp, true, time, egui::vec2(WIDTH, HEIGHT)),
            |ui| {
                PlatformHost::prepare_frame(&mut host, ui.ctx());
                PlatformHost::show_windows(
                    &mut host,
                    ui.ctx(),
                    std::slice::from_ref(&spec),
                    &mut |_ui, _spec, _result| {},
                );
                PlatformHost::set_window_geometry(&mut host, floating, current, new_size);
            },
        );
        let output = dump_textures(output);
        let commands = viewport_commands(&output, viewport_id);
        let inner_size = commands.iter().find_map(|command| match command {
            egui::ViewportCommand::InnerSize(size) => Some(*size),
            _ => None,
        });
        let inner_size = inner_size.unwrap_or_else(|| {
            panic!("main={main_ppp} child={child_ppp}: 尺寸变更应发 InnerSize，实际 {commands:?}")
        });
        assert!(
            commands
                .iter()
                .all(|command| !matches!(command, egui::ViewportCommand::OuterPosition(_))),
            "位置未变化时不得重发 OuterPosition，实际 {commands:?}"
        );
        {
            let mut guard = sim.lock().expect("sim lock");
            let outer_min = guard.outer.expect("outer rect").min;
            guard.inner = Some(egui::Rect::from_min_size(outer_min, inner_size));
        }
        spec.size = new_size;
        time += 0.016;
        let output = ctx.run_ui(
            root_raw_with_viewport(main_ppp, true, time, egui::vec2(WIDTH, HEIGHT)),
            |ui| {
                PlatformHost::prepare_frame(&mut host, ui.ctx());
                PlatformHost::show_windows(
                    &mut host,
                    ui.ctx(),
                    std::slice::from_ref(&spec),
                    &mut |_ui, _spec, _result| {},
                );
                PlatformHost::set_window_geometry(&mut host, floating, current, new_size);
            },
        );
        let output = dump_textures(output);
        assert!(PlatformHost::take_geometry_updates(&mut host).is_empty());
        assert!(viewport_commands(&output, viewport_id).is_empty());
    }
}

#[test]
fn native_sync_z_order_focus_is_edge_triggered_across_frames_and_transitions() {
    let ctx = egui::Context::default();
    let mut host = NativeViewportHost::new(WorkArea::default());
    let (t1, t2) = (TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(Tree::new_with_leaf(vec![t1, t2]).expect("leaf"));
    let s1 = space
        .tear_out_tab(
            t1,
            WindowState::new(Vec2::new(80.0, 80.0), Vec2::new(220.0, 160.0)),
        )
        .expect("s1");
    let s2 = space
        .tear_out_tab(
            t2,
            WindowState::new(Vec2::new(360.0, 120.0), Vec2::new(220.0, 160.0)),
        )
        .expect("s2");
    let raw = || egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(800.0, 600.0),
        )),
        focused: true,
        ..Default::default()
    };

    let output = ctx.run_ui(raw(), |ui| {
        PlatformHost::prepare_frame(&mut host, ui.ctx());
        PlatformHost::sync_z_order(&mut host, &[s1, s2], Some(s1));
        PlatformHost::sync_z_order(&mut host, &[s1, s2], Some(s1));
    });
    dump_textures(output);
    assert_eq!(
        host.focus_request_count(),
        1,
        "首次切到浮窗 s1 只发一次 Focus"
    );
    assert_eq!(host.focused(), Some(s1));

    for _ in 0..4 {
        let output = ctx.run_ui(raw(), |_ui| {
            PlatformHost::sync_z_order(&mut host, &[s1, s2], Some(s1));
        });
        dump_textures(output);
    }
    assert_eq!(
        host.focus_request_count(),
        1,
        "连续多帧同一焦点不得重复发送 ViewportCommand::Focus"
    );

    // Some(s1) -> Some(s2)：目标变化才发一次。
    let output = ctx.run_ui(raw(), |_ui| {
        PlatformHost::sync_z_order(&mut host, &[s2, s1], Some(s2));
        PlatformHost::sync_z_order(&mut host, &[s2, s1], Some(s2));
    });
    dump_textures(output);
    assert_eq!(host.focus_request_count(), 2);
    assert_eq!(host.focused(), Some(s2));
    assert_eq!(host.z_order(), &[s2, s1]);

    for _ in 0..3 {
        let output = ctx.run_ui(raw(), |_ui| {
            PlatformHost::sync_z_order(&mut host, &[s2, s1], Some(s2));
        });
        dump_textures(output);
    }
    assert_eq!(host.focus_request_count(), 2);

    // Some(s2) -> None（FocusMain）：只发一次根视口焦点。
    let output = ctx.run_ui(raw(), |_ui| {
        PlatformHost::sync_z_order(&mut host, &[s2, s1], None);
        PlatformHost::sync_z_order(&mut host, &[s2, s1], None);
    });
    dump_textures(output);
    assert_eq!(host.focus_request_count(), 3);
    for _ in 0..3 {
        let output = ctx.run_ui(raw(), |_ui| {
            PlatformHost::sync_z_order(&mut host, &[s2, s1], None);
        });
        dump_textures(output);
    }
    assert_eq!(host.focus_request_count(), 3);

    // None -> Some(s1)：再次边沿触发一次。
    let output = ctx.run_ui(raw(), |_ui| {
        PlatformHost::sync_z_order(&mut host, &[s1, s2], Some(s1));
        PlatformHost::sync_z_order(&mut host, &[s1, s2], Some(s1));
    });
    dump_textures(output);
    assert_eq!(host.focus_request_count(), 4);
}

struct NoteViewer {
    target_tab: TabId,
    text: String,
    requested_focus: bool,
}

impl TabViewer for NoteViewer {
    fn title(&mut self, tab: TabId) -> String {
        format!("tab {}", tab.index())
    }

    fn ui(&mut self, ui: &mut egui::Ui, tab: TabId) {
        if tab == self.target_tab {
            let response = ui.add(egui::TextEdit::singleline(&mut self.text));
            if !self.requested_focus {
                response.request_focus();
                self.requested_focus = true;
            }
        } else {
            ui.label("content");
        }
    }

    fn closable(&self, _tab: TabId) -> bool {
        true
    }

    fn min_size(&self, _tab: TabId) -> Vec2 {
        TAB_MIN
    }
}

#[test]
fn floating_window_outside_main_keeps_keyboard_input_and_focus_stays_edge_triggered() {
    let sim = Arc::new(Mutex::new(ImmediateSim::new(
        1.0,
        true,
        egui::vec2(220.0, 160.0),
    )));
    {
        let mut guard = sim.lock().expect("sim lock");
        guard.outer = Some(egui::Rect::from_min_size(
            egui::pos2(-360.0, -60.0),
            egui::vec2(220.0, 160.0),
        ));
        guard.inner = Some(egui::Rect::from_min_size(
            egui::pos2(-360.0, -60.0),
            egui::vec2(220.0, 160.0),
        ));
        guard.scripted = vec![
            Vec::new(),
            Vec::new(),
            vec![egui::Event::Text("keyboard-ok".to_owned())],
            Vec::new(),
        ];
    }
    install_immediate_renderer(Arc::clone(&sim));

    let (main_tab, float_tab) = (TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(Tree::new_with_leaf(vec![main_tab, float_tab]).expect("leaf"));
    let floating = space
        .tear_out_tab(
            float_tab,
            WindowState::new(Vec2::new(-360.0, -60.0), Vec2::new(220.0, 160.0)),
        )
        .expect("tear out");
    assert_eq!(space.focused(), Some(floating), "新浮窗应获得焦点");

    let ctx = egui::Context::default();
    ctx.set_embed_viewports(false);
    let style = EguiStyle::default();
    let mut interaction = Interaction::new(Config::default());
    let mut host = NativeViewportHost::new(WorkArea::unbounded());
    let mut viewer = NoteViewer {
        target_tab: float_tab,
        text: String::new(),
        requested_focus: false,
    };

    for frame in 0..4 {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(WIDTH, HEIGHT),
            )),
            focused: false, // 主窗不持焦，浮窗子视口持焦
            time: Some(0.016 * (frame as f64 + 1.0)),
            ..Default::default()
        };
        let mut outcome = Ok(Vec::new());
        let output = ctx.run_ui(raw, |ui| {
            outcome = DockArea::new(SEED, &style).show_space(
                ui,
                &mut space,
                &mut interaction,
                &mut host,
                &mut viewer,
            );
        });
        dump_textures(output);
        outcome.expect("show_space");
        assert!(
            host.floating_viewport_has_focus(),
            "浮窗子视口 focused=true 时宿主必须报告持有焦点"
        );
        assert_eq!(
            host.focus_request_count(),
            1,
            "浮窗焦点未变化时连续帧不得重复发送 ViewportCommand::Focus（第 {frame} 帧）"
        );
    }
    assert_eq!(
        viewer.text, "keyboard-ok",
        "浮窗拖出主窗外后键盘输入应进入浮窗文本框"
    );
    assert_eq!(space.focused(), Some(floating));
    assert!(space.validate_all().is_ok());
}

#[test]
fn root_focus_lost_on_first_floating_frame_does_not_cancel_window_drag() {
    let sim = Arc::new(Mutex::new(ImmediateSim::new(
        1.0,
        true,
        egui::vec2(220.0, 160.0),
    )));
    install_immediate_renderer(Arc::clone(&sim));

    let (a, b) = (TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(Tree::new_with_leaf(vec![a, b]).expect("leaf"));
    let floating = space
        .tear_out_tab(
            b,
            WindowState::new(Vec2::new(300.0, 120.0), Vec2::new(220.0, 160.0)),
        )
        .expect("tear out");
    // 主面仍持焦（切浮窗首帧核心焦点尚未更新），但 egui 独立 viewport 子窗（浮窗）已经 focused。
    space.focus_main();
    assert_eq!(space.focused(), None);

    let ctx = egui::Context::default();
    ctx.set_embed_viewports(false);
    let style = EguiStyle::default();
    let mut interaction = Interaction::new(Config::default());
    assert!(interaction.begin_window_drag_at(
        floating,
        Vec2::new(12.0, 10.0),
        Vec2::new(312.0, 130.0)
    ));
    let mut host = NativeViewportHost::new(WorkArea::unbounded());
    let mut viewer = Tabs;

    for frame in 0..3 {
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(WIDTH, HEIGHT),
            )),
            focused: false, // 根视口失焦，子视口持焦
            time: Some(0.016 * (frame as f64 + 1.0)),
            ..Default::default()
        };
        let mut outcome = Ok(Vec::new());
        let output = ctx.run_ui(raw, |ui| {
            outcome = DockArea::new(SEED, &style).show_space(
                ui,
                &mut space,
                &mut interaction,
                &mut host,
                &mut viewer,
            );
        });
        dump_textures(output);
        outcome.expect("show_space");
        assert!(
            matches!(
                interaction.state(),
                DragState::DraggingWindow { surface, .. } if *surface == floating
            ),
            "主窗失焦但浮窗子视口持焦时不得误发 FocusLost 取消整窗拖动（第 {frame} 帧），实际 {:?}",
            interaction.state()
        );
    }
    assert_eq!(
        host.focus_request_count(),
        0,
        "核心焦点一直是主面（None）时不得向浮窗发送 ViewportCommand::Focus"
    );
}

#[test]
fn dragging_window_over_floating_target_leaf_non_button_region_paints_compass() {
    let (a, b, c) = (TabId::mint(), TabId::mint(), TabId::mint());
    let mut tree = Tree::new_with_leaf(vec![a]).expect("left leaf");
    let root = tree.root().expect("root");
    tree.split_leaf(root, Axis::Horizontal, vec![b, c], false)
        .expect("split");
    let mut space = DockSpace::new(tree);
    let source = space
        .tear_out_tab(
            b,
            WindowState::new(Vec2::new(40.0, 60.0), Vec2::new(200.0, 150.0)),
        )
        .expect("source float");
    let target = space
        .tear_out_tab(
            c,
            WindowState::new(Vec2::new(520.0, 120.0), Vec2::new(280.0, 190.0)),
        )
        .expect("target float");
    let style = EguiStyle::default();
    let mut harness = Harness::new(space, style.clone(), Vec2::ZERO);
    let _ = harness.frame(Vec::new()).expect("warmup");

    let source_window = *harness.space.floating(source).expect("source").window();
    let press_pos = egui::pos2(source_window.pos.x + 30.0, source_window.pos.y + 12.0);
    let _ = harness
        .frame(vec![press(press_pos)])
        .expect("press source title");
    assert!(matches!(
        harness.interaction.state(),
        DragState::DraggingWindow { surface, .. } if *surface == source
    ));

    let target_window = *harness.space.floating(target).expect("target").window();
    let target_rect = Rect::from_origin_size(target_window.pos, target_window.size);
    let target_content = content_rect(target_rect, &style);
    let target_layout = project_with_min(
        harness.space.floating(target).expect("target").tree(),
        target_content,
        &style.core_style(),
        |_| TAB_MIN,
    );
    let target_leaf = harness
        .space
        .floating(target)
        .expect("target")
        .tree()
        .find_tab(c)
        .expect("c leaf")
        .0;
    let frame_rect = leaf_frame_in_layout(&target_layout, target_leaf);
    let compass = compass_layout(frame_rect, &style);
    let mut hover = None;
    for x in [0.2_f32, 0.3, 0.4, 0.6, 0.7, 0.8] {
        for y in [0.2_f32, 0.3, 0.4, 0.6, 0.7, 0.8] {
            let point = egui::pos2(
                frame_rect.left() + frame_rect.width() * x,
                frame_rect.top() + frame_rect.height() * y,
            );
            if frame_rect.contains(point) && compass.option_at(point).is_none() {
                hover = Some(point);
                break;
            }
        }
        if hover.is_some() {
            break;
        }
    }
    let hover = hover.expect("应找到目标浮窗叶内非按钮区落点");
    let (output, outcome) = harness.frame_full(vec![moved(hover)]);
    outcome.expect("move over target");
    assert!(
        matches!(
            harness.interaction.state(),
            DragState::DraggingWindow {
                target: None,
                cursor,
                ..
            } if (cursor.x - hover.x).abs() < 1e-4 && (cursor.y - hover.y).abs() < 1e-4
        ),
        "悬停目标浮窗叶非按钮区时应维持 target=None，实际 {:?}",
        harness.interaction.state()
    );
    let fills = output_rect_shapes(&output.shapes);
    let compass_count = fills
        .iter()
        .filter(|(_, fill, _)| *fill == style.dock_compass_fill)
        .count();
    assert!(
        compass_count >= 5,
        "DraggingWindow 悬停目标浮窗叶非按钮区仍应绘制罗盘（至少 5 个按钮），实际 {compass_count}"
    );
}

#[test]
fn separator_grab_margin_edge_starts_drag_on_main_and_floating_surfaces() {
    let margin = 10.0_f32;
    let style = EguiStyle {
        separator_grab_margin: margin,
        ..EguiStyle::default()
    };
    let (a, b) = (TabId::mint(), TabId::mint());
    let space = DockSpace::new(two_leaves(vec![a], vec![b]));
    let mut harness = Harness::new(space, style.clone(), Vec2::ZERO);
    let _ = harness.frame(Vec::new()).expect("warmup");
    let layout = project_with_min(
        harness.space.main(),
        Rect::from_min_max(Vec2::ZERO, Vec2::new(WIDTH, HEIGHT)),
        &style.core_style(),
        |_| TAB_MIN,
    );
    let separator = layout.separators()[0];
    let edge = egui::pos2(
        separator.rect.max.x + margin * 0.7,
        (separator.rect.min.y + separator.rect.max.y) * 0.5,
    );
    assert!(!separator.rect.contains(Vec2::new(edge.x, edge.y)));
    let _ = harness
        .frame(vec![press(edge)])
        .expect("press main separator margin");
    assert!(
        matches!(
            harness.interaction.state(),
            DragState::DraggingSplit {
                split,
                index: 0,
                surface: None,
                ..
            } if *split == separator.split
        ),
        "主面分隔条边缘热区应起拖，实际 {:?}",
        harness.interaction.state()
    );

    // 浮窗 surface：自定义 margin=10，指针在布局分隔条矩形之外、渲染扩展热区之内。
    let (fa, fb, fc) = (TabId::mint(), TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(Tree::new_with_leaf(vec![fa, fb, fc]).expect("leaf"));
    let floating = space
        .tear_out_tab(
            fa,
            WindowState::new(Vec2::new(120.0, 80.0), Vec2::new(360.0, 240.0)),
        )
        .expect("tear out fa");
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
    let mut harness = Harness::new(space, style.clone(), Vec2::ZERO);
    let _ = harness.frame(Vec::new()).expect("warmup");
    let window = *harness.space.floating(floating).expect("floating").window();
    let floating_rect = Rect::from_origin_size(window.pos, window.size);
    let floating_layout = project_with_min(
        harness.space.floating(floating).expect("floating").tree(),
        content_rect(floating_rect, &style),
        &style.core_style(),
        |_| TAB_MIN,
    );
    let separator = floating_layout.separators()[0];
    let edge = egui::pos2(
        (separator.rect.min.x + separator.rect.max.x) * 0.5,
        separator.rect.min.y - margin * 0.7,
    );
    assert!(!separator.rect.contains(Vec2::new(edge.x, edge.y)));
    let _ = harness
        .frame(vec![press(edge)])
        .expect("press floating separator margin");
    assert!(
        matches!(
            harness.interaction.state(),
            DragState::DraggingSplit {
                split,
                index: 0,
                surface: Some(surface),
                ..
            } if *split == separator.split && *surface == floating
        ),
        "浮窗分隔条边缘热区应归属该浮窗并起拖，实际 {:?}",
        harness.interaction.state()
    );
}

#[test]
fn floating_window_border_stroke_is_painted_after_content_fill() {
    let (a, b) = (TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(Tree::new_with_leaf(vec![a, b]).expect("leaf"));
    let floating = space
        .tear_out_tab(
            b,
            WindowState::new(Vec2::new(300.0, 120.0), Vec2::new(260.0, 180.0)),
        )
        .expect("tear out");
    let style = EguiStyle::default();
    let mut harness = Harness::new(space, style.clone(), Vec2::new(40.0, 30.0));
    // 等 egui 浮窗淡入动画完成，确保输出颜色为完整不透明样式色。
    for _ in 0..16 {
        let _ = harness.frame(Vec::new()).expect("warmup frame");
    }
    let (output, outcome) = harness.frame_full(Vec::new());
    outcome.expect("inspect frame");
    let window = *harness.space.floating(floating).expect("floating").window();
    let frame = egui::Rect::from_min_size(
        egui::pos2(window.pos.x, window.pos.y),
        egui::vec2(window.size.x, window.size.y),
    );
    let shapes = output_rect_shapes(&output.shapes);
    let border_idx = shapes
        .iter()
        .position(|(rect, _, stroke)| *rect == frame && stroke.color == style.window_border);
    let border_idx = border_idx.unwrap_or_else(|| {
        let diagnostics: Vec<_> = shapes
            .iter()
            .filter(|(rect, _, _)| {
                rect.min.x >= frame.min.x - 2.0
                    && rect.min.y >= frame.min.y - 2.0
                    && rect.min.x <= frame.max.x + 2.0
                    && rect.min.y <= frame.max.y + 2.0
            })
            .take(20)
            .map(|(rect, fill, stroke)| format!("{rect:?} fill={fill:?} stroke={:?}", stroke.color))
            .collect();
        panic!("浮窗外框描边 shape 应存在；frame={frame:?}; 邻近 shapes={diagnostics:?}")
    });
    let last_content_idx = shapes
        .iter()
        .enumerate()
        .filter(|(_, (rect, fill, _))| *fill == style.content_fill && frame.contains_rect(*rect))
        .map(|(idx, _)| idx)
        .max();
    let last_content_idx = last_content_idx.expect("浮窗内应有 content_fill 形状");
    assert!(
        border_idx > last_content_idx,
        "浮窗外框必须在内容填充之后绘制，border_idx={border_idx}, last_content_idx={last_content_idx}"
    );
}

/// 混合 DPI egui 独立 viewport 子窗（浮窗）命中回归：`collect_window_input` 按 `child_ppp / main_ppp` 放大指针，
/// 适配层必须用同一 `local_to_global` 缩放帧 / 标题栏 / 关闭按钮并把局部命中点除回，
/// 否则 1.0x 主视口 / 1.25x 浮窗子视口下按在浮窗 tab 中心会被误判成 `Content`/`Idle`。
#[test]
fn native_viewport_child_hit_coordinates_match_mixed_dpi_pointer_scale() {
    let sim = Arc::new(Mutex::new(ImmediateSim::new(
        1.25,
        true,
        egui::vec2(220.0, 160.0),
    )));
    // 单 leaf 浮窗：child=1.25x、main=1.0x。子视口内 tab 位于局部 (30, 45)。
    {
        let mut guard = sim.lock().expect("sim lock");
        guard.outer = Some(egui::Rect::from_min_size(
            egui::pos2(300.0, 120.0),
            egui::vec2(220.0, 160.0),
        ));
        guard.inner = Some(egui::Rect::from_min_size(
            egui::pos2(300.0, 120.0),
            egui::vec2(220.0, 160.0),
        ));
        let local = egui::pos2(30.0, 45.0);
        guard.scripted = vec![
            Vec::new(),
            vec![
                egui::Event::PointerMoved(local),
                egui::Event::PointerButton {
                    pos: local,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::default(),
                },
            ],
        ];
    }
    install_immediate_renderer(Arc::clone(&sim));

    let (main_tab, float_tab) = (TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(Tree::new_with_leaf(vec![main_tab, float_tab]).expect("leaf"));
    let floating = space
        .tear_out_tab(
            float_tab,
            WindowState::new(Vec2::new(300.0, 120.0), Vec2::new(220.0, 160.0)),
        )
        .expect("tear out");
    let float_leaf = space
        .floating(floating)
        .expect("floating")
        .tree()
        .find_tab(float_tab)
        .expect("float leaf")
        .0;

    let ctx = egui::Context::default();
    ctx.set_embed_viewports(false);
    let style = EguiStyle::default();
    let mut interaction = Interaction::new(Config::default());
    let mut host = NativeViewportHost::new(WorkArea::unbounded());
    let mut viewer = Tabs;
    for frame in 0..2 {
        let raw = root_raw_with_viewport(
            1.0,
            true,
            0.016 * (frame as f64 + 1.0),
            egui::vec2(WIDTH, HEIGHT),
        );
        let mut outcome = Ok(Vec::new());
        let output = ctx.run_ui(raw, |ui| {
            outcome = DockArea::new(SEED, &style).show_space(
                ui,
                &mut space,
                &mut interaction,
                &mut host,
                &mut viewer,
            );
        });
        dump_textures(output);
        outcome.expect("show_space");
    }
    assert!(
        matches!(
            interaction.state(),
            DragState::Pending { tab, leaf, .. }
                if *tab == float_tab && *leaf == float_leaf
        ),
        "1.0x 主视口 / 1.25x 浮窗子视口下按在浮窗 tab 上应进入 Pending，实际 {:?}",
        interaction.state()
    );
}

#[test]
fn demo_native_backend_uses_global_viewport_work_area_not_local_content_rect() {
    let ctx = egui::Context::default();
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(900.0, 600.0),
        )),
        focused: true,
        viewports: std::iter::once((
            egui::ViewportId::ROOT,
            egui::ViewportInfo {
                outer_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(-1920.0, 0.0),
                    egui::vec2(1900.0, 1000.0),
                )),
                inner_rect: Some(egui::Rect::from_min_size(
                    egui::pos2(-1910.0, 30.0),
                    egui::vec2(1880.0, 970.0),
                )),
                monitor_size: Some(egui::vec2(1920.0, 1080.0)),
                ..Default::default()
            },
        ))
        .collect(),
        ..Default::default()
    };
    let mut global = None;
    let output = ctx.run_ui(raw, |ui| {
        global = demo::global_work_area_from_ctx(ui.ctx());
    });
    dump_textures(output);
    let area = global.expect("带 outer_rect / monitor_size 时应得到屏幕全局工作区");
    assert_eq!(area.min, Vec2::new(-1920.0, 0.0));
    assert_eq!(area.size(), Vec2::new(1920.0, 1080.0));

    let headless = egui::Context::default();
    let mut missing = Some(WorkArea::default());
    let output = headless.run_ui(egui::RawInput::default(), |ui| {
        missing = demo::global_work_area_from_ctx(ui.ctx());
    });
    dump_textures(output);
    assert!(
        missing.is_none(),
        "无头 / 嵌入环境无 monitor 信息时 global_work_area_from_ctx 应返回 None（由调用方回退 unbounded）"
    );

    let source = include_str!("../crates/docking-egui/examples/demo.rs");
    let host_fn_start = source
        .find("fn host_work_area_for(")
        .expect("demo.rs 应保留 host_work_area_for");
    let host_fn = &source[host_fn_start..host_fn_start + 700];
    let native_arm = host_fn
        .find("BackendKind::NativeViewports =>")
        .expect("host_work_area_for 应区分 NativeViewports");
    let next_arm = host_fn[native_arm..]
        .find("BackendKind::InViewportWindow")
        .map(|offset| native_arm + offset)
        .unwrap_or(host_fn.len());
    let native_snippet = &host_fn[native_arm..next_arm];
    assert!(
        native_snippet.contains("global_work_area_from_ctx"),
        "NativeViewports 工作区必须来自全局视口信息，实际片段: {native_snippet}"
    );
    assert!(
        !native_snippet.contains("local_work_area"),
        "NativeViewports 不得再被局部 content_rect / local_work_area 覆盖，实际片段: {native_snippet}"
    );
    assert!(
        source.contains("self.host.set_work_area(host_work_area_for("),
        "DemoApp::ui 应通过 host_work_area_for 同步宿主工作区"
    );
    assert!(
        !source.contains("self.host.set_work_area(local_work_area)"),
        "DemoApp::ui 不得直接把局部 content_rect 工作区写给宿主"
    );
    assert!(demo::DemoApp::new().parameters().backend == demo::BackendKind::NativeViewports);
}
