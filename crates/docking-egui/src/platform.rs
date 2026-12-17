//! 平台宿主抽象：纯窗口协议来自 `docking-interaction::platform`，本模块只保留
//! `egui` 绘制桥接与两个后端实现：
//!
//! - [`NativeViewportHost`]：使用 egui 内置 multi-viewport（`egui::ViewportId` +
//!   `Context::show_viewport_immediate`）创建 egui 独立 viewport 子窗，由 eframe/winit
//!   承载为系统窗口；默认允许浮窗定位在主窗口之外（`allow_outside_main = true`）；
//!   标题栏拖动由应用主控，通过 `global_pointer_state` 跨窗追踪指针，并按主视口
//!   与子视口 `pixels_per_point` 换算位置、尺寸、命中矩形与 `outer_rect` / `inner_rect` 回读；
//! - [`InViewportWindowHost`]：单视口回退，用 `egui::Window` 画在当前上下文里。
//!
//! 纯类型与 [`WindowHost`] 由 `docking-interaction` 定义并在此重新导出；[`EguiPlatformHost`]
//! 是带 `egui` 绘制回调的薄桥接 trait，`NativeViewportHost` / `InViewportWindowHost`
//! 同时实现纯协议与 egui 桥接。为兼容既有实现，[`PlatformHost`] 仍保留原伞形接口，
//! 任意 `PlatformHost` 通过 blanket impl 自动获得 `WindowHost` 与 `EguiPlatformHost`。

use std::collections::{HashMap, HashSet};

use docking_core::{SurfaceId, Vec2};
use docking_interaction::{Event, GlobalPointerState, PointerHit};
use egui::{Context, Id, Ui, ViewportBuilder, ViewportCommand, ViewportId};

pub use docking_interaction::platform::{
    FloatingWindowSpec, PlatformWindowRecord, ViewportMetrics, WindowHost, WorkArea,
};

/// 一帧绘制浮窗时收集到的交互信息（由 [`crate::window`] 填充）。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WindowFrameResult {
    /// 标题栏矩形（egui 坐标）。
    pub title_bar: Option<egui::Rect>,
    /// 关闭按钮矩形（egui 坐标）。
    pub close_button: Option<egui::Rect>,
    /// 外层窗口矩形（egui 坐标）。
    pub frame: Option<egui::Rect>,
    /// 本帧是否点击了关闭按钮。
    pub close_requested: bool,
}

/// 带 `egui` 绘制回调的薄平台桥接 trait。
pub trait EguiPlatformHost: WindowHost {
    /// 每帧绘制前由适配器调用，让宿主初始化本帧需要的平台状态。
    fn prepare_frame(&mut self, _ctx: &Context) {}

    /// 当前是否真的把浮窗渲染在独立的 egui 子 viewport（系统窗口）里。
    fn uses_native_viewports(&self) -> bool {
        false
    }

    /// 本帧是否有浮窗所在的独立子视口真实持有焦点。
    fn floating_viewport_has_focus(&self) -> bool {
        false
    }

    /// 绘制本帧全部可见浮窗。
    ///
    /// `windows` 按显式 `z_order` 从前到后给出；实现必须自行按从后到前绘制并
    /// 强制层级顺序。`(Ui, spec, result)` 回调由适配器提供，每个窗口调用一次。
    fn show_windows(
        &mut self,
        ctx: &Context,
        windows: &[FloatingWindowSpec],
        draw: &mut dyn FnMut(&mut Ui, &FloatingWindowSpec, &mut WindowFrameResult),
    );
}

/// 兼容既有实现的伞形平台宿主 trait（包含 `egui` 绘制回调与窗口生命周期方法）。
///
/// 新的纯协议代码应面向 [`WindowHost`] / [`EguiPlatformHost`]；任意实现本 trait 的
/// 类型都会自动获得这两个 trait 的实现。
pub trait PlatformHost {
    /// 当前 DPI 缩放。
    fn viewport_metrics(&self) -> ViewportMetrics;

    /// 当前屏幕可用工作区（逻辑点）。
    fn work_area(&self) -> WorkArea;

    /// 每帧绘制前由适配器调用。
    fn prepare_frame(&mut self, _ctx: &Context) {}

    /// 当前是否真的把浮窗渲染在独立的 egui 子 viewport（系统窗口）里。
    fn uses_native_viewports(&self) -> bool {
        false
    }

    /// 本帧是否有浮窗所在的独立子视口真实持有焦点。
    fn floating_viewport_has_focus(&self) -> bool {
        false
    }

    /// 主视口客户区左上角在屏幕逻辑坐标系中的原点。
    fn main_viewport_origin(&self) -> Vec2 {
        Vec2::ZERO
    }

    /// 主视口的逻辑缩放（`pixels_per_point`），用于跨视口坐标换算。
    fn main_viewport_scale(&self) -> f32 {
        1.0
    }

    /// 跨窗口全局指针状态（屏幕逻辑坐标）。
    fn global_pointer_state(&self) -> Option<GlobalPointerState> {
        None
    }

    /// 是否允许浮窗定位在主窗口 / 工作区之外。
    fn allow_outside_main(&self) -> bool {
        true
    }

    /// 设置是否允许浮窗定位在主窗口之外。
    fn set_allow_outside_main(&mut self, _allow: bool) {}

    /// 浮窗最小尺寸（逻辑点）。
    fn min_window_size(&self) -> Vec2 {
        Vec2::new(160.0, 120.0)
    }

    /// 设置浮窗最小尺寸。
    fn set_min_window_size(&mut self, _size: Vec2) {}

    /// 按工作区夹取窗口几何（尺寸再夹位置）。
    fn clamp_geometry(&self, pos: Vec2, size: Vec2) -> (Vec2, Vec2) {
        self.work_area().clamp_geometry(pos, size)
    }

    /// 确保平台侧存在该浮窗的记录。
    fn ensure_window(&mut self, spec: &FloatingWindowSpec);

    /// 更新浮窗逻辑几何。
    fn set_window_geometry(&mut self, surface: SurfaceId, pos: Vec2, size: Vec2);

    /// 隐藏浮窗但保留记录。
    fn hide_window(&mut self, surface: SurfaceId);

    /// 重新显示被隐藏的浮窗。
    fn show_window(&mut self, surface: SurfaceId);

    /// 销毁浮窗记录与平台窗口。
    fn destroy_window(&mut self, surface: SurfaceId);

    /// 同步显式层序（从前到后）与焦点。
    fn sync_z_order(&mut self, order_front_to_back: &[SurfaceId], focused: Option<SurfaceId>);

    /// 取走平台捕获的关闭请求。
    fn take_close_requests(&mut self) -> Vec<SurfaceId>;

    /// 取走 egui 子 viewport 采集的浮窗输入事件（全局逻辑坐标）。
    fn take_window_events(&mut self) -> Vec<Event> {
        Vec::new()
    }

    /// 取走平台侧回读到的窗口几何更新 `(surface, pos, size)`。
    fn take_geometry_updates(&mut self) -> Vec<(SurfaceId, Vec2, Vec2)> {
        Vec::new()
    }

    /// 通知宿主开始浮窗标题栏拖动。
    fn start_window_drag(&mut self, _surface: SurfaceId) {}

    /// 绘制本帧全部可见浮窗。
    fn show_windows(
        &mut self,
        ctx: &Context,
        windows: &[FloatingWindowSpec],
        draw: &mut dyn FnMut(&mut Ui, &FloatingWindowSpec, &mut WindowFrameResult),
    );
}

