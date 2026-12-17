//! 只读渲染：把 [`docking_core::Layout`] 投影画成叶子面板、tab 条、内容区与分隔条。
//!
//! 约束（与父工单一致）：
//!
//! - 几何只来自 `Layout`（[`Layout::rect_of`] / [`Layout::tab_bar_of`] /
//!   [`Layout::separators`]），本模块**不重算**节点几何，也不把矩形写回树；
//! - 结构修改只以 [`Command`] 数据返回（本模块只有关闭按钮会直接产出命令），
//!   渲染阶段不调用任何 `&mut Tree` 方法；
//! - 所有控件 `egui::Id` 都由 `(surface_seed, NodeId, TabId)` 派生（见
//!   [`tab_widget_id`] / [`close_widget_id`]），代际复用同一槽位时不会串味。
//!
//! 渲染同时收集一份 [`HitMap`]：adapter 用它把指针位置翻译成
//! [`docking_interaction::PointerHit`]，状态机只认这份命中结果。

use docking_core::{Axis, Layout, Node, NodeId, TabId, Tree};
use docking_interaction::{Command, PointerHit};
use egui::{Align2, CornerRadius, CursorIcon, Id, Rect, Sense, Stroke, UiBuilder};

use crate::convert::to_egui_rect;
use crate::style::EguiStyle;
use crate::viewer::TabViewer;

/// 一个 tab 标题命中区。
#[derive(Clone, Copy, Debug)]
pub struct TabHit {
    /// tab 所属叶子。
    pub leaf: NodeId,
    /// tab id。
    pub tab: TabId,
    /// 命中区（egui 坐标）。
    pub rect: Rect,
    /// 该 tab 控件的 `egui::Id`。
    pub id: Id,
}

/// 一条分隔条的可抓取热区。
#[derive(Clone, Copy, Debug)]
pub struct SeparatorZone {
    /// 拥有分隔条的 split 节点。
    pub split: NodeId,
    /// 分隔条位于第 `index` 与 `index + 1` 个孩子之间。
    pub index: usize,
    /// 可抓取热区（已包含样式里的额外扩展，egui 坐标）。
    pub rect: Rect,
    /// split 的分割方向，决定可抓取方向与光标。
    pub axis: Axis,
}

/// 一个叶子内容区的命中区。
#[derive(Clone, Copy, Debug)]
pub struct ContentHit {
    /// 内容区所属叶子。
    pub leaf: NodeId,
    /// 内容区矩形（已切掉顶部 tab 条）。
    pub rect: Rect,
}

/// 叶子 tab 条右侧的整叶拖动手柄 / 空白区命中区。
#[derive(Clone, Copy, Debug)]
pub struct LeafHandleHit {
    /// 手柄所属叶子。
    pub leaf: NodeId,
    /// 手柄矩形（egui 坐标）。
    pub rect: Rect,
}

/// 一帧收集到的命中区，按「关闭按钮 → tab → 整叶手柄 → 分隔条 → 内容区」查询。
#[derive(Clone, Debug, Default)]
pub struct HitMap {
    tabs: Vec<TabHit>,
    close_buttons: Vec<TabHit>,
    leaf_handles: Vec<LeafHandleHit>,
    separators: Vec<SeparatorZone>,
    contents: Vec<ContentHit>,
}

impl HitMap {
    /// 全部 tab 命中区。
    pub fn tabs(&self) -> &[TabHit] {
        &self.tabs
    }

    /// 全部关闭按钮命中区。
    pub fn close_buttons(&self) -> &[TabHit] {
        &self.close_buttons
    }

    /// 全部整叶拖动手柄命中区。
    pub fn leaf_handles(&self) -> &[LeafHandleHit] {
        &self.leaf_handles
    }

    /// 全部分隔条热区。
    pub fn separators(&self) -> &[SeparatorZone] {
        &self.separators
    }

    /// 全部内容区命中区。
    pub fn contents(&self) -> &[ContentHit] {
        &self.contents
    }

