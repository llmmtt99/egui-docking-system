//! 整窗浮窗对接、浮窗内激活 / 关闭 / 分隔条比例操作。

use docking_core::{
    Axis, ClosePolicy, DockSpace, LeafDragPolicy, LeafDropPolicy, LeafPolicy, Node, NodeId,
    PolicyViolation, SurfaceError, SurfaceId, TabId, Tree, TreeError, WindowState,
};

fn mint(count: usize) -> Vec<TabId> {
    (0..count).map(|_| TabId::mint()).collect()
}

fn leaf_tree(tabs: Vec<TabId>) -> Tree {
    Tree::new_with_leaf(tabs).expect("non-empty unique tabs")
}

fn tree_of(space: &DockSpace, surface: Option<SurfaceId>) -> &Tree {
    match surface {
        None => space.main(),
        Some(id) => space.floating(id).expect("floating exists").tree(),
    }
}

fn layout_leaves(tree: &Tree) -> Vec<NodeId> {
    fn visit(tree: &Tree, id: NodeId, out: &mut Vec<NodeId>) {
        match tree.node(id) {
            Some(Node::Leaf { .. }) => out.push(id),
            Some(Node::Split { children, .. }) => {
                for child in children {
                    visit(tree, *child, out);
                }
            }
            None => {}
        }
    }
    let mut out = Vec::new();
    if let Some(root) = tree.root() {
        visit(tree, root, &mut out);
    }
    out
}

fn leaves_of(space: &DockSpace, surface: Option<SurfaceId>) -> Vec<NodeId> {
    layout_leaves(tree_of(space, surface))
}

fn find_leaf_with_tab(tree: &Tree, tab: TabId) -> NodeId {
    tree.find_tab(tab)
        .unwrap_or_else(|| panic!("tab {tab:?} not found"))
        .0
}

/// 通过公开 API 产生一个 generation 很高的失效 `SurfaceId`。
fn stale_surface() -> SurfaceId {
    let mut space = DockSpace::new(Tree::new());
    let mut stale = None;
    for _ in 0..64 {
        let tab = TabId::mint();
        space
            .main_mut()
            .split_root(Axis::Horizontal, vec![tab], false)
            .expect("root leaf");
        let float = space
            .tear_out_tab(tab, WindowState::default())
            .expect("tear out");
        space
            .set_close_policy(float, ClosePolicy::Delete)
            .expect("delete policy");
        space.close_floating(float).expect("close delete");
        stale = Some(float);
    }
    stale.expect("loop runs at least once")
}

type NodeFp = Vec<(NodeId, Node)>;
type TreeFp = (u64, usize, usize, NodeFp);
type SpaceFp = (
    TreeFp,
    usize,
    u64,
    Option<SurfaceId>,
    Vec<(SurfaceId, WindowState, TreeFp)>,
);

