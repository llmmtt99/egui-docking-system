//! 拖拽 Overlay：指针附近的 tab 幽灵、落点预览、叶子停靠罗盘与多叶 surface 的
//! 根外缘 4 键。几何全部来自 `docking-interaction` 的纯函数，与命中测试 100% 共用；
//! 禁用罗盘按钮按 `LeafPolicy` 隐藏。

use docking_core::{Layout, LeafDragPolicy, NodeId, SurfaceId, Tree, Vec2};
pub use docking_interaction::compass::CompassOption;
use docking_interaction::compass::{
    compass_geometry as core_compass_geometry, root_compass_geometry, CompassMetrics,
    DEFAULT_COMPASS_OUTER_MARGIN,
};
use docking_interaction::hit_test::{
    compass_option_allowed, root_split_allowed, DragPolicyContext, DropOverlayMode, HitConfig,
};
use docking_interaction::{DragState, DropTarget, Side, SurfaceDropTarget};
use egui::{Align2, Rect, Stroke, StrokeKind};

use crate::convert::{to_egui_rect, to_egui_vec2};
use crate::style::EguiStyle;

/// 停靠罗盘 5 个指示器在目标叶子矩形内的位置（egui 坐标）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CompassLayout {
    /// 中心选项（并入）。
    pub center: Rect,
    /// 上方选项。
    pub top: Rect,
    /// 下方选项。
    pub bottom: Rect,
    /// 左侧选项。
    pub left: Rect,
    /// 右侧选项。
    pub right: Rect,
}

impl CompassLayout {
    /// 取某个选项对应的指示器矩形。
    pub fn rect(&self, option: CompassOption) -> Rect {
        match option {
            CompassOption::Center => self.center,
            CompassOption::Top => self.top,
            CompassOption::Bottom => self.bottom,
            CompassOption::Left => self.left,
            CompassOption::Right => self.right,
        }
    }

    /// 指针位置是否落在某个指示器内。
    pub fn option_at(&self, point: egui::Pos2) -> Option<CompassOption> {
        CompassOption::ALL.into_iter().find(|option| {
            let rect = self.rect(*option);
            rect.width() > 0.0 && rect.height() > 0.0 && rect.contains(point)
        })
    }
}

/// 根外缘 4 键在目标 surface 矩形内的位置（egui 坐标）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RootCompassLayout {
    /// 上缘拆分键。
    pub top: Rect,
    /// 下缘拆分键。
    pub bottom: Rect,
    /// 左缘拆分键。
    pub left: Rect,
    /// 右缘拆分键。
    pub right: Rect,
}

impl RootCompassLayout {
    /// 取某个方向的根外缘指示器矩形。
    pub fn rect(&self, side: Side) -> Rect {
        match side {
            Side::Top => self.top,
            Side::Bottom => self.bottom,
            Side::Left => self.left,
            Side::Right => self.right,
        }
    }

    /// 指针命中的根外缘方向。
    pub fn side_at(&self, point: egui::Pos2) -> Option<Side> {
        [Side::Top, Side::Bottom, Side::Left, Side::Right]
            .into_iter()
            .find(|side| {
                let rect = self.rect(*side);
                rect.width() > 0.0 && rect.height() > 0.0 && rect.contains(point)
            })
    }
}

/// 计算停靠罗盘在 `frame` 内的排布（按 `style` 的默认按钮尺寸）。
pub fn compass_layout(frame: Rect, style: &EguiStyle) -> CompassLayout {
    let style = style.sanitized();
    compass_layout_with_metrics(
        frame,
        CompassMetrics::new(style.dock_compass_size, style.dock_compass_gap),
    )
}

fn compass_layout_with_metrics(frame: Rect, metrics: CompassMetrics) -> CompassLayout {
    let core_frame = docking_core::Rect::from_min_max(
        Vec2::new(frame.min.x, frame.min.y),
        Vec2::new(frame.max.x, frame.max.y),
    );
    let geometry = core_compass_geometry(core_frame, metrics);
    let to_egui = |rect: docking_core::Rect| {
        Rect::from_min_max(
            egui::pos2(rect.min.x, rect.min.y),
            egui::pos2(rect.max.x, rect.max.y),
        )
    };
    CompassLayout {
        center: to_egui(geometry.center),
        top: to_egui(geometry.top),
        bottom: to_egui(geometry.bottom),
        left: to_egui(geometry.left),
        right: to_egui(geometry.right),
    }
}

