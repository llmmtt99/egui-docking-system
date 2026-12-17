//! `docking-egui`：把 `docking-core` 的布局投影渲染成可交互的 egui 界面。
//!
//! 本 crate 是 workspace 里**唯一**依赖 `egui` 的库（`eframe` 只属于示例的
//! dev-dependency），职责边界固定：
//!
//! - 几何只来自 [`docking_core::Layout`]：渲染不重算节点矩形，也不把矩形写回树；
//! - 渲染阶段只读：结构修改全部变成 [`docking_interaction::Command`] 数据，
//!   由上层在渲染结束后统一执行；
//! - 指针输入先翻译成 [`docking_interaction::Event`]，再交给
//!   [`docking_interaction::Interaction`] 状态机，命中测试只认本帧渲染收集的
//!   [`render::HitMap`]；
//! - 所有控件 `egui::Id` 都由 `(surface_seed, NodeId, TabId)` 派生，代际复用
//!   同一 arena 槽位时不会串味。
//!
//! 模块划分：
//!
//! - [`viewer`]：`TabViewer`，tab 的标题 / 内容 / 可关闭性 / 最小尺寸；
//! - [`style`]：`EguiStyle`，所有尺寸、颜色与多语言文案，以及向
//!   [`docking_core::Style`] 的转换；
//! - [`i18n`]：`Locale` 与 `DockTexts` 轻量文案抽象；
//! - [`fonts`]：系统 CJK 字体自动探测与 fallback 挂载辅助（零外部依赖）；
//! - [`render`]：只读渲染叶子面板、tab 条、内容区、分隔条，并收集命中区；
//! - [`overlay`]：拖拽幽灵与落点预览（含跨 surface 与窗口拖动目标）；
//! - [`window`]：浮窗自定义标题栏、关闭按钮与只读停靠内容；
//! - [`platform`]：`PlatformHost` 抽象与 `NativeViewportHost` / `InViewportWindowHost`
//!   双后端、工作区夹取与 DPI 配置；
//! - [`adapter`]：`DockArea::show` / `show_and_apply`（单树）与 `DockArea::show_space`
//!   （多 surface 浮窗闭环）的渲染 → 输入 → 命令闭环。
//!
//! ```
//! use docking_core::{TabId, Tree, Vec2};
//! use docking_egui::{DockArea, EguiStyle, TabViewer};
//! use docking_interaction::Interaction;
//!
//! struct PlainTabs;
//!
//! impl TabViewer for PlainTabs {
//!     fn title(&mut self, tab: TabId) -> String {
//!         format!("tab {}", tab.index())
//!     }
//!     fn ui(&mut self, ui: &mut egui::Ui, _tab: TabId) {
//!         ui.label("content");
//!     }
//!     fn closable(&self, _tab: TabId) -> bool {
//!         true
//!     }
//!     fn min_size(&self, _tab: TabId) -> Vec2 {
//!         Vec2::new(80.0, 60.0)
//!     }
//! }
//!
//! let tree = Tree::new_with_leaf(vec![TabId::mint()]).expect("non-empty leaf");
//! let style = EguiStyle::default();
//! let mut interaction = Interaction::default();
//! let mut viewer = PlainTabs;
//!
//! let ctx = egui::Context::default();
//! let mut commands = Vec::new();
//! let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
//!     commands = DockArea::new(7, &style).show(ui, &tree, &mut interaction, &mut viewer);
//! });
//! // 无头环境没有渲染后端消费纹理上传，按 epaint 的要求显式丢弃。
//! output.textures_delta.clear();
//! // 没有任何指针输入时，渲染只读、不产出命令。
//! assert!(commands.is_empty());
//! ```
#![deny(missing_docs)]

pub mod adapter;
mod convert;
pub mod fonts;
pub mod i18n;
pub mod overlay;
pub mod platform;
pub mod render;
pub mod style;
pub mod viewer;
pub mod window;

pub use adapter::DockArea;
pub use docking_interaction::platform::GlobalPointerState;
pub use fonts::{install_cjk_fallback_from_paths, install_system_cjk_fallback, CjkFontStatus};
pub use i18n::{DockTexts, Locale};
pub use platform::{
    EguiPlatformHost, FloatingWindowSpec, InViewportWindowHost, NativeViewportHost, PlatformHost,
    PlatformWindowRecord, ViewportMetrics, WindowFrameResult, WindowHost, WorkArea,
};
pub use style::EguiStyle;
pub use viewer::TabViewer;
