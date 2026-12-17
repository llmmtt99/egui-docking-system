//! 主 surface / 浮窗之间的原子 Tab 与整叶搬迁原语。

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

/// 通过公开 API 产生一个 generation 很高的失效 `SurfaceId`，不会与普通测试
/// space 中新建浮窗的 `(index, generation)` 撞号。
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

#[test]
fn move_tab_to_floating_leaf_all_sources_and_errors() {
    let tabs = mint(4);
    let mut main = leaf_tree(vec![tabs[0], tabs[1]]);
    let root = main.root().expect("root");
    main.split_leaf(root, Axis::Horizontal, vec![tabs[2]], false)
        .expect("split");
    let main_leaves = layout_leaves(&main);
    let source_policy = LeafPolicy::new(LeafDropPolicy::SplitOnly, LeafDragPolicy::Free);
    main.set_leaf_policy(main_leaves[0], source_policy)
        .expect("set main source policy");
    let mut space = DockSpace::new(main);
    let float = space
        .tear_out_leaf(main_leaves[1], WindowState::default())
        .expect("tear out target leaf");
    let float_leaf = tree_of(&space, Some(float)).root().expect("float root");
    let target_policy = LeafPolicy::new(LeafDropPolicy::AllowAll, LeafDragPolicy::Locked);
    space
        .set_leaf_policy(Some(float), float_leaf, target_policy)
        .expect("set target policy");
    let main_leaf = leaves_of(&space, None)[0];
    let main_rev = space.main().revision();
    let float_rev = tree_of(&space, Some(float)).revision();

    // 主树 -> 浮窗：目标叶子保留策略，源叶子保留策略。
    space
        .move_tab_to_floating_leaf(tabs[0], float, float_leaf)
        .expect("move tab main -> floating leaf");
    assert_eq!(space.main().revision(), main_rev + 1);
    assert_eq!(tree_of(&space, Some(float)).revision(), float_rev + 1);
    assert_eq!(space.main().leaf_tabs(main_leaf), Some(&[tabs[1]][..]));
    assert_eq!(space.main().active_tab(main_leaf), Some(tabs[1]));
    assert_eq!(space.main().leaf_policy(main_leaf), Some(source_policy));
    assert_eq!(
        tree_of(&space, Some(float)).leaf_tabs(float_leaf),
        Some(&[tabs[2], tabs[0]][..])
    );
    assert_eq!(
        tree_of(&space, Some(float)).active_tab(float_leaf),
        Some(tabs[0])
    );
    assert_eq!(
        space.leaf_policy(Some(float), float_leaf),
        Some(target_policy)
    );
    assert_valid(&space);

    // 同浮窗同叶：只激活，重复激活不加 revision。
    let rev = tree_of(&space, Some(float)).revision();
    space
        .move_tab_to_floating_leaf(tabs[2], float, float_leaf)
        .expect("activate within same floating leaf");
    assert_eq!(tree_of(&space, Some(float)).revision(), rev + 1);
    assert_eq!(
        tree_of(&space, Some(float)).active_tab(float_leaf),
        Some(tabs[2])
    );
    space
        .move_tab_to_floating_leaf(tabs[2], float, float_leaf)
        .expect("already active is a no-op");
    assert_eq!(tree_of(&space, Some(float)).revision(), rev + 1);
    assert_valid(&space);

    // 浮窗 -> 浮窗：源浮窗清空后销毁外壳并转移焦点。
    let tabs = mint(3);
    let mut space = DockSpace::new(leaf_tree(vec![tabs[0], tabs[1], tabs[2]]));
    let first = space
        .tear_out_tab(tabs[0], WindowState::default())
        .expect("float first");
    let second = space
        .tear_out_tab(tabs[1], WindowState::default())
        .expect("float second");
    space.bring_to_front(first).expect("focus first");
    let second_leaf = tree_of(&space, Some(second)).root().expect("root");
    space
        .move_tab_to_floating_leaf(tabs[0], second, second_leaf)
        .expect("move last tab out of first float");
    assert!(space.floating(first).is_none());
    assert_eq!(space.floating_count(), 1);
    assert_eq!(space.focused(), Some(second));
    assert_eq!(
        tree_of(&space, Some(second)).leaf_tabs(second_leaf),
        Some(&[tabs[1], tabs[0]][..])
    );
    assert_eq!(
        tree_of(&space, Some(second)).active_tab(second_leaf),
        Some(tabs[0])
    );
    assert_valid(&space);

    // 错误路径：源策略、目标策略、缺失 surface、缺失 tab，全部原子。
    let tabs = mint(3);
    let mut space = DockSpace::new(leaf_tree(vec![tabs[0], tabs[1], tabs[2]]));
    let source_leaf = space.main().root().expect("root");
    let float = space
        .tear_out_tab(tabs[2], WindowState::default())
        .expect("float target");
    let float_leaf = tree_of(&space, Some(float)).root().expect("root");
    space
        .set_leaf_policy(
            None,
            source_leaf,
            LeafPolicy::new(LeafDropPolicy::AllowAll, LeafDragPolicy::StayInLeaf),
        )
        .expect("lock source");
    let before = space_fp(&space);
    assert_eq!(
        space.move_tab_to_floating_leaf(tabs[0], float, float_leaf),
        Err(SurfaceError::Tree(TreeError::OperationForbidden {
            node: source_leaf,
            violation: PolicyViolation::MoveForbidden,
        }))
    );
    assert_eq!(space_fp(&space), before);

    space
        .set_leaf_policy(None, source_leaf, LeafPolicy::default())
        .expect("reset source");
    space
        .set_leaf_policy(
            Some(float),
            float_leaf,
            LeafPolicy::new(LeafDropPolicy::SplitOnly, LeafDragPolicy::Free),
        )
        .expect("SplitOnly target");
    let before = space_fp(&space);
    assert_eq!(
        space.move_tab_to_floating_leaf(tabs[0], float, float_leaf),
        Err(SurfaceError::Tree(TreeError::OperationForbidden {
            node: float_leaf,
            violation: PolicyViolation::AppendForbidden,
        }))
    );
    assert_eq!(space_fp(&space), before);

    let stale = stale_surface();
    assert_eq!(
        space.move_tab_to_floating_leaf(tabs[0], stale, float_leaf),
        Err(SurfaceError::SurfaceNotFound { surface: stale })
    );
    let unknown = TabId::mint();
    assert_eq!(
        space.move_tab_to_floating_leaf(unknown, float, float_leaf),
        Err(SurfaceError::Tree(TreeError::TabNotFound { tab: unknown }))
    );
    assert_eq!(space_fp(&space), before);
    assert_valid(&space);
}

