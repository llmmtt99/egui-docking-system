//! `docking_core` 几何与 `egui` 几何之间的转换。
//!
//! 核心层用自己的 [`docking_core::Rect`] / [`docking_core::Vec2`]（零外部依赖），
//! egui 侧用 `egui::Rect` / `egui::Pos2`；所有换算只发生在这一处，渲染与交互
//! 逻辑里不出现手工字段搬运。

use docking_core::{Rect, Vec2};

/// 核心矩形 → egui 矩形。
pub(crate) fn to_egui_rect(rect: Rect) -> egui::Rect {
    egui::Rect::from_min_max(
        egui::pos2(rect.min.x, rect.min.y),
        egui::pos2(rect.max.x, rect.max.y),
    )
}

/// egui 矩形 → 核心矩形。
pub(crate) fn to_core_rect(rect: egui::Rect) -> Rect {
    Rect::from_min_max(
        Vec2::new(rect.min.x, rect.min.y),
        Vec2::new(rect.max.x, rect.max.y),
    )
}

/// 核心向量 → egui 向量。
pub(crate) fn to_egui_vec2(value: Vec2) -> egui::Vec2 {
    egui::vec2(value.x, value.y)
}
