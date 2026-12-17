//! 命中与落点：把指针位置翻译成 [`DropTarget`]。
//!
//! 支持两种停靠指引模式（[`DropOverlayMode`]）：
//!
//! - [`DropOverlayMode::Compass`]（默认）：叶子内 5 键罗盘；目标 surface 叶子数
//!   `>= 2` 且 `root_outer_compass == true` 时额外提供四边外缘 4 键
//!   [`DropTarget::RootSplit`]；未命中任何启用按钮时，拖动 tab / 整叶回落为
//!   [`DropTarget::Window`]（浮窗预览），拖动既有浮窗则保持独立（无落点）。
//! - [`DropOverlayMode::EdgeBand`]：不画罗盘按钮，沿用 `edge_ratio` 边缘带，移出
//!   viewport 才浮动。
//!
//! 命中阶段同时按源 [`LeafDragPolicy`] 与目标 [`docking_core::LeafDropPolicy`] 过滤禁用选项；
//! 禁用的罗盘按钮不参与命中（Overlay 同步隐藏）。

use docking_core::{DockSpace, Layout, LeafDragPolicy, NodeId, Rect, SurfaceId, TabId, Tree, Vec2};

use crate::compass::{
    compass_geometry, leaf_frame, root_compass_geometry, CompassMetrics,
    DEFAULT_COMPASS_BUTTON_SIZE, DEFAULT_COMPASS_GAP, DEFAULT_COMPASS_OUTER_MARGIN,
};

/// 边缘带默认比例：叶子每个方向的内边带占该方向长度的 25%。
const DEFAULT_EDGE_RATIO: f32 = 0.25;

/// 叶子被拖到哪一侧。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Side {
    /// 上边缘：在叶子上方拆分。
    Top,
    /// 下边缘：在叶子下方拆分。
    Bottom,
    /// 左边缘：在叶子左侧拆分。
    Left,
    /// 右边缘：在叶子右侧拆分。
    Right,
}

/// 双停靠指引模式。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum DropOverlayMode {
    /// 默认：停靠罗盘 5 键（+ 多叶 surface 的四边外缘 4 键），未命中回落浮动。
    #[default]
    Compass,
    /// 传统：`edge_ratio` 边缘带单一预览，移出 viewport 才浮动。
    EdgeBand,
}

/// 拖拽落点。
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum DropTarget {
    /// 并入该叶子的 tab 组。
    Append {
        /// 目标叶子。
        leaf: NodeId,
    },
    /// 在叶子的某一侧拆分出新区域。
    SplitOf {
        /// 被拆分的叶子。
        leaf: NodeId,
        /// 新区域位于哪一侧。
        side: Side,
    },
    /// 在目标 surface 的根边缘拆分出新区域（根外缘 4 键）。
    RootSplit {
        /// 新区域位于目标 surface 根部的哪一侧。
        side: Side,
    },
    /// 浮出成窗口：指针离开 viewport，或 Compass 模式未命中任何启用按钮。
    Window {
        /// 指针位置，作为新窗口的初始位置。
        at: Vec2,
    },
}

/// 跨 surface 的拖拽落点。
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum SurfaceDropTarget {
    /// 落在主 surface 的布局落点上。
    Main(DropTarget),
    /// 落在某个浮动 surface 的布局落点上。
    Floating {
        /// 命中的浮窗。
        surface: SurfaceId,
        /// 浮窗树内的布局落点。
        target: DropTarget,
    },
    /// 落在所有 surface 之外（或 Compass 未命中回落）：应浮出为新窗口。
    Float {
        /// 指针位置，作为新窗口的初始左上角。
        at: Vec2,
    },
}

/// 主 surface 的只读视图：树与布局必须来自同一份快照。
#[derive(Clone, Copy)]
pub struct MainSurfaceView<'a> {
    /// 主 surface 的树。
    pub tree: &'a Tree,
    /// 主 surface 当前帧的布局投影。
    pub layout: &'a Layout,
}

/// 一个浮动 surface 的只读视图：树与布局必须来自同一份快照。
#[derive(Clone, Copy)]
pub struct FloatingSurfaceView<'a> {
    /// 浮窗 id。
    pub surface: SurfaceId,
    /// 浮窗的树。
    pub tree: &'a Tree,
    /// 浮窗当前帧的布局投影。
    pub layout: &'a Layout,
}

