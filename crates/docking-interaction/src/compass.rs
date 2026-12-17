//! 停靠罗盘的纯几何与落点映射：`docking-interaction` 只算矩形与命中语义，
//! `docking-egui` 只负责把它们画成 egui 形状。
//!
//! 5 个可选方向选项围绕目标叶子中心排布：中心并入、上 / 下 / 左 / 右拆分。
//! 罗盘指示器矩形本身参与 [`mod@crate::hit_test`] 的落点判定——指针落在某个
//! 指示器矩形内时直接得到它对应的 [`DropTarget`]，因此「悬停指示器」与
//! 「实际落点 / 高亮 / 预览」共用同一份几何，不会出现两套判定。

use docking_core::{Layout, NodeId, Rect, Vec2};

use crate::hit_test::{DropTarget, Side};

/// 停靠罗盘单个方向指示器的默认边长（逻辑点）。
pub const DEFAULT_COMPASS_BUTTON_SIZE: f32 = 22.0;
/// 停靠罗盘相邻指示器的默认间距（逻辑点）。
pub const DEFAULT_COMPASS_GAP: f32 = 4.0;
/// 根外缘 4 键与目标 surface 外缘的默认内缩距离（逻辑点）。
pub const DEFAULT_COMPASS_OUTER_MARGIN: f32 = 12.0;

/// 停靠罗盘上的一个方向选项。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompassOption {
    /// 并入目标叶子（追加到 tab 组末尾）。
    Center,
    /// 在目标叶子上方拆分。
    Top,
    /// 在目标叶子下方拆分。
    Bottom,
    /// 在目标叶子左侧拆分。
    Left,
    /// 在目标叶子右侧拆分。
    Right,
}

impl CompassOption {
    /// 全部 5 个选项（绘制与测试的固定顺序）。
    pub const ALL: [CompassOption; 5] = [
        CompassOption::Top,
        CompassOption::Bottom,
        CompassOption::Left,
        CompassOption::Right,
        CompassOption::Center,
    ];

    /// 从落点推导对应选项；`Window` 不是叶子内落点，返回 `None`。
    pub fn from_target(target: DropTarget) -> Option<Self> {
        match target {
            DropTarget::Append { .. } => Some(CompassOption::Center),
            DropTarget::SplitOf { side, .. } => Some(Self::from_side(side)),
            DropTarget::RootSplit { .. } | DropTarget::Window { .. } => None,
        }
    }

    /// 从分裂边映射到罗盘方向选项。
    pub fn from_side(side: Side) -> Self {
        match side {
            Side::Top => CompassOption::Top,
            Side::Bottom => CompassOption::Bottom,
            Side::Left => CompassOption::Left,
            Side::Right => CompassOption::Right,
        }
    }

    /// 该选项对应的分裂边；中心并入返回 `None`。
    pub fn side(self) -> Option<Side> {
        match self {
            CompassOption::Center => None,
            CompassOption::Top => Some(Side::Top),
            CompassOption::Bottom => Some(Side::Bottom),
            CompassOption::Left => Some(Side::Left),
            CompassOption::Right => Some(Side::Right),
        }
    }

    /// 该选项落在叶子 `leaf` 上的落点。
    pub fn drop_target(self, leaf: NodeId) -> DropTarget {
        match self.side() {
            None => DropTarget::Append { leaf },
            Some(side) => DropTarget::SplitOf { leaf, side },
        }
    }
}

/// 停靠罗盘的尺寸配置（逻辑点）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CompassMetrics {
    /// 单个指示器边长。
    pub button_size: f32,
    /// 相邻指示器间距。
    pub gap: f32,
}

impl Default for CompassMetrics {
    fn default() -> Self {
        Self {
            button_size: DEFAULT_COMPASS_BUTTON_SIZE,
            gap: DEFAULT_COMPASS_GAP,
        }
    }
}

impl CompassMetrics {
    /// 构造并收敛非法值（负数与非有限值按 0 处理）。
    pub fn new(button_size: f32, gap: f32) -> Self {
        Self { button_size, gap }.sanitized()
    }

    /// 把负数与非有限值收敛为 0。
    pub fn sanitized(self) -> Self {
        fn clean(value: f32) -> f32 {
            if value.is_finite() && value > 0.0 {
                value
            } else {
                0.0
            }
        }
        Self {
            button_size: clean(self.button_size),
            gap: clean(self.gap),
        }
    }
}

/// 目标叶子框内 5 个罗盘指示器的矩形（核心逻辑坐标）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CompassGeometry {
    /// 中心选项。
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

