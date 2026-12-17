//! 拖拽状态机：指针事件进，[`Command`] / [`SpaceCommand`] 出。
//!
//! 状态机覆盖单树与多 surface 两种路径，核心状态：
//! `Idle` / `Pending` / `PendingLeaf` / `DraggingTab` / `DraggingLeaf` /
//! `DraggingWindow` / `DraggingSplit`，以及只在一次 `step` 内存在的 `Committing`。
//!
//! - 起拖前按源叶子 `LeafPolicy` 前置拦截（`Locked` 的 tab / 整叶、`StayInLeaf`
//!   的整叶）；
//! - 命中阶段用 [`crate::hit_test::DragPolicyContext`] 过滤禁用落点；
//! - 结构修改全部以命令数据返回，不直接改树或窗口状态。

use docking_core::{Axis, DockSpace, Layout, LeafDragPolicy, NodeId, SurfaceId, TabId, Tree, Vec2};

use crate::command::{Command, SpaceCommand};
use crate::compass::CompassMetrics;
use crate::config::Config;
use crate::hit_test::{
    hit_test_filtered, hit_test_surfaces_filtered, DragPolicyContext, DropTarget,
    FloatingSurfaceView, MainSurfaceView, PointerHit, SurfaceDropTarget,
};
use crate::splitter::drag_fraction;

/// 拖拽 / 分割条交互的状态。
///
/// 所有坐标都在 viewport 坐标系里，单位是逻辑点。
#[derive(Clone, Debug, PartialEq)]
pub enum DragState {
    /// 空闲：没有按住任何东西。
    Idle,
    /// 已按住某个 tab，但位移还没过起拖阈值。
    Pending {
        /// 被按住的 tab。
        tab: TabId,
        /// 按下时的指针位置，用来和当前点比较位移。
        origin: Vec2,
        /// tab 所属叶子，抬起时用它构造 [`Command::Activate`]。
        leaf: NodeId,
    },
    /// 已按住某个叶子的整叶拖动手柄，但位移还没过起拖阈值。
    PendingLeaf {
        /// 被按住的叶子。
        leaf: NodeId,
        /// 按下时的指针位置。
        origin: Vec2,
    },
    /// 正在拖动 tab。
    DraggingTab {
        /// 被拖动的 tab。
        tab: TabId,
        /// 按下时的指针位置。
        origin: Vec2,
        /// 当前指针位置。
        cursor: Vec2,
        /// 本帧命中的落点（主 surface 兼容字段）。
        target: Option<DropTarget>,
        /// 跨 surface 命中时的完整落点；单 surface 路径为 `None`。
        surface_target: Option<SurfaceDropTarget>,
    },
    /// 正在拖动整片叶子。
    DraggingLeaf {
        /// 被拖动的叶子。
        leaf: NodeId,
        /// 按下时的指针位置。
        origin: Vec2,
        /// 当前指针位置。
        cursor: Vec2,
        /// 本帧命中的落点（主 surface 兼容字段）。
        target: Option<DropTarget>,
        /// 跨 surface 命中时的完整落点。
        surface_target: Option<SurfaceDropTarget>,
    },
    /// 正在拖动浮动窗口标题栏。
    DraggingWindow {
        /// 被拖动的浮窗。
        surface: SurfaceId,
        /// 按下时指针相对窗口左上角的偏移（逻辑点）。
        grab_offset: Vec2,
        /// 当前指针位置（屏幕逻辑坐标），用于悬停罗盘与落点判定。
        cursor: Vec2,
        /// 本帧命中的跨 surface 落点；仅移动后重算。
        target: Option<SurfaceDropTarget>,
    },
    /// 正在拖动分隔条。
    DraggingSplit {
        /// 被拖动的 split 节点。
        split: NodeId,
        /// 分隔条位于第 `index` 与第 `index + 1` 个孩子之间。
        index: usize,
        /// 按下时的指针位置；分割方向上的位移以它为起点。
        origin: Vec2,
        /// 分隔条所属 surface；`None` 为主 surface。
        surface: Option<SurfaceId>,
    },
    /// 一次提交的命令，只存在于 [`Interaction::step`] 内部。
    Committing(Vec<Command>),
}

/// 交互层关心的输入事件。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Event {
    /// 指针按下；`hit` 由调用方用 [`Layout`] 命中得到。
    PointerDown {
        /// 指针位置。
        at: Vec2,
        /// 按在了什么上面。
        hit: PointerHit,
    },
    /// 指针移动。
    PointerMove {
        /// 指针位置。
        at: Vec2,
    },
    /// 指针抬起。
    PointerUp {
        /// 指针位置。
        at: Vec2,
    },
    /// 按下 Esc：取消当前手势，不产出命令。
    Escape,
    /// 失去焦点：取消当前手势，不产出命令。
    FocusLost,
}

/// 分割条拖动所需的几何。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SplitMetrics {
    /// 分割方向，决定像素增量取 `x` 还是 `y`。
    pub axis: Axis,
    /// split 在分割方向上的总长度（含分隔条）。
    pub parent_len: f32,
    /// 当前分隔条左侧（或上侧）孩子的比例。
    pub fraction: f32,
    /// 左侧（或上侧）孩子的最小长度。
    pub min_a: f32,
    /// 右侧（或下侧）孩子的最小长度。
    pub min_b: f32,
    /// 分隔条自身占用的长度。
    pub separator: f32,
}

