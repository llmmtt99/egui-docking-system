//! `LeafPolicy` 模型、策略门控、继承规则与失败原子性。

use docking_core::{
    Axis, DockSpace, LeafDragPolicy, LeafDropPolicy, LeafPolicy, Node, NodeId, PolicyViolation,
    SurfaceError, SurfaceId, TabId, Tree, TreeError, WindowState,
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
    let left = match tree.node(root) {
        Some(Node::Split { children, .. }) => children[0],
        other => panic!("root should be split, got {other:?}"),
    };
    (tree, left, right)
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

fn tree_fingerprint(tree: &Tree) -> (u64, usize, usize, Vec<(NodeId, Node)>) {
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

type TreeFp = (u64, usize, usize, Vec<(NodeId, Node)>);
type SpaceFp = (
    TreeFp,
    usize,
    u64,
    Option<SurfaceId>,
    Vec<(SurfaceId, TreeFp)>,
);

fn space_fingerprint(space: &DockSpace) -> SpaceFp {
    let mut floats = Vec::new();
    for id in space.floating_ids_by_z_order() {
        let surface = space.floating(id).expect("floating exists");
        floats.push((id, tree_fingerprint(surface.tree())));
    }
    (
        tree_fingerprint(space.main()),
        space.floating_count(),
        space.next_z_order(),
        space.focused(),
        floats,
    )
}

fn assert_valid_tree(tree: &Tree) {
    if let Err(errors) = tree.validate() {
        panic!("tree validation failed: {errors:?}");
    }
}

fn assert_valid_space(space: &DockSpace) {
    if let Err(errors) = space.validate_all() {
        panic!("space validation failed: {errors:?}");
    }
}

#[test]
fn policy_defaults_and_predicates_match_spec() {
    assert_eq!(LeafDropPolicy::default(), LeafDropPolicy::AllowAll);
    assert_eq!(LeafDragPolicy::default(), LeafDragPolicy::Free);
    let default_policy = LeafPolicy::default();
    assert_eq!(default_policy.accept_drop, LeafDropPolicy::AllowAll);
    assert_eq!(default_policy.tab_drag, LeafDragPolicy::Free);
    assert!(default_policy.allows_append());
    assert!(default_policy.allows_split());
    assert!(default_policy.allows_relocate());
    assert!(default_policy.allows_float());

    let split_only = LeafPolicy::new(LeafDropPolicy::SplitOnly, LeafDragPolicy::NoFloat);
    assert!(!split_only.allows_append());
    assert!(split_only.allows_split());
    assert!(split_only.allows_relocate());
    assert!(!split_only.allows_float());

    let deny_all = LeafPolicy::new(LeafDropPolicy::DenyAll, LeafDragPolicy::StayInLeaf);
    assert!(!deny_all.allows_append());
    assert!(!deny_all.allows_split());
    assert!(!deny_all.allows_relocate());
    assert!(!deny_all.allows_float());

    let locked = LeafPolicy::new(LeafDropPolicy::AllowAll, LeafDragPolicy::Locked);
    assert!(locked.allows_append());
    assert!(locked.allows_split());
    assert!(!locked.allows_relocate());
    assert!(!locked.allows_float());
}

#[test]
fn tree_and_dock_space_leaf_policy_accessors_and_revision() {
    let tabs = mint(2);
    let (mut tree, left, right) = two_leaves(vec![tabs[0]], vec![tabs[1]]);
    assert_eq!(tree.leaf_policy(left), Some(LeafPolicy::default()));
    let custom = LeafPolicy::new(LeafDropPolicy::SplitOnly, LeafDragPolicy::NoFloat);
    let revision = tree.revision();
    tree.set_leaf_policy(left, custom)
        .expect("set policy on leaf");
    assert_eq!(tree.revision(), revision + 1);
    assert_eq!(tree.leaf_policy(left), Some(custom));
    tree.set_leaf_policy(left, custom)
        .expect("same policy is a no-op");
    assert_eq!(tree.revision(), revision + 1);
    assert_eq!(tree.leaf_policy(right), Some(LeafPolicy::default()));

    let split = tree.root().expect("root");
    let before = tree_fingerprint(&tree);
    assert_eq!(
        tree.set_leaf_policy(split, custom),
        Err(TreeError::NotALeaf { node: split })
    );
    assert_eq!(tree_fingerprint(&tree), before);
    tree.remove_tab(tabs[1]).expect("remove right tab");
    let stale_leaf = right;
    let before = tree_fingerprint(&tree);
    assert_eq!(
        tree.set_leaf_policy(stale_leaf, custom),
        Err(TreeError::NodeNotFound { node: stale_leaf })
    );
    assert_eq!(tree.leaf_policy(stale_leaf), None);
    assert_eq!(tree_fingerprint(&tree), before);
    assert_valid_tree(&tree);

    let tabs = mint(2);
    let mut main = Tree::new_with_leaf(vec![tabs[0]]).expect("main leaf");
    let main_leaf = main.root().expect("main root");
    main.split_leaf(main_leaf, Axis::Horizontal, vec![tabs[1]], false)
        .expect("split main");
    let main_leaves = layout_leaves(&main);
    let float_leaf = main_leaves[1];
    let mut space = DockSpace::new(main);
    let floating = space
        .tear_out_leaf(float_leaf, WindowState::default())
        .expect("tear out leaf");
    let floating_leaf = space
        .floating(floating)
        .expect("floating exists")
        .tree()
        .root()
        .expect("floating root");

    let main_target = layout_leaves(space.main())[0];
    let main_custom = LeafPolicy::new(LeafDropPolicy::AllowAll, LeafDragPolicy::NoFloat);
    let main_rev = space.main().revision();
    space
        .set_leaf_policy(None, main_target, main_custom)
        .expect("set main policy");
    assert_eq!(space.main().revision(), main_rev + 1);
    assert_eq!(space.leaf_policy(None, main_target), Some(main_custom));
    space
        .set_leaf_policy(None, main_target, main_custom)
        .expect("same main policy");
    assert_eq!(space.main().revision(), main_rev + 1);

    let float_custom = LeafPolicy::new(LeafDropPolicy::DenyAll, LeafDragPolicy::Free);
    let float_rev = space.floating(floating).expect("float").tree().revision();
    space
        .set_leaf_policy(Some(floating), floating_leaf, float_custom)
        .expect("set floating policy");
    assert_eq!(
        space.floating(floating).expect("float").tree().revision(),
        float_rev + 1
    );
    assert_eq!(
        space.leaf_policy(Some(floating), floating_leaf),
        Some(float_custom)
    );

    let before = space_fingerprint(&space);
    let bogus_surface = stale_surface();
    assert_eq!(
        space.set_leaf_policy(Some(bogus_surface), floating_leaf, main_custom),
        Err(SurfaceError::SurfaceNotFound {
            surface: bogus_surface
        })
    );
    assert_eq!(
        space.set_leaf_policy(None, floating_leaf, main_custom),
        Err(SurfaceError::Tree(TreeError::NodeNotFound {
            node: floating_leaf
        }))
    );
    assert_eq!(space_fingerprint(&space), before);
    assert_valid_space(&space);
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
            .set_close_policy(float, docking_core::ClosePolicy::Delete)
            .expect("delete policy");
        space.close_floating(float).expect("close delete");
        stale = Some(float);
    }
    stale.expect("loop runs at least once")
}

#[test]
fn split_only_blocks_append_but_allows_split() {
    let tabs = mint(3);
    let split_only = LeafPolicy::new(LeafDropPolicy::SplitOnly, LeafDragPolicy::Free);

    let (mut tree, left, right) = two_leaves(vec![tabs[0]], vec![tabs[1]]);
    tree.set_leaf_policy(right, split_only)
        .expect("set right policy");
    let before = tree_fingerprint(&tree);

    assert_eq!(
        tree.append_tab(right, tabs[2]),
        Err(TreeError::OperationForbidden {
            node: right,
            violation: PolicyViolation::AppendForbidden,
        })
    );
    assert_eq!(tree_fingerprint(&tree), before);

    assert_eq!(
        tree.move_tab_to_leaf(tabs[0], right),
        Err(TreeError::OperationForbidden {
            node: right,
            violation: PolicyViolation::AppendForbidden,
        })
    );
    assert_eq!(tree_fingerprint(&tree), before);

    assert_eq!(
        tree.move_leaf_to_leaf(left, right),
        Err(TreeError::OperationForbidden {
            node: right,
            violation: PolicyViolation::AppendForbidden,
        })
    );
    assert_eq!(tree_fingerprint(&tree), before);
    assert_valid_tree(&tree);

    // SplitOf 仍被允许。
    let (mut tree, _left, right) = two_leaves(vec![tabs[0]], vec![tabs[1]]);
    tree.set_leaf_policy(right, split_only)
        .expect("set right policy");
    let new_leaf = tree
        .split_leaf(right, Axis::Vertical, vec![tabs[2]], true)
        .expect("split allowed beside SplitOnly leaf");
    assert_eq!(tree.leaf_policy(new_leaf), Some(LeafPolicy::default()));
    assert_valid_tree(&tree);

    let (mut tree, _left, right) = two_leaves(vec![tabs[0]], vec![tabs[1]]);
    tree.set_leaf_policy(right, split_only)
        .expect("set right policy");
    let new_leaf = tree
        .move_tab_to_split(tabs[0], right, Axis::Horizontal, false)
        .expect("move_tab_to_split allowed beside SplitOnly leaf");
    assert_eq!(tree.leaf_policy(new_leaf), Some(LeafPolicy::default()));
    assert_valid_tree(&tree);
}

#[test]
fn deny_all_blocks_append_and_split_atomically() {
    let tabs = mint(4);
    let deny_all = LeafPolicy::new(LeafDropPolicy::DenyAll, LeafDragPolicy::Free);
    let (mut tree, left, right) = two_leaves(vec![tabs[0]], vec![tabs[1]]);
    tree.set_leaf_policy(right, deny_all)
        .expect("set right policy");
    let before = tree_fingerprint(&tree);

    assert_eq!(
        tree.append_tab(right, tabs[2]),
        Err(TreeError::OperationForbidden {
            node: right,
            violation: PolicyViolation::AppendForbidden,
        })
    );
    assert_eq!(tree_fingerprint(&tree), before);

    assert_eq!(
        tree.move_tab_to_leaf(tabs[0], right),
        Err(TreeError::OperationForbidden {
            node: right,
            violation: PolicyViolation::AppendForbidden,
        })
    );
    assert_eq!(tree_fingerprint(&tree), before);

    assert_eq!(
        tree.move_leaf_to_leaf(left, right),
        Err(TreeError::OperationForbidden {
            node: right,
            violation: PolicyViolation::AppendForbidden,
        })
    );
    assert_eq!(tree_fingerprint(&tree), before);

    assert_eq!(
        tree.move_tab_to_split(tabs[0], right, Axis::Horizontal, false),
        Err(TreeError::OperationForbidden {
            node: right,
            violation: PolicyViolation::SplitForbidden,
        })
    );
    assert_eq!(tree_fingerprint(&tree), before);

    assert_eq!(
        tree.split_leaf(right, Axis::Horizontal, vec![tabs[2]], false),
        Err(TreeError::OperationForbidden {
            node: right,
            violation: PolicyViolation::SplitForbidden,
        })
    );
    assert_eq!(tree_fingerprint(&tree), before);

    assert_eq!(
        tree.move_leaf_to_split(left, right, Axis::Horizontal, false),
        Err(TreeError::OperationForbidden {
            node: right,
            violation: PolicyViolation::SplitForbidden,
        })
    );
    assert_eq!(tree_fingerprint(&tree), before);
    assert_valid_tree(&tree);
}

#[test]
fn stay_in_leaf_and_locked_block_moves_and_floats_but_allow_activation() {
    for drag in [LeafDragPolicy::StayInLeaf, LeafDragPolicy::Locked] {
        let tabs = mint(4);
        let (mut tree, left, right) = two_leaves(vec![tabs[0], tabs[1]], vec![tabs[2]]);
        tree.set_leaf_policy(left, LeafPolicy::new(LeafDropPolicy::AllowAll, drag))
            .expect("set left policy");
        let before = tree_fingerprint(&tree);
        let forbidden = TreeError::OperationForbidden {
            node: left,
            violation: PolicyViolation::MoveForbidden,
        };

        assert_eq!(tree.move_tab_to_leaf(tabs[0], right), Err(forbidden));
        assert_eq!(tree_fingerprint(&tree), before);
        assert_eq!(
            tree.move_tab_to_split(tabs[0], right, Axis::Horizontal, false),
            Err(forbidden)
        );
        assert_eq!(tree_fingerprint(&tree), before);
        assert_eq!(
            tree.move_tab_to_root_split(tabs[0], Axis::Vertical, true),
            Err(forbidden)
        );
        assert_eq!(tree_fingerprint(&tree), before);
        assert_eq!(tree.move_leaf_to_leaf(left, right), Err(forbidden));
        assert_eq!(tree_fingerprint(&tree), before);
        assert_eq!(
            tree.move_leaf_to_split(left, right, Axis::Horizontal, false),
            Err(forbidden)
        );
        assert_eq!(tree_fingerprint(&tree), before);
        assert_eq!(
            tree.move_leaf_to_root_split(left, Axis::Horizontal, false),
            Err(forbidden)
        );
        assert_eq!(tree_fingerprint(&tree), before);

        // 同叶激活不是搬出叶子。
        assert_eq!(tree.active_tab(left), Some(tabs[0]));
        tree.activate(tabs[1])
            .expect("same-leaf activation allowed");
        assert_eq!(tree.active_tab(left), Some(tabs[1]));
        assert_valid_tree(&tree);
    }

    for drag in [
        LeafDragPolicy::NoFloat,
        LeafDragPolicy::StayInLeaf,
        LeafDragPolicy::Locked,
    ] {
        let tabs = mint(3);
        let (mut tree, left, _right) = two_leaves(vec![tabs[0], tabs[1]], vec![tabs[2]]);
        tree.set_leaf_policy(left, LeafPolicy::new(LeafDropPolicy::AllowAll, drag))
            .expect("set left policy");
        let mut space = DockSpace::new(tree);
        let before = space_fingerprint(&space);
        let expected = SurfaceError::Tree(TreeError::OperationForbidden {
            node: left,
            violation: PolicyViolation::FloatForbidden,
        });
        assert_eq!(
            space.tear_out_tab(tabs[0], WindowState::default()),
            Err(expected.clone())
        );
        assert_eq!(space_fingerprint(&space), before);
        assert_eq!(
            space.tear_out_leaf(left, WindowState::default()),
            Err(expected)
        );
        assert_eq!(space_fingerprint(&space), before);
        assert_valid_space(&space);
    }
}

#[test]
fn no_float_allows_docked_relocation_but_rejects_tear_out() {
    let tabs = mint(4);
    let no_float = LeafPolicy::new(LeafDropPolicy::AllowAll, LeafDragPolicy::NoFloat);

    let (mut tree, left, right) = two_leaves(vec![tabs[0], tabs[1]], vec![tabs[2]]);
    tree.set_leaf_policy(left, no_float).expect("set NoFloat");
    let new_leaf = tree
        .move_leaf_to_split(left, right, Axis::Vertical, true)
        .expect("NoFloat leaf can still relocate");
    assert_eq!(tree.leaf_policy(new_leaf), Some(no_float));
    assert_valid_tree(&tree);

    let (mut tree, left, right) = two_leaves(vec![tabs[0], tabs[1]], vec![tabs[2]]);
    tree.set_leaf_policy(left, no_float).expect("set NoFloat");
    tree.move_leaf_to_leaf(left, right)
        .expect("NoFloat leaf can merge into another leaf");
    assert_valid_tree(&tree);

    let (mut tree, left, _right) = two_leaves(vec![tabs[0], tabs[1]], vec![tabs[2]]);
    tree.set_leaf_policy(left, no_float).expect("set NoFloat");
    tree.move_leaf_to_root_split(left, Axis::Horizontal, false)
        .expect("NoFloat leaf can root-split");
    assert_valid_tree(&tree);

    // 浮窗里的 NoFloat 叶子仍可整窗回停到主 surface。
    let tab = TabId::mint();
    let mut space = DockSpace::new(Tree::new_with_leaf(vec![tab]).expect("leaf"));
    let floating = space
        .tear_out_tab(tab, WindowState::default())
        .expect("tear out default leaf");
    let float_leaf = space
        .floating(floating)
        .expect("float")
        .tree()
        .root()
        .expect("root");
    space
        .set_leaf_policy(Some(floating), float_leaf, no_float)
        .expect("set NoFloat on floating leaf");
    // 回停需要一个主树叶子：先造第二棵树再回停。
    let main_leaf = {
        let other = TabId::mint();
        space
            .main_mut()
            .split_root(Axis::Horizontal, vec![other], false)
            .expect("main root leaf");
        layout_leaves(space.main())[0]
    };
    // 目标默认 AllowAll，可以回停。
    space
        .dock_back_to_leaf(floating, main_leaf)
        .expect("NoFloat floating leaf can dock back");
    assert!(space.floating(floating).is_none());
    assert_valid_space(&space);
}

#[test]
fn dock_space_gates_tear_out_and_dock_back_by_policy() {
    let tabs = mint(3);
    let (main, left, right) = two_leaves(vec![tabs[0]], vec![tabs[1]]);
    let mut space = DockSpace::new(main);
    let float = space
        .tear_out_leaf(left, WindowState::default())
        .expect("float default leaf");
    let float_leaf = space
        .floating(float)
        .expect("float")
        .tree()
        .root()
        .expect("root");

    for drag in [LeafDragPolicy::StayInLeaf, LeafDragPolicy::Locked] {
        space
            .set_leaf_policy(
                Some(float),
                float_leaf,
                LeafPolicy::new(LeafDropPolicy::AllowAll, drag),
            )
            .expect("set restrictive float leaf");
        let before = space_fingerprint(&space);
        let expected = SurfaceError::Tree(TreeError::OperationForbidden {
            node: float_leaf,
            violation: PolicyViolation::MoveForbidden,
        });
        assert_eq!(space.dock_back_to_leaf(float, right), Err(expected.clone()));
        assert_eq!(space_fingerprint(&space), before);
        assert_eq!(
            space.dock_back_to_split(float, right, Axis::Horizontal, false),
            Err(expected)
        );
        assert_eq!(space_fingerprint(&space), before);
        assert_valid_space(&space);
    }

    // 目标 SplitOnly：禁止 Append，允许 SplitOf。
    space
        .set_leaf_policy(
            Some(float),
            float_leaf,
            LeafPolicy::new(LeafDropPolicy::AllowAll, LeafDragPolicy::NoFloat),
        )
        .expect("reset float leaf");
    space
        .set_leaf_policy(
            None,
            right,
            LeafPolicy::new(LeafDropPolicy::SplitOnly, LeafDragPolicy::Free),
        )
        .expect("SplitOnly target");
    let before = space_fingerprint(&space);
    assert_eq!(
        space.dock_back_to_leaf(float, right),
        Err(SurfaceError::Tree(TreeError::OperationForbidden {
            node: right,
            violation: PolicyViolation::AppendForbidden,
        }))
    );
    assert_eq!(space_fingerprint(&space), before);
    space
        .dock_back_to_split(float, right, Axis::Horizontal, false)
        .expect("SplitOnly target accepts split");
    assert!(space.floating(float).is_none());
    assert_valid_space(&space);

    // 目标 DenyAll：连 SplitOf 也拒绝。
    let tabs = mint(3);
    let (mut main, left, right) = two_leaves(vec![tabs[0]], vec![tabs[1]]);
    main.set_leaf_policy(
        right,
        LeafPolicy::new(LeafDropPolicy::DenyAll, LeafDragPolicy::Free),
    )
    .expect("deny target policy");
    let mut space = DockSpace::new(main);
    let float = space
        .tear_out_leaf(left, WindowState::default())
        .expect("float default leaf");
    let before = space_fingerprint(&space);
    assert_eq!(
        space.dock_back_to_split(float, right, Axis::Horizontal, false),
        Err(SurfaceError::Tree(TreeError::OperationForbidden {
            node: right,
            violation: PolicyViolation::SplitForbidden,
        }))
    );
    assert_eq!(space_fingerprint(&space), before);
    assert!(space.floating(float).is_some());
    assert_valid_space(&space);
}

#[test]
fn detach_close_rejects_restrictive_floating_policy_atomically() {
    let tabs = mint(2);
    let mut main = Tree::new_with_leaf(vec![tabs[0]]).expect("leaf");
    let root = main.root().expect("root");
    main.split_leaf(root, Axis::Horizontal, vec![tabs[1]], false)
        .expect("split");
    let mut space = DockSpace::new(main);

    // 先用默认策略浮出，再把浮窗叶子改成 StayInLeaf / Locked。
    let float = {
        let leaves = layout_leaves(space.main());
        let target = leaves[0];
        space
            .tear_out_leaf(target, WindowState::default())
            .expect("float default leaf")
    };
    let float_leaf = space
        .floating(float)
        .expect("float")
        .tree()
        .root()
        .expect("root");
    space
        .set_close_policy(float, docking_core::ClosePolicy::Detach)
        .expect("Detach policy");

    for drag in [LeafDragPolicy::StayInLeaf, LeafDragPolicy::Locked] {
        space
            .set_leaf_policy(
                Some(float),
                float_leaf,
                LeafPolicy::new(LeafDropPolicy::AllowAll, drag),
            )
            .expect("restrict floating leaf");
        let before = space_fingerprint(&space);
        assert_eq!(
            space.close_floating(float),
            Err(SurfaceError::Tree(TreeError::OperationForbidden {
                node: float_leaf,
                violation: PolicyViolation::MoveForbidden,
            }))
        );
        assert_eq!(space_fingerprint(&space), before);
        assert_valid_space(&space);
    }

    // 放开后 Detach 成功。
    space
        .set_leaf_policy(Some(float), float_leaf, LeafPolicy::default())
        .expect("reset floating leaf");
    space
        .close_floating(float)
        .expect("Detach allowed with default policy");
    assert!(space.floating(float).is_none());
    assert_valid_space(&space);
}

#[test]
fn whole_leaf_operations_inherit_and_preserve_policies() {
    // tear_out_leaf：继承源策略与 active。
    let tabs = mint(2);
    let mut tree = Tree::new_with_leaf(tabs.to_vec()).expect("leaf");
    let leaf = tree.root().expect("root");
    tree.activate(tabs[1]).expect("activate second");
    let policy = LeafPolicy::new(LeafDropPolicy::DenyAll, LeafDragPolicy::Free);
    tree.set_leaf_policy(leaf, policy).expect("set policy");
    let mut space = DockSpace::new(tree);
    let float = space
        .tear_out_leaf(leaf, WindowState::default())
        .expect("float leaf");
    let floating = space.floating(float).expect("floating exists");
    let root = floating.tree().root().expect("root");
    assert_eq!(floating.tree().leaf_tabs(root), Some(&tabs[..]));
    assert_eq!(floating.tree().active_tab(root), Some(tabs[1]));
    assert_eq!(floating.tree().leaf_policy(root), Some(policy));
    assert_valid_space(&space);

    // tear_out_tab：源叶保留原策略，新浮窗叶子使用默认策略。
    let tabs = mint(3);
    let mut tree = Tree::new_with_leaf(vec![tabs[0], tabs[1]]).expect("leaf");
    let leaf = tree.root().expect("root");
    let source_policy = LeafPolicy::new(LeafDropPolicy::DenyAll, LeafDragPolicy::Free);
    tree.set_leaf_policy(leaf, source_policy)
        .expect("set source policy");
    let mut space = DockSpace::new(tree);
    let float = space
        .tear_out_tab(tabs[0], WindowState::default())
        .expect("tear out tab");
    let main_leaf = space.main().root().expect("main leaf");
    assert_eq!(space.main().leaf_policy(main_leaf), Some(source_policy));
    let float_root = space
        .floating(float)
        .expect("float")
        .tree()
        .root()
        .expect("root");
    assert_eq!(
        space
            .floating(float)
            .expect("float")
            .tree()
            .leaf_policy(float_root),
        Some(LeafPolicy::default())
    );
    assert_valid_space(&space);

    // 单 tab 拆出成新叶：源叶保留策略，新叶默认。
    let tabs = mint(3);
    let (mut tree, left, right) = two_leaves(vec![tabs[0], tabs[1]], vec![tabs[2]]);
    let left_policy = LeafPolicy::new(LeafDropPolicy::SplitOnly, LeafDragPolicy::NoFloat);
    let right_policy = LeafPolicy::new(LeafDropPolicy::AllowAll, LeafDragPolicy::Locked);
    tree.set_leaf_policy(left, left_policy)
        .expect("left policy");
    tree.set_leaf_policy(right, right_policy)
        .expect("right policy");
    tree.activate(tabs[1]).expect("activate second left tab");
    let new_leaf = tree
        .move_tab_to_split(tabs[0], right, Axis::Horizontal, true)
        .expect("split a single tab out");
    assert_eq!(tree.leaf_policy(new_leaf), Some(LeafPolicy::default()));
    let leaves = layout_leaves(&tree);
    let left_after = leaves
        .iter()
        .copied()
        .find(|leaf| tree.leaf_tabs(*leaf) == Some(&[tabs[1]][..]))
        .expect("left tab leaf exists");
    assert_eq!(tree.leaf_policy(left_after), Some(left_policy));
    let right_after = leaves
        .iter()
        .copied()
        .find(|leaf| tree.leaf_tabs(*leaf) == Some(&[tabs[2]][..]))
        .expect("right content leaf exists");
    assert_eq!(tree.leaf_policy(right_after), Some(right_policy));
    assert_valid_tree(&tree);

    // move_leaf_to_split：新叶继承源策略与 active；目标叶保留原策略。
    let tabs = mint(3);
    let (mut tree, left, right) = two_leaves(vec![tabs[0], tabs[1]], vec![tabs[2]]);
    let source_policy = LeafPolicy::new(LeafDropPolicy::DenyAll, LeafDragPolicy::NoFloat);
    let target_policy = LeafPolicy::new(LeafDropPolicy::SplitOnly, LeafDragPolicy::Locked);
    tree.set_leaf_policy(left, source_policy)
        .expect("source policy");
    tree.set_leaf_policy(right, target_policy)
        .expect("target policy");
    tree.activate(tabs[1]).expect("activate b");
    let new_leaf = tree
        .move_leaf_to_split(left, right, Axis::Vertical, true)
        .expect("move leaf to split");
    assert_eq!(tree.leaf_tabs(new_leaf), Some(&[tabs[0], tabs[1]][..]));
    assert_eq!(tree.active_tab(new_leaf), Some(tabs[1]));
    assert_eq!(tree.leaf_policy(new_leaf), Some(source_policy));
    let leaves = layout_leaves(&tree);
    let dst_content = leaves
        .iter()
        .copied()
        .find(|leaf| tree.leaf_tabs(*leaf) == Some(&[tabs[2]][..]))
        .expect("dst content leaf");
    assert_eq!(tree.leaf_policy(dst_content), Some(target_policy));
    assert_valid_tree(&tree);

    // move_leaf_to_root_split：新叶继承源策略与 active。
    let tabs = mint(3);
    let (mut tree, left, _right) = two_leaves(vec![tabs[0], tabs[1]], vec![tabs[2]]);
    let source_policy = LeafPolicy::new(LeafDropPolicy::DenyAll, LeafDragPolicy::NoFloat);
    tree.set_leaf_policy(left, source_policy)
        .expect("source policy");
    tree.activate(tabs[1]).expect("activate b");
    let new_leaf = tree
        .move_leaf_to_root_split(left, Axis::Horizontal, false)
        .expect("move leaf to root split");
    assert_eq!(tree.leaf_tabs(new_leaf), Some(&[tabs[0], tabs[1]][..]));
    assert_eq!(tree.active_tab(new_leaf), Some(tabs[1]));
    assert_eq!(tree.leaf_policy(new_leaf), Some(source_policy));
    assert_valid_tree(&tree);

    // move_leaf_to_leaf：保留目标策略，源 active 成为合并后的激活项。
    let tabs = mint(3);
    let (mut tree, left, right) = two_leaves(vec![tabs[0], tabs[1]], vec![tabs[2]]);
    let source_policy = LeafPolicy::new(LeafDropPolicy::DenyAll, LeafDragPolicy::NoFloat);
    let target_policy = LeafPolicy::new(LeafDropPolicy::AllowAll, LeafDragPolicy::Locked);
    tree.set_leaf_policy(left, source_policy)
        .expect("source policy");
    tree.set_leaf_policy(right, target_policy)
        .expect("target policy");
    tree.activate(tabs[1]).expect("activate b");
    tree.move_leaf_to_leaf(left, right)
        .expect("merge leaf into leaf");
    assert_eq!(
        tree.leaf_tabs(right),
        Some(&[tabs[2], tabs[0], tabs[1]][..])
    );
    assert_eq!(tree.active_tab(right), Some(tabs[1]));
    assert_eq!(tree.leaf_policy(right), Some(target_policy));
    assert_valid_tree(&tree);
}
