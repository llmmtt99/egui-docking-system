//! 多 surface 与浮动窗口模型的集成测试。

use docking_core::{
    Axis, ClosePolicy, DockSpace, Node, NodeId, SpaceValidationError, SurfaceError, SurfaceId,
    TabId, Tree, Vec2, WindowState,
};

fn leaf_tree(tabs: Vec<TabId>) -> Tree {
    Tree::new_with_leaf(tabs).expect("non-empty unique tabs")
}

fn tabs_of_tree(tree: &Tree) -> Vec<TabId> {
    tree.iter_leaves()
        .flat_map(|(_, node)| match node {
            Node::Leaf { tabs, .. } => tabs.clone(),
            Node::Split { .. } => Vec::new(),
        })
        .collect()
}

fn all_tabs(space: &DockSpace) -> Vec<TabId> {
    let mut tabs = tabs_of_tree(space.main());
    for id in space.floating_ids_by_z_order() {
        if let Some(surface) = space.floating(id) {
            tabs.extend(tabs_of_tree(surface.tree()));
        }
    }
    tabs
}

fn main_leaves(space: &DockSpace) -> Vec<NodeId> {
    space.main().iter_leaves().map(|(id, _)| id).collect()
}

fn split_ids(tree: &Tree) -> Vec<NodeId> {
    let mut splits = Vec::new();
    let Some(root) = tree.root() else {
        return splits;
    };
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        if let Some(Node::Split { children, .. }) = tree.node(id) {
            splits.push(id);
            stack.extend(children.iter().copied());
        }
    }
    splits
}

fn assert_ok(space: &DockSpace, context: &str) {
    if let Err(errors) = space.validate_all() {
        panic!("{context}: validate_all failed: {errors:?}");
    }
}

/// 手写 LCG：固定种子，避免引入 rand。
struct Lcg(u64);

impl Lcg {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u32(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 32) as u32
    }

    fn below(&mut self, bound: usize) -> usize {
        if bound == 0 {
            0
        } else {
            (self.next_u32() as usize) % bound
        }
    }
}

#[test]
fn surface_id_is_generation_checked_after_delete() {
    let first_tab = TabId::mint();
    let second_tab = TabId::mint();
    let mut space = DockSpace::new(leaf_tree(vec![first_tab, second_tab]));

    let target_leaf = space.main().root().expect("main root");
    let first = space
        .tear_out_tab(first_tab, WindowState::default())
        .expect("first tear out");
    space
        .set_close_policy(first, ClosePolicy::Delete)
        .expect("set policy");
    space.close_floating(first).expect("delete close");
    assert!(space.floating(first).is_none());

    let second = space
        .tear_out_tab(second_tab, WindowState::default())
        .expect("second tear out");
    assert_ne!(first, second);
    assert!(space.floating(second).is_some());
    assert_ok(&space, "after generation reuse");

    for error in [
        space.bring_to_front(first),
        space.reopen_floating(first),
        space.set_window_geometry(first, Vec2::ZERO, Vec2::new(10.0, 10.0)),
        space.close_floating(first),
        space.dock_back_to_leaf(first, target_leaf),
    ] {
        assert!(matches!(error, Err(SurfaceError::SurfaceNotFound { .. })));
    }
    assert!(space.floating(second).is_some());
    assert_ok(&space, "stale id rejected");
}

#[test]
fn tear_out_tab_moves_from_main_and_assigns_monotonic_z_order() {
    let tabs = [TabId::mint(), TabId::mint(), TabId::mint()];
    let mut space = DockSpace::new(leaf_tree(tabs.to_vec()));
    let main_leaf = space.main().root().expect("main root");

    let mut window = WindowState::new(Vec2::new(10.0, 20.0), Vec2::new(300.0, 200.0));
    window.minimized = true;
    window.close_policy = ClosePolicy::Detach;
    window.z_order = 99;
    let first = space
        .tear_out_tab(tabs[1], window)
        .expect("tear out middle tab");

    assert_eq!(
        space.main().leaf_tabs(main_leaf),
        Some(&[tabs[0], tabs[2]][..])
    );
    let surface = space.floating(first).expect("floating exists");
    assert_eq!(
        surface
            .tree()
            .leaf_tabs(surface.tree().root().expect("root")),
        Some(&[tabs[1]][..])
    );
    assert_eq!(surface.window().pos, Vec2::new(10.0, 20.0));
    assert_eq!(surface.window().size, Vec2::new(300.0, 200.0));
    assert!(surface.window().minimized);
    assert!(surface.window().visible);
    assert_eq!(surface.window().close_policy, ClosePolicy::Detach);
    assert_eq!(surface.window().z_order, 1, "caller z_order is overwritten");
    assert_eq!(space.next_z_order(), 1);
    assert_eq!(space.focused(), Some(first));
    assert_ok(&space, "after first tear out");

    let second = space
        .tear_out_tab(
            tabs[2],
            WindowState::new(Vec2::ZERO, Vec2::new(100.0, 100.0)),
        )
        .expect("tear out last main tab");
    assert_eq!(space.floating(second).expect("second").window().z_order, 2);
    assert_eq!(space.next_z_order(), 2);
    assert_eq!(space.focused(), Some(second));
    assert!(space.is_in_front_of(second, first));
    assert!(!space.is_in_front_of(first, second));
    assert_eq!(space.floating_ids_by_z_order(), vec![second, first]);

    space.bring_to_front(first).expect("bring first to front");
    assert_eq!(space.floating(first).expect("first").window().z_order, 3);
    assert_eq!(space.next_z_order(), 3);
    assert_eq!(space.focused(), Some(first));
    assert!(space.is_in_front_of(first, second));
    assert_eq!(space.floating_ids_by_z_order(), vec![first, second]);
    assert!(!space.is_in_front_of(first, first));
    assert_ok(&space, "after bring to front");

    // 从浮窗中再摘出唯一 tab：旧空壳被销毁，新浮窗获得下一个单调 z_order。
    let third = space
        .tear_out_tab(
            tabs[2],
            WindowState::new(Vec2::new(1.0, 1.0), Vec2::new(50.0, 50.0)),
        )
        .expect("tear out from floating");
    assert_ne!(third, second);
    assert!(space.floating(second).is_none());
    assert_eq!(space.floating_count(), 2);
    assert_eq!(space.floating(third).expect("third").window().z_order, 4);
    assert_eq!(space.next_z_order(), 4);
    assert_eq!(space.floating_ids_by_z_order(), vec![third, first]);
    assert_ok(&space, "after re-tear out");
}