macro_rules! impl_pure_and_egui_host {
    ($host:ty) => {
        impl WindowHost for $host {
            fn viewport_metrics(&self) -> ViewportMetrics {
                PlatformHost::viewport_metrics(self)
            }
            fn work_area(&self) -> WorkArea {
                PlatformHost::work_area(self)
            }
            fn allow_outside_main(&self) -> bool {
                PlatformHost::allow_outside_main(self)
            }
            fn main_viewport_origin(&self) -> Vec2 {
                PlatformHost::main_viewport_origin(self)
            }
            fn global_pointer_state(&self) -> Option<GlobalPointerState> {
                PlatformHost::global_pointer_state(self)
            }
            fn set_allow_outside_main(&mut self, allow: bool) {
                PlatformHost::set_allow_outside_main(self, allow);
            }
            fn min_window_size(&self) -> Vec2 {
                PlatformHost::min_window_size(self)
            }
            fn set_min_window_size(&mut self, size: Vec2) {
                PlatformHost::set_min_window_size(self, size);
            }
            fn clamp_geometry(&self, pos: Vec2, size: Vec2) -> (Vec2, Vec2) {
                PlatformHost::clamp_geometry(self, pos, size)
            }
            fn ensure(&mut self, spec: &FloatingWindowSpec) {
                PlatformHost::ensure_window(self, spec);
            }
            fn set_geometry(&mut self, surface: SurfaceId, pos: Vec2, size: Vec2) {
                PlatformHost::set_window_geometry(self, surface, pos, size);
            }
            fn hide(&mut self, surface: SurfaceId) {
                PlatformHost::hide_window(self, surface);
            }
            fn show(&mut self, surface: SurfaceId) {
                PlatformHost::show_window(self, surface);
            }
            fn destroy(&mut self, surface: SurfaceId) {
                PlatformHost::destroy_window(self, surface);
            }
            fn sync_z_order(
                &mut self,
                order_front_to_back: &[SurfaceId],
                focused: Option<SurfaceId>,
            ) {
                PlatformHost::sync_z_order(self, order_front_to_back, focused);
            }
            fn take_close_requests(&mut self) -> Vec<SurfaceId> {
                PlatformHost::take_close_requests(self)
            }
            fn take_window_events(&mut self) -> Vec<Event> {
                PlatformHost::take_window_events(self)
            }
            fn take_geometry_updates(&mut self) -> Vec<(SurfaceId, Vec2, Vec2)> {
                PlatformHost::take_geometry_updates(self)
            }
            fn start_window_drag(&mut self, surface: SurfaceId) {
                PlatformHost::start_window_drag(self, surface);
            }
        }

        impl EguiPlatformHost for $host {
            fn prepare_frame(&mut self, ctx: &Context) {
                PlatformHost::prepare_frame(self, ctx);
            }
            fn uses_native_viewports(&self) -> bool {
                PlatformHost::uses_native_viewports(self)
            }
            fn floating_viewport_has_focus(&self) -> bool {
                PlatformHost::floating_viewport_has_focus(self)
            }
            fn show_windows(
                &mut self,
                ctx: &Context,
                windows: &[FloatingWindowSpec],
                draw: &mut dyn FnMut(&mut Ui, &FloatingWindowSpec, &mut WindowFrameResult),
            ) {
                PlatformHost::show_windows(self, ctx, windows, draw);
            }
        }
    };
}

impl_pure_and_egui_host!(NativeViewportHost);
impl_pure_and_egui_host!(InViewportWindowHost);

/// 浮窗控件的稳定 `egui::Id`：由 `(SurfaceId.index, SurfaceId.generation)` 派生。
pub fn floating_window_id(surface: SurfaceId) -> Id {
    Id::unique((
        "docking-egui-floating-window",
        surface.index(),
        surface.generation(),
    ))
}

/// egui 多窗口后端：用 egui 内置 multi-viewport 为浮窗创建独立系统窗口（eframe/winit 承载）。
pub struct NativeViewportHost {
    metrics: ViewportMetrics,
    work_area: WorkArea,
    windows: HashMap<SurfaceId, PlatformWindowRecord>,
    order: Vec<SurfaceId>,
    focused: Option<SurfaceId>,
    close_requests: Vec<SurfaceId>,
    window_events: Vec<Event>,
    geometry_updates: Vec<(SurfaceId, Vec2, Vec2)>,
    ctx: Option<Context>,
    window_focused: bool,
    allow_outside_main: bool,
    min_window_size: Vec2,
    main_origin: Vec2,
    main_scale: f32,
    root_viewport_observed: bool,
    child_scales: HashMap<SurfaceId, f32>,
    initialized_viewports: HashSet<SurfaceId>,
    pending_reveal: HashMap<SurfaceId, u8>,
    focus_requests: u64,
}

impl NativeViewportHost {
    /// 用工作区创建宿主（DPI 默认为 `1.0`，默认允许定位到主窗口之外）。
    pub fn new(work_area: WorkArea) -> Self {
        Self::with_metrics(work_area, ViewportMetrics::default())
    }

    /// 用工作区与 DPI 配置创建宿主。
    pub fn with_metrics(work_area: WorkArea, metrics: ViewportMetrics) -> Self {
        Self {
            metrics: metrics.sanitized(),
            work_area,
            windows: HashMap::new(),
            order: Vec::new(),
            focused: None,
            close_requests: Vec::new(),
            window_events: Vec::new(),
            geometry_updates: Vec::new(),
            ctx: None,
            window_focused: false,
            allow_outside_main: true,
            min_window_size: Vec2::new(160.0, 120.0),
            main_origin: Vec2::ZERO,
            main_scale: 1.0,
            root_viewport_observed: false,
            child_scales: HashMap::new(),
            initialized_viewports: HashSet::new(),
            pending_reveal: HashMap::new(),
            focus_requests: 0,
        }
    }

    /// 累计发出的显式 `ViewportCommand::Focus` 次数（边沿触发诊断用）。
    pub fn focus_request_count(&self) -> u64 {
        self.focus_requests
    }

    /// 主视口客户区原点（屏幕逻辑坐标），由 [`PlatformHost::prepare_frame`] 刷新。
    pub fn main_origin(&self) -> Vec2 {
        self.main_origin
    }

    /// 主视口当前逻辑缩放（`pixels_per_point`），作为跨 DPI 换算的参考比例。
    pub fn main_scale(&self) -> f32 {
        finite_scale(self.main_scale)
    }

    fn child_scale(&self, surface: SurfaceId) -> f32 {
        self.child_scales
            .get(&surface)
            .copied()
            .map(finite_scale)
            .unwrap_or_else(|| finite_scale(self.main_scale))
    }

    fn to_child_logical(&self, pos: Vec2, surface: SurfaceId) -> Vec2 {
        let ratio = finite_scale(self.main_scale) / self.child_scale(surface);
        Vec2::new(pos.x * ratio, pos.y * ratio).finite()
    }

    /// 更新工作区（逻辑点）。
    pub fn set_work_area(&mut self, work_area: WorkArea) {
        self.work_area = work_area;
    }

    /// 更新 DPI 配置。
    pub fn set_metrics(&mut self, metrics: ViewportMetrics) {
        self.metrics = metrics.sanitized();
    }

    /// 是否允许浮窗定位在主窗口 / 工作区之外（默认 `true`）。
    pub fn allow_outside_main(&self) -> bool {
        self.allow_outside_main
    }

    /// 设置是否允许浮窗定位在主窗口之外。
    pub fn set_allow_outside_main(&mut self, allow: bool) {
        self.allow_outside_main = allow;
    }

    /// 当前浮窗最小尺寸。
    pub fn min_window_size(&self) -> Vec2 {
        self.min_window_size
    }

