//! 布局样式参数：分隔条厚度、叶子最小尺寸、tab 条预留高度。
//!
//! [`Style`] 只描述「怎么分」，不携带任何主题或渲染信息；调用方可以整体替换，
//! 也可以用 [`Style::default`] 的默认值起步。

use crate::geom::Vec2;

/// 布局样式。
///
/// 所有字段都是逻辑点（与 viewport 同一坐标系），非法值（负数、NaN、无穷）由
/// [`Style::sanitized`] 收敛为 0；`layout::project` 在计算前会先做这一步。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Style {
    /// 分隔条厚度：任意两个相邻孩子之间占用的长度。
    ///
    /// 每层先扣掉 `(孩子数 - 1) * separator`，剩余长度才按比例分配。
    pub separator: f32,
    /// 叶子**内容区**的最小尺寸。
    ///
    /// 叶子的 tab 条高度不计入这个值：实际占位最小高度是
    /// `min_leaf.y + tab_bar_height`，因为 tab 条要从叶子矩形里切出来。
    pub min_leaf: Vec2,
    /// 叶子顶部为 tab 条预留的高度；`0` 表示不预留。
    ///
    /// 它只决定内容区从哪里开始，不参与内容区最小尺寸的计算。
    pub tab_bar_height: f32,
}

impl Style {
    /// 把所有非法值收敛到安全范围：负数与非有限值一律视为 0。
    pub fn sanitized(self) -> Self {
        Self {
            separator: sanitize(self.separator),
            min_leaf: self.min_leaf.sanitized(),
            tab_bar_height: sanitize(self.tab_bar_height),
        }
    }
}

impl Default for Style {
    /// 默认样式：6 点分隔条、内容区最小 120×90、tab 条 26 点。
    ///
    /// 这些只是起点，调用方可以按自己的主题覆盖任意字段。
    fn default() -> Self {
        Self {
            separator: 6.0,
            min_leaf: Vec2::new(120.0, 90.0),
            tab_bar_height: 26.0,
        }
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
        let style = Style::default();
        assert!(style.separator > 0.0);
        assert!(style.min_leaf.x > 0.0 && style.min_leaf.y > 0.0);
        assert!(style.tab_bar_height > 0.0);
    }

    #[test]
    fn sanitized_clamps_negative_and_non_finite() {
        let style = Style {
            separator: -3.0,
            min_leaf: Vec2::new(f32::NAN, -1.0),
            tab_bar_height: f32::INFINITY,
        };
        assert_eq!(
            style.sanitized(),
            Style {
                separator: 0.0,
                min_leaf: Vec2::ZERO,
                tab_bar_height: 0.0,
            }
        );
    }
}
