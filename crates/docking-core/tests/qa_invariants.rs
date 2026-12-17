//! QA 独立复核用例。
//!
//! `tests/tree_ops.rs` 是实现方自带的测试；本文件是评审方独立写的一组用例，只依赖
//! `std`，不引入任何外部依赖。重点覆盖：
//!
//! - 空树 / 单叶子 / 删到空的边界；
//! - 删除后 `active` 的下标语义（含三 tab 删中间）；
//! - 叶子塌缩与兄弟上提（含经由祖父的两级塌缩）；
//! - 重复 tab 插入被拒且 `revision` 不变；
//! - 旧代际 id 在槽位被复用后不得命中新节点；
//! - `split_leaf` 对 Split 节点返回 `NotALeaf` 且树完全未变。

use docking_core::{Axis, Node, NodeId, TabId, Tree, TreeError};

fn mint(count: usize) -> Vec<TabId> {
    (0..count).map(|_| TabId::mint()).collect()
}

/// 每次结构提交后都必须成立的不变量总检查。
fn assert_valid(tree: &Tree) {
    if let Err(errors) = tree.validate() {
        panic!("tree failed validation: {errors:?}");
    }
}

fn children_of(tree: &Tree, node: NodeId) -> Vec<NodeId> {
    match tree.node(node) {
        Some(Node::Split { children, .. }) => children.clone(),
        other => panic!("expected a split at {node:?}, got {other:?}"),
    }
}

fn fractions_of(tree: &Tree, node: NodeId) -> Vec<f32> {
    match tree.node(node) {
        Some(Node::Split { fractions, .. }) => fractions.clone(),
        other => panic!("expected a split at {node:?}, got {other:?}"),
    }
}

fn tabs_of(tree: &Tree, node: NodeId) -> Option<Vec<TabId>> {
    tree.leaf_tabs(node).map(<[TabId]>::to_vec)
}

/// 搭一棵两叶子的树：`root = Split([left(tabs[0]), right(tabs[1])])`。
fn build_two_leaves() -> (Tree, NodeId, NodeId, NodeId, Vec<TabId>) {
    let tabs = mint(2);
    let mut tree = Tree::new_with_leaf(vec![tabs[0]]).expect("non-empty leaf");
    let root = tree.root().expect("root exists");
    let right = tree
        .split_leaf(root, Axis::Horizontal, vec![tabs[1]], false)
        .expect("split on a leaf");
    let left = children_of(&tree, root)[0];
    (tree, root, left, right, tabs)
}

// ---------------------------------------------------------------------------
// 1. 空树
// ---------------------------------------------------------------------------

#[test]
fn empty_tree_has_no_root_and_validates() {
    let tree = Tree::new();
    assert_eq!(tree.root(), None);
    assert_eq!(tree.node_count(), 0);
    assert_eq!(tree.tab_count(), 0);
    assert_eq!(tree.iter_leaves().count(), 0);
    assert_eq!(tree.revision(), 0);
    assert_valid(&tree);

    // `Default` 必须与 `new` 等价，否则空树的 revision 起点就不一致。
    let default_tree = Tree::default();
    assert_eq!(default_tree.root(), None);
    assert_eq!(default_tree.revision(), tree.revision());
    assert_valid(&default_tree);

    let mut empty = Tree::new();
    let unknown = TabId::mint();
    assert!(
        matches!(empty.remove_tab(unknown), Err(TreeError::TabNotFound { tab }) if tab == unknown),
        "removing a tab from an empty tree must be TabNotFound"
    );
    assert_eq!(
        empty.revision(),
        0,
        "a failed remove must not bump revision"
    );
    assert_valid(&empty);
}

// ---------------------------------------------------------------------------
// 2. 单叶子
// ---------------------------------------------------------------------------

#[test]
fn single_leaf_tree_exposes_its_tabs() {
    let tabs = mint(3);
    let tree = Tree::new_with_leaf(tabs.clone()).expect("non-empty leaf");
    let root = tree.root().expect("root exists");

    assert_eq!(tree.revision(), 1, "building the tree counts as one change");
    assert_eq!(tree.node_count(), 1);
    assert_eq!(tree.tab_count(), tabs.len());
    assert_eq!(tabs_of(&tree, root).as_deref(), Some(tabs.as_slice()));
    assert_eq!(tree.active_tab(root), Some(tabs[0]));
    assert!(
        matches!(tree.node(root), Some(Node::Leaf { active: 0, .. })),
        "a fresh leaf starts with active = 0"
    );
    for (index, tab) in tabs.iter().enumerate() {
        assert_eq!(tree.find_tab(*tab), Some((root, index)));
    }
    assert_eq!(tree.find_tab(TabId::mint()), None);
    assert_valid(&tree);
}

// ---------------------------------------------------------------------------
// 3. 单 tab 删除后整树为空
// ---------------------------------------------------------------------------