    /// 设置浮窗最小尺寸（由适配器从 `EguiStyle::window_min_size` 同步）。
    pub fn set_min_window_size(&mut self, size: Vec2) {
        self.min_window_size = size.sanitized();
    }

    /// 最近的 `egui::Context` 句柄。
    pub fn context(&self) -> Option<&Context> {
        self.ctx.as_ref()
    }

    /// 查询某个浮窗的平台记录。
    pub fn window_record(&self, surface: SurfaceId) -> Option<&PlatformWindowRecord> {
        self.windows.get(&surface)
    }

    /// 最近同步的显式层序（从前到后）。
    pub fn z_order(&self) -> &[SurfaceId] {
        &self.order
    }

    /// 当前焦点浮窗。
    pub fn focused(&self) -> Option<SurfaceId> {
        self.focused
    }

    /// 某个浮窗对应的 egui 子 viewport id。
    pub fn viewport_id(surface: SurfaceId) -> ViewportId {
        ViewportId::from_hash_of((
            "docking-egui-native-viewport",
            surface.index(),
            surface.generation(),
        ))
    }

    fn send(&self, surface: SurfaceId, command: ViewportCommand) {
        if let Some(ctx) = &self.ctx {
            ctx.send_viewport_cmd_to(Self::viewport_id(surface), command);
        }
    }

    fn clamp_for_host(&self, pos: Vec2, size: Vec2) -> (Vec2, Vec2) {
        if self.allow_outside_main {
            let size = size.sanitized();
            (pos.finite(), size)
        } else {
            self.work_area.clamp_geometry(pos, size)
        }
    }
}

impl PlatformHost for NativeViewportHost {
    fn viewport_metrics(&self) -> ViewportMetrics {
        self.metrics
    }

    fn work_area(&self) -> WorkArea {
        self.work_area
    }

    fn prepare_frame(&mut self, ctx: &Context) {
        self.ctx = Some(ctx.clone());
        let (origin, scale, observed) = ctx.input(|input| {
            let viewport = input.viewport();
            let observed =
                viewport.outer_rect.is_some() || viewport.native_pixels_per_point.is_some();
            let scale = if input.pixels_per_point.is_finite() && input.pixels_per_point > 0.0 {
                input.pixels_per_point
            } else {
                viewport.native_pixels_per_point.unwrap_or(1.0)
            };
            (
                viewport
                    .inner_rect
                    .map(|rect| Vec2::new(rect.min.x, rect.min.y)),
                scale,
                observed,
            )
        });
        if let Some(origin) = origin {
            self.main_origin = origin.finite();
        }
        self.main_scale = finite_scale(scale);
        if observed {
            self.root_viewport_observed = true;
        }
    }

    fn main_viewport_origin(&self) -> Vec2 {
        self.main_origin
    }

    fn main_viewport_scale(&self) -> f32 {
        finite_scale(self.main_scale)
    }

    fn global_pointer_state(&self) -> Option<GlobalPointerState> {
        if !self.root_viewport_observed {
            return None;
        }
        let (physical, primary_down) = platform_cursor_and_primary()?;
        let scale = finite_scale(self.main_scale);
        let pos = Vec2::new(physical.0 / scale, physical.1 / scale).finite();
        Some(GlobalPointerState::new(pos, primary_down))
    }

    fn uses_native_viewports(&self) -> bool {
        self.ctx.as_ref().is_some_and(|ctx| !ctx.embed_viewports())
    }

    fn floating_viewport_has_focus(&self) -> bool {
        self.window_focused
    }

    fn allow_outside_main(&self) -> bool {
        self.allow_outside_main
    }

    fn set_allow_outside_main(&mut self, allow: bool) {
        self.allow_outside_main = allow;
    }

    fn min_window_size(&self) -> Vec2 {
        self.min_window_size
    }

    fn set_min_window_size(&mut self, size: Vec2) {
        self.min_window_size = size.sanitized();
    }

    fn clamp_geometry(&self, pos: Vec2, size: Vec2) -> (Vec2, Vec2) {
        self.clamp_for_host(pos, size)
    }

    fn ensure_window(&mut self, spec: &FloatingWindowSpec) {
        let (pos, size) = self.clamp_for_host(spec.pos, spec.size);
        let was_hidden = self
            .windows
            .get(&spec.surface)
            .is_some_and(|record| !record.visible);
        let record = self
            .windows
            .entry(spec.surface)
            .or_insert_with(|| PlatformWindowRecord {
                title: spec.title.clone(),
                pos,
                size,
                visible: true,
            });
        record.title = spec.title.clone();
        record.pos = pos;
        record.size = size;
        record.visible = true;
        if was_hidden {
            self.send(spec.surface, ViewportCommand::Visible(true));
        }
    }

    fn set_window_geometry(&mut self, surface: SurfaceId, pos: Vec2, size: Vec2) {
        let (pos, size) = self.clamp_for_host(pos, size);
        let (mut pos_changed, mut size_changed) = (true, true);
        if let Some(record) = self.windows.get_mut(&surface) {
            pos_changed =
                (record.pos.x - pos.x).abs() > 0.01 || (record.pos.y - pos.y).abs() > 0.01;
            size_changed =
                (record.size.x - size.x).abs() > 0.01 || (record.size.y - size.y).abs() > 0.01;
            record.pos = pos;
            record.size = size;
        }
        if pos_changed {
            let target = self.to_child_logical(pos, surface);
            self.send(
                surface,
                ViewportCommand::OuterPosition(egui::pos2(target.x, target.y)),
            );
        }
        if size_changed {
            let child_scale = self.child_scale(surface);
            let ratio = finite_scale(self.main_scale) / child_scale;
            let target = Vec2::new(size.x * ratio, size.y * ratio).finite();
            self.send(
                surface,
                ViewportCommand::InnerSize(egui::vec2(target.x, target.y)),
            );
        }
    }

    fn hide_window(&mut self, surface: SurfaceId) {
        if let Some(record) = self.windows.get_mut(&surface) {
            record.visible = false;
        }
        self.pending_reveal.remove(&surface);
        self.send(surface, ViewportCommand::Visible(false));
    }

    fn show_window(&mut self, surface: SurfaceId) {
        if let Some(record) = self.windows.get_mut(&surface) {
            record.visible = true;
        }
        self.pending_reveal.remove(&surface);
        self.send(surface, ViewportCommand::Visible(true));
    }

    fn destroy_window(&mut self, surface: SurfaceId) {
        let existed = self.windows.remove(&surface).is_some();
        self.order.retain(|id| *id != surface);
        if self.focused == Some(surface) {
            self.focused = None;
        }
        self.child_scales.remove(&surface);
        self.initialized_viewports.remove(&surface);
        self.pending_reveal.remove(&surface);
        if existed {
            self.send(surface, ViewportCommand::Close);
        }
    }

