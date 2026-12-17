//! 多窗口端到端演示（阶段 6 / Stage 3，含集成参数验证窗口）。
//!
//! 运行方式（在仓库根目录）：
//!
//! ```text
//! cargo run -p docking-egui --example demo
//! ```
//!
//! 演示内容：
//!
//! - 以 `DockSpace` 承载主 surface 与多个浮动 surface，`DockArea::show_space`
//!   在同一帧里只读渲染主面与全部可见浮窗；
//! - 从主窗拖出单个 tab / 整片叶子成浮窗，拖动浮窗标题栏把整窗回停到主窗叶子；
//! - 默认使用 `NativeViewportHost`（基于 egui 内置 multi-viewport 的独立系统窗口，
//!   由 eframe 承载；默认允许浮窗定位到主窗口外），也可在顶栏或 `Parameters` 窗口实时切换到
//!   `InViewportWindowHost` 单窗口内嵌对照；
//! - 顶栏 `Parameters` 开关弹出可折叠分组的独立验证窗口，实时调节停靠罗盘 / 命中
//!   参数、双后端与 `ClosePolicy` / 浮窗尺寸、逐叶 `LeafPolicy`、全部 `EguiStyle`
//!   尺寸与核心配色，并支持底部一键 `Reset Defaults`；
//! - 顶栏动态切换 `ClosePolicy::{Hide, Detach, Delete}` 并即时应用到现有浮窗与新拖出的浮窗；
//! - 一键恢复所有被 `Hide` 隐藏的浮窗；
//! - 保存 / 恢复多 Surface JSON 快照（`to_dock_snapshot` / `from_dock_snapshot`）；
//! - 底部状态栏实时展示 surface 数量、焦点、显式 `z_order` 顺序与
//!   `DockSpace::validate_all()` 状态。
//!
//! 界面文案支持简体中文 / English 实时切换（默认简体中文），启动时自动探测系统
//! 自带 CJK 字体作为 egui fallback，探测不到时优雅降级不 panic。

use std::collections::HashMap;

use docking_core::snapshot::{from_dock_snapshot, to_dock_snapshot, NodeSnapshot, Snapshot};
use docking_core::{
    Axis, ClosePolicy, DockSpace, LeafDragPolicy, LeafDropPolicy, LeafPolicy, Node, NodeId,
    SurfaceError, SurfaceId, TabId, Tree, Vec2,
};
use docking_egui::{
    install_system_cjk_fallback, CjkFontStatus, DockArea, DockTexts, EguiStyle, FloatingWindowSpec,
    InViewportWindowHost, Locale, NativeViewportHost, PlatformHost, TabViewer, ViewportMetrics,
    WindowFrameResult, WorkArea,
};
use docking_interaction::{
    apply_space_command, ApplyEffect, Config as InteractionLayerConfig, DropOverlayMode, Event,
    GlobalPointerState, HitConfig, Interaction, InteractionConfig, SpaceApplyEffect, SpaceCommand,
};

/// 渲染 surface 种子，与 `DockArea` 的控件 id 派生绑定。
const SURFACE_SEED: u64 = 0xD0C4_0010;

/// `DemoViewer` 默认最小尺寸，与既有示例基线保持一致。
const DEFAULT_VIEWER_MIN_SIZE: Vec2 = Vec2::new(140.0, 100.0);

/// 初始 tab 的稳定 key，与语言无关；快照序列化只使用这些 key。
const INITIAL_TABS: [(&str, &str); 4] = [
    ("explorer", "Explorer"),
    ("outline", "Outline"),
    ("editor", "Editor"),
    ("console", "Console"),
];

/// 按语言返回文案：中文取 `zh`，英文取 `en`。
fn tr(locale: Locale, zh: &'static str, en: &'static str) -> &'static str {
    match locale {
        Locale::ZhCn => zh,
        Locale::EnUs => en,
    }
}

/// 按稳定 key 与当前语言取 tab 标题；未知 key 原样返回，避免丢失快照里的自定义 tab。
fn tab_title(locale: Locale, key: &str) -> String {
    match (locale, key) {
        (Locale::ZhCn, "explorer") => "资源管理器".to_owned(),
        (Locale::ZhCn, "outline") => "大纲".to_owned(),
        (Locale::ZhCn, "editor") => "编辑器".to_owned(),
        (Locale::ZhCn, "console") => "控制台".to_owned(),
        (Locale::EnUs, "explorer") => "Explorer".to_owned(),
        (Locale::EnUs, "outline") => "Outline".to_owned(),
        (Locale::EnUs, "editor") => "Editor".to_owned(),
        (Locale::EnUs, "console") => "Console".to_owned(),
        (_, other) => other.to_owned(),
    }
}

/// `ClosePolicy` 的本地化显示名。
fn close_policy_label(locale: Locale, policy: ClosePolicy) -> &'static str {
    match (locale, policy) {
        (Locale::ZhCn, ClosePolicy::Hide) => "隐藏",
        (Locale::ZhCn, ClosePolicy::Detach) => "分离",
        (Locale::ZhCn, ClosePolicy::Delete) => "删除",
        (Locale::EnUs, ClosePolicy::Hide) => "Hide",
        (Locale::EnUs, ClosePolicy::Detach) => "Detach",
        (Locale::EnUs, ClosePolicy::Delete) => "Delete",
    }
}

/// `LeafDropPolicy` 的本地化显示名。
fn leaf_drop_policy_label(locale: Locale, policy: LeafDropPolicy) -> &'static str {
    match (locale, policy) {
        (Locale::ZhCn, LeafDropPolicy::AllowAll) => "全部允许",
        (Locale::ZhCn, LeafDropPolicy::SplitOnly) => "仅拆分",
        (Locale::ZhCn, LeafDropPolicy::DenyAll) => "全部禁止",
        (Locale::EnUs, LeafDropPolicy::AllowAll) => "AllowAll",
        (Locale::EnUs, LeafDropPolicy::SplitOnly) => "SplitOnly",
        (Locale::EnUs, LeafDropPolicy::DenyAll) => "DenyAll",
    }
}

/// `LeafDragPolicy` 的本地化显示名。
fn leaf_drag_policy_label(locale: Locale, policy: LeafDragPolicy) -> &'static str {
    match (locale, policy) {
        (Locale::ZhCn, LeafDragPolicy::Free) => "自由",
        (Locale::ZhCn, LeafDragPolicy::NoFloat) => "禁止浮出",
        (Locale::ZhCn, LeafDragPolicy::StayInLeaf) => "仅限本叶",
        (Locale::ZhCn, LeafDragPolicy::Locked) => "锁定",
        (Locale::EnUs, LeafDragPolicy::Free) => "Free",
        (Locale::EnUs, LeafDragPolicy::NoFloat) => "NoFloat",
        (Locale::EnUs, LeafDragPolicy::StayInLeaf) => "StayInLeaf",
        (Locale::EnUs, LeafDragPolicy::Locked) => "Locked",
    }
}

/// 平台窗口宿主后端选择。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum BackendKind {
    /// egui 内置 multi-viewport 多窗口（Demo 默认；浮窗由 eframe 渲染为独立系统窗口，
    /// 嵌入 / 无头环境自动回退到 `egui::Window`）。
    NativeViewports,
    /// 单窗口内嵌：在当前窗口内用 `egui::Window` 绘制，用于对照验证。
    InViewportWindow,
}

impl BackendKind {
    /// 顶栏与参数窗口使用的英文标签（兼容既有调用方）。
    pub fn label(self) -> &'static str {
        self.label_for(Locale::EnUs)
    }

    /// 按当前语言返回后端的人类可读标签。
    pub fn label_for(self, locale: Locale) -> &'static str {
        match (locale, self) {
            (Locale::ZhCn, BackendKind::NativeViewports) => "egui 多窗口",
            (Locale::ZhCn, BackendKind::InViewportWindow) => "单窗口内嵌",
            (Locale::EnUs, BackendKind::NativeViewports) => "egui Multi-Window",
            (Locale::EnUs, BackendKind::InViewportWindow) => "Single-Window Embedded",
        }
    }
}

/// 具体后端分派：把两个 `PlatformHost` 实现收敛成一个可切换的枚举。
#[allow(clippy::large_enum_variant)]
enum DemoHost {
    Native(NativeViewportHost),
    InViewport(InViewportWindowHost),
}

impl DemoHost {
    fn new(kind: BackendKind, work_area: WorkArea) -> Self {
        match kind {
            BackendKind::NativeViewports => Self::Native(NativeViewportHost::new(work_area)),
            BackendKind::InViewportWindow => Self::InViewport(InViewportWindowHost::new(work_area)),
        }
    }

    fn set_work_area(&mut self, work_area: WorkArea) {
        match self {
            Self::Native(host) => host.set_work_area(work_area),
            Self::InViewport(host) => host.set_work_area(work_area),
        }
    }
}

impl PlatformHost for DemoHost {
    fn viewport_metrics(&self) -> ViewportMetrics {
        match self {
            Self::Native(host) => host.viewport_metrics(),
            Self::InViewport(host) => host.viewport_metrics(),
        }
    }

    fn work_area(&self) -> WorkArea {
        match self {
            Self::Native(host) => PlatformHost::work_area(host),
            Self::InViewport(host) => PlatformHost::work_area(host),
        }
    }

    fn prepare_frame(&mut self, ctx: &egui::Context) {
        if let Self::Native(host) = self {
            host.prepare_frame(ctx);
        }
    }

    fn uses_native_viewports(&self) -> bool {
        match self {
            Self::Native(host) => host.uses_native_viewports(),
            Self::InViewport(host) => host.uses_native_viewports(),
        }
    }

    fn floating_viewport_has_focus(&self) -> bool {
        match self {
            Self::Native(host) => host.floating_viewport_has_focus(),
            Self::InViewport(host) => host.floating_viewport_has_focus(),
        }
    }