/// 计算根外缘 4 键在 `frame` 内的排布（按 `style` 的默认按钮尺寸与默认外缘内缩）。
pub fn root_compass_layout(frame: Rect, style: &EguiStyle) -> RootCompassLayout {
    let style = style.sanitized();
    root_layout_with_metrics_and_margin(
        frame,
        CompassMetrics::new(style.dock_compass_size, style.dock_compass_gap),
        DEFAULT_COMPASS_OUTER_MARGIN,
    )
}

fn root_layout_with_metrics_and_margin(
    frame: Rect,
    metrics: CompassMetrics,
    outer_margin: f32,
) -> RootCompassLayout {
    let core_frame = docking_core::Rect::from_min_max(
        Vec2::new(frame.min.x, frame.min.y),
        Vec2::new(frame.max.x, frame.max.y),
    );
    let geometry = root_compass_geometry(core_frame, metrics, outer_margin);
    let to_egui = |rect: docking_core::Rect| {
        Rect::from_min_max(
            egui::pos2(rect.min.x, rect.min.y),
            egui::pos2(rect.max.x, rect.max.y),
        )
    };
    RootCompassLayout {
        top: to_egui(geometry.top),
        bottom: to_egui(geometry.bottom),
        left: to_egui(geometry.left),
        right: to_egui(geometry.right),
    }
}

/// Overlay 绘制上下文：命中参数、目标树策略与源拖拽策略。
pub struct OverlayContext<'a> {
    /// 当前命中 / 绘制配置（模式、罗盘几何、根外缘开关）。
    pub hit: HitConfig,
    /// 主 surface 树（用于查询目标叶子 `accept_drop` 与叶子数）。
    pub main_tree: Option<&'a Tree>,
    /// 浮窗树列表。
    pub floating_trees: &'a [(SurfaceId, &'a Tree)],
    /// 源 `tab_drag` 策略。
    pub source_policy: LeafDragPolicy,
    /// 源叶子 id。
    pub source_leaf: Option<NodeId>,
    /// 源 surface。
    pub source_surface: Option<SurfaceId>,
    /// 是否拖动既有浮窗。
    pub dragging_window: bool,
    /// 浮窗是否可合并。
    pub window_dockable: bool,
    /// 是否拖动整叶。
    pub dragging_leaf: bool,
}

impl<'a> OverlayContext<'a> {
    /// 仅指定命中配置的默认上下文（无策略限制）。
    pub fn from_hit(hit: HitConfig) -> Self {
        Self {
            hit,
            main_tree: None,
            floating_trees: &[],
            source_policy: LeafDragPolicy::Free,
            source_leaf: None,
            source_surface: None,
            dragging_window: false,
            window_dockable: true,
            dragging_leaf: false,
        }
    }

    fn policy_ctx(&self) -> DragPolicyContext {
        DragPolicyContext {
            source_drag: self.source_policy,
            source_leaf: self.source_leaf,
            source_surface: self.source_surface,
            dragging_window: self.dragging_window,
            window_dockable: self.window_dockable,
            dragging_leaf: self.dragging_leaf,
        }
    }

    fn floating_tree(&self, surface: SurfaceId) -> Option<&Tree> {
        self.floating_trees
            .iter()
            .find(|(id, _)| *id == surface)
            .map(|(_, tree)| *tree)
    }
}

fn default_context(style: &EguiStyle) -> OverlayContext<'static> {
    let style = style.sanitized();
    OverlayContext::from_hit(HitConfig {
        compass_button_size: style.dock_compass_size,
        compass_button_spacing: style.dock_compass_gap,
        ..HitConfig::default()
    })
}

/// 绘制当前手势的 Overlay（单 surface 路径，兼容入口）。
pub fn draw(
    ui: &egui::Ui,
    state: &DragState,
    layout: &Layout,
    style: &EguiStyle,
    ghost_title: Option<&str>,
) {
    let context = default_context(style);
    draw_with_context(ui, state, layout, style, ghost_title, &context);
}