#[test]
fn tear_out_tab_rejects_invalid_input_atomically() {
    let tabs = [TabId::mint(), TabId::mint()];
    let mut space = DockSpace::new(leaf_tree(tabs.to_vec()));
    let main_revision = space.main().revision();
    let unknown = TabId::mint();

    let error = space
        .tear_out_tab(unknown, WindowState::default())
        .expect_err("unknown tab");
    assert_eq!(
        error,
        SurfaceError::Tree(docking_core::TreeError::TabNotFound { tab: unknown })
    );

    for window in [
        WindowState::new(Vec2::new(f32::NAN, 0.0), Vec2::new(10.0, 10.0)),
        WindowState::new(Vec2::new(0.0, f32::INFINITY), Vec2::new(10.0, 10.0)),
        WindowState::new(Vec2::ZERO, Vec2::new(f32::NAN, 10.0)),
        WindowState::new(Vec2::ZERO, Vec2::new(-1.0, 10.0)),
        WindowState::new(Vec2::ZERO, Vec2::new(10.0, -1.0)),
    ] {
        let error = space
            .tear_out_tab(tabs[0], window)
            .expect_err("invalid geometry");
        assert!(matches!(error, SurfaceError::InvalidGeometry { .. }));
    }

    assert_eq!(space.main().revision(), main_revision);
    assert_eq!(space.floating_count(), 0);
    assert_eq!(space.next_z_order(), 0);
    assert_eq!(space.focused(), None);
    assert_eq!(tabs_of_tree(space.main()), tabs.to_vec());
    assert_ok(&space, "failed tear out must not mutate");
}

#[test]
fn tear_out_leaf_moves_whole_leaf_and_orders_new_leaf() {
    let first = TabId::mint();
    let second = TabId::mint();
    let third = TabId::mint();
    let fourth = TabId::mint();
    let mut main = leaf_tree(vec![first, second]);
    let root = main.root().expect("root");
    let other_leaf = main
        .split_leaf(root, Axis::Horizontal, vec![third, fourth], false)
        .expect("split");
    let mut space = DockSpace::new(main);

    let window = WindowState::new(Vec2::new(30.0, 40.0), Vec2::new(320.0, 240.0));
    let floating = space
        .tear_out_leaf(other_leaf, window)
        .expect("tear out leaf");
    let floating_tree = space.floating(floating).expect("float").tree();
    assert_eq!(
        floating_tree
            .root()
            .and_then(|r| floating_tree.leaf_tabs(r))
            .map(<[TabId]>::to_vec),
        Some(vec![third, fourth])
    );
    assert_eq!(tabs_of_tree(space.main()), vec![first, second]);
    assert_eq!(space.focused(), Some(floating));
    assert_ok(&space, "after tear out leaf");

    // 摘出主树最后一片叶子后主树可以合法地变空。
    let main_leaf = space.main().root().expect("remaining root");
    let second_float = space
        .tear_out_leaf(main_leaf, WindowState::default())
        .expect("tear out last leaf");
    assert_eq!(space.main().root(), None);
    assert_eq!(
        tabs_of_tree(space.floating(second_float).expect("float").tree()),
        vec![first, second]
    );
    assert_ok(&space, "empty main with floating surface");
}

#[test]
fn tear_out_leaf_rejects_bad_target_atomically() {
    let first = TabId::mint();
    let second = TabId::mint();
    let mut main = leaf_tree(vec![first]);
    let root = main.root().expect("root");
    main.split_leaf(root, Axis::Vertical, vec![second], false)
        .expect("split");
    let mut space = DockSpace::new(main);
    let split = split_ids(space.main())[0];
    let main_revision = space.main().revision();

    let error = space
        .tear_out_leaf(split, WindowState::default())
        .expect_err("not a leaf");
    assert_eq!(
        error,
        SurfaceError::Tree(docking_core::TreeError::NotALeaf { node: split })
    );
    assert_eq!(space.main().revision(), main_revision);

    let stale_leaf = main_leaves(&space)[0];
    let extracted = space.main_mut().extract_leaf(stale_leaf).expect("extract");
    assert!(!extracted.is_empty());
    let main_revision_after = space.main().revision();
    let error = space
        .tear_out_leaf(stale_leaf, WindowState::default())
        .expect_err("stale leaf id");
    assert!(matches!(
        error,
        SurfaceError::Tree(docking_core::TreeError::NodeNotFound { .. })
    ));
    let error = space
        .tear_out_leaf(
            stale_leaf,
            WindowState::new(Vec2::ZERO, Vec2::new(-1.0, 10.0)),
        )
        .expect_err("bad geometry");
    assert!(matches!(error, SurfaceError::InvalidGeometry { .. }));

    assert_eq!(space.main().revision(), main_revision_after);
    assert_eq!(space.floating_count(), 0);
    assert_eq!(space.next_z_order(), 0);
    assert!(main_revision_after > main_revision);
    assert_ok(&space, "failed leaf tear out must not mutate");
}