/// 按 `(split, index)` 提供 [`SplitMetrics`] 的只读来源。
pub trait SplitMetricsSource {
    /// 返回 split 第 `index` 条分隔条的几何（默认用于主 surface）。
    fn split_metrics(&self, split: NodeId, index: usize) -> Option<SplitMetrics>;

    /// 返回指定 surface（`None` 为主 surface）内 split 的几何。
    ///
    /// 默认实现忽略 surface，退化到 [`SplitMetricsSource::split_metrics`]。
    fn split_metrics_in_surface(
        &self,
        _surface: Option<SurfaceId>,
        split: NodeId,
        index: usize,
    ) -> Option<SplitMetrics> {
        self.split_metrics(split, index)
    }
}

/// 不提供任何分割条几何的默认实现。
#[derive(Clone, Copy, Debug, Default)]
pub struct NoSplits;

impl SplitMetricsSource for NoSplits {
    fn split_metrics(&self, _split: NodeId, _index: usize) -> Option<SplitMetrics> {
        None
    }
}

static NO_SPLITS: NoSplits = NoSplits;

/// 一次 [`Interaction::step`] 需要的只读场景。
pub struct Scene<'a> {
    layout: &'a Layout,
    tree: &'a Tree,
    splits: &'a dyn SplitMetricsSource,
}

impl<'a> Scene<'a> {
    /// 只做命中测试、不处理分割条拖动的场景。
    pub fn new(layout: &'a Layout, tree: &'a Tree) -> Self {
        Self {
            layout,
            tree,
            splits: &NO_SPLITS,
        }
    }

    /// 附加分割条几何来源，用于处理 [`PointerHit::Separator`]。
    pub fn with_splits(mut self, splits: &'a dyn SplitMetricsSource) -> Self {
        self.splits = splits;
        self
    }

    /// 本次投影的布局。
    pub fn layout(&self) -> &'a Layout {
        self.layout
    }

    /// 本次投影对应的树。
    pub fn tree(&self) -> &'a Tree {
        self.tree
    }

    /// 查询分割条几何。
    pub fn split_metrics(&self, split: NodeId, index: usize) -> Option<SplitMetrics> {
        self.splits.split_metrics(split, index)
    }
}

/// 多 surface 场景：主 surface + 浮动 surface 的只读视图与分割条几何来源。
pub struct SpaceScene<'a, 'b> {
    space: &'a DockSpace,
    main: MainSurfaceView<'a>,
    floating: &'b [FloatingSurfaceView<'a>],
    splits: &'a dyn SplitMetricsSource,
    exclude: Option<SurfaceId>,
    separator_grab_margin: f32,
}

impl<'a, 'b> SpaceScene<'a, 'b> {
    /// 由主 surface 布局 / 树与浮窗视图构造场景（默认不做分割条拖动）。
    pub fn new(
        space: &'a DockSpace,
        main_layout: &'a Layout,
        main_tree: &'a Tree,
        floating: &'b [FloatingSurfaceView<'a>],
    ) -> Self {
        Self {
            space,
            main: MainSurfaceView {
                tree: main_tree,
                layout: main_layout,
            },
            floating,
            splits: &NO_SPLITS,
            exclude: None,
            separator_grab_margin: 0.0,
        }
    }

    /// 附加渲染层分隔条热区向两侧扩展的抓取边距（逻辑点）。
    ///
    /// 渲染层命中区比布局分隔条矩形更宽时，跨 surface 归属判定必须使用同一份
    /// 扩展边距，否则边缘热区起拖会被误判为未命中。
    pub fn with_separator_grab_margin(mut self, margin: f32) -> Self {
        self.separator_grab_margin = if margin.is_finite() && margin > 0.0 {
            margin
        } else {
            0.0
        };
        self
    }

    /// 附加分割条几何来源，用于处理 [`PointerHit::Separator`]。
    pub fn with_splits(mut self, splits: &'a dyn SplitMetricsSource) -> Self {
        self.splits = splits;
        self
    }

    /// 跨 surface 命中时跳过指定浮窗（拖动自身标题栏时排除自身遮挡）。
    pub fn with_excluded_surface(mut self, surface: SurfaceId) -> Self {
        self.exclude = Some(surface);
        self
    }

    /// 本次场景对应的空间。
    pub fn space(&self) -> &'a DockSpace {
        self.space
    }

    /// 查询指定 surface 内的分割条几何。
    pub fn split_metrics_for(
        &self,
        surface: Option<SurfaceId>,
        split: NodeId,
        index: usize,
    ) -> Option<SplitMetrics> {
        self.splits.split_metrics_in_surface(surface, split, index)
    }

    /// 指针所在位置命中的分隔条属于哪个 surface（`None` 为主 surface）。
    fn separator_surface_at(
        &self,
        point: Vec2,
        split: NodeId,
        index: usize,
    ) -> Option<Option<SurfaceId>> {
        let margin = self.separator_grab_margin;
        let contains = |rect: docking_core::Rect| {
            point.x >= rect.min.x - margin
                && point.x <= rect.max.x + margin
                && point.y >= rect.min.y - margin
                && point.y <= rect.max.y + margin
        };
        for view in self.floating {
            let hit = view.layout.separators().iter().any(|separator| {
                separator.split == split && separator.index == index && contains(separator.rect)
            });
            if hit {
                return Some(Some(view.surface));
            }
        }
        let main_hit = self.main.layout.separators().iter().any(|separator| {
            separator.split == split && separator.index == index && contains(separator.rect)
        });
        main_hit.then_some(None)
    }

    /// 指针位置上的 `leaf` 属于哪个 surface（`None` 为主 surface）。
    fn leaf_surface_at(&self, leaf: NodeId, point: Vec2) -> Option<Option<SurfaceId>> {
        for id in self.space.floating_ids_by_z_order() {
            let Some(surface) = self.space.floating(id) else {
                continue;
            };
            let window = surface.window();
            if !window.visible || window.minimized {
                continue;
            }
            let rect = docking_core::Rect::from_origin_size(window.pos, window.size);
            if rect.contains(point) && surface.tree().leaf_tabs(leaf).is_some() {
                return Some(Some(id));
            }
        }
        self.main.tree.leaf_tabs(leaf).is_some().then_some(None)
    }
}

