//! 与 UI 框架无关的纯窗口协议：窗口宿主 trait、逻辑几何与工作区语义。
//!
//! 本模块不依赖 `egui`，也不依赖任何渲染后端。真实后端（例如 `docking-egui` 的
//! `NativeViewportHost` / `InViewportWindowHost`，或未来的 `winit` / 原生 Win32 后端）
//! 只需实现 [`WindowHost`]，窗口生命周期、层级同步、关闭请求拦截与输入事件回传都由
//! 这一层协议描述。

use docking_core::{Rect, SurfaceId, Vec2};

use crate::state::Event;

/// DPI 缩放配置：逻辑点与物理像素之间的换算比例。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ViewportMetrics {
    /// 每个逻辑点对应的物理像素数（`pixels_per_point`），恒为正有限值。
    pub pixels_per_point: f32,
}

impl Default for ViewportMetrics {
    fn default() -> Self {
        Self {
            pixels_per_point: 1.0,
        }
    }
}

impl ViewportMetrics {
    /// 构造并收敛 DPI 缩放；非有限或非正值回落到 `1.0`。
    pub fn new(pixels_per_point: f32) -> Self {
        Self { pixels_per_point }.sanitized()
    }

    /// 非法值（非有限、`<= 0`）回落为 `1.0`。
    pub fn sanitized(self) -> Self {
        let value = if self.pixels_per_point.is_finite() && self.pixels_per_point > 0.0 {
            self.pixels_per_point
        } else {
            1.0
        };
        Self {
            pixels_per_point: value,
        }
    }

    /// 逻辑点 → 物理像素。
    pub fn logical_to_physical(&self, logical: Vec2) -> Vec2 {
        let scale = self.sanitized().pixels_per_point;
        Vec2::new(logical.x * scale, logical.y * scale).finite()
    }

    /// 物理像素 → 逻辑点。
    pub fn physical_to_logical(&self, physical: Vec2) -> Vec2 {
        let scale = self.sanitized().pixels_per_point;
        Vec2::new(physical.x / scale, physical.y / scale).finite()
    }
}

/// 屏幕可用工作区（逻辑点）。
///
/// 支持两种语义：
/// - **有限工作区**：窗口位置与尺寸都被夹取在 `min..=max` 内（单视口回退或
///   关闭 `allow_outside_main` 时使用）；
/// - **无边界桌面**：不夹取位置，允许跨主窗口外与多屏负坐标自由定位（egui 多窗口
///   后端默认使用）。可通过 [`WorkArea::unbounded`] 构造。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WorkArea {
    /// 左上角（含）。
    pub min: Vec2,
    /// 右下角（含）。
    pub max: Vec2,
}

impl Default for WorkArea {
    fn default() -> Self {
        Self::from_origin_size(Vec2::ZERO, Vec2::new(1280.0, 720.0))
    }
}

impl WorkArea {
    /// 由两个角点构造并规范化（非有限值收敛为 0，角点顺序任意）。
    pub fn new(min: Vec2, max: Vec2) -> Self {
        let min = min.finite();
        let max = max.finite();
        Self {
            min: Vec2::new(min.x.min(max.x), min.y.min(max.y)),
            max: Vec2::new(min.x.max(max.x), min.y.max(max.y)),
        }
    }

    /// 由左上角与尺寸构造；负 / 非有限尺寸按 0 处理。
    pub fn from_origin_size(origin: Vec2, size: Vec2) -> Self {
        let origin = origin.finite();
        Self::new(origin, origin + size.sanitized())
    }

    /// 无边界桌面语义：不夹取窗口位置，仅收敛非有限值与负尺寸。
    pub fn unbounded() -> Self {
        Self {
            min: Vec2::new(-1.0e9, -1.0e9),
            max: Vec2::new(1.0e9, 1.0e9),
        }
    }

    /// 是否为无边界桌面语义（由 [`WorkArea::unbounded`] 构造）。
    pub fn is_unbounded(&self) -> bool {
        self.min.x <= -1.0e9 && self.min.y <= -1.0e9 && self.max.x >= 1.0e9 && self.max.y >= 1.0e9
    }

    /// 工作区宽度（恒为非负）。
    pub fn width(&self) -> f32 {
        (self.max.x - self.min.x).max(0.0)
    }