impl<'a> FloatingSurfaceView<'a> {
    /// 由浮窗 id、树引用与布局引用构造只读视图。
    pub fn new(surface: SurfaceId, tree: &'a Tree, layout: &'a Layout) -> Self {
        Self {
            surface,
            tree,
            layout,
        }
    }
}

/// 调用方用 [`Layout`] 命中的指针目标。
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum PointerHit {
    /// 按在某个叶子的 tab 上。
    Tab {
        /// tab 所属叶子。
        leaf: NodeId,
        /// 被按住的 tab。
        tab: TabId,
    },
    /// 按在叶子 tab 条右侧的整叶拖动手柄 / 空白区。
    LeafDragHandle {
        /// 被按住的叶子。
        leaf: NodeId,
    },
    /// 按在某条分隔条上。
    Separator {
        /// 拥有分隔条的 split 节点。
        split: NodeId,
        /// 分隔条位于第 `index` 与 `index + 1` 个孩子之间。
        index: usize,
    },
    /// 按在叶子内容区（非 tab 条）上。
    Content {
        /// 内容区所属叶子。
        leaf: NodeId,
    },
    /// 没有命中任何可交互目标。
    None,
}

/// 命中测试配置。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HitConfig {
    /// 叶子每个方向的内边带占该方向长度的比例，位于 `0.0..=0.5`。
    ///
    /// 仅 [`DropOverlayMode::EdgeBand`] 使用。
    pub edge_ratio: f32,
    /// 双停靠指引模式；默认 [`DropOverlayMode::Compass`]。
    pub mode: DropOverlayMode,
    /// 目标 surface 叶子数 `>= 2` 时是否显示 / 命中四边外缘 4 键。
    pub root_outer_compass: bool,
    /// 罗盘单个按钮边长（逻辑点）。
    pub compass_button_size: f32,
    /// 罗盘相邻按钮间距（逻辑点）。
    pub compass_button_spacing: f32,
    /// 根外缘 4 键与 surface 外缘的内缩距离（逻辑点）。
    pub compass_outer_margin: f32,
}

impl HitConfig {
    /// 把非法值收敛到安全范围。
    pub fn sanitized(self) -> Self {
        let edge_ratio = if self.edge_ratio.is_finite() {
            self.edge_ratio.clamp(0.0, 0.5)
        } else {
            DEFAULT_EDGE_RATIO
        };
        let button_size = if self.compass_button_size.is_finite() {
            self.compass_button_size.max(0.0)
        } else {
            DEFAULT_COMPASS_BUTTON_SIZE
        };
        let spacing = if self.compass_button_spacing.is_finite() {
            self.compass_button_spacing.max(0.0)
        } else {
            DEFAULT_COMPASS_GAP
        };
        let outer_margin = if self.compass_outer_margin.is_finite() {
            self.compass_outer_margin.max(0.0)
        } else {
            DEFAULT_COMPASS_OUTER_MARGIN
        };
        Self {
            edge_ratio,
            mode: self.mode,
            root_outer_compass: self.root_outer_compass,
            compass_button_size: button_size,
            compass_button_spacing: spacing,
            compass_outer_margin: outer_margin,
        }
    }

    /// 本配置对应的罗盘几何尺寸。
    pub fn compass_metrics(&self) -> CompassMetrics {
        let sanitized = self.sanitized();
        CompassMetrics::new(
            sanitized.compass_button_size,
            sanitized.compass_button_spacing,
        )
    }
}

impl Default for HitConfig {
    fn default() -> Self {
        Self {
            edge_ratio: DEFAULT_EDGE_RATIO,
            mode: DropOverlayMode::Compass,
            root_outer_compass: true,
            compass_button_size: DEFAULT_COMPASS_BUTTON_SIZE,
            compass_button_spacing: DEFAULT_COMPASS_GAP,
            compass_outer_margin: DEFAULT_COMPASS_OUTER_MARGIN,
        }
    }
}