/// 拖拽状态机。
#[derive(Clone, Debug)]
pub struct Interaction {
    state: DragState,
    config: Config,
    split_base: Option<f32>,
    pending_surface: Option<SurfaceId>,
    drag_source: Option<SurfaceId>,
    drag_leaf: Option<NodeId>,
    drag_policy: LeafDragPolicy,
    compass_metrics: CompassMetrics,
    window_drag_settle: Option<(SurfaceId, u8)>,
    global_pointer_active: bool,
}

impl Interaction {
    /// 用给定配置构造空闲状态机；配置里的非法值会被收敛。
    pub fn new(config: Config) -> Self {
        let config = config.sanitized();
        let compass_metrics = config.hit.compass_metrics();
        Self {
            state: DragState::Idle,
            config,
            split_base: None,
            pending_surface: None,
            drag_source: None,
            drag_leaf: None,
            drag_policy: LeafDragPolicy::Free,
            compass_metrics,
            window_drag_settle: None,
            global_pointer_active: false,
        }
    }

    /// 当前状态。
    pub fn state(&self) -> &DragState {
        &self.state
    }

    /// 当前（已收敛的）配置。
    pub fn config(&self) -> &Config {
        &self.config
    }

    /// 整体替换配置；同样会收敛非法值。
    pub fn set_config(&mut self, config: Config) {
        let config = config.sanitized();
        self.compass_metrics = config.hit.compass_metrics();
        self.config = config;
    }

    /// 设置停靠罗盘指示器尺寸，使命中测试与渲染层使用同一份几何。
    pub fn set_compass_metrics(&mut self, metrics: CompassMetrics) {
        let metrics = metrics.sanitized();
        self.compass_metrics = metrics;
        self.config.hit.compass_button_size = metrics.button_size;
        self.config.hit.compass_button_spacing = metrics.gap;
    }

    /// 当前停靠罗盘指示器尺寸。
    pub fn compass_metrics(&self) -> CompassMetrics {
        self.compass_metrics
    }

    /// 当前正在拖动的 tab 的源浮窗（主面或未拖动时为 `None`）。
    pub fn drag_source_surface(&self) -> Option<SurfaceId> {
        self.drag_source
    }

    /// 当前拖拽源叶子的 `tab_drag` 策略（未拖动时为 `Free`）。
    pub fn current_drag_policy(&self) -> LeafDragPolicy {
        self.drag_policy
    }

    /// 当前拖拽源叶子 id（拖动整窗或空闲时为 `None`）。
    pub fn drag_source_leaf(&self) -> Option<NodeId> {
        self.drag_leaf
    }

    /// 是否处于空闲状态。
    pub fn is_idle(&self) -> bool {
        matches!(self.state, DragState::Idle)
    }

    /// 每个渲染帧开始时调用：推进浮窗拖动结束后的 `outer_rect` 回读稳定缓冲。
    ///
    /// 跨 DPI 移动时操作系统会异步回送滞后的窗口几何，拖动结束后保留极短的
    /// 暂停回读窗口，避免把旧位置重新写回核心。
    pub fn tick_frame(&mut self) {
        if let Some((surface, remaining)) = self.window_drag_settle.take() {
            let next = remaining.saturating_sub(1);
            if next > 0 {
                self.window_drag_settle = Some((surface, next));
            }
        }
    }

    /// 指定浮窗是否正处于拖动期或拖动刚结束的回读稳定缓冲帧。
    ///
    /// 为 `true` 时适配器必须丢弃平台回读的 `outer_rect` 几何更新，改由拖动
    /// 命令单向驱动窗口位置，消除滞后回读导致的乒乓震荡。
    pub fn suppresses_window_readback(&self, surface: SurfaceId) -> bool {
        matches!(
            self.state,
            DragState::DraggingWindow { surface: dragged, .. } if dragged == surface
        ) || matches!(
            self.window_drag_settle,
            Some((settling, remaining)) if settling == surface && remaining > 0
        )
    }

    fn begin_window_drag_settle(&mut self, surface: SurfaceId) {
        self.window_drag_settle = Some((surface, 2));
        self.global_pointer_active = false;
    }

    /// 标记当前浮窗拖动是否已接管为跨窗全局指针（egui 多窗口后端按下后持续跟踪）。
    pub fn set_global_pointer_active(&mut self, active: bool) {
        self.global_pointer_active = active;
    }

    /// 当前浮窗拖动是否由跨窗全局指针接管。
    pub fn global_pointer_active(&self) -> bool {
        self.global_pointer_active
    }

    fn clear_drag_tracking(&mut self) {
        self.drag_source = None;
        self.drag_leaf = None;
        self.drag_policy = LeafDragPolicy::Free;
    }

