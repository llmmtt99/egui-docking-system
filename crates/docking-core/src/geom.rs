//! 极简二维几何类型：布局投影只依赖这里，不引入 egui 或任何外部 crate。
//!
//! 不变量：
//! - [`Rect::from_min_max`] 会把两个角点归一化，归一化后的矩形满足
//!   `min.x <= max.x`、`min.y <= max.y`，因此 [`Rect::width`] / [`Rect::height`]
//!   恒为非负；
//! - [`Vec2::sanitized`] 把非有限值与负数收敛为 0，供最小尺寸一类「不能为负」的
//!   输入使用；[`Rect::finite`] 只清理非有限值，保留合法的负坐标（viewport 可能
//!   从负数开始）。

/// 二维向量，也用作点。
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Vec2 {
    /// 水平分量。
    pub x: f32,
    /// 垂直分量。
    pub y: f32,
}

impl Vec2 {
    /// 原点。
    pub const ZERO: Vec2 = Vec2 { x: 0.0, y: 0.0 };

    /// 构造向量。
    pub const fn new(x: f32, y: f32) -> Self {
        Self { x, y }
    }

    /// 逐分量取大。
    pub fn max(self, other: Self) -> Self {
        Self::new(self.x.max(other.x), self.y.max(other.y))
    }

    /// 逐分量取小。
    pub fn min(self, other: Self) -> Self {
        Self::new(self.x.min(other.x), self.y.min(other.y))
    }

    /// 两个分量是否都是有限值。
    pub fn is_finite(self) -> bool {
        self.x.is_finite() && self.y.is_finite()
    }

    /// 把非有限分量替换为 0，其余原样保留。
    pub fn finite(self) -> Self {
        Self::new(finite_or_zero(self.x), finite_or_zero(self.y))
    }

    /// 把非有限分量与负分量都收敛为 0。
    ///
    /// 用于尺寸类输入：负的「最小尺寸」没有意义，按 0 处理。
    pub fn sanitized(self) -> Self {
        self.finite().max(Self::ZERO)
    }
}

impl std::ops::Add for Vec2 {
    type Output = Vec2;

    fn add(self, other: Vec2) -> Vec2 {
        Vec2::new(self.x + other.x, self.y + other.y)
    }
}

/// 轴对齐矩形，用两个角点表示。
///
/// 字段是公开的，但调用方构造时应当走 [`Rect::from_min_max`] /
/// [`Rect::from_origin_size`]，以保证 `min` 分量不大于 `max` 分量。
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Rect {
    /// 左上角（两个分量都取较小值）。
    pub min: Vec2,
    /// 右下角（两个分量都取较大值）。
    pub max: Vec2,
}

impl Rect {
    /// 由两个角点构造矩形；两个角点的顺序任意，构造时归一化。
    pub fn from_min_max(min: Vec2, max: Vec2) -> Self {
        Self {
            min: Vec2::new(min.x.min(max.x), min.y.min(max.y)),
            max: Vec2::new(min.x.max(max.x), min.y.max(max.y)),
        }
    }

    /// 由左上角与尺寸构造矩形；负尺寸按 0 处理。
    pub fn from_origin_size(origin: Vec2, size: Vec2) -> Self {
        let size = size.sanitized();
        Self::from_min_max(origin, origin + size)
    }

    /// 宽度，恒为非负。
    pub fn width(&self) -> f32 {
        (self.max.x - self.min.x).max(0.0)
    }

    /// 高度，恒为非负。
    pub fn height(&self) -> f32 {
        (self.max.y - self.min.y).max(0.0)
    }

    /// 尺寸（宽、高），两个分量都非负。
    pub fn size(&self) -> Vec2 {
        Vec2::new(self.width(), self.height())
    }

    /// 面积，恒为非负。
    pub fn area(&self) -> f32 {
        self.width() * self.height()
    }

    /// 是否宽或高为 0（没有可绘制面积）。
    pub fn is_empty(&self) -> bool {
        self.width() <= 0.0 || self.height() <= 0.0
    }

    /// 点是否落在矩形内（含 `min` 与 `max` 边界）。
    pub fn contains(&self, point: Vec2) -> bool {
        point.x >= self.min.x
            && point.x <= self.max.x
            && point.y >= self.min.y
            && point.y <= self.max.y
    }

    /// 两矩形的交集；不相交时返回一个零面积的矩形。
    pub fn intersect(&self, other: &Rect) -> Rect {
        let min = self.min.max(other.min);
        let max = self.max.min(other.max);
        Rect {
            min,
            max: max.max(min),
        }
    }

    /// 把非有限角点替换为 0，并重新归一化。
    ///
    /// 与 [`Vec2::sanitized`] 不同，这里**保留**负坐标：viewport 可以从负数开始。
    pub fn finite(&self) -> Rect {
        Rect::from_min_max(self.min.finite(), self.max.finite())
    }
}

/// 非有限值一律变成 0。
fn finite_or_zero(value: f32) -> f32 {
    if value.is_finite() {
        value
    } else {
        0.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_normalizes_inverted_corners() {
        let rect = Rect::from_min_max(Vec2::new(10.0, 20.0), Vec2::new(0.0, 5.0));
        assert_eq!(rect.min, Vec2::new(0.0, 5.0));
        assert_eq!(rect.max, Vec2::new(10.0, 20.0));
        assert_eq!(rect.width(), 10.0);
        assert_eq!(rect.height(), 15.0);
    }

    #[test]
    fn rect_intersect_produces_empty_rect_when_disjoint() {
        let first = Rect::from_min_max(Vec2::ZERO, Vec2::new(10.0, 10.0));
        let second = Rect::from_min_max(Vec2::new(20.0, 20.0), Vec2::new(30.0, 30.0));
        let overlap = first.intersect(&second);
        assert!(overlap.is_empty());
        assert_eq!(overlap.width(), 0.0);
        assert_eq!(overlap.height(), 0.0);
    }

    #[test]
    fn sanitized_rejects_negative_and_non_finite() {
        assert_eq!(Vec2::new(-1.0, f32::NAN).sanitized(), Vec2::new(0.0, 0.0));
        let rect = Rect::from_min_max(
            Vec2::new(f32::INFINITY, -5.0),
            Vec2::new(5.0, f32::NEG_INFINITY),
        )
        .finite();
        // 非有限值变成 0，但合法的负坐标被保留。
        assert_eq!(rect.min, Vec2::new(0.0, -5.0));
        assert_eq!(rect.max, Vec2::new(5.0, 0.0));
    }
}