    /// 指针位置上的可交互目标。
    ///
    /// 关闭按钮优先于 tab（点在关闭按钮上不应起拖）；分隔条优先于内容区。
    /// 返回 [`PointerHit::None`] 表示这一帧没有可交给状态机的目标。
    pub fn pointer_hit(&self, at: docking_core::Vec2) -> PointerHit {
        let point = egui::pos2(at.x, at.y);
        if self
            .close_buttons
            .iter()
            .any(|hit| hit.rect.contains(point))
        {
            return PointerHit::None;
        }
        if let Some(hit) = self.tabs.iter().find(|hit| hit.rect.contains(point)) {
            return PointerHit::Tab {
                leaf: hit.leaf,
                tab: hit.tab,
            };
        }
        if let Some(handle) = self
            .leaf_handles
            .iter()
            .find(|hit| hit.rect.contains(point))
        {
            return PointerHit::LeafDragHandle { leaf: handle.leaf };
        }
        if let Some(zone) = self
            .separators
            .iter()
            .find(|zone| zone.rect.contains(point))
        {
            return PointerHit::Separator {
                split: zone.split,
                index: zone.index,
            };
        }
        if let Some(hit) = self.contents.iter().find(|hit| hit.rect.contains(point)) {
            return PointerHit::Content { leaf: hit.leaf };
        }
        PointerHit::None
    }

    /// 指针位置上的关闭按钮。
    pub fn close_at(&self, at: docking_core::Vec2) -> Option<&TabHit> {
        let point = egui::pos2(at.x, at.y);
        self.close_buttons
            .iter()
            .find(|hit| hit.rect.contains(point))
    }
}

/// 一帧渲染的结果。
#[derive(Clone, Debug, Default)]
pub struct RenderOutput {
    /// 本帧命中区，交给 adapter 做输入采集。
    pub hits: HitMap,
    /// 渲染期直接产生的命令（目前只有关闭按钮点击）。
    ///
    /// 渲染不执行它们：adapter 会把它们和状态机产出的命令按顺序交给上层。
    pub commands: Vec<Command>,
}

/// tab 标题命中区的控件 id。
///
/// 由 `(surface_seed, NodeId, TabId)` 派生：不同 surface 用不同种子，同一槽位
/// 被代际复用后 `NodeId` 变化，id 也随之变化。
pub fn tab_widget_id(surface_seed: u64, leaf: NodeId, tab: TabId) -> Id {
    Id::unique((
        surface_seed,
        leaf.index(),
        leaf.generation(),
        tab.index(),
        tab.generation(),
        "tab",
    ))
}

/// tab 关闭按钮的控件 id，派生规则与 [`tab_widget_id`] 一致。
pub fn close_widget_id(surface_seed: u64, leaf: NodeId, tab: TabId) -> Id {
    Id::unique((
        surface_seed,
        leaf.index(),
        leaf.generation(),
        tab.index(),
        tab.generation(),
        "close",
    ))
}