    /// 处理一个事件，返回本次要执行的命令。
    pub fn step(&mut self, event: Event, scene: &Scene<'_>) -> Vec<Command> {
        let state = std::mem::replace(&mut self.state, DragState::Idle);
        let (next, commands) = self.transition(state, event, scene);
        self.state = next;
        match std::mem::replace(&mut self.state, DragState::Idle) {
            DragState::Committing(pending) => pending,
            other => {
                self.state = other;
                commands
            }
        }
    }

    fn transition(
        &mut self,
        state: DragState,
        event: Event,
        scene: &Scene<'_>,
    ) -> (DragState, Vec<Command>) {
        match state {
            DragState::Idle => {
                let Event::PointerDown { at, hit } = event else {
                    return (DragState::Idle, Vec::new());
                };
                let at = at.finite();
                self.pending_surface = None;
                self.clear_drag_tracking();
                match hit {
                    PointerHit::Tab { leaf, tab } => (
                        DragState::Pending {
                            tab,
                            origin: at,
                            leaf,
                        },
                        Vec::new(),
                    ),
                    PointerHit::LeafDragHandle { leaf } => {
                        let allowed = scene
                            .tree()
                            .leaf_policy(leaf)
                            .is_some_and(|policy| policy.allows_relocate());
                        if allowed {
                            (DragState::PendingLeaf { leaf, origin: at }, Vec::new())
                        } else {
                            (DragState::Idle, Vec::new())
                        }
                    }
                    PointerHit::Separator { split, index } => {
                        match scene.split_metrics(split, index) {
                            Some(metrics) => {
                                self.split_base = Some(metrics.fraction);
                                (
                                    DragState::DraggingSplit {
                                        split,
                                        index,
                                        origin: at,
                                        surface: None,
                                    },
                                    Vec::new(),
                                )
                            }
                            None => (DragState::Idle, Vec::new()),
                        }
                    }
                    PointerHit::Content { .. } | PointerHit::None => (DragState::Idle, Vec::new()),
                }
            }
            DragState::Pending { tab, origin, leaf } => match event {
                Event::PointerMove { at } => {
                    let at = at.finite();
                    if self.config.interaction.within_threshold(origin, at) {
                        (DragState::Pending { tab, origin, leaf }, Vec::new())
                    } else {
                        let Some(policy) = scene.tree().leaf_policy(leaf) else {
                            self.clear_drag_tracking();
                            return (DragState::Idle, Vec::new());
                        };
                        if policy.tab_drag == LeafDragPolicy::Locked {
                            self.clear_drag_tracking();
                            return (DragState::Idle, Vec::new());
                        }
                        self.drag_policy = policy.tab_drag;
                        self.drag_leaf = Some(leaf);
                        self.pending_surface = None;
                        self.drag_source = None;
                        let ctx = DragPolicyContext::for_leaf(policy.tab_drag, leaf, None, false);
                        let target = hit_test_filtered(
                            at,
                            scene.layout(),
                            scene.tree(),
                            &self.config.hit,
                            None,
                            &ctx,
                        );
                        (
                            DragState::DraggingTab {
                                tab,
                                origin,
                                cursor: at,
                                target,
                                surface_target: None,
                            },
                            Vec::new(),
                        )
                    }
                }
                Event::PointerUp { .. } => {
                    self.pending_surface = None;
                    self.clear_drag_tracking();
                    (
                        DragState::Committing(vec![Command::Activate { leaf, tab }]),
                        Vec::new(),
                    )
                }
                Event::Escape | Event::FocusLost => {
                    self.pending_surface = None;
                    self.clear_drag_tracking();
                    (DragState::Idle, Vec::new())
                }
                Event::PointerDown { .. } => (DragState::Pending { tab, origin, leaf }, Vec::new()),
            },
            DragState::PendingLeaf { leaf, origin } => match event {
                Event::PointerMove { at } => {
                    let at = at.finite();
                    if self.config.interaction.within_threshold(origin, at) {
                        (DragState::PendingLeaf { leaf, origin }, Vec::new())
                    } else {
                        let Some(policy) = scene.tree().leaf_policy(leaf) else {
                            self.clear_drag_tracking();
                            return (DragState::Idle, Vec::new());
                        };
                        if !policy.allows_relocate() {
                            self.clear_drag_tracking();
                            return (DragState::Idle, Vec::new());
                        }
                        self.drag_policy = policy.tab_drag;
                        self.drag_leaf = Some(leaf);
                        let ctx = DragPolicyContext::for_leaf(policy.tab_drag, leaf, None, true);
                        let target = hit_test_filtered(
                            at,
                            scene.layout(),
                            scene.tree(),
                            &self.config.hit,
                            None,
                            &ctx,
                        );
                        (
                            DragState::DraggingLeaf {
                                leaf,
                                origin,
                                cursor: at,
                                target,
                                surface_target: None,
                            },
                            Vec::new(),
                        )
                    }
                }
                Event::PointerUp { .. } | Event::Escape | Event::FocusLost => {
                    self.clear_drag_tracking();
                    (DragState::Idle, Vec::new())
                }
                Event::PointerDown { .. } => (DragState::PendingLeaf { leaf, origin }, Vec::new()),
            },
            DragState::DraggingTab {
                tab,
                origin,
                cursor,
                ..
            } => {
                let Some(source_leaf) = self.drag_leaf else {
                    self.clear_drag_tracking();
                    return (DragState::Idle, Vec::new());
                };
                let ctx = DragPolicyContext::for_leaf(self.drag_policy, source_leaf, None, false);
                match event {
                    Event::PointerMove { at } => {
                        let at = at.finite();
                        let target = hit_test_filtered(
                            at,
                            scene.layout(),
                            scene.tree(),
                            &self.config.hit,
                            None,
                            &ctx,
                        );
                        (
                            DragState::DraggingTab {
                                tab,
                                origin,
                                cursor: at,
                                target,
                                surface_target: None,
                            },
                            Vec::new(),
                        )
                    }
                    Event::PointerUp { at } => {
                        let at = at.finite();
                        let target = hit_test_filtered(
                            at,
                            scene.layout(),
                            scene.tree(),
                            &self.config.hit,
                            None,
                            &ctx,
                        );
                        self.clear_drag_tracking();
                        match target {
                            Some(target) => (
                                DragState::Committing(vec![Command::Move { tab, target }]),
                                Vec::new(),
                            ),
                            None => (DragState::Idle, Vec::new()),
                        }
                    }
                    Event::Escape | Event::FocusLost => {
                        self.clear_drag_tracking();
                        (DragState::Idle, Vec::new())
                    }
                    Event::PointerDown { .. } => (
                        DragState::DraggingTab {
                            tab,
                            origin,
                            cursor,
                            target: None,
                            surface_target: None,
                        },
                        Vec::new(),
                    ),
                }
            }
            DragState::DraggingLeaf {
                leaf,
                origin,
                cursor,
                ..
            } => {
                let ctx = DragPolicyContext::for_leaf(self.drag_policy, leaf, None, true);
                match event {
                    Event::PointerMove { at } => {
                        let at = at.finite();
                        let target = hit_test_filtered(
                            at,
                            scene.layout(),
                            scene.tree(),
                            &self.config.hit,
                            None,
                            &ctx,
                        );
                        (
                            DragState::DraggingLeaf {
                                leaf,
                                origin,
                                cursor: at,
                                target,
                                surface_target: None,
                            },
                            Vec::new(),
                        )
                    }
                    Event::PointerUp { at } => {
                        let at = at.finite();
                        let target = hit_test_filtered(
                            at,
                            scene.layout(),
                            scene.tree(),
                            &self.config.hit,
                            None,
                            &ctx,
                        );
                        self.clear_drag_tracking();
                        match target {
                            Some(DropTarget::Window { at }) => (
                                DragState::Committing(vec![Command::Float { leaf, at }]),
                                Vec::new(),
                            ),
                            Some(target) => (
                                DragState::Committing(vec![Command::MoveLeaf { leaf, target }]),
                                Vec::new(),
                            ),
                            None => (DragState::Idle, Vec::new()),
                        }
                    }
                    Event::Escape | Event::FocusLost => {
                        self.clear_drag_tracking();
                        (DragState::Idle, Vec::new())
                    }
                    Event::PointerDown { .. } => (
                        DragState::DraggingLeaf {
                            leaf,
                            origin,
                            cursor,
                            target: None,
                            surface_target: None,
                        },
                        Vec::new(),
                    ),
                }
            }
            DragState::DraggingSplit {
                split,
                index,
                origin,
                surface,
            } => match event {
                Event::PointerMove { at } => {
                    let at = at.finite();
                    let Some(metrics) = scene.split_metrics(split, index) else {
                        return (
                            DragState::DraggingSplit {
                                split,
                                index,
                                origin,
                                surface,
                            },
                            Vec::new(),
                        );
                    };
                    let delta_px = match metrics.axis {
                        Axis::Horizontal => at.x - origin.x,
                        Axis::Vertical => at.y - origin.y,
                    };
                    let base = self.split_base.unwrap_or(metrics.fraction);
                    let fraction = drag_fraction(
                        base,
                        delta_px,
                        metrics.parent_len,
                        metrics.min_a,
                        metrics.min_b,
                        metrics.separator,
                    );
                    (
                        DragState::DraggingSplit {
                            split,
                            index,
                            origin,
                            surface,
                        },
                        vec![Command::Resize {
                            split,
                            index,
                            fraction,
                        }],
                    )
                }
                Event::PointerUp { .. } | Event::Escape | Event::FocusLost => {
                    self.split_base = None;
                    (DragState::Idle, Vec::new())
                }
                Event::PointerDown { .. } => (
                    DragState::DraggingSplit {
                        split,
                        index,
                        origin,
                        surface,
                    },
                    Vec::new(),
                ),
            },
            DragState::DraggingWindow {
                surface,
                grab_offset,
                cursor,
                target,
            } => match event {
                Event::PointerUp { .. } | Event::Escape | Event::FocusLost => {
                    self.begin_window_drag_settle(surface);
                    (DragState::Idle, Vec::new())
                }
                _ => (
                    DragState::DraggingWindow {
                        surface,
                        grab_offset,
                        cursor,
                        target,
                    },
                    Vec::new(),
                ),
            },
            DragState::Committing(_) => (DragState::Idle, Vec::new()),
        }
    }

