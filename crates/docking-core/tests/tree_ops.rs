//! `docking-core` 的行为测试：单叶子、split、remove、activate、set_fraction。

use docking_core::{Axis, Node, NodeId, TabId, Tree, TreeError};

fn mint_tabs(count: usize) -> Vec<TabId> {
    (0..count).map(|_| TabId::mint()).collect()
}

fn split_children(tree: &Tree, node: NodeId) -> Vec<NodeId> {
    match tree.node(node) {
        Some(Node::Split { children, .. }) => children.clone(),
        other => panic!("expected a split at {node:?}, got {other:?}"),
    }
}

fn split_fractions(tree: &Tree, node: NodeId) -> Vec<f32> {
    match tree.node(node) {
        Some(Node::Split { fractions, .. }) => fractions.clone(),
        other => panic!("expected a split at {node:?}, got {other:?}"),
    }
}

fn assert_valid(tree: &Tree) {
    if let Err(errors) = tree.validate() {
        panic!("tree failed validation: {errors:?}");
    }
}

#[test]
fn new_with_leaf_builds_a_single_leaf() {
    let tabs = mint_tabs(3);
    let tree = Tree::new_with_leaf(tabs.clone()).expect("non-empty tabs");
    let root = tree.root().expect("root exists");

    assert_eq!(tree.node_count(), 1);
    assert_eq!(tree.tab_count(), 3);
    assert_eq!(tree.leaf_tabs(root), Some(tabs.as_slice()));
    assert_eq!(tree.active_tab(root), Some(tabs[0]));
    assert_eq!(tree.find_tab(tabs[2]), Some((root, 2)));
    assert_eq!(tree.find_tab(TabId::mint()), None);
    assert_eq!(tree.iter_leaves().count(), 1);
    assert_valid(&tree);
}

#[test]
fn new_with_leaf_rejects_empty_and_duplicate_tabs() {
    assert!(matches!(
        Tree::new_with_leaf(Vec::new()),
        Err(TreeError::InvalidState(_))
    ));

    let duplicated = TabId::mint();
    assert!(matches!(
        Tree::new_with_leaf(vec![duplicated, TabId::mint(), duplicated]),
        Err(TreeError::DuplicateTab { tab }) if tab == duplicated
    ));
}

#[test]
fn activate_updates_the_active_tab() {
    let tabs = mint_tabs(3);
    let mut tree = Tree::new_with_leaf(tabs.clone()).expect("non-empty tabs");
    let leaf = tree.root().expect("root exists");
    let revision = tree.revision();

    tree.activate(tabs[2]).expect("tab exists");
    assert_eq!(tree.active_tab(leaf), Some(tabs[2]));
    assert_eq!(tree.revision(), revision + 1);

    tree.activate(tabs[2])
        .expect("activating the active tab is a no-op");
    assert_eq!(tree.revision(), revision + 1);

    let unknown = TabId::mint();
    assert!(matches!(
        tree.activate(unknown),
        Err(TreeError::TabNotFound { tab }) if tab == unknown
    ));
    assert_eq!(tree.revision(), revision + 1);
    assert_valid(&tree);
}

#[test]
fn split_leaf_turns_target_into_split() {
    let old_tab = TabId::mint();
    let new_tab = TabId::mint();
    let mut tree = Tree::new_with_leaf(vec![old_tab]).expect("non-empty tabs");
    let root = tree.root().expect("root exists");
    let revision = tree.revision();

    let new_leaf = tree
        .split_leaf(root, Axis::Horizontal, vec![new_tab], false)
        .expect("split succeeds");

    assert_eq!(tree.revision(), revision + 1);
    assert_eq!(tree.node_count(), 3);
    assert_eq!(tree.tab_count(), 2);

    match tree.node(root) {
        Some(Node::Split {
            axis,
            children,
            fractions,
        }) => {
            assert_eq!(*axis, Axis::Horizontal);
            assert_eq!(children.len(), 2);
            assert_eq!(fractions, &[0.5, 0.5]);
            assert_eq!(children[1], new_leaf);
            assert_eq!(tree.leaf_tabs(children[0]), Some(&[old_tab][..]));
            assert_eq!(tree.leaf_tabs(children[1]), Some(&[new_tab][..]));
            assert_eq!(tree.active_tab(children[0]), Some(old_tab));
            assert_eq!(tree.active_tab(children[1]), Some(new_tab));
        }
        other => panic!("root should be a split, got {other:?}"),
    }
    assert_valid(&tree);
}