    fn sync_z_order(&mut self, order_front_to_back: &[SurfaceId], focused: Option<SurfaceId>) {
        let previous = self.focused;
        self.order = order_front_to_back.to_vec();
        self.focused = focused;
        if previous == focused {
            return;
        }
        match focused {
            Some(surface) => {
                self.focus_requests = self.focus_requests.saturating_add(1);
                self.send(surface, ViewportCommand::Focus);
            }
            None => {
                if previous.is_some() {
                    self.focus_requests = self.focus_requests.saturating_add(1);
                    if let Some(ctx) = &self.ctx {
                        ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Focus);
                    }
                }
            }
        }
    }

    fn take_close_requests(&mut self) -> Vec<SurfaceId> {
        std::mem::take(&mut self.close_requests)
    }

    fn take_window_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.window_events)
    }

    fn take_geometry_updates(&mut self) -> Vec<(SurfaceId, Vec2, Vec2)> {
        std::mem::take(&mut self.geometry_updates)
    }

    fn show_windows(
        &mut self,
        ctx: &Context,
        windows: &[FloatingWindowSpec],
        draw: &mut dyn FnMut(&mut Ui, &FloatingWindowSpec, &mut WindowFrameResult),
    ) {
        self.ctx = Some(ctx.clone());
        self.window_events.clear();
        self.window_focused = false;
        if ctx.embed_viewports() {
            let allow_outside = self.allow_outside_main;
            let work_area = self.work_area;
            show_embedded_windows(
                ctx,
                windows,
                |pos, size| {
                    if allow_outside {
                        (pos.finite(), size.sanitized())
                    } else {
                        work_area.clamp_geometry(pos, size)
                    }
                },
                draw,
            );
            return;
        }
        let main_scale = finite_scale(self.main_scale);
        let min_size = self.min_window_size.sanitized();
        let mut child_focused = false;
        for spec in windows.iter().rev() {
            let (pos, size) = self.clamp_for_host(spec.pos, spec.size);
            let viewport_id = Self::viewport_id(spec.surface);
            let already_hidden_age = self.pending_reveal.get(&spec.surface).copied();
            let first_frame = !self.initialized_viewports.contains(&spec.surface);
            // 新建 egui 子窗口首帧先隐藏：等观测到目标显示器 DPI 并下发/回读确认
            // 校正后的几何后再显示，避免默认 CW_USEDEFAULT 窗口在错误位置/尺寸闪现。
            let defer_first_visible = first_frame && self.root_viewport_observed;
            let hidden_for_reveal = defer_first_visible || already_hidden_age.is_some();
            if hidden_for_reveal {
                ctx.request_repaint();
            }
            let estimated_ratio = main_scale
                / self
                    .child_scales
                    .get(&spec.surface)
                    .copied()
                    .map(finite_scale)
                    .unwrap_or(main_scale);
            let mut builder = ViewportBuilder::default()
                .with_title(spec.title.clone())
                .with_min_inner_size([min_size.x, min_size.y])
                .with_decorations(false)
                .with_resizable(true);
            if first_frame {
                builder = builder
                    .with_position([pos.x * estimated_ratio, pos.y * estimated_ratio])
                    .with_inner_size([size.x * estimated_ratio, size.y * estimated_ratio]);
                if defer_first_visible {
                    builder = builder.with_visible(false);
                }
            }
            let mut close_requested = false;
            let mut collected_events: Vec<Event> = Vec::new();
            let mut readback: Option<(Option<Vec2>, Vec2, Vec2)> = None;
            let mut observed_scale: Option<f32> = None;
            let result = ctx.show_viewport_immediate(viewport_id, builder, |ui, class| {
                let mut result = WindowFrameResult::default();
                match class {
                    egui::ViewportClass::Immediate => {
                        if ui.input(|input| input.focused) {
                            child_focused = true;
                        }
                        if ui.input(|input| input.viewport().close_requested()) {
                            close_requested = true;
                        }
                        let child_ppp = ui.input(|input| {
                            if input.pixels_per_point.is_finite() && input.pixels_per_point > 0.0 {
                                input.pixels_per_point
                            } else {
                                input
                                    .viewport()
                                    .native_pixels_per_point
                                    .unwrap_or(main_scale)
                            }
                        });
                        let child_scale = finite_scale(child_ppp);
                        observed_scale = Some(child_scale);
                        let ratio_to_main = child_scale / main_scale;
                        let ratio_to_child = main_scale / child_scale;
                        let local_spec = FloatingWindowSpec {
                            surface: spec.surface,
                            title: spec.title.clone(),
                            pos: Vec2::ZERO,
                            size: Vec2::new(size.x * ratio_to_child, size.y * ratio_to_child)
                                .finite(),
                            z_order: spec.z_order,
                            focused: spec.focused,
                        };
                        let (outer_rect, inner_rect) = ui.input(|input| {
                            let viewport = input.viewport();
                            (viewport.outer_rect, viewport.inner_rect)
                        });
                        if let Some(outer) = outer_rect {
                            let read_pos =
                                Vec2::new(outer.min.x * ratio_to_main, outer.min.y * ratio_to_main)
                                    .finite();
                            let raw_size = inner_rect
                                .map(|rect| Vec2::new(rect.width(), rect.height()))
                                .unwrap_or_else(|| Vec2::new(outer.width(), outer.height()))
                                .finite();
                            let read_size =
                                Vec2::new(raw_size.x * ratio_to_main, raw_size.y * ratio_to_main)
                                    .finite();
                            if read_pos.is_finite() && raw_size.is_finite() && read_size.is_finite()
                            {
                                readback = Some((Some(read_pos), raw_size, read_size));
                            }
                        } else if let Some(inner) = inner_rect {
                            let raw_size = Vec2::new(inner.width(), inner.height()).finite();
                            let read_size =
                                Vec2::new(raw_size.x * ratio_to_main, raw_size.y * ratio_to_main)
                                    .finite();
                            if raw_size.is_finite() && read_size.is_finite() {
                                readback = Some((None, raw_size, read_size));
                            }
                        }
                        draw(ui, &local_spec, &mut result);
                        collected_events.extend(collect_window_input(ui, pos, ratio_to_main));
                    }
                    egui::ViewportClass::EmbeddedWindow => {
                        draw(ui, spec, &mut result);
                    }
                    _ => {
                        draw(ui, spec, &mut result);
                    }
                }
                result
            });
            let readback_matches = matches!(
                readback,
                Some((Some(read_pos), raw_size, read_size))
                    if (read_pos.x - pos.x).abs() <= 0.5
                        && (read_pos.y - pos.y).abs() <= 0.5
                        && ((raw_size.x - size.x).abs() <= 0.5
                            && (raw_size.y - size.y).abs() <= 0.5
                            || (read_size.x - size.x).abs() <= 0.5
                                && (read_size.y - size.y).abs() <= 0.5)
            );
            if let Some(child_ppp) = observed_scale {
                let previous_scale = self.child_scales.insert(spec.surface, child_ppp);
                let first_seen = self.initialized_viewports.insert(spec.surface);
                if defer_first_visible {
                    self.pending_reveal.insert(spec.surface, 0);
                }
                let ratio = main_scale / child_ppp;
                let scale_changed =
                    previous_scale.is_some_and(|prev| (prev - child_ppp).abs() > 1e-3);
                let size_differs = (ratio - 1.0).abs() > 1e-4;
                let hidden_readback_mismatch = already_hidden_age.is_some() && !readback_matches;
                if (first_seen && size_differs) || scale_changed || hidden_readback_mismatch {
                    let target = Vec2::new(pos.x * ratio, pos.y * ratio).finite();
                    ctx.send_viewport_cmd_to(
                        viewport_id,
                        ViewportCommand::OuterPosition(egui::pos2(target.x, target.y)),
                    );
                    let target_size = Vec2::new(size.x * ratio, size.y * ratio).finite();
                    ctx.send_viewport_cmd_to(
                        viewport_id,
                        ViewportCommand::InnerSize(egui::vec2(target_size.x, target_size.y)),
                    );
                }
            }
            if let Some(age) = already_hidden_age {
                let next_age = age.saturating_add(1);
                let readback_ready = readback_matches || readback.is_none();
                if readback_ready || next_age >= MAX_REVEAL_WAIT_FRAMES {
                    ctx.send_viewport_cmd_to(viewport_id, ViewportCommand::Visible(true));
                    self.pending_reveal.remove(&spec.surface);
                } else {
                    self.pending_reveal.insert(spec.surface, next_age);
                }
            }
            if close_requested {
                self.close_requests.push(spec.surface);
            }
            if let Some((read_pos_opt, raw_size, read_size)) = readback {
                if hidden_for_reveal {
                    // 隐藏首帧等待几何校正期间，不把旧 / 默认窗口几何写回核心。
                } else {
                    let mut new_pos = pos;
                    let mut moved = false;
                    if let Some(read_pos) = read_pos_opt {
                        moved =
                            (read_pos.x - pos.x).abs() > 0.5 || (read_pos.y - pos.y).abs() > 0.5;
                        if moved {
                            new_pos = read_pos;
                        }
                    }
                    // 正常运行中 inner_rect 是子视口逻辑点（需换算回主逻辑点）；
                    // 若上报尺寸已等于核心主逻辑尺寸（无头 mock / 旧集成），视为未变化。
                    let raw_unchanged =
                        (raw_size.x - size.x).abs() <= 0.5 && (raw_size.y - size.y).abs() <= 0.5;
                    let resized = if raw_unchanged {
                        false
                    } else {
                        (read_size.x - size.x).abs() > 0.5 || (read_size.y - size.y).abs() > 0.5
                    };
                    let new_size = if resized { read_size } else { size };
                    if moved || resized {
                        self.geometry_updates
                            .push((spec.surface, new_pos, new_size));
                        if let Some(record) = self.windows.get_mut(&spec.surface) {
                            record.pos = new_pos;
                            record.size = new_size;
                        }
                    }
                }
            }
            self.window_events.extend(collected_events);
            let _ = result;
        }
        self.window_focused = child_focused;
    }
}

