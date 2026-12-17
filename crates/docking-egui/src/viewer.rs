//! Tab 负载适配：渲染层通过 trait 取标题、内容 UI、可关闭性与最小尺寸。
//!
//! 渲染层不认识 tab 的负载，也不持有 [`docking_core::Tree`]：调用方实现本 trait
//! 后，渲染阶段对树保持只读，不会出现「先借树、再借 viewer」的二次借用冲突。
//!
//! 除 [`TabViewer::ui`] 需要 `&mut self` 外，其余方法是 `&self`：标题与最小尺寸
//! 每帧都要读，只读签名让调用方不必为一个 getter 付出可变借用的代价。

use docking_core::{TabId, Vec2};
use egui::Ui;

/// 提供 tab 的标题、内容与尺寸约束。
pub trait TabViewer {
    /// tab 标题。每帧都会调用，返回值保持稳定即可（例如缓存好的字符串）。
    fn title(&mut self, tab: TabId) -> String;

    /// 绘制 tab 的内容区。
    ///
    /// `ui` 是叶子内容区里的独立子 `Ui`，已经设置好 clip rect 与最大矩形；
    /// 实现方只往里面画内容，不需要也不应该自己分配外层布局。
    fn ui(&mut self, ui: &mut Ui, tab: TabId);

    /// 该 tab 是否显示关闭按钮。
    fn closable(&self, tab: TabId) -> bool;

    /// 该 tab 的最小尺寸，参与叶子最小尺寸与分隔条夹取。
    fn min_size(&self, tab: TabId) -> Vec2;
}
