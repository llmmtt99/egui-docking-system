//! `Tree` 新增的根级拆分、整叶搬迁原语。

use docking_core::{
    Axis, LeafDragPolicy, LeafDropPolicy, LeafPolicy, Node, NodeId, PolicyViolation, TabId, Tree,
    TreeError,
};

fn mint(count: usize) -> Vec<TabId> {
    (0..count).map(|_| TabId::mint()).collect()
}

fn two_leaves(left_tabs: Vec<TabId>, right_tabs: Vec<TabId>) -> (Tree, NodeId, NodeId) {
    let mut tree = Tree::new_with_leaf(left_tabs).expect("left leaf");
    let root = tree.root().expect("root");
    let right = tree
        .split_leaf(root, Axis::Horizontal, right_tabs, false)
        .expect("right leaf");
    let left = children_of(&tree, root)[0];
    (tree, left, right)
}

fn children_of(tree: &Tree, node: NodeId) -> Vec<NodeId> {
    match tree.node(node) {
        Some(Node::Split { children, .. }) => children.clone(),
        other => panic!("expected split at {node:?}, got {other:?}"),
    }
}

fn fractions_of(tree: &Tree, node: NodeId) -> Vec<f32> {
    match tree.node(node) {
        Some(Node::Split { fractions, .. }) => fractions.clone(),
        other => panic!("expected split at {node:?}, got {other:?}"),
    }
}

fn fingerprint(tree: &Tree) -> (u64, usize, usize, Vec<(NodeId, Node)>) {
    fn collect(tree: &Tree, id: NodeId, out: &mut Vec<(NodeId, Node)>) {
        let Some(node) = tree.node(id) else {
            return;
        };
        out.push((id, node.clone()));
        if let Node::Split { children, .. } = node {
            for child in children {
                collect(tree, *child, out);
            }
        }
    }
    let mut nodes = Vec::new();
    if let Some(root) = tree.root() {
        collect(tree, root, &mut nodes);
    }
    (tree.revision(), tree.node_count(), tree.tab_count(), nodes)
}

fn assert_valid(tree: &Tree) {
    if let Err(errors) = tree.validate() {
        panic!("tree validation failed: {errors:?}");
    }
}

#[test]
fn split_root_handles_empty_and_non_empty_trees_and_errors_atomically() {
    let tabs = mint(4);

    let mut empty = Tree::new();
    let first = empty
        .split_root(Axis::Horizontal, vec![tabs[0], tabs[1]], false)
        .expect("split root on empty tree creates leaf root");
    assert_eq!(empty.root(), Some(first));
    assert_eq!(empty.node_count(), 1);
    assert_eq!(empty.leaf_tabs(first), Some(&[tabs[0], tabs[1]][..]));
    assert_eq!(empty.active_tab(first), Some(tabs[0]));
    assert_eq!(empty.leaf_policy(first), Some(LeafPolicy::default()));
    assert_eq!(empty.revision(), 1);
    assert_valid(&empty);

    let revision = empty.revision();
    let second = empty
        .split_root(Axis::Vertical, vec![tabs[2]], true)
        .expect("split root on non-empty tree");
    assert_eq!(empty.revision(), revision + 1);
    let root = empty.root().expect("root");
    assert_ne!(root, first);
    assert_eq!(children_of(&empty, root), vec![second, first]);
    assert_eq!(fractions_of(&empty, root), vec![0.5, 0.5]);
    match empty.node(root) {
        Some(Node::Split { axis, .. }) => assert_eq!(*axis, Axis::Vertical),
        other => panic!("expected split root, got {other:?}"),
    }
    assert_eq!(empty.leaf_tabs(second), Some(&[tabs[2]][..]));
    assert_eq!(empty.active_tab(second), Some(tabs[2]));
    assert_valid(&empty);

    let before = fingerprint(&empty);
    assert_eq!(
        empty.split_root(Axis::Horizontal, Vec::new(), false),
        Err(TreeError::InvalidState(
            "a leaf must contain at least one tab"
        ))
    );
    assert_eq!(fingerprint(&empty), before);
    assert_eq!(
        empty.split_root(Axis::Horizontal, vec![tabs[3], tabs[3]], false),
        Err(TreeError::DuplicateTab { tab: tabs[3] })
    );
    assert_eq!(fingerprint(&empty), before);
    assert_eq!(
        empty.split_root(Axis::Horizontal, vec![tabs[0]], false),
        Err(TreeError::TabAlreadyExists { tab: tabs[0] })
    );
    assert_eq!(fingerprint(&empty), before);
    assert_valid(&empty);
}