fn finite_scale(value: f32) -> f32 {
    if value.is_finite() && value > 0.0 {
        value
    } else {
        1.0
    }
}

/// 隐藏等待几何校正的新 egui 子窗口最多等待的帧数；超时后仍显示，避免异常平台永久不可见。
const MAX_REVEAL_WAIT_FRAMES: u8 = 6;

/// 读取全局光标物理屏幕坐标与鼠标主按键状态。
///
/// 仅在 Windows 桌面后端有效；无头 / 非 Windows 平台返回 `None`，由调用方回退到
/// 视口内指针事件。
#[cfg(target_os = "windows")]
fn platform_cursor_and_primary() -> Option<((f32, f32), bool)> {
    #[repr(C)]
    struct Point {
        x: i32,
        y: i32,
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetCursorPos(point: *mut Point) -> i32;
        fn GetAsyncKeyState(virtual_key: i32) -> i16;
    }
    const VK_LBUTTON: i32 = 0x01;
    let mut point = Point { x: 0, y: 0 };
    // SAFETY: `point` 指向栈上有效且按 C 布局对齐的 POINT；GetCursorPos 只写入该结构。
    let ok = unsafe { GetCursorPos(&mut point) };
    if ok == 0 {
        return None;
    }
    // SAFETY: GetAsyncKeyState 是纯查询，不接收指针参数；高位为 1 表示当前按下。
    let pressed = unsafe { GetAsyncKeyState(VK_LBUTTON) } < 0;
    Some(((point.x as f32, point.y as f32), pressed))
}

#[cfg(not(target_os = "windows"))]
fn platform_cursor_and_primary() -> Option<((f32, f32), bool)> {
    None
}

/// 在父视口内用 `egui::Window` 按全局位置绘制浮窗（单视口 / 嵌入回退共用）。
fn show_embedded_windows(
    ctx: &Context,
    windows: &[FloatingWindowSpec],
    clamp: impl Fn(Vec2, Vec2) -> (Vec2, Vec2),
    draw: &mut dyn FnMut(&mut Ui, &FloatingWindowSpec, &mut WindowFrameResult),
) {
    let mut back_to_front = Vec::with_capacity(windows.len());
    for spec in windows.iter().rev() {
        let (pos, size) = clamp(spec.pos, spec.size);
        let global_spec = FloatingWindowSpec {
            surface: spec.surface,
            title: spec.title.clone(),
            pos,
            size,
            z_order: spec.z_order,
            focused: spec.focused,
        };
        let id = floating_window_id(global_spec.surface);
        back_to_front.push(id);
        let mut result = WindowFrameResult {
            frame: Some(egui::Rect::from_min_size(
                egui::pos2(pos.x, pos.y),
                egui::vec2(size.x, size.y),
            )),
            ..WindowFrameResult::default()
        };
        let _ = egui::Window::new(global_spec.title.clone())
            .id(id)
            .title_bar(false)
            .movable(false)
            .resizable(false)
            .collapsible(false)
            .constrain(false)
            .order(egui::Order::Middle)
            .frame(egui::Frame::NONE)
            .fixed_pos(egui::pos2(pos.x, pos.y))
            .fixed_size(egui::vec2(size.x, size.y))
            .show(ctx, |ui| {
                ui.set_min_size(egui::vec2(size.x, size.y));
                draw(ui, &global_spec, &mut result);
            });
    }
    for id in back_to_front {
        ctx.move_to_top(egui::LayerId::new(egui::Order::Middle, id));
    }
}

/// 把 egui 子 viewport 回调里的局部指针 / 按键输入换算成全局逻辑坐标事件。
fn collect_window_input(ui: &Ui, window_pos: Vec2, local_to_global: f32) -> Vec<Event> {
    let (pointer, pressed, released, down, escape) = ui.input(|input| {
        (
            input.pointer.latest_pos(),
            input.pointer.primary_pressed(),
            input.pointer.primary_released(),
            input.pointer.primary_down(),
            input.key_pressed(egui::Key::Escape),
        )
    });
    let scale = finite_scale(local_to_global);
    let mut events = Vec::new();
    if escape {
        events.push(Event::Escape);
    }
    if let Some(pos) = pointer {
        let at = Vec2::new(pos.x * scale + window_pos.x, pos.y * scale + window_pos.y);
        if pressed {
            events.push(Event::PointerDown {
                at,
                hit: PointerHit::None,
            });
        } else if down {
            events.push(Event::PointerMove { at });
        }
        if released {
            events.push(Event::PointerUp { at });
        }
    }
    events
}

/// 单视口回退后端：用 `egui::Window` 把浮窗画在当前上下文里（按工作区夹取）。
pub struct InViewportWindowHost {
    metrics: ViewportMetrics,
    work_area: WorkArea,
    windows: HashMap<SurfaceId, PlatformWindowRecord>,
    order: Vec<SurfaceId>,
    focused: Option<SurfaceId>,
    close_requests: Vec<SurfaceId>,
    min_window_size: Vec2,
}

impl InViewportWindowHost {
    /// 用工作区创建宿主（DPI 默认为 `1.0`）。
    pub fn new(work_area: WorkArea) -> Self {
        Self::with_metrics(work_area, ViewportMetrics::default())
    }

    /// 用工作区与 DPI 配置创建宿主。
    pub fn with_metrics(work_area: WorkArea, metrics: ViewportMetrics) -> Self {
        Self {
            metrics: metrics.sanitized(),
            work_area,
            windows: HashMap::new(),
            order: Vec::new(),
            focused: None,
            close_requests: Vec::new(),
            min_window_size: Vec2::new(160.0, 120.0),
        }
    }

    /// 更新工作区（逻辑点）。
    pub fn set_work_area(&mut self, work_area: WorkArea) {
        self.work_area = work_area;
    }

    /// 更新 DPI 配置。
    pub fn set_metrics(&mut self, metrics: ViewportMetrics) {
        self.metrics = metrics.sanitized();
    }

