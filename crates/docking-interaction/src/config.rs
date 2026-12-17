//! 交互层配置：所有阈值与比例集中在这里。
//!
//! 规格要求代码中不得出现散落的魔法数字（例如 egui_dock 里硬编码的 30/6），
//! 因此起拖阈值、边缘带比例都只以默认值形式出现在本模块，调用方可以整体替换。
//! 所有长度单位都是**逻辑点**（与 viewport 同一坐标系），DPI 缩放由调用方完成。

use docking_core::Vec2;

use crate::hit_test::HitConfig;

/// 默认起拖阈值：6 逻辑点。
///
/// 和设计笔记里「4~6 逻辑点」的建议一致，远小于 egui_dock 的 30 设备像素，
/// 只为过滤手抖，不承担「拖出去」的语义（出窗由 [`crate::DropTarget::Window`] 表达）。
const DEFAULT_DRAG_THRESHOLD: f32 = 6.0;

/// 拖拽状态机的起拖阈值。
///
/// 两个方向分别配置：横向与纵向的容错可以不同，调用方也可以把它按当前 DPI
/// 放大后再传进来。阈值是**绝对位移**，不是每帧增量。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct InteractionConfig {
    /// 横向（x 轴）起拖阈值，逻辑点；`0` 表示任何横向位移都立即起拖。
    pub drag_threshold_x: f32,
    /// 纵向（y 轴）起拖阈值，逻辑点；`0` 表示任何纵向位移都立即起拖。
    pub drag_threshold_y: f32,
}

impl InteractionConfig {
    /// 从起点到当前点的位移是否仍在阈值内（任一方向超过都算「过阈值」）。
    ///
    /// 阈值默认按「超过」解释：位移恰好等于阈值仍算未起拖。
    pub fn within_threshold(&self, origin: Vec2, current: Vec2) -> bool {
        (current.x - origin.x).abs() <= self.drag_threshold_x
            && (current.y - origin.y).abs() <= self.drag_threshold_y
    }

    /// 把非法值收敛到安全范围：负数与非有限值一律视为 `0`。
    pub fn sanitized(self) -> Self {
        Self {
            drag_threshold_x: sanitize_threshold(self.drag_threshold_x),
            drag_threshold_y: sanitize_threshold(self.drag_threshold_y),
        }
    }
}

impl Default for InteractionConfig {
    fn default() -> Self {
        Self {
            drag_threshold_x: DEFAULT_DRAG_THRESHOLD,
            drag_threshold_y: DEFAULT_DRAG_THRESHOLD,
        }
    }
}

/// 交互层的全部配置。
///
/// 拆分到 [`InteractionConfig`]（状态机）与 [`HitConfig`]（命中测试）两个子结构，
/// 但对外只有这一个入口，避免阈值散落在多个参数上。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Config {
    /// 状态机阈值。
    pub interaction: InteractionConfig,
    /// 命中测试配置。
    pub hit: HitConfig,
}

impl Config {
    /// 两个子配置都做一次安全收敛。
    pub fn sanitized(self) -> Self {
        Self {
            interaction: self.interaction.sanitized(),
            hit: self.hit.sanitized(),
        }
    }
}

/// 非有限值与负数一律变成 0。
fn sanitize_threshold(value: f32) -> f32 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
    }
}