/// 渲染一帧布局。
///
/// `layout` 必须与 `tree` 来自同一份快照（`layout.revision == tree.revision`）；
/// 函数只读两者。`ui` 的 `clip_rect` 会作为最外层裁剪，内容区再叠加自己的裁剪。
pub fn render(
    ui: &mut egui::Ui,
    tree: &Tree,
    layout: &Layout,
    style: &EguiStyle,
    viewer: &mut impl TabViewer,
    surface_seed: u64,
) -> RenderOutput {
    let style = style.sanitized();
    let mut output = RenderOutput::default();
    let hover_pos = ui.ctx().pointer_hover_pos();

    for (leaf, node) in tree.iter_leaves() {
        let Node::Leaf { tabs, .. } = node else {
            continue;
        };
        let (Some(content), Some(bar)) = (layout.rect_of(leaf), layout.tab_bar_of(leaf)) else {
            continue;
        };
        let content = to_egui_rect(content);
        let bar = to_egui_rect(bar);
        let frame = bar.union(content);

        let painter = ui.painter().with_clip_rect(ui.clip_rect().intersect(frame));
        // 面板背景：盖住 tab 条 + 内容区，降级出的零尺寸矩形不会画出任何东西。
        painter.rect_filled(frame, CornerRadius::ZERO, style.content_fill);
        painter.rect_filled(bar, CornerRadius::ZERO, style.tab_bar_fill);

        let active = tree.active_tab(leaf);
        let handle_min = style.leaf_drag_handle_min_width.min(bar.width().max(0.0));
        let tab_area = Rect::from_min_max(
            bar.min,
            egui::pos2((bar.right() - handle_min).max(bar.left()), bar.bottom()),
        );
        let slot_width = tab_slot_width(tab_area.width(), tabs.len(), &style);
        let mut left = bar.left();

        for tab in tabs {
            let raw_slot = Rect::from_min_size(
                egui::pos2(left, bar.top()),
                egui::vec2(slot_width, bar.height()),
            );
            let slot = raw_slot.intersect(tab_area);
            left += slot_width;
            if slot.width() <= 0.0 || slot.height() <= 0.0 {
                break;
            }

            let id = tab_widget_id(surface_seed, leaf, *tab);
            let is_active = active == Some(*tab);
            let hovered = hover_pos.is_some_and(|pos| slot.contains(pos));
            let fill = if is_active {
                style.tab_active_fill
            } else if hovered {
                style.tab_hover_fill
            } else {
                style.tab_fill
            };
            painter.rect_filled(slot, style.tab_corner_radius, fill);

            let closable = viewer.closable(*tab);
            let text_right = if closable {
                slot.right() - style.tab_padding - style.close_button_size - style.close_button_gap
            } else {
                slot.right() - style.tab_padding
            };
            let text_rect = Rect::from_min_max(
                egui::pos2(slot.left() + style.tab_padding, slot.top()),
                egui::pos2(text_right.max(slot.left()), slot.bottom()),
            );
            let title = viewer.title(*tab);
            painter.with_clip_rect(text_rect).text(
                egui::pos2(text_rect.left(), text_rect.center().y),
                Align2::LEFT_CENTER,
                title,
                style.font_id(),
                if is_active {
                    style.tab_active_text
                } else {
                    style.tab_text
                },
            );

            // 注册 tab 控件：id 稳定，点击与拖拽由状态机统一处理，这里只占位。
            let _ = ui.interact(slot, id, Sense::click());
            output.hits.tabs.push(TabHit {
                leaf,
                tab: *tab,
                rect: slot,
                id,
            });

            if hovered {
                ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
            }
            if closable {
                paint_close_button(
                    ui,
                    &painter,
                    &style,
                    hover_pos,
                    surface_seed,
                    leaf,
                    *tab,
                    slot,
                    &mut output,
                );
            }
        }

        // 整叶拖动手柄：tab 条右侧空白区；Tab 占满时仍预留最小手柄宽度。
        let handle_left = left.min(tab_area.right()).max(bar.left());
        let handle_rect = Rect::from_min_max(
            egui::pos2(handle_left, bar.top()),
            egui::pos2(bar.right(), bar.bottom()),
        );
        if handle_rect.width() > 0.0 && handle_rect.height() > 0.0 {
            let hovered = hover_pos.is_some_and(|pos| handle_rect.contains(pos));
            if hovered {
                painter.rect_filled(handle_rect, style.tab_corner_radius, style.tab_hover_fill);
                ui.ctx().set_cursor_icon(CursorIcon::Grab);
            }
            paint_leaf_grip(&painter, handle_rect, &style);
            output.hits.leaf_handles.push(LeafHandleHit {
                leaf,
                rect: handle_rect,
            });
        }

        if content.width() > 0.0 && content.height() > 0.0 {
            painter.rect_filled(content, CornerRadius::ZERO, style.content_fill);
            if let Some(active_tab) = active {
                let mut child = ui.new_child(
                    UiBuilder::new()
                        .max_rect(content)
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                );
                child.set_clip_rect(content.intersect(ui.clip_rect()));
                viewer.ui(&mut child, active_tab);
            }
            output.hits.contents.push(ContentHit {
                leaf,
                rect: content,
            });
        }
    }

    for separator in layout.separators() {
        let Some(Node::Split { axis, .. }) = tree.node(separator.split) else {
            continue;
        };
        let rect = to_egui_rect(separator.rect);
        let zone = rect
            .expand(style.separator_grab_margin)
            .intersect(ui.clip_rect());
        let hovered = hover_pos.is_some_and(|pos| zone.contains(pos));
        ui.painter().rect_filled(
            rect,
            CornerRadius::ZERO,
            if hovered {
                style.separator_hover_fill
            } else {
                style.separator_fill
            },
        );
        if hovered {
            ui.ctx().set_cursor_icon(match axis {
                Axis::Horizontal => CursorIcon::ResizeHorizontal,
                Axis::Vertical => CursorIcon::ResizeVertical,
            });
        }
        output.hits.separators.push(SeparatorZone {
            split: separator.split,
            index: separator.index,
            rect: zone,
            axis: *axis,
        });
    }

    output
}

