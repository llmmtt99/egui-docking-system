//! 浮窗内容与自定义标题栏渲染。
//!
//! 平台宿主（[`crate::platform::PlatformHost`]）只负责提供窗口容器（egui 独立 viewport 子窗
//! 或 `egui::Window` 单窗口内嵌）；窗口里的标题栏、关闭按钮与只读停靠布局都由这里绘制。
//! 标题栏拖动不直接搬动窗口，而是由 adapter 根据本模块返回的命中矩形驱动
//! [`docking_interaction::DragState::DraggingWindow`]。

use docking_core::{Layout, Tree, Vec2};
use docking_interaction::Command;
use egui::{Align2, CursorIcon, Rect, Stroke, StrokeKind, Ui, UiBuilder};

use crate::convert::to_egui_rect;
use crate::platform::{FloatingWindowSpec, WindowFrameResult};
use crate::render;
use crate::style::EguiStyle;
use crate::viewer::TabViewer;

/// 浮窗外框对应的 egui 矩形（由逻辑点转换）。
pub fn window_frame(spec: &FloatingWindowSpec) -> Rect {
    to_egui_rect(spec.rect())
}

/// 标题栏矩形：外框顶部一条 `window_title_height` 高的区域。
pub fn title_bar_rect(frame: Rect, style: &EguiStyle) -> Rect {
    let style = style.sanitized();
    let height = style.window_title_height.min(frame.height()).max(0.0);
    Rect::from_min_max(frame.min, egui::pos2(frame.right(), frame.top() + height))
}

/// 标题栏右侧关闭按钮矩形；标题栏为空时返回零尺寸矩形。
pub fn title_close_rect(title_bar: Rect, style: &EguiStyle) -> Rect {
    let style = style.sanitized();
    let height = title_bar.height();
    let size = style
        .close_button_size
        .min(height)
        .min(title_bar.width() * 0.5);
    if size <= 0.0 {
        return Rect::from_min_size(title_bar.right_top(), egui::vec2(0.0, 0.0));
    }
    let center = egui::pos2(
        title_bar.right() - style.close_button_gap - size * 0.5,
        title_bar.center().y,
    );
    Rect::from_center_size(center, egui::vec2(size, size))
}

/// 去掉标题栏后的停靠内容矩形（逻辑点，供布局投影使用）。
pub fn content_rect(frame: docking_core::Rect, style: &EguiStyle) -> docking_core::Rect {
    let style = style.sanitized();
    let title_height = style.window_title_height.min(frame.height()).max(0.0);
    docking_core::Rect::from_min_max(
        Vec2::new(frame.min.x, frame.min.y + title_height),
        Vec2::new(frame.max.x, frame.max.y),
    )
}