/// 源拖拽策略上下文：命中与罗盘阶段据此过滤禁用选项。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DragPolicyContext {
    /// 被拖动内容的源 `tab_drag` 策略。
    pub source_drag: LeafDragPolicy,
    /// 拖动 tab / 整叶时源叶子 id（拖动整窗时为 `None`）。
    pub source_leaf: Option<NodeId>,
    /// 源 surface（`None` 为主 surface）。
    pub source_surface: Option<SurfaceId>,
    /// 是否正在拖动既有浮窗。
    pub dragging_window: bool,
    /// 拖动整窗时源浮窗是否全部叶子允许合并（不含 `StayInLeaf` / `Locked`）。
    pub window_dockable: bool,
    /// 拖动的是否为整叶（而非单个 tab）。
    pub dragging_leaf: bool,
}

impl Default for DragPolicyContext {
    fn default() -> Self {
        Self {
            source_drag: LeafDragPolicy::Free,
            source_leaf: None,
            source_surface: None,
            dragging_window: false,
            window_dockable: true,
            dragging_leaf: false,
        }
    }
}

impl DragPolicyContext {
    /// 构造拖动 tab / 整叶的上下文。
    pub fn for_leaf(
        source_drag: LeafDragPolicy,
        source_leaf: NodeId,
        source_surface: Option<SurfaceId>,
        dragging_leaf: bool,
    ) -> Self {
        Self {
            source_drag,
            source_leaf: Some(source_leaf),
            source_surface,
            dragging_window: false,
            window_dockable: true,
            dragging_leaf,
        }
    }

    /// 构造拖动既有浮窗的上下文。
    pub fn for_window(source_surface: SurfaceId, window_dockable: bool) -> Self {
        Self {
            source_drag: LeafDragPolicy::Free,
            source_leaf: None,
            source_surface: Some(source_surface),
            dragging_window: true,
            window_dockable,
            dragging_leaf: false,
        }
    }

    /// 源内容是否允许在停靠面之间搬迁 / 拆分。
    pub fn can_relocate(&self) -> bool {
        if self.dragging_window {
            self.window_dockable
        } else {
            self.source_drag.allows_relocate()
        }
    }

    /// 源内容是否允许浮出成新浮窗。
    pub fn can_float(&self) -> bool {
        !self.dragging_window && self.source_drag.allows_float()
    }
}

/// 按源策略与目标叶子 `accept_drop` 判断某个落点是否启用。
pub fn drop_target_allowed(target: DropTarget, tree: &Tree, ctx: &DragPolicyContext) -> bool {
    match target {
        DropTarget::Append { leaf } => {
            let Some(policy) = tree.leaf_policy(leaf) else {
                return false;
            };
            if !policy.allows_append() {
                return false;
            }
            if ctx.dragging_leaf && ctx.source_leaf == Some(leaf) {
                return false;
            }
            if ctx.dragging_window {
                return ctx.window_dockable;
            }
            if ctx.source_drag.allows_relocate() {
                true
            } else {
                // StayInLeaf 只允许源叶内激活 / 原地落点。
                ctx.source_drag == LeafDragPolicy::StayInLeaf && ctx.source_leaf == Some(leaf)
            }
        }
        DropTarget::SplitOf { leaf, .. } => {
            let Some(policy) = tree.leaf_policy(leaf) else {
                return false;
            };
            if !policy.allows_split() {
                return false;
            }
            if ctx.dragging_leaf && ctx.source_leaf == Some(leaf) {
                return false;
            }
            ctx.can_relocate()
        }
        DropTarget::RootSplit { .. } => ctx.can_relocate(),
        DropTarget::Window { .. } => ctx.can_float(),
    }
}

/// 罗盘某个方向选项在目标叶子上是否启用（Overlay 与命中共用）。
pub fn compass_option_allowed(
    option: crate::compass::CompassOption,
    leaf: NodeId,
    tree: &Tree,
    ctx: &DragPolicyContext,
) -> bool {
    drop_target_allowed(option.drop_target(leaf), tree, ctx)
}

/// 根外缘某个方向是否启用。
pub fn root_split_allowed(side: Side, ctx: &DragPolicyContext) -> bool {
    drop_target_allowed(DropTarget::RootSplit { side }, &Tree::new(), ctx)
}

/// 目标 surface 叶子数是否达到显示根外缘罗盘的门槛（`>= 2`）。
fn has_multiple_leaves(tree: &Tree) -> bool {
    tree.iter_leaves().take(2).count() >= 2
}