#[test]
fn dock_back_to_leaf_moves_tabs_and_destroys_source() {
    let tabs = [TabId::mint(), TabId::mint(), TabId::mint()];
    let mut space = DockSpace::new(leaf_tree(tabs.to_vec()));
    let floating = space
        .tear_out_tab(tabs[1], WindowState::default())
        .expect("tear out");
    let main_leaf = space.main().root().expect("main root");

    space
        .dock_back_to_leaf(floating, main_leaf)
        .expect("dock back to leaf");
    assert_eq!(
        space.main().leaf_tabs(main_leaf),
        Some(&[tabs[0], tabs[2], tabs[1]][..])
    );
    assert_eq!(space.main().active_tab(main_leaf), Some(tabs[1]));
    assert!(space.floating(floating).is_none());
    assert_eq!(space.floating_count(), 0);
    assert_eq!(space.focused(), None);
    assert_ok(&space, "after dock back to leaf");
    assert!(space.dock_back_to_leaf(floating, main_leaf).is_err());
}

#[test]
fn dock_back_to_leaf_failure_is_atomic() {
    let first = TabId::mint();
    let second = TabId::mint();
    let mut main = leaf_tree(vec![first, second]);
    let root = main.root().expect("root");
    main.split_leaf(root, Axis::Horizontal, vec![TabId::mint()], false)
        .expect("split");
    let mut space = DockSpace::new(main);
    let floating = space
        .tear_out_tab(second, WindowState::default())
        .expect("tear out");
    let split = split_ids(space.main())[0];
    let main_revision = space.main().revision();
    let main_tabs = tabs_of_tree(space.main());

    let error = space
        .dock_back_to_leaf(floating, split)
        .expect_err("split is not a leaf");
    assert_eq!(
        error,
        SurfaceError::Tree(docking_core::TreeError::NotALeaf { node: split })
    );
    assert!(space.floating(floating).is_some());
    assert_eq!(space.main().revision(), main_revision);
    assert_eq!(tabs_of_tree(space.main()), main_tabs);
    assert_eq!(space.focused(), Some(floating));
    assert_ok(&space, "failed dock back must not mutate");

    // 人为制造跨 surface 重复 tab，验证提交前校验拒绝且不改动任何一方。
    let main_leaf = main_leaves(&space)[0];
    space
        .main_mut()
        .append_tab(main_leaf, second)
        .expect("force duplicate across surfaces");
    let main_tabs = tabs_of_tree(space.main());
    let revision = space.main().revision();
    let error = space
        .dock_back_to_leaf(floating, main_leaf)
        .expect_err("duplicate tab rejected");
    assert_eq!(
        error,
        SurfaceError::Tree(docking_core::TreeError::TabAlreadyExists { tab: second })
    );
    assert_eq!(tabs_of_tree(space.main()), main_tabs);
    assert_eq!(space.main().revision(), revision);
    assert_eq!(
        tabs_of_tree(space.floating(floating).expect("source kept").tree()),
        vec![second]
    );
}

#[test]
fn dock_back_to_split_inserts_before_or_after_and_is_atomic() {
    let first = TabId::mint();
    let second = TabId::mint();
    let mut space = DockSpace::new(leaf_tree(vec![first, second]));
    let floating = space
        .tear_out_tab(second, WindowState::default())
        .expect("tear out");
    let main_leaf = space.main().root().expect("main root");

    let main_leaf_before = main_leaf;
    let new_leaf = space
        .dock_back_to_split(floating, main_leaf, Axis::Horizontal, false)
        .expect("dock back after");
    let root = space.main().root().expect("root");
    // split_leaf 把 target_leaf 原地变成 Split，原内容搬到新的旧内容叶子。
    assert_eq!(root, main_leaf_before);
    match space.main().node(root) {
        Some(Node::Split {
            axis,
            children,
            fractions,
        }) => {
            assert_eq!(*axis, Axis::Horizontal);
            assert_eq!(children.len(), 2);
            assert_eq!(children[1], new_leaf);
            assert_ne!(children[0], children[1]);
            assert_eq!(*fractions, vec![0.5, 0.5]);
            assert_eq!(
                space.main().leaf_tabs(children[0]).map(<[TabId]>::to_vec),
                Some(vec![first])
            );
        }
        other => panic!("expected split, got {other:?}"),
    }
    assert!(space.main().leaf_tabs(main_leaf).is_none());
    assert_eq!(
        space.main().leaf_tabs(new_leaf).map(<[TabId]>::to_vec),
        Some(vec![second])
    );
    assert!(space.floating(floating).is_none());
    assert_eq!(space.focused(), None);
    assert_ok(&space, "after dock back to split");

    // insert_before == true：新叶在前。
    let third = TabId::mint();
    let fourth = TabId::mint();
    let mut space = DockSpace::new(leaf_tree(vec![third, fourth]));
    let floating = space
        .tear_out_tab(fourth, WindowState::default())
        .expect("tear out");
    let main_leaf = space.main().root().expect("main root");
    let before_leaf = space
        .dock_back_to_split(floating, main_leaf, Axis::Vertical, true)
        .expect("dock back before");
    let root = space.main().root().expect("root");
    match space.main().node(root) {
        Some(Node::Split { axis, children, .. }) => {
            assert_eq!(*axis, Axis::Vertical);
            assert_eq!(children.len(), 2);
            assert_eq!(children[0], before_leaf);
            assert_eq!(
                space.main().leaf_tabs(children[1]).map(<[TabId]>::to_vec),
                Some(vec![third])
            );
        }
        other => panic!("expected split, got {other:?}"),
    }
    assert_eq!(
        space.main().leaf_tabs(before_leaf).map(<[TabId]>::to_vec),
        Some(vec![fourth])
    );
    assert_ok(&space, "after dock back before");

    // 失败原子性：对非叶子 split 回停不改动源浮窗或主树。
    let fifth = TabId::mint();
    let sixth = TabId::mint();
    let eighth = TabId::mint();
    let mut main = leaf_tree(vec![fifth]);
    let root = main.root().expect("root");
    main.split_leaf(root, Axis::Horizontal, vec![sixth, eighth], false)
        .expect("split");
    let mut space = DockSpace::new(main);
    let floating = space
        .tear_out_tab(sixth, WindowState::default())
        .expect("tear out");
    let split = split_ids(space.main())[0];
    let revision = space.main().revision();
    let error = space
        .dock_back_to_split(floating, split, Axis::Horizontal, false)
        .expect_err("split target rejected");
    assert_eq!(
        error,
        SurfaceError::Tree(docking_core::TreeError::NotALeaf { node: split })
    );
    assert!(space.floating(floating).is_some());
    assert_eq!(space.main().revision(), revision);
    assert_eq!(
        tabs_of_tree(space.floating(floating).expect("float").tree()),
        vec![sixth]
    );
    assert_ok(&space, "failed dock back split must not mutate");
}