    fn main_viewport_origin(&self) -> Vec2 {
        match self {
            Self::Native(host) => PlatformHost::main_viewport_origin(host),
            Self::InViewport(host) => PlatformHost::main_viewport_origin(host),
        }
    }

    fn main_viewport_scale(&self) -> f32 {
        match self {
            Self::Native(host) => PlatformHost::main_viewport_scale(host),
            Self::InViewport(host) => PlatformHost::main_viewport_scale(host),
        }
    }

    fn global_pointer_state(&self) -> Option<GlobalPointerState> {
        match self {
            Self::Native(host) => PlatformHost::global_pointer_state(host),
            Self::InViewport(host) => PlatformHost::global_pointer_state(host),
        }
    }

    fn allow_outside_main(&self) -> bool {
        match self {
            Self::Native(host) => PlatformHost::allow_outside_main(host),
            Self::InViewport(host) => PlatformHost::allow_outside_main(host),
        }
    }

    fn set_allow_outside_main(&mut self, allow: bool) {
        match self {
            Self::Native(host) => PlatformHost::set_allow_outside_main(host, allow),
            Self::InViewport(host) => PlatformHost::set_allow_outside_main(host, allow),
        }
    }

    fn min_window_size(&self) -> Vec2 {
        match self {
            Self::Native(host) => PlatformHost::min_window_size(host),
            Self::InViewport(host) => PlatformHost::min_window_size(host),
        }
    }

    fn set_min_window_size(&mut self, size: Vec2) {
        match self {
            Self::Native(host) => PlatformHost::set_min_window_size(host, size),
            Self::InViewport(host) => PlatformHost::set_min_window_size(host, size),
        }
    }

    fn clamp_geometry(&self, pos: Vec2, size: Vec2) -> (Vec2, Vec2) {
        match self {
            Self::Native(host) => PlatformHost::clamp_geometry(host, pos, size),
            Self::InViewport(host) => PlatformHost::clamp_geometry(host, pos, size),
        }
    }

    fn ensure_window(&mut self, spec: &FloatingWindowSpec) {
        match self {
            Self::Native(host) => PlatformHost::ensure_window(host, spec),
            Self::InViewport(host) => PlatformHost::ensure_window(host, spec),
        }
    }

    fn set_window_geometry(&mut self, surface: SurfaceId, pos: Vec2, size: Vec2) {
        match self {
            Self::Native(host) => PlatformHost::set_window_geometry(host, surface, pos, size),
            Self::InViewport(host) => PlatformHost::set_window_geometry(host, surface, pos, size),
        }
    }

    fn hide_window(&mut self, surface: SurfaceId) {
        match self {
            Self::Native(host) => PlatformHost::hide_window(host, surface),
            Self::InViewport(host) => PlatformHost::hide_window(host, surface),
        }
    }

    fn show_window(&mut self, surface: SurfaceId) {
        match self {
            Self::Native(host) => PlatformHost::show_window(host, surface),
            Self::InViewport(host) => PlatformHost::show_window(host, surface),
        }
    }

    fn destroy_window(&mut self, surface: SurfaceId) {
        match self {
            Self::Native(host) => PlatformHost::destroy_window(host, surface),
            Self::InViewport(host) => PlatformHost::destroy_window(host, surface),
        }
    }

    fn sync_z_order(&mut self, order_front_to_back: &[SurfaceId], focused: Option<SurfaceId>) {
        match self {
            Self::Native(host) => PlatformHost::sync_z_order(host, order_front_to_back, focused),
            Self::InViewport(host) => {
                PlatformHost::sync_z_order(host, order_front_to_back, focused)
            }
        }
    }

    fn take_close_requests(&mut self) -> Vec<SurfaceId> {
        match self {
            Self::Native(host) => PlatformHost::take_close_requests(host),
            Self::InViewport(host) => PlatformHost::take_close_requests(host),
        }
    }

    fn take_window_events(&mut self) -> Vec<Event> {
        match self {
            Self::Native(host) => PlatformHost::take_window_events(host),
            Self::InViewport(host) => PlatformHost::take_window_events(host),
        }
    }

    fn take_geometry_updates(&mut self) -> Vec<(SurfaceId, Vec2, Vec2)> {
        match self {
            Self::Native(host) => PlatformHost::take_geometry_updates(host),
            Self::InViewport(host) => PlatformHost::take_geometry_updates(host),
        }
    }

    fn start_window_drag(&mut self, surface: SurfaceId) {
        match self {
            Self::Native(host) => PlatformHost::start_window_drag(host, surface),
            Self::InViewport(host) => PlatformHost::start_window_drag(host, surface),
        }
    }

    fn show_windows(
        &mut self,
        ctx: &egui::Context,
        windows: &[FloatingWindowSpec],
        draw: &mut dyn FnMut(&mut egui::Ui, &FloatingWindowSpec, &mut WindowFrameResult),
    ) {
        match self {
            Self::Native(host) => PlatformHost::show_windows(host, ctx, windows, draw),
            Self::InViewport(host) => PlatformHost::show_windows(host, ctx, windows, draw),
        }
    }
}

/// 参数窗口中的全部可调参数（复位时整体替换为默认值）。
#[derive(Clone, Debug, PartialEq)]
pub struct DemoParameters {
    /// 当前界面语言（默认简体中文 `zh-CN`）。
    pub locale: Locale,
    /// 停靠指引模式：`Compass`（默认）/ `EdgeBand`。
    pub overlay_mode: DropOverlayMode,
    /// 多叶 surface 是否启用根外缘 4 键。
    pub root_outer_compass: bool,
    /// `EdgeBand` 边缘带比例。
    pub edge_ratio: f32,
    /// 横向起拖阈值（逻辑点）。
    pub drag_threshold_x: f32,
    /// 纵向起拖阈值（逻辑点）。
    pub drag_threshold_y: f32,
    /// 平台窗口宿主后端（默认 `BackendKind::NativeViewports`，即 egui 多窗口）。
    pub backend: BackendKind,
    /// egui 多窗口模式下是否允许浮窗定位到主窗口 / 工作区之外（默认开启）。
    pub allow_outside_main: bool,
    /// 浮窗关闭策略。
    pub close_policy: ClosePolicy,
    /// 全部 `EguiStyle` 字段；罗盘按钮尺寸 / 间距沿用 `dock_compass_size` / `dock_compass_gap`。
    pub style: EguiStyle,
    /// `DemoViewer::min_size` 返回值。
    pub viewer_min_size: Vec2,
}

impl Default for DemoParameters {
    fn default() -> Self {
        let hit = HitConfig::default();
        let interaction = InteractionConfig::default();
        Self {
            locale: Locale::ZhCn,
            overlay_mode: hit.mode,
            root_outer_compass: hit.root_outer_compass,
            edge_ratio: hit.edge_ratio,
            drag_threshold_x: interaction.drag_threshold_x,
            drag_threshold_y: interaction.drag_threshold_y,
            backend: BackendKind::NativeViewports,
            allow_outside_main: true,
            close_policy: ClosePolicy::Hide,
            style: EguiStyle {
                texts: DockTexts::zh_cn(),
                ..EguiStyle::default()
            },
            viewer_min_size: DEFAULT_VIEWER_MIN_SIZE,
        }
    }
}

impl DemoParameters {
    /// 由当前参数得到的交互层 [`HitConfig`]；罗盘按钮几何直接取 `EguiStyle` 字段，
    /// 与 `DockArea::show_space` 每帧同步的单点真值一致。
    pub fn hit_config(&self) -> HitConfig {
        let defaults = HitConfig::default();
        HitConfig {
            edge_ratio: self.edge_ratio,
            mode: self.overlay_mode,
            root_outer_compass: self.root_outer_compass,
            compass_button_size: self.style.dock_compass_size,
            compass_button_spacing: self.style.dock_compass_gap,
            compass_outer_margin: defaults.compass_outer_margin,
        }
    }

    /// 由当前参数得到的完整交互层配置（阈值 + 命中 / 罗盘）。
    pub fn interaction_config(&self) -> InteractionLayerConfig {
        InteractionLayerConfig {
            interaction: InteractionConfig {
                drag_threshold_x: self.drag_threshold_x,
                drag_threshold_y: self.drag_threshold_y,
            },
            hit: self.hit_config(),
        }
    }
}

/// 叶子选择键：不同树的 `NodeId` 互不相通，因此必须同时带所属 surface。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct LeafKey {
    /// `None` 表示主 surface，`Some` 表示浮窗。
    pub surface: Option<SurfaceId>,
    /// 该 surface 树中的叶子节点。
    pub leaf: NodeId,
}

/// 参数窗口 `LeafPolicy` 分组里动态列出的一条叶子条目。
#[derive(Clone, Debug, PartialEq)]
pub struct LeafEntry {
    /// 选择 / 更新该叶子策略使用的键。
    pub key: LeafKey,
    /// 所属 surface 的非展示 API token（固定 `Main` 或 `Floating S{n}`，不随语言变化；界面展示请用 `label`）。
    pub surface: String,
    /// 叶子内包含的 tab 标题（按树内顺序）。
    pub titles: Vec<String>,
    /// 当前叶子策略。
    pub policy: LeafPolicy,
    /// 展示用单行文案（含 surface、leaf 索引与 tab 名称）。
    pub label: String,
}

/// 把 [`LeafPolicy`] 转成英文受限提示（兼容既有调用方）。
pub fn policy_hints(policy: LeafPolicy) -> Vec<&'static str> {
    policy_hints_for(Locale::EnUs, policy)
}