/// 带策略上下文的单 surface Overlay。
pub fn draw_with_context(
    ui: &egui::Ui,
    state: &DragState,
    layout: &Layout,
    style: &EguiStyle,
    ghost_title: Option<&str>,
    context: &OverlayContext<'_>,
) {
    let style = style.sanitized();
    let hit = context.hit.sanitized();
    let env = PolicyEnv {
        style: &style,
        hit: &hit,
        ctx: context.policy_ctx(),
    };
    let painter = ui.painter().with_clip_rect(ui.clip_rect());
    let outline = Stroke::new(style.preview_stroke, style.drop_preview_outline);

    match state {
        DragState::DraggingTab { cursor, target, .. }
        | DragState::DraggingLeaf { cursor, target, .. } => {
            if let Some(target) = target {
                paint_target(&painter, *target, layout, context.main_tree, &env, outline);
                if matches!(target, DropTarget::Window { .. }) {
                    paint_hovered_compass(
                        &painter,
                        Vec2::new(cursor.x, cursor.y),
                        layout,
                        context.main_tree,
                        &env,
                    );
                }
            }
            draw_ghost(&painter, *cursor, &style, ghost_title);
        }
        _ => {}
    }
}

/// 多 surface 版 Overlay（兼容入口）。
pub fn draw_space(
    ui: &egui::Ui,
    state: &DragState,
    main_layout: &Layout,
    floating_layouts: &[(SurfaceId, Layout)],
    style: &EguiStyle,
    ghost_title: Option<&str>,
) {
    let context = default_context(style);
    draw_space_with_context(
        ui,
        state,
        main_layout,
        floating_layouts,
        style,
        ghost_title,
        &context,
    );
}

/// 带策略上下文的多 surface Overlay（主视口坐标系）。
pub fn draw_space_with_context(
    ui: &egui::Ui,
    state: &DragState,
    main_layout: &Layout,
    floating_layouts: &[(SurfaceId, Layout)],
    style: &EguiStyle,
    ghost_title: Option<&str>,
    context: &OverlayContext<'_>,
) {
    let style = style.sanitized();
    let hit = context.hit.sanitized();
    let env = PolicyEnv {
        style: &style,
        hit: &hit,
        ctx: context.policy_ctx(),
    };
    let painter = ui
        .ctx()
        .layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            egui::Id::unique("docking-egui-space-overlay"),
        ))
        .with_clip_rect(ui.clip_rect());
    let outline = Stroke::new(style.preview_stroke, style.drop_preview_outline);

    match state {
        DragState::DraggingTab {
            cursor,
            target,
            surface_target,
            ..
        }
        | DragState::DraggingLeaf {
            cursor,
            target,
            surface_target,
            ..
        } => {
            if let Some(surface_target) = surface_target {
                match surface_target {
                    SurfaceDropTarget::Main(target) => paint_target(
                        &painter,
                        *target,
                        main_layout,
                        context.main_tree,
                        &env,
                        outline,
                    ),
                    SurfaceDropTarget::Floating { surface, target } => {
                        if let Some((_, layout)) =
                            floating_layouts.iter().find(|(id, _)| *id == *surface)
                        {
                            paint_target(
                                &painter,
                                *target,
                                layout,
                                context.floating_tree(*surface),
                                &env,
                                outline,
                            );
                        }
                    }
                    SurfaceDropTarget::Float { at } => {
                        paint_preview(
                            &painter,
                            Rect::from_min_size(
                                egui::pos2(at.x, at.y),
                                to_egui_vec2(style.ghost_size),
                            ),
                            &style,
                            outline,
                        );
                        paint_hovered_compass_space(
                            &painter,
                            *at,
                            main_layout,
                            main_tree_of(context),
                            floating_layouts,
                            None,
                            context,
                            &env,
                        );
                    }
                }
            } else if let Some(target) = target {
                paint_target(
                    &painter,
                    *target,
                    main_layout,
                    main_tree_of(context),
                    &env,
                    outline,
                );
            }
            draw_ghost(&painter, *cursor, &style, ghost_title);
        }
        DragState::DraggingWindow {
            target: Some(surface_target),
            ..
        } => match surface_target {
            SurfaceDropTarget::Main(target) => paint_target(
                &painter,
                *target,
                main_layout,
                main_tree_of(context),
                &env,
                outline,
            ),
            SurfaceDropTarget::Floating { surface, target } => {
                if let Some((_, layout)) = floating_layouts.iter().find(|(id, _)| *id == *surface) {
                    paint_target(
                        &painter,
                        *target,
                        layout,
                        context.floating_tree(*surface),
                        &env,
                        outline,
                    );
                }
            }
            SurfaceDropTarget::Float { at } => {
                paint_preview(
                    &painter,
                    Rect::from_min_size(egui::pos2(at.x, at.y), to_egui_vec2(style.ghost_size)),
                    &style,
                    outline,
                );
            }
        },
        DragState::DraggingWindow {
            surface,
            cursor,
            target: None,
            ..
        } if context.window_dockable => {
            paint_hovered_compass_space(
                &painter,
                *cursor,
                main_layout,
                main_tree_of(context),
                floating_layouts,
                Some(*surface),
                context,
                &env,
            );
        }
        _ => {}
    }
}