impl CompassGeometry {
    /// 取某个选项的指示器矩形。
    pub fn rect(&self, option: CompassOption) -> Rect {
        match option {
            CompassOption::Center => self.center,
            CompassOption::Top => self.top,
            CompassOption::Bottom => self.bottom,
            CompassOption::Left => self.left,
            CompassOption::Right => self.right,
        }
    }

    /// 指针位置命中的罗盘选项；零尺寸指示器不参与命中。
    pub fn option_at(&self, point: Vec2) -> Option<CompassOption> {
        let point = point.finite();
        CompassOption::ALL.into_iter().find(|option| {
            let rect = self.rect(*option);
            rect.width() > 0.0 && rect.height() > 0.0 && rect.contains(point)
        })
    }
}

/// 目标叶子的完整占位：内容区与顶部 tab 条的并集（与 Overlay 绘制一致）。
pub fn leaf_frame(layout: &Layout, leaf: NodeId) -> Option<Rect> {
    match (layout.rect_of(leaf), layout.tab_bar_of(leaf)) {
        (Some(content), Some(bar)) => Some(union(content, bar)),
        (Some(content), None) => Some(content),
        (None, Some(bar)) => Some(bar),
        (None, None) => None,
    }
}

/// 计算 `frame` 内的 5 个罗盘指示器矩形。
pub fn compass_geometry(frame: Rect, metrics: CompassMetrics) -> CompassGeometry {
    let metrics = metrics.sanitized();
    let width = frame.width().max(0.0);
    let height = frame.height().max(0.0);
    let center = Vec2::new(
        (frame.min.x + frame.max.x) * 0.5,
        (frame.min.y + frame.max.y) * 0.5,
    );
    let raw = metrics
        .button_size
        .min(width / 3.0)
        .min(height / 3.0)
        .max(0.0);
    // 被叶子压缩时略缩一点，避免浮点边界误差把最外缘按钮判到叶子外。
    let size = if raw < metrics.button_size {
        raw * 0.99
    } else {
        raw
    };
    if size <= 0.0 {
        let empty = Rect::from_origin_size(center, Vec2::ZERO);
        return CompassGeometry {
            center: empty,
            top: empty,
            bottom: empty,
            left: empty,
            right: empty,
        };
    }
    // 4 个方向按钮与中心按钮一起构成 3x3 十字；间距按剩余空间的一半封顶，
    // 保证最外缘按钮仍留在叶子矩形内。
    let max_gap = (width * 0.5 - size * 1.5)
        .min(height * 0.5 - size * 1.5)
        .max(0.0)
        * 0.5;
    let gap = metrics.gap.min(max_gap);
    let offset = size + gap;
    let half = size * 0.5;
    let centered = Rect::from_min_max(
        Vec2::new(center.x - half, center.y - half),
        Vec2::new(center.x + half, center.y + half),
    );
    let shifted = |dx: f32, dy: f32| {
        Rect::from_min_max(
            Vec2::new(centered.min.x + dx, centered.min.y + dy),
            Vec2::new(centered.max.x + dx, centered.max.y + dy),
        )
    };
    CompassGeometry {
        center: centered,
        top: shifted(0.0, -offset),
        bottom: shifted(0.0, offset),
        left: shifted(-offset, 0.0),
        right: shifted(offset, 0.0),
    }
}

/// 指针在目标叶子罗盘上命中的落点；不在任何指示器上时返回 `None`。
///
/// 这是指示器矩形参与落点判定的单一入口：[`crate::hit_test::hit_test_with_compass`]
/// 在常规边缘带判定之前调用它，Overlay 用同一份 [`compass_geometry`] 绘制高亮。
pub fn compass_drop_target(
    point: Vec2,
    layout: &Layout,
    leaf: NodeId,
    metrics: CompassMetrics,
) -> Option<DropTarget> {
    let frame = leaf_frame(layout, leaf)?;
    let option = compass_geometry(frame, metrics).option_at(point)?;
    Some(option.drop_target(leaf))
}

/// 目标 surface 外缘的 4 个根拆分指示器矩形（核心逻辑坐标）。
///
/// 当目标 surface 叶子数 `>= 2` 且 `HitConfig::root_outer_compass == true` 时显示，
/// 四键贴靠 surface 外缘并居中排布，与叶子罗盘共用按钮尺寸 / 间距参数。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RootCompassGeometry {
    /// 根上缘拆分键。
    pub top: Rect,
    /// 根下缘拆分键。
    pub bottom: Rect,
    /// 根左缘拆分键。
    pub left: Rect,
    /// 根右缘拆分键。
    pub right: Rect,
}

