//! `docking-interaction`：把「指针事件」翻译成「布局命令」的纯 Rust 交互层。
//!
//! 本 crate 不渲染、不依赖 egui、不修改布局树：
//!
//! - 几何只从 `docking_core::Layout` 读取，不自己重算一套，也不把几何写回树；
//! - 所有结构修改都是 [`Command`] / [`SpaceCommand`] 数据，由上层用 `docking_core`
//!   的变更原语执行；
//! - 所有阈值 / 比例集中在 [`Config`] 里；
//! - [`platform`] 提供零 `egui` 依赖的纯窗口宿主协议 [`WindowHost`]，供任意后端实现。
//!
//! ```
//! use docking_core::{project, Rect, Style, TabId, Tree, Vec2};
//! use docking_interaction::{
//!     hit_test::PointerHit, Command, Config, Event, Interaction, Scene,
//! };
//!
//! let tab = TabId::mint();
//! let tree = Tree::new_with_leaf(vec![tab]).expect("non-empty leaf");
//! let leaf = tree.root().expect("tree has a root");
//! let style = Style::default();
//! let viewport = Rect::from_min_max(Vec2::ZERO, Vec2::new(640.0, 480.0));
//! let layout = project(&tree, viewport, &style);
//!
//! let mut interaction = Interaction::new(Config::default());
//! let scene = Scene::new(&layout, &tree);
//! let at = Vec2::new(120.0, 12.0);
//!
//! // 按下再原地抬起：未过起拖阈值，等价于一次点击，产出 `Activate`。
//! interaction.step(
//!     Event::PointerDown {
//!         at,
//!         hit: PointerHit::Tab { leaf, tab },
//!     },
//!     &scene,
//! );
//! let commands = interaction.step(Event::PointerUp { at }, &scene);
//! assert_eq!(commands, vec![Command::Activate { leaf, tab }]);
//! ```
#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod apply;
pub mod command;
pub mod compass;
pub mod config;
pub mod hit_test;
pub mod platform;
pub mod splitter;
pub mod state;

pub use apply::{
    apply_command, apply_commands, apply_space_command, apply_space_commands, ApplyEffect,
    ApplyError, SpaceApplyEffect, SpaceApplyError,
};
pub use command::{Command, SpaceCommand};
pub use compass::{
    compass_drop_target, compass_geometry, root_compass_geometry, CompassGeometry, CompassMetrics,
    CompassOption, RootCompassGeometry,
};
pub use config::{Config, InteractionConfig};
pub use hit_test::{
    compass_option_allowed, drop_target_allowed, hit_test, hit_test_filtered, hit_test_surfaces,
    hit_test_surfaces_excluding, hit_test_surfaces_excluding_with_compass,
    hit_test_surfaces_filtered, hit_test_with_compass, root_split_allowed, DragPolicyContext,
    DropOverlayMode, DropTarget, FloatingSurfaceView, HitConfig, MainSurfaceView, PointerHit, Side,
    SurfaceDropTarget,
};
pub use platform::{
    FloatingWindowSpec, GlobalPointerState, PlatformWindowRecord, ViewportMetrics, WindowHost,
    WorkArea,
};
pub use splitter::{double_click_fraction, drag_fraction, DOUBLE_CLICK_FRACTION};
pub use state::{
    normalize_source_target, DragState, Event, Interaction, Scene, SpaceScene, SplitMetrics,
    SplitMetricsSource,
};