fn main_tree_of<'a>(context: &'a OverlayContext<'a>) -> Option<&'a Tree> {
    context.main_tree
}

/// 在独立的 egui 子 viewport 内绘制该浮窗作为落点时的预览 / 罗盘与幽灵（兼容入口）。
pub fn draw_floating_target(
    ui: &egui::Ui,
    state: &DragState,
    surface: SurfaceId,
    layout: &Layout,
    style: &EguiStyle,
    global_pos: Vec2,
    ghost_title: Option<&str>,
) {
    let context = default_context(style);
    draw_floating_target_with_context(
        ui,
        state,
        surface,
        layout,
        style,
        global_pos,
        ghost_title,
        &context,
    );
}

/// 带策略上下文的浮窗目标 Overlay。
#[allow(clippy::too_many_arguments)]
pub fn draw_floating_target_with_context(
    ui: &egui::Ui,
    state: &DragState,
    surface: SurfaceId,
    layout: &Layout,
    style: &EguiStyle,
    global_pos: Vec2,
    ghost_title: Option<&str>,
    context: &OverlayContext<'_>,
) {
    draw_floating_target_with_global_scale(
        ui,
        state,
        surface,
        layout,
        style,
        global_pos,
        ghost_title,
        context,
        1.0,
    );
}

/// 带策略上下文与跨 DPI 比例换算的浮窗目标 Overlay。
///
/// `main_to_child_scale` 是主视口逻辑点 → 子视口逻辑点的比例
/// （`main_pixels_per_point / child_pixels_per_point`）；单视口 / 同 DPI 传 `1.0`。
#[allow(clippy::too_many_arguments)]
pub fn draw_floating_target_with_global_scale(
    ui: &egui::Ui,
    state: &DragState,
    surface: SurfaceId,
    layout: &Layout,
    style: &EguiStyle,
    global_pos: Vec2,
    ghost_title: Option<&str>,
    context: &OverlayContext<'_>,
    main_to_child_scale: f32,
) {
    let style = style.sanitized();
    let hit = context.hit.sanitized();
    let env = PolicyEnv {
        style: &style,
        hit: &hit,
        ctx: context.policy_ctx(),
    };
    let painter = ui.painter().with_clip_rect(ui.clip_rect());
    let outline = Stroke::new(style.preview_stroke, style.drop_preview_outline);
    let tree = context.floating_tree(surface);
    let scale = if main_to_child_scale.is_finite() && main_to_child_scale > 0.0 {
        main_to_child_scale
    } else {
        1.0
    };
    let global_to_local = |point: Vec2| {
        Vec2::new(
            (point.x - global_pos.x) * scale,
            (point.y - global_pos.y) * scale,
        )
    };

    match state {
        DragState::DraggingTab {
            cursor,
            surface_target:
                Some(SurfaceDropTarget::Floating {
                    surface: target_surface,
                    target,
                }),
            ..
        }
        | DragState::DraggingLeaf {
            cursor,
            surface_target:
                Some(SurfaceDropTarget::Floating {
                    surface: target_surface,
                    target,
                }),
            ..
        } if *target_surface == surface => {
            paint_target(&painter, *target, layout, tree, &env, outline);
            let local_cursor = global_to_local(*cursor);
            draw_ghost(&painter, local_cursor, &style, ghost_title);
        }
        DragState::DraggingTab {
            cursor,
            surface_target: Some(SurfaceDropTarget::Float { .. }),
            ..
        }
        | DragState::DraggingLeaf {
            cursor,
            surface_target: Some(SurfaceDropTarget::Float { .. }),
            ..
        } => {
            let local_cursor = global_to_local(*cursor);
            if layout.leaf_at(local_cursor).is_some() {
                paint_preview(
                    &painter,
                    Rect::from_min_size(
                        egui::pos2(local_cursor.x, local_cursor.y),
                        to_egui_vec2(style.ghost_size),
                    ),
                    &style,
                    outline,
                );
                paint_hovered_compass(&painter, local_cursor, layout, tree, &env);
                draw_ghost(&painter, local_cursor, &style, ghost_title);
            }
        }
        DragState::DraggingWindow {
            target:
                Some(SurfaceDropTarget::Floating {
                    surface: target_surface,
                    target,
                }),
            ..
        } if *target_surface == surface => {
            paint_target(&painter, *target, layout, tree, &env, outline);
        }
        DragState::DraggingWindow {
            surface: dragged,
            cursor,
            target: None,
            ..
        } if *dragged != surface && context.window_dockable => {
            let local_cursor = global_to_local(*cursor);
            paint_hovered_compass(&painter, local_cursor, layout, tree, &env);
        }
        _ => {}
    }
}