/// 按当前语言把 [`LeafPolicy`] 转成界面上的清晰受限提示；默认全放行也有明确说明。
pub fn policy_hints_for(locale: Locale, policy: LeafPolicy) -> Vec<&'static str> {
    let mut hints = Vec::new();
    match policy.accept_drop {
        LeafDropPolicy::AllowAll => {}
        LeafDropPolicy::SplitOnly => {
            hints.push(tr(
                locale,
                "接收拖放：仅允许拆分（禁止并入此叶子）",
                "Incoming drops: split only (append into this leaf is blocked)",
            ));
        }
        LeafDropPolicy::DenyAll => {
            hints.push(tr(
                locale,
                "接收拖放：完全禁止（既不并入，也不在此叶旁拆分）",
                "Incoming drops: fully blocked (no append, no split beside this leaf)",
            ));
        }
    }
    match policy.tab_drag {
        LeafDragPolicy::Free => {}
        LeafDragPolicy::NoFloat => {
            hints.push(tr(
                locale,
                "标签 / 整叶：允许移动与拆分，禁止拖出为浮窗",
                "Tabs / leaf: relocation allowed, floating (tear-out) blocked",
            ));
        }
        LeafDragPolicy::StayInLeaf => {
            hints.push(tr(
                locale,
                "标签 / 整叶：必须留在本叶内（禁止移动、拆分或浮出）",
                "Tabs / leaf: must stay inside this leaf (no move, split, or float)",
            ));
        }
        LeafDragPolicy::Locked => {
            hints.push(tr(
                locale,
                "叶子已锁定：标签与整叶手柄均不可拖动",
                "Leaf locked: tabs and leaf handle cannot be dragged",
            ));
        }
    }
    if hints.is_empty() {
        hints.push(tr(
            locale,
            "无限制：完整支持拖放",
            "No restrictions: full drag & drop",
        ));
    }
    hints
}

/// 当前局部 content rect 的工作区（英文格式，兼容既有调用方）。
pub fn format_work_area(area: WorkArea) -> String {
    format_work_area_for(Locale::EnUs, area)
}

/// 按当前语言格式化工作区范围。
pub fn format_work_area_for(locale: Locale, area: WorkArea) -> String {
    let unbounded = if area.is_unbounded() {
        tr(locale, " [无界]", " [unbounded]")
    } else {
        ""
    };
    match locale {
        Locale::ZhCn => format!(
            "最小 ({:.1}, {:.1}) 最大 ({:.1}, {:.1}) 尺寸 ({:.1} x {:.1}){}",
            area.min.x,
            area.min.y,
            area.max.x,
            area.max.y,
            area.width(),
            area.height(),
            unbounded
        ),
        Locale::EnUs => format!(
            "min ({:.1}, {:.1}) max ({:.1}, {:.1}) size ({:.1} x {:.1}){}",
            area.min.x,
            area.min.y,
            area.max.x,
            area.max.y,
            area.width(),
            area.height(),
            unbounded
        ),
    }
}

/// egui 多窗口后端使用真实屏幕全局工作区；单窗口内嵌后端使用局部内容区。
fn host_work_area_for(
    backend: BackendKind,
    ctx: &egui::Context,
    local_work_area: WorkArea,
) -> WorkArea {
    match backend {
        BackendKind::NativeViewports => {
            global_work_area_from_ctx(ctx).unwrap_or_else(WorkArea::unbounded)
        }
        BackendKind::InViewportWindow => local_work_area,
    }
}

/// 从 egui viewport 信息推导屏幕全局工作区；无头 / 嵌入环境没有 monitor 信息时返回 `None`。
pub fn global_work_area_from_ctx(ctx: &egui::Context) -> Option<WorkArea> {
    ctx.input(|input| {
        let viewport = input.viewport();
        if let Some(outer) = viewport.outer_rect {
            let size = viewport
                .monitor_size
                .unwrap_or_else(|| egui::vec2(outer.width(), outer.height()));
            Some(WorkArea::from_origin_size(
                Vec2::new(outer.min.x, outer.min.y),
                Vec2::new(size.x.max(0.0), size.y.max(0.0)),
            ))
        } else {
            viewport.monitor_size.map(|size| {
                WorkArea::from_origin_size(Vec2::ZERO, Vec2::new(size.x.max(0.0), size.y.max(0.0)))
            })
        }
    })
}

impl Default for DemoApp {
    fn default() -> Self {
        Self::new()
    }
}

/// Demo 应用状态：`DockSpace`、交互状态机、平台宿主与集中式参数。
pub struct DemoApp {
    space: DockSpace,
    interaction: Interaction,
    keys: HashMap<TabId, String>,
    saved_snapshot: Option<String>,
    status: String,
    host: DemoHost,
    params: DemoParameters,
    show_parameters: bool,
    selected_leaf: Option<LeafKey>,
    last_work_area: WorkArea,
    note: String,
    font_status: Option<CjkFontStatus>,
}

impl DemoApp {
    /// 构造带初始四 tab / 三叶布局的 Demo；默认简体中文、egui 多窗口 + 允许浮窗定位到主窗口外。
    pub fn new() -> Self {
        let mut keys = HashMap::new();
        let mut tabs = Vec::new();
        for (key, _title) in INITIAL_TABS {
            let tab = TabId::mint();
            keys.insert(tab, key.to_owned());
            tabs.push(tab);
        }

        let mut tree =
            Tree::new_with_leaf(vec![tabs[0], tabs[1]]).expect("initial leaf is non-empty");
        let root = tree.root().expect("initial tree has a root");
        let right = tree
            .split_leaf(root, Axis::Horizontal, vec![tabs[2]], false)
            .expect("initial horizontal split");
        tree.split_leaf(right, Axis::Vertical, vec![tabs[3]], false)
            .expect("initial vertical split");

        let params = DemoParameters::default();
        let mut host = DemoHost::new(params.backend, WorkArea::default());
        PlatformHost::set_allow_outside_main(&mut host, params.allow_outside_main);
        let interaction = Interaction::new(params.interaction_config());
        Self {
            space: DockSpace::new(tree),
            interaction,
            keys,
            saved_snapshot: None,
            status: tr(params.locale, "就绪", "Ready").to_owned(),
            host,
            params,
            show_parameters: false,
            selected_leaf: None,
            last_work_area: WorkArea::default(),
            note: String::new(),
            font_status: None,
        }
    }

    /// 当前界面语言。
    pub fn locale(&self) -> Locale {
        self.params.locale
    }

    /// 实时切换界面语言：同步 `style.texts` 并本地化全部 UI 文案（含状态栏消息）。
    pub fn set_locale(&mut self, locale: Locale) {
        self.params.locale = locale;
        self.params.style.texts = DockTexts::for_locale(locale);
        self.apply_parameters();
        self.status = match locale {
            Locale::ZhCn => "界面语言已切换为：简体中文".to_owned(),
            Locale::EnUs => "Language switched to: English".to_owned(),
        };
    }

    /// 探测并挂载系统自带 CJK 字体作为 egui fallback，并记录结果供状态栏 / 参数窗展示。
    pub fn install_cjk_fonts(&mut self, ctx: &egui::Context) -> CjkFontStatus {
        let status = install_system_cjk_fallback(ctx);
        self.font_status = Some(status.clone());
        status
    }

    /// 最近一次 CJK 字体探测结果；尚未探测时为 `None`。
    pub fn font_status(&self) -> Option<&CjkFontStatus> {
        self.font_status.as_ref()
    }

    /// 当前全部可调参数（只读）。
    pub fn parameters(&self) -> &DemoParameters {
        &self.params
    }

    /// 当前全部可调参数（可变）；修改后调用 [`DemoApp::apply_parameters`] 或下一帧自动生效。
    pub fn parameters_mut(&mut self) -> &mut DemoParameters {
        &mut self.params
    }

    /// 当前生效样式（直接来自参数）。
    pub fn style(&self) -> &EguiStyle {
        &self.params.style
    }

    /// 当前交互状态机（只读）。
    pub fn interaction(&self) -> &Interaction {
        &self.interaction
    }

    /// 当前 `DockSpace`（只读）。
    pub fn space(&self) -> &DockSpace {
        &self.space
    }

    /// 当前 `DockSpace`（可变；供测试 / 宿主构造浮窗等场景）。
    pub fn space_mut(&mut self) -> &mut DockSpace {
        &mut self.space
    }

    /// 当前状态栏文案。
    pub fn status(&self) -> &str {
        &self.status
    }

    /// 参数窗口是否打开。
    pub fn parameters_open(&self) -> bool {
        self.show_parameters
    }

    /// 设置参数窗口开关（顶栏按钮与无头测试共用）。
    pub fn set_parameters_open(&mut self, open: bool) {
        self.show_parameters = open;
    }

    /// 当前后端宿主是否允许浮窗定位到主窗口外（`DemoHost` 实际值）。
    pub fn host_allow_outside_main(&self) -> bool {
        PlatformHost::allow_outside_main(&self.host)
    }

    /// 把参数同步到交互状态机、宿主开关与最小窗口尺寸；同时保持 `style.texts` 与语言一致。
    pub fn apply_parameters(&mut self) {
        self.params.style.texts = DockTexts::for_locale(self.params.locale);
        self.interaction
            .set_config(self.params.interaction_config());
        PlatformHost::set_allow_outside_main(&mut self.host, self.params.allow_outside_main);
        PlatformHost::set_min_window_size(&mut self.host, self.params.style.window_min_size);
    }

    /// 切换后端并重建宿主（保留当前 allow-outside / 参数）。
    pub fn set_backend(&mut self, backend: BackendKind, work_area: WorkArea) {
        self.params.backend = backend;
        self.rebind_host(work_area);
        self.status = format!(
            "{}: {}",
            tr(self.params.locale, "后端", "Backend"),
            backend.label_for(self.params.locale)
        );
    }

    /// 修改关闭策略并立即应用到所有现有浮窗。
    pub fn set_close_policy(&mut self, policy: ClosePolicy) {
        self.params.close_policy = policy;
        self.apply_policy_to_all();
    }

