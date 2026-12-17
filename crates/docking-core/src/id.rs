//! 代际索引，以及由它派生的节点 / 标签 id。
//!
//! 所有 id 都由 `(index, generation)` 组成：槽位每次被删除后 generation 自增，
//! 因此旧 id 不会命中复用了同一索引的新对象。

use std::sync::atomic::{AtomicU64, Ordering};

/// `(index, generation)` 二元组，是 [`NodeId`] / [`TabId`] / [`SurfaceId`] 的公共载体。
///
/// 索引与 generation 不能从 crate 外部直接构造：它们只会由 [`crate::Arena`]
/// 的插入 / 删除或 [`TabId::mint`] 产生。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub struct GenerationalIndex {
    index: u32,
    generation: u32,
}

impl GenerationalIndex {
    /// 构造一个代际索引（crate 内部使用）。
    pub(crate) const fn new(index: u32, generation: u32) -> Self {
        Self { index, generation }
    }

    /// 槽位索引。
    pub const fn index(self) -> u32 {
        self.index
    }

    /// 槽位代际：同一索引每被删除一次加一。
    pub const fn generation(self) -> u32 {
        self.generation
    }
}

/// 布局树节点 id。
///
/// 由 [`crate::Tree`] 在创建 split / leaf 时签发；节点被删除后立即失效，
/// 之后指向同一索引的旧 id 不会再命中新节点。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub struct NodeId(GenerationalIndex);

impl NodeId {
    /// 由代际索引构造节点 id（crate 内部使用）。
    pub(crate) const fn new(raw: GenerationalIndex) -> Self {
        Self(raw)
    }

    /// 槽位索引。
    pub const fn index(self) -> u32 {
        self.0.index
    }

    /// 槽位代际。
    pub const fn generation(self) -> u32 {
        self.0.generation
    }
}

/// 浮动 surface id。
///
/// 由 [`crate::DockSpace`] 在创建浮动窗口时通过 [`crate::Arena`] 签发；浮窗被
/// 关闭 / 销毁后立即失效，之后指向同一索引的旧 id 不会再命中新浮窗。
/// 与 [`NodeId`] / [`TabId`] 一样，它是带 generation 的槽位句柄，不能从 crate
/// 外部伪造。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub struct SurfaceId(GenerationalIndex);

impl SurfaceId {
    /// 由代际索引构造 surface id（crate 内部使用）。
    pub(crate) const fn new(raw: GenerationalIndex) -> Self {
        Self(raw)
    }

    /// 槽位索引。
    pub const fn index(self) -> u32 {
        self.0.index
    }

    /// 槽位代际。
    pub const fn generation(self) -> u32 {
        self.0.generation
    }
}

/// 进程内下一个要签发的 tab 索引。
static NEXT_TAB_INDEX: AtomicU64 = AtomicU64::new(0);

/// 标签 id。
///
/// 第一步里 tab 只有 id、没有负载与存储，因此树不负责签发 tab id：外部通过
/// [`TabId::mint`] 取得全进程唯一的 id 后交给 [`crate::Tree`]。
///
/// [`NodeId`] 与 `TabId` 之间**不提供**任何互转。
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, PartialOrd, Ord)]
pub struct TabId(GenerationalIndex);

impl TabId {
    /// 签发一个新的、全进程唯一的 tab id。
    ///
    /// 这是 crate 外部取得 [`TabId`] 的唯一方式：原始索引与 generation 不可
    /// 伪造。后续引入 TabStore 后，id 的签发会迁移到 store，本方法届时会被替换。
    ///
    /// # Panics
    ///
    /// 签发超过 `u32::MAX` 个 tab 时 panic（实际不可达）。
    pub fn mint() -> Self {
        let raw = NEXT_TAB_INDEX.fetch_add(1, Ordering::Relaxed);
        let index = u32::try_from(raw).expect("tab id space exhausted");
        Self(GenerationalIndex::new(index, 0))
    }

    /// 槽位索引。
    pub const fn index(self) -> u32 {
        self.0.index
    }

    /// 槽位代际。
    pub const fn generation(self) -> u32 {
        self.0.generation
    }
}