#[test]
fn move_tab_to_floating_split_all_sources_and_errors() {
    let tabs = mint(3);
    let mut main = leaf_tree(vec![tabs[0], tabs[1]]);
    let root = main.root().expect("root");
    main.split_leaf(root, Axis::Horizontal, vec![tabs[2]], false)
        .expect("split");
    let main_leaves = layout_leaves(&main);
    let source_policy = LeafPolicy::new(LeafDropPolicy::AllowAll, LeafDragPolicy::NoFloat);
    main.set_leaf_policy(main_leaves[0], source_policy)
        .expect("set source policy");
    let mut space = DockSpace::new(main);
    let float = space
        .tear_out_leaf(main_leaves[1], WindowState::default())
        .expect("float target");
    let float_leaf = tree_of(&space, Some(float)).root().expect("root");
    let target_policy = LeafPolicy::new(LeafDropPolicy::SplitOnly, LeafDragPolicy::Free);
    space
        .set_leaf_policy(Some(float), float_leaf, target_policy)
        .expect("set target policy");
    let main_leaf = leaves_of(&space, None)[0];
    let main_rev = space.main().revision();
    let float_rev = tree_of(&space, Some(float)).revision();

    // 主树 -> 浮窗叶子旁拆分。
    let new_leaf = space
        .move_tab_to_floating_split(tabs[0], float, float_leaf, Axis::Vertical, true)
        .expect("split tab into floating");
    assert_eq!(space.main().revision(), main_rev + 1);
    assert_eq!(tree_of(&space, Some(float)).revision(), float_rev + 1);
    assert_eq!(space.main().leaf_tabs(main_leaf), Some(&[tabs[1]][..]));
    assert_eq!(space.main().leaf_policy(main_leaf), Some(source_policy));
    let float_tree = tree_of(&space, Some(float));
    assert_eq!(float_tree.leaf_tabs(new_leaf), Some(&[tabs[0]][..]));
    assert_eq!(float_tree.active_tab(new_leaf), Some(tabs[0]));
    assert_eq!(
        float_tree.leaf_policy(new_leaf),
        Some(LeafPolicy::default())
    );
    let children = match float_tree.node(float_leaf) {
        Some(Node::Split { axis, children, .. }) => {
            assert_eq!(*axis, Axis::Vertical);
            children.clone()
        }
        other => panic!("expected split at old target leaf id, got {other:?}"),
    };
    assert_eq!(children[0], new_leaf);
    let old_content = children[1];
    assert_eq!(float_tree.leaf_tabs(old_content), Some(&[tabs[2]][..]));
    assert_eq!(float_tree.leaf_policy(old_content), Some(target_policy));
    assert_valid(&space);

    // 同浮窗内多 tab 拆分。
    let tabs = mint(3);
    let mut main = leaf_tree(vec![tabs[0], tabs[1]]);
    let root = main.root().expect("root");
    main.activate(tabs[1]).expect("activate b");
    main.split_leaf(root, Axis::Horizontal, vec![tabs[2]], false)
        .expect("split");
    let main_leaves = layout_leaves(&main);
    let mut space = DockSpace::new(main);
    let float = space
        .tear_out_leaf(main_leaves[0], WindowState::default())
        .expect("tear out multi-tab leaf");
    let float_leaf = tree_of(&space, Some(float)).root().expect("root");
    let float_policy = LeafPolicy::new(LeafDropPolicy::SplitOnly, LeafDragPolicy::NoFloat);
    space
        .set_leaf_policy(Some(float), float_leaf, float_policy)
        .expect("set float policy");
    let rev = tree_of(&space, Some(float)).revision();
    let new_leaf = space
        .move_tab_to_floating_split(tabs[0], float, float_leaf, Axis::Horizontal, false)
        .expect("same floating tab split");
    assert_eq!(tree_of(&space, Some(float)).revision(), rev + 1);
    let float_tree = tree_of(&space, Some(float));
    assert_eq!(float_tree.leaf_tabs(new_leaf), Some(&[tabs[0]][..]));
    assert_eq!(
        float_tree.leaf_policy(new_leaf),
        Some(LeafPolicy::default())
    );
    let children = match float_tree.node(float_leaf) {
        Some(Node::Split { children, .. }) => children.clone(),
        other => panic!("expected split at leaf id, got {other:?}"),
    };
    let old_content = children[0];
    assert_eq!(float_tree.leaf_tabs(old_content), Some(&[tabs[1]][..]));
    assert_eq!(float_tree.active_tab(old_content), Some(tabs[1]));
    assert_eq!(float_tree.leaf_policy(old_content), Some(float_policy));
    assert_valid(&space);

    // 单 tab 叶子向自身拆分被拒绝。
    let tabs = mint(2);
    let mut space = DockSpace::new(leaf_tree(vec![tabs[0], tabs[1]]));
    let float = space
        .tear_out_tab(tabs[0], WindowState::default())
        .expect("float single tab");
    let float_leaf = tree_of(&space, Some(float)).root().expect("root");
    let before = space_fp(&space);
    assert_eq!(
        space.move_tab_to_floating_split(tabs[0], float, float_leaf, Axis::Horizontal, false),
        Err(SurfaceError::Tree(TreeError::SingleTabSelfSplit {
            node: float_leaf
        }))
    );
    assert_eq!(space_fp(&space), before);

    // 浮窗 -> 浮窗拆分：源浮窗清空后销毁并转移焦点。
    let tabs = mint(3);
    let mut space = DockSpace::new(leaf_tree(vec![tabs[0], tabs[1], tabs[2]]));
    let first = space
        .tear_out_tab(tabs[0], WindowState::default())
        .expect("float first");
    let second = space
        .tear_out_tab(tabs[1], WindowState::default())
        .expect("float second");
    space.bring_to_front(first).expect("focus first");
    let second_leaf = tree_of(&space, Some(second)).root().expect("root");
    let new_leaf = space
        .move_tab_to_floating_split(tabs[0], second, second_leaf, Axis::Horizontal, true)
        .expect("split out of first float");
    assert!(space.floating(first).is_none());
    assert_eq!(space.focused(), Some(second));
    let second_tree = tree_of(&space, Some(second));
    assert_eq!(second_tree.leaf_tabs(new_leaf), Some(&[tabs[0]][..]));
    let children = match second_tree.node(second_leaf) {
        Some(Node::Split { children, .. }) => children.clone(),
        other => panic!("expected split, got {other:?}"),
    };
    assert_eq!(children[0], new_leaf);
    assert_eq!(second_tree.leaf_tabs(children[1]), Some(&[tabs[1]][..]));
    assert_valid(&space);

    // 错误路径原子性：目标 DenyAll、源 Locked。
    let tabs = mint(3);
    let mut space = DockSpace::new(leaf_tree(vec![tabs[0], tabs[1], tabs[2]]));
    let source_leaf = space.main().root().expect("root");
    let float = space
        .tear_out_tab(tabs[2], WindowState::default())
        .expect("float target");
    let float_leaf = tree_of(&space, Some(float)).root().expect("root");
    space
        .set_leaf_policy(
            Some(float),
            float_leaf,
            LeafPolicy::new(LeafDropPolicy::DenyAll, LeafDragPolicy::Free),
        )
        .expect("DenyAll target");
    let before = space_fp(&space);
    assert_eq!(
        space.move_tab_to_floating_split(tabs[0], float, float_leaf, Axis::Horizontal, true),
        Err(SurfaceError::Tree(TreeError::OperationForbidden {
            node: float_leaf,
            violation: PolicyViolation::SplitForbidden,
        }))
    );
    assert_eq!(space_fp(&space), before);

    space
        .set_leaf_policy(Some(float), float_leaf, LeafPolicy::default())
        .expect("reset target");
    space
        .set_leaf_policy(
            None,
            source_leaf,
            LeafPolicy::new(LeafDropPolicy::AllowAll, LeafDragPolicy::Locked),
        )
        .expect("Locked source");
    let before = space_fp(&space);
    assert_eq!(
        space.move_tab_to_floating_split(tabs[0], float, float_leaf, Axis::Horizontal, true),
        Err(SurfaceError::Tree(TreeError::OperationForbidden {
            node: source_leaf,
            violation: PolicyViolation::MoveForbidden,
        }))
    );
    assert_eq!(space_fp(&space), before);
    assert_valid(&space);
}