/// 计算指针落点。
///
/// 默认 [`DragPolicyContext`]（自由拖动），但会按目标叶子的 `accept_drop`
/// 过滤禁用落点，并遵循 `config.mode` / `root_outer_compass` 与罗盘几何参数。
///
/// 返回 `None` 表示「这一帧没有可提交的落点」。
pub fn hit_test(
    point: Vec2,
    layout: &Layout,
    tree: &Tree,
    config: &HitConfig,
) -> Option<DropTarget> {
    hit_test_filtered(
        point,
        layout,
        tree,
        config,
        None,
        &DragPolicyContext::default(),
    )
}

/// 与 [`hit_test`] 相同，但使用给定的罗盘几何尺寸覆盖 `config` 中的按钮参数。
pub fn hit_test_with_compass(
    point: Vec2,
    layout: &Layout,
    tree: &Tree,
    config: &HitConfig,
    compass: CompassMetrics,
) -> Option<DropTarget> {
    hit_test_filtered(
        point,
        layout,
        tree,
        config,
        Some(compass),
        &DragPolicyContext::default(),
    )
}

/// 按源/目标策略上下文过滤的命中测试。
pub fn hit_test_filtered(
    point: Vec2,
    layout: &Layout,
    tree: &Tree,
    config: &HitConfig,
    compass: Option<CompassMetrics>,
    ctx: &DragPolicyContext,
) -> Option<DropTarget> {
    let config = config.sanitized();
    let point = point.finite();
    let metrics = compass.unwrap_or_else(|| config.compass_metrics());

    match config.mode {
        DropOverlayMode::Compass => {
            // 1. 根外缘 4 键：多叶 surface 才显示（单叶自动隐藏防重复）。
            if config.root_outer_compass && has_multiple_leaves(tree) {
                let geometry =
                    root_compass_geometry(layout.viewport, metrics, config.compass_outer_margin);
                if let Some(side) = geometry.side_at(point) {
                    let target = DropTarget::RootSplit { side };
                    if drop_target_allowed(target, tree, ctx) {
                        return Some(target);
                    }
                }
            }

            // 2. 叶子罗盘 5 键。
            if let Some(leaf) = layout.leaf_at(point) {
                if tree.leaf_tabs(leaf).is_some() {
                    if let Some(frame) = leaf_frame(layout, leaf) {
                        let geometry = compass_geometry(frame, metrics);
                        if let Some(option) = geometry.option_at(point) {
                            let target = option.drop_target(leaf);
                            if drop_target_allowed(target, tree, ctx) {
                                return Some(target);
                            }
                        }
                    }
                }
            }

            // 3. 未命中任何启用按钮：tab / 整叶回落浮动；拖动浮窗保持独立。
            if ctx.can_float() {
                Some(DropTarget::Window { at: point })
            } else {
                None
            }
        }
        DropOverlayMode::EdgeBand => hit_test_edge_band(&point, layout, tree, &config, ctx),
    }
}

fn hit_test_edge_band(
    point: &Vec2,
    layout: &Layout,
    tree: &Tree,
    config: &HitConfig,
    ctx: &DragPolicyContext,
) -> Option<DropTarget> {
    let ratio = config.edge_ratio;

    // 1. 分隔条：它的矩形落在叶子之间，命中时既不是 Append 也不是 Split。
    if layout
        .separators()
        .iter()
        .any(|separator| separator.rect.contains(*point))
    {
        return None;
    }

    if let Some(leaf) = layout.leaf_at(*point) {
        tree.leaf_tabs(leaf)?;
        let rect = layout.rect_of(leaf)?;
        if let Some(bar) = layout.tab_bar_of(leaf) {
            if bar.height() > 0.0 && bar.contains(*point) && !rect.contains(*point) {
                return None;
            }
        }
        let target = if rect.is_empty() {
            DropTarget::Append { leaf }
        } else {
            let rel_x = ((point.x - rect.min.x) / rect.width()).clamp(0.0, 1.0);
            let rel_y = ((point.y - rect.min.y) / rect.height()).clamp(0.0, 1.0);
            let side = if rel_y <= ratio {
                Some(Side::Top)
            } else if rel_y >= 1.0 - ratio {
                Some(Side::Bottom)
            } else if rel_x <= ratio {
                Some(Side::Left)
            } else if rel_x >= 1.0 - ratio {
                Some(Side::Right)
            } else {
                None
            };
            match side {
                Some(side) => DropTarget::SplitOf { leaf, side },
                None => DropTarget::Append { leaf },
            }
        };
        return drop_target_allowed(target, tree, ctx).then_some(target);
    }

    // 4. 离开 viewport：浮出成窗口（受 NoFloat / StayInLeaf 拦截）。
    if !layout.viewport.contains(*point) {
        return ctx.can_float().then_some(DropTarget::Window { at: *point });
    }

    // 5. viewport 内但不在任何叶子上。
    None
}