#[test]
fn removing_the_only_tab_empties_the_tree_and_invalidates_the_old_root_id() {
    let tab = TabId::mint();
    let mut tree = Tree::new_with_leaf(vec![tab]).expect("non-empty leaf");
    let old_root = tree.root().expect("root exists");
    let revision = tree.revision();

    assert_eq!(tree.remove_tab(tab), Ok(tab));

    assert_eq!(tree.revision(), revision + 1);
    assert_eq!(tree.root(), None);
    assert_eq!(tree.node_count(), 0);
    assert_eq!(tree.tab_count(), 0);
    assert_eq!(tree.find_tab(tab), None);
    assert_eq!(tree.iter_leaves().count(), 0);

    // 旧 root id 不得再指向任何东西。
    assert!(tree.node(old_root).is_none());
    assert!(tree.leaf_tabs(old_root).is_none());
    assert!(tree.active_tab(old_root).is_none());
    assert_valid(&tree);

    // 已经删掉的 tab 再来一次必须是 TabNotFound，且 revision 不再变。
    assert!(matches!(
        tree.remove_tab(tab),
        Err(TreeError::TabNotFound { tab: missing }) if missing == tab
    ));
    assert_eq!(tree.revision(), revision + 1);
    assert_valid(&tree);
}

// ---------------------------------------------------------------------------
// 4. 三 tab 叶子删中间一个：active 的下标语义
// ---------------------------------------------------------------------------

#[test]
fn removing_one_of_three_tabs_keeps_active_on_a_live_tab() {
    let tabs = mint(3);
    for active in 0..tabs.len() {
        for removed in 0..tabs.len() {
            let mut tree = Tree::new_with_leaf(tabs.clone()).expect("three tabs");
            let leaf = tree.root().expect("root exists");
            tree.activate(tabs[active])
                .expect("activate an existing tab");
            let revision = tree.revision();

            tree.remove_tab(tabs[removed])
                .expect("remove an existing tab");
            assert_eq!(tree.revision(), revision + 1);

            let mut expected_tabs = tabs.clone();
            expected_tabs.remove(removed);
            let expected_index = if active == removed {
                // 删掉激活项：优先后一个，没有就前一个。
                removed.min(expected_tabs.len() - 1)
            } else if active > removed {
                active - 1
            } else {
                active
            };

            assert_eq!(
                tabs_of(&tree, leaf).as_deref(),
                Some(expected_tabs.as_slice()),
                "active={active} removed={removed}: remaining tabs"
            );
            assert_eq!(
                tree.active_tab(leaf),
                Some(expected_tabs[expected_index]),
                "active={active} removed={removed}: active tab"
            );
            assert!(
                expected_index < expected_tabs.len(),
                "active index must stay in range"
            );
            assert_valid(&tree);
        }
    }
}

// ---------------------------------------------------------------------------
// 5. 塌缩：只剩两个子节点时兄弟上提到 root
// ---------------------------------------------------------------------------

#[test]
fn collapse_promotes_the_sibling_to_root() {
    let (mut tree, split, left, right, tabs) = build_two_leaves();
    assert_eq!(tree.node_count(), 3);
    let revision = tree.revision();

    tree.remove_tab(tabs[1]).expect("remove the second tab");

    assert_eq!(tree.revision(), revision + 1);
    assert_eq!(tree.root(), Some(left));
    assert_eq!(tree.node_count(), 1);
    assert_eq!(tree.tab_count(), 1);
    assert!(tree.node(split).is_none(), "the emptied split is released");
    assert!(tree.node(right).is_none(), "the emptied leaf is released");
    assert_eq!(tabs_of(&tree, left).as_deref(), Some(&tabs[..1]));
    assert_valid(&tree);
}

// ---------------------------------------------------------------------------
// 6. 塌缩：兄弟经由祖父上提（两级）
// ---------------------------------------------------------------------------

