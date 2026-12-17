//! 原子移动 / 并入 / 拆分 / 摘出原语的行为测试。
//!
//! 覆盖：
//! - `append_tab` / `move_tab_to_leaf` / `move_tab_to_split` / `extract_leaf`
//!   的正向行为、错误变体与失败原子性；
//! - 源叶塌缩时目标 `NodeId` 不悬垂（含两级兄弟上提）；
//! - 单 tab 叶子向自身拆分的明确拒绝；
//! - 固定种子 LCG 3000 步随机操作，每步之后 `Tree::validate()` 并核对 tab 账目。

use docking_core::{Axis, Node, NodeId, TabId, Tree, TreeError};

fn mint(count: usize) -> Vec<TabId> {
    (0..count).map(|_| TabId::mint()).collect()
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

fn tabs_of(tree: &Tree, node: NodeId) -> Vec<TabId> {
    tree.leaf_tabs(node)
        .map(<[TabId]>::to_vec)
        .unwrap_or_else(|| panic!("expected a leaf at {node:?}"))
}

fn assert_valid(tree: &Tree) {
    if let Err(errors) = tree.validate() {
        panic!("tree failed validation: {errors:?}");
    }
}

/// 收集从 root DFS 可达的全部 `(NodeId, Node)`，用于精确断言失败后树未变。
fn collect_nodes(tree: &Tree) -> Vec<(NodeId, Node)> {
    fn visit(tree: &Tree, id: NodeId, out: &mut Vec<(NodeId, Node)>) {
        let Some(node) = tree.node(id) else {
            return;
        };
        out.push((id, node.clone()));
        if let Node::Split { children, .. } = node {
            for child in children {
                visit(tree, *child, out);
            }
        }
    }

    let mut out = Vec::new();
    if let Some(root) = tree.root() {
        visit(tree, root, &mut out);
    }
    out
}

type Fingerprint = (u64, usize, usize, Vec<(NodeId, Node)>);

fn fingerprint(tree: &Tree) -> Fingerprint {
    (
        tree.revision(),
        tree.node_count(),
        tree.tab_count(),
        collect_nodes(tree),
    )
}

/// 两叶子的树：`root = Split([left(tabs[0]), right(tabs[1])])`，返回
/// `(tree, root, left, right, tabs)`。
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
// append_tab
// ---------------------------------------------------------------------------

#[test]
fn append_tab_appends_and_activates_new_tab() {
    let tabs = mint(2);
    let mut tree = Tree::new_with_leaf(tabs.clone()).expect("non-empty leaf");
    let leaf = tree.root().expect("root exists");
    let revision = tree.revision();
    let appended = TabId::mint();

    tree.append_tab(leaf, appended).expect("append fresh tab");

    assert_eq!(tree.revision(), revision + 1);
    assert_eq!(tree.node_count(), 1);
    assert_eq!(tree.tab_count(), 3);
    assert_eq!(
        tree.leaf_tabs(leaf),
        Some(&[tabs[0], tabs[1], appended][..])
    );
    assert_eq!(tree.active_tab(leaf), Some(appended));
    assert_eq!(tree.find_tab(appended), Some((leaf, 2)));
    assert_valid(&tree);
}

#[test]
fn append_tab_errors_leave_tree_unchanged() {
    let (mut tree, split, left, right, tabs) = build_two_leaves();
    let before = fingerprint(&tree);

    assert!(matches!(
        tree.append_tab(left, tabs[1]),
        Err(TreeError::TabAlreadyExists { tab }) if tab == tabs[1]
    ));
    assert_eq!(fingerprint(&tree), before);
    assert_valid(&tree);

    assert!(matches!(
        tree.append_tab(split, TabId::mint()),
        Err(TreeError::NotALeaf { node }) if node == split
    ));
    assert_eq!(fingerprint(&tree), before);
    assert_valid(&tree);

    // 塌缩后 `right` 与 `split` 都失效，对其 append 必须是 NodeNotFound 且不动树。
    tree.remove_tab(tabs[1]).expect("remove right's only tab");
    assert_eq!(tree.root(), Some(left));
    let after_collapse = fingerprint(&tree);
    assert!(matches!(
        tree.append_tab(right, TabId::mint()),
        Err(TreeError::NodeNotFound { node }) if node == right
    ));
    assert_eq!(fingerprint(&tree), after_collapse);
    assert_valid(&tree);
}

// ---------------------------------------------------------------------------
// move_tab_to_leaf
// ---------------------------------------------------------------------------

#[test]
fn move_tab_to_leaf_same_leaf_activates_without_structural_change() {
    let tabs = mint(3);
    let mut tree = Tree::new_with_leaf(tabs.clone()).expect("three tabs");
    let leaf = tree.root().expect("root exists");
    assert_eq!(tree.active_tab(leaf), Some(tabs[0]));

    let before_tabs = tree.leaf_tabs(leaf).map(<[TabId]>::to_vec);
    let revision = tree.revision();
    tree.move_tab_to_leaf(tabs[2], leaf)
        .expect("same-leaf move activates");
    assert_eq!(tree.revision(), revision + 1);
    assert_eq!(tree.active_tab(leaf), Some(tabs[2]));
    assert_eq!(tree.leaf_tabs(leaf).map(<[TabId]>::to_vec), before_tabs);
    assert_eq!(tree.node_count(), 1);
    assert_valid(&tree);

    // 已经激活的同一 tab：成功空操作，revision 不变。
    let revision = tree.revision();
    tree.move_tab_to_leaf(tabs[2], leaf)
        .expect("already active is a no-op");
    assert_eq!(tree.revision(), revision);
    assert_eq!(tree.active_tab(leaf), Some(tabs[2]));
    assert_valid(&tree);

    tree.move_tab_to_leaf(tabs[0], leaf)
        .expect("same-leaf move activates another tab");
    assert_eq!(tree.revision(), revision + 1);
    assert_eq!(tree.active_tab(leaf), Some(tabs[0]));
    assert_valid(&tree);
}

#[test]
fn move_tab_to_leaf_across_leaves_moves_and_activates() {
    let tabs = mint(3);
    let mut tree = Tree::new_with_leaf(vec![tabs[0], tabs[1]]).expect("non-empty leaf");
    let root = tree.root().expect("root exists");
    let right = tree
        .split_leaf(root, Axis::Horizontal, vec![tabs[2]], false)
        .expect("split root");
    let left = children_of(&tree, root)[0];
    let revision = tree.revision();

    tree.move_tab_to_leaf(tabs[0], right)
        .expect("cross-leaf move succeeds");

    assert_eq!(tree.revision(), revision + 1);
    assert_eq!(tree.node_count(), 3);
    assert_eq!(tree.tab_count(), 3);
    assert_eq!(tabs_of(&tree, left), vec![tabs[1]]);
    assert_eq!(tree.active_tab(left), Some(tabs[1]));
    assert_eq!(tabs_of(&tree, right), vec![tabs[2], tabs[0]]);
    assert_eq!(tree.active_tab(right), Some(tabs[0]));
    assert_eq!(tree.find_tab(tabs[0]), Some((right, 1)));
    assert_eq!(tree.find_tab(tabs[1]), Some((left, 0)));
    assert_valid(&tree);
}

#[test]
fn move_tab_to_leaf_keeps_target_alive_when_source_collapses() {
    // 源叶与目标叶是兄弟：源叶塌缩后目标叶被上提为 root，NodeId 必须仍然有效。
    let (mut tree, split, left, right, tabs) = build_two_leaves();
    let revision = tree.revision();

    tree.move_tab_to_leaf(tabs[0], right)
        .expect("move into sibling target");

    assert_eq!(tree.revision(), revision + 1);
    assert_eq!(tree.root(), Some(right));
    assert_eq!(tree.node_count(), 1);
    assert!(tree.node(split).is_none());
    assert!(tree.node(left).is_none());
    assert_eq!(tabs_of(&tree, right), vec![tabs[1], tabs[0]]);
    assert_eq!(tree.active_tab(right), Some(tabs[0]));
    assert_eq!(tree.tab_count(), 2);
    assert_valid(&tree);

    // 更深一层：源叶在祖父的子树里，塌缩时父 split 被替换为兄弟，目标仍在原位。
    let deep_tabs = mint(3);
    let mut deep = Tree::new_with_leaf(vec![deep_tabs[0]]).expect("non-empty leaf");
    let root = deep.root().expect("root exists");
    let right = deep
        .split_leaf(root, Axis::Horizontal, vec![deep_tabs[2]], false)
        .expect("split root");
    let left_split = children_of(&deep, root)[0];
    let leaf_b = deep
        .split_leaf(left_split, Axis::Vertical, vec![deep_tabs[1]], false)
        .expect("split left");
    let leaf_a = children_of(&deep, left_split)[0];
    assert_eq!(deep.node_count(), 5);

    let revision = deep.revision();
    deep.move_tab_to_leaf(deep_tabs[0], right)
        .expect("move out of nested single-tab leaf");

    assert_eq!(deep.revision(), revision + 1);
    assert_eq!(deep.root(), Some(root));
    assert_eq!(deep.node_count(), 3);
    assert!(deep.node(left_split).is_none());
    assert!(deep.node(leaf_a).is_none());
    assert_eq!(children_of(&deep, root), vec![leaf_b, right]);
    assert_eq!(tabs_of(&deep, leaf_b), vec![deep_tabs[1]]);
    assert_eq!(tabs_of(&deep, right), vec![deep_tabs[2], deep_tabs[0]]);
    assert_eq!(deep.active_tab(right), Some(deep_tabs[0]));
    assert_valid(&deep);
}

#[test]
fn move_tab_to_leaf_errors_leave_tree_unchanged() {
    let (mut tree, split, _left, right, tabs) = build_two_leaves();
    let unknown = TabId::mint();
    let before = fingerprint(&tree);

    // 目标是 Split。
    assert!(matches!(
        tree.move_tab_to_leaf(tabs[0], split),
        Err(TreeError::NotALeaf { node }) if node == split
    ));
    assert_eq!(fingerprint(&tree), before);
    assert_valid(&tree);

    // tab 不存在。
    assert!(matches!(
        tree.move_tab_to_leaf(unknown, right),
        Err(TreeError::TabNotFound { tab }) if tab == unknown
    ));
    assert_eq!(fingerprint(&tree), before);
    assert_valid(&tree);

    // 文档约定的校验顺序：先校验目标节点，即使 tab 也不存在也先报 NotALeaf。
    assert!(matches!(
        tree.move_tab_to_leaf(unknown, split),
        Err(TreeError::NotALeaf { node }) if node == split
    ));
    assert_eq!(fingerprint(&tree), before);
    assert_valid(&tree);

    // 失效的目标节点。
    tree.remove_tab(tabs[1]).expect("collapse right");
    let after_collapse = fingerprint(&tree);
    assert!(matches!(
        tree.move_tab_to_leaf(tabs[0], right),
        Err(TreeError::NodeNotFound { node }) if node == right
    ));
    assert_eq!(fingerprint(&tree), after_collapse);
    assert_valid(&tree);
}

// ---------------------------------------------------------------------------
// move_tab_to_split
// ---------------------------------------------------------------------------

#[test]
fn move_tab_to_split_same_leaf_multi_tab_splits_after() {
    let tabs = mint(3);
    let mut tree = Tree::new_with_leaf(tabs.clone()).expect("three tabs");
    let leaf = tree.root().expect("root exists");
    tree.activate(tabs[1]).expect("activate middle tab");
    let revision = tree.revision();

    let new_leaf = tree
        .move_tab_to_split(tabs[1], leaf, Axis::Horizontal, false)
        .expect("same-leaf multi-tab split succeeds");

    assert_eq!(tree.revision(), revision + 1);
    assert_eq!(tree.node_count(), 3);
    assert_eq!(tree.tab_count(), 3);
    let children = children_of(&tree, leaf);
    assert_eq!(children.len(), 2);
    assert_eq!(children[1], new_leaf);
    assert_eq!(fractions_of(&tree, leaf), vec![0.5, 0.5]);
    match tree.node(leaf) {
        Some(Node::Split { axis, .. }) => assert_eq!(*axis, Axis::Horizontal),
        other => panic!("target should have become a split, got {other:?}"),
    }
    let old_leaf = children[0];
    assert_eq!(tabs_of(&tree, old_leaf), vec![tabs[0], tabs[2]]);
    assert_eq!(tree.active_tab(old_leaf), Some(tabs[2]));
    assert_eq!(tabs_of(&tree, new_leaf), vec![tabs[1]]);
    assert_eq!(tree.active_tab(new_leaf), Some(tabs[1]));
    assert_eq!(tree.find_tab(tabs[1]), Some((new_leaf, 0)));
    assert_valid(&tree);
}

#[test]
fn move_tab_to_split_same_leaf_multi_tab_splits_before() {
    let tabs = mint(2);
    let mut tree = Tree::new_with_leaf(tabs.clone()).expect("two tabs");
    let leaf = tree.root().expect("root exists");
    tree.activate(tabs[1]).expect("activate second tab");
    let revision = tree.revision();

    let new_leaf = tree
        .move_tab_to_split(tabs[0], leaf, Axis::Vertical, true)
        .expect("same-leaf split before succeeds");

    assert_eq!(tree.revision(), revision + 1);
    let children = children_of(&tree, leaf);
    assert_eq!(children, vec![new_leaf, tree.find_tab(tabs[1]).unwrap().0]);
    match tree.node(leaf) {
        Some(Node::Split { axis, .. }) => assert_eq!(*axis, Axis::Vertical),
        other => panic!("target should have become a split, got {other:?}"),
    }
    assert_eq!(tabs_of(&tree, new_leaf), vec![tabs[0]]);
    assert_eq!(tabs_of(&tree, children[1]), vec![tabs[1]]);
    assert_eq!(tree.active_tab(children[1]), Some(tabs[1]));
    assert_valid(&tree);
}

#[test]
fn move_tab_to_split_cross_leaf_splits_target() {
    // 源叶是目标叶的兄弟且只有一个 tab：摘走后父 split 塌缩，目标叶被上提为
    // root 后原地变成 Split，返回承载被移动 tab 的新叶。
    let (mut tree, split, left, right, tabs) = build_two_leaves();
    let revision = tree.revision();

    let new_leaf = tree
        .move_tab_to_split(tabs[0], right, Axis::Vertical, false)
        .expect("cross-leaf split into sibling target");

    assert_eq!(tree.revision(), revision + 1);
    assert_eq!(tree.root(), Some(right));
    assert_eq!(tree.node_count(), 3);
    assert!(tree.node(split).is_none());
    assert!(tree.node(left).is_none());
    let children = children_of(&tree, right);
    assert_eq!(children.len(), 2);
    assert_eq!(children[1], new_leaf);
    assert_eq!(tabs_of(&tree, children[0]), vec![tabs[1]]);
    assert_eq!(tabs_of(&tree, new_leaf), vec![tabs[0]]);
    assert_eq!(tree.active_tab(new_leaf), Some(tabs[0]));
    match tree.node(right) {
        Some(Node::Split { axis, .. }) => assert_eq!(*axis, Axis::Vertical),
        other => panic!("target should have become a split, got {other:?}"),
    }
    assert_eq!(tree.tab_count(), 2);
    assert_valid(&tree);

    // 源叶还有别的 tab：源叶不塌缩，目标叶变成 Split 成为 root 的另一个孩子。
    let cross = mint(3);
    let mut tree = Tree::new_with_leaf(vec![cross[0], cross[1]]).expect("non-empty leaf");
    let root = tree.root().expect("root exists");
    let target = tree
        .split_leaf(root, Axis::Vertical, vec![cross[2]], false)
        .expect("split root");
    let source = children_of(&tree, root)[0];
    let revision = tree.revision();

    let new_leaf = tree
        .move_tab_to_split(cross[0], target, Axis::Horizontal, true)
        .expect("split into separate target");

    assert_eq!(tree.revision(), revision + 1);
    assert_eq!(tree.node_count(), 5);
    assert_eq!(tree.root(), Some(root));
    assert_eq!(children_of(&tree, root), vec![source, target]);
    assert_eq!(tabs_of(&tree, source), vec![cross[1]]);
    let target_children = children_of(&tree, target);
    assert_eq!(
        target_children,
        vec![new_leaf, tree.find_tab(cross[2]).unwrap().0]
    );
    assert_eq!(tabs_of(&tree, new_leaf), vec![cross[0]]);
    assert_eq!(tabs_of(&tree, target_children[1]), vec![cross[2]]);
    assert_eq!(fractions_of(&tree, target), vec![0.5, 0.5]);
    match tree.node(target) {
        Some(Node::Split { axis, .. }) => assert_eq!(*axis, Axis::Horizontal),
        other => panic!("target should have become a split, got {other:?}"),
    }
    assert_eq!(tree.tab_count(), 3);
    assert_valid(&tree);
}

#[test]
fn move_tab_to_split_rejects_single_tab_self_split_atomically() {
    let tab = TabId::mint();
    let mut tree = Tree::new_with_leaf(vec![tab]).expect("single tab leaf");
    let root = tree.root().expect("root exists");
    let before = fingerprint(&tree);

    for (axis, insert_before) in [
        (Axis::Horizontal, false),
        (Axis::Horizontal, true),
        (Axis::Vertical, false),
        (Axis::Vertical, true),
    ] {
        assert!(matches!(
            tree.move_tab_to_split(tab, root, axis, insert_before),
            Err(TreeError::SingleTabSelfSplit { node }) if node == root
        ));
        assert_eq!(
            fingerprint(&tree),
            before,
            "failed self-split must not mutate the tree ({axis:?}, before={insert_before})"
        );
        assert_valid(&tree);
    }

    // 嵌套场景下报错的 node 必须是传入的目标叶子。
    let (mut nested, _split, left, _right, tabs) = build_two_leaves();
    let before = fingerprint(&nested);
    assert!(matches!(
        nested.move_tab_to_split(tabs[0], left, Axis::Horizontal, false),
        Err(TreeError::SingleTabSelfSplit { node }) if node == left
    ));
    assert_eq!(fingerprint(&nested), before);
    assert_valid(&nested);
}

#[test]
fn move_tab_to_split_errors_leave_tree_unchanged() {
    let (mut tree, split, _left, right, tabs) = build_two_leaves();
    let unknown = TabId::mint();
    let before = fingerprint(&tree);

    assert!(matches!(
        tree.move_tab_to_split(tabs[0], split, Axis::Horizontal, false),
        Err(TreeError::NotALeaf { node }) if node == split
    ));
    assert_eq!(fingerprint(&tree), before);
    assert_valid(&tree);

    assert!(matches!(
        tree.move_tab_to_split(unknown, right, Axis::Vertical, true),
        Err(TreeError::TabNotFound { tab }) if tab == unknown
    ));
    assert_eq!(fingerprint(&tree), before);
    assert_valid(&tree);

    // 先校验目标：无效目标 + 未知 tab 报 NotALeaf。
    assert!(matches!(
        tree.move_tab_to_split(unknown, split, Axis::Vertical, true),
        Err(TreeError::NotALeaf { node }) if node == split
    ));
    assert_eq!(fingerprint(&tree), before);
    assert_valid(&tree);

    // 摘除 right 后 root 与 right 失效，再对失效目标拆分必须原子失败。
    tree.extract_leaf(right).expect("extract right leaf");
    let after_extract = fingerprint(&tree);
    assert!(matches!(
        tree.move_tab_to_split(tabs[0], right, Axis::Horizontal, false),
        Err(TreeError::NodeNotFound { node }) if node == right
    ));
    assert_eq!(fingerprint(&tree), after_extract);
    assert_valid(&tree);
}

// ---------------------------------------------------------------------------
// extract_leaf
// ---------------------------------------------------------------------------

#[test]
fn extract_leaf_root_empties_the_tree_and_returns_tabs() {
    let tabs = mint(2);
    let mut tree = Tree::new_with_leaf(tabs.clone()).expect("two tabs");
    let root = tree.root().expect("root exists");
    let revision = tree.revision();

    let extracted = tree.extract_leaf(root).expect("extract root leaf");

    assert_eq!(extracted, tabs);
    assert_eq!(tree.revision(), revision + 1);
    assert_eq!(tree.root(), None);
    assert_eq!(tree.node_count(), 0);
    assert_eq!(tree.tab_count(), 0);
    assert_eq!(tree.iter_leaves().count(), 0);
    assert!(tree.node(root).is_none());
    for tab in &tabs {
        assert_eq!(tree.find_tab(*tab), None);
    }
    assert_valid(&tree);

    // 空树上用失效 id 再摘出：NodeNotFound，状态与 revision 不变。
    let before = fingerprint(&tree);
    assert!(matches!(
        tree.extract_leaf(root),
        Err(TreeError::NodeNotFound { node }) if node == root
    ));
    assert_eq!(fingerprint(&tree), before);
    assert_valid(&tree);
}

#[test]
fn extract_leaf_collapses_parent_and_promotes_sibling() {
    // 两叶子：摘出 left 后父 split 塌缩，right 上提为 root。
    let (mut tree, split, left, right, tabs) = build_two_leaves();
    let revision = tree.revision();

    let extracted = tree.extract_leaf(left).expect("extract left leaf");

    assert_eq!(extracted, vec![tabs[0]]);
    assert_eq!(tree.revision(), revision + 1);
    assert_eq!(tree.root(), Some(right));
    assert_eq!(tree.node_count(), 1);
    assert_eq!(tree.tab_count(), 1);
    assert!(tree.node(split).is_none());
    assert!(tree.node(left).is_none());
    assert_eq!(tabs_of(&tree, right), vec![tabs[1]]);
    assert_valid(&tree);

    // 再把 right 摘掉：整树变空。
    let extracted = tree.extract_leaf(right).expect("extract promoted root");
    assert_eq!(extracted, vec![tabs[1]]);
    assert_eq!(tree.root(), None);
    assert_eq!(tree.node_count(), 0);
    assert_eq!(tree.tab_count(), 0);
    assert_valid(&tree);

    // 两级：摘出孙子叶，父 split 塌缩，兄弟上提进祖父的孩子列表。
    let deep_tabs = mint(3);
    let mut deep = Tree::new_with_leaf(vec![deep_tabs[0]]).expect("non-empty leaf");
    let root = deep.root().expect("root exists");
    let right = deep
        .split_leaf(root, Axis::Horizontal, vec![deep_tabs[2]], false)
        .expect("split root");
    let left_split = children_of(&deep, root)[0];
    let leaf_b = deep
        .split_leaf(left_split, Axis::Vertical, vec![deep_tabs[1]], false)
        .expect("split left");
    let leaf_a = children_of(&deep, left_split)[0];
    let revision = deep.revision();

    let extracted = deep.extract_leaf(leaf_a).expect("extract nested leaf");

    assert_eq!(extracted, vec![deep_tabs[0]]);
    assert_eq!(deep.revision(), revision + 1);
    assert_eq!(deep.root(), Some(root));
    assert_eq!(deep.node_count(), 3);
    assert!(deep.node(left_split).is_none());
    assert!(deep.node(leaf_a).is_none());
    assert_eq!(children_of(&deep, root), vec![leaf_b, right]);
    assert_eq!(fractions_of(&deep, root), vec![0.5, 0.5]);
    assert_eq!(tabs_of(&deep, leaf_b), vec![deep_tabs[1]]);
    assert_eq!(tabs_of(&deep, right), vec![deep_tabs[2]]);
    assert_valid(&deep);
}

#[test]
fn extract_leaf_returns_all_tabs_of_a_multi_tab_leaf() {
    let tabs = mint(4);
    let mut tree = Tree::new_with_leaf(vec![tabs[0], tabs[1], tabs[2]]).expect("three tabs");
    let root = tree.root().expect("root exists");
    tree.activate(tabs[2]).expect("activate last tab");
    let right = tree
        .split_leaf(root, Axis::Vertical, vec![tabs[3]], false)
        .expect("split root");
    let left = children_of(&tree, root)[0];
    let revision = tree.revision();

    let extracted = tree.extract_leaf(left).expect("extract multi-tab leaf");

    assert_eq!(extracted, vec![tabs[0], tabs[1], tabs[2]]);
    assert_eq!(tree.revision(), revision + 1);
    assert_eq!(tree.root(), Some(right));
    assert_eq!(tree.node_count(), 1);
    assert_eq!(tree.tab_count(), 1);
    assert!(tree.node(left).is_none());
    for tab in &tabs[..3] {
        assert_eq!(tree.find_tab(*tab), None);
    }
    assert_eq!(tree.find_tab(tabs[3]), Some((right, 0)));
    assert_valid(&tree);
}

#[test]
fn extract_leaf_errors_leave_tree_unchanged() {
    let (mut tree, split, left, right, tabs) = build_two_leaves();
    let before = fingerprint(&tree);

    assert!(matches!(
        tree.extract_leaf(split),
        Err(TreeError::NotALeaf { node }) if node == split
    ));
    assert_eq!(fingerprint(&tree), before);
    assert_valid(&tree);

    tree.extract_leaf(left).expect("extract left leaf");
    let after_extract = fingerprint(&tree);
    assert!(matches!(
        tree.extract_leaf(split),
        Err(TreeError::NodeNotFound { node }) if node == split
    ));
    assert_eq!(fingerprint(&tree), after_extract);
    assert_valid(&tree);
    assert_eq!(tree.root(), Some(right));
    assert_eq!(tabs_of(&tree, right), vec![tabs[1]]);
}

// ---------------------------------------------------------------------------
// 固定种子 LCG 随机序列
// ---------------------------------------------------------------------------

/// 固定种子（写进测试以便复现）：3000 步随机 append / move / split / extract。
const RANDOM_SEED: u64 = 0xD0C1_0008_0000_3000;
const RANDOM_STEPS: usize = 3_000;

/// 手写 64 位 LCG（Knuth / MMIX 参数），与 `randomized_ops.rs` 保持同一实现。
struct Lcg {
    state: u64,
}

impl Lcg {
    fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self
            .state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        self.state
    }

    fn next_u32(&mut self) -> u32 {
        (self.next_u64() >> 33) as u32
    }

    fn below(&mut self, upper: usize) -> usize {
        assert!(upper > 0, "upper bound must be positive");
        (self.next_u32() as usize) % upper
    }
}