#[test]
fn move_tab_to_root_split_preserves_source_policy_and_handles_noop_and_errors() {
    let tabs = mint(3);
    let mut tree = Tree::new_with_leaf(tabs.clone()).expect("leaf");
    let leaf = tree.root().expect("root");
    tree.activate(tabs[1]).expect("activate b");
    let source_policy = LeafPolicy::new(LeafDropPolicy::DenyAll, LeafDragPolicy::NoFloat);
    tree.set_leaf_policy(leaf, source_policy)
        .expect("set source policy");
    let revision = tree.revision();

    let new_leaf = tree
        .move_tab_to_root_split(tabs[0], Axis::Horizontal, true)
        .expect("move a to root split");
    assert_eq!(tree.revision(), revision + 1);
    assert_eq!(
        tree.root().map(|root| children_of(&tree, root)),
        Some(vec![new_leaf, leaf])
    );
    assert_eq!(tree.leaf_tabs(new_leaf), Some(&[tabs[0]][..]));
    assert_eq!(tree.active_tab(new_leaf), Some(tabs[0]));
    assert_eq!(tree.leaf_policy(new_leaf), Some(LeafPolicy::default()));
    assert_eq!(tree.leaf_tabs(leaf), Some(&[tabs[1], tabs[2]][..]));
    assert_eq!(tree.active_tab(leaf), Some(tabs[1]));
    assert_eq!(tree.leaf_policy(leaf), Some(source_policy));
    assert_valid(&tree);

    // 唯一的单 tab 叶子移动到根边缘是布局不变的空操作。
    let only_tab = TabId::mint();
    let mut single = Tree::new_with_leaf(vec![only_tab]).expect("leaf");
    let root = single.root().expect("root");
    let revision = single.revision();
    let before = fingerprint(&single);
    assert_eq!(
        single.move_tab_to_root_split(only_tab, Axis::Vertical, false),
        Ok(root)
    );
    assert_eq!(single.revision(), revision);
    assert_eq!(fingerprint(&single), before);

    let unknown = TabId::mint();
    let before = fingerprint(&tree);
    assert_eq!(
        tree.move_tab_to_root_split(unknown, Axis::Vertical, false),
        Err(TreeError::TabNotFound { tab: unknown })
    );
    assert_eq!(fingerprint(&tree), before);

    for drag in [LeafDragPolicy::StayInLeaf, LeafDragPolicy::Locked] {
        let tabs = mint(2);
        let mut tree = Tree::new_with_leaf(tabs.clone()).expect("leaf");
        let leaf = tree.root().expect("root");
        tree.set_leaf_policy(leaf, LeafPolicy::new(LeafDropPolicy::AllowAll, drag))
            .expect("set drag policy");
        let before = fingerprint(&tree);
        assert_eq!(
            tree.move_tab_to_root_split(tabs[0], Axis::Horizontal, true),
            Err(TreeError::OperationForbidden {
                node: leaf,
                violation: PolicyViolation::MoveForbidden,
            })
        );
        assert_eq!(fingerprint(&tree), before);
        assert_valid(&tree);
    }
}