struct PolicyEnv<'a> {
    style: &'a EguiStyle,
    hit: &'a HitConfig,
    ctx: DragPolicyContext,
}

fn leaf_count(tree: Option<&Tree>) -> usize {
    tree.map(|tree| tree.iter_leaves().count()).unwrap_or(0)
}

fn paint_target(
    painter: &egui::Painter,
    target: DropTarget,
    layout: &Layout,
    tree: Option<&Tree>,
    env: &PolicyEnv<'_>,
    outline: Stroke,
) {
    let style = env.style;
    let hit = env.hit;
    let mode = hit.mode;
    match target {
        DropTarget::Append { leaf } => {
            if let Some(frame) = leaf_frame(layout, leaf) {
                paint_preview(painter, frame, style, outline);
                if mode == DropOverlayMode::Compass {
                    paint_root_compass(
                        painter,
                        frame_of_layout(layout),
                        style,
                        hit,
                        tree,
                        None,
                        &env.ctx,
                    );
                    paint_leaf_compass(
                        painter,
                        frame,
                        style,
                        hit,
                        Some(CompassOption::Center),
                        Some(leaf),
                        tree,
                        &env.ctx,
                    );
                }
            }
        }
        DropTarget::SplitOf { leaf, side } => {
            if let Some(frame) = leaf_frame(layout, leaf) {
                paint_preview(painter, split_preview(frame, side), style, outline);
                if mode == DropOverlayMode::Compass {
                    paint_root_compass(
                        painter,
                        frame_of_layout(layout),
                        style,
                        hit,
                        tree,
                        None,
                        &env.ctx,
                    );
                    paint_leaf_compass(
                        painter,
                        frame,
                        style,
                        hit,
                        Some(CompassOption::from_side(side)),
                        Some(leaf),
                        tree,
                        &env.ctx,
                    );
                }
            }
        }
        DropTarget::RootSplit { side } => {
            let surface_frame = frame_of_layout(layout);
            paint_preview(painter, split_preview(surface_frame, side), style, outline);
            if mode == DropOverlayMode::Compass {
                paint_root_compass(
                    painter,
                    surface_frame,
                    style,
                    hit,
                    tree,
                    Some(side),
                    &env.ctx,
                );
            }
        }
        DropTarget::Window { at } => {
            let rect = Rect::from_min_size(egui::pos2(at.x, at.y), to_egui_vec2(style.ghost_size));
            paint_preview(painter, rect, style, outline);
        }
    }
}

fn frame_of_layout(layout: &Layout) -> Rect {
    to_egui_rect(layout.viewport)
}