    /// 开始拖动某个浮窗的标题栏。
    ///
    /// 光标初始为零；适配器应优先使用 [`Interaction::begin_window_drag_at`] 同步
    /// 按下时的实际指针位置。
    pub fn begin_window_drag(&mut self, surface: SurfaceId, grab_offset: Vec2) -> bool {
        self.begin_window_drag_at(surface, grab_offset, Vec2::ZERO)
    }

    /// 在指定指针位置开始拖动某个浮窗的标题栏。
    pub fn begin_window_drag_at(
        &mut self,
        surface: SurfaceId,
        grab_offset: Vec2,
        cursor: Vec2,
    ) -> bool {
        if !matches!(self.state, DragState::Idle) {
            return false;
        }
        self.split_base = None;
        self.pending_surface = None;
        self.window_drag_settle = None;
        self.global_pointer_active = false;
        self.clear_drag_tracking();
        self.state = DragState::DraggingWindow {
            surface,
            grab_offset: grab_offset.finite(),
            cursor: cursor.finite(),
            target: None,
        };
        true
    }

    /// 多 surface 版本的 [`Interaction::step`]：事件进，[`SpaceCommand`] 出。
    pub fn step_space(&mut self, event: Event, scene: &SpaceScene<'_, '_>) -> Vec<SpaceCommand> {
        let state = std::mem::replace(&mut self.state, DragState::Idle);
        let (next, commands) = self.transition_space(state, event, scene);
        self.state = next;
        commands
    }