fn collect_leaves(tree: &Tree) -> Vec<NodeId> {
    tree.iter_leaves().map(|(id, _)| id).collect()
}

fn pick_leaf(tree: &Tree, rng: &mut Lcg) -> Option<NodeId> {
    let leaves = collect_leaves(tree);
    if leaves.is_empty() {
        None
    } else {
        Some(leaves[rng.below(leaves.len())])
    }
}

fn remove_live(live: &mut Vec<TabId>, tab: TabId) -> bool {
    match live.iter().position(|candidate| *candidate == tab) {
        Some(position) => {
            live.swap_remove(position);
            true
        }
        None => false,
    }
}

#[test]
fn randomized_move_operations_preserve_invariants() {
    let mut rng = Lcg::new(RANDOM_SEED);
    let mut tree = Tree::new();
    let mut live: Vec<TabId> = Vec::new();
    let mut detached: Vec<TabId> = Vec::new();

    for step in 0..RANDOM_STEPS {
        match rng.below(100) {
            0..=9 => {
                // 新 tab 追加到随机叶子；空树时用 new_with_leaf 启动。
                let tab = TabId::mint();
                if let Some(leaf) = pick_leaf(&tree, &mut rng) {
                    let revision = tree.revision();
                    tree.append_tab(leaf, tab)
                        .expect("fresh tab can always be appended");
                    assert_eq!(tree.revision(), revision + 1);
                } else {
                    tree = Tree::new_with_leaf(vec![tab]).expect("single tab leaf");
                    assert_eq!(tree.revision(), 1);
                }
                live.push(tab);
            }
            10..=24 => {
                // 把已摘出的 tab 重新并入随机叶子（或空树启动），没有则 mint 新的。
                let tab = if detached.is_empty() {
                    TabId::mint()
                } else {
                    let index = rng.below(detached.len());
                    detached.swap_remove(index)
                };
                if let Some(leaf) = pick_leaf(&tree, &mut rng) {
                    let revision = tree.revision();
                    tree.append_tab(leaf, tab)
                        .expect("out-of-tree tab can always be appended");
                    assert_eq!(tree.revision(), revision + 1);
                } else {
                    tree = Tree::new_with_leaf(vec![tab]).expect("single tab leaf");
                    assert_eq!(tree.revision(), 1);
                }
                live.push(tab);
            }
            25..=42 => {
                // move_tab_to_leaf：随机活 tab -> 随机叶子。
                if !live.is_empty() {
                    if let Some(leaf) = pick_leaf(&tree, &mut rng) {
                        let tab = live[rng.below(live.len())];
                        let revision = tree.revision();
                        tree.move_tab_to_leaf(tab, leaf)
                            .expect("move between live leaves succeeds");
                        assert!(
                            tree.revision() == revision || tree.revision() == revision + 1,
                            "step {step}: move_tab_to_leaf revision delta must be 0 or 1"
                        );
                        assert_eq!(
                            tree.find_tab(tab).map(|(owner, _)| owner == leaf),
                            Some(true),
                            "step {step}: moved tab must end up in target leaf"
                        );
                    }
                }
            }
            43..=60 => {
                // move_tab_to_split：单 tab 叶子向自身拆分必须原子失败。
                if !live.is_empty() {
                    if let Some(leaf) = pick_leaf(&tree, &mut rng) {
                        let tab = live[rng.below(live.len())];
                        let axis = if rng.below(2) == 0 {
                            Axis::Horizontal
                        } else {
                            Axis::Vertical
                        };
                        let insert_before = rng.below(2) == 0;
                        let single_self = match tree.find_tab(tab) {
                            Some((owner, _)) if owner == leaf => {
                                matches!(tree.leaf_tabs(leaf), Some(tabs) if tabs.len() == 1)
                            }
                            _ => false,
                        };
                        let revision = tree.revision();
                        match tree.move_tab_to_split(tab, leaf, axis, insert_before) {
                            Ok(new_leaf) => {
                                assert!(
                                    !single_self,
                                    "step {step}: single-tab self split must be rejected"
                                );
                                assert_eq!(tree.revision(), revision + 1);
                                assert_eq!(tree.leaf_tabs(new_leaf), Some(&[tab][..]));
                                assert_eq!(tree.active_tab(new_leaf), Some(tab));
                            }
                            Err(TreeError::SingleTabSelfSplit { node }) => {
                                assert!(single_self, "step {step}: unexpected SingleTabSelfSplit");
                                assert_eq!(node, leaf);
                                assert_eq!(tree.revision(), revision);
                            }
                            Err(error) => {
                                panic!("step {step}: unexpected move_tab_to_split error {error:?}")
                            }
                        }
                    }
                }
            }
            61..=90 => {
                // extract_leaf：摘出整片叶子，把 tabs 移出树等待后续再并入。
                if let Some(leaf) = pick_leaf(&tree, &mut rng) {
                    let expected = tabs_of(&tree, leaf);
                    let revision = tree.revision();
                    let extracted = tree.extract_leaf(leaf).expect("extract a live leaf");
                    assert_eq!(extracted, expected);
                    assert_eq!(tree.revision(), revision + 1);
                    assert!(
                        tree.node(leaf).is_none(),
                        "step {step}: extracted leaf is freed"
                    );
                    for tab in extracted {
                        assert!(
                            remove_live(&mut live, tab),
                            "step {step}: extracted tab was not tracked as live"
                        );
                        detached.push(tab);
                    }
                }
            }
            _ => {
                // 重复 append 必须失败且不改变树。
                if !live.is_empty() {
                    if let Some(leaf) = pick_leaf(&tree, &mut rng) {
                        let tab = live[rng.below(live.len())];
                        let before = fingerprint(&tree);
                        assert!(
                            matches!(
                                tree.append_tab(leaf, tab),
                                Err(TreeError::TabAlreadyExists { tab: existing }) if existing == tab
                            ),
                            "step {step}: duplicate append must fail with TabAlreadyExists"
                        );
                        assert_eq!(
                            fingerprint(&tree),
                            before,
                            "step {step}: failed append must not mutate the tree"
                        );
                    }
                }
            }
        }

        if let Err(errors) = tree.validate() {
            panic!("seed {RANDOM_SEED:#x} step {step}: validation failed: {errors:?}");
        }
        assert_eq!(
            tree.tab_count(),
            live.len(),
            "seed {RANDOM_SEED:#x} step {step}: tab_count mismatch"
        );
        for tab in &live {
            assert!(
                tree.find_tab(*tab).is_some(),
                "seed {RANDOM_SEED:#x} step {step}: live tab missing from tree"
            );
        }
        for tab in &detached {
            assert!(
                tree.find_tab(*tab).is_none(),
                "seed {RANDOM_SEED:#x} step {step}: detached tab still in tree"
            );
        }
    }

    assert!(
        live.len() + detached.len() >= 2,
        "random sequence should exercise a non-trivial number of tabs"
    );
}