fn tree_fp(tree: &Tree) -> TreeFp {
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

fn space_fp(space: &DockSpace) -> SpaceFp {
    let floats = space
        .floating_ids_by_z_order()
        .into_iter()
        .map(|id| {
            let floating = space.floating(id).expect("floating exists");
            (id, *floating.window(), tree_fp(floating.tree()))
        })
        .collect();
    (
        tree_fp(space.main()),
        space.floating_count(),
        space.next_z_order(),
        space.focused(),
        floats,
    )
}

fn assert_valid(space: &DockSpace) {
    if let Err(errors) = space.validate_all() {
        panic!("space validation failed: {errors:?}");
    }
}

/// 构造两个浮窗：F1 为 `[a, b]`（激活 b），F2 为 `[c]`，主树为空。
fn two_floats() -> (DockSpace, SurfaceId, SurfaceId, Vec<TabId>) {
    let tabs = mint(3);
    let mut main = leaf_tree(vec![tabs[0], tabs[1]]);
    main.activate(tabs[1]).expect("activate b");
    let root = main.root().expect("root");
    let second_leaf = main
        .split_leaf(root, Axis::Horizontal, vec![tabs[2]], false)
        .expect("split c");
    let first_leaf = layout_leaves(&main)[0];
    let mut space = DockSpace::new(main);
    let first = space
        .tear_out_leaf(first_leaf, WindowState::default())
        .expect("float first");
    let second = space
        .tear_out_leaf(second_leaf, WindowState::default())
        .expect("float second");
    assert_eq!(space.main().root(), None);
    (space, first, second, tabs)
}

#[test]
fn dock_floating_to_floating_leaf_and_split_variants() {
    // 整窗并入目标叶子：源单叶的 tabs 按序追加，目标策略保留，源外壳销毁。
    let (mut space, first, second, tabs) = two_floats();
    let first_leaf = tree_of(&space, Some(first)).root().expect("root");
    let second_leaf = tree_of(&space, Some(second)).root().expect("root");
    let source_policy = LeafPolicy::new(LeafDropPolicy::SplitOnly, LeafDragPolicy::NoFloat);
    let target_policy = LeafPolicy::new(LeafDropPolicy::AllowAll, LeafDragPolicy::Locked);
    space
        .set_leaf_policy(Some(first), first_leaf, source_policy)
        .expect("source policy");
    space
        .set_leaf_policy(Some(second), second_leaf, target_policy)
        .expect("target policy");
    space
        .activate_in_floating(first, first_leaf, tabs[0])
        .expect("activate source active tab a");
    space.bring_to_front(first).expect("focus first");
    let second_rev = tree_of(&space, Some(second)).revision();
    space
        .dock_floating_to_floating_leaf(first, second, second_leaf)
        .expect("dock first float into second leaf");
    assert!(space.floating(first).is_none());
    assert_eq!(space.floating_count(), 1);
    assert_eq!(space.focused(), Some(second));
    assert_eq!(tree_of(&space, Some(second)).revision(), second_rev + 1);
    let tree = tree_of(&space, Some(second));
    assert_eq!(
        tree.leaf_tabs(second_leaf),
        Some(&[tabs[2], tabs[0], tabs[1]][..])
    );
    assert_eq!(
        tree.active_tab(second_leaf),
        Some(tabs[0]),
        "single-leaf source keeps its active tab inside the appended segment"
    );
    assert_eq!(tree.leaf_policy(second_leaf), Some(target_policy));
    assert_valid(&space);

    // 整窗拆分：单叶来源继承 active 与策略；目标叶子保留策略。
    let (mut space, first, second, tabs) = two_floats();
    let first_leaf = tree_of(&space, Some(first)).root().expect("root");
    let second_leaf = tree_of(&space, Some(second)).root().expect("root");
    let source_policy = LeafPolicy::new(LeafDropPolicy::SplitOnly, LeafDragPolicy::NoFloat);
    let target_policy = LeafPolicy::new(LeafDropPolicy::SplitOnly, LeafDragPolicy::Locked);
    space
        .set_leaf_policy(Some(first), first_leaf, source_policy)
        .expect("source policy");
    space
        .set_leaf_policy(Some(second), second_leaf, target_policy)
        .expect("target policy");
    space.bring_to_front(first).expect("focus first");
    let second_rev = tree_of(&space, Some(second)).revision();
    let new_leaf = space
        .dock_floating_to_floating_split(first, second, second_leaf, Axis::Vertical, true)
        .expect("dock first float beside second leaf");
    assert!(space.floating(first).is_none());
    assert_eq!(space.focused(), Some(second));
    assert_eq!(tree_of(&space, Some(second)).revision(), second_rev + 1);
    let tree = tree_of(&space, Some(second));
    assert_eq!(tree.leaf_policy(new_leaf), Some(source_policy));
    assert_eq!(tree.leaf_tabs(new_leaf), Some(&[tabs[0], tabs[1]][..]));
    assert_eq!(tree.active_tab(new_leaf), Some(tabs[1]));
    let children = match tree.node(second_leaf) {
        Some(Node::Split { axis, children, .. }) => {
            assert_eq!(*axis, Axis::Vertical);
            children.clone()
        }
        other => panic!("expected split at target leaf, got {other:?}"),
    };
    assert_eq!(children[0], new_leaf);
    assert_eq!(tree.leaf_tabs(children[1]), Some(&[tabs[2]][..]));
    assert_eq!(tree.leaf_policy(children[1]), Some(target_policy));
    assert_valid(&space);

    // 多叶来源展平：新叶采用默认策略，激活项为最后一个 tab。
    let tabs = mint(3);
    let mut space = DockSpace::new(leaf_tree(vec![tabs[0], tabs[1], tabs[2]]));
    let first = space
        .tear_out_tab(tabs[0], WindowState::default())
        .expect("float a");
    let second = space
        .tear_out_tab(tabs[2], WindowState::default())
        .expect("float c");
    let first_leaf = tree_of(&space, Some(first)).root().expect("root");
    let _ = space
        .move_tab_to_floating_split(tabs[1], first, first_leaf, Axis::Horizontal, false)
        .expect("build two-leaf floating source");
    let source_leaves = leaves_of(&space, Some(first));
    let custom = LeafPolicy::new(LeafDropPolicy::DenyAll, LeafDragPolicy::NoFloat);
    for leaf in &source_leaves {
        space
            .set_leaf_policy(Some(first), *leaf, custom)
            .expect("set multi-leaf source policy");
    }
    let second_leaf = tree_of(&space, Some(second)).root().expect("root");
    let new_leaf = space
        .dock_floating_to_floating_split(first, second, second_leaf, Axis::Horizontal, false)
        .expect("dock multi-leaf source split");
    assert!(space.floating(first).is_none());
    let tree = tree_of(&space, Some(second));
    assert_eq!(tree.leaf_tabs(new_leaf), Some(&[tabs[0], tabs[1]][..]));
    assert_eq!(tree.active_tab(new_leaf), Some(tabs[1]));
    assert_eq!(tree.leaf_policy(new_leaf), Some(LeafPolicy::default()));
    let children = match tree.node(second_leaf) {
        Some(Node::Split { children, .. }) => children.clone(),
        other => panic!("expected split, got {other:?}"),
    };
    assert_eq!(tree.leaf_tabs(children[0]), Some(&[tabs[2]][..]));
    assert_eq!(children[1], new_leaf);
    assert_valid(&space);

    // 自合并拒绝；源受限集合拒绝；目标策略拒绝；全部原子。
    let (mut space, first, second, _tabs) = two_floats();
    let first_leaf = tree_of(&space, Some(first)).root().expect("root");
    let second_leaf = tree_of(&space, Some(second)).root().expect("root");
    let before = space_fp(&space);
    assert_eq!(
        space.dock_floating_to_floating_leaf(second, second, second_leaf),
        Err(SurfaceError::SelfDock { surface: second })
    );
    assert_eq!(
        space.dock_floating_to_floating_split(second, second, second_leaf, Axis::Horizontal, true),
        Err(SurfaceError::SelfDock { surface: second })
    );
    assert_eq!(space_fp(&space), before);

    for drag in [LeafDragPolicy::StayInLeaf, LeafDragPolicy::Locked] {
        space
            .set_leaf_policy(
                Some(first),
                first_leaf,
                LeafPolicy::new(LeafDropPolicy::AllowAll, drag),
            )
            .expect("restrict source float");
        let before = space_fp(&space);
        let expected = SurfaceError::Tree(TreeError::OperationForbidden {
            node: first_leaf,
            violation: PolicyViolation::MoveForbidden,
        });
        assert_eq!(
            space.dock_floating_to_floating_leaf(first, second, second_leaf),
            Err(expected.clone())
        );
        assert_eq!(
            space.dock_floating_to_floating_split(
                first,
                second,
                second_leaf,
                Axis::Horizontal,
                true
            ),
            Err(expected)
        );
        assert_eq!(space_fp(&space), before);
    }

    space
        .set_leaf_policy(Some(first), first_leaf, LeafPolicy::default())
        .expect("reset source");
    space
        .set_leaf_policy(
            Some(second),
            second_leaf,
            LeafPolicy::new(LeafDropPolicy::SplitOnly, LeafDragPolicy::Free),
        )
        .expect("SplitOnly target");
    let before = space_fp(&space);
    assert_eq!(
        space.dock_floating_to_floating_leaf(first, second, second_leaf),
        Err(SurfaceError::Tree(TreeError::OperationForbidden {
            node: second_leaf,
            violation: PolicyViolation::AppendForbidden,
        }))
    );
    assert_eq!(space_fp(&space), before);

    space
        .set_leaf_policy(
            Some(second),
            second_leaf,
            LeafPolicy::new(LeafDropPolicy::DenyAll, LeafDragPolicy::Free),
        )
        .expect("DenyAll target");
    let before = space_fp(&space);
    assert_eq!(
        space.dock_floating_to_floating_split(first, second, second_leaf, Axis::Horizontal, true),
        Err(SurfaceError::Tree(TreeError::OperationForbidden {
            node: second_leaf,
            violation: PolicyViolation::SplitForbidden,
        }))
    );
    assert_eq!(space_fp(&space), before);

    let stale = stale_surface();
    assert_eq!(
        space.dock_floating_to_floating_leaf(first, stale, second_leaf),
        Err(SurfaceError::SurfaceNotFound { surface: stale })
    );
    assert_eq!(space_fp(&space), before);
    assert_valid(&space);
}

#[test]
fn dock_floating_to_root_split_variants_and_errors() {
    // 浮窗 -> 非空主树根边缘：新叶继承源单叶策略与 active，焦点回到主 surface。
    let tabs = mint(2);
    let mut main = leaf_tree(vec![tabs[0]]);
    let float_leaf_tabs = vec![tabs[1], TabId::mint()];
    let float_tab_b = float_leaf_tabs[1];
    let root = main.root().expect("root");
    let float_leaf_main = main
        .split_leaf(root, Axis::Horizontal, float_leaf_tabs.clone(), false)
        .expect("split float leaf into main");
    main.activate(float_tab_b)
        .expect("activate floating leaf active tab");
    let source_policy = LeafPolicy::new(LeafDropPolicy::DenyAll, LeafDragPolicy::NoFloat);
    let remaining_leaf = layout_leaves(&main)[0];
    let mut space = DockSpace::new(main);
    let float = space
        .tear_out_leaf(float_leaf_main, WindowState::default())
        .expect("float leaf");
    let floated_leaf = tree_of(&space, Some(float)).root().expect("root");
    space
        .set_leaf_policy(Some(float), floated_leaf, source_policy)
        .expect("source policy");
    assert_eq!(space.focused(), Some(float));
    let main_rev = space.main().revision();
    let new_leaf = space
        .dock_floating_to_root_split(float, None, Axis::Vertical, true)
        .expect("dock float to main root split");
    assert!(space.floating(float).is_none());
    assert_eq!(space.focused(), None);
    assert_eq!(space.main().revision(), main_rev + 1);
    let root = space.main().root().expect("root");
    let children = match space.main().node(root) {
        Some(Node::Split { axis, children, .. }) => {
            assert_eq!(*axis, Axis::Vertical);
            children.clone()
        }
        other => panic!("expected split root, got {other:?}"),
    };
    assert_eq!(children, vec![new_leaf, remaining_leaf]);
    assert_eq!(space.main().leaf_tabs(new_leaf), Some(&float_leaf_tabs[..]));
    assert_eq!(space.main().active_tab(new_leaf), Some(float_tab_b));
    assert_eq!(space.main().leaf_policy(new_leaf), Some(source_policy));
    assert_valid(&space);

    // 浮窗 -> 目标浮窗根边缘。
    let (mut space, first, second, tabs) = two_floats();
    let first_leaf = tree_of(&space, Some(first)).root().expect("root");
    let second_leaf = tree_of(&space, Some(second)).root().expect("root");
    let source_policy = LeafPolicy::new(LeafDropPolicy::SplitOnly, LeafDragPolicy::NoFloat);
    space
        .set_leaf_policy(Some(first), first_leaf, source_policy)
        .expect("source policy");
    space.bring_to_front(first).expect("focus first");
    let second_rev = tree_of(&space, Some(second)).revision();
    let new_leaf = space
        .dock_floating_to_root_split(first, Some(second), Axis::Horizontal, false)
        .expect("dock float into float root split");
    assert!(space.floating(first).is_none());
    assert_eq!(space.focused(), Some(second));
    assert_eq!(tree_of(&space, Some(second)).revision(), second_rev + 1);
    let tree = tree_of(&space, Some(second));
    let children = match tree.root() {
        Some(root) => match tree.node(root) {
            Some(Node::Split { children, .. }) => children.clone(),
            other => panic!("expected split, got {other:?}"),
        },
        None => panic!("expected root"),
    };
    assert_eq!(children, vec![second_leaf, new_leaf]);
    assert_eq!(tree.leaf_tabs(new_leaf), Some(&[tabs[0], tabs[1]][..]));
    assert_eq!(tree.active_tab(new_leaf), Some(tabs[1]));
    assert_eq!(tree.leaf_policy(new_leaf), Some(source_policy));
    assert_eq!(tree.leaf_tabs(second_leaf), Some(&[tabs[2]][..]));
    assert_eq!(tree.leaf_policy(second_leaf), Some(LeafPolicy::default()));
    assert_valid(&space);

    // 空主树：新叶直接成为根叶，保留源策略与 active。
    let tabs = mint(2);
    let mut main = leaf_tree(vec![tabs[0], tabs[1]]);
    let leaf = main.root().expect("root");
    main.activate(tabs[1]).expect("activate b");
    let source_policy = LeafPolicy::new(LeafDropPolicy::DenyAll, LeafDragPolicy::Free);
    main.set_leaf_policy(leaf, source_policy)
        .expect("source policy");
    let mut space = DockSpace::new(main);
    let float = space
        .tear_out_leaf(leaf, WindowState::default())
        .expect("float leaf");
    assert_eq!(space.main().root(), None);
    let main_rev = space.main().revision();
    let new_leaf = space
        .dock_floating_to_root_split(float, None, Axis::Horizontal, false)
        .expect("dock float into empty main");
    assert!(space.floating(float).is_none());
    assert_eq!(space.focused(), None);
    assert_eq!(space.main().revision(), main_rev + 1);
    assert_eq!(space.main().root(), Some(new_leaf));
    assert_eq!(space.main().node_count(), 1);
    assert_eq!(space.main().leaf_tabs(new_leaf), Some(&tabs[..]));
    assert_eq!(space.main().active_tab(new_leaf), Some(tabs[1]));
    assert_eq!(space.main().leaf_policy(new_leaf), Some(source_policy));
    assert_valid(&space);

    // 多叶来源展平后采用默认策略。
    let tabs = mint(3);
    let mut space = DockSpace::new(leaf_tree(vec![tabs[0], tabs[1], tabs[2]]));
    let float = space
        .tear_out_tab(tabs[0], WindowState::default())
        .expect("float a");
    let float_leaf = tree_of(&space, Some(float)).root().expect("root");
    let _ = space
        .move_tab_to_floating_split(tabs[1], float, float_leaf, Axis::Horizontal, false)
        .expect("build two-leaf float");
    let new_leaf = space
        .dock_floating_to_root_split(float, None, Axis::Horizontal, true)
        .expect("dock multi-leaf float to main root");
    assert!(space.floating(float).is_none());
    let main_tree = space.main();
    assert_eq!(main_tree.leaf_tabs(new_leaf), Some(&[tabs[0], tabs[1]][..]));
    assert_eq!(main_tree.active_tab(new_leaf), Some(tabs[1]));
    assert_eq!(main_tree.leaf_policy(new_leaf), Some(LeafPolicy::default()));
    assert_valid(&space);

    // 错误路径：自合并、源受限、缺失 surface。
    let (mut space, first, second, _tabs) = two_floats();
    let first_leaf = tree_of(&space, Some(first)).root().expect("root");
    let before = space_fp(&space);
    assert_eq!(
        space.dock_floating_to_root_split(first, Some(first), Axis::Horizontal, true),
        Err(SurfaceError::SelfDock { surface: first })
    );
    assert_eq!(space_fp(&space), before);

    for drag in [LeafDragPolicy::StayInLeaf, LeafDragPolicy::Locked] {
        space
            .set_leaf_policy(
                Some(first),
                first_leaf,
                LeafPolicy::new(LeafDropPolicy::AllowAll, drag),
            )
            .expect("restrict source");
        let before = space_fp(&space);
        assert_eq!(
            space.dock_floating_to_root_split(first, Some(second), Axis::Horizontal, true),
            Err(SurfaceError::Tree(TreeError::OperationForbidden {
                node: first_leaf,
                violation: PolicyViolation::MoveForbidden,
            }))
        );
        assert_eq!(space_fp(&space), before);
    }

    space
        .set_leaf_policy(Some(first), first_leaf, LeafPolicy::default())
        .expect("reset source");
    let stale = stale_surface();
    let before = space_fp(&space);
    assert_eq!(
        space.dock_floating_to_root_split(first, Some(stale), Axis::Horizontal, true),
        Err(SurfaceError::SurfaceNotFound { surface: stale })
    );
    assert_eq!(
        space.dock_floating_to_root_split(stale, None, Axis::Horizontal, true),
        Err(SurfaceError::SurfaceNotFound { surface: stale })
    );
    assert_eq!(space_fp(&space), before);
    assert_valid(&space);
}

#[test]
fn activate_remove_and_fraction_in_floating() {
    let tabs = mint(2);
    let mut main = leaf_tree(vec![tabs[0], tabs[1]]);
    let root = main.root().expect("root");
    main.activate(tabs[1]).expect("activate b before tear out");
    let mut space = DockSpace::new(main);
    let float = space
        .tear_out_leaf(root, WindowState::default())
        .expect("float [a,b]");
    let float_leaf = tree_of(&space, Some(float)).root().expect("root");
    assert_eq!(
        tree_of(&space, Some(float)).active_tab(float_leaf),
        Some(tabs[1])
    );

    // activate_in_floating：激活 / 幂等 / 错误原子性。
    let rev = tree_of(&space, Some(float)).revision();
    space
        .activate_in_floating(float, float_leaf, tabs[0])
        .expect("activate a in floating");
    assert_eq!(tree_of(&space, Some(float)).revision(), rev + 1);
    assert_eq!(
        tree_of(&space, Some(float)).active_tab(float_leaf),
        Some(tabs[0])
    );
    space
        .activate_in_floating(float, float_leaf, tabs[0])
        .expect("already active is a no-op");
    assert_eq!(tree_of(&space, Some(float)).revision(), rev + 1);

    let new_leaf = space
        .move_tab_to_floating_split(tabs[0], float, float_leaf, Axis::Horizontal, false)
        .expect("split floating leaf");
    let old_content = find_leaf_with_tab(tree_of(&space, Some(float)), tabs[1]);
    let children = match tree_of(&space, Some(float)).node(float_leaf) {
        Some(Node::Split { children, .. }) => children.clone(),
        other => panic!("expected split, got {other:?}"),
    };
    assert_eq!(children, vec![old_content, new_leaf]);
    let before = space_fp(&space);
    assert_eq!(
        space.activate_in_floating(float, new_leaf, tabs[1]),
        Err(SurfaceError::Tree(TreeError::TabNotInLeaf {
            leaf: new_leaf,
            tab: tabs[1],
        }))
    );
    assert_eq!(space_fp(&space), before);
    assert_eq!(
        space.activate_in_floating(float, float_leaf, tabs[0]),
        Err(SurfaceError::Tree(TreeError::NotALeaf { node: float_leaf }))
    );
    assert_eq!(space_fp(&space), before);
    let stale = stale_surface();
    assert_eq!(
        space.activate_in_floating(stale, new_leaf, tabs[0]),
        Err(SurfaceError::SurfaceNotFound { surface: stale })
    );
    assert_eq!(space_fp(&space), before);

    // set_fraction_in_floating：成功、无变化不加 revision、错误原子。
    let rev = tree_of(&space, Some(float)).revision();
    space
        .set_fraction_in_floating(float, float_leaf, 0, 0.25)
        .expect("set fraction in floating");
    assert_eq!(tree_of(&space, Some(float)).revision(), rev + 1);
    let fractions = match tree_of(&space, Some(float)).node(float_leaf) {
        Some(Node::Split { fractions, .. }) => fractions.clone(),
        other => panic!("expected split, got {other:?}"),
    };
    assert!((fractions[0] - 0.25).abs() < 1e-4);
    assert!((fractions[1] - 0.75).abs() < 1e-4);
    let rev = tree_of(&space, Some(float)).revision();
    space
        .set_fraction_in_floating(float, float_leaf, 0, 0.25)
        .expect("setting same fraction is a no-op");
    assert_eq!(tree_of(&space, Some(float)).revision(), rev);
    let before = space_fp(&space);
    assert_eq!(
        space.set_fraction_in_floating(float, float_leaf, 2, 0.5),
        Err(SurfaceError::Tree(TreeError::FractionIndexOutOfRange {
            node: float_leaf,
            index: 2,
            len: 2,
        }))
    );
    assert_eq!(space_fp(&space), before);
    assert!(matches!(
        space.set_fraction_in_floating(float, float_leaf, 0, f32::NAN),
        Err(SurfaceError::Tree(TreeError::InvalidFraction {
            index: 0,
            ..
        }))
    ));
    assert_eq!(space_fp(&space), before);
    assert_eq!(
        space.set_fraction_in_floating(float, new_leaf, 0, 0.5),
        Err(SurfaceError::Tree(TreeError::NotALeaf { node: new_leaf }))
    );
    assert_eq!(
        space.set_fraction_in_floating(stale, float_leaf, 0, 0.5),
        Err(SurfaceError::SurfaceNotFound { surface: stale })
    );
    assert_eq!(space_fp(&space), before);
    assert_valid(&space);

    // remove_tab_in_floating：删空一个叶子后塌缩，叶子 id 失效。
    let rev = tree_of(&space, Some(float)).revision();
    space
        .remove_tab_in_floating(float, tabs[1])
        .expect("remove b from floating");
    assert_eq!(tree_of(&space, Some(float)).revision(), rev + 1);
    assert_eq!(tree_of(&space, Some(float)).root(), Some(new_leaf));
    assert_eq!(
        tree_of(&space, Some(float)).leaf_tabs(new_leaf),
        Some(&[tabs[0]][..])
    );
    let before = space_fp(&space);
    assert_eq!(
        space.activate_in_floating(float, old_content, tabs[0]),
        Err(SurfaceError::Tree(TreeError::NodeNotFound {
            node: old_content
        }))
    );
    assert_eq!(
        space.remove_tab_in_floating(float, tabs[1]),
        Err(SurfaceError::Tree(TreeError::TabNotFound { tab: tabs[1] }))
    );
    assert_eq!(space_fp(&space), before);
    assert_valid(&space);

    // 浮窗清空自动销毁外壳，焦点回退到最靠前可见浮窗 / 主 surface。
    let more = TabId::mint();
    let main = leaf_tree(vec![tabs[0], more]);
    let mut space = DockSpace::new(main);
    let first = space
        .tear_out_tab(tabs[0], WindowState::default())
        .expect("float a");
    let second = space
        .tear_out_tab(more, WindowState::default())
        .expect("float more");
    space.bring_to_front(first).expect("focus first");
    space
        .remove_tab_in_floating(first, tabs[0])
        .expect("clear first floating");
    assert!(space.floating(first).is_none());
    assert_eq!(space.floating_count(), 1);
    assert_eq!(space.focused(), Some(second));
    assert_valid(&space);

    let only = TabId::mint();
    let mut space = DockSpace::new(leaf_tree(vec![only]));
    let float = space
        .tear_out_tab(only, WindowState::default())
        .expect("float only tab");
    assert_eq!(space.focused(), Some(float));
    space
        .remove_tab_in_floating(float, only)
        .expect("clear only floating");
    assert_eq!(space.floating_count(), 0);
    assert_eq!(space.focused(), None);
    assert_valid(&space);

    let stale = stale_surface();
    let before = space_fp(&space);
    assert_eq!(
        space.remove_tab_in_floating(stale, only),
        Err(SurfaceError::SurfaceNotFound { surface: stale })
    );
    assert_eq!(space_fp(&space), before);
}