    /// 一键恢复全部参数默认值，并同步恢复 egui 多窗口 + `Allow Outside Main Window = true`。
    pub fn reset_defaults(&mut self, work_area: WorkArea) {
        self.params = DemoParameters::default();
        self.selected_leaf = None;
        self.rebind_host(work_area);
        self.apply_parameters();

        let keys: Vec<LeafKey> = self
            .leaf_entries()
            .into_iter()
            .map(|entry| entry.key)
            .collect();
        let mut policy_error = None;
        for key in keys {
            if let Err(error) =
                self.space
                    .set_leaf_policy(key.surface, key.leaf, LeafPolicy::default())
            {
                policy_error = Some(error);
                break;
            }
        }
        self.apply_policy_to_all();
        let locale = self.params.locale;
        self.status = match policy_error {
            Some(error) => format!(
                "{}: {error}",
                tr(locale, "恢复默认失败，无法重置 LeafPolicy", "Reset Defaults failed to reset LeafPolicy")
            ),
            None => tr(
                locale,
                "已恢复默认：罗盘、egui 多窗口、允许浮窗位于主窗口外 = true、简体中文",
                "Defaults restored: Compass, egui Multi-Window, Allow Outside Main Window = true, Simplified Chinese",
            )
            .to_owned(),
        };
    }

    /// 动态列出当前主树与全部浮窗的每个叶子（含所属 surface、tab 名称与当前策略）。
    pub fn leaf_entries(&self) -> Vec<LeafEntry> {
        let mut entries = Vec::new();
        self.push_leaf_entries(None, self.space.main(), &mut entries);
        for surface in self.space.floating_ids_by_z_order() {
            if let Some(floating) = self.space.floating(surface) {
                self.push_leaf_entries(Some(surface), floating.tree(), &mut entries);
            }
        }
        entries
    }

    fn push_leaf_entries(&self, surface: Option<SurfaceId>, tree: &Tree, out: &mut Vec<LeafEntry>) {
        let surface_name = match surface {
            None => "Main".to_owned(),
            Some(id) => format!("Floating {}", Self::surface_label(id)),
        };
        for (leaf, node) in tree.iter_leaves() {
            let Node::Leaf { tabs, .. } = node else {
                continue;
            };
            let titles: Vec<String> = tabs.iter().map(|tab| self.title_of(*tab)).collect();
            let policy = self.space.leaf_policy(surface, leaf).unwrap_or_default();
            let locale = self.params.locale;
            let label = match locale {
                Locale::ZhCn => {
                    let localized_surface = match surface {
                        None => "主界面".to_owned(),
                        Some(id) => format!("浮窗 {}", Self::surface_label(id)),
                    };
                    format!(
                        "{} / 叶子 {}: {}",
                        localized_surface,
                        leaf.index(),
                        titles.join(", ")
                    )
                }
                Locale::EnUs => format!(
                    "{} / Leaf {}: {}",
                    surface_name,
                    leaf.index(),
                    titles.join(", ")
                ),
            };
            out.push(LeafEntry {
                key: LeafKey { surface, leaf },
                surface: surface_name.clone(),
                titles,
                policy,
                label,
            });
        }
    }

    /// 实时修改某个叶子的 [`LeafPolicy`]；失败不改状态并在状态栏报告。
    pub fn set_leaf_policy_for(
        &mut self,
        key: LeafKey,
        policy: LeafPolicy,
    ) -> Result<(), SurfaceError> {
        match self.space.set_leaf_policy(key.surface, key.leaf, policy) {
            Ok(()) => {
                let locale = self.params.locale;
                self.status = format!(
                    "{}: {}={}, {}={}",
                    tr(locale, "叶子策略已更新", "LeafPolicy updated"),
                    tr(locale, "接收", "accept_drop"),
                    leaf_drop_policy_label(locale, policy.accept_drop),
                    tr(locale, "拖拽", "tab_drag"),
                    leaf_drag_policy_label(locale, policy.tab_drag),
                );
                Ok(())
            }
            Err(error) => {
                self.status = format!(
                    "{}: {error}",
                    tr(
                        self.params.locale,
                        "设置叶子策略失败",
                        "SetLeafPolicy failed"
                    )
                );
                Err(error)
            }
        }
    }

    fn title_of(&self, tab: TabId) -> String {
        self.keys.get(&tab).map_or_else(
            || match self.params.locale {
                Locale::ZhCn => format!("标签 {}", tab.index()),
                Locale::EnUs => format!("tab {}", tab.index()),
            },
            |key| tab_title(self.params.locale, key),
        )
    }

    fn key_of(&self, tab: TabId) -> String {
        self.keys
            .get(&tab)
            .cloned()
            .unwrap_or_else(|| format!("tab-{}", tab.index()))
    }

    fn surface_label(surface: SurfaceId) -> String {
        format!("S{}", surface.index())
    }

    fn focus_label(&self) -> String {
        match self.space.focused() {
            Some(surface) => Self::surface_label(surface),
            None => tr(self.params.locale, "主界面", "main").to_owned(),
        }
    }

    fn z_order_label(&self) -> String {
        let ids = self.space.floating_ids_by_z_order();
        if ids.is_empty() {
            return "[]".to_owned();
        }
        let hidden = tr(self.params.locale, ",隐藏", ",hidden");
        let parts: Vec<String> = ids
            .into_iter()
            .filter_map(|surface| {
                let window = self.space.floating(surface)?.window();
                Some(format!(
                    "{}(z={}{})",
                    Self::surface_label(surface),
                    window.z_order,
                    if window.visible { "" } else { hidden }
                ))
            })
            .collect();
        format!("[{}]", parts.join(", "))
    }

    fn total_tabs(&self) -> usize {
        let mut total = self.space.main().tab_count();
        for id in self.space.floating_ids_by_z_order() {
            if let Some(surface) = self.space.floating(id) {
                total += surface.tree().tab_count();
            }
        }
        total
    }

    /// 把 egui 矩形转换成逻辑点 `WorkArea`（局部坐标系）。
    pub fn work_area_from_rect(rect: egui::Rect) -> WorkArea {
        WorkArea::from_origin_size(
            Vec2::new(rect.min.x, rect.min.y),
            Vec2::new(rect.width(), rect.height()),
        )
    }

    fn work_area_from_ui(ui: &egui::Ui) -> WorkArea {
        Self::work_area_from_rect(ui.ctx().content_rect())
    }

    fn rebind_host(&mut self, work_area: WorkArea) {
        self.host = DemoHost::new(self.params.backend, work_area);
        PlatformHost::set_allow_outside_main(&mut self.host, self.params.allow_outside_main);
        PlatformHost::set_min_window_size(&mut self.host, self.params.style.window_min_size);
    }

    fn apply_policy_to_all(&mut self) {
        let surfaces = self.space.floating_ids_by_z_order();
        for surface in surfaces {
            if let Err(error) = apply_space_command(
                &mut self.space,
                SpaceCommand::SetClosePolicy {
                    surface,
                    policy: self.params.close_policy,
                },
            ) {
                self.status = format!(
                    "{} {} {}: {error}",
                    tr(self.params.locale, "设置", "SetClosePolicy"),
                    Self::surface_label(surface),
                    tr(self.params.locale, "关闭策略失败", "failed"),
                );
                return;
            }
        }
        self.status = format!(
            "{} {}",
            tr(self.params.locale, "关闭策略已设为", "ClosePolicy set to"),
            close_policy_label(self.params.locale, self.params.close_policy)
        );
    }

    fn reopen_hidden(&mut self) {
        let hidden: Vec<SurfaceId> = self
            .space
            .floating_ids_by_z_order()
            .into_iter()
            .filter(|surface| {
                self.space
                    .floating(*surface)
                    .is_some_and(|floating| !floating.window().visible)
            })
            .collect();
        if hidden.is_empty() {
            self.status = tr(
                self.params.locale,
                "没有隐藏的浮窗",
                "No hidden floating windows",
            )
            .to_owned();
            return;
        }
        let mut reopened = 0usize;
        for surface in hidden {
            match apply_space_command(&mut self.space, SpaceCommand::ReopenFloating { surface }) {
                Ok(_) => reopened += 1,
                Err(error) => {
                    self.status = format!(
                        "{} {} {}: {error}",
                        tr(self.params.locale, "重新打开", "Reopen"),
                        Self::surface_label(surface),
                        tr(self.params.locale, "失败", "failed"),
                    );
                    return;
                }
            }
        }
        self.status = match self.params.locale {
            Locale::ZhCn => format!("已重新打开 {reopened} 个隐藏浮窗"),
            Locale::EnUs => format!("Reopened {reopened} hidden floating window(s)"),
        };
    }

    /// 保存当前多 Surface JSON 快照（使用语言无关的稳定 `TabKey`）。
    pub fn save_snapshot(&mut self) {
        let snapshot = to_dock_snapshot(&self.space, |tab| self.key_of(tab));
        match serde_json::to_string_pretty(&snapshot) {
            Ok(json) => {
                let locale = self.params.locale;
                self.saved_snapshot = Some(json);
                self.status = match locale {
                    Locale::ZhCn => format!(
                        "快照已保存（{} 个 surface，{} 个标签）",
                        snapshot.surfaces.len(),
                        self.total_tabs()
                    ),
                    Locale::EnUs => format!(
                        "Snapshot saved ({} surfaces, {} tabs)",
                        snapshot.surfaces.len(),
                        self.total_tabs()
                    ),
                };
            }
            Err(error) => {
                self.status = format!(
                    "{}: {error}",
                    tr(self.params.locale, "保存快照失败", "Save snapshot failed")
                );
            }
        }
    }