    /// 单视口后端始终按工作区夹取，不允许浮出主窗口。
    pub fn allow_outside_main(&self) -> bool {
        false
    }

    /// 设置浮窗最小尺寸。
    pub fn set_min_window_size(&mut self, size: Vec2) {
        self.min_window_size = size.sanitized();
    }

    /// 查询某个浮窗的平台记录。
    pub fn window_record(&self, surface: SurfaceId) -> Option<&PlatformWindowRecord> {
        self.windows.get(&surface)
    }

    /// 最近同步的显式层序（从前到后）。
    pub fn z_order(&self) -> &[SurfaceId] {
        &self.order
    }

    /// 当前焦点浮窗。
    pub fn focused(&self) -> Option<SurfaceId> {
        self.focused
    }
}

impl PlatformHost for InViewportWindowHost {
    fn viewport_metrics(&self) -> ViewportMetrics {
        self.metrics
    }

    fn work_area(&self) -> WorkArea {
        self.work_area
    }

    fn allow_outside_main(&self) -> bool {
        false
    }

    fn set_min_window_size(&mut self, size: Vec2) {
        self.min_window_size = size.sanitized();
    }

    fn ensure_window(&mut self, spec: &FloatingWindowSpec) {
        let (pos, size) = PlatformHost::clamp_geometry(self, spec.pos, spec.size);
        let record = self
            .windows
            .entry(spec.surface)
            .or_insert_with(|| PlatformWindowRecord {
                title: spec.title.clone(),
                pos,
                size,
                visible: true,
            });
        record.title = spec.title.clone();
        record.pos = pos;
        record.size = size;
        record.visible = true;
    }

    fn set_window_geometry(&mut self, surface: SurfaceId, pos: Vec2, size: Vec2) {
        let (pos, size) = PlatformHost::clamp_geometry(self, pos, size);
        if let Some(record) = self.windows.get_mut(&surface) {
            record.pos = pos;
            record.size = size;
        }
    }

    fn hide_window(&mut self, surface: SurfaceId) {
        if let Some(record) = self.windows.get_mut(&surface) {
            record.visible = false;
        }
    }

    fn show_window(&mut self, surface: SurfaceId) {
        if let Some(record) = self.windows.get_mut(&surface) {
            record.visible = true;
        }
    }

    fn destroy_window(&mut self, surface: SurfaceId) {
        self.windows.remove(&surface);
        self.order.retain(|id| *id != surface);
        if self.focused == Some(surface) {
            self.focused = None;
        }
    }

    fn sync_z_order(&mut self, order_front_to_back: &[SurfaceId], focused: Option<SurfaceId>) {
        self.order = order_front_to_back.to_vec();
        self.focused = focused;
    }

    fn take_close_requests(&mut self) -> Vec<SurfaceId> {
        std::mem::take(&mut self.close_requests)
    }

    fn show_windows(
        &mut self,
        ctx: &Context,
        windows: &[FloatingWindowSpec],
        draw: &mut dyn FnMut(&mut Ui, &FloatingWindowSpec, &mut WindowFrameResult),
    ) {
        let work_area = self.work_area;
        show_embedded_windows(
            ctx,
            windows,
            |pos, size| work_area.clamp_geometry(pos, size),
            draw,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn work_area_clamps_geometry_and_size() {
        let area = WorkArea::from_origin_size(Vec2::ZERO, Vec2::new(800.0, 600.0));
        assert_eq!(area.size(), Vec2::new(800.0, 600.0));
        assert!(area.contains(Vec2::new(0.0, 0.0)));
        assert!(area.contains(Vec2::new(800.0, 600.0)));
        assert!(!area.contains(Vec2::new(801.0, 0.0)));

        let (pos, size) = area.clamp_geometry(Vec2::new(-50.0, -60.0), Vec2::new(200.0, 150.0));
        assert_eq!(pos, Vec2::ZERO);
        assert_eq!(size, Vec2::new(200.0, 150.0));

        let (pos, size) = area.clamp_geometry(Vec2::new(900.0, 900.0), Vec2::new(200.0, 150.0));
        assert_eq!(pos, Vec2::new(600.0, 450.0));
        assert_eq!(size, Vec2::new(200.0, 150.0));

        let (pos, size) = area.clamp_geometry(Vec2::new(100.0, 100.0), Vec2::new(2000.0, 1500.0));
        assert_eq!(size, Vec2::new(800.0, 600.0));
        assert_eq!(pos, Vec2::ZERO);

        let (pos, size) = area.clamp_geometry(
            Vec2::new(f32::NAN, f32::INFINITY),
            Vec2::new(f32::NAN, -5.0),
        );
        assert!(pos.is_finite() && size.is_finite());
        assert!(pos.x >= 0.0 && pos.y >= 0.0);
        assert!(size.x >= 0.0 && size.y >= 0.0);
    }

    #[test]
    fn viewport_metrics_round_trips_logical_and_physical() {
        let metrics = ViewportMetrics::new(2.0);
        let physical = metrics.logical_to_physical(Vec2::new(10.0, 20.0));
        assert_eq!(physical, Vec2::new(20.0, 40.0));
        let logical = metrics.physical_to_logical(physical);
        assert!((logical.x - 10.0).abs() < 1e-4 && (logical.y - 20.0).abs() < 1e-4);

        assert_eq!(ViewportMetrics::new(0.0).pixels_per_point, 1.0);
        assert_eq!(ViewportMetrics::new(f32::NAN).pixels_per_point, 1.0);
    }

    #[test]
    fn work_area_normalizes_inverted_corners() {
        let area = WorkArea::new(Vec2::new(100.0, 100.0), Vec2::new(0.0, 0.0));
        assert_eq!(area.min, Vec2::ZERO);
        assert_eq!(area.max, Vec2::new(100.0, 100.0));
    }

    #[test]
    fn native_prepare_frame_reads_main_viewport_origin_and_scale() {
        let ctx = Context::default();
        let mut host = NativeViewportHost::new(WorkArea::default());
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            viewports: std::iter::once((
                ViewportId::ROOT,
                egui::ViewportInfo {
                    inner_rect: Some(egui::Rect::from_min_size(
                        egui::pos2(120.0, 80.0),
                        egui::vec2(800.0, 600.0),
                    )),
                    outer_rect: Some(egui::Rect::from_min_size(
                        egui::pos2(100.0, 60.0),
                        egui::vec2(840.0, 650.0),
                    )),
                    native_pixels_per_point: Some(1.25),
                    ..Default::default()
                },
            ))
            .collect(),
            ..Default::default()
        };
        let mut output = ctx.run_ui(raw, |ui| {
            PlatformHost::prepare_frame(&mut host, ui.ctx());
        });
        output.textures_delta.clear();
        assert_eq!(host.main_origin(), Vec2::new(120.0, 80.0));
        assert!((host.main_scale() - 1.25).abs() < 1e-4);
    }

    #[test]
    fn native_sync_z_order_focus_is_edge_triggered() {
        let ctx = Context::default();
        let mut host = NativeViewportHost::new(WorkArea::default());
        let tree =
            docking_core::Tree::new_with_leaf(vec![docking_core::TabId::mint()]).expect("leaf");
        let mut space = docking_core::DockSpace::new(tree);
        let root = space.main().root().expect("root");
        let tab = space.main().active_tab(root).expect("tab");
        let surface = space
            .tear_out_tab(tab, docking_core::WindowState::default())
            .expect("tear out");
        let raw = || egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            ..Default::default()
        };
        let mut output = ctx.run_ui(raw(), |ui| {
            PlatformHost::prepare_frame(&mut host, ui.ctx());
            PlatformHost::sync_z_order(&mut host, &[surface], Some(surface));
            PlatformHost::sync_z_order(&mut host, &[surface], Some(surface));
        });
        output.textures_delta.clear();
        assert_eq!(host.focus_request_count(), 1);
        for _ in 0..3 {
            let mut output = ctx.run_ui(raw(), |_ui| {
                PlatformHost::sync_z_order(&mut host, &[surface], Some(surface));
            });
            output.textures_delta.clear();
        }
        assert_eq!(host.focus_request_count(), 1);
        let mut output = ctx.run_ui(raw(), |_ui| {
            PlatformHost::sync_z_order(&mut host, &[], None);
            PlatformHost::sync_z_order(&mut host, &[], None);
        });
        output.textures_delta.clear();
        assert_eq!(host.focus_request_count(), 2);
        let mut output = ctx.run_ui(raw(), |_ui| {
            PlatformHost::sync_z_order(&mut host, &[], None);
        });
        output.textures_delta.clear();
        assert_eq!(host.focus_request_count(), 2);
    }