#[test]
fn split_before_puts_new_leaf_first() {
    let old_tab = TabId::mint();
    let new_tab = TabId::mint();
    let mut tree = Tree::new_with_leaf(vec![old_tab]).expect("non-empty tabs");
    let root = tree.root().expect("root exists");

    let new_leaf = tree
        .split_leaf(root, Axis::Vertical, vec![new_tab], true)
        .expect("split succeeds");

    let children = split_children(&tree, root);
    assert_eq!(children, vec![new_leaf, tree.find_tab(old_tab).unwrap().0]);
    assert_eq!(tree.active_tab(children[0]), Some(new_tab));
    assert_valid(&tree);
}

#[test]
fn split_leaf_creates_a_third_level() {
    let first = TabId::mint();
    let second = TabId::mint();
    let third = TabId::mint();
    let mut tree = Tree::new_with_leaf(vec![first]).expect("non-empty tabs");
    let root = tree.root().expect("root exists");

    let new_leaf = tree
        .split_leaf(root, Axis::Horizontal, vec![second], false)
        .expect("split root succeeds");
    let first_leaf = split_children(&tree, root)[0];
    let deeper_leaf = tree
        .split_leaf(first_leaf, Axis::Vertical, vec![third], true)
        .expect("split child leaf succeeds");

    assert!(matches!(tree.node(first_leaf), Some(Node::Split { .. })));
    let grandchildren = split_children(&tree, first_leaf);
    assert_eq!(
        grandchildren,
        vec![deeper_leaf, tree.find_tab(first).unwrap().0]
    );
    assert_eq!(tree.node_count(), 5);
    assert_eq!(tree.iter_leaves().count(), 3);
    assert!(tree.leaf_tabs(new_leaf).is_some());
    assert_valid(&tree);
}

#[test]
fn split_leaf_errors_do_not_change_the_tree() {
    let first = TabId::mint();
    let mut tree = Tree::new_with_leaf(vec![first]).expect("non-empty tabs");
    let root = tree.root().expect("root exists");
    let revision = tree.revision();

    assert!(matches!(
        tree.split_leaf(root, Axis::Horizontal, vec![first], false),
        Err(TreeError::TabAlreadyExists { tab }) if tab == first
    ));
    assert_eq!(tree.revision(), revision);
    assert_eq!(tree.node_count(), 1);

    let duplicated = TabId::mint();
    assert!(matches!(
        tree.split_leaf(root, Axis::Vertical, vec![duplicated, duplicated], false),
        Err(TreeError::DuplicateTab { tab }) if tab == duplicated
    ));
    assert_eq!(tree.revision(), revision);

    assert!(matches!(
        tree.split_leaf(root, Axis::Vertical, Vec::new(), false),
        Err(TreeError::InvalidState(_))
    ));
    assert_eq!(tree.revision(), revision);

    let second = TabId::mint();
    tree.split_leaf(root, Axis::Horizontal, vec![second], false)
        .expect("split succeeds");
    let revision = tree.revision();
    assert!(matches!(
        tree.split_leaf(root, Axis::Vertical, vec![TabId::mint()], false),
        Err(TreeError::NotALeaf { node }) if node == root
    ));
    assert_eq!(tree.revision(), revision);

    // 移除新叶子里唯一的 tab 后，root（Split）被 collapse 释放。
    let old_leaf = split_children(&tree, root)[0];
    tree.remove_tab(second).expect("remove second tab");
    assert!(tree.node(root).is_none(), "the split should be released");
    assert_eq!(tree.root(), Some(old_leaf));

    let revision = tree.revision();
    assert!(matches!(
        tree.split_leaf(root, Axis::Horizontal, vec![TabId::mint()], false),
        Err(TreeError::NodeNotFound { node }) if node == root
    ));
    assert_eq!(tree.revision(), revision);
    assert_valid(&tree);
}