    fn transition_space(
        &mut self,
        state: DragState,
        event: Event,
        scene: &SpaceScene<'_, '_>,
    ) -> (DragState, Vec<SpaceCommand>) {
        let hit_config = self.config.hit;
        let hit_at_with = |point: Vec2,
                           exclude: Option<SurfaceId>,
                           ctx: &DragPolicyContext|
         -> Option<SurfaceDropTarget> {
            let main_view = MainSurfaceView {
                tree: scene.main.tree,
                layout: scene.main.layout,
            };
            hit_test_surfaces_filtered(
                point,
                scene.space,
                &main_view,
                scene.floating,
                &hit_config,
                None,
                ctx,
                exclude.or(scene.exclude),
            )
        };
        match state {
            DragState::Idle => {
                let Event::PointerDown { at, hit } = event else {
                    return (DragState::Idle, Vec::new());
                };
                let at = at.finite();
                self.pending_surface = None;
                self.clear_drag_tracking();
                match hit {
                    PointerHit::Tab { leaf, tab } => {
                        self.pending_surface = floating_surface_of_tab(scene.space, tab);
                        (
                            DragState::Pending {
                                tab,
                                origin: at,
                                leaf,
                            },
                            Vec::new(),
                        )
                    }
                    PointerHit::LeafDragHandle { leaf } => {
                        let Some(surface) = scene.leaf_surface_at(leaf, at) else {
                            return (DragState::Idle, Vec::new());
                        };
                        let tree = tree_of(scene.space, surface);
                        let allowed = tree
                            .and_then(|tree| tree.leaf_policy(leaf))
                            .is_some_and(|policy| policy.allows_relocate());
                        if allowed {
                            self.pending_surface = surface;
                            (DragState::PendingLeaf { leaf, origin: at }, Vec::new())
                        } else {
                            (DragState::Idle, Vec::new())
                        }
                    }
                    PointerHit::Separator { split, index } => {
                        let Some(surface) = scene.separator_surface_at(at, split, index) else {
                            return (DragState::Idle, Vec::new());
                        };
                        match scene.split_metrics_for(surface, split, index) {
                            Some(metrics) => {
                                self.split_base = Some(metrics.fraction);
                                (
                                    DragState::DraggingSplit {
                                        split,
                                        index,
                                        origin: at,
                                        surface,
                                    },
                                    Vec::new(),
                                )
                            }
                            None => (DragState::Idle, Vec::new()),
                        }
                    }
                    PointerHit::Content { .. } | PointerHit::None => (DragState::Idle, Vec::new()),
                }
            }
            DragState::Pending { tab, origin, leaf } => match event {
                Event::PointerMove { at } => {
                    let at = at.finite();
                    if self.config.interaction.within_threshold(origin, at) {
                        (DragState::Pending { tab, origin, leaf }, Vec::new())
                    } else {
                        let source = self.pending_surface.take();
                        let Some(policy) =
                            tree_of(scene.space, source).and_then(|tree| tree.leaf_policy(leaf))
                        else {
                            self.clear_drag_tracking();
                            return (DragState::Idle, Vec::new());
                        };
                        if policy.tab_drag == LeafDragPolicy::Locked {
                            self.clear_drag_tracking();
                            return (DragState::Idle, Vec::new());
                        }
                        self.drag_source = source;
                        self.drag_leaf = Some(leaf);
                        self.drag_policy = policy.tab_drag;
                        let ctx = DragPolicyContext::for_leaf(policy.tab_drag, leaf, source, false);
                        let surface_target =
                            normalize_source_target(hit_at_with(at, None, &ctx), source);
                        let target = match surface_target {
                            Some(SurfaceDropTarget::Main(target)) => Some(target),
                            _ => None,
                        };
                        (
                            DragState::DraggingTab {
                                tab,
                                origin,
                                cursor: at,
                                target,
                                surface_target,
                            },
                            Vec::new(),
                        )
                    }
                }
                Event::PointerUp { .. } => {
                    let from_floating = self.pending_surface.take();
                    self.clear_drag_tracking();
                    match from_floating {
                        Some(surface) => (
                            DragState::Idle,
                            vec![SpaceCommand::ActivateInFloating { surface, leaf, tab }],
                        ),
                        None => (
                            DragState::Idle,
                            vec![SpaceCommand::Main(Command::Activate { leaf, tab })],
                        ),
                    }
                }
                Event::Escape | Event::FocusLost => {
                    self.pending_surface = None;
                    self.clear_drag_tracking();
                    (DragState::Idle, Vec::new())
                }
                Event::PointerDown { .. } => (DragState::Pending { tab, origin, leaf }, Vec::new()),
            },
            DragState::PendingLeaf { leaf, origin } => match event {
                Event::PointerMove { at } => {
                    let at = at.finite();
                    if self.config.interaction.within_threshold(origin, at) {
                        (DragState::PendingLeaf { leaf, origin }, Vec::new())
                    } else {
                        let source = self.pending_surface.take();
                        let Some(policy) =
                            tree_of(scene.space, source).and_then(|tree| tree.leaf_policy(leaf))
                        else {
                            self.clear_drag_tracking();
                            return (DragState::Idle, Vec::new());
                        };
                        if !policy.allows_relocate() {
                            self.clear_drag_tracking();
                            return (DragState::Idle, Vec::new());
                        }
                        self.drag_source = source;
                        self.drag_leaf = Some(leaf);
                        self.drag_policy = policy.tab_drag;
                        let ctx = DragPolicyContext::for_leaf(policy.tab_drag, leaf, source, true);
                        let surface_target = hit_at_with(at, None, &ctx);
                        let target = match surface_target {
                            Some(SurfaceDropTarget::Main(target)) => Some(target),
                            _ => None,
                        };
                        (
                            DragState::DraggingLeaf {
                                leaf,
                                origin,
                                cursor: at,
                                target,
                                surface_target,
                            },
                            Vec::new(),
                        )
                    }
                }
                Event::PointerUp { .. } | Event::Escape | Event::FocusLost => {
                    self.pending_surface = None;
                    self.clear_drag_tracking();
                    (DragState::Idle, Vec::new())
                }
                Event::PointerDown { .. } => (DragState::PendingLeaf { leaf, origin }, Vec::new()),
            },
            DragState::DraggingTab {
                tab,
                origin,
                cursor,
                ..
            } => {
                let Some(source_leaf) = self.drag_leaf else {
                    self.clear_drag_tracking();
                    return (DragState::Idle, Vec::new());
                };
                let ctx = DragPolicyContext::for_leaf(
                    self.drag_policy,
                    source_leaf,
                    self.drag_source,
                    false,
                );
                match event {
                    Event::PointerMove { at } => {
                        let at = at.finite();
                        let surface_target =
                            normalize_source_target(hit_at_with(at, None, &ctx), self.drag_source);
                        let target = match surface_target {
                            Some(SurfaceDropTarget::Main(target)) => Some(target),
                            _ => None,
                        };
                        (
                            DragState::DraggingTab {
                                tab,
                                origin,
                                cursor: at,
                                target,
                                surface_target,
                            },
                            Vec::new(),
                        )
                    }
                    Event::PointerUp { at } => {
                        let at = at.finite();
                        let final_target =
                            normalize_source_target(hit_at_with(at, None, &ctx), self.drag_source);
                        self.pending_surface = None;
                        self.clear_drag_tracking();
                        match final_target {
                            Some(target) => {
                                (DragState::Idle, vec![SpaceCommand::MoveTab { tab, target }])
                            }
                            None => (DragState::Idle, Vec::new()),
                        }
                    }
                    Event::Escape | Event::FocusLost => {
                        self.clear_drag_tracking();
                        (DragState::Idle, Vec::new())
                    }
                    Event::PointerDown { .. } => (
                        DragState::DraggingTab {
                            tab,
                            origin,
                            cursor,
                            target: None,
                            surface_target: None,
                        },
                        Vec::new(),
                    ),
                }
            }
            DragState::DraggingLeaf {
                leaf,
                origin,
                cursor,
                ..
            } => {
                let ctx =
                    DragPolicyContext::for_leaf(self.drag_policy, leaf, self.drag_source, true);
                match event {
                    Event::PointerMove { at } => {
                        let at = at.finite();
                        let surface_target = hit_at_with(at, None, &ctx);
                        let target = match surface_target {
                            Some(SurfaceDropTarget::Main(target)) => Some(target),
                            _ => None,
                        };
                        (
                            DragState::DraggingLeaf {
                                leaf,
                                origin,
                                cursor: at,
                                target,
                                surface_target,
                            },
                            Vec::new(),
                        )
                    }
                    Event::PointerUp { at } => {
                        let at = at.finite();
                        let final_target = hit_at_with(at, None, &ctx);
                        let source = self.drag_source;
                        self.clear_drag_tracking();
                        match final_target {
                            Some(SurfaceDropTarget::Float { at }) if source.is_none() => (
                                DragState::Idle,
                                vec![SpaceCommand::FloatLeaf {
                                    leaf,
                                    at,
                                    size: docking_core::WindowState::default().size,
                                }],
                            ),
                            Some(target) => (
                                DragState::Idle,
                                vec![SpaceCommand::MoveLeaf {
                                    leaf,
                                    source,
                                    target,
                                }],
                            ),
                            None => (DragState::Idle, Vec::new()),
                        }
                    }
                    Event::Escape | Event::FocusLost => {
                        self.clear_drag_tracking();
                        (DragState::Idle, Vec::new())
                    }
                    Event::PointerDown { .. } => (
                        DragState::DraggingLeaf {
                            leaf,
                            origin,
                            cursor,
                            target: None,
                            surface_target: None,
                        },
                        Vec::new(),
                    ),
                }
            }
            DragState::DraggingSplit {
                split,
                index,
                origin,
                surface,
            } => match event {
                Event::PointerMove { at } => {
                    let at = at.finite();
                    let Some(metrics) = scene.split_metrics_for(surface, split, index) else {
                        return (
                            DragState::DraggingSplit {
                                split,
                                index,
                                origin,
                                surface,
                            },
                            Vec::new(),
                        );
                    };
                    let delta_px = match metrics.axis {
                        Axis::Horizontal => at.x - origin.x,
                        Axis::Vertical => at.y - origin.y,
                    };
                    let base = self.split_base.unwrap_or(metrics.fraction);
                    let fraction = drag_fraction(
                        base,
                        delta_px,
                        metrics.parent_len,
                        metrics.min_a,
                        metrics.min_b,
                        metrics.separator,
                    );
                    let command = match surface {
                        None => SpaceCommand::Main(Command::Resize {
                            split,
                            index,
                            fraction,
                        }),
                        Some(surface) => SpaceCommand::ResizeFloating {
                            surface,
                            split,
                            index,
                            fraction,
                        },
                    };
                    (
                        DragState::DraggingSplit {
                            split,
                            index,
                            origin,
                            surface,
                        },
                        vec![command],
                    )
                }
                Event::PointerUp { .. } | Event::Escape | Event::FocusLost => {
                    self.split_base = None;
                    (DragState::Idle, Vec::new())
                }
                Event::PointerDown { .. } => (
                    DragState::DraggingSplit {
                        split,
                        index,
                        origin,
                        surface,
                    },
                    Vec::new(),
                ),
            },
            DragState::DraggingWindow {
                surface,
                grab_offset,
                cursor,
                target,
            } => match event {
                Event::PointerMove { at } => {
                    let at = at.finite();
                    let Some(floating) = scene.space.floating(surface) else {
                        return (DragState::Idle, Vec::new());
                    };
                    let size = floating.window().size;
                    let dockable = floating_dockable(floating.tree());
                    let ctx = DragPolicyContext::for_window(surface, dockable);
                    let pos = Vec2::new(at.x - grab_offset.x, at.y - grab_offset.y);
                    let next_target = hit_at_with(at, Some(surface), &ctx);
                    let commands = if pos.is_finite() && size.is_finite() {
                        vec![SpaceCommand::SetWindowGeometry { surface, pos, size }]
                    } else {
                        Vec::new()
                    };
                    (
                        DragState::DraggingWindow {
                            surface,
                            grab_offset,
                            cursor: at,
                            target: next_target,
                        },
                        commands,
                    )
                }
                Event::PointerUp { at } => {
                    let at = at.finite();
                    if target.is_none() {
                        self.begin_window_drag_settle(surface);
                        return (DragState::Idle, Vec::new());
                    }
                    let dockable = scene
                        .space
                        .floating(surface)
                        .is_some_and(|floating| floating_dockable(floating.tree()));
                    let ctx = DragPolicyContext::for_window(surface, dockable);
                    let final_target = hit_at_with(at, Some(surface), &ctx);
                    self.begin_window_drag_settle(surface);
                    match final_target {
                        Some(target)
                            if matches!(
                                target,
                                SurfaceDropTarget::Main(
                                    DropTarget::Append { .. }
                                        | DropTarget::SplitOf { .. }
                                        | DropTarget::RootSplit { .. }
                                ) | SurfaceDropTarget::Floating {
                                    target: DropTarget::Append { .. }
                                        | DropTarget::SplitOf { .. }
                                        | DropTarget::RootSplit { .. },
                                    ..
                                }
                            ) =>
                        {
                            (
                                DragState::Idle,
                                vec![SpaceCommand::DockBackWindow { surface, target }],
                            )
                        }
                        _ => (DragState::Idle, Vec::new()),
                    }
                }
                Event::Escape | Event::FocusLost => {
                    self.begin_window_drag_settle(surface);
                    (DragState::Idle, Vec::new())
                }
                Event::PointerDown { .. } => (
                    DragState::DraggingWindow {
                        surface,
                        grab_offset,
                        cursor,
                        target,
                    },
                    Vec::new(),
                ),
            },
            DragState::Committing(_) => (DragState::Idle, Vec::new()),
        }
    }
}