/// 画一个浮窗的完整内容：标题栏 + 关闭按钮 + 停靠布局（只读渲染并收集命令）。
pub(crate) fn draw_floating_window(
    ui: &mut Ui,
    spec: &FloatingWindowSpec,
    tree: &Tree,
    layout: &Layout,
    style: &EguiStyle,
    viewer: &mut impl TabViewer,
    surface_seed: u64,
) -> (WindowFrameResult, render::HitMap, Vec<Command>) {
    let style = style.sanitized();
    let frame = window_frame(spec);
    let title_bar = title_bar_rect(frame, &style);
    let close_rect = title_close_rect(title_bar, &style);
    let clip = frame.intersect(ui.clip_rect());
    let painter = ui.painter().with_clip_rect(clip);
    let outline = Stroke::new(style.close_button_stroke, style.window_border);

    painter.rect_filled(frame, style.window_corner_radius, style.content_fill);
    painter.rect_filled(
        title_bar,
        style.window_corner_radius,
        style.window_title_fill,
    );

    // 标题文字：右侧为关闭按钮留出空间。
    let text_right = (close_rect.left() - style.tab_padding).max(title_bar.left());
    let text_rect = Rect::from_min_max(
        egui::pos2(title_bar.left() + style.tab_padding, title_bar.top()),
        egui::pos2(text_right.max(title_bar.left()), title_bar.bottom()),
    );
    if text_rect.width() > 0.0 {
        painter.with_clip_rect(text_rect).text(
            egui::pos2(text_rect.left(), text_rect.center().y),
            Align2::LEFT_CENTER,
            &spec.title,
            style.font_id(),
            style.tab_active_text,
        );
    }

    // 关闭按钮（与 tab 关闭按钮同样的叉号与悬停反馈）。
    //
    // 点击判定由 adapter 用 raw pointer 命中 `close_button` 矩形完成，不依赖 egui
    // 控件抢占：`egui::Window` 的外层 Area 会吸收内容区的点击，宿主（尤其 egui 多窗口
    // 后端）也不保证同一套控件层级。这里仅注册 hover 控件以显示本地化提示。
    let close_id = egui::Id::unique((
        "docking-egui-window-close",
        surface_seed,
        spec.surface.index(),
    ));
    let _ = ui
        .interact(close_rect, close_id, egui::Sense::hover())
        .on_hover_text(style.texts.close_window.as_str());
    let hover_pos = ui.ctx().pointer_hover_pos();
    let size = close_rect.width().min(close_rect.height());
    if size > 0.0 {
        if hover_pos.is_some_and(|pos| close_rect.contains(pos)) {
            painter.rect_filled(close_rect, style.tab_corner_radius, style.close_hover_fill);
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
        let stroke = Stroke::new(style.close_button_stroke, style.close_button);
        let inset = size * 0.3;
        painter.line_segment(
            [
                egui::pos2(close_rect.left() + inset, close_rect.top() + inset),
                egui::pos2(close_rect.right() - inset, close_rect.bottom() - inset),
            ],
            stroke,
        );
        painter.line_segment(
            [
                egui::pos2(close_rect.left() + inset, close_rect.bottom() - inset),
                egui::pos2(close_rect.right() - inset, close_rect.top() + inset),
            ],
            stroke,
        );
    }

    // 标题栏可抓取：悬停时给出手型提示（真正的拖动由 adapter 驱动）。
    if title_bar.contains(ui.ctx().pointer_hover_pos().unwrap_or(egui::Pos2::ZERO))
        && !close_rect.contains(ui.ctx().pointer_hover_pos().unwrap_or(egui::Pos2::ZERO))
    {
        ui.ctx().set_cursor_icon(CursorIcon::Grab);
    }

    // 停靠内容：几何完全来自传入的 `layout`；渲染只读并产出关闭命令。
    let content = to_egui_rect(content_rect(spec.rect(), &style));
    let mut hits = render::HitMap::default();
    let mut commands = Vec::new();
    if content.width() > 0.0 && content.height() > 0.0 {
        let mut child = ui.new_child(
            UiBuilder::new()
                .max_rect(content)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        child.set_clip_rect(content.intersect(ui.clip_rect()));
        let rendered = render::render(&mut child, tree, layout, &style, viewer, surface_seed);
        hits = rendered.hits;
        commands = rendered.commands;
    }
    // 外框最后绘制，避免被内容区填充盖住左 / 右 / 下边框。
    painter.rect_stroke(
        frame,
        style.window_corner_radius,
        outline,
        StrokeKind::Inside,
    );

    (
        WindowFrameResult {
            title_bar: Some(title_bar),
            close_button: Some(close_rect),
            frame: Some(frame),
            close_requested: false,
        },
        hits,
        commands,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_and_close_rects_are_inside_frame() {
        let style = EguiStyle::default();
        let frame = Rect::from_min_size(egui::pos2(10.0, 20.0), egui::vec2(300.0, 200.0));
        let title = title_bar_rect(frame, &style);
        assert_eq!(title.top(), 20.0);
        assert_eq!(title.height(), style.window_title_height);
        let close = title_close_rect(title, &style);
        assert!(close.width() > 0.0);
        assert!(frame.contains_rect(close));
        assert!(title.contains_rect(close));
    }

    #[test]
    fn content_rect_starts_below_title_bar() {
        let style = EguiStyle::default();
        let frame = docking_core::Rect::from_origin_size(Vec2::ZERO, Vec2::new(300.0, 200.0));
        let content = content_rect(frame, &style);
        assert_eq!(content.min.y, style.window_title_height);
        assert_eq!(content.max.y, 200.0);
        assert_eq!(content.width(), 300.0);
    }
}