#[test]
fn remove_tab_keeps_active_index_valid() {
    let tabs = mint_tabs(3);
    let mut tree = Tree::new_with_leaf(tabs.clone()).expect("non-empty tabs");
    let leaf = tree.root().expect("root exists");
    tree.activate(tabs[1]).expect("activate middle tab");

    let revision = tree.revision();
    tree.remove_tab(tabs[1]).expect("remove middle tab");
    assert_eq!(tree.revision(), revision + 1);
    assert_eq!(tree.leaf_tabs(leaf), Some(&[tabs[0], tabs[2]][..]));
    assert_eq!(tree.active_tab(leaf), Some(tabs[2]));
    assert_valid(&tree);

    tree.remove_tab(tabs[2]).expect("remove last active tab");
    assert_eq!(tree.active_tab(leaf), Some(tabs[0]));
    assert_valid(&tree);
}

#[test]
fn remove_tab_collapses_an_empty_leaf() {
    let first = TabId::mint();
    let second = TabId::mint();
    let mut tree = Tree::new_with_leaf(vec![first]).expect("non-empty tabs");
    let split = tree.root().expect("root exists");
    let new_leaf = tree
        .split_leaf(split, Axis::Vertical, vec![second], false)
        .expect("split succeeds");
    let old_leaf = split_children(&tree, split)[0];

    tree.remove_tab(second).expect("remove second tab");

    assert_eq!(tree.root(), Some(old_leaf));
    assert_eq!(tree.node_count(), 1);
    assert!(tree.node(split).is_none());
    assert!(tree.node(new_leaf).is_none());
    assert_eq!(tree.tab_count(), 1);
    assert_valid(&tree);
}

#[test]
fn remove_tab_promotes_sibling_through_grandparent() {
    let first = TabId::mint();
    let second = TabId::mint();
    let third = TabId::mint();
    let mut tree = Tree::new_with_leaf(vec![first]).expect("non-empty tabs");
    let root = tree.root().expect("root exists");
    let second_leaf = tree
        .split_leaf(root, Axis::Horizontal, vec![second], false)
        .expect("split root succeeds");
    let first_leaf = split_children(&tree, root)[0];
    let third_leaf = tree
        .split_leaf(first_leaf, Axis::Vertical, vec![third], true)
        .expect("split child leaf succeeds");
    assert_eq!(tree.node_count(), 5);

    tree.remove_tab(third).expect("remove third tab");

    assert_eq!(tree.node_count(), 3);
    assert!(tree.node(third_leaf).is_none());
    assert!(
        tree.node(first_leaf).is_none(),
        "the promoted split is released"
    );
    let root_children = split_children(&tree, root);
    assert_eq!(root_children.len(), 2);
    assert!(root_children.contains(&second_leaf));
    assert_eq!(tree.tab_count(), 2);
    assert_eq!(
        tree.find_tab(first).map(|(leaf, _)| leaf),
        Some(root_children[0])
    );
    assert_valid(&tree);
}

#[test]
fn removing_the_last_tab_empties_the_tree() {
    let tab = TabId::mint();
    let mut tree = Tree::new_with_leaf(vec![tab]).expect("non-empty tabs");

    tree.remove_tab(tab).expect("remove the only tab");

    assert_eq!(tree.root(), None);
    assert_eq!(tree.node_count(), 0);
    assert_eq!(tree.tab_count(), 0);
    assert_eq!(tree.iter_leaves().count(), 0);
    assert_valid(&tree);
}