/// 把落到 tab 源浮窗自身的跨表面目标归一为无落点（`None`）。
pub fn normalize_source_target(
    target: Option<SurfaceDropTarget>,
    source: Option<SurfaceId>,
) -> Option<SurfaceDropTarget> {
    match target {
        Some(SurfaceDropTarget::Floating { surface, .. }) if Some(surface) == source => None,
        other => other,
    }
}

/// `tab` 位于浮窗时返回该浮窗的 `SurfaceId`；在主面或不存在时返回 `None`。
fn floating_surface_of_tab(space: &DockSpace, tab: TabId) -> Option<SurfaceId> {
    if space.main().find_tab(tab).is_some() {
        return None;
    }
    space.floating_ids_by_z_order().into_iter().find(|id| {
        space
            .floating(*id)
            .is_some_and(|surface| surface.tree().find_tab(tab).is_some())
    })
}

fn tree_of(space: &DockSpace, surface: Option<SurfaceId>) -> Option<&Tree> {
    match surface {
        None => Some(space.main()),
        Some(id) => space.floating(id).map(|floating| floating.tree()),
    }
}

fn floating_dockable(tree: &Tree) -> bool {
    tree.iter_leaves().all(|(_, node)| match node {
        docking_core::Node::Leaf { policy, .. } => policy.allows_relocate(),
        docking_core::Node::Split { .. } => true,
    })
}

impl Default for Interaction {
    fn default() -> Self {
        Self::new(Config::default())
    }
}