/// 跨 surface 命中测试。
pub fn hit_test_surfaces(
    point: Vec2,
    space: &DockSpace,
    main: &MainSurfaceView<'_>,
    floating: &[FloatingSurfaceView<'_>],
    config: &HitConfig,
) -> Option<SurfaceDropTarget> {
    hit_test_surfaces_filtered(
        point,
        space,
        main,
        floating,
        config,
        None,
        &DragPolicyContext::default(),
        None,
    )
}

/// 同 [`hit_test_surfaces`]，但跳过 `exclude` 指定的浮窗。
pub fn hit_test_surfaces_excluding(
    point: Vec2,
    space: &DockSpace,
    main: &MainSurfaceView<'_>,
    floating: &[FloatingSurfaceView<'_>],
    config: &HitConfig,
    exclude: Option<SurfaceId>,
) -> Option<SurfaceDropTarget> {
    hit_test_surfaces_filtered(
        point,
        space,
        main,
        floating,
        config,
        None,
        &DragPolicyContext::default(),
        exclude,
    )
}

/// 与 [`hit_test_surfaces_excluding`] 相同，但使用给定罗盘几何尺寸。
pub fn hit_test_surfaces_excluding_with_compass(
    point: Vec2,
    space: &DockSpace,
    main: &MainSurfaceView<'_>,
    floating: &[FloatingSurfaceView<'_>],
    config: &HitConfig,
    compass: CompassMetrics,
    exclude: Option<SurfaceId>,
) -> Option<SurfaceDropTarget> {
    hit_test_surfaces_filtered(
        point,
        space,
        main,
        floating,
        config,
        Some(compass),
        &DragPolicyContext::default(),
        exclude,
    )
}

/// 按源/目标策略上下文过滤的跨 surface 命中测试。
#[allow(clippy::too_many_arguments)]
pub fn hit_test_surfaces_filtered(
    point: Vec2,
    space: &DockSpace,
    main: &MainSurfaceView<'_>,
    floating: &[FloatingSurfaceView<'_>],
    config: &HitConfig,
    compass: Option<CompassMetrics>,
    ctx: &DragPolicyContext,
    exclude: Option<SurfaceId>,
) -> Option<SurfaceDropTarget> {
    let point = point.finite();
    for id in space.floating_ids_by_z_order() {
        if exclude == Some(id) {
            continue;
        }
        let Some(surface) = space.floating(id) else {
            continue;
        };
        let window = surface.window();
        if !window.visible || window.minimized {
            continue;
        }
        let window_rect = Rect::from_origin_size(window.pos, window.size);
        if !window_rect.contains(point) {
            continue;
        }
        // 高窗遮挡低窗：矩形命中后无论是否得到可投放目标都停止。
        let view = floating.iter().find(|view| view.surface == id)?;
        // 标题栏 / 窗口外壳不属于停靠内容区：遮挡下层但不产生落点。
        if !view.layout.viewport.contains(point) {
            return None;
        }
        let hit = hit_test_filtered(point, view.layout, view.tree, config, compass, ctx);
        return match hit {
            Some(DropTarget::Window { at }) => Some(SurfaceDropTarget::Float { at }),
            Some(target) => Some(SurfaceDropTarget::Floating {
                surface: id,
                target,
            }),
            None => None,
        };
    }

    let hit = hit_test_filtered(point, main.layout, main.tree, config, compass, ctx);
    match hit {
        Some(DropTarget::Window { at }) => Some(SurfaceDropTarget::Float { at }),
        Some(target) => Some(SurfaceDropTarget::Main(target)),
        None => None,
    }
}