#[test]
fn move_leaf_to_leaf_merges_in_order_keeps_target_policy_and_rejects_errors() {
    let tabs = mint(3);
    let (mut tree, left, right) = two_leaves(vec![tabs[0], tabs[1]], vec![tabs[2]]);
    tree.activate(tabs[1]).expect("activate source active tab");
    let source_policy = LeafPolicy::new(LeafDropPolicy::DenyAll, LeafDragPolicy::NoFloat);
    let target_policy = LeafPolicy::new(LeafDropPolicy::AllowAll, LeafDragPolicy::Locked);
    tree.set_leaf_policy(left, source_policy)
        .expect("source policy");
    tree.set_leaf_policy(right, target_policy)
        .expect("target policy");
    let revision = tree.revision();

    tree.move_leaf_to_leaf(left, right)
        .expect("merge left leaf into right leaf");
    assert_eq!(tree.revision(), revision + 1);
    assert_eq!(tree.root(), Some(right));
    assert_eq!(tree.node_count(), 1);
    assert_eq!(
        tree.leaf_tabs(right),
        Some(&[tabs[2], tabs[0], tabs[1]][..])
    );
    assert_eq!(tree.active_tab(right), Some(tabs[1]));
    assert_eq!(tree.leaf_policy(right), Some(target_policy));
    assert!(tree.node(left).is_none());
    assert_valid(&tree);

    // 自合并拒绝。
    let tabs = mint(2);
    let (mut tree, left, _right) = two_leaves(vec![tabs[0]], vec![tabs[1]]);
    let before = fingerprint(&tree);
    assert_eq!(
        tree.move_leaf_to_leaf(left, left),
        Err(TreeError::SelfMove { node: left })
    );
    assert_eq!(fingerprint(&tree), before);

    // 源策略拦截。
    let tabs = mint(2);
    let (mut tree, left, right) = two_leaves(vec![tabs[0]], vec![tabs[1]]);
    for drag in [LeafDragPolicy::StayInLeaf, LeafDragPolicy::Locked] {
        tree.set_leaf_policy(left, LeafPolicy::new(LeafDropPolicy::AllowAll, drag))
            .expect("source policy");
        let before = fingerprint(&tree);
        assert_eq!(
            tree.move_leaf_to_leaf(left, right),
            Err(TreeError::OperationForbidden {
                node: left,
                violation: PolicyViolation::MoveForbidden,
            })
        );
        assert_eq!(fingerprint(&tree), before);
    }
    tree.set_leaf_policy(left, LeafPolicy::default())
        .expect("reset source");

    // 目标策略拦截 Append。
    for drop_policy in [LeafDropPolicy::SplitOnly, LeafDropPolicy::DenyAll] {
        tree.set_leaf_policy(right, LeafPolicy::new(drop_policy, LeafDragPolicy::Free))
            .expect("target policy");
        let before = fingerprint(&tree);
        assert_eq!(
            tree.move_leaf_to_leaf(left, right),
            Err(TreeError::OperationForbidden {
                node: right,
                violation: PolicyViolation::AppendForbidden,
            })
        );
        assert_eq!(fingerprint(&tree), before);
    }

    // 无效 id / 类型错误。
    let split = tree.root().expect("root");
    let before = fingerprint(&tree);
    assert_eq!(
        tree.move_leaf_to_leaf(split, right),
        Err(TreeError::NotALeaf { node: split })
    );
    assert_eq!(
        tree.move_leaf_to_leaf(left, split),
        Err(TreeError::NotALeaf { node: split })
    );
    assert_eq!(fingerprint(&tree), before);
    assert_valid(&tree);

    // 删除右侧叶子后其 id 失效，作为目标返回 NodeNotFound。
    let remaining_tab = tree.leaf_tabs(right).expect("right leaf tabs")[0];
    tree.remove_tab(remaining_tab).expect("remove right leaf");
    let before = fingerprint(&tree);
    assert_eq!(
        tree.move_leaf_to_leaf(left, right),
        Err(TreeError::NodeNotFound { node: right })
    );
    assert_eq!(fingerprint(&tree), before);
    assert_valid(&tree);
}

#[test]
fn move_leaf_to_split_preserves_source_active_policy_and_target_policy() {
    let tabs = mint(3);
    let (mut tree, left, right) = two_leaves(vec![tabs[0], tabs[1]], vec![tabs[2]]);
    tree.activate(tabs[1]).expect("activate source active tab");
    let source_policy = LeafPolicy::new(LeafDropPolicy::SplitOnly, LeafDragPolicy::NoFloat);
    let target_policy = LeafPolicy::new(LeafDropPolicy::AllowAll, LeafDragPolicy::Locked);
    tree.set_leaf_policy(left, source_policy)
        .expect("source policy");
    tree.set_leaf_policy(right, target_policy)
        .expect("target policy");
    let revision = tree.revision();

    let new_leaf = tree
        .move_leaf_to_split(left, right, Axis::Vertical, true)
        .expect("move leaf beside right leaf");
    assert_eq!(tree.revision(), revision + 1);
    assert_eq!(tree.leaf_tabs(new_leaf), Some(&[tabs[0], tabs[1]][..]));
    assert_eq!(tree.active_tab(new_leaf), Some(tabs[1]));
    assert_eq!(tree.leaf_policy(new_leaf), Some(source_policy));
    assert!(tree.node(left).is_none());
    assert_eq!(tree.root(), Some(right));
    let children = children_of(&tree, right);
    assert_eq!(children.len(), 2);
    assert_eq!(children[0], new_leaf);
    let dst_content = children[1];
    assert_eq!(tree.leaf_tabs(dst_content), Some(&[tabs[2]][..]));
    assert_eq!(tree.leaf_policy(dst_content), Some(target_policy));
    match tree.node(right) {
        Some(Node::Split {
            axis, fractions, ..
        }) => {
            assert_eq!(*axis, Axis::Vertical);
            assert_eq!(fractions, &vec![0.5, 0.5]);
        }
        other => panic!("expected split at right id, got {other:?}"),
    }
    assert_valid(&tree);

    // 自搬迁拒绝。
    let tabs = mint(2);
    let (mut tree, left, _right) = two_leaves(vec![tabs[0]], vec![tabs[1]]);
    let before = fingerprint(&tree);
    assert_eq!(
        tree.move_leaf_to_split(left, left, Axis::Horizontal, false),
        Err(TreeError::SelfMove { node: left })
    );
    assert_eq!(fingerprint(&tree), before);

    // 源策略拦截。
    for drag in [LeafDragPolicy::StayInLeaf, LeafDragPolicy::Locked] {
        let tabs = mint(2);
        let (mut tree, left, _right) = two_leaves(vec![tabs[0]], vec![tabs[1]]);
        tree.set_leaf_policy(left, LeafPolicy::new(LeafDropPolicy::AllowAll, drag))
            .expect("source policy");
        let before = fingerprint(&tree);
        assert_eq!(
            tree.move_leaf_to_split(left, _right, Axis::Horizontal, true),
            Err(TreeError::OperationForbidden {
                node: left,
                violation: PolicyViolation::MoveForbidden,
            })
        );
        assert_eq!(fingerprint(&tree), before);
    }

    // 目标策略拦截 SplitOf。
    let tabs = mint(2);
    let (mut tree, left, right) = two_leaves(vec![tabs[0]], vec![tabs[1]]);
    tree.set_leaf_policy(
        right,
        LeafPolicy::new(LeafDropPolicy::DenyAll, LeafDragPolicy::Free),
    )
    .expect("target policy");
    let before = fingerprint(&tree);
    assert_eq!(
        tree.move_leaf_to_split(left, right, Axis::Horizontal, true),
        Err(TreeError::OperationForbidden {
            node: right,
            violation: PolicyViolation::SplitForbidden,
        })
    );
    assert_eq!(fingerprint(&tree), before);
    assert_valid(&tree);
}