/// 画关闭按钮：悬停底色、叉号，并在点击时产出一条 [`Command::Close`]。
#[allow(clippy::too_many_arguments)]
fn paint_close_button(
    ui: &egui::Ui,
    painter: &egui::Painter,
    style: &EguiStyle,
    hover_pos: Option<egui::Pos2>,
    surface_seed: u64,
    leaf: NodeId,
    tab: TabId,
    slot: Rect,
    output: &mut RenderOutput,
) {
    let size = style
        .close_button_size
        .min(slot.height())
        .min(slot.width() * 0.5);
    if size <= 0.0 {
        return;
    }
    let center = egui::pos2(
        slot.right() - style.close_button_gap - size * 0.5,
        slot.center().y,
    );
    let rect = Rect::from_center_size(center, egui::vec2(size, size));
    let id = close_widget_id(surface_seed, leaf, tab);
    let response = ui
        .interact(rect, id, Sense::click())
        .on_hover_text(style.texts.close_tab.as_str());
    let hovered = hover_pos.is_some_and(|pos| rect.contains(pos));
    if hovered {
        painter.rect_filled(rect, style.tab_corner_radius, style.close_hover_fill);
    }
    let stroke = Stroke::new(style.close_button_stroke, style.close_button);
    let inset = size * 0.3;
    painter.line_segment(
        [
            egui::pos2(rect.left() + inset, rect.top() + inset),
            egui::pos2(rect.right() - inset, rect.bottom() - inset),
        ],
        stroke,
    );
    painter.line_segment(
        [
            egui::pos2(rect.left() + inset, rect.bottom() - inset),
            egui::pos2(rect.right() - inset, rect.top() + inset),
        ],
        stroke,
    );
    output.hits.close_buttons.push(TabHit {
        leaf,
        tab,
        rect,
        id,
    });
    if response.clicked() {
        output.commands.push(Command::Close { tab });
    }
}

/// 整叶手柄上的抓取提示（两列短竖点）。
fn paint_leaf_grip(painter: &egui::Painter, rect: Rect, style: &EguiStyle) {
    let center = rect.center();
    if rect.width() < 6.0 || rect.height() < 8.0 {
        return;
    }
    let stroke = Stroke::new(style.close_button_stroke.max(1.0), style.tab_text);
    let gap = (rect.width().min(12.0)) * 0.18;
    for dx in [-gap, gap] {
        for index in [-1.0_f32, 0.0, 1.0] {
            let y = center.y + index * (rect.height() * 0.16);
            painter.line_segment(
                [
                    egui::pos2(center.x + dx, y - 1.0),
                    egui::pos2(center.x + dx, y + 1.0),
                ],
                stroke,
            );
        }
    }
}

/// 单个 tab 的宽度：先按数量均分，再夹到样式允许的区间。
fn tab_slot_width(available: f32, count: usize, style: &EguiStyle) -> f32 {
    let available = available.max(0.0);
    let ideal = available / count.max(1) as f32;
    let lower = style.tab_min_width.min(available);
    let upper = style.tab_max_width.max(lower).min(available);
    ideal.clamp(lower, upper)
}
