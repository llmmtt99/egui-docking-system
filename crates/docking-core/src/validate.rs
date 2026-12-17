//! [`crate::Tree::validate`]：一次性收集整棵树的全部不变式违例。

use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};

use crate::error::ValidationError;
use crate::id::{GenerationalIndex, NodeId, TabId};
use crate::tree::{Node, Tree};

/// 判定「比例和为 1」时允许的最大绝对误差。
const FRACTION_SUM_TOLERANCE: f32 = 1e-4;

/// DFS 颜色标记。
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mark {
    /// 仍在当前 DFS 路径上（是后代的祖先）；再次遇到即为环。
    OnPath,
    /// 已经完整展开过。
    Done,
}

impl Tree {
    /// 校验整棵树的全部结构不变式，返回**全部**违例（不是第一个）。
    ///
    /// 检查内容：
    /// 1. `root == None` 时，arena 里不能有任何占用槽位；
    /// 2. `root` 的 generation 必须与 arena 当前 generation 一致；
    /// 3. 从 root 做 DFS：无环、无重复引用，访问到的节点数等于 `node_count()`（无孤儿）；
    /// 4. Split：孩子数 ≥ 2、比例与孩子等长、每个比例 ∈ `0.0..=1.0`、比例和与
    ///    1.0 的差 ≤ `1e-4`、孩子互不相同、每个孩子只有一个父节点；
    /// 5. Leaf：`tabs` 非空、`active < tabs.len()`、同一叶子内 tab 不重复；
    /// 6. 全树：同一个 `TabId` 不出现在两个叶子里。
    ///
    /// `ValidationError::DuplicateTab` 的 `first == second` 表示重复发生在同一个
    /// 叶子内部。`root` 失效时无法继续遍历，只报 `RootGenerationMismatch`。
    pub fn validate(&self) -> Result<(), Vec<ValidationError>> {
        let mut errors = Vec::new();

        let Some(root) = self.root else {
            // 空树：arena 里不允许有残留节点。
            for (index, _node) in self.nodes.iter() {
                if let Some(generation) = self.nodes.generation(index) {
                    errors.push(ValidationError::UnreachableNode {
                        node: NodeId::new(GenerationalIndex::new(index, generation)),
                    });
                }
            }
            return finish(errors);
        };

        let root_exists = self.nodes.get(root.index()).is_some()
            && self.nodes.generation(root.index()) == Some(root.generation());
        if !root_exists {
            errors.push(ValidationError::RootGenerationMismatch { node: root });
            return finish(errors);
        }

        let mut marks: HashMap<NodeId, Mark> = HashMap::new();
        let mut parents: HashMap<NodeId, NodeId> = HashMap::new();
        let mut reachable: HashSet<NodeId> = HashSet::new();
        let mut tab_owner: HashMap<TabId, NodeId> = HashMap::new();
        // (节点, 父节点, 是否是展开后的收尾访问)
        let mut stack: Vec<(NodeId, Option<NodeId>, bool)> = vec![(root, None, false)];

        while let Some((node_id, parent, expanded)) = stack.pop() {
            if expanded {
                marks.insert(node_id, Mark::Done);
                continue;
            }

            match marks.get(&node_id) {
                Some(Mark::Done) => continue,
                Some(Mark::OnPath) => {
                    errors.push(ValidationError::CycleDetected { node: node_id });
                    continue;
                }
                None => {}
            }

            // 孩子引用可能指向已释放或 generation 不匹配的槽位。
            let exists = self.nodes.get(node_id.index()).is_some()
                && self.nodes.generation(node_id.index()) == Some(node_id.generation());
            if !exists {
                if let Some(parent) = parent {
                    errors.push(ValidationError::DanglingChild {
                        parent,
                        child: node_id,
                    });
                }
                continue;
            }

            marks.insert(node_id, Mark::OnPath);
            reachable.insert(node_id);
            stack.push((node_id, parent, true));

            let node = self
                .nodes
                .get(node_id.index())
                .expect("node existence was checked");
            match node {
                Node::Leaf {
                    tabs,
                    active,
                    policy: _,
                } => {
                    if tabs.is_empty() {
                        errors.push(ValidationError::EmptyLeaf { node: node_id });
                    }
                    if *active >= tabs.len() {
                        errors.push(ValidationError::ActiveOutOfRange {
                            node: node_id,
                            active: *active,
                            len: tabs.len(),
                        });
                    }

                    let mut seen_tabs: HashSet<TabId> = HashSet::new();
                    for tab in tabs {
                        if !seen_tabs.insert(*tab) {
                            errors.push(ValidationError::DuplicateTab {
                                tab: *tab,
                                first: node_id,
                                second: node_id,
                            });
                        }
                        match tab_owner.entry(*tab) {
                            Entry::Vacant(entry) => {
                                entry.insert(node_id);
                            }
                            Entry::Occupied(entry) => {
                                let first = *entry.get();
                                if first != node_id {
                                    errors.push(ValidationError::DuplicateTab {
                                        tab: *tab,
                                        first,
                                        second: node_id,
                                    });
                                }
                            }
                        }
                    }
                }
                Node::Split {
                    children,
                    fractions,
                    ..
                } => {
                    if children.len() < 2 {
                        errors.push(ValidationError::SplitTooFewChildren {
                            node: node_id,
                            count: children.len(),
                        });
                    }
                    if fractions.len() != children.len() {
                        errors.push(ValidationError::FractionArityMismatch { node: node_id });
                    }
                    for (index, value) in fractions.iter().enumerate() {
                        if !value.is_finite() || !(0.0..=1.0).contains(value) {
                            errors.push(ValidationError::FractionOutOfRange {
                                node: node_id,
                                index,
                                value: *value,
                            });
                        }
                    }
                    let sum: f32 = fractions.iter().sum();
                    let deviation = (sum - 1.0).abs();
                    // NaN 会让 deviation 非有限，必须显式报错而不是被比较吞掉。
                    if !deviation.is_finite() || deviation > FRACTION_SUM_TOLERANCE {
                        errors.push(ValidationError::FractionsNotNormalized { node: node_id, sum });
                    }

                    let mut seen_children: HashSet<NodeId> = HashSet::new();
                    for child in children {
                        if !seen_children.insert(*child) {
                            errors.push(ValidationError::DuplicateChild {
                                node: node_id,
                                child: *child,
                            });
                            continue;
                        }
                        match parents.entry(*child) {
                            Entry::Vacant(entry) => {
                                entry.insert(node_id);
                            }
                            Entry::Occupied(entry) => {
                                if *entry.get() != node_id {
                                    errors.push(ValidationError::MultipleParents { node: *child });
                                }
                            }
                        }
                        stack.push((*child, Some(node_id), false));
                    }
                }
            }
        }

        // DFS 覆盖检查：arena 中每个占用槽位都必须被访问到（无孤儿、无残留）。
        for (index, _node) in self.nodes.iter() {
            if let Some(generation) = self.nodes.generation(index) {
                let id = NodeId::new(GenerationalIndex::new(index, generation));
                if !reachable.contains(&id) {
                    errors.push(ValidationError::UnreachableNode { node: id });
                }
            }
        }

        finish(errors)
    }
}

/// 把错误列表折成 `Result`。
fn finish(errors: Vec<ValidationError>) -> Result<(), Vec<ValidationError>> {
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}
