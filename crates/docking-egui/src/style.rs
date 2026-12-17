//! egui 侧样式：所有尺寸、间距与颜色集中在这里，并负责转换成 [`docking_core::Style`]。
//!
//! 渲染层不出现散落的魔法数字：任何长度、间距、颜色都从 [`EguiStyle`] 读取。
//! 长度单位是逻辑点，与 `docking_core` 的 viewport 坐标系一致；DPI 缩放由集成层
//! （例如 eframe）负责，本 crate 不做换算。
//!
//! [`EguiStyle::sanitized`] 把非有限值与负数收敛为 0，`EguiStyle::sanitized` 之后的
//! 值才参与渲染与布局投影。

use docking_core::{Style, Vec2};
use egui::{Color32, FontId, Stroke};

use crate::i18n::DockTexts;

/// egui 渲染样式。
///
/// 全部字段都是逻辑点 / 颜色；默认值只是可用的起点，调用方可以整体替换。
/// 文案通过 [`EguiStyle::texts`] 与尺寸 / 颜色一起传入，渲染代码不硬编码英文。
#[derive(Clone, Debug, PartialEq)]
pub struct EguiStyle {
    /// 分隔条厚度，同时作为 [`docking_core::Style::separator`]。
    pub separator: f32,
    /// 分隔条命中热区在厚度之外向两侧额外扩展的长度。
    pub separator_grab_margin: f32,
    /// 叶子内容区最小尺寸，同时作为 [`docking_core::Style::min_leaf`]。
    pub min_leaf: Vec2,
    /// tab 条高度，同时作为 [`docking_core::Style::tab_bar_height`]。
    pub tab_bar_height: f32,
    /// tab 标题左右内边距。
    pub tab_padding: f32,
    /// 单个 tab 的最小宽度。
    pub tab_min_width: f32,
    /// 单个 tab 的最大宽度。
    pub tab_max_width: f32,
    /// 叶子 tab 条右侧整叶拖动手柄区的最小宽度（逻辑点）。
    pub leaf_drag_handle_min_width: f32,
    /// 关闭按钮边长。
    pub close_button_size: f32,
    /// 关闭按钮与 tab 右边缘的间距。
    pub close_button_gap: f32,
    /// 关闭按钮叉号线宽。
    pub close_button_stroke: f32,
    /// tab 标题字号。
    pub font_size: f32,
    /// tab 圆角，单位逻辑点。
    pub tab_corner_radius: f32,
    /// 落点预览描边线宽。
    pub preview_stroke: f32,
    /// 叶子内容区背景。
    pub content_fill: Color32,
    /// tab 条背景。
    pub tab_bar_fill: Color32,
    /// 非激活 tab 背景。
    pub tab_fill: Color32,
    /// 激活 tab 背景。
    pub tab_active_fill: Color32,
    /// 悬停 tab 背景。
    pub tab_hover_fill: Color32,
    /// 非激活 tab 标题颜色。
    pub tab_text: Color32,
    /// 激活 tab 标题颜色。
    pub tab_active_text: Color32,
    /// 关闭按钮叉号颜色。
    pub close_button: Color32,
    /// 关闭按钮悬停背景。
    pub close_hover_fill: Color32,
    /// 分隔条颜色。
    pub separator_fill: Color32,
    /// 分隔条悬停颜色。
    pub separator_hover_fill: Color32,
    /// 落点预览填充（通常带透明度）。
    pub drop_preview_fill: Color32,
    /// 落点预览描边颜色。
    pub drop_preview_outline: Color32,
    /// 停靠罗盘单个方向指示器的边长（逻辑点）。
    pub dock_compass_size: f32,
    /// 停靠罗盘相邻指示器之间的间距（逻辑点）。
    pub dock_compass_gap: f32,
    /// 停靠罗盘指示器常态背景色。
    pub dock_compass_fill: Color32,
    /// 停靠罗盘当前悬停 / 命中选项的高亮背景色。
    pub dock_compass_hover_fill: Color32,
    /// 停靠罗盘指示器边框颜色。
    pub dock_compass_outline: Color32,
    /// 停靠罗盘指示器图标颜色。
    pub dock_compass_icon: Color32,
    /// 拖拽幽灵填充。
    pub ghost_fill: Color32,
    /// 拖拽幽灵描边颜色。
    pub ghost_outline: Color32,
    /// 幽灵 / 浮出窗口预览的初始尺寸。
    pub ghost_size: Vec2,
    /// 浮窗自定义标题栏高度（逻辑点）。
    pub window_title_height: f32,
    /// 浮窗最小尺寸（逻辑点）。
    pub window_min_size: Vec2,
    /// 浮窗标题栏背景色。
    pub window_title_fill: Color32,
    /// 浮窗边框颜色。
    pub window_border: Color32,
    /// 浮窗圆角（逻辑点）。
    pub window_corner_radius: f32,
    /// 库内全部可见文案；默认 [`DockTexts::en_us`] 保持既有英文渲染不变。
    pub texts: DockTexts,
}