#[test]
fn close_policies_hide_detach_delete() {
    // Hide：保留槽位与内容，reopen 后重新置顶。
    let first = TabId::mint();
    let second = TabId::mint();
    let mut space = DockSpace::new(leaf_tree(vec![first, second]));
    let floating = space
        .tear_out_tab(second, WindowState::default())
        .expect("tear out");
    assert_eq!(
        space
            .floating(floating)
            .expect("float")
            .window()
            .close_policy,
        ClosePolicy::Hide,
        "default policy is Hide"
    );
    space.close_floating(floating).expect("hide");
    let surface = space.floating(floating).expect("hidden surface kept");
    assert!(!surface.window().visible);
    assert_eq!(tabs_of_tree(surface.tree()), vec![second]);
    assert_eq!(space.focused(), None);
    assert_eq!(space.floating(floating).expect("float").window().z_order, 1);
    assert_ok(&space, "hidden surface is valid");

    space.reopen_floating(floating).expect("reopen");
    let surface = space.floating(floating).expect("reopened");
    assert!(surface.window().visible);
    assert_eq!(surface.window().z_order, 2);
    assert_eq!(space.next_z_order(), 2);
    assert_eq!(space.focused(), Some(floating));
    assert_ok(&space, "reopened surface is valid");

    // Delete：连内容一起丢弃。
    let first = TabId::mint();
    let second = TabId::mint();
    let mut space = DockSpace::new(leaf_tree(vec![first, second]));
    let floating = space
        .tear_out_tab(second, WindowState::default())
        .expect("tear out");
    space
        .set_close_policy(floating, ClosePolicy::Delete)
        .expect("set delete");
    space.close_floating(floating).expect("delete");
    assert!(space.floating(floating).is_none());
    assert_eq!(space.floating_count(), 0);
    assert_eq!(tabs_of_tree(space.main()), vec![first]);
    assert_eq!(space.focused(), None);
    assert_ok(&space, "after delete");

    // Detach：内容追加回主树已有叶子，随后销毁浮窗外壳。
    let first = TabId::mint();
    let second = TabId::mint();
    let mut space = DockSpace::new(leaf_tree(vec![first, second]));
    let floating = space
        .tear_out_tab(second, WindowState::default())
        .expect("tear out");
    space
        .set_close_policy(floating, ClosePolicy::Detach)
        .expect("set detach");
    space.close_floating(floating).expect("detach");
    assert!(space.floating(floating).is_none());
    let main_leaf = space.main().root().expect("main root");
    assert_eq!(
        space.main().leaf_tabs(main_leaf).map(<[TabId]>::to_vec),
        Some(vec![first, second])
    );
    assert_eq!(space.main().active_tab(main_leaf), Some(second));
    assert_eq!(space.focused(), None);
    assert_ok(&space, "after detach");

    // Detach 到空主树：用浮窗 tabs 重建主树。
    let only = TabId::mint();
    let mut space = DockSpace::new(leaf_tree(vec![only]));
    let floating = space
        .tear_out_tab(only, WindowState::default())
        .expect("tear out only tab");
    assert_eq!(space.main().root(), None);
    space
        .set_close_policy(floating, ClosePolicy::Detach)
        .expect("set detach");
    space
        .close_floating(floating)
        .expect("detach into empty main");
    assert_eq!(space.floating_count(), 0);
    let main_leaf = space.main().root().expect("main rebuilt");
    assert_eq!(
        space.main().leaf_tabs(main_leaf).map(<[TabId]>::to_vec),
        Some(vec![only])
    );
    assert_ok(&space, "detach into empty main");
}

#[test]
fn closing_focused_surface_moves_focus_to_next_visible_floating() {
    let tabs = [TabId::mint(), TabId::mint(), TabId::mint()];
    let mut space = DockSpace::new(leaf_tree(tabs.to_vec()));
    let first = space
        .tear_out_tab(tabs[0], WindowState::default())
        .expect("tear a");
    let second = space
        .tear_out_tab(tabs[1], WindowState::default())
        .expect("tear b");
    let third = space
        .tear_out_tab(tabs[2], WindowState::default())
        .expect("tear c");
    assert_eq!(space.focused(), Some(third));

    space.close_floating(third).expect("hide third");
    assert_eq!(space.focused(), Some(second));
    space
        .set_close_policy(second, ClosePolicy::Delete)
        .expect("set delete");
    space.close_floating(second).expect("delete second");
    assert_eq!(space.focused(), Some(first));
    space.close_floating(first).expect("hide first");
    assert_eq!(space.focused(), None);
    assert_ok(&space, "focus fallback chain");
}