#[test]
fn move_tab_to_surface_root_split_variants_and_errors() {
    // 同一主 surface 的根级拆分。
    let tabs = mint(2);
    let mut main = leaf_tree(vec![tabs[0]]);
    let root = main.root().expect("root");
    main.split_leaf(root, Axis::Horizontal, vec![tabs[1]], false)
        .expect("split");
    let mut space = DockSpace::new(main);
    let leaves = leaves_of(&space, None);
    let rev = space.main().revision();
    let new_leaf = space
        .move_tab_to_surface_root_split(tabs[1], None, Axis::Vertical, true)
        .expect("main root split");
    assert_eq!(space.main().revision(), rev + 1);
    let root = space.main().root().expect("root");
    let children = match space.main().node(root) {
        Some(Node::Split {
            axis,
            children,
            fractions,
        }) => {
            assert_eq!(*axis, Axis::Vertical);
            assert_eq!(fractions, &vec![0.5, 0.5]);
            children.clone()
        }
        other => panic!("expected root split, got {other:?}"),
    };
    assert_eq!(children, vec![new_leaf, leaves[0]]);
    assert_eq!(space.main().leaf_tabs(new_leaf), Some(&[tabs[1]][..]));
    assert_eq!(space.main().leaf_tabs(children[1]), Some(&[tabs[0]][..]));
    assert_valid(&space);

    // 多叶浮窗内同浮窗根级拆分。
    let tabs = mint(3);
    let mut space = DockSpace::new(leaf_tree(vec![tabs[0], tabs[1], tabs[2]]));
    let float = space
        .tear_out_tab(tabs[0], WindowState::default())
        .expect("float a");
    let float_leaf = tree_of(&space, Some(float)).root().expect("root");
    let _ = space
        .move_tab_to_floating_split(tabs[1], float, float_leaf, Axis::Horizontal, false)
        .expect("build two-leaf float");
    let before_tabs = {
        let tree = tree_of(&space, Some(float));
        (tree.node_count(), tree.tab_count())
    };
    let new_leaf = space
        .move_tab_to_surface_root_split(tabs[0], Some(float), Axis::Vertical, true)
        .expect("float root split");
    let tree = tree_of(&space, Some(float));
    assert_eq!((tree.node_count(), tree.tab_count()), before_tabs);
    assert_eq!(tree.leaf_tabs(new_leaf), Some(&[tabs[0]][..]));
    assert_eq!(
        layout_leaves(tree)
            .iter()
            .map(|leaf| tree.leaf_tabs(*leaf).expect("leaf").to_vec())
            .collect::<Vec<_>>(),
        vec![vec![tabs[0]], vec![tabs[1]]]
    );
    assert_valid(&space);

    // 浮窗 -> 主 surface：源浮窗清空销毁，焦点回到主 surface。
    let tabs = mint(2);
    let mut space = DockSpace::new(leaf_tree(vec![tabs[0], tabs[1]]));
    let float = space
        .tear_out_tab(tabs[0], WindowState::default())
        .expect("float a");
    assert_eq!(space.focused(), Some(float));
    let new_leaf = space
        .move_tab_to_surface_root_split(tabs[0], None, Axis::Horizontal, false)
        .expect("float to main root split");
    assert!(space.floating(float).is_none());
    assert_eq!(space.focused(), None);
    let children = match space.main().root() {
        Some(root) => match space.main().node(root) {
            Some(Node::Split { children, .. }) => children.clone(),
            other => panic!("expected split, got {other:?}"),
        },
        None => panic!("expected root"),
    };
    assert_eq!(children[1], new_leaf);
    assert_eq!(space.main().tab_count(), 2);
    assert_valid(&space);

    // 主树为空时根级拆分直接建出叶子。
    let tab = TabId::mint();
    let mut space = DockSpace::new(leaf_tree(vec![tab]));
    let float = space
        .tear_out_tab(tab, WindowState::default())
        .expect("float tab");
    assert_eq!(space.main().root(), None);
    let new_leaf = space
        .move_tab_to_surface_root_split(tab, None, Axis::Vertical, false)
        .expect("root split into empty main");
    assert!(space.floating(float).is_none());
    assert_eq!(space.focused(), None);
    assert_eq!(space.main().root(), Some(new_leaf));
    assert_eq!(space.main().leaf_tabs(new_leaf), Some(&[tab][..]));
    assert_eq!(
        space.main().leaf_policy(new_leaf),
        Some(LeafPolicy::default())
    );
    assert_valid(&space);

    // 错误路径原子性。
    let tabs = mint(3);
    let mut space = DockSpace::new(leaf_tree(vec![tabs[0], tabs[1], tabs[2]]));
    let source_leaf = space.main().root().expect("root");
    let float = space
        .tear_out_tab(tabs[2], WindowState::default())
        .expect("float target");
    space
        .set_leaf_policy(
            None,
            source_leaf,
            LeafPolicy::new(LeafDropPolicy::AllowAll, LeafDragPolicy::Locked),
        )
        .expect("Locked source");
    let before = space_fp(&space);
    assert_eq!(
        space.move_tab_to_surface_root_split(tabs[0], Some(float), Axis::Horizontal, true),
        Err(SurfaceError::Tree(TreeError::OperationForbidden {
            node: source_leaf,
            violation: PolicyViolation::MoveForbidden,
        }))
    );
    assert_eq!(space_fp(&space), before);
    let stale = stale_surface();
    assert_eq!(
        space.move_tab_to_surface_root_split(tabs[0], Some(stale), Axis::Horizontal, true),
        Err(SurfaceError::SurfaceNotFound { surface: stale })
    );
    let unknown = TabId::mint();
    assert_eq!(
        space.move_tab_to_surface_root_split(unknown, None, Axis::Horizontal, true),
        Err(SurfaceError::Tree(TreeError::TabNotFound { tab: unknown }))
    );
    assert_eq!(space_fp(&space), before);
    assert_valid(&space);
}

