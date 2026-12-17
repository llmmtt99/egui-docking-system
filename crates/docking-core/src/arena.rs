//! 带代际（generation）的槽位表。

use std::cmp::Reverse;
use std::collections::BinaryHeap;

/// 一个槽位：占用时持有值，空闲时只保留 generation。
#[derive(Clone)]
enum Slot<T> {
    Occupied { generation: u32, value: T },
    Vacant { generation: u32 },
}

impl<T> Slot<T> {
    fn generation(&self) -> u32 {
        match self {
            Slot::Occupied { generation, .. } | Slot::Vacant { generation } => *generation,
        }
    }
}

/// 基于 `Vec` 与空闲链表（最小堆）的对象存储，每个槽位携带 generation。
///
/// 不变量：
/// - `free` 里的索引都指向 `Vacant` 槽位，且互不重复；
/// - `len` 等于 `Occupied` 槽位的数量；
/// - 删除只把槽位标为空闲并推入 `free`，不移动其它槽位，因此已签发索引保持稳定。
///
/// 本类型**不持有 id 类型**：`get` 系列方法只接受索引，generation 校验由
/// [`crate::Tree`] 在 id 层完成。
#[derive(Clone)]
pub struct Arena<T> {
    slots: Vec<Slot<T>>,
    free: BinaryHeap<Reverse<u32>>,
    len: usize,
}

impl<T> Arena<T> {
    /// 创建一个空 arena。
    pub fn new() -> Self {
        Self {
            slots: Vec::new(),
            free: BinaryHeap::new(),
            len: 0,
        }
    }

    /// 插入一个值，返回 `(index, generation)`。
    ///
    /// 有空洞时优先复用**索引最小**的空闲槽位，generation 沿用该槽位删除时
    /// 自增后的值；否则在末尾追加新槽位，generation 为 0。
    ///
    /// # Panics
    ///
    /// 槽位索引超过 `u32::MAX` 时 panic（实际不可达）。
    pub fn insert(&mut self, value: T) -> (u32, u32) {
        if let Some(Reverse(index)) = self.free.pop() {
            let slot = &mut self.slots[index as usize];
            let generation = match slot {
                Slot::Vacant { generation } => *generation,
                Slot::Occupied { .. } => unreachable!("free list pointed at an occupied slot"),
            };
            *slot = Slot::Occupied { generation, value };
            self.len += 1;
            return (index, generation);
        }

        let index = u32::try_from(self.slots.len()).expect("arena slot index overflow");
        self.slots.push(Slot::Occupied {
            generation: 0,
            value,
        });
        self.len += 1;
        (index, 0)
    }

    /// 移除 `index` 处的值；索引越界或槽位已空闲时返回 `None`。
    ///
    /// 成功后该槽位的 generation 用 `wrapping_add(1)` 自增（约 43 亿次复用后
    /// 才会回绕，届时极旧的 id 可能重新有效，属已知取舍），槽位进入空闲链表。
    pub fn remove(&mut self, index: u32) -> Option<T> {
        let slot = self.slots.get_mut(index as usize)?;
        let old_generation = match slot {
            Slot::Occupied { generation, .. } => *generation,
            Slot::Vacant { .. } => return None,
        };
        let vacant = Slot::Vacant {
            generation: old_generation.wrapping_add(1),
        };
        let replaced = std::mem::replace(slot, vacant);
        self.free.push(Reverse(index));
        self.len -= 1;
        match replaced {
            Slot::Occupied { value, .. } => Some(value),
            Slot::Vacant { .. } => unreachable!("slot was checked as occupied"),
        }
    }

    /// 只读访问 `index` 处的值；槽位空闲或索引越界返回 `None`。
    pub fn get(&self, index: u32) -> Option<&T> {
        match self.slots.get(index as usize) {
            Some(Slot::Occupied { value, .. }) => Some(value),
            _ => None,
        }
    }

    /// 可变访问 `index` 处的值；槽位空闲或索引越界返回 `None`。
    pub fn get_mut(&mut self, index: u32) -> Option<&mut T> {
        match self.slots.get_mut(index as usize) {
            Some(Slot::Occupied { value, .. }) => Some(value),
            _ => None,
        }
    }

    /// 返回 `index` 处槽位的当前 generation（占用或空闲都返回）；索引越界返回 `None`。
    ///
    /// 调用方用 `(index, generation)` 与旧 id 比较即可判断 id 是否仍然有效。
    pub fn generation(&self, index: u32) -> Option<u32> {
        self.slots.get(index as usize).map(Slot::generation)
    }

    /// 已占用槽位的数量。
    pub fn len(&self) -> usize {
        self.len
    }

    /// 是否没有任何占用槽位。
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// 遍历所有已占用槽位，产出 `(index, &value)`；空闲槽位被跳过。
    pub fn iter(&self) -> impl Iterator<Item = (u32, &T)> + '_ {
        self.slots
            .iter()
            .enumerate()
            .filter_map(|(index, slot)| match slot {
                Slot::Occupied { value, .. } => Some((index as u32, value)),
                Slot::Vacant { .. } => None,
            })
    }
}

impl<T> Default for Arena<T> {
    fn default() -> Self {
        Self::new()
    }
}