    /// 最近一次保存的快照 JSON（尚未保存时为 `None`）。
    pub fn saved_snapshot(&self) -> Option<&str> {
        self.saved_snapshot.as_deref()
    }

    /// 从最近保存的快照恢复多 Surface 布局（与当前语言无关，不丢 tab）。
    pub fn restore_snapshot(&mut self, work_area: WorkArea) {
        let locale = self.params.locale;
        let Some(json) = self.saved_snapshot.clone() else {
            self.status =
                tr(locale, "尚未保存可恢复的快照", "No snapshot to restore yet").to_owned();
            return;
        };
        let snapshot: Snapshot = match serde_json::from_str(&json) {
            Ok(snapshot) => snapshot,
            Err(error) => {
                self.status = format!(
                    "{}: {error}",
                    tr(locale, "解析快照失败", "Parse snapshot failed")
                );
                return;
            }
        };

        // `from_dock_snapshot` 的 resolve 闭包是 `Fn`：先登记快照里出现过的所有 key，
        // 再交给只读闭包解析，避免闭包里修改 `keys`。
        let mut wanted_keys = Vec::new();
        for surface in &snapshot.surfaces {
            if let Some(root) = &surface.root {
                collect_keys(root, &mut wanted_keys);
            }
        }
        for key in wanted_keys {
            if self.keys.values().any(|existing| existing == &key) {
                continue;
            }
            let tab = TabId::mint();
            self.keys.insert(tab, key);
        }

        let outcome = from_dock_snapshot(&snapshot, |key| {
            self.keys
                .iter()
                .find_map(|(tab, existing)| (existing == key).then_some(*tab))
        });
        if let Some(space) = outcome.space {
            self.space = space;
            self.interaction = Interaction::new(self.params.interaction_config());
            self.selected_leaf = None;
            self.rebind_host(work_area);
            self.apply_policy_to_all();
            self.status = match locale {
                Locale::ZhCn => {
                    if outcome.warnings.is_empty() {
                        format!(
                            "快照已恢复（{} 个 surface，{} 个标签）",
                            self.space.floating_count() + 1,
                            self.total_tabs()
                        )
                    } else {
                        format!(
                            "快照已恢复（{} 个 surface，{} 个标签，{} 条警告）",
                            self.space.floating_count() + 1,
                            self.total_tabs(),
                            outcome.warnings.len()
                        )
                    }
                }
                Locale::EnUs => {
                    if outcome.warnings.is_empty() {
                        format!(
                            "Snapshot restored ({} surfaces, {} tabs)",
                            self.space.floating_count() + 1,
                            self.total_tabs()
                        )
                    } else {
                        format!(
                            "Snapshot restored ({} surfaces, {} tabs, {} warnings)",
                            self.space.floating_count() + 1,
                            self.total_tabs(),
                            outcome.warnings.len()
                        )
                    }
                }
            };
        } else {
            let detail = outcome
                .errors
                .first()
                .map(ToString::to_string)
                .unwrap_or_else(|| tr(locale, "未知错误", "unknown error").to_owned());
            self.status = format!(
                "{}: {detail}",
                tr(locale, "恢复快照失败", "Restore snapshot failed")
            );
        }
    }

    /// 重置为初始四面板布局（不改变当前语言与参数）。
    pub fn reset_layout(&mut self, work_area: WorkArea) {
        let locale = self.params.locale;
        let tab_for = |keys: &HashMap<TabId, String>, wanted: &str| -> Option<TabId> {
            keys.iter()
                .find_map(|(tab, existing)| (existing == wanted).then_some(*tab))
        };
        let (Some(explorer), Some(outline), Some(editor), Some(console)) = (
            tab_for(&self.keys, "explorer"),
            tab_for(&self.keys, "outline"),
            tab_for(&self.keys, "editor"),
            tab_for(&self.keys, "console"),
        ) else {
            self.status = tr(
                locale,
                "重置失败：缺少初始标签",
                "Reset failed: initial tabs are missing",
            )
            .to_owned();
            return;
        };
        let mut tree = match Tree::new_with_leaf(vec![explorer, outline]) {
            Ok(tree) => tree,
            Err(error) => {
                self.status = format!("{}: {error}", tr(locale, "重置失败", "Reset failed"));
                return;
            }
        };
        let Some(root) = tree.root() else {
            self.status =
                tr(locale, "重置失败：缺少根节点", "Reset failed: missing root").to_owned();
            return;
        };
        let Ok(right) = tree.split_leaf(root, Axis::Horizontal, vec![editor], false) else {
            self.status = tr(
                locale,
                "重置失败：横向拆分被拒绝",
                "Reset failed: horizontal split rejected",
            )
            .to_owned();
            return;
        };
        if let Err(error) = tree.split_leaf(right, Axis::Vertical, vec![console], false) {
            self.status = format!("{}: {error}", tr(locale, "重置失败", "Reset failed"));
            return;
        }
        self.space = DockSpace::new(tree);
        self.interaction = Interaction::new(self.params.interaction_config());
        self.selected_leaf = None;
        self.rebind_host(work_area);
        self.status = tr(
            locale,
            "已重置为初始四面板布局",
            "Reset to initial four-leaf layout",
        )
        .to_owned();
    }

    fn handle_effects(&mut self, effects: &[SpaceApplyEffect]) {
        let locale = self.params.locale;
        for effect in effects {
            match effect {
                SpaceApplyEffect::Main(ApplyEffect::Applied) => {
                    self.status = tr(locale, "命令已应用", "Command applied").to_owned();
                }
                SpaceApplyEffect::Main(ApplyEffect::Closed { tab }) => {
                    self.status = match locale {
                        Locale::ZhCn => format!("已关闭 {}", self.title_of(*tab)),
                        Locale::EnUs => format!("Closed {}", self.title_of(*tab)),
                    };
                }
                SpaceApplyEffect::Main(ApplyEffect::FloatRequested { tabs, .. }) => {
                    let names: Vec<String> = tabs.iter().map(|tab| self.title_of(*tab)).collect();
                    self.status = match locale {
                        Locale::ZhCn => format!("请求浮出：[{}]", names.join(", ")),
                        Locale::EnUs => format!("FloatRequested: [{}]", names.join(", ")),
                    };
                }
                SpaceApplyEffect::FloatingCreated { surface, tabs } => {
                    let names: Vec<String> = tabs.iter().map(|tab| self.title_of(*tab)).collect();
                    self.status = match locale {
                        Locale::ZhCn => format!(
                            "已创建浮窗 {}，包含 [{}]",
                            Self::surface_label(*surface),
                            names.join(", ")
                        ),
                        Locale::EnUs => format!(
                            "Floating {} created with [{}]",
                            Self::surface_label(*surface),
                            names.join(", ")
                        ),
                    };
                    if self.params.close_policy != ClosePolicy::Hide {
                        if let Err(error) = apply_space_command(
                            &mut self.space,
                            SpaceCommand::SetClosePolicy {
                                surface: *surface,
                                policy: self.params.close_policy,
                            },
                        ) {
                            self.status = format!(
                                "{}: {error}",
                                tr(locale, "应用关闭策略失败", "Apply policy failed")
                            );
                        }
                    }
                }
                SpaceApplyEffect::WindowDockedBack { surface, .. } => {
                    self.status = match locale {
                        Locale::ZhCn => {
                            format!("已将 {} 停靠回主界面", Self::surface_label(*surface))
                        }
                        Locale::EnUs => format!(
                            "Docked {} back into main surface",
                            Self::surface_label(*surface)
                        ),
                    };
                }
                SpaceApplyEffect::FloatingClosed {
                    surface,
                    policy,
                    destroyed,
                } => {
                    let state = if *destroyed {
                        tr(locale, "已销毁", "destroyed")
                    } else {
                        tr(locale, "已隐藏", "hidden")
                    };
                    self.status = match locale {
                        Locale::ZhCn => format!(
                            "已关闭 {}（{}，{}）",
                            Self::surface_label(*surface),
                            close_policy_label(locale, *policy),
                            state
                        ),
                        Locale::EnUs => format!(
                            "Closed {} ({}, {})",
                            Self::surface_label(*surface),
                            close_policy_label(locale, *policy),
                            state
                        ),
                    };
                }
                SpaceApplyEffect::FloatingReopened { surface } => {
                    self.status = match locale {
                        Locale::ZhCn => format!("已重新打开 {}", Self::surface_label(*surface)),
                        Locale::EnUs => format!("Reopened {}", Self::surface_label(*surface)),
                    };
                }
                SpaceApplyEffect::FocusChanged { focused } => {
                    self.status = match (locale, focused) {
                        (Locale::ZhCn, Some(surface)) => {
                            format!("焦点：{}", Self::surface_label(*surface))
                        }
                        (Locale::ZhCn, None) => "焦点：主界面".to_owned(),
                        (Locale::EnUs, Some(surface)) => {
                            format!("Focused {}", Self::surface_label(*surface))
                        }
                        (Locale::EnUs, None) => "Focused main".to_owned(),
                    };
                }
                SpaceApplyEffect::Updated => {
                    self.status = tr(locale, "窗口状态已更新", "Window state updated").to_owned();
                }
            }
        }
    }

    /// 顶栏与参数窗口共用的语言切换控件。
    fn language_selector(&mut self, ui: &mut egui::Ui) {
        let locale = self.params.locale;
        ui.horizontal(|ui| {
            ui.label(tr(locale, "界面语言:", "Language:"));
            let mut next = locale;
            for option in [Locale::ZhCn, Locale::EnUs] {
                ui.selectable_value(&mut next, option, option.display_name());
            }
            if next != locale {
                self.set_locale(next);
            }
        });
    }