#[test]
fn move_leaf_to_surface_leaf_split_root_variants_and_errors() {
    // 主树 -> 浮窗叶子合并：保留目标策略与源 active。
    let tabs = mint(3);
    let mut main = leaf_tree(vec![tabs[0], tabs[1]]);
    let root = main.root().expect("root");
    main.activate(tabs[1]).expect("activate b");
    let second = main
        .split_leaf(root, Axis::Horizontal, vec![tabs[2]], false)
        .expect("split c");
    let leaves = layout_leaves(&main);
    let source_leaf = leaves[0];
    let source_policy = LeafPolicy::new(LeafDropPolicy::DenyAll, LeafDragPolicy::NoFloat);
    main.set_leaf_policy(source_leaf, source_policy)
        .expect("source policy");
    let mut space = DockSpace::new(main);
    let float = space
        .tear_out_leaf(second, WindowState::default())
        .expect("tear out c");
    let float_leaf = tree_of(&space, Some(float)).root().expect("root");
    let target_policy = LeafPolicy::new(LeafDropPolicy::AllowAll, LeafDragPolicy::Locked);
    space
        .set_leaf_policy(Some(float), float_leaf, target_policy)
        .expect("target policy");
    let main_rev = space.main().revision();
    let float_rev = tree_of(&space, Some(float)).revision();
    space
        .move_leaf_to_surface_leaf(None, source_leaf, Some(float), float_leaf)
        .expect("merge main leaf into floating leaf");
    assert_eq!(space.main().revision(), main_rev + 1);
    assert_eq!(tree_of(&space, Some(float)).revision(), float_rev + 1);
    assert_eq!(space.main().root(), None);
    let float_tree = tree_of(&space, Some(float));
    assert_eq!(
        float_tree.leaf_tabs(float_leaf),
        Some(&[tabs[2], tabs[0], tabs[1]][..])
    );
    assert_eq!(float_tree.active_tab(float_leaf), Some(tabs[1]));
    assert_eq!(float_tree.leaf_policy(float_leaf), Some(target_policy));
    assert_valid(&space);

    // 同主 surface 合并与自搬迁拒绝。
    let tabs = mint(2);
    let mut main = leaf_tree(vec![tabs[0]]);
    let root = main.root().expect("root");
    let right = main
        .split_leaf(root, Axis::Horizontal, vec![tabs[1]], false)
        .expect("split");
    let left = layout_leaves(&main)[0];
    let mut space = DockSpace::new(main);
    let before = space_fp(&space);
    assert_eq!(
        space.move_leaf_to_surface_leaf(None, left, None, left),
        Err(SurfaceError::Tree(TreeError::SelfMove { node: left }))
    );
    assert_eq!(space_fp(&space), before);
    let rev = space.main().revision();
    space
        .move_leaf_to_surface_leaf(None, left, None, right)
        .expect("merge same-surface leaves");
    assert_eq!(space.main().revision(), rev + 1);
    assert_eq!(space.main().leaf_tabs(right), Some(&[tabs[1], tabs[0]][..]));
    assert_eq!(space.main().active_tab(right), Some(tabs[0]));
    assert_valid(&space);

    // 浮窗 -> 浮窗整叶合并：源外壳销毁、焦点转移。
    let tabs = mint(3);
    let mut main = leaf_tree(vec![tabs[0], tabs[1]]);
    let root = main.root().expect("root");
    main.activate(tabs[1]).expect("activate b");
    main.split_leaf(root, Axis::Horizontal, vec![tabs[2]], false)
        .expect("split c");
    let leaves = layout_leaves(&main);
    let left = leaves[0];
    let right = leaves[1];
    let mut space = DockSpace::new(main);
    let first = space
        .tear_out_leaf(left, WindowState::default())
        .expect("float first");
    let second = space
        .tear_out_leaf(right, WindowState::default())
        .expect("float second");
    space.bring_to_front(first).expect("focus first");
    let first_leaf = tree_of(&space, Some(first)).root().expect("root");
    let second_leaf = tree_of(&space, Some(second)).root().expect("root");
    space
        .set_leaf_policy(
            Some(first),
            first_leaf,
            LeafPolicy::new(LeafDropPolicy::SplitOnly, LeafDragPolicy::NoFloat),
        )
        .expect("source policy");
    let target_policy = LeafPolicy::new(LeafDropPolicy::AllowAll, LeafDragPolicy::Free);
    space
        .set_leaf_policy(Some(second), second_leaf, target_policy)
        .expect("target policy");
    space
        .move_leaf_to_surface_leaf(Some(first), first_leaf, Some(second), second_leaf)
        .expect("merge floating leaf into floating leaf");
    assert!(space.floating(first).is_none());
    assert_eq!(space.focused(), Some(second));
    let second_tree = tree_of(&space, Some(second));
    assert_eq!(
        second_tree.leaf_tabs(second_leaf),
        Some(&[tabs[2], tabs[0], tabs[1]][..])
    );
    assert_eq!(second_tree.active_tab(second_leaf), Some(tabs[1]));
    assert_eq!(second_tree.leaf_policy(second_leaf), Some(target_policy));
    assert_valid(&space);

    // 主树 -> 浮窗叶子旁拆分：继承源策略与 active。
    let tabs = mint(3);
    let mut main = leaf_tree(vec![tabs[0], tabs[1]]);
    let root = main.root().expect("root");
    main.activate(tabs[1]).expect("activate b");
    let right = main
        .split_leaf(root, Axis::Horizontal, vec![tabs[2]], false)
        .expect("split c");
    let left = layout_leaves(&main)[0];
    let source_policy = LeafPolicy::new(LeafDropPolicy::SplitOnly, LeafDragPolicy::NoFloat);
    main.set_leaf_policy(left, source_policy)
        .expect("source policy");
    let mut space = DockSpace::new(main);
    let float = space
        .tear_out_leaf(right, WindowState::default())
        .expect("float target");
    let float_leaf = tree_of(&space, Some(float)).root().expect("root");
    let target_policy = LeafPolicy::new(LeafDropPolicy::SplitOnly, LeafDragPolicy::Locked);
    space
        .set_leaf_policy(Some(float), float_leaf, target_policy)
        .expect("target policy");
    let new_leaf = space
        .move_leaf_to_surface_split(None, left, Some(float), float_leaf, Axis::Vertical, true)
        .expect("split main leaf beside float leaf");
    assert_eq!(space.main().root(), None);
    let float_tree = tree_of(&space, Some(float));
    assert_eq!(
        float_tree.leaf_tabs(new_leaf),
        Some(&[tabs[0], tabs[1]][..])
    );
    assert_eq!(float_tree.active_tab(new_leaf), Some(tabs[1]));
    assert_eq!(float_tree.leaf_policy(new_leaf), Some(source_policy));
    let children = match float_tree.node(float_leaf) {
        Some(Node::Split { children, .. }) => children.clone(),
        other => panic!("expected split at old float leaf, got {other:?}"),
    };
    assert_eq!(children[0], new_leaf);
    assert_eq!(float_tree.leaf_tabs(children[1]), Some(&[tabs[2]][..]));
    assert_eq!(float_tree.leaf_policy(children[1]), Some(target_policy));
    assert_valid(&space);

    // 浮窗 -> 主树叶子旁拆分。
    let tabs = mint(3);
    let mut main = leaf_tree(vec![tabs[0], tabs[1]]);
    let root = main.root().expect("root");
    main.activate(tabs[1]).expect("activate b");
    main.split_leaf(root, Axis::Horizontal, vec![tabs[2]], false)
        .expect("split c");
    let leaves = layout_leaves(&main);
    let float_source = leaves[0];
    let main_target = leaves[1];
    let source_policy = LeafPolicy::new(LeafDropPolicy::DenyAll, LeafDragPolicy::NoFloat);
    let mut space = DockSpace::new(main);
    let float = space
        .tear_out_leaf(float_source, WindowState::default())
        .expect("float source");
    let float_leaf = tree_of(&space, Some(float)).root().expect("root");
    space
        .set_leaf_policy(Some(float), float_leaf, source_policy)
        .expect("source policy");
    let rev = space.main().revision();
    let new_leaf = space
        .move_leaf_to_surface_split(
            Some(float),
            float_leaf,
            None,
            main_target,
            Axis::Horizontal,
            false,
        )
        .expect("dock floating leaf into main split");
    assert!(space.floating(float).is_none());
    assert_eq!(space.focused(), None);
    assert_eq!(space.main().revision(), rev + 1);
    assert_eq!(
        space.main().leaf_tabs(new_leaf),
        Some(&[tabs[0], tabs[1]][..])
    );
    assert_eq!(space.main().active_tab(new_leaf), Some(tabs[1]));
    assert_eq!(space.main().leaf_policy(new_leaf), Some(source_policy));
    let children = match space.main().node(main_target) {
        Some(Node::Split { children, .. }) => children.clone(),
        other => panic!("expected split at main target, got {other:?}"),
    };
    assert_eq!(children[1], new_leaf);
    assert_eq!(space.main().leaf_tabs(children[0]), Some(&[tabs[2]][..]));
    assert_valid(&space);

    // 主树 -> 浮窗根级拆分。
    let tabs = mint(3);
    let mut main = leaf_tree(vec![tabs[0], tabs[1]]);
    let root = main.root().expect("root");
    main.activate(tabs[1]).expect("activate b");
    let right = main
        .split_leaf(root, Axis::Horizontal, vec![tabs[2]], false)
        .expect("split c");
    let left = layout_leaves(&main)[0];
    let source_policy = LeafPolicy::new(LeafDropPolicy::DenyAll, LeafDragPolicy::NoFloat);
    main.set_leaf_policy(left, source_policy)
        .expect("source policy");
    let mut space = DockSpace::new(main);
    let float = space
        .tear_out_leaf(right, WindowState::default())
        .expect("float target");
    let float_root = tree_of(&space, Some(float)).root().expect("root");
    let new_leaf = space
        .move_leaf_to_surface_root_split(None, left, Some(float), Axis::Vertical, true)
        .expect("root split main leaf into float");
    assert_eq!(space.main().root(), None);
    let float_tree = tree_of(&space, Some(float));
    assert_eq!(float_tree.root().map(|root| root != float_root), Some(true));
    assert_eq!(
        float_tree.leaf_tabs(new_leaf),
        Some(&[tabs[0], tabs[1]][..])
    );
    assert_eq!(float_tree.active_tab(new_leaf), Some(tabs[1]));
    assert_eq!(float_tree.leaf_policy(new_leaf), Some(source_policy));
    assert_valid(&space);

    // 浮窗 -> 空主树根级拆分：新叶继承策略与 active 并成为主树根。
    let tabs = mint(2);
    let mut main = leaf_tree(vec![tabs[0], tabs[1]]);
    let leaf = main.root().expect("root");
    main.activate(tabs[1]).expect("activate b");
    let source_policy = LeafPolicy::new(LeafDropPolicy::SplitOnly, LeafDragPolicy::NoFloat);
    let mut space = DockSpace::new(main);
    let float = space
        .tear_out_leaf(leaf, WindowState::default())
        .expect("float source");
    let float_leaf = tree_of(&space, Some(float)).root().expect("root");
    space
        .set_leaf_policy(Some(float), float_leaf, source_policy)
        .expect("source policy");
    assert_eq!(space.main().root(), None);
    let rev = space.main().revision();
    let new_leaf = space
        .move_leaf_to_surface_root_split(Some(float), float_leaf, None, Axis::Horizontal, false)
        .expect("root split floating leaf into empty main");
    assert!(space.floating(float).is_none());
    assert_eq!(space.focused(), None);
    assert_eq!(space.main().revision(), rev + 1);
    assert_eq!(space.main().root(), Some(new_leaf));
    assert_eq!(
        space.main().leaf_tabs(new_leaf),
        Some(&[tabs[0], tabs[1]][..])
    );
    assert_eq!(space.main().active_tab(new_leaf), Some(tabs[1]));
    assert_eq!(space.main().leaf_policy(new_leaf), Some(source_policy));
    assert_valid(&space);

    // 同 surface 唯一根叶子的根级拆分是布局不变的空操作。
    let tabs = mint(2);
    let main = leaf_tree(vec![tabs[0], tabs[1]]);
    let root = main.root().expect("root");
    let mut space = DockSpace::new(main);
    let rev = space.main().revision();
    let before = space_fp(&space);
    assert_eq!(
        space.move_leaf_to_surface_root_split(None, root, None, Axis::Vertical, true),
        Ok(root)
    );
    assert_eq!(space.main().revision(), rev);
    assert_eq!(space_fp(&space), before);

    // 错误路径原子性：目标策略、源策略、缺失 surface。
    let tabs = mint(4);
    let mut main = leaf_tree(vec![tabs[0]]);
    let root = main.root().expect("root");
    let right = main
        .split_leaf(root, Axis::Horizontal, vec![tabs[1]], false)
        .expect("split right");
    let left = layout_leaves(&main)[0];
    let mut space = DockSpace::new(main);
    let float = space
        .tear_out_leaf(right, WindowState::default())
        .expect("float target");
    let float_leaf = tree_of(&space, Some(float)).root().expect("root");
    space
        .set_leaf_policy(
            Some(float),
            float_leaf,
            LeafPolicy::new(LeafDropPolicy::SplitOnly, LeafDragPolicy::Free),
        )
        .expect("SplitOnly target");
    let before = space_fp(&space);
    assert_eq!(
        space.move_leaf_to_surface_leaf(None, left, Some(float), float_leaf),
        Err(SurfaceError::Tree(TreeError::OperationForbidden {
            node: float_leaf,
            violation: PolicyViolation::AppendForbidden,
        }))
    );
    assert_eq!(space_fp(&space), before);

    space
        .set_leaf_policy(
            Some(float),
            float_leaf,
            LeafPolicy::new(LeafDropPolicy::DenyAll, LeafDragPolicy::Free),
        )
        .expect("DenyAll target");
    let before = space_fp(&space);
    assert_eq!(
        space.move_leaf_to_surface_split(
            None,
            left,
            Some(float),
            float_leaf,
            Axis::Horizontal,
            true
        ),
        Err(SurfaceError::Tree(TreeError::OperationForbidden {
            node: float_leaf,
            violation: PolicyViolation::SplitForbidden,
        }))
    );
    assert_eq!(space_fp(&space), before);

    space
        .set_leaf_policy(Some(float), float_leaf, LeafPolicy::default())
        .expect("reset target");
    for drag in [LeafDragPolicy::StayInLeaf, LeafDragPolicy::Locked] {
        space
            .set_leaf_policy(None, left, LeafPolicy::new(LeafDropPolicy::AllowAll, drag))
            .expect("restrict source");
        let before = space_fp(&space);
        let expected = SurfaceError::Tree(TreeError::OperationForbidden {
            node: left,
            violation: PolicyViolation::MoveForbidden,
        });
        assert_eq!(
            space.move_leaf_to_surface_leaf(None, left, Some(float), float_leaf),
            Err(expected.clone())
        );
        assert_eq!(
            space.move_leaf_to_surface_split(
                None,
                left,
                Some(float),
                float_leaf,
                Axis::Horizontal,
                true
            ),
            Err(expected.clone())
        );
        assert_eq!(
            space.move_leaf_to_surface_root_split(None, left, Some(float), Axis::Horizontal, true),
            Err(expected)
        );
        assert_eq!(space_fp(&space), before);
    }

    let stale = stale_surface();
    let before = space_fp(&space);
    assert_eq!(
        space.move_leaf_to_surface_leaf(None, left, Some(stale), float_leaf),
        Err(SurfaceError::SurfaceNotFound { surface: stale })
    );
    assert_eq!(space_fp(&space), before);
    assert_valid(&space);
}