#[test]
fn geometry_policy_minimized_and_query_setters() {
    let tab = TabId::mint();
    let extra = TabId::mint();
    let mut space = DockSpace::new(leaf_tree(vec![tab, extra]));
    let floating = space
        .tear_out_tab(
            tab,
            WindowState::new(Vec2::new(5.0, 6.0), Vec2::new(300.0, 200.0)),
        )
        .expect("tear out");
    let stale = space
        .tear_out_tab(extra, WindowState::default())
        .expect("tear extra");
    space
        .set_close_policy(stale, ClosePolicy::Delete)
        .expect("policy");
    space.close_floating(stale).expect("delete stale");
    assert_eq!(space.focused(), Some(floating));

    space
        .set_window_geometry(floating, Vec2::new(-20.0, 30.0), Vec2::new(400.0, 250.0))
        .expect("negative position is allowed");
    let window = *space.floating(floating).expect("float").window();
    assert_eq!(window.pos, Vec2::new(-20.0, 30.0));
    assert_eq!(window.size, Vec2::new(400.0, 250.0));

    for (pos, size) in [
        (Vec2::new(f32::NAN, 0.0), Vec2::new(1.0, 1.0)),
        (Vec2::ZERO, Vec2::new(f32::INFINITY, 1.0)),
        (Vec2::ZERO, Vec2::new(-1.0, 1.0)),
    ] {
        let error = space
            .set_window_geometry(floating, pos, size)
            .expect_err("invalid geometry rejected");
        assert!(matches!(error, SurfaceError::InvalidGeometry { .. }));
    }
    let window_after = *space.floating(floating).expect("float").window();
    assert_eq!(window_after.pos, Vec2::new(-20.0, 30.0));
    assert_eq!(window_after.size, Vec2::new(400.0, 250.0));

    space.set_minimized(floating, true).expect("minimize");
    assert!(space.floating(floating).expect("float").window().minimized);
    space.set_minimized(floating, false).expect("restore");
    assert!(!space.floating(floating).expect("float").window().minimized);

    space
        .set_close_policy(floating, ClosePolicy::Delete)
        .expect("policy");
    assert_eq!(
        space
            .floating(floating)
            .expect("float")
            .window()
            .close_policy,
        ClosePolicy::Delete
    );

    // 关闭后 reopen 不清除最小化状态。
    space
        .set_close_policy(floating, ClosePolicy::Hide)
        .expect("policy back to hide");
    space.close_floating(floating).expect("hide");
    space
        .set_minimized(floating, true)
        .expect("minimize hidden");
    space.reopen_floating(floating).expect("reopen");
    assert!(space.floating(floating).expect("float").window().minimized);

    assert!(matches!(
        space.set_minimized(stale, true),
        Err(SurfaceError::SurfaceNotFound { .. })
    ));
    assert!(matches!(
        space.set_close_policy(stale, ClosePolicy::Hide),
        Err(SurfaceError::SurfaceNotFound { .. })
    ));
    assert_ok(&space, "after setters");
}

#[test]
fn bring_to_front_errors_leave_state_unchanged() {
    let tab = TabId::mint();
    let other_tab = TabId::mint();
    let mut space = DockSpace::new(leaf_tree(vec![tab, other_tab]));
    let floating = space
        .tear_out_tab(tab, WindowState::default())
        .expect("tear out");
    let stale = space
        .tear_out_tab(other_tab, WindowState::default())
        .expect("tear out other");
    space
        .set_close_policy(stale, ClosePolicy::Delete)
        .expect("set delete");
    space.close_floating(stale).expect("delete");
    assert_eq!(space.focused(), Some(floating));

    assert_eq!(
        space.bring_to_front(stale).expect_err("stale id"),
        SurfaceError::SurfaceNotFound { surface: stale }
    );
    assert_eq!(space.next_z_order(), 2);
    assert_eq!(space.focused(), Some(floating));
    assert_eq!(space.floating(floating).expect("float").window().z_order, 1);
    assert_ok(&space, "failed bring to front must not mutate");
}

#[test]
fn validate_all_reports_duplicate_tab_across_surfaces() {
    let first = TabId::mint();
    let second = TabId::mint();
    let mut space = DockSpace::new(leaf_tree(vec![first, second]));
    let floating = space
        .tear_out_tab(second, WindowState::default())
        .expect("tear out");
    let main_leaf = space.main().root().expect("main root");
    space
        .main_mut()
        .append_tab(main_leaf, second)
        .expect("Tree only checks its own tabs");

    let errors = space.validate_all().expect_err("cross-surface duplicate");
    assert!(errors.iter().any(|error| matches!(
        error,
        SpaceValidationError::DuplicateTabAcrossSurfaces { tab, first: None, second: Some(id) }
            if *tab == second && *id == floating
    )));
}

// ---------------------------------------------------------------------------
// 随机测试与快照测试
// ---------------------------------------------------------------------------