impl RootCompassGeometry {
    /// 取某个方向的根外缘指示器矩形。
    pub fn rect(&self, side: Side) -> Rect {
        match side {
            Side::Top => self.top,
            Side::Bottom => self.bottom,
            Side::Left => self.left,
            Side::Right => self.right,
        }
    }

    /// 指针命中的根外缘方向；零尺寸指示器不参与命中。
    pub fn side_at(&self, point: Vec2) -> Option<Side> {
        let point = point.finite();
        [Side::Top, Side::Bottom, Side::Left, Side::Right]
            .into_iter()
            .find(|side| {
                let rect = self.rect(*side);
                rect.width() > 0.0 && rect.height() > 0.0 && rect.contains(point)
            })
    }
}

/// 计算 `frame` 四边外缘的 4 个根拆分指示器矩形。
pub fn root_compass_geometry(
    frame: Rect,
    metrics: CompassMetrics,
    outer_margin: f32,
) -> RootCompassGeometry {
    let metrics = metrics.sanitized();
    let width = frame.width().max(0.0);
    let height = frame.height().max(0.0);
    let center = Vec2::new(
        (frame.min.x + frame.max.x) * 0.5,
        (frame.min.y + frame.max.y) * 0.5,
    );
    let raw = metrics
        .button_size
        .min(width / 3.0)
        .min(height / 3.0)
        .max(0.0);
    let size = if raw < metrics.button_size {
        raw * 0.99
    } else {
        raw
    };
    if size <= 0.0 {
        let empty = Rect::from_origin_size(center, Vec2::ZERO);
        return RootCompassGeometry {
            top: empty,
            bottom: empty,
            left: empty,
            right: empty,
        };
    }
    let margin = if outer_margin.is_finite() {
        outer_margin.max(0.0)
    } else {
        0.0
    };
    let half = size * 0.5;
    let clamp_axis = |value: f32, min: f32, max: f32| {
        if max < min {
            min
        } else {
            value.max(min).min(max)
        }
    };
    let top_y = clamp_axis(frame.min.y + margin, frame.min.y, frame.max.y - size);
    let bottom_y = clamp_axis(frame.max.y - margin - size, frame.min.y, frame.max.y - size);
    let left_x = clamp_axis(frame.min.x + margin, frame.min.x, frame.max.x - size);
    let right_x = clamp_axis(frame.max.x - margin - size, frame.min.x, frame.max.x - size);
    let centered_x = center.x - half;
    let centered_y = center.y - half;
    RootCompassGeometry {
        top: Rect::from_min_max(
            Vec2::new(centered_x, top_y),
            Vec2::new(centered_x + size, top_y + size),
        ),
        bottom: Rect::from_min_max(
            Vec2::new(centered_x, bottom_y),
            Vec2::new(centered_x + size, bottom_y + size),
        ),
        left: Rect::from_min_max(
            Vec2::new(left_x, centered_y),
            Vec2::new(left_x + size, centered_y + size),
        ),
        right: Rect::from_min_max(
            Vec2::new(right_x, centered_y),
            Vec2::new(right_x + size, centered_y + size),
        ),
    }
}

fn union(a: Rect, b: Rect) -> Rect {
    Rect::from_min_max(
        Vec2::new(a.min.x.min(b.min.x), a.min.y.min(b.min.y)),
        Vec2::new(a.max.x.max(b.max.x), a.max.y.max(b.max.y)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compass_option_maps_to_drop_target() {
        let tree =
            docking_core::Tree::new_with_leaf(vec![docking_core::TabId::mint()]).expect("leaf");
        let leaf = tree.root().expect("root");
        assert_eq!(
            CompassOption::Center.drop_target(leaf),
            DropTarget::Append { leaf }
        );
        for option in CompassOption::ALL {
            if let Some(side) = option.side() {
                assert_eq!(option.drop_target(leaf), DropTarget::SplitOf { leaf, side });
                assert_eq!(CompassOption::from_side(side), option);
                assert_eq!(
                    CompassOption::from_target(DropTarget::SplitOf { leaf, side }),
                    Some(option)
                );
            }
        }
    }

    #[test]
    fn geometry_option_at_is_inside_frame_for_tiny_leaf() {
        let frame = Rect::from_min_max(Vec2::new(0.0, 0.0), Vec2::new(2.0, 2.0));
        let geometry = compass_geometry(frame, CompassMetrics::default());
        for option in CompassOption::ALL {
            let rect = geometry.rect(option);
            assert!(rect.width() <= 0.0 || frame.contains(Vec2::new(rect.min.x, rect.min.y)));
        }
    }
}