#[test]
fn collapse_promotes_the_sibling_through_the_grandparent() {
    let (mut tree, root, left, right, tabs) = build_two_leaves();
    let first = tabs[0];
    let second = tabs[1];
    let third = TabId::mint();

    // 把 left 再按竖排切开：[third_leaf(third), first_leaf(first)]。
    tree.split_leaf(left, Axis::Vertical, vec![third], true)
        .expect("split the child leaf");
    let nested = children_of(&tree, left);
    let third_leaf = nested[0];
    let first_leaf = nested[1];
    assert_eq!(tree.node_count(), 5);
    assert_valid(&tree);

    // 删掉 third_leaf 唯一的 tab：left（Split）塌缩，first_leaf 上提到 root。
    tree.remove_tab(third).expect("remove the nested tab");

    assert_eq!(tree.node_count(), 3);
    assert!(tree.node(left).is_none(), "the collapsed split is released");
    assert!(
        tree.node(third_leaf).is_none(),
        "the emptied leaf is released"
    );
    let root_children = children_of(&tree, root);
    assert_eq!(root_children, vec![first_leaf, right]);
    assert_eq!(fractions_of(&tree, root).len(), root_children.len());
    assert_eq!(tree.tab_count(), 2);
    assert_eq!(tree.find_tab(first).map(|(leaf, _)| leaf), Some(first_leaf));
    assert_valid(&tree);

    // 再删 first：first_leaf 变空，root 只剩 right，整棵树退化成单叶子。
    tree.remove_tab(first).expect("remove the promoted tab");
    assert_eq!(tree.root(), Some(right));
    assert_eq!(tree.node_count(), 1);
    assert_eq!(tree.tab_count(), 1);
    assert!(tree.node(root).is_none());
    assert!(tree.node(first_leaf).is_none());
    assert_valid(&tree);

    // 最后删干净：整树为空。
    tree.remove_tab(second).expect("remove the last tab");
    assert_eq!(tree.root(), None);
    assert_eq!(tree.node_count(), 0);
    assert_eq!(tree.tab_count(), 0);
    assert_valid(&tree);
}

// ---------------------------------------------------------------------------
// 7. 重复 tab 插入被拒，且 revision 不变
// ---------------------------------------------------------------------------

#[test]
fn duplicate_tab_insertion_is_rejected_without_bumping_revision() {
    // 构造函数：同一 id 出现两次。
    let duplicated = TabId::mint();
    assert!(matches!(
        Tree::new_with_leaf(vec![duplicated, TabId::mint(), duplicated]),
        Err(TreeError::DuplicateTab { tab }) if tab == duplicated
    ));
    // 构造函数：空输入。
    assert!(matches!(
        Tree::new_with_leaf(Vec::new()),
        Err(TreeError::InvalidState(_))
    ));

    let first = TabId::mint();
    let mut tree = Tree::new_with_leaf(vec![first]).expect("non-empty leaf");
    let root = tree.root().expect("root exists");
    let revision = tree.revision();

    // 同一叶子内已经存在的 tab。
    assert!(matches!(
        tree.split_leaf(root, Axis::Horizontal, vec![first], false),
        Err(TreeError::TabAlreadyExists { tab }) if tab == first
    ));
    assert_eq!(tree.revision(), revision);
    assert_eq!(tree.node_count(), 1);
    assert!(matches!(tree.node(root), Some(Node::Leaf { .. })));

    // 同一次输入内部重复。
    let repeated = TabId::mint();
    assert!(matches!(
        tree.split_leaf(root, Axis::Vertical, vec![repeated, repeated], false),
        Err(TreeError::DuplicateTab { tab }) if tab == repeated
    ));
    assert_eq!(tree.revision(), revision);
    assert_eq!(tree.node_count(), 1);

    // 空输入。
    assert!(matches!(
        tree.split_leaf(root, Axis::Vertical, Vec::new(), false),
        Err(TreeError::InvalidState(_))
    ));
    assert_eq!(tree.revision(), revision);

    // 跨叶子：把已有 tab 插到另一个叶子里也必须被拒。
    let second = TabId::mint();
    let new_leaf = tree
        .split_leaf(root, Axis::Horizontal, vec![second], false)
        .expect("split on a leaf");
    let revision = tree.revision();
    let node_count = tree.node_count();
    assert!(matches!(
        tree.split_leaf(new_leaf, Axis::Vertical, vec![first], true),
        Err(TreeError::TabAlreadyExists { tab }) if tab == first
    ));
    assert_eq!(tree.revision(), revision);
    assert_eq!(tree.node_count(), node_count);
    assert_eq!(tree.tab_count(), 2);
    assert_valid(&tree);
}

// ---------------------------------------------------------------------------
// 8. 旧代际 id 不得命中被复用的槽位
// ---------------------------------------------------------------------------