    #[test]
    fn new_native_window_stays_hidden_until_scale_corrected_geometry_is_ready() {
        use std::sync::{Arc, Mutex};

        #[derive(Default)]
        struct Capture {
            outer: Option<egui::Rect>,
            inner: Option<egui::Rect>,
            builder_visible: Option<Option<bool>>,
            builder_position: Option<Option<egui::Pos2>>,
            builder_inner_size: Option<Option<egui::Vec2>>,
        }

        let capture = Arc::new(Mutex::new(Capture::default()));
        {
            let mut guard = capture.lock().expect("capture lock");
            guard.outer = Some(egui::Rect::from_min_size(
                egui::pos2(240.0, 96.0),
                egui::vec2(208.0, 144.0),
            ));
            guard.inner = Some(guard.outer.expect("outer"));
        }
        let shared = Arc::clone(&capture);
        let ctx = Context::default();
        ctx.set_embed_viewports(false);
        egui::Context::set_immediate_viewport_renderer(move |child_ctx, immediate| {
            let egui::ImmediateViewport {
                ids,
                builder,
                mut viewport_ui_cb,
            } = immediate;
            let (size, outer, inner) = {
                let mut guard = shared.lock().expect("capture lock");
                if guard.builder_visible.is_none() {
                    guard.builder_visible = Some(builder.visible);
                    guard.builder_position = Some(builder.position);
                    guard.builder_inner_size = Some(builder.inner_size);
                }
                let size = builder.inner_size.unwrap_or(egui::vec2(260.0, 180.0));
                (size, guard.outer, guard.inner)
            };
            let mut raw = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                time: Some(1.0),
                focused: true,
                ..Default::default()
            };
            raw.viewport_id = ids.this;
            raw.viewports.insert(
                ids.this,
                egui::ViewportInfo {
                    outer_rect: outer,
                    inner_rect: inner,
                    native_pixels_per_point: Some(1.25),
                    ..Default::default()
                },
            );
            let mut output = child_ctx.run_ui(raw, |ui| viewport_ui_cb(ui));
            output.textures_delta.clear();
        });

