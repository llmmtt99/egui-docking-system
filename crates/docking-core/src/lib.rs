//! `docking-core`：Rust docking 系统的纯数据核心。
//!
//! 本 crate 只包含布局树的数据结构、不变量与布局投影：代际 id、[`Arena`]、
//! [`Tree`] 的变更原语、[`Tree::validate`]，以及把树投影成矩形的 [`project`]。
//! 不含 UI 与交互状态机，默认也没有任何外部依赖。
//!
//! 持久化是可选的：启用 `serde` feature 后才会编译 [`snapshot`] 模块，提供只存
//! 结构与意图（不含几何）的 [`Snapshot`] DTO、[`to_snapshot`] / [`from_snapshot`]
//! 转换、恢复校验与 [`migrate`] 迁移框架。
//!
//! 设计要点：
//! - 节点存放在 [`Arena`] 中，用 [`NodeId`] 引用；节点删除后 id 立即失效；
//! - 所有修改操作要么成功（`revision` +1），要么返回 [`TreeError`] 且不改变树；
//! - [`Tree::validate`] 返回**全部**不变式违例，便于测试与调试；
//! - 几何只在 [`project`] 里计算，是纯函数，绝不写回节点。
//!
//! ```
//! use docking_core::{project, Axis, Rect, Style, TabId, Tree, Vec2};
//!
//! let mut tree = Tree::new_with_leaf(vec![TabId::mint()]).expect("non-empty leaf");
//! let root = tree.root().expect("tree has a root");
//! let new_leaf = tree
//!     .split_leaf(root, Axis::Horizontal, vec![TabId::mint()], false)
//!     .expect("split succeeds");
//! assert!(tree.validate().is_ok());
//! assert_eq!(tree.node_count(), 3);
//! assert!(tree.leaf_tabs(new_leaf).is_some());
//!
//! let viewport = Rect::from_min_max(Vec2::ZERO, Vec2::new(800.0, 600.0));
//! let layout = project(&tree, viewport, &Style::default());
//! assert_eq!(layout.revision, tree.revision());
//! assert!(layout.rect_of(root).is_some());
//! assert_eq!(layout.separators().len(), 1);
//! ```
#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod arena;
mod error;
mod geom;
mod id;
mod layout;
mod min_size;
mod policy;
mod style;
mod surface;
mod surface_ops;
mod tree;
mod validate;

#[cfg(feature = "serde")]
pub mod snapshot;

#[cfg(feature = "serde")]
pub use snapshot::{
    from_dock_snapshot, from_snapshot, migrate, to_dock_snapshot, to_snapshot, AxisSnapshot,
    DockRestoreOutcome, MigrateError, NodeSnapshot, Placement, RestoreError, RestoreOutcome,
    RestoreWarning, Snapshot, SurfaceSnapshot, TabKey, Vec2Snapshot, SCHEMA_VERSION,
};

pub use arena::Arena;
pub use error::{SpaceValidationError, SurfaceError, TreeError, ValidationError};
pub use geom::{Rect, Vec2};
pub use id::{GenerationalIndex, NodeId, SurfaceId, TabId};
pub use layout::{project, project_with_min, Layout, SeparatorHit};
pub use policy::{LeafDragPolicy, LeafDropPolicy, LeafPolicy, PolicyViolation};
pub use style::Style;
pub use surface::{ClosePolicy, DockSpace, FloatingSurface, WindowState};
pub use tree::{Axis, Node, Tree};