    /// 工作区高度（恒为非负）。
    pub fn height(&self) -> f32 {
        (self.max.y - self.min.y).max(0.0)
    }

    /// 工作区尺寸。
    pub fn size(&self) -> Vec2 {
        Vec2::new(self.width(), self.height())
    }

    /// 点是否落在工作区内（含边界）；无边界工作区对所有有限点返回 `true`。
    pub fn contains(&self, point: Vec2) -> bool {
        let point = point.finite();
        if self.is_unbounded() {
            return true;
        }
        point.x >= self.min.x
            && point.x <= self.max.x
            && point.y >= self.min.y
            && point.y <= self.max.y
    }

    /// 把窗口尺寸夹到工作区大小以内，并收敛非法值。
    pub fn clamp_size(&self, size: Vec2) -> Vec2 {
        let size = size.sanitized();
        if self.is_unbounded() {
            return size;
        }
        let area = self.size();
        Vec2::new(size.x.min(area.x), size.y.min(area.y))
    }

    /// 把窗口左上角夹到工作区内，保证整个窗口不越界。
    ///
    /// 窗口大于工作区时贴左上角（`size` 应已经过 [`WorkArea::clamp_size`]）。
    pub fn clamp_position(&self, pos: Vec2, size: Vec2) -> Vec2 {
        let pos = pos.finite();
        if self.is_unbounded() {
            return pos;
        }
        let size = self.clamp_size(size);
        let max_x = (self.max.x - size.x).max(self.min.x);
        let max_y = (self.max.y - size.y).max(self.min.y);
        Vec2::new(
            pos.x.max(self.min.x).min(max_x),
            pos.y.max(self.min.y).min(max_y),
        )
    }

    /// 同时夹取尺寸与位置，返回 `(pos, size)`。
    pub fn clamp_geometry(&self, pos: Vec2, size: Vec2) -> (Vec2, Vec2) {
        let size = self.clamp_size(size);
        (self.clamp_position(pos, size), size)
    }
}

/// 一个浮窗的渲染描述：几何为逻辑点，`z_order` 直接取自 `DockSpace`。
#[derive(Clone, Debug, PartialEq)]
pub struct FloatingWindowSpec {
    /// 浮窗的 `SurfaceId`。
    pub surface: SurfaceId,
    /// 标题栏文字。
    pub title: String,
    /// 左上角（逻辑点，已由适配器或宿主夹取）。
    pub pos: Vec2,
    /// 尺寸（逻辑点，已由适配器或宿主夹取）。
    pub size: Vec2,
    /// 显式层序号，越大越靠前。
    pub z_order: u64,
    /// 是否拥有焦点。
    pub focused: bool,
}

impl FloatingWindowSpec {
    /// 浮窗的逻辑矩形（左上角 + 尺寸）。
    pub fn rect(&self) -> Rect {
        Rect::from_origin_size(self.pos, self.size)
    }
}

/// 平台宿主侧记录的窗口状态（可用于测试与诊断）。
#[derive(Clone, Debug, PartialEq)]
pub struct PlatformWindowRecord {
    /// 窗口标题。
    pub title: String,
    /// 最近一次同步的逻辑位置（已夹取）。
    pub pos: Vec2,
    /// 最近一次同步的逻辑尺寸（已夹取）。
    pub size: Vec2,
    /// 是否可见（`Hide` 关闭策略会置为 `false` 而保留记录）。
    pub visible: bool,
}

/// 跨窗口全局指针状态（屏幕逻辑坐标）。
///
/// 仅 egui 多窗口后端实现 [`WindowHost::global_pointer_state`] 时提供；用于拖动
/// 浮窗标题栏期间在指针离开主视口 / 子视口后仍能持续追踪位置与主按键释放。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlobalPointerState {
    /// 指针在屏幕逻辑坐标中的位置。
    pub pos: Vec2,
    /// 主按键当前是否按下。
    pub primary_down: bool,
}

impl GlobalPointerState {
    /// 由屏幕逻辑坐标与主按键状态构造。
    pub fn new(pos: Vec2, primary_down: bool) -> Self {
        Self {
            pos: pos.finite(),
            primary_down,
        }
    }
}