#[allow(clippy::too_many_arguments)]
fn paint_leaf_compass(
    painter: &egui::Painter,
    frame: Rect,
    style: &EguiStyle,
    hit: &HitConfig,
    active: Option<CompassOption>,
    leaf: Option<NodeId>,
    tree: Option<&Tree>,
    ctx: &DragPolicyContext,
) {
    let layout = compass_layout_with_metrics(frame, hit.compass_metrics());
    let outline = Stroke::new(style.preview_stroke, style.dock_compass_outline);
    let mut any_blocked = false;
    let mut allowed_count = 0usize;
    for option in CompassOption::ALL {
        if let (Some(leaf), Some(tree)) = (leaf, tree) {
            if !compass_option_allowed(option, leaf, tree, ctx) {
                any_blocked = true;
                continue;
            }
        }
        let rect = layout.rect(option);
        if rect.width() <= 0.0 || rect.height() <= 0.0 {
            continue;
        }
        allowed_count += 1;
        let fill = if active == Some(option) {
            style.dock_compass_hover_fill
        } else {
            style.dock_compass_fill
        };
        painter.rect_filled(rect, style.tab_corner_radius, fill);
        painter.rect_stroke(rect, style.tab_corner_radius, outline, StrokeKind::Inside);
        paint_compass_icon(painter, rect, option, style);
    }
    if let Some(active) = active {
        let rect = layout.rect(active);
        if rect.width() > 0.0 && rect.height() > 0.0 {
            paint_compass_label(
                painter,
                egui::pos2(rect.center().x, rect.bottom() + 3.0),
                Align2::CENTER_TOP,
                style.texts.compass_option(active),
                style,
            );
        }
    }
    if any_blocked {
        let hint = if allowed_count == 0 {
            style.texts.leaf_locked.as_str()
        } else {
            style.texts.compass_blocked.as_str()
        };
        paint_compass_label(
            painter,
            egui::pos2(frame.left() + 4.0, frame.top() + 4.0),
            Align2::LEFT_TOP,
            hint,
            style,
        );
    }
}

fn paint_root_compass(
    painter: &egui::Painter,
    surface_frame: Rect,
    style: &EguiStyle,
    hit: &HitConfig,
    tree: Option<&Tree>,
    active: Option<Side>,
    ctx: &DragPolicyContext,
) {
    if !hit.root_outer_compass || leaf_count(tree) < 2 {
        return;
    }
    let layout = root_layout_with_metrics_and_margin(
        surface_frame,
        hit.compass_metrics(),
        hit.compass_outer_margin,
    );
    let outline = Stroke::new(style.preview_stroke, style.dock_compass_outline);
    let mut any_blocked = false;
    for side in [Side::Top, Side::Bottom, Side::Left, Side::Right] {
        if !root_split_allowed(side, ctx) {
            any_blocked = true;
            continue;
        }
        let rect = layout.rect(side);
        if rect.width() <= 0.0 || rect.height() <= 0.0 {
            continue;
        }
        let fill = if active == Some(side) {
            style.dock_compass_hover_fill
        } else {
            style.dock_compass_fill
        };
        painter.rect_filled(rect, style.tab_corner_radius, fill);
        painter.rect_stroke(rect, style.tab_corner_radius, outline, StrokeKind::Inside);
        let option = CompassOption::from_side(side);
        paint_compass_icon(painter, rect, option, style);
        if active == Some(side) {
            paint_compass_label(
                painter,
                egui::pos2(rect.center().x, rect.bottom() + 3.0),
                Align2::CENTER_TOP,
                &style.texts.compass_root_split,
                style,
            );
        }
    }
    if any_blocked {
        paint_compass_label(
            painter,
            egui::pos2(surface_frame.left() + 4.0, surface_frame.top() + 4.0),
            Align2::LEFT_TOP,
            &style.texts.compass_blocked,
            style,
        );
    }
}

/// 在罗盘按钮下方 / 叶子角落绘制本地化提示文案。
fn paint_compass_label(
    painter: &egui::Painter,
    pos: egui::Pos2,
    align: Align2,
    label: &str,
    style: &EguiStyle,
) {
    if label.is_empty() {
        return;
    }
    painter.text(pos, align, label, style.font_id(), style.tab_active_text);
}

fn paint_hovered_compass(
    painter: &egui::Painter,
    point: Vec2,
    layout: &Layout,
    tree: Option<&Tree>,
    env: &PolicyEnv<'_>,
) {
    if env.hit.mode != DropOverlayMode::Compass {
        return;
    }
    let Some(leaf) = layout.leaf_at(point) else {
        return;
    };
    if let Some(frame) = leaf_frame(layout, leaf) {
        paint_root_compass(
            painter,
            frame_of_layout(layout),
            env.style,
            env.hit,
            tree,
            None,
            &env.ctx,
        );
        paint_leaf_compass(
            painter,
            frame,
            env.style,
            env.hit,
            None,
            Some(leaf),
            tree,
            &env.ctx,
        );
    }
}