#[test]
fn move_leaf_to_root_split_inherits_and_handles_single_leaf_noop_and_errors() {
    let tabs = mint(3);
    let (mut tree, left, right) = two_leaves(vec![tabs[0], tabs[1]], vec![tabs[2]]);
    tree.activate(tabs[1]).expect("activate source active tab");
    let source_policy = LeafPolicy::new(LeafDropPolicy::DenyAll, LeafDragPolicy::NoFloat);
    tree.set_leaf_policy(left, source_policy)
        .expect("source policy");
    let revision = tree.revision();

    let new_leaf = tree
        .move_leaf_to_root_split(left, Axis::Horizontal, false)
        .expect("move left leaf to root split");
    assert_eq!(tree.revision(), revision + 1);
    let root = tree.root().expect("root");
    assert_eq!(children_of(&tree, root), vec![right, new_leaf]);
    assert_eq!(fractions_of(&tree, root), vec![0.5, 0.5]);
    assert_eq!(tree.leaf_tabs(new_leaf), Some(&[tabs[0], tabs[1]][..]));
    assert_eq!(tree.active_tab(new_leaf), Some(tabs[1]));
    assert_eq!(tree.leaf_policy(new_leaf), Some(source_policy));
    assert!(tree.node(left).is_none());
    assert_valid(&tree);

    // 唯一根叶子是布局不变的空操作。
    let only = mint(2);
    let mut single = Tree::new_with_leaf(only.clone()).expect("leaf");
    let root = single.root().expect("root");
    let revision = single.revision();
    let before = fingerprint(&single);
    assert_eq!(
        single.move_leaf_to_root_split(root, Axis::Vertical, true),
        Ok(root)
    );
    assert_eq!(single.revision(), revision);
    assert_eq!(fingerprint(&single), before);

    // 源策略拦截。
    for drag in [LeafDragPolicy::StayInLeaf, LeafDragPolicy::Locked] {
        let tabs = mint(2);
        let (mut tree, left, _right) = two_leaves(vec![tabs[0]], vec![tabs[1]]);
        tree.set_leaf_policy(left, LeafPolicy::new(LeafDropPolicy::AllowAll, drag))
            .expect("source policy");
        let before = fingerprint(&tree);
        assert_eq!(
            tree.move_leaf_to_root_split(left, Axis::Horizontal, false),
            Err(TreeError::OperationForbidden {
                node: left,
                violation: PolicyViolation::MoveForbidden,
            })
        );
        assert_eq!(fingerprint(&tree), before);
    }

    // 类型错误。
    let tabs = mint(2);
    let (mut tree, left, _right) = two_leaves(vec![tabs[0]], vec![tabs[1]]);
    let split = tree.root().expect("root");
    let before = fingerprint(&tree);
    assert_eq!(
        tree.move_leaf_to_root_split(split, Axis::Horizontal, false),
        Err(TreeError::NotALeaf { node: split })
    );
    assert_eq!(fingerprint(&tree), before);
    let stale = {
        tree.remove_tab(tabs[0]).expect("remove left tab");
        left
    };
    let before = fingerprint(&tree);
    assert_eq!(
        tree.move_leaf_to_root_split(stale, Axis::Horizontal, false),
        Err(TreeError::NodeNotFound { node: stale })
    );
    assert_eq!(fingerprint(&tree), before);
    assert_valid(&tree);
}