    /// 状态栏 / 参数窗展示的系统 CJK 字体状态文案。
    fn font_status_label(&self, locale: Locale) -> String {
        match &self.font_status {
            Some(CjkFontStatus::Installed { path, .. }) => {
                let name = std::path::Path::new(path)
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or(path);
                match locale {
                    Locale::ZhCn => format!("中文字体: 已挂载系统字体 {name}"),
                    Locale::EnUs => format!("CJK font: mounted system font {name}"),
                }
            }
            Some(CjkFontStatus::NotFound) => tr(
                locale,
                "中文字体: 未找到系统 CJK 字体（可切换 English）",
                "CJK font: no system CJK font found (switch to English if Chinese shows as boxes)",
            )
            .to_owned(),
            None => tr(locale, "中文字体: 尚未探测", "CJK font: not probed yet").to_owned(),
        }
    }

    /// 绘制 `Parameters` 窗口（顶栏开关与无头测试共用）。
    pub fn parameters_window(&mut self, ctx: &egui::Context) {
        if !self.show_parameters {
            return;
        }
        let mut open = self.show_parameters;
        let mut reset_clicked = false;
        egui::Window::new(tr(self.params.locale, "参数", "Parameters"))
            .id(egui::Id::unique("docking-demo-parameters"))
            .open(&mut open)
            .collapsible(true)
            .resizable(true)
            .default_width(380.0)
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .max_height(560.0)
                    .show(ui, |ui| {
                        self.language_selector(ui);
                        let font_label = self.font_status_label(self.params.locale);
                        ui.label(font_label);
                        ui.separator();
                        self.parameters_sections(ui);
                    });
                ui.separator();
                let reset_label = tr(self.params.locale, "恢复默认", "Reset Defaults");
                if ui.button(reset_label).clicked() {
                    reset_clicked = true;
                }
            });
        self.show_parameters = open;
        if reset_clicked {
            self.reset_defaults(self.last_work_area);
        }
    }

    fn parameters_sections(&mut self, ui: &mut egui::Ui) {
        let locale = self.params.locale;
        egui::CollapsingHeader::new(tr(locale, "停靠与罗盘", "Docking & Compass"))
            .id_salt("docking-params-compass")
            .default_open(true)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(tr(locale, "停靠指引模式:", "Overlay Mode:"));
                    ui.selectable_value(
                        &mut self.params.overlay_mode,
                        DropOverlayMode::Compass,
                        tr(locale, "罗盘", "Compass"),
                    );
                    ui.selectable_value(
                        &mut self.params.overlay_mode,
                        DropOverlayMode::EdgeBand,
                        tr(locale, "边缘带", "EdgeBand"),
                    );
                });
                ui.checkbox(
                    &mut self.params.root_outer_compass,
                    tr(locale, "根外缘罗盘", "Root Outer Compass"),
                );
                ui.add(
                    egui::Slider::new(&mut self.params.edge_ratio, 0.01..=0.5).text(tr(
                        locale,
                        "边缘带比例",
                        "edge_ratio",
                    )),
                );
                ui.add(
                    egui::Slider::new(&mut self.params.drag_threshold_x, 0.0..=40.0).text(tr(
                        locale,
                        "横向起拖阈值",
                        "drag_threshold_x",
                    )),
                );
                ui.add(
                    egui::Slider::new(&mut self.params.drag_threshold_y, 0.0..=40.0).text(tr(
                        locale,
                        "纵向起拖阈值",
                        "drag_threshold_y",
                    )),
                );
                ui.add(
                    egui::Slider::new(&mut self.params.style.dock_compass_size, 8.0..=64.0)
                        .text(tr(locale, "罗盘按钮尺寸", "compass button size")),
                );
                ui.add(
                    egui::Slider::new(&mut self.params.style.dock_compass_gap, 0.0..=32.0)
                        .text(tr(locale, "罗盘按钮间距", "compass button spacing")),
                );
            });

        egui::CollapsingHeader::new(tr(locale, "浮窗与后端", "Floating & Backend"))
            .id_salt("docking-params-floating")
            .default_open(true)
            .show(ui, |ui| {
                let previous_backend = self.params.backend;
                ui.horizontal(|ui| {
                    ui.label(tr(locale, "后端:", "Backend:"));
                    for kind in [BackendKind::NativeViewports, BackendKind::InViewportWindow] {
                        ui.selectable_value(
                            &mut self.params.backend,
                            kind,
                            kind.label_for(locale),
                        );
                    }
                });
                if self.params.backend != previous_backend {
                    let backend = self.params.backend;
                    self.set_backend(backend, self.last_work_area);
                }
                match self.params.backend {
                    BackendKind::NativeViewports => {
                        if self.host.uses_native_viewports() {
                            ui.label(tr(
                                locale,
                                "已启用 egui 内置 multi-viewport：浮窗由 eframe 渲染为独立系统窗口。",
                                "egui built-in multi-viewport active: floating panels are rendered as separate OS windows by eframe.",
                            ));
                        } else {
                            ui.label(tr(
                                locale,
                                "已请求 egui 内置 multi-viewport；嵌入 / 无头环境不支持独立窗口，已回退为在当前窗口内用 egui::Window 绘制。",
                                "egui built-in multi-viewport requested; embedded/headless contexts fall back to drawing inside the current window via egui::Window.",
                            ));
                        }
                    }
                    BackendKind::InViewportWindow => {
                        ui.label(tr(
                            locale,
                            "egui 单窗口模式：浮窗用 egui::Window 在当前窗口内绘制（始终夹取在 WorkArea 内）。",
                            "egui single-window mode: floating panels are drawn inside the current window via egui::Window (always clamped to WorkArea).",
                        ));
                    }
                }
                let previous_allow = self.params.allow_outside_main;
                ui.add_enabled(
                    self.params.backend == BackendKind::NativeViewports,
                    egui::Checkbox::new(
                        &mut self.params.allow_outside_main,
                        tr(locale, "允许浮窗位于主窗口外", "Allow Outside Main Window"),
                    ),
                );
                if self.params.allow_outside_main != previous_allow {
                    self.apply_parameters();
                    self.status = format!(
                        "{}{} = {}",
                        tr(locale, "允许浮窗位于主窗口外", "Allow Outside Main Window"),
                        if locale == Locale::ZhCn { "：" } else { " = " },
                        self.params.allow_outside_main
                    );
                }
                if self.params.backend == BackendKind::InViewportWindow {
                    ui.label(tr(
                        locale,
                        "单窗口后端会忽略“允许浮窗位于主窗口外”，始终夹取在 WorkArea 内。",
                        "Single-window backend ignores Allow Outside Main Window and always clamps inside WorkArea.",
                    ));
                }

                let local = Self::work_area_from_rect(ui.ctx().content_rect());
                ui.label(format!(
                    "{}: {}",
                    tr(locale, "局部 WorkArea", "Local WorkArea"),
                    format_work_area_for(locale, local)
                ));
                match global_work_area_from_ctx(ui.ctx()) {
                    Some(area) => {
                        ui.label(format!(
                            "{}: {}",
                            tr(locale, "全局 WorkArea", "Global WorkArea"),
                            format_work_area_for(locale, area)
                        ));
                    }
                    None => {
                        ui.label(tr(
                            locale,
                            "全局 WorkArea: 不可用（无头 / 嵌入环境；回退为无界桌面工作区）",
                            "Global WorkArea: unavailable (headless/embedded; unbounded desktop fallback)",
                        ));
                    }
                }
                ui.label(format!(
                    "{}: {} | allow_outside_main = {}",
                    tr(locale, "宿主夹取 WorkArea", "Host clamp WorkArea"),
                    format_work_area_for(locale, PlatformHost::work_area(&self.host)),
                    PlatformHost::allow_outside_main(&self.host)
                ));

                let previous_policy = self.params.close_policy;
                ui.horizontal(|ui| {
                    ui.label(tr(locale, "关闭策略:", "ClosePolicy:"));
                    for policy in [ClosePolicy::Hide, ClosePolicy::Detach, ClosePolicy::Delete] {
                        ui.selectable_value(
                            &mut self.params.close_policy,
                            policy,
                            close_policy_label(locale, policy),
                        );
                    }
                });
                if self.params.close_policy != previous_policy {
                    self.apply_policy_to_all();
                }
                ui.add(
                    egui::Slider::new(&mut self.params.style.window_title_height, 12.0..=64.0)
                        .text(tr(locale, "浮窗标题栏高度", "window_title_height")),
                );
                vec2_row(
                    ui,
                    tr(locale, "浮窗最小尺寸", "window_min_size"),
                    &mut self.params.style.window_min_size,
                    40.0,
                    800.0,
                );
                ui.add(
                    egui::Slider::new(&mut self.params.style.window_corner_radius, 0.0..=24.0)
                        .text(tr(locale, "浮窗圆角", "window_corner_radius")),
                );
            });

        egui::CollapsingHeader::new(tr(locale, "叶子策略", "LeafPolicy"))
            .id_salt("docking-params-leaf-policy")
            .default_open(true)
            .show(ui, |ui| {
                let leaves = self.leaf_entries();
                if let Some(selected) = self.selected_leaf {
                    if !leaves.iter().any(|entry| entry.key == selected) {
                        self.selected_leaf = None;
                    }
                }
                ui.label(format!(
                    "{} ({}):",
                    tr(locale, "叶子", "Leaves"),
                    leaves.len()
                ));
                for entry in &leaves {
                    let selected = self.selected_leaf == Some(entry.key);
                    let suffix = if entry.policy == LeafPolicy::default() {
                        String::new()
                    } else {
                        format!(
                            "  [{}={}, {}={}]",
                            tr(locale, "接收", "accept"),
                            leaf_drop_policy_label(locale, entry.policy.accept_drop),
                            tr(locale, "拖拽", "drag"),
                            leaf_drag_policy_label(locale, entry.policy.tab_drag)
                        )
                    };
                    let label = format!("{}{}", entry.label, suffix);
                    if ui.selectable_label(selected, label).clicked() {
                        self.selected_leaf = Some(entry.key);
                    }
                }
                if let Some(key) = self.selected_leaf {
                    let current = self
                        .space
                        .leaf_policy(key.surface, key.leaf)
                        .unwrap_or_default();
                    let mut next = current;
                    ui.horizontal(|ui| {
                        ui.label(format!("{}:", tr(locale, "接收拖放", "accept_drop")));
                        egui::ComboBox::from_id_salt("leaf-accept-drop")
                            .selected_text(leaf_drop_policy_label(locale, next.accept_drop))
                            .show_ui(ui, |ui| {
                                for policy in [
                                    LeafDropPolicy::AllowAll,
                                    LeafDropPolicy::SplitOnly,
                                    LeafDropPolicy::DenyAll,
                                ] {
                                    ui.selectable_value(
                                        &mut next.accept_drop,
                                        policy,
                                        leaf_drop_policy_label(locale, policy),
                                    );
                                }
                            });
                    });
                    ui.horizontal(|ui| {
                        ui.label(format!("{}:", tr(locale, "标签拖拽", "tab_drag")));
                        egui::ComboBox::from_id_salt("leaf-tab-drag")
                            .selected_text(leaf_drag_policy_label(locale, next.tab_drag))
                            .show_ui(ui, |ui| {
                                for policy in [
                                    LeafDragPolicy::Free,
                                    LeafDragPolicy::NoFloat,
                                    LeafDragPolicy::StayInLeaf,
                                    LeafDragPolicy::Locked,
                                ] {
                                    ui.selectable_value(
                                        &mut next.tab_drag,
                                        policy,
                                        leaf_drag_policy_label(locale, policy),
                                    );
                                }
                            });
                    });
                    if next != current {
                        let _ = self.set_leaf_policy_for(key, next);
                    }
                    let hint_color = if next == LeafPolicy::default() {
                        egui::Color32::from_rgb(120, 220, 140)
                    } else {
                        egui::Color32::from_rgb(255, 190, 90)
                    };
                    for hint in policy_hints_for(locale, next) {
                        ui.colored_label(hint_color, hint);
                    }
                } else {
                    ui.label(tr(
                        locale,
                        "选择一个叶子以编辑其 LeafPolicy。",
                        "Select a leaf to edit its LeafPolicy.",
                    ));
                }
            });

        egui::CollapsingHeader::new(tr(locale, "布局与样式", "Layout & Style"))
            .id_salt("docking-params-layout")
            .default_open(true)
            .show(ui, |ui| {
                {
                    let style = &mut self.params.style;
                    slider_row(
                        ui,
                        tr(locale, "分隔条厚度", "separator"),
                        &mut style.separator,
                        0.0..=20.0,
                    );
                    slider_row(
                        ui,
                        tr(locale, "分隔条抓取扩展", "separator_grab_margin"),
                        &mut style.separator_grab_margin,
                        0.0..=20.0,
                    );
                    vec2_row(
                        ui,
                        tr(locale, "叶子最小尺寸", "min_leaf"),
                        &mut style.min_leaf,
                        0.0,
                        600.0,
                    );
                    slider_row(
                        ui,
                        tr(locale, "标签条高度", "tab_bar_height"),
                        &mut style.tab_bar_height,
                        12.0..=64.0,
                    );
                    slider_row(
                        ui,
                        tr(locale, "标签内边距", "tab_padding"),
                        &mut style.tab_padding,
                        0.0..=32.0,
                    );
                    slider_row(
                        ui,
                        tr(locale, "标签最小宽度", "tab_min_width"),
                        &mut style.tab_min_width,
                        0.0..=240.0,
                    );
                    slider_row(
                        ui,
                        tr(locale, "标签最大宽度", "tab_max_width"),
                        &mut style.tab_max_width,
                        0.0..=600.0,
                    );
                    slider_row(
                        ui,
                        tr(locale, "整叶手柄最小宽度", "leaf_drag_handle_min_width"),
                        &mut style.leaf_drag_handle_min_width,
                        0.0..=80.0,
                    );
                    slider_row(
                        ui,
                        tr(locale, "关闭按钮尺寸", "close_button_size"),
                        &mut style.close_button_size,
                        4.0..=32.0,
                    );
                    slider_row(
                        ui,
                        tr(locale, "关闭按钮间距", "close_button_gap"),
                        &mut style.close_button_gap,
                        0.0..=24.0,
                    );
                    slider_row(
                        ui,
                        tr(locale, "关闭按钮线宽", "close_button_stroke"),
                        &mut style.close_button_stroke,
                        0.0..=8.0,
                    );
                    slider_row(
                        ui,
                        tr(locale, "标题字号", "font_size"),
                        &mut style.font_size,
                        6.0..=32.0,
                    );
                    slider_row(
                        ui,
                        tr(locale, "标签圆角", "tab_corner_radius"),
                        &mut style.tab_corner_radius,
                        0.0..=24.0,
                    );
                    slider_row(
                        ui,
                        tr(locale, "落点预览线宽", "preview_stroke"),
                        &mut style.preview_stroke,
                        0.0..=12.0,
                    );
                    vec2_row(
                        ui,
                        tr(locale, "拖拽幽灵尺寸", "ghost_size"),
                        &mut style.ghost_size,
                        20.0,
                        800.0,
                    );
                    vec2_row(
                        ui,
                        tr(locale, "浮窗最小尺寸", "window_min_size"),
                        &mut style.window_min_size,
                        40.0,
                        800.0,
                    );
                }
                vec2_row(
                    ui,
                    tr(locale, "DemoViewer 最小尺寸", "DemoViewer min_size"),
                    &mut self.params.viewer_min_size,
                    20.0,
                    600.0,
                );

                egui::CollapsingHeader::new(tr(locale, "核心配色", "Core Colors"))
                    .id_salt("docking-params-colors")
                    .default_open(true)
                    .show(ui, |ui| {
                        let style = &mut self.params.style;
                        color_row(
                            ui,
                            tr(locale, "内容区背景", "content_fill"),
                            &mut style.content_fill,
                        );
                        color_row(
                            ui,
                            tr(locale, "标签条背景", "tab_bar_fill"),
                            &mut style.tab_bar_fill,
                        );
                        color_row(
                            ui,
                            tr(locale, "非激活标签背景", "tab_fill"),
                            &mut style.tab_fill,
                        );
                        color_row(
                            ui,
                            tr(locale, "激活标签背景", "tab_active_fill"),
                            &mut style.tab_active_fill,
                        );
                        color_row(
                            ui,
                            tr(locale, "悬停标签背景", "tab_hover_fill"),
                            &mut style.tab_hover_fill,
                        );
                        color_row(
                            ui,
                            tr(locale, "非激活标签文字", "tab_text"),
                            &mut style.tab_text,
                        );
                        color_row(
                            ui,
                            tr(locale, "激活标签文字", "tab_active_text"),
                            &mut style.tab_active_text,
                        );
                        color_row(
                            ui,
                            tr(locale, "关闭按钮颜色", "close_button"),
                            &mut style.close_button,
                        );
                        color_row(
                            ui,
                            tr(locale, "关闭按钮悬停背景", "close_hover_fill"),
                            &mut style.close_hover_fill,
                        );
                        color_row(
                            ui,
                            tr(locale, "分隔条颜色", "separator_fill"),
                            &mut style.separator_fill,
                        );
                        color_row(
                            ui,
                            tr(locale, "分隔条悬停颜色", "separator_hover_fill"),
                            &mut style.separator_hover_fill,
                        );
                        color_row(
                            ui,
                            tr(locale, "落点预览填充", "drop_preview_fill"),
                            &mut style.drop_preview_fill,
                        );
                        color_row(
                            ui,
                            tr(locale, "落点预览描边", "drop_preview_outline"),
                            &mut style.drop_preview_outline,
                        );
                        color_row(
                            ui,
                            tr(locale, "罗盘按钮背景", "dock_compass_fill"),
                            &mut style.dock_compass_fill,
                        );
                        color_row(
                            ui,
                            tr(locale, "罗盘悬停背景", "dock_compass_hover_fill"),
                            &mut style.dock_compass_hover_fill,
                        );
                        color_row(
                            ui,
                            tr(locale, "罗盘描边", "dock_compass_outline"),
                            &mut style.dock_compass_outline,
                        );
                        color_row(
                            ui,
                            tr(locale, "罗盘图标颜色", "dock_compass_icon"),
                            &mut style.dock_compass_icon,
                        );
                        color_row(
                            ui,
                            tr(locale, "幽灵填充", "ghost_fill"),
                            &mut style.ghost_fill,
                        );
                        color_row(
                            ui,
                            tr(locale, "幽灵描边", "ghost_outline"),
                            &mut style.ghost_outline,
                        );
                        color_row(
                            ui,
                            tr(locale, "浮窗标题栏背景", "window_title_fill"),
                            &mut style.window_title_fill,
                        );
                        color_row(
                            ui,
                            tr(locale, "浮窗边框", "window_border"),
                            &mut style.window_border,
                        );
                    });
            });
    }

    /// 无头测试与 `App::ui` 共用的 docking 区域渲染入口。
    pub fn show_dock_area(&mut self, ui: &mut egui::Ui) {
        let mut viewer = DemoViewer {
            keys: &self.keys,
            locale: self.params.locale,
            min_size: self.params.viewer_min_size,
            note: &mut self.note,
        };
        let outcome = DockArea::new(SURFACE_SEED, &self.params.style).show_space(
            ui,
            &mut self.space,
            &mut self.interaction,
            &mut self.host,
            &mut viewer,
        );
        match outcome {
            Ok(effects) => {
                if !effects.is_empty() {
                    self.handle_effects(&effects);
                }
            }
            Err(error) => {
                self.status = format!(
                    "{}: {error}",
                    tr(self.params.locale, "应用失败", "apply failed")
                );
            }
        }
    }
}