impl Default for EguiStyle {
    /// 深色主题起点：6 点分隔条、26 点 tab 条、13 号字，默认英文文案。
    fn default() -> Self {
        Self {
            separator: 6.0,
            separator_grab_margin: 2.0,
            min_leaf: Vec2::new(120.0, 90.0),
            tab_bar_height: 26.0,
            tab_padding: 8.0,
            tab_min_width: 80.0,
            tab_max_width: 240.0,
            leaf_drag_handle_min_width: 24.0,
            close_button_size: 12.0,
            close_button_gap: 6.0,
            close_button_stroke: 1.5,
            font_size: 13.0,
            tab_corner_radius: 3.0,
            preview_stroke: 2.0,
            content_fill: Color32::from_rgb(30, 30, 34),
            tab_bar_fill: Color32::from_rgb(24, 24, 28),
            tab_fill: Color32::from_rgb(38, 38, 44),
            tab_active_fill: Color32::from_rgb(60, 60, 70),
            tab_hover_fill: Color32::from_rgb(50, 50, 58),
            tab_text: Color32::from_rgb(170, 170, 180),
            tab_active_text: Color32::from_rgb(240, 240, 245),
            close_button: Color32::from_rgb(200, 200, 210),
            close_hover_fill: Color32::from_rgb(120, 60, 60),
            separator_fill: Color32::from_rgb(18, 18, 20),
            separator_hover_fill: Color32::from_rgb(90, 120, 200),
            drop_preview_fill: Color32::from_rgba_unmultiplied(90, 120, 200, 80),
            drop_preview_outline: Color32::from_rgb(120, 160, 240),
            dock_compass_size: 22.0,
            dock_compass_gap: 4.0,
            dock_compass_fill: Color32::from_rgba_unmultiplied(44, 44, 52, 230),
            dock_compass_hover_fill: Color32::from_rgb(90, 130, 220),
            dock_compass_outline: Color32::from_rgb(140, 170, 240),
            dock_compass_icon: Color32::from_rgb(220, 225, 240),
            ghost_fill: Color32::from_rgba_unmultiplied(60, 60, 70, 200),
            ghost_outline: Color32::from_rgb(140, 170, 240),
            ghost_size: Vec2::new(240.0, 160.0),
            window_title_height: 26.0,
            window_min_size: Vec2::new(160.0, 120.0),
            window_title_fill: Color32::from_rgb(44, 44, 52),
            window_border: Color32::from_rgb(76, 76, 88),
            window_corner_radius: 4.0,
            texts: DockTexts::en_us(),
        }
    }
}

impl EguiStyle {
    /// 把所有非法值收敛到安全范围：负数与非有限值一律视为 0。
    ///
    /// 另外保证 `tab_max_width >= tab_min_width`，否则 tab 宽度夹取会倒挂。
    pub fn sanitized(&self) -> Self {
        let tab_min_width = sanitize(self.tab_min_width);
        let tab_max_width = sanitize(self.tab_max_width).max(tab_min_width);
        Self {
            separator: sanitize(self.separator),
            separator_grab_margin: sanitize(self.separator_grab_margin),
            min_leaf: self.min_leaf.sanitized(),
            tab_bar_height: sanitize(self.tab_bar_height),
            tab_padding: sanitize(self.tab_padding),
            tab_min_width,
            tab_max_width,
            leaf_drag_handle_min_width: sanitize(self.leaf_drag_handle_min_width),
            close_button_size: sanitize(self.close_button_size),
            close_button_gap: sanitize(self.close_button_gap),
            close_button_stroke: sanitize(self.close_button_stroke),
            font_size: sanitize(self.font_size),
            tab_corner_radius: sanitize(self.tab_corner_radius),
            preview_stroke: sanitize(self.preview_stroke),
            dock_compass_size: sanitize(self.dock_compass_size),
            dock_compass_gap: sanitize(self.dock_compass_gap),
            ghost_size: self.ghost_size.sanitized(),
            window_title_height: sanitize(self.window_title_height),
            window_min_size: self.window_min_size.sanitized(),
            window_corner_radius: sanitize(self.window_corner_radius),
            ..self.clone()
        }
    }

    /// 转换成布局投影用的 [`docking_core::Style`]。
    ///
    /// 只取布局相关的三个字段；颜色不会进入核心层。
    pub fn core_style(&self) -> Style {
        let style = self.sanitized();
        Style {
            separator: style.separator,
            min_leaf: style.min_leaf,
            tab_bar_height: style.tab_bar_height,
        }
    }

    /// tab 标题使用的字体。
    pub fn font_id(&self) -> FontId {
        FontId::proportional(self.sanitized().font_size)
    }

    /// 落点预览与幽灵的描边。
    pub fn preview_outline_stroke(&self) -> Stroke {
        let style = self.sanitized();
        Stroke::new(style.preview_stroke, style.drop_preview_outline)
    }
}

/// 非有限值与负数一律变成 0。
fn sanitize(value: f32) -> f32 {
    if value.is_finite() && value > 0.0 {
        value
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_style_is_usable() {
        let style = EguiStyle::default();
        assert!(style.separator > 0.0);
        assert!(style.tab_bar_height > 0.0);
        assert!(style.tab_max_width >= style.tab_min_width);
        assert_eq!(style.core_style().separator, style.separator);
        assert_eq!(style.texts, DockTexts::en_us());
    }

    #[test]
    fn sanitized_preserves_localized_texts() {
        let style = EguiStyle {
            separator: -1.0,
            texts: DockTexts::zh_cn(),
            ..EguiStyle::default()
        }
        .sanitized();
        assert_eq!(style.separator, 0.0);
        assert_eq!(style.texts, DockTexts::zh_cn());
    }

    #[test]
    fn sanitized_clamps_negative_and_non_finite() {
        let style = EguiStyle {
            separator: -3.0,
            tab_bar_height: f32::NAN,
            tab_min_width: 120.0,
            tab_max_width: 20.0,
            min_leaf: Vec2::new(f32::INFINITY, -4.0),
            ..EguiStyle::default()
        }
        .sanitized();
        assert_eq!(style.separator, 0.0);
        assert_eq!(style.tab_bar_height, 0.0);
        assert_eq!(style.min_leaf, Vec2::ZERO);
        // 最小值超过最大值时，最大值被抬到最小值，夹取区间不会倒挂。
        assert_eq!(style.tab_max_width, 120.0);
    }
}