        let tree =
            docking_core::Tree::new_with_leaf(vec![docking_core::TabId::mint()]).expect("leaf");
        let mut space = docking_core::DockSpace::new(tree);
        let root = space.main().root().expect("root");
        let tab = space.main().active_tab(root).expect("tab");
        let surface = space
            .tear_out_tab(
                tab,
                docking_core::WindowState::new(Vec2::new(300.0, 120.0), Vec2::new(260.0, 180.0)),
            )
            .expect("tear out");
        let viewport_id = NativeViewportHost::viewport_id(surface);
        let spec = FloatingWindowSpec {
            surface,
            title: "125%".to_owned(),
            pos: Vec2::new(300.0, 120.0),
            size: Vec2::new(260.0, 180.0),
            z_order: 1,
            focused: true,
        };
        let mut host = NativeViewportHost::new(WorkArea::unbounded());
        PlatformHost::ensure_window(&mut host, &spec);
        let raw = || egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 700.0),
            )),
            focused: true,
            viewports: std::iter::once((
                ViewportId::ROOT,
                egui::ViewportInfo {
                    inner_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(900.0, 700.0),
                    )),
                    outer_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(900.0, 700.0),
                    )),
                    native_pixels_per_point: Some(1.0),
                    ..Default::default()
                },
            ))
            .collect(),
            ..Default::default()
        };
        let child_commands = |output: &egui::FullOutput| -> Vec<ViewportCommand> {
            output
                .viewport_output
                .get(&viewport_id)
                .map(|viewport| viewport.commands.clone())
                .unwrap_or_default()
        };

        // 首帧：新子窗隐藏创建并下发 125% 缩放校正后的坐标/尺寸，但暂不显示。
        let mut output = ctx.run_ui(raw(), |ui| {
            PlatformHost::prepare_frame(&mut host, ui.ctx());
            PlatformHost::show_windows(
                &mut host,
                ui.ctx(),
                std::slice::from_ref(&spec),
                &mut |_ui, _spec, _result| {},
            );
        });
        output.textures_delta.clear();
        let commands = child_commands(&output);
        assert!(
            commands
                .iter()
                .any(|command| matches!(command, ViewportCommand::OuterPosition(pos) if (pos.x - 240.0).abs() < 0.1 && (pos.y - 96.0).abs() < 0.1)),
            "首帧应下发按 125% 子视口换算后的 OuterPosition，实际 {commands:?}"
        );
        assert!(
            commands
                .iter()
                .any(|command| matches!(command, ViewportCommand::InnerSize(_))),
            "首帧应下发按 125% 子视口换算后的 InnerSize，实际 {commands:?}"
        );
        assert!(
            !commands
                .iter()
                .any(|command| matches!(command, ViewportCommand::Visible(true))),
            "几何回读确认前不得显示新子窗，实际 {commands:?}"
        );
        {
            let guard = capture.lock().expect("capture lock");
            assert_eq!(
                guard.builder_visible,
                Some(Some(false)),
                "真实主视口下新子窗首帧必须以 visible=false 隐藏创建"
            );
            assert!(
                guard.builder_position.is_some() && guard.builder_inner_size.is_some(),
                "首帧仍应携带初始位置 / 尺寸"
            );
        }

        // 次帧：回读已等于校正后的目标几何，确认后才发送 Visible(true) 显示。
        let mut output = ctx.run_ui(raw(), |ui| {
            PlatformHost::prepare_frame(&mut host, ui.ctx());
            PlatformHost::show_windows(
                &mut host,
                ui.ctx(),
                std::slice::from_ref(&spec),
                &mut |_ui, _spec, _result| {},
            );
        });
        output.textures_delta.clear();
        let commands = child_commands(&output);
        assert!(
            commands
                .iter()
                .any(|command| matches!(command, ViewportCommand::Visible(true))),
            "几何确认后的次帧应显示新子窗，实际 {commands:?}"
        );
        assert!(
            PlatformHost::take_geometry_updates(&mut host).is_empty(),
            "隐藏校正期间不得把旧几何回读写回核心"
        );
        assert!(
            commands
                .iter()
                .all(|command| !matches!(command, ViewportCommand::OuterPosition(_))),
            "已校正几何不应重复下发位置"
        );
    }

    #[test]
    fn native_mixed_dpi_geometry_write_and_readback_round_trip() {
        use std::sync::{Arc, Mutex};

        for (main_ppp, child_ppp) in [(1.0_f32, 1.25_f32), (1.25_f32, 1.0_f32)] {
            let sim = Arc::new(Mutex::new((None::<egui::Rect>, None::<egui::Rect>)));
            let shared_sim = Arc::clone(&sim);
            let ctx = Context::default();
            ctx.set_embed_viewports(false);
            egui::Context::set_immediate_viewport_renderer(move |child_ctx, immediate| {
                let egui::ImmediateViewport {
                    ids,
                    builder,
                    mut viewport_ui_cb,
                } = immediate;
                let (outer, inner) = {
                    let guard = shared_sim.lock().expect("sim lock");
                    *guard
                };
                let size = builder.inner_size.unwrap_or(egui::vec2(260.0, 180.0));
                let mut raw = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                    time: Some(1.0),
                    focused: true,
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

            let tree =
                docking_core::Tree::new_with_leaf(vec![docking_core::TabId::mint()]).expect("leaf");
            let mut space = docking_core::DockSpace::new(tree);
            let root = space.main().root().expect("root");
            let tab = space.main().active_tab(root).expect("tab");
            let floating = space
                .tear_out_tab(
                    tab,
                    docking_core::WindowState::new(
                        Vec2::new(300.0, 120.0),
                        Vec2::new(260.0, 180.0),
                    ),
                )
                .expect("tear out");
            let viewport_id = NativeViewportHost::viewport_id(floating);
            let spec = FloatingWindowSpec {
                surface: floating,
                title: "Mixed DPI".to_owned(),
                pos: Vec2::new(300.0, 120.0),
                size: Vec2::new(260.0, 180.0),
                z_order: 1,
                focused: true,
            };
            let mut host = NativeViewportHost::new(WorkArea::default());
            PlatformHost::ensure_window(&mut host, &spec);
            let root_raw = || egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 600.0),
                )),
                focused: true,
                time: Some(1.0),
                viewports: std::iter::once((
                    ViewportId::ROOT,
                    egui::ViewportInfo {
                        inner_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(900.0, 600.0),
                        )),
                        outer_rect: Some(egui::Rect::from_min_size(
                            egui::Pos2::ZERO,
                            egui::vec2(900.0, 600.0),
                        )),
                        native_pixels_per_point: Some(main_ppp),
                        ..Default::default()
                    },
                ))
                .collect(),
                ..Default::default()
            };
            let outer_positions = |output: &egui::FullOutput| -> Vec<egui::Pos2> {
                output
                    .viewport_output
                    .get(&viewport_id)
                    .map(|viewport| {
                        viewport
                            .commands
                            .iter()
                            .filter_map(|command| match command {
                                ViewportCommand::OuterPosition(pos) => Some(*pos),
                                _ => None,
                            })
                            .collect()
                    })
                    .unwrap_or_default()
            };

            // 第一帧：首次观察子视口 DPI 后发送换算后的 OuterPosition 校正。
            let mut output = ctx.run_ui(root_raw(), |ui| {
                PlatformHost::prepare_frame(&mut host, ui.ctx());
                PlatformHost::show_windows(
                    &mut host,
                    ui.ctx(),
                    std::slice::from_ref(&spec),
                    &mut |_ui, _spec, _result| {},
                );
            });
            output.textures_delta.clear();
            let first = outer_positions(&output);
            assert_eq!(first.len(), 1, "main={main_ppp} child={child_ppp}");
            let expected_child_pos =
                egui::pos2(300.0 * main_ppp / child_ppp, 120.0 * main_ppp / child_ppp);
            assert!(
                (first[0].x - expected_child_pos.x).abs() < 0.01
                    && (first[0].y - expected_child_pos.y).abs() < 0.01,
                "main={main_ppp} child={child_ppp}: expected {expected_child_pos:?}, got {:?}",
                first[0]
            );

            // 模拟操作系统按子视口逻辑坐标回读：outer_rect 为刚写入的值，inner 尺寸保持主逻辑尺寸。
            {
                let mut guard = sim.lock().expect("sim lock");
                guard.0 = Some(egui::Rect::from_min_size(
                    first[0],
                    egui::vec2(260.0, 180.0),
                ));
                guard.1 = Some(egui::Rect::from_min_size(
                    first[0],
                    egui::vec2(260.0, 180.0),
                ));
            }
            let mut output = ctx.run_ui(root_raw(), |ui| {
                PlatformHost::prepare_frame(&mut host, ui.ctx());
                PlatformHost::show_windows(
                    &mut host,
                    ui.ctx(),
                    std::slice::from_ref(&spec),
                    &mut |_ui, _spec, _result| {},
                );
            });
            output.textures_delta.clear();
            let updates = PlatformHost::take_geometry_updates(&mut host);
            assert!(
                updates.is_empty(),
                "写出的坐标与读回坐标必须严格一致，不得产生几何回读更新，实际 {updates:?}, main={main_ppp}, child={child_ppp}, first={first:?}"
            );
            assert!(outer_positions(&output).is_empty());

            // 拖动到新位置：只发送位置换算后的 OuterPosition（尺寸未变不重发 InnerSize）。
            let new_pos = Vec2::new(450.0, 240.0);
            let mut output = ctx.run_ui(root_raw(), |ui| {
                PlatformHost::prepare_frame(&mut host, ui.ctx());
                PlatformHost::show_windows(
                    &mut host,
                    ui.ctx(),
                    std::slice::from_ref(&spec),
                    &mut |_ui, _spec, _result| {},
                );
                PlatformHost::set_window_geometry(&mut host, floating, new_pos, spec.size);
            });
            output.textures_delta.clear();
            let moved_commands = outer_positions(&output);
            assert_eq!(moved_commands.len(), 1, "main={main_ppp} child={child_ppp}");
            let expected_new = egui::pos2(
                new_pos.x * main_ppp / child_ppp,
                new_pos.y * main_ppp / child_ppp,
            );
            assert!(
                (moved_commands[0].x - expected_new.x).abs() < 0.01
                    && (moved_commands[0].y - expected_new.y).abs() < 0.01,
                "expected {expected_new:?}, got {:?}",
                moved_commands[0]
            );
            assert!(
                output
                    .viewport_output
                    .get(&viewport_id)
                    .is_some_and(|viewport| viewport
                        .commands
                        .iter()
                        .all(|command| !matches!(command, ViewportCommand::InnerSize(_)))),
                "尺寸未变化时不得重发 InnerSize"
            );
            {
                let mut guard = sim.lock().expect("sim lock");
                guard.0 = Some(egui::Rect::from_min_size(
                    moved_commands[0],
                    egui::vec2(260.0, 180.0),
                ));
                guard.1 = Some(egui::Rect::from_min_size(
                    moved_commands[0],
                    egui::vec2(260.0, 180.0),
                ));
            }

            // 回读新位置：换算回主逻辑坐标与核心一致，无回读更新；重复下发同一几何不再发命令。
            let mut moved_spec = spec.clone();
            moved_spec.pos = new_pos;
            let mut output = ctx.run_ui(root_raw(), |ui| {
                PlatformHost::prepare_frame(&mut host, ui.ctx());
                PlatformHost::show_windows(
                    &mut host,
                    ui.ctx(),
                    std::slice::from_ref(&moved_spec),
                    &mut |_ui, _spec, _result| {},
                );
                PlatformHost::set_window_geometry(&mut host, floating, new_pos, spec.size);
            });
            output.textures_delta.clear();
            assert!(PlatformHost::take_geometry_updates(&mut host).is_empty());
            assert!(
                outer_positions(&output).is_empty(),
                "位置相对上次实际变更前不得重复发 OuterPosition"
            );
        }
    }
}
