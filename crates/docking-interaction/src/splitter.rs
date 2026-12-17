//! 分割条换算：像素增量 → fraction，并按两侧最小尺寸夹取。
//!
//! 约定：`fraction` 指分隔条**左侧（或上侧）**那个孩子在父节点里的比例；
//! `parent_len` 是父节点在分割方向上的总长（含分隔条），`separator` 是分隔条
//! 本身占用的长度，因此真正可分配的可用长度是 `parent_len - separator`。
//!
//! 所有输入都是逻辑点；非法值（非有限、负数）按 0 处理，任何路径都不 panic，
//! 返回值保证是 `0.0..=1.0` 内的有限值。

/// 双击分割条时复位到的比例。
pub const DOUBLE_CLICK_FRACTION: f32 = 0.5;

/// 双击分割条应复位到的 fraction。
///
/// 语义是「两侧各占一半」。它刻意不写进状态机：双击不是拖拽的一环，
/// 由调用方直接产出 [`crate::Command::Resize`]。
pub fn double_click_fraction() -> f32 {
    DOUBLE_CLICK_FRACTION
}

/// 把一次拖动增量换算成新的 fraction。
///
/// - `current`：拖动前的 fraction（会先夹到合法范围）；
/// - `delta_px`：本次拖动在分割方向上的像素增量，向右 / 向下为正；
/// - `parent_len`：split 在分割方向上的总长度（含分隔条）；
/// - `min_a` / `min_b`：分隔条两侧孩子的最小长度；
/// - `separator`：分隔条自身占用的长度。
///
/// 夹取规则：
///
/// 1. 可用长度 `available = parent_len - separator`；
/// 2. 若 `min_a + min_b <= available`，fraction 被夹到
///    `[min_a / available, 1 - min_b / available]`；
/// 3. 放不下（`available <= 0` 或最小尺寸之和超过可用长度）时不做夹取，
///    而是按两侧最小尺寸**等比压缩**：返回 `min_a / (min_a + min_b)`，
///    此时任何拖动都不会改变结果，也不会 panic；
/// 4. `delta_px` 非有限时按饱和处理（`+∞` 视为拖到上限，`-∞` 视为拖到下限，
///    `NaN` 视为 0）。
///
/// 返回值恒为 `0.0..=1.0` 内的有限值。
pub fn drag_fraction(
    current: f32,
    delta_px: f32,
    parent_len: f32,
    min_a: f32,
    min_b: f32,
    separator: f32,
) -> f32 {
    let parent_len = non_negative(parent_len);
    let separator = non_negative(separator);
    let min_a = non_negative(min_a);
    let min_b = non_negative(min_b);
    let available = (parent_len - separator).max(0.0);
    let total_min = min_a + min_b;

    if available <= 0.0 || total_min > available {
        // 放不下：按最小尺寸等比压缩。没有最小尺寸时退化为均分。
        if total_min > 0.0 {
            return clamp_unit(min_a / total_min);
        }
        return DOUBLE_CLICK_FRACTION;
    }

    let lower = clamp_unit(min_a / available);
    let upper = clamp_unit(1.0 - min_b / available);
    if lower > upper {
        // 理论上不会发生（total_min <= available），防御性取中点。
        return clamp_unit((lower + upper) * 0.5);
    }

    let current = if current.is_finite() {
        clamp_unit(current)
    } else {
        DOUBLE_CLICK_FRACTION
    };
    let delta_fraction = if delta_px.is_nan() {
        0.0
    } else if delta_px == f32::INFINITY {
        available
    } else if delta_px == f32::NEG_INFINITY {
        -available
    } else {
        delta_px / available
    };

    clamp_unit(current + delta_fraction).clamp(lower, upper)
}

/// 非有限值与负数一律变成 0。
fn non_negative(value: f32) -> f32 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
    }
}

/// 夹到 `0.0..=1.0`；非有限值按 0 处理。
fn clamp_unit(value: f32) -> f32 {
    if value.is_finite() {
        value.clamp(0.0, 1.0)
    } else {
        0.0
    }
}