/// 纯窗口宿主协议：不依赖任何 UI 框架。
///
/// 所有方法都有安全的默认实现，便于测试与轻量后端按需覆盖。生命周期方法
/// （[`WindowHost::ensure`] / [`WindowHost::set_geometry`] / [`WindowHost::hide`] /
/// [`WindowHost::show`] / [`WindowHost::destroy`]）不接触 `DockSpace`。
pub trait WindowHost {
    /// 当前 DPI 缩放。
    fn viewport_metrics(&self) -> ViewportMetrics {
        ViewportMetrics::default()
    }

    /// 当前屏幕可用工作区（逻辑点）。
    fn work_area(&self) -> WorkArea {
        WorkArea::default()
    }

    /// 主视口客户区左上角在屏幕逻辑坐标系中的原点。
    ///
    /// 默认零原点（单视口 / 嵌入后端）；egui 多窗口后端在主视口 `inner_rect.min`
    /// 可用时返回其屏幕逻辑坐标，使主面布局、浮窗布局与全部输入事件处于同一
    /// 屏幕逻辑坐标系。
    fn main_viewport_origin(&self) -> Vec2 {
        Vec2::ZERO
    }

    /// 跨窗口全局指针状态（屏幕逻辑坐标）；无原生全局指针钩子时返回 `None`。
    fn global_pointer_state(&self) -> Option<GlobalPointerState> {
        None
    }

    /// 是否允许浮窗定位在主窗口 / 工作区之外（egui 多窗口后端默认 `true`）。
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

    /// 按工作区语义夹取窗口几何。
    ///
    /// `allow_outside_main == true` 时只收敛非法值，不限制位置；否则按有限工作区夹取。
    fn clamp_geometry(&self, pos: Vec2, size: Vec2) -> (Vec2, Vec2) {
        if self.allow_outside_main() || self.work_area().is_unbounded() {
            (pos.finite(), size.sanitized())
        } else {
            self.work_area().clamp_geometry(pos, size)
        }
    }

    /// 屏幕坐标 → 逻辑坐标的转换钩子（默认按 [`ViewportMetrics`] 换算）。
    fn screen_to_logical(&self, screen: Vec2) -> Vec2 {
        self.viewport_metrics().physical_to_logical(screen)
    }

    /// 逻辑坐标 → 屏幕坐标的转换钩子（默认按 [`ViewportMetrics`] 换算）。
    fn logical_to_screen(&self, logical: Vec2) -> Vec2 {
        self.viewport_metrics().logical_to_physical(logical)
    }

    /// 确保平台侧存在该浮窗记录（不存在则创建，存在则同步标题与几何）。
    fn ensure(&mut self, _spec: &FloatingWindowSpec) {}

    /// 更新浮窗逻辑几何。
    fn set_geometry(&mut self, _surface: SurfaceId, _pos: Vec2, _size: Vec2) {}

    /// 隐藏浮窗但保留记录（`ClosePolicy::Hide`）。
    fn hide(&mut self, _surface: SurfaceId) {}

    /// 重新显示被隐藏的浮窗。
    fn show(&mut self, _surface: SurfaceId) {}

    /// 销毁浮窗记录与平台窗口。
    fn destroy(&mut self, _surface: SurfaceId) {}

    /// 同步显式层序（从前到后，直接来自 `DockSpace`）与焦点。
    fn sync_z_order(&mut self, _order_front_to_back: &[SurfaceId], _focused: Option<SurfaceId>) {}

    /// 取走自上一帧以来由平台捕获的关闭请求（关闭拦截，不直接销毁窗口）。
    fn take_close_requests(&mut self) -> Vec<SurfaceId> {
        Vec::new()
    }

    /// 取走自上一帧以来由平台采集的浮窗输入事件（全局逻辑坐标）。
    fn take_window_events(&mut self) -> Vec<Event> {
        Vec::new()
    }

    /// 取走平台侧回读到的窗口几何更新 `(surface, pos, size)`。
    fn take_geometry_updates(&mut self) -> Vec<(SurfaceId, Vec2, Vec2)> {
        Vec::new()
    }

    /// 通知宿主开始浮窗标题栏拖动。
    ///
    /// 多窗口后端已改为应用主控拖动，不依赖系统模态拖动循环；默认实现为空。
    fn start_window_drag(&mut self, _surface: SurfaceId) {}
}