#[allow(clippy::too_many_arguments)]
fn paint_hovered_compass_space(
    painter: &egui::Painter,
    point: Vec2,
    main_layout: &Layout,
    main_tree: Option<&Tree>,
    floating_layouts: &[(SurfaceId, Layout)],
    exclude: Option<SurfaceId>,
    context: &OverlayContext<'_>,
    env: &PolicyEnv<'_>,
) {
    if env.hit.mode != DropOverlayMode::Compass {
        return;
    }
    // 浮窗优先（高窗覆盖低窗）；拖动浮窗时跳过源浮窗自身。
    for (surface, layout) in floating_layouts {
        if exclude == Some(*surface) {
            continue;
        }
        if layout.leaf_at(point).is_some() {
            paint_hovered_compass(painter, point, layout, context.floating_tree(*surface), env);
            return;
        }
    }
    paint_hovered_compass(painter, point, main_layout, main_tree, env);
}

/// 指示器内的方向图标：中心为「+」，四向为指向该侧的箭头。
fn paint_compass_icon(
    painter: &egui::Painter,
    rect: Rect,
    option: CompassOption,
    style: &EguiStyle,
) {
    let width = if style.close_button_stroke > 0.0 {
        style.close_button_stroke
    } else {
        1.0
    };
    let stroke = Stroke::new(width, style.dock_compass_icon);
    let center = rect.center();
    let radius = rect.width().min(rect.height()) * 0.24;
    if radius <= 0.0 {
        return;
    }
    match option {
        CompassOption::Center => {
            painter.line_segment(
                [
                    egui::pos2(center.x - radius, center.y),
                    egui::pos2(center.x + radius, center.y),
                ],
                stroke,
            );
            painter.line_segment(
                [
                    egui::pos2(center.x, center.y - radius),
                    egui::pos2(center.x, center.y + radius),
                ],
                stroke,
            );
        }
        CompassOption::Top | CompassOption::Bottom => {
            let sign = if option == CompassOption::Top {
                -1.0
            } else {
                1.0
            };
            let tip = egui::pos2(center.x, center.y + sign * radius);
            let tail = egui::pos2(center.x, center.y - sign * radius);
            painter.line_segment([tail, tip], stroke);
            let wing = radius * 0.75;
            let back = center.y - sign * radius * 0.25;
            painter.line_segment([egui::pos2(center.x - wing, back), tip], stroke);
            painter.line_segment([egui::pos2(center.x + wing, back), tip], stroke);
        }
        CompassOption::Left | CompassOption::Right => {
            let sign = if option == CompassOption::Left {
                -1.0
            } else {
                1.0
            };
            let tip = egui::pos2(center.x + sign * radius, center.y);
            let tail = egui::pos2(center.x - sign * radius, center.y);
            painter.line_segment([tail, tip], stroke);
            let wing = radius * 0.75;
            let back = center.x - sign * radius * 0.25;
            painter.line_segment([egui::pos2(back, center.y - wing), tip], stroke);
            painter.line_segment([egui::pos2(back, center.y + wing), tip], stroke);
        }
    }
}

/// 跟随指针的 tab / 整叶幽灵。
fn draw_ghost(painter: &egui::Painter, cursor: Vec2, style: &EguiStyle, ghost_title: Option<&str>) {
    let ghost = Rect::from_min_size(
        egui::pos2(cursor.x + style.tab_padding, cursor.y + style.tab_padding),
        egui::vec2(
            style.tab_min_width.max(style.close_button_size * 4.0),
            style.tab_bar_height,
        ),
    );
    painter.rect(
        ghost,
        style.tab_corner_radius,
        style.ghost_fill,
        Stroke::new(style.preview_stroke, style.ghost_outline),
        StrokeKind::Inside,
    );
    if let Some(title) = ghost_title {
        painter.with_clip_rect(ghost).text(
            egui::pos2(ghost.left() + style.tab_padding, ghost.center().y),
            Align2::LEFT_CENTER,
            title,
            style.font_id(),
            style.tab_active_text,
        );
    }
}

/// 叶子的完整占位：内容区与顶部 tab 条的并集。
fn leaf_frame(layout: &Layout, leaf: NodeId) -> Option<Rect> {
    match (layout.rect_of(leaf), layout.tab_bar_of(leaf)) {
        (Some(content), Some(bar)) => Some(to_egui_rect(content).union(to_egui_rect(bar))),
        (Some(content), None) => Some(to_egui_rect(content)),
        (None, Some(bar)) => Some(to_egui_rect(bar)),
        (None, None) => None,
    }
}