#[test]
fn random_5000_steps_keep_space_valid() {
    let mut lcg = Lcg::new(0x05EE_DC0D_ED15_EA5E);
    let mut space = DockSpace::new(leaf_tree((0..8).map(|_| TabId::mint()).collect()));
    let mut counts = [0usize; 7];

    for step in 0..5000 {
        let operation = lcg.below(100);
        if operation < 18 {
            let tabs = all_tabs(&space);
            if tabs.is_empty() {
                space = DockSpace::new(leaf_tree(vec![TabId::mint()]));
                continue;
            }
            let tab = tabs[lcg.below(tabs.len())];
            let pos = Vec2::new(
                (lcg.below(800) as f32) - 200.0,
                (lcg.below(600) as f32) - 100.0,
            );
            let size = Vec2::new((lcg.below(500) + 50) as f32, (lcg.below(400) + 50) as f32);
            let window = WindowState::new(pos, size);
            space
                .tear_out_tab(tab, window)
                .unwrap_or_else(|error| panic!("step {step}: tear_out_tab failed: {error:?}"));
            counts[0] += 1;
        } else if operation < 30 {
            let leaves = main_leaves(&space);
            if leaves.is_empty() {
                continue;
            }
            let leaf = leaves[lcg.below(leaves.len())];
            let window = WindowState::new(
                Vec2::new(lcg.below(400) as f32, lcg.below(300) as f32),
                Vec2::new(200.0 + lcg.below(300) as f32, 150.0 + lcg.below(200) as f32),
            );
            space
                .tear_out_leaf(leaf, window)
                .unwrap_or_else(|error| panic!("step {step}: tear_out_leaf failed: {error:?}"));
            counts[1] += 1;
        } else if operation < 48 {
            let floats = space.floating_ids_by_z_order();
            let leaves = main_leaves(&space);
            if floats.is_empty() || leaves.is_empty() {
                continue;
            }
            let surface = floats[lcg.below(floats.len())];
            let leaf = leaves[lcg.below(leaves.len())];
            space
                .dock_back_to_leaf(surface, leaf)
                .unwrap_or_else(|error| panic!("step {step}: dock_back_to_leaf failed: {error:?}"));
            counts[2] += 1;
        } else if operation < 64 {
            let floats = space.floating_ids_by_z_order();
            let leaves = main_leaves(&space);
            if floats.is_empty() || leaves.is_empty() {
                continue;
            }
            let surface = floats[lcg.below(floats.len())];
            let leaf = leaves[lcg.below(leaves.len())];
            let axis = if lcg.below(2) == 0 {
                Axis::Horizontal
            } else {
                Axis::Vertical
            };
            let before = lcg.below(2) == 0;
            space
                .dock_back_to_split(surface, leaf, axis, before)
                .unwrap_or_else(|error| {
                    panic!("step {step}: dock_back_to_split failed: {error:?}")
                });
            counts[3] += 1;
        } else if operation < 82 {
            let floats = space.floating_ids_by_z_order();
            if floats.is_empty() {
                continue;
            }
            let surface = floats[lcg.below(floats.len())];
            let policy = match lcg.below(3) {
                0 => ClosePolicy::Hide,
                1 => ClosePolicy::Detach,
                _ => ClosePolicy::Delete,
            };
            space
                .set_close_policy(surface, policy)
                .unwrap_or_else(|error| panic!("step {step}: set_close_policy failed: {error:?}"));
            space
                .close_floating(surface)
                .unwrap_or_else(|error| panic!("step {step}: close_floating failed: {error:?}"));
            counts[4] += 1;
        } else if operation < 92 {
            let floats = space.floating_ids_by_z_order();
            let hidden: Vec<SurfaceId> = floats
                .into_iter()
                .filter(|id| {
                    space
                        .floating(*id)
                        .is_some_and(|surface| !surface.window().visible)
                })
                .collect();
            if hidden.is_empty() {
                continue;
            }
            let surface = hidden[lcg.below(hidden.len())];
            space
                .reopen_floating(surface)
                .unwrap_or_else(|error| panic!("step {step}: reopen_floating failed: {error:?}"));
            counts[5] += 1;
        } else {
            let floats = space.floating_ids_by_z_order();
            if floats.is_empty() {
                continue;
            }
            let surface = floats[lcg.below(floats.len())];
            match lcg.below(2) {
                0 => space.bring_to_front(surface).unwrap_or_else(|error| {
                    panic!("step {step}: bring_to_front failed: {error:?}")
                }),
                _ => space
                    .set_window_geometry(
                        surface,
                        Vec2::new(
                            (lcg.below(600) as f32) - 300.0,
                            (lcg.below(400) as f32) - 200.0,
                        ),
                        Vec2::new((lcg.below(500) + 20) as f32, (lcg.below(400) + 20) as f32),
                    )
                    .unwrap_or_else(|error| {
                        panic!("step {step}: set_window_geometry failed: {error:?}")
                    }),
            };
            counts[6] += 1;
        }

        assert_ok(&space, &format!("random step {step}"));
    }

    assert!(
        counts.iter().all(|count| *count > 0),
        "all operations should be exercised: {counts:?}"
    );
}

#[cfg(feature = "serde")]
mod snapshot_tests {
    use std::collections::HashMap;

    use docking_core::{
        from_dock_snapshot, migrate, to_dock_snapshot, ClosePolicy, DockSpace, NodeSnapshot,
        Placement, RestoreError, RestoreWarning, Snapshot, SurfaceSnapshot, TabId, Tree, Vec2,
        Vec2Snapshot, WindowState, SCHEMA_VERSION,
    };

    use super::{assert_ok, leaf_tree, tabs_of_tree};

    struct Keys {
        by_id: HashMap<TabId, String>,
        next: usize,
    }

    impl Keys {
        fn new() -> Self {
            Self {
                by_id: HashMap::new(),
                next: 0,
            }
        }

        fn mint(&mut self) -> TabId {
            let tab = TabId::mint();
            let key = format!("tab-{}", self.next);
            self.next += 1;
            self.by_id.insert(tab, key);
            tab
        }

        fn key_of(&self) -> impl Fn(TabId) -> String + '_ {
            move |tab| {
                self.by_id
                    .get(&tab)
                    .cloned()
                    .unwrap_or_else(|| format!("missing-{}", tab.index()))
            }
        }