#[test]
fn remove_unknown_tab_errors_without_mutation() {
    let tabs = mint_tabs(2);
    let mut tree = Tree::new_with_leaf(tabs.clone()).expect("non-empty tabs");
    let revision = tree.revision();

    let unknown = TabId::mint();
    assert!(matches!(
        tree.remove_tab(unknown),
        Err(TreeError::TabNotFound { tab }) if tab == unknown
    ));
    assert_eq!(tree.revision(), revision);
    assert_eq!(tree.tab_count(), 2);
    assert_valid(&tree);
}

#[test]
fn set_fraction_rejects_out_of_range_values() {
    let mut tree = Tree::new_with_leaf(mint_tabs(2)).expect("non-empty tabs");
    let root = tree.root().expect("root exists");
    tree.split_leaf(root, Axis::Horizontal, vec![TabId::mint()], false)
        .expect("split succeeds");
    let split = tree.root().expect("root is the split");
    let revision = tree.revision();

    for bad in [-0.1_f32, 1.1, f32::NAN, f32::INFINITY] {
        match tree.set_fraction(split, 0, bad) {
            Err(TreeError::InvalidFraction { index, value }) => {
                assert_eq!(index, 0);
                assert_eq!(value.to_bits(), bad.to_bits());
            }
            other => panic!("expected InvalidFraction for {bad}, got {other:?}"),
        }
        assert_eq!(tree.revision(), revision);
    }
    assert_eq!(split_fractions(&tree, split), vec![0.5, 0.5]);
    assert_valid(&tree);
}

#[test]
fn set_fraction_rescales_siblings() {
    let mut tree = Tree::new_with_leaf(mint_tabs(1)).expect("non-empty tabs");
    let root = tree.root().expect("root exists");
    tree.split_leaf(root, Axis::Horizontal, vec![TabId::mint()], false)
        .expect("split succeeds");
    let split = tree.root().expect("root is the split");
    let revision = tree.revision();

    tree.set_fraction(split, 0, 0.25).expect("valid fraction");
    assert_eq!(tree.revision(), revision + 1);
    let fractions = split_fractions(&tree, split);
    assert!((fractions[0] - 0.25).abs() < 1e-6);
    assert!((fractions[1] - 0.75).abs() < 1e-6);
    assert!((fractions.iter().sum::<f32>() - 1.0).abs() <= 1e-6);
    assert_valid(&tree);

    tree.set_fraction(split, 0, 1.0).expect("1.0 is allowed");
    assert_eq!(split_fractions(&tree, split), vec![1.0, 0.0]);
    assert_valid(&tree);

    tree.set_fraction(split, 1, 0.0).expect("0.0 is allowed");
    assert_eq!(split_fractions(&tree, split), vec![1.0, 0.0]);
    assert_valid(&tree);
}

#[test]
fn set_fraction_rejects_bad_targets() {
    let mut tree = Tree::new_with_leaf(mint_tabs(1)).expect("non-empty tabs");
    let leaf = tree.root().expect("root exists");
    let revision = tree.revision();
    assert!(matches!(
        tree.set_fraction(leaf, 0, 0.5),
        Err(TreeError::NotALeaf { node }) if node == leaf
    ));
    assert_eq!(tree.revision(), revision);

    tree.split_leaf(leaf, Axis::Horizontal, vec![TabId::mint()], false)
        .expect("split succeeds");
    let split = tree.root().expect("root is the split");
    let revision = tree.revision();
    assert!(matches!(
        tree.set_fraction(split, 5, 0.5),
        Err(TreeError::FractionIndexOutOfRange { node, index, len })
            if node == split && index == 5 && len == 2
    ));
    assert_eq!(tree.revision(), revision);
    assert_valid(&tree);
}