/// 落点所在的半边矩形：拆分预览画在叶子的一半上。
fn split_preview(frame: Rect, side: Side) -> Rect {
    let center = frame.center();
    match side {
        Side::Top => Rect::from_min_max(frame.min, egui::pos2(frame.right(), center.y)),
        Side::Bottom => Rect::from_min_max(egui::pos2(frame.left(), center.y), frame.max),
        Side::Left => Rect::from_min_max(frame.min, egui::pos2(center.x, frame.bottom())),
        Side::Right => Rect::from_min_max(egui::pos2(center.x, frame.top()), frame.max),
    }
}

/// 半透明填充 + 描边；零尺寸矩形直接跳过。
fn paint_preview(painter: &egui::Painter, rect: Rect, style: &EguiStyle, outline: Stroke) {
    if rect.width() <= 0.0 || rect.height() <= 0.0 {
        return;
    }
    painter.rect_filled(rect, style.tab_corner_radius, style.drop_preview_fill);
    painter.rect_stroke(rect, style.tab_corner_radius, outline, StrokeKind::Inside);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_preview_is_the_matching_half() {
        let frame = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(100.0, 50.0));
        assert_eq!(
            split_preview(frame, Side::Left),
            Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(50.0, 50.0))
        );
        assert_eq!(
            split_preview(frame, Side::Bottom),
            Rect::from_min_max(egui::pos2(0.0, 25.0), egui::pos2(100.0, 50.0))
        );
    }

    #[test]
    fn leaf_frame_is_content_union_tab_bar() {
        use docking_core::{Style, TabId, Tree};

        let tree = Tree::new_with_leaf(vec![TabId::mint()]).expect("leaf");
        let viewport = docking_core::Rect::from_min_max(
            docking_core::Vec2::ZERO,
            docking_core::Vec2::new(320.0, 200.0),
        );
        let layout = docking_core::project(&tree, viewport, &Style::default());
        let leaf = tree.root().expect("root");
        let frame = leaf_frame(&layout, leaf).expect("frame");
        assert_eq!(frame.width(), 320.0);
        assert_eq!(frame.height(), 200.0);
    }

    #[test]
    fn compass_option_matches_drop_target() {
        use docking_core::{TabId, Tree};

        let tree = Tree::new_with_leaf(vec![TabId::mint()]).expect("leaf");
        let leaf = tree.root().expect("root");
        assert_eq!(
            CompassOption::from_target(DropTarget::Append { leaf }),
            Some(CompassOption::Center)
        );
        for side in [Side::Top, Side::Bottom, Side::Left, Side::Right] {
            let option = CompassOption::from_target(DropTarget::SplitOf { leaf, side })
                .expect("split option");
            assert_eq!(option.side(), Some(side));
        }
        assert_eq!(
            CompassOption::from_target(DropTarget::Window { at: Vec2::ZERO }),
            None
        );
        assert_eq!(
            CompassOption::from_target(DropTarget::RootSplit { side: Side::Top }),
            None
        );
    }

    #[test]
    fn compass_layout_is_centered_inside_frame_and_orderable() {
        let style = EguiStyle::default();
        let frame = Rect::from_min_max(egui::pos2(100.0, 100.0), egui::pos2(300.0, 240.0));
        let layout = compass_layout(frame, &style);
        assert_eq!(layout.center.center(), frame.center());
        for option in CompassOption::ALL {
            let rect = layout.rect(option);
            assert!(
                frame.contains_rect(rect),
                "{option:?} 必须落在叶子内: {rect:?} vs {frame:?}"
            );
            assert_eq!(layout.option_at(rect.center()), Some(option));
        }
        assert!(layout.top.bottom() < layout.center.top());
        assert!(layout.bottom.top() > layout.center.bottom());
        assert!(layout.left.right() < layout.center.left());
        assert!(layout.right.left() > layout.center.right());
    }

    #[test]
    fn tiny_leaf_compass_does_not_overflow() {
        let style = EguiStyle::default();
        let frame = Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(2.0, 2.0));
        let layout = compass_layout(frame, &style);
        for option in CompassOption::ALL {
            let rect = layout.rect(option);
            assert!(rect.width() <= 0.0 || frame.contains_rect(rect));
        }
    }
}