fn slider_row(
    ui: &mut egui::Ui,
    label: &str,
    value: &mut f32,
    range: std::ops::RangeInclusive<f32>,
) {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.add(egui::Slider::new(value, range));
    });
}

fn vec2_row(ui: &mut egui::Ui, label: &str, value: &mut Vec2, min: f32, max: f32) {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.add(
            egui::DragValue::new(&mut value.x)
                .range(min..=max)
                .speed(0.5)
                .prefix("x "),
        );
        ui.add(
            egui::DragValue::new(&mut value.y)
                .range(min..=max)
                .speed(0.5)
                .prefix("y "),
        );
    });
}

fn color_row(ui: &mut egui::Ui, label: &str, color: &mut egui::Color32) {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.color_edit_button_srgba(color);
    });
}

fn collect_keys(node: &NodeSnapshot, out: &mut Vec<String>) {
    match node {
        NodeSnapshot::Leaf { tabs, .. } => out.extend(tabs.iter().cloned()),
        NodeSnapshot::Split { children, .. } => {
            for child in children {
                collect_keys(child, out);
            }
        }
    }
}

/// 只读的 tab 负载提供者：按稳定 key + 当前语言取标题，内容区绘制本地化示例说明。
struct DemoViewer<'a> {
    keys: &'a HashMap<TabId, String>,
    locale: Locale,
    min_size: Vec2,
    note: &'a mut String,
}