#[test]
fn stale_node_ids_do_not_hit_reused_arena_slots() {
    let (mut tree, split, left, right, tabs) = build_two_leaves();

    // 塌缩一次，让 split 与 right 的槽位进入空闲链表。
    tree.remove_tab(tabs[1]).expect("remove the second tab");
    assert_eq!(tree.root(), Some(left));
    let stale = [split, right];
    for id in stale {
        assert!(tree.node(id).is_none(), "{id:?} must be dead after removal");
    }

    // 再 split 一次：`Arena` 文档承诺优先复用最小空闲索引，所以上面两个槽位会被
    // 重新签发，且 generation 自增。
    let revision = tree.revision();
    let fresh = TabId::mint();
    let fresh_leaf = tree
        .split_leaf(left, Axis::Vertical, vec![fresh], false)
        .expect("split on a leaf");
    assert_eq!(tree.revision(), revision + 1);
    assert!(tree.node(fresh_leaf).is_some());

    let reused: Vec<(NodeId, NodeId)> = children_of(&tree, left)
        .into_iter()
        .filter_map(|new| {
            stale
                .iter()
                .find(|old| old.index() == new.index())
                .map(|old| (*old, new))
        })
        .collect();
    assert!(
        !reused.is_empty(),
        "the documented smallest-free-index policy should reissue a freed slot, \
         otherwise this test proves nothing"
    );

    for (old, new) in reused {
        assert_ne!(
            old.generation(),
            new.generation(),
            "a reissued slot must carry a bumped generation"
        );
        assert!(
            tree.node(old).is_none(),
            "stale id {old:?} must not reach the new node {new:?}"
        );
        assert!(tree.leaf_tabs(old).is_none());
        assert!(tree.node(new).is_some(), "the fresh id must work");
    }

    // `find_tab` 必须返回活 id：能解析到节点、且不是被复用的旧 id。
    let (owner, index) = tree.find_tab(fresh).expect("the fresh tab is live");
    assert!(tree.node(owner).is_some());
    assert_eq!(
        tree.leaf_tabs(owner).and_then(|tabs| tabs.get(index)),
        Some(&fresh)
    );
    assert!(
        stale
            .iter()
            .all(|old| owner.index() != old.index() || owner.generation() != old.generation()),
        "find_tab returned a dead id"
    );
    assert_valid(&tree);

    // 旧 split id 上的写操作必须报 NodeNotFound，且不改树。
    let revision = tree.revision();
    assert!(matches!(
        tree.set_fraction(split, 0, 0.5),
        Err(TreeError::NodeNotFound { node }) if node == split
    ));
    assert_eq!(tree.revision(), revision);
    assert_valid(&tree);
}

// ---------------------------------------------------------------------------
// 9. split_leaf 对 Split 节点返回 NotALeaf，树完全未变
// ---------------------------------------------------------------------------

#[test]
fn split_leaf_on_a_split_is_rejected_without_mutating_the_tree() {
    let (mut tree, root, left, right, _tabs) = build_two_leaves();
    let revision = tree.revision();
    let node_count = tree.node_count();
    let tab_count = tree.tab_count();
    let children = children_of(&tree, root);
    let fractions = fractions_of(&tree, root);
    let left_tabs = tabs_of(&tree, left);
    let right_tabs = tabs_of(&tree, right);

    assert!(matches!(
        tree.split_leaf(root, Axis::Vertical, vec![TabId::mint()], true),
        Err(TreeError::NotALeaf { node }) if node == root
    ));

    assert_eq!(tree.revision(), revision);
    assert_eq!(tree.node_count(), node_count);
    assert_eq!(tree.tab_count(), tab_count);
    assert_eq!(children_of(&tree, root), children);
    assert_eq!(fractions_of(&tree, root), fractions);
    assert_eq!(tabs_of(&tree, left), left_tabs);
    assert_eq!(tabs_of(&tree, right), right_tabs);
    assert_valid(&tree);
}

// ---------------------------------------------------------------------------
// 10. 确定性脚本序列：每一步之后都校验
// ---------------------------------------------------------------------------

#[test]
fn scripted_sequence_stays_valid_after_every_operation() {
    let tabs = mint(4);
    let mut tree = Tree::new_with_leaf(vec![tabs[0], tabs[1]]).expect("non-empty leaf");
    let root_split = tree.root().expect("root exists");
    assert_valid(&tree);

    let right = tree
        .split_leaf(root_split, Axis::Horizontal, vec![tabs[2]], false)
        .expect("split right");
    assert_valid(&tree);

    let left = children_of(&tree, root_split)[0];
    let bottom = tree
        .split_leaf(left, Axis::Vertical, vec![tabs[3]], false)
        .expect("split bottom");
    assert_valid(&tree);
    assert_eq!(tree.tab_count(), 4);

    tree.activate(tabs[3]).expect("activate the new leaf tab");
    assert_eq!(tree.active_tab(bottom), Some(tabs[3]));
    assert_valid(&tree);

    tree.set_fraction(root_split, 0, 0.3)
        .expect("legal fraction");
    assert!((fractions_of(&tree, root_split)[0] - 0.3).abs() < 1e-6);
    assert_valid(&tree);

    // 依次删掉所有 tab，每一步都不能破坏不变式。
    for (step, tab) in tabs.iter().copied().enumerate() {
        tree.remove_tab(tab).expect("remove a live tab");
        assert_eq!(tree.tab_count(), 3 - step, "step {step}: tab_count");
        assert_valid(&tree);
    }
    assert_eq!(tree.root(), None);
    assert_eq!(tree.node_count(), 0);
    assert!(tree.node(root_split).is_none());
    assert!(tree.node(bottom).is_none());
    assert!(tree.node(right).is_none());
}