        fn resolve(&self) -> impl Fn(&String) -> Option<TabId> + '_ {
            move |key| {
                self.by_id
                    .iter()
                    .find_map(|(tab, candidate)| (candidate == key).then_some(*tab))
            }
        }
    }

    fn key_sets(space: &DockSpace, keys: &Keys) -> Vec<Vec<String>> {
        let mut result = Vec::new();
        let mut push = |tree: &Tree| {
            let mut set: Vec<String> = tabs_of_tree(tree)
                .iter()
                .map(|tab| keys.by_id.get(tab).cloned().unwrap_or_default())
                .collect();
            set.sort();
            result.push(set);
        };
        push(space.main());
        for id in space.floating_ids_by_z_order() {
            push(space.floating(id).expect("floating exists").tree());
        }
        result
    }

    #[test]
    fn multi_surface_snapshot_roundtrip() {
        let mut keys = Keys::new();
        let a = keys.mint();
        let b = keys.mint();
        let c = keys.mint();
        let d = keys.mint();
        let mut main = leaf_tree(vec![a, b, c]);
        let root = main.root().expect("root");
        main.split_leaf(root, docking_core::Axis::Vertical, vec![d], false)
            .expect("split");
        let mut space = DockSpace::new(main);

        let mut window_a = WindowState::new(Vec2::new(10.0, 20.0), Vec2::new(300.0, 200.0));
        window_a.minimized = true;
        window_a.close_policy = ClosePolicy::Detach;
        let float_a = space.tear_out_tab(b, window_a).expect("tear a");
        let float_b = space
            .tear_out_tab(
                d,
                WindowState::new(Vec2::new(-50.0, 40.0), Vec2::new(400.0, 300.0)),
            )
            .expect("tear b");
        let float_c = space
            .tear_out_tab(
                c,
                WindowState::new(Vec2::new(100.0, 100.0), Vec2::new(250.0, 180.0)),
            )
            .expect("tear c");
        space.bring_to_front(float_a).expect("focus a");
        assert_eq!(space.focused(), Some(float_a));
        assert_ne!(float_b, float_c);
        assert_ok(&space, "source space valid");

        let snapshot = to_dock_snapshot(&space, keys.key_of());
        assert_eq!(snapshot.surfaces.len(), 4);
        assert!(matches!(snapshot.surfaces[0].placement, Placement::Main));
        assert!(matches!(
            snapshot.surfaces[1].placement,
            Placement::Floating {
                minimized: false,
                ..
            }
        ));
        let json = serde_json::to_string(&snapshot).expect("serialize");
        for forbidden in ["\"rect\"", "\"viewport\"", "\"scroll\""] {
            assert!(!json.contains(forbidden), "snapshot leaked {forbidden}");
        }
        let value: serde_json::Value = serde_json::from_str(&json).expect("parse");
        let migrated = migrate(SCHEMA_VERSION, value).expect("migrate");
        let outcome = from_dock_snapshot(&migrated, keys.resolve());
        assert!(outcome.errors.is_empty(), "{:?}", outcome.errors);
        assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
        let restored = outcome.space.expect("space restored");
        assert_ok(&restored, "restored space valid");
        assert_eq!(restored.main().tab_count(), space.main().tab_count());
        assert_eq!(restored.floating_count(), space.floating_count());
        assert_eq!(key_sets(&restored, &keys), key_sets(&space, &keys));

        // 相对层序、焦点、几何与最小化状态保持；close_policy/visible 回到默认值。
        let restored_ids = restored.floating_ids_by_z_order();
        let original_ids = space.floating_ids_by_z_order();
        assert_eq!(restored_ids.len(), original_ids.len());
        for (restored_id, original_id) in restored_ids.iter().zip(original_ids.iter()) {
            let restored_window = restored.floating(*restored_id).expect("float").window();
            let original_window = space.floating(*original_id).expect("float").window();
            assert_eq!(restored_window.pos, original_window.pos);
            assert_eq!(restored_window.size, original_window.size);
            assert_eq!(restored_window.minimized, original_window.minimized);
            assert!(restored_window.visible);
            assert_eq!(restored_window.close_policy, ClosePolicy::Hide);
        }
        assert_eq!(restored.focused(), restored_ids.first().copied());
        assert_eq!(restored.next_z_order(), restored_ids.len() as u64);
        // 同一套 key 映射下再次导出快照应与首次逐字节一致。
        let second = to_dock_snapshot(&restored, keys.key_of());
        assert_eq!(
            serde_json::to_string(&second).expect("serialize"),
            json,
            "snapshot roundtrip must be idempotent"
        );
    }

    #[test]
    fn snapshot_restores_multi_leaf_floating_and_dock_back_flattens_in_layout_order() {
        let map: HashMap<String, TabId> = ["a", "b", "c"]
            .iter()
            .map(|key| ((*key).to_string(), TabId::mint()))
            .collect();
        let leaf = |tabs: &[&str]| NodeSnapshot::Leaf {
            tabs: tabs.iter().map(|tab| (*tab).to_string()).collect(),
            active: 0,
            policy: docking_core::LeafPolicy::default(),
        };
        let snapshot = Snapshot {
            schema: SCHEMA_VERSION,
            surfaces: vec![
                SurfaceSnapshot {
                    placement: Placement::Main,
                    root: Some(leaf(&["c"])),
                },
                SurfaceSnapshot {
                    placement: Placement::Floating {
                        pos: Vec2Snapshot::new(1.0, 2.0),
                        size: Vec2Snapshot::new(300.0, 200.0),
                        minimized: false,
                    },
                    root: Some(NodeSnapshot::Split {
                        axis: docking_core::AxisSnapshot::Horizontal,
                        fractions: vec![0.5, 0.5],
                        children: vec![leaf(&["a"]), leaf(&["b"])],
                    }),
                },
            ],
            focused: Some(1),
        };
        let outcome = from_dock_snapshot(&snapshot, |key| map.get(key).copied());
        assert!(outcome.errors.is_empty(), "{:?}", outcome.errors);
        let mut space = outcome.space.expect("restored");
        assert_eq!(space.floating_count(), 1);
        let float_id = space.floating_ids_by_z_order()[0];
        assert_eq!(space.focused(), Some(float_id));
        assert_ok(&space, "multi-leaf floating restored");

        let main_leaf = space.main().root().expect("main root");
        space
            .dock_back_to_leaf(float_id, main_leaf)
            .expect("dock back flattened");
        assert_eq!(
            space.main().leaf_tabs(main_leaf),
            Some(&[map["c"], map["a"], map["b"]][..])
        );
        assert_eq!(space.floating_count(), 0);
        assert_eq!(space.focused(), None);
        assert_ok(&space, "after flattened dock back");
    }

    #[test]
    fn corrupt_multi_surface_snapshots_fail_or_degrade_without_panicking() {
        let map: HashMap<String, TabId> = ["a", "b"]
            .iter()
            .map(|key| ((*key).to_string(), TabId::mint()))
            .collect();
        let resolve = |key: &String| map.get(key).copied();
        let leaf = |tabs: &[&str]| NodeSnapshot::Leaf {
            tabs: tabs.iter().map(|tab| (*tab).to_string()).collect(),
            active: 0,
            policy: docking_core::LeafPolicy::default(),
        };
        let floating = |root: Option<NodeSnapshot>| SurfaceSnapshot {
            placement: Placement::Floating {
                pos: Vec2Snapshot::new(10.0, 20.0),
                size: Vec2Snapshot::new(300.0, 200.0),
                minimized: false,
            },
            root,
        };

        // schema 不匹配。
        let mut snapshot = Snapshot {
            schema: 99,
            surfaces: vec![],
            focused: None,
        };
        let outcome = from_dock_snapshot(&snapshot, resolve);
        assert!(outcome.space.is_none());
        assert!(outcome
            .errors
            .iter()
            .any(|error| matches!(error, RestoreError::UnsupportedSchema { found: 99, .. })));

        // 没有主 surface。
        snapshot.schema = SCHEMA_VERSION;
        snapshot.surfaces = vec![floating(Some(leaf(&["a"])))];
        snapshot.focused = Some(0);
        let outcome = from_dock_snapshot(&snapshot, resolve);
        assert!(outcome.space.is_none());
        assert!(outcome
            .errors
            .iter()
            .any(|error| matches!(error, RestoreError::MissingMainSurface)));

        // 两个主 surface。
        snapshot.surfaces = vec![
            SurfaceSnapshot {
                placement: Placement::Main,
                root: Some(leaf(&["a"])),
            },
            SurfaceSnapshot {
                placement: Placement::Main,
                root: Some(leaf(&["b"])),
            },
        ];
        snapshot.focused = Some(0);
        let outcome = from_dock_snapshot(&snapshot, resolve);
        assert!(outcome.space.is_none());
        assert!(outcome
            .errors
            .iter()
            .any(|error| matches!(error, RestoreError::MultipleMainSurfaces { index: 1 })));

        // 跨 surface 重复 tab key。
        snapshot.surfaces = vec![
            SurfaceSnapshot {
                placement: Placement::Main,
                root: Some(leaf(&["a"])),
            },
            floating(Some(leaf(&["a"]))),
        ];
        snapshot.focused = Some(0);
        let outcome = from_dock_snapshot(&snapshot, resolve);
        assert!(outcome.space.is_none());
        assert!(outcome
            .errors
            .iter()
            .any(|error| matches!(error, RestoreError::DuplicateTabKey { .. })));

        // 空浮窗被跳过，但主 surface 仍恢复。
        snapshot.surfaces = vec![
            SurfaceSnapshot {
                placement: Placement::Main,
                root: Some(leaf(&["a"])),
            },
            floating(None),
            floating(Some(leaf(&["gone"]))),
        ];
        snapshot.focused = Some(1);
        let outcome = from_dock_snapshot(&snapshot, resolve);
        assert!(outcome.errors.is_empty(), "{:?}", outcome.errors);
        assert_eq!(
            outcome
                .warnings
                .iter()
                .filter(|warning| matches!(
                    warning,
                    RestoreWarning::DroppedEmptyFloatingSurface { .. }
                ))
                .count(),
            2
        );
        assert!(outcome
            .warnings
            .iter()
            .any(|warning| matches!(warning, RestoreWarning::FocusOutOfRange { focused: 1, .. })));
        let space = outcome.space.expect("space restored");
        assert_eq!(space.floating_count(), 0);
        assert_eq!(space.focused(), None);
        assert_eq!(tabs_of_tree(space.main()), vec![map["a"]]);

        // 非法浮窗几何被清理并告警。
        snapshot.surfaces = vec![
            SurfaceSnapshot {
                placement: Placement::Main,
                root: Some(leaf(&["a"])),
            },
            SurfaceSnapshot {
                placement: Placement::Floating {
                    pos: Vec2Snapshot::new(f32::NAN, 5.0),
                    size: Vec2Snapshot::new(-10.0, 20.0),
                    minimized: false,
                },
                root: Some(leaf(&["b"])),
            },
        ];
        snapshot.focused = Some(1);
        let outcome = from_dock_snapshot(&snapshot, resolve);
        assert!(outcome.errors.is_empty(), "{:?}", outcome.errors);
        assert!(outcome.warnings.iter().any(|warning| matches!(
            warning,
            RestoreWarning::FloatingGeometrySanitized { index: 1 }
        )));
        let space = outcome.space.expect("space restored");
        let float_id = space.floating_ids_by_z_order()[0];
        let window = space.floating(float_id).expect("float").window();
        assert_eq!(window.pos, Vec2::new(0.0, 5.0));
        assert_eq!(window.size, Vec2::new(0.0, 20.0));
        assert_ok(&space, "sanitized space valid");

        // 空快照：降级为空主树并告警。
        let outcome = from_dock_snapshot(
            &Snapshot {
                schema: SCHEMA_VERSION,
                surfaces: vec![],
                focused: None,
            },
            resolve,
        );
        assert!(outcome.errors.is_empty());
        assert!(outcome
            .warnings
            .iter()
            .any(|warning| matches!(warning, RestoreWarning::NoSurfaces)));
        let space = outcome.space.expect("empty space");
        assert_eq!(space.main().root(), None);
        assert_ok(&space, "empty space valid");
    }

    #[test]
    fn cross_surface_resolved_tab_duplicate_is_an_error() {
        let shared = TabId::mint();
        let leaf = |tabs: &[&str]| NodeSnapshot::Leaf {
            tabs: tabs.iter().map(|tab| (*tab).to_string()).collect(),
            active: 0,
            policy: docking_core::LeafPolicy::default(),
        };
        let snapshot = Snapshot {
            schema: SCHEMA_VERSION,
            surfaces: vec![
                SurfaceSnapshot {
                    placement: Placement::Main,
                    root: Some(leaf(&["left"])),
                },
                SurfaceSnapshot {
                    placement: Placement::Floating {
                        pos: Vec2Snapshot::new(0.0, 0.0),
                        size: Vec2Snapshot::new(100.0, 100.0),
                        minimized: false,
                    },
                    root: Some(leaf(&["right"])),
                },
            ],
            focused: Some(0),
        };
        let outcome = from_dock_snapshot(&snapshot, |_| Some(shared));
        assert!(outcome.space.is_none());
        assert!(outcome
            .errors
            .iter()
            .any(|error| matches!(error, RestoreError::DuplicateResolvedTab { .. })));
    }
}