impl DemoViewer<'_> {
    fn title_for(&self, tab: TabId) -> String {
        self.keys.get(&tab).map_or_else(
            || match self.locale {
                Locale::ZhCn => format!("标签 {}", tab.index()),
                Locale::EnUs => format!("tab {}", tab.index()),
            },
            |key| tab_title(self.locale, key),
        )
    }
}

impl TabViewer for DemoViewer<'_> {
    fn title(&mut self, tab: TabId) -> String {
        self.title_for(tab)
    }

    fn ui(&mut self, ui: &mut egui::Ui, tab: TabId) {
        let title = self.title_for(tab);
        let locale = self.locale;
        ui.heading(&title);
        ui.separator();
        ui.label(tr(
            locale,
            "docking-egui 多窗口演示面板。",
            "Multi-window demo panel for docking-egui.",
        ));
        ui.label(tr(
            locale,
            "便签（聚焦窗口后输入以验证键盘输入）：",
            "Note (focus the window and type to verify keyboard input):",
        ));
        ui.add(
            egui::TextEdit::singleline(self.note)
                .desired_width(220.0)
                .hint_text(tr(locale, "在此输入...", "Type here...")),
        );
        ui.label(tr(locale, "试试：", "Try:"));
        ui.label(tr(
            locale,
            "- 拖动分隔条调整大小；双击分隔条恢复 1:1",
            "- Drag a separator to resize; double-click it to reset to 1:1",
        ));
        ui.label(tr(
            locale,
            "- 将标签拖到另一个叶子可合并，拖到边缘可拆分",
            "- Drag a tab onto another leaf to merge, or to an edge to split",
        ));
        ui.label(tr(
            locale,
            "- 将标签或整叶手柄拖出主区域可撕出为浮窗",
            "- Drag a tab or leaf handle outside the main area to tear out a floating window",
        ));
        ui.label(tr(
            locale,
            "- 将浮窗标题栏拖回叶子上可重新停靠",
            "- Drag a floating title bar back onto a leaf to dock it back",
        ));
        ui.label(tr(
            locale,
            "- 打开参数窗口可调整罗盘、后端、LeafPolicy、样式与配色",
            "- Open Parameters to tune compass, backend, LeafPolicy, style and colors",
        ));
    }

    fn closable(&self, _tab: TabId) -> bool {
        true
    }

    fn min_size(&self, _tab: TabId) -> Vec2 {
        self.min_size
    }
}

impl eframe::App for DemoApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let local_work_area = Self::work_area_from_ui(ui);
        self.last_work_area = local_work_area;
        self.host.set_work_area(host_work_area_for(
            self.params.backend,
            ui.ctx(),
            local_work_area,
        ));
        let locale = self.params.locale;

        egui::Panel::top("docking-demo-toolbar").show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.heading("RustDockingSystem");
                ui.separator();
                self.language_selector(ui);
                ui.separator();
                if ui
                    .toggle_value(&mut self.show_parameters, tr(locale, "参数", "Parameters"))
                    .clicked()
                {
                    self.status = if self.show_parameters {
                        tr(locale, "参数窗口已打开", "Parameters window opened").to_owned()
                    } else {
                        tr(locale, "参数窗口已关闭", "Parameters window closed").to_owned()
                    };
                }
                ui.separator();
                ui.label(tr(locale, "后端:", "Backend:"));
                let previous_backend = self.params.backend;
                for kind in [BackendKind::NativeViewports, BackendKind::InViewportWindow] {
                    ui.selectable_value(&mut self.params.backend, kind, kind.label_for(locale));
                }
                if self.params.backend != previous_backend {
                    let backend = self.params.backend;
                    self.set_backend(backend, local_work_area);
                    self.host
                        .set_work_area(host_work_area_for(backend, ui.ctx(), local_work_area));
                }
                ui.separator();
                ui.label(tr(locale, "关闭策略:", "ClosePolicy:"));
                let previous_policy = self.params.close_policy;
                for policy in [ClosePolicy::Hide, ClosePolicy::Detach, ClosePolicy::Delete] {
                    ui.selectable_value(
                        &mut self.params.close_policy,
                        policy,
                        close_policy_label(locale, policy),
                    );
                }
                if self.params.close_policy != previous_policy {
                    self.apply_policy_to_all();
                }
            });
            ui.horizontal_wrapped(|ui| {
                if ui.button(tr(locale, "保存快照", "Save Snapshot")).clicked() {
                    self.save_snapshot();
                }
                let can_restore = self.saved_snapshot.is_some();
                if ui
                    .add_enabled(
                        can_restore,
                        egui::Button::new(tr(locale, "恢复快照", "Restore Snapshot")),
                    )
                    .clicked()
                {
                    self.restore_snapshot(local_work_area);
                }
                if ui.button(tr(locale, "重置布局", "Reset Layout")).clicked() {
                    self.reset_layout(local_work_area);
                }
                let hidden_count = self
                    .space
                    .floating_ids_by_z_order()
                    .into_iter()
                    .filter(|surface| {
                        self.space
                            .floating(*surface)
                            .is_some_and(|floating| !floating.window().visible)
                    })
                    .count();
                let reopen_label = match locale {
                    Locale::ZhCn if hidden_count > 0 => {
                        format!("重新打开隐藏浮窗 ({hidden_count})")
                    }
                    Locale::ZhCn => "重新打开隐藏浮窗".to_owned(),
                    Locale::EnUs if hidden_count > 0 => {
                        format!("Reopen Hidden ({hidden_count})")
                    }
                    Locale::EnUs => "Reopen Hidden".to_owned(),
                };
                if ui
                    .add_enabled(hidden_count > 0, egui::Button::new(reopen_label))
                    .clicked()
                {
                    self.reopen_hidden();
                }
            });
        });

        let ctx = ui.ctx().clone();
        self.parameters_window(&ctx);
        self.apply_parameters();
        self.host.set_work_area(host_work_area_for(
            self.params.backend,
            ui.ctx(),
            local_work_area,
        ));
        let locale = self.params.locale;

        egui::Panel::bottom("docking-demo-status").show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(match locale {
                    Locale::ZhCn => format!(
                        "surface 数: {}（1 个主界面 + {} 个浮窗）",
                        self.space.floating_count() + 1,
                        self.space.floating_count()
                    ),
                    Locale::EnUs => format!(
                        "surfaces: {} (1 main + {} floating)",
                        self.space.floating_count() + 1,
                        self.space.floating_count()
                    ),
                });
                ui.separator();
                ui.label(format!(
                    "{}: {}",
                    tr(locale, "焦点", "focus"),
                    self.focus_label()
                ));
                ui.separator();
                ui.label(format!("z_order: {}", self.z_order_label()));
                ui.separator();
                match self.space.validate_all() {
                    Ok(()) => {
                        ui.colored_label(
                            egui::Color32::from_rgb(120, 220, 140),
                            tr(locale, "validate_all: 正常", "validate_all: ok"),
                        );
                    }
                    Err(errors) => {
                        ui.colored_label(
                            egui::Color32::from_rgb(240, 100, 100),
                            match locale {
                                Locale::ZhCn => {
                                    format!("validate_all: {} 项违规", errors.len())
                                }
                                Locale::EnUs => {
                                    format!("validate_all: {} violations", errors.len())
                                }
                            },
                        );
                    }
                }
                ui.separator();
                ui.label(match locale {
                    Locale::ZhCn => format!(
                        "标签: {} / 主树 rev: {}",
                        self.total_tabs(),
                        self.space.main().revision()
                    ),
                    Locale::EnUs => format!(
                        "tabs: {} / main rev: {}",
                        self.total_tabs(),
                        self.space.main().revision()
                    ),
                });
                ui.separator();
                ui.label(self.font_status_label(locale));
                ui.separator();
                ui.label(&self.status);
            });
        });

        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                self.show_dock_area(ui);
            });
    }
}

#[cfg(not(test))]
fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1080.0, 720.0])
            .with_min_inner_size([640.0, 420.0])
            .with_title("RustDockingSystem - 多窗口演示 / Multi-Window Demo"),
        ..Default::default()
    };
    eframe::run_native(
        "RustDockingSystem Demo",
        options,
        Box::new(|cc| {
            let mut app = DemoApp::new();
            app.install_cjk_fonts(&cc.egui_ctx);
            Ok(Box::new(app))
        }),
    )
}
