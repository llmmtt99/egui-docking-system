//! 独立 QA 回归：`docking-core` 的移动 / 整叶摘出 / 多 Surface 事务与快照降级。
//!
//! 只使用公共 API；随机序列使用手写 LCG，固定种子写在注释与常量里。

use std::collections::HashSet;

use docking_core::{
    Axis, ClosePolicy, DockSpace, Node, NodeId, SurfaceError, TabId, Tree, TreeError, Vec2,
    WindowState,
};

/// 随机测试固定种子（写死以保证可复现）。
const LCG_SEED: u64 = 0xD0C4_14C0_2026_0014;
/// 随机操作步数。
const LCG_STEPS: usize = 2500;

/// 手写线性同余发生器，避免引入 rand 依赖。
struct Lcg(u64);

impl Lcg {
    const A: u64 = 6_364_136_223_846_793_005;
    const C: u64 = 1_442_695_040_888_963_407;

    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u32(&mut self) -> u32 {
        self.0 = self.0.wrapping_mul(Self::A).wrapping_add(Self::C);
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

fn leaf_tree(tabs: Vec<TabId>) -> Tree {
    Tree::new_with_leaf(tabs).expect("测试前提：非空且唯一的 tabs")
}

fn two_leaves(left: Vec<TabId>, right: Vec<TabId>) -> (Tree, NodeId, NodeId) {
    let left_tab = *left.first().expect("测试前提：左叶非空");
    let mut tree = leaf_tree(left);
    let root = tree.root().expect("tree root");
    let right_leaf = tree
        .split_leaf(root, Axis::Horizontal, right, false)
        .expect("split right");
    let left_leaf = tree.find_tab(left_tab).expect("left tab location").0;
    (tree, left_leaf, right_leaf)
}

fn tree_signature(tree: &Tree) -> String {
    let mut out = format!(
        "rev={};nodes={};tabs={};root={:?};",
        tree.revision(),
        tree.node_count(),
        tree.tab_count(),
        tree.root()
    );
    let mut leaves: Vec<String> = tree
        .iter_leaves()
        .map(|(id, node)| format!("{id:?}={node:?}"))
        .collect();
    leaves.sort();
    out.push_str(&leaves.join("|"));
    if let Some(root) = tree.root() {
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            if let Some(Node::Split {
                axis,
                children,
                fractions,
            }) = tree.node(id)
            {
                out.push_str(&format!("S{id:?}:{axis:?}:{children:?}:{fractions:?};"));
                stack.extend(children.iter().copied());
            }
        }
    }
    out
}

fn space_signature(space: &DockSpace) -> String {
    let mut out = format!(
        "next_z={};focus={:?};main={};",
        space.next_z_order(),
        space.focused(),
        tree_signature(space.main())
    );
    for id in space.floating_ids_by_z_order() {
        if let Some(surface) = space.floating(id) {
            out.push_str(&format!(
                "F{id:?}={:?};{}",
                surface.window(),
                tree_signature(surface.tree())
            ));
        }
    }
    out
}

fn all_tabs(space: &DockSpace) -> Vec<TabId> {
    let mut tabs = Vec::new();
    for (_, node) in space.main().iter_leaves() {
        if let Node::Leaf {
            tabs: leaf_tabs, ..
        } = node
        {
            tabs.extend(leaf_tabs.iter().copied());
        }
    }
    for id in space.floating_ids_by_z_order() {
        if let Some(surface) = space.floating(id) {
            for (_, node) in surface.tree().iter_leaves() {
                if let Node::Leaf {
                    tabs: leaf_tabs, ..
                } = node
                {
                    tabs.extend(leaf_tabs.iter().copied());
                }
            }
        }
    }
    tabs
}

fn assert_valid(space: &DockSpace, context: &str) {
    if let Err(errors) = space.validate_all() {
        panic!("{context}: validate_all failed: {errors:?}");
    }
}

fn assert_unique_tabs(space: &DockSpace, context: &str) {
    let tabs = all_tabs(space);
    let unique: HashSet<TabId> = tabs.iter().copied().collect();
    assert_eq!(
        unique.len(),
        tabs.len(),
        "{context}: 跨 surface 出现重复 tab"
    );
}

// ---------------------------------------------------------------------------
// move_tab_to_leaf / move_tab_to_split / extract_leaf 边界
// ---------------------------------------------------------------------------

#[test]
fn qa_move_tab_to_leaf_handles_collapse_same_leaf_and_errors_atomically() {
    let (a, b, c) = (TabId::mint(), TabId::mint(), TabId::mint());
    let (mut tree, left, right) = two_leaves(vec![a, b], vec![c]);

    // 同叶内移动：只激活，未改变激活项时 revision 不变。
    let before_rev = tree.revision();
    tree.move_tab_to_leaf(b, left).expect("激活同叶 tab");
    assert_eq!(tree.revision(), before_rev + 1);
    assert_eq!(tree.active_tab(left), Some(b));
    let after_active = tree.revision();
    tree.move_tab_to_leaf(b, left).expect("重复激活是空操作");
    assert_eq!(
        tree.revision(),
        after_active,
        "已经是激活项时不应加 revision"
    );

    // 跨叶迁移：源叶仍有 tab，目标叶末尾追加并激活，revision 恰好 +1。
    let rev_before = tree.revision();
    tree.move_tab_to_leaf(a, right).expect("跨叶迁移 a");
    assert_eq!(tree.revision(), rev_before + 1);
    assert_eq!(tree.leaf_tabs(left), Some(&[b][..]));
    assert_eq!(tree.leaf_tabs(right), Some(&[c, a][..]));
    assert_eq!(tree.active_tab(right), Some(a));
    tree.validate().expect("迁移后不变量成立");

    // 跨叶迁移导致单 tab 源叶塌缩时，目标叶必须存活（同父兄弟上提为根）。
    let singleton = TabId::mint();
    let target = TabId::mint();
    let (mut tree2, single_leaf, target_leaf) = two_leaves(vec![singleton], vec![target]);
    let rev = tree2.revision();
    tree2
        .move_tab_to_leaf(singleton, target_leaf)
        .expect("源叶塌缩后并入目标叶");
    assert_eq!(tree2.revision(), rev + 1);
    assert_eq!(
        tree2.root(),
        Some(target_leaf),
        "塌缩后兄弟叶应上提为根，且不得悬垂"
    );
    assert!(tree2.node(single_leaf).is_none(), "旧源叶 id 必须失效");
    assert_eq!(tree2.leaf_tabs(target_leaf), Some(&[target, singleton][..]));
    assert_eq!(tree2.active_tab(target_leaf), Some(singleton));
    tree2.validate().expect("塌缩后不变量成立");

    // 错误路径：目标不是叶子 / 目标失效 / tab 不存在；状态与 revision 全部不变。
    let keep = TabId::mint();
    let remove = TabId::mint();
    let (mut tree3, _, right3) = two_leaves(vec![keep], vec![remove]);
    let split = tree3.root().expect("root split");
    let snapshot = tree_signature(&tree3);
    let absent = TabId::mint();
    assert_eq!(
        tree3.move_tab_to_leaf(absent, split),
        Err(TreeError::NotALeaf { node: split })
    );
    assert_eq!(tree_signature(&tree3), snapshot);

    let rev = tree3.revision();
    tree3
        .remove_tab(remove)
        .expect("remove right tab to collapse");
    assert_eq!(tree3.revision(), rev + 1);
    let after_collapse = tree_signature(&tree3);
    assert_eq!(
        tree3.move_tab_to_leaf(absent, right3),
        Err(TreeError::NodeNotFound { node: right3 })
    );
    assert_eq!(tree_signature(&tree3), after_collapse);
    let existing_leaf = tree3.root().expect("root leaf");
    assert_eq!(
        tree3.move_tab_to_leaf(absent, existing_leaf),
        Err(TreeError::TabNotFound { tab: absent })
    );
    assert_eq!(tree_signature(&tree3), after_collapse);
}

#[test]
fn qa_move_tab_to_split_self_split_rejection_and_layout_order() {
    // 单 tab 叶子向自身拆分：明确拒绝且状态与 revision 不变。
    let only = TabId::mint();
    let mut tree = leaf_tree(vec![only]);
    let root = tree.root().expect("root leaf");
    let before = tree_signature(&tree);
    let rev_before = tree.revision();
    for (axis, insert_before) in [(Axis::Horizontal, true), (Axis::Vertical, false)] {
        assert_eq!(
            tree.move_tab_to_split(only, root, axis, insert_before),
            Err(TreeError::SingleTabSelfSplit { node: root })
        );
        assert_eq!(tree_signature(&tree), before);
        assert_eq!(tree.revision(), rev_before);
    }

    // 跨叶向单 tab 目标拆分：源叶塌缩后目标仍有效，按 insert_before 排列。
    for insert_before in [true, false] {
        let a = TabId::mint();
        let b = TabId::mint();
        let (mut tree2, single_leaf, target_leaf) = two_leaves(vec![a], vec![b]);
        let rev = tree2.revision();
        let new_leaf = tree2
            .move_tab_to_split(a, target_leaf, Axis::Vertical, insert_before)
            .expect("跨叶拆分");
        assert_eq!(tree2.revision(), rev + 1);
        assert!(tree2.node(single_leaf).is_none(), "源叶已塌缩");
        assert_eq!(tree2.leaf_tabs(new_leaf), Some(&[a][..]));
        match tree2.node(target_leaf) {
            Some(Node::Split {
                axis,
                children,
                fractions,
            }) => {
                assert_eq!(*axis, Axis::Vertical);
                assert_eq!(fractions, &vec![0.5, 0.5]);
                if insert_before {
                    assert_eq!(children[0], new_leaf);
                } else {
                    assert_eq!(children[1], new_leaf);
                }
            }
            other => panic!("目标应变成 Split，实际 {other:?}"),
        }
        tree2.validate().expect("拆分后不变量成立");
    }

    // 同叶多 tab 拆分：按移除后的下标调整 active，原叶内容搬到新分配的叶。
    let (a, b, c) = (TabId::mint(), TabId::mint(), TabId::mint());
    let mut tree = leaf_tree(vec![a, b, c]);
    let root = tree.root().expect("root leaf");
    let rev = tree.revision();
    let new_leaf = tree
        .move_tab_to_split(b, root, Axis::Horizontal, true)
        .expect("同叶多 tab 拆分");
    assert_eq!(tree.revision(), rev + 1);
    assert_eq!(tree.leaf_tabs(new_leaf), Some(&[b][..]));
    assert_eq!(tree.active_tab(new_leaf), Some(b));
    match tree.node(root) {
        Some(Node::Split {
            axis,
            children,
            fractions,
        }) => {
            assert_eq!(*axis, Axis::Horizontal);
            assert_eq!(children[0], new_leaf);
            assert_eq!(fractions, &vec![0.5, 0.5]);
            let old_tabs: Vec<TabId> = tree.leaf_tabs(children[1]).expect("old leaf kept").to_vec();
            assert_eq!(old_tabs, vec![a, c]);
            assert_eq!(tree.active_tab(children[1]), Some(a));
        }
        other => panic!("根应变成 Split，实际 {other:?}"),
    }
    assert_eq!(tree.tab_count(), 3);
    tree.validate().expect("同叶拆分后不变量成立");

    // 错误路径：目标为 Split、目标失效、tab 不存在。
    let split = tree.root().expect("root now split");
    let snapshot = tree_signature(&tree);
    assert_eq!(
        tree.move_tab_to_split(a, split, Axis::Horizontal, true),
        Err(TreeError::NotALeaf { node: split })
    );
    assert_eq!(tree_signature(&tree), snapshot);
    let absent = TabId::mint();
    assert_eq!(
        tree.move_tab_to_split(absent, new_leaf, Axis::Horizontal, true),
        Err(TreeError::TabNotFound { tab: absent })
    );
    assert_eq!(tree_signature(&tree), snapshot);
}

#[test]
fn qa_extract_leaf_root_collapse_and_error_variants() {
    // 根叶（单叶）摘出：整棵树变空，revision +1。
    let (a, b) = (TabId::mint(), TabId::mint());
    let mut tree = leaf_tree(vec![a, b]);
    let root = tree.root().expect("root");
    let rev = tree.revision();
    assert_eq!(tree.extract_leaf(root), Ok(vec![a, b]));
    assert_eq!(tree.revision(), rev + 1);
    assert_eq!(tree.root(), None);
    assert_eq!(tree.node_count(), 0);
    assert_eq!(tree.tab_count(), 0);
    tree.validate().expect("空树合法");
    assert_eq!(
        tree.extract_leaf(root),
        Err(TreeError::NodeNotFound { node: root })
    );

    // 深层非根叶：父 Split 只剩一个孩子时兄弟上提到祖父，释放父与叶两个节点。
    let (x, y, z) = (TabId::mint(), TabId::mint(), TabId::mint());
    let mut tree = leaf_tree(vec![x]);
    let root_split = tree.root().expect("root");
    let y_leaf = tree
        .split_leaf(root_split, Axis::Horizontal, vec![y], false)
        .expect("split right");
    let z_leaf = tree
        .split_leaf(y_leaf, Axis::Vertical, vec![z], false)
        .expect("split y leaf");
    assert_eq!(tree.node_count(), 5);
    let x_leaf = tree.find_tab(x).expect("x leaf").0;
    let y_old_leaf = tree.find_tab(y).expect("y leaf").0;
    let rev = tree.revision();
    assert_eq!(tree.extract_leaf(y_old_leaf), Ok(vec![y]));
    assert_eq!(tree.revision(), rev + 1);
    assert_eq!(tree.node_count(), 3, "y 叶与其父 split 应被释放");
    assert!(tree.node(y_old_leaf).is_none());
    assert!(tree.node(y_leaf).is_none());
    assert_eq!(tree.root(), Some(root_split));
    assert_eq!(
        tree.node(root_split),
        Some(&Node::Split {
            axis: Axis::Horizontal,
            children: vec![x_leaf, z_leaf],
            fractions: vec![0.5, 0.5],
        })
    );
    assert_eq!(tree.tab_count(), 2);
    tree.validate().expect("深层塌缩后不变量成立");

    // 错误路径：Split 不是叶子 / 已失效叶 id；不改变树与 revision。
    let snapshot = tree_signature(&tree);
    assert_eq!(
        tree.extract_leaf(root_split),
        Err(TreeError::NotALeaf { node: root_split })
    );
    assert_eq!(
        tree.extract_leaf(y_old_leaf),
        Err(TreeError::NodeNotFound { node: y_old_leaf })
    );
    assert_eq!(tree_signature(&tree), snapshot);
}

// ---------------------------------------------------------------------------
// tear_out / dock_back / close 事务原子性
// ---------------------------------------------------------------------------

#[test]
fn qa_tear_out_failures_leave_space_unchanged() {
    let (a, b, c) = (TabId::mint(), TabId::mint(), TabId::mint());
    let (tree, left, right) = two_leaves(vec![a, b], vec![c]);
    let mut space = DockSpace::new(tree);
    let snapshot = space_signature(&space);

    assert!(matches!(
        space.tear_out_tab(
            a,
            WindowState::new(Vec2::new(f32::NAN, 0.0), Vec2::new(10.0, 10.0))
        ),
        Err(SurfaceError::InvalidGeometry { .. })
    ));
    assert_eq!(space_signature(&space), snapshot);

    assert!(matches!(
        space.tear_out_tab(a, WindowState::new(Vec2::ZERO, Vec2::new(-1.0, 10.0))),
        Err(SurfaceError::InvalidGeometry { .. })
    ));
    assert_eq!(space_signature(&space), snapshot);

    let missing = TabId::mint();
    assert_eq!(
        space.tear_out_tab(missing, WindowState::default()),
        Err(SurfaceError::Tree(TreeError::TabNotFound { tab: missing }))
    );
    assert_eq!(space_signature(&space), snapshot);

    let split = space.main().root().expect("split root");
    assert_eq!(
        space.tear_out_leaf(split, WindowState::default()),
        Err(SurfaceError::Tree(TreeError::NotALeaf { node: split }))
    );
    assert_eq!(space_signature(&space), snapshot);

    // 摘出叶子后，旧叶 id 不能再次摘出（NodeNotFound），且空间不变。
    let floating = space
        .tear_out_leaf(left, WindowState::default())
        .expect("tear out left leaf");
    assert_eq!(space.main().find_tab(a), None);
    assert_eq!(space.floating_count(), 1);
    assert_valid(&space, "tear_out_leaf");
    let after = space_signature(&space);
    assert_eq!(
        space.tear_out_leaf(left, WindowState::default()),
        Err(SurfaceError::Tree(TreeError::NodeNotFound { node: left }))
    );
    assert_eq!(space_signature(&space), after);
    let absent = TabId::mint();
    assert_eq!(
        space.tear_out_tab(absent, WindowState::default()),
        Err(SurfaceError::Tree(TreeError::TabNotFound { tab: absent }))
    );
    assert_eq!(space_signature(&space), after);
    assert!(space
        .floating(floating)
        .expect("float [a,b]")
        .tree()
        .find_tab(a)
        .is_some());
    assert!(space
        .floating(floating)
        .expect("float [a,b]")
        .tree()
        .find_tab(b)
        .is_some());
    assert_eq!(space.main().find_tab(c), Some((right, 0)));
    assert!(space.floating(floating).is_some());
}

#[test]
fn qa_dock_back_failure_keeps_source_floating_alive_and_main_untouched() {
    let a = TabId::mint();
    let mut space = DockSpace::new(leaf_tree(vec![a]));
    let old_main_leaf = space.main().root().expect("root leaf");
    let floating = space
        .tear_out_tab(a, WindowState::default())
        .expect("tear out only tab");
    assert_eq!(space.main().root(), None, "主树变空是合法状态");
    assert_eq!(space.focused(), Some(floating));
    assert_valid(&space, "empty main with floating");

    let snapshot = space_signature(&space);
    // 目标叶已随主树变空而失效：必须先报 NodeNotFound，且不得销毁源浮窗。
    assert_eq!(
        space.dock_back_to_leaf(floating, old_main_leaf),
        Err(SurfaceError::Tree(TreeError::NodeNotFound {
            node: old_main_leaf
        }))
    );
    assert_eq!(space_signature(&space), snapshot);
    assert!(space.floating(floating).is_some());
    assert_eq!(
        space.dock_back_to_split(floating, old_main_leaf, Axis::Horizontal, false),
        Err(SurfaceError::Tree(TreeError::NodeNotFound {
            node: old_main_leaf
        }))
    );
    assert_eq!(space_signature(&space), snapshot);

    // 销毁浮窗后旧 SurfaceId 失效：回停失败且空间不变。
    space
        .set_close_policy(floating, ClosePolicy::Delete)
        .expect("set delete policy");
    space.close_floating(floating).expect("delete floating");
    let after_delete = space_signature(&space);
    assert_eq!(
        space.dock_back_to_leaf(floating, old_main_leaf),
        Err(SurfaceError::SurfaceNotFound { surface: floating })
    );
    assert_eq!(
        space.dock_back_to_split(floating, old_main_leaf, Axis::Horizontal, false),
        Err(SurfaceError::SurfaceNotFound { surface: floating })
    );
    assert_eq!(space_signature(&space), after_delete);
    assert_valid(&space, "after failed dock back attempts");
}

#[test]
fn qa_dock_back_to_leaf_and_split_merge_content_in_order() {
    // dock_back_to_leaf：多 tab 浮窗按布局顺序并入目标叶，激活最后追加的 tab。
    let (a, b, c) = (TabId::mint(), TabId::mint(), TabId::mint());
    let (tree, left, right) = two_leaves(vec![a, b], vec![c]);
    let mut space = DockSpace::new(tree);
    let floating = space
        .tear_out_leaf(left, WindowState::default())
        .expect("tear out [a,b] leaf");
    assert_eq!(space.main().find_tab(c), Some((right, 0)));
    let rev_before = space.main().revision();
    space
        .dock_back_to_leaf(floating, right)
        .expect("dock back to leaf");
    assert_eq!(
        space.main().revision(),
        rev_before + 2,
        "逐 tab append，两个 tab 使 revision 加二"
    );
    assert_eq!(space.main().leaf_tabs(right), Some(&[c, a, b][..]));
    assert_eq!(space.main().active_tab(right), Some(b));
    assert!(space.floating(floating).is_none(), "空源浮窗外壳已销毁");
    assert_eq!(space.floating_count(), 0);
    assert_eq!(space.focused(), None, "回停焦点回到主 surface");
    assert_valid(&space, "dock_back_to_leaf multi-tab");
    assert_unique_tabs(&space, "dock_back_to_leaf multi-tab");

    // dock_back_to_split：返回新叶 id，insert_before 决定前后顺序，轴来自参数。
    for (axis, insert_before) in [(Axis::Vertical, true), (Axis::Horizontal, false)] {
        let (d, e) = (TabId::mint(), TabId::mint());
        let (tree, _, right_leaf) = two_leaves(vec![d], vec![e]);
        let mut space2 = DockSpace::new(tree);
        let float = space2
            .tear_out_tab(d, WindowState::default())
            .expect("tear out d");
        // 源叶塌缩后 right_leaf 成为根叶；先断言目标叶仍是当前根叶。
        assert_eq!(space2.main().root(), Some(right_leaf));
        let rev = space2.main().revision();
        let new_leaf = space2
            .dock_back_to_split(float, right_leaf, axis, insert_before)
            .expect("dock back to split");
        assert_eq!(space2.main().revision(), rev + 1);
        assert!(space2.floating(float).is_none());
        assert_eq!(space2.focused(), None);
        assert_eq!(space2.main().leaf_tabs(new_leaf), Some(&[d][..]));
        match space2.main().node(right_leaf) {
            Some(Node::Split {
                axis: got_axis,
                children,
                fractions,
            }) => {
                assert_eq!(*got_axis, axis);
                assert_eq!(fractions, &vec![0.5, 0.5]);
                if insert_before {
                    assert_eq!(children[0], new_leaf);
                } else {
                    assert_eq!(children[1], new_leaf);
                }
            }
            other => panic!("目标叶应变成 Split，实际 {other:?}"),
        }
        assert_valid(&space2, "dock_back_to_split");
        assert_unique_tabs(&space2, "dock_back_to_split");
    }
}

#[test]
fn qa_close_floating_policies_and_stale_ids() {
    // Hide：保留外壳与内容，焦点转移给最靠前的其它可见浮窗。
    let (a, b, c) = (TabId::mint(), TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(leaf_tree(vec![a, b, c]));
    let first = space
        .tear_out_tab(a, WindowState::default())
        .expect("tear out a");
    let second = space
        .tear_out_tab(
            b,
            WindowState::new(Vec2::new(10.0, 20.0), Vec2::new(300.0, 200.0)),
        )
        .expect("tear out b");
    assert!(space.is_in_front_of(second, first));
    assert!(!space.is_in_front_of(second, second));
    assert_eq!(space.focused(), Some(second));

    space.close_floating(second).expect("hide second");
    assert_eq!(
        space.focused(),
        Some(first),
        "Hide 焦点应转移到最靠前的其它可见浮窗"
    );
    assert!(
        !space
            .floating(second)
            .expect("Hide 保留外壳")
            .window()
            .visible
    );
    assert_eq!(space.floating_count(), 2);
    assert_valid(&space, "hide keeps shell");

    // reopen：置顶、重新可见并聚焦，z_order 单调递增。
    let z_before = space.next_z_order();
    space.reopen_floating(second).expect("reopen second");
    assert_eq!(space.next_z_order(), z_before + 1);
    let window = space.floating(second).expect("reopened").window();
    assert!(window.visible);
    assert_eq!(window.z_order, z_before + 1);
    assert_eq!(space.focused(), Some(second));
    assert_valid(&space, "after reopen");

    // Detach 到非空主树：追加到最左侧叶，外壳销毁，焦点回主面。
    space
        .set_close_policy(second, ClosePolicy::Detach)
        .expect("set detach");
    let main_leaf = space.main().root().expect("main root");
    let rev = space.main().revision();
    space.close_floating(second).expect("detach second");
    assert!(space.floating(second).is_none());
    assert_eq!(space.focused(), None);
    assert_eq!(space.main().revision(), rev + 1);
    assert_eq!(space.main().leaf_tabs(main_leaf), Some(&[c, b][..]));
    assert_valid(&space, "detach into non-empty main");

    // Delete：内容一并丢弃，外壳销毁；旧 id 拒绝一切操作。
    space
        .set_close_policy(first, ClosePolicy::Delete)
        .expect("set delete");
    space.close_floating(first).expect("delete first");
    assert!(space.floating(first).is_none());
    assert_eq!(space.main().find_tab(a), None);
    assert_unique_tabs(&space, "after delete");
    assert_valid(&space, "delete policy");

    let snapshot = space_signature(&space);
    assert_eq!(
        space.close_floating(first),
        Err(SurfaceError::SurfaceNotFound { surface: first })
    );
    assert_eq!(
        space.reopen_floating(first),
        Err(SurfaceError::SurfaceNotFound { surface: first })
    );
    assert_eq!(
        space.bring_to_front(first),
        Err(SurfaceError::SurfaceNotFound { surface: first })
    );
    assert_eq!(
        space.set_window_geometry(first, Vec2::ZERO, Vec2::new(10.0, 10.0)),
        Err(SurfaceError::SurfaceNotFound { surface: first })
    );
    assert_eq!(
        space.set_close_policy(first, ClosePolicy::Hide),
        Err(SurfaceError::SurfaceNotFound { surface: first })
    );
    assert_eq!(
        space.set_minimized(first, true),
        Err(SurfaceError::SurfaceNotFound { surface: first })
    );
    assert_eq!(space_signature(&space), snapshot);

    // 非法几何失败原子性：NaN 位置 / 负尺寸。
    let d = TabId::mint();
    let mut space2 = DockSpace::new(leaf_tree(vec![d]));
    let float = space2
        .tear_out_tab(d, WindowState::default())
        .expect("tear out d");
    let before = space_signature(&space2);
    assert!(matches!(
        space2.set_window_geometry(float, Vec2::new(f32::INFINITY, 1.0), Vec2::new(10.0, 10.0)),
        Err(SurfaceError::InvalidGeometry { .. })
    ));
    assert!(matches!(
        space2.set_window_geometry(float, Vec2::ZERO, Vec2::new(10.0, -0.5)),
        Err(SurfaceError::InvalidGeometry { .. })
    ));
    assert_eq!(space_signature(&space2), before);
    space2
        .set_window_geometry(float, Vec2::new(-50.0, 20.0), Vec2::new(200.0, 120.0))
        .expect("负位置合法");
    space2.set_minimized(float, true).expect("set minimized");
    assert!(space2.floating(float).expect("float").window().minimized);
    assert_valid(&space2, "geometry and minimize updates");
}

#[test]
fn qa_close_floating_detach_into_empty_main_builds_main_tree() {
    let (a, b) = (TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(leaf_tree(vec![a, b]));
    let floating = space
        .tear_out_leaf(
            space.main().root().expect("root leaf"),
            WindowState::default(),
        )
        .expect("tear out whole main leaf");
    assert_eq!(space.main().root(), None);
    space
        .set_close_policy(floating, ClosePolicy::Detach)
        .expect("detach policy");
    space
        .close_floating(floating)
        .expect("detach into empty main");
    assert!(space.floating(floating).is_none());
    assert_eq!(space.focused(), None);
    assert_eq!(space.main().tab_count(), 2);
    let root = space.main().root().expect("main rebuilt");
    assert_eq!(space.main().leaf_tabs(root), Some(&[a, b][..]));
    assert_eq!(space.main().active_tab(root), Some(a));
    assert_valid(&space, "detach into empty main");
}

// ---------------------------------------------------------------------------
// 固定种子 LCG 随机回归：跨 Surface 唯一性 + 每步 validate_all
// ---------------------------------------------------------------------------

#[test]
fn qa_lcg_random_surface_operations_keep_uniqueness_and_invariants() {
    let tabs: Vec<TabId> = (0..18).map(|_| TabId::mint()).collect();
    let mut space = DockSpace::new(leaf_tree(tabs[..9].to_vec()));
    let mut main_root = space.main().root().expect("root leaf");
    for chunk in tabs[9..].chunks(3) {
        main_root = space
            .main_mut()
            .split_leaf(main_root, Axis::Horizontal, chunk.to_vec(), false)
            .expect("initial split");
    }
    let mut expected: HashSet<TabId> = tabs.iter().copied().collect();
    let mut rng = Lcg::new(LCG_SEED);
    assert_valid(&space, "initial random space");
    assert_unique_tabs(&space, "initial random space");

    for step in 0..LCG_STEPS {
        let op = rng.below(9);
        let before_tabs: HashSet<TabId> = all_tabs(&space).into_iter().collect();
        let before_sig = space_signature(&space);
        let mut expect_unchanged = false;
        match op {
            0 => {
                // tear_out_tab：随机挑一个存在的 tab。
                let all = all_tabs(&space);
                if let Some(tab) = all.get(rng.below(all.len())).copied() {
                    let _ = space.tear_out_tab(
                        tab,
                        WindowState::new(
                            Vec2::new(rng.below(200) as f32, rng.below(160) as f32),
                            Vec2::new(260.0, 180.0),
                        ),
                    );
                }
            }
            1 => {
                // tear_out_leaf：随机主树叶子。
                let leaves: Vec<NodeId> = space.main().iter_leaves().map(|(id, _)| id).collect();
                if !leaves.is_empty() {
                    let leaf = leaves[rng.below(leaves.len())];
                    let _ = space.tear_out_leaf(leaf, WindowState::default());
                }
            }
            2 | 3 => {
                // dock_back_to_leaf / dock_back_to_split：随机浮窗 + 随机主叶。
                let floatings = space.floating_ids_by_z_order();
                let leaves: Vec<NodeId> = space.main().iter_leaves().map(|(id, _)| id).collect();
                if !floatings.is_empty() && !leaves.is_empty() {
                    let surface = floatings[rng.below(floatings.len())];
                    let leaf = leaves[rng.below(leaves.len())];
                    if op == 2 {
                        let _ = space.dock_back_to_leaf(surface, leaf);
                    } else {
                        let axis = if rng.below(2) == 0 {
                            Axis::Horizontal
                        } else {
                            Axis::Vertical
                        };
                        let _ = space.dock_back_to_split(surface, leaf, axis, rng.below(2) == 0);
                    }
                }
            }
            4 => {
                // close_floating：可能按 Delete 丢弃内容，事先计算期望 tab 集合。
                let floatings = space.floating_ids_by_z_order();
                if !floatings.is_empty() {
                    let surface = floatings[rng.below(floatings.len())];
                    let policy = match rng.below(3) {
                        0 => ClosePolicy::Hide,
                        1 => ClosePolicy::Detach,
                        _ => ClosePolicy::Delete,
                    };
                    let _ = space.set_close_policy(surface, policy);
                    let dropped: Vec<TabId> = space
                        .floating(surface)
                        .map(|floating| {
                            let mut out = Vec::new();
                            for (_, node) in floating.tree().iter_leaves() {
                                if let Node::Leaf { tabs, .. } = node {
                                    out.extend(tabs.iter().copied());
                                }
                            }
                            out
                        })
                        .unwrap_or_default();
                    if space.close_floating(surface).is_ok() && policy == ClosePolicy::Delete {
                        for tab in dropped {
                            expected.remove(&tab);
                        }
                    }
                }
            }
            5 => {
                // reopen 随机隐藏窗，或 bring_to_front 随机浮窗。
                let floatings = space.floating_ids_by_z_order();
                if !floatings.is_empty() {
                    let surface = floatings[rng.below(floatings.len())];
                    if rng.below(2) == 0 {
                        let _ = space.reopen_floating(surface);
                    } else {
                        let _ = space.bring_to_front(surface);
                    }
                }
            }
            6 => {
                // set_window_geometry：偶尔喂非法值验证失败原子性。
                let floatings = space.floating_ids_by_z_order();
                if !floatings.is_empty() {
                    let surface = floatings[rng.below(floatings.len())];
                    let invalid = rng.below(6) == 0;
                    let pos = if invalid {
                        Vec2::new(f32::NAN, 10.0)
                    } else {
                        Vec2::new(rng.below(900) as f32 - 50.0, rng.below(700) as f32 - 40.0)
                    };
                    let size = if invalid {
                        Vec2::new(100.0, -1.0)
                    } else {
                        Vec2::new(120.0 + rng.below(300) as f32, 100.0 + rng.below(220) as f32)
                    };
                    let result = space.set_window_geometry(surface, pos, size);
                    if invalid {
                        assert!(result.is_err(), "非法几何必须被拒绝");
                        expect_unchanged = true;
                    }
                }
            }
            7 => {
                // 随机切焦点 / 策略 / 最小化。
                let floatings = space.floating_ids_by_z_order();
                if !floatings.is_empty() {
                    let surface = floatings[rng.below(floatings.len())];
                    match rng.below(3) {
                        0 => {
                            space.focus_main();
                        }
                        1 => {
                            let policy = match rng.below(3) {
                                0 => ClosePolicy::Hide,
                                1 => ClosePolicy::Detach,
                                _ => ClosePolicy::Delete,
                            };
                            let _ = space.set_close_policy(surface, policy);
                        }
                        _ => {
                            let _ = space.set_minimized(surface, rng.below(2) == 0);
                        }
                    }
                }
            }
            _ => {
                // 隐藏策略切换 + 重新显示不能丢失任何 tab。
                let floatings = space.floating_ids_by_z_order();
                if !floatings.is_empty() {
                    let surface = floatings[rng.below(floatings.len())];
                    let policy = if rng.below(2) == 0 {
                        ClosePolicy::Hide
                    } else {
                        ClosePolicy::Detach
                    };
                    space
                        .set_close_policy(surface, policy)
                        .expect("已存在的浮窗可以改策略");
                    space
                        .reopen_floating(surface)
                        .expect("已存在的浮窗可以重新显示");
                    assert_eq!(
                        all_tabs(&space).into_iter().collect::<HashSet<_>>(),
                        before_tabs,
                        "step {step}: 状态操作不应改变 tab 集合"
                    );
                }
            }
        }

        assert_valid(&space, &format!("step {step} op {op}"));
        assert_unique_tabs(&space, &format!("step {step} op {op}"));
        let actual: HashSet<TabId> = all_tabs(&space).into_iter().collect();
        assert_eq!(
            actual, expected,
            "step {step} op {op}: 外部期望 tab 集合与实际不一致"
        );
        if expect_unchanged {
            assert_eq!(
                space_signature(&space),
                before_sig,
                "step {step}: 失败操作必须保持空间不变"
            );
        }
    }
}

// ---------------------------------------------------------------------------
// 多 Surface 快照往返与损坏降级（需要 serde feature）
// ---------------------------------------------------------------------------

#[cfg(feature = "serde")]
mod snapshot_tests {
    use std::collections::HashMap;

    use docking_core::{
        from_dock_snapshot, to_dock_snapshot, DockSpace, NodeSnapshot, Placement, RestoreError,
        RestoreWarning, Snapshot, SurfaceSnapshot, TabId, Vec2, Vec2Snapshot, WindowState,
        SCHEMA_VERSION,
    };

    use super::{assert_unique_tabs, assert_valid};

    fn key_map(pairs: &[(&str, TabId)]) -> HashMap<String, TabId> {
        pairs
            .iter()
            .map(|(key, tab)| ((*key).to_owned(), *tab))
            .collect()
    }

    fn resolve_from(map: &HashMap<String, TabId>) -> impl Fn(&String) -> Option<TabId> + '_ {
        move |key| map.get(key).copied()
    }

    fn snap_leaf(keys: &[&str], active: usize) -> NodeSnapshot {
        NodeSnapshot::Leaf {
            tabs: keys.iter().map(|key| (*key).to_owned()).collect(),
            active,
            policy: docking_core::LeafPolicy::default(),
        }
    }

    fn snap_floating(root: Option<NodeSnapshot>) -> SurfaceSnapshot {
        SurfaceSnapshot {
            placement: Placement::Floating {
                pos: Vec2Snapshot::new(40.0, 50.0),
                size: Vec2Snapshot::new(300.0, 220.0),
                minimized: false,
            },
            root,
        }
    }

    #[test]
    fn qa_snapshot_roundtrip_preserves_multi_surface_structure_and_relative_z() {
        let (a, b, c, d, e) = (
            TabId::mint(),
            TabId::mint(),
            TabId::mint(),
            TabId::mint(),
            TabId::mint(),
        );
        // 主树两叶：[a,b,e] 与 [c,d]；e 留在主树用于验证。
        let (tree, _left, right) = super::two_leaves(vec![a, b, e], vec![c, d]);
        // 先摘出单个 a，再摘出整叶 [c,d]（多 tab 浮窗）。
        let mut space = DockSpace::new(tree);
        let single = space
            .tear_out_tab(
                a,
                WindowState::new(Vec2::new(120.0, 80.0), Vec2::new(400.0, 300.0)),
            )
            .expect("tear out a");
        let multi = space
            .tear_out_leaf(
                right,
                WindowState::new(Vec2::new(40.0, 50.0), Vec2::new(300.0, 220.0)),
            )
            .expect("tear out [c,d]");
        space.set_minimized(single, true).expect("minimize single");
        space
            .set_close_policy(multi, docking_core::ClosePolicy::Delete)
            .expect("policy not persisted in v1");
        // 让 single 置顶并聚焦；multi 是较低层。
        space.bring_to_front(single).expect("bring single front");
        assert_eq!(space.focused(), Some(single));
        assert_valid(&space, "pre-snapshot space");
        assert_unique_tabs(&space, "pre-snapshot space");
        assert!(space.main().find_tab(b).is_some());
        assert!(space.main().find_tab(e).is_some());

        let map = key_map(&[("a", a), ("b", b), ("c", c), ("d", d), ("e", e)]);
        let snapshot = to_dock_snapshot(&space, |tab| {
            map.iter()
                .find_map(|(key, candidate)| (*candidate == tab).then(|| key.clone()))
                .expect("tab key")
        });
        assert_eq!(snapshot.surfaces.len(), 3);
        assert!(matches!(snapshot.surfaces[0].placement, Placement::Main));
        assert_eq!(snapshot.focused, Some(2), "single 在 surfaces[2]");

        let json = serde_json::to_string_pretty(&snapshot).expect("serialize snapshot");
        let parsed: Snapshot = serde_json::from_str(&json).expect("parse snapshot");
        let outcome = from_dock_snapshot(&parsed, resolve_from(&map));
        assert!(outcome.errors.is_empty(), "errors: {:?}", outcome.errors);
        assert!(
            outcome.warnings.is_empty(),
            "unexpected warnings: {:?}",
            outcome.warnings
        );
        let restored = outcome.space.expect("restored space");
        assert_valid(&restored, "restored space");
        assert_unique_tabs(&restored, "restored space");
        assert_eq!(restored.main().tab_count(), 2);
        assert!(restored.main().find_tab(b).is_some());
        assert!(restored.main().find_tab(e).is_some());
        assert_eq!(restored.floating_count(), 2);

        // 相对层序与焦点：single 仍在最前。
        let ids = restored.floating_ids_by_z_order();
        let front = ids[0];
        let back = ids[1];
        assert_eq!(restored.focused(), Some(front));
        let front_surface = restored.floating(front).expect("front");
        assert_eq!(front_surface.window().pos, Vec2::new(120.0, 80.0));
        assert_eq!(front_surface.window().size, Vec2::new(400.0, 300.0));
        assert!(front_surface.window().minimized);
        assert!(front_surface.window().visible);
        assert_eq!(
            front_surface.window().close_policy,
            docking_core::ClosePolicy::Hide,
            "v1 不持久化 close_policy，恢复回默认 Hide"
        );
        assert!(front_surface.tree().find_tab(a).is_some());
        let back_surface = restored.floating(back).expect("back");
        assert_eq!(back_surface.window().pos, Vec2::new(40.0, 50.0));
        assert_eq!(back_surface.window().size, Vec2::new(300.0, 220.0));
        assert!(back_surface.tree().find_tab(c).is_some());
        assert!(back_surface.tree().find_tab(d).is_some());
        assert!(restored.is_in_front_of(front, back));
    }

    #[test]
    fn qa_snapshot_corruption_degrades_without_partial_space() {
        let (a, b) = (TabId::mint(), TabId::mint());
        let map = key_map(&[("a", a), ("b", b)]);
        let main = SurfaceSnapshot {
            placement: Placement::Main,
            root: Some(snap_leaf(&["a"], 0)),
        };

        // 1) schema 不支持。
        let mut snap = Snapshot {
            schema: SCHEMA_VERSION + 1,
            surfaces: vec![main.clone()],
            focused: Some(0),
        };
        let outcome = from_dock_snapshot(&snap, resolve_from(&map));
        assert!(outcome.space.is_none());
        assert!(outcome
            .errors
            .iter()
            .any(|error| matches!(error, RestoreError::UnsupportedSchema { .. })));

        // 2) 缺少主 surface。
        snap.schema = SCHEMA_VERSION;
        snap.surfaces = vec![snap_floating(Some(snap_leaf(&["a"], 0)))];
        let outcome = from_dock_snapshot(&snap, resolve_from(&map));
        assert!(outcome.space.is_none());
        assert!(outcome
            .errors
            .iter()
            .any(|error| matches!(error, RestoreError::MissingMainSurface)));

        // 3) 多个主 surface。
        snap.surfaces = vec![main.clone(), main.clone()];
        snap.focused = Some(0);
        let outcome = from_dock_snapshot(&snap, resolve_from(&map));
        assert!(outcome.space.is_none());
        assert!(outcome
            .errors
            .iter()
            .any(|error| matches!(error, RestoreError::MultipleMainSurfaces { index: 1 })));

        // 4) 跨 surface 重复 tab key。
        snap.surfaces = vec![main.clone(), snap_floating(Some(snap_leaf(&["a"], 0)))];
        let outcome = from_dock_snapshot(&snap, resolve_from(&map));
        assert!(outcome.space.is_none());
        assert!(outcome
            .errors
            .iter()
            .any(|error| matches!(error, RestoreError::DuplicateTabKey { .. })));

        // 5) 不同 key 解析到同一 TabId。
        let shared = TabId::mint();
        snap.surfaces = vec![
            SurfaceSnapshot {
                placement: Placement::Main,
                root: Some(snap_leaf(&["a"], 0)),
            },
            snap_floating(Some(snap_leaf(&["b"], 0))),
        ];
        let outcome = from_dock_snapshot(&snap, |_| Some(shared));
        assert!(outcome.space.is_none());
        assert!(outcome
            .errors
            .iter()
            .any(|error| matches!(error, RestoreError::DuplicateResolvedTab { .. })));

        // 6) 损坏的 split 结构（fractions 长度不匹配 / 非有限比例）整体失败。
        snap.surfaces = vec![SurfaceSnapshot {
            placement: Placement::Main,
            root: Some(NodeSnapshot::Split {
                axis: docking_core::AxisSnapshot::Horizontal,
                fractions: vec![0.5],
                children: vec![snap_leaf(&["a"], 0), snap_leaf(&["b"], 0)],
            }),
        }];
        let outcome = from_dock_snapshot(&snap, resolve_from(&map));
        assert!(outcome.space.is_none());
        assert!(outcome
            .errors
            .iter()
            .any(|error| matches!(error, RestoreError::FractionArityMismatch { .. })));

        snap.surfaces = vec![SurfaceSnapshot {
            placement: Placement::Main,
            root: Some(NodeSnapshot::Split {
                axis: docking_core::AxisSnapshot::Horizontal,
                fractions: vec![f32::NAN, 0.5],
                children: vec![snap_leaf(&["a"], 0), snap_leaf(&["b"], 0)],
            }),
        }];
        let outcome = from_dock_snapshot(&snap, resolve_from(&map));
        assert!(outcome.space.is_none());
        assert!(outcome
            .errors
            .iter()
            .any(|error| matches!(error, RestoreError::InvalidFraction { .. })));

        // 7) 可修复损坏：空浮窗 / 未知 key 被丢弃，非法几何被清理，主面仍恢复。
        snap.surfaces = vec![
            main.clone(),
            SurfaceSnapshot {
                placement: Placement::Floating {
                    pos: Vec2Snapshot::new(f32::INFINITY, 5.0),
                    size: Vec2Snapshot::new(-10.0, 20.0),
                    minimized: false,
                },
                root: Some(snap_leaf(&["b"], 0)),
            },
            snap_floating(None),
            snap_floating(Some(snap_leaf(&["missing"], 0))),
        ];
        snap.focused = Some(2);
        let outcome = from_dock_snapshot(&snap, resolve_from(&map));
        assert!(outcome.errors.is_empty(), "errors: {:?}", outcome.errors);
        assert!(outcome.warnings.iter().any(|warning| matches!(
            warning,
            RestoreWarning::FloatingGeometrySanitized { index: 1 }
        )));
        assert!(outcome.warnings.iter().any(|warning| matches!(
            warning,
            RestoreWarning::DroppedEmptyFloatingSurface { index: 2 }
        )));
        assert!(outcome
            .warnings
            .iter()
            .any(|warning| matches!(warning, RestoreWarning::UnknownTabKey { .. })));
        assert!(outcome
            .warnings
            .iter()
            .any(|warning| matches!(warning, RestoreWarning::FocusOutOfRange { .. })));
        let space = outcome.space.expect("main still restored");
        assert_valid(&space, "degraded restore");
        assert_eq!(space.floating_count(), 1);
        assert_eq!(space.focused(), None, "焦点落到主 surface");
        let floating_id = space.floating_ids_by_z_order()[0];
        let window = space.floating(floating_id).expect("float").window();
        assert!(window.pos.is_finite() && window.pos.x >= 0.0);
        assert!(window.size.is_finite() && window.size.x >= 0.0 && window.size.y >= 0.0);

        // 8) 空 surfaces 降级为空空间并记 NoSurfaces。
        let outcome = from_dock_snapshot(
            &Snapshot {
                schema: SCHEMA_VERSION,
                surfaces: Vec::new(),
                focused: None,
            },
            resolve_from(&map),
        );
        assert!(outcome.errors.is_empty());
        assert!(outcome
            .warnings
            .iter()
            .any(|warning| matches!(warning, RestoreWarning::NoSurfaces)));
        let space = outcome.space.expect("empty space");
        assert_eq!(space.main().root(), None);
        assert_valid(&space, "empty snapshot space");
    }

    #[test]
    fn qa_snapshot_multi_leaf_floating_docks_back_flattened_in_layout_order() {
        let (m, x, y) = (TabId::mint(), TabId::mint(), TabId::mint());
        let map = key_map(&[("m", m), ("x", x), ("y", y)]);
        let snapshot = Snapshot {
            schema: SCHEMA_VERSION,
            surfaces: vec![
                SurfaceSnapshot {
                    placement: Placement::Main,
                    root: Some(snap_leaf(&["m"], 0)),
                },
                SurfaceSnapshot {
                    placement: Placement::Floating {
                        pos: Vec2Snapshot::new(30.0, 40.0),
                        size: Vec2Snapshot::new(320.0, 240.0),
                        minimized: false,
                    },
                    root: Some(NodeSnapshot::Split {
                        axis: docking_core::AxisSnapshot::Horizontal,
                        fractions: vec![0.5, 0.5],
                        children: vec![snap_leaf(&["x"], 0), snap_leaf(&["y"], 0)],
                    }),
                },
            ],
            focused: Some(1),
        };
        let outcome = from_dock_snapshot(&snapshot, resolve_from(&map));
        assert!(outcome.errors.is_empty(), "errors: {:?}", outcome.errors);
        assert!(
            outcome.warnings.is_empty(),
            "unexpected warnings: {:?}",
            outcome.warnings
        );
        let mut space = outcome.space.expect("space");
        let floating = space.floating_ids_by_z_order()[0];
        let main_leaf = space.main().root().expect("main leaf");
        assert_eq!(space.main().leaf_tabs(main_leaf), Some(&[m][..]));
        assert_eq!(space.focused(), Some(floating));
        space
            .dock_back_to_leaf(floating, main_leaf)
            .expect("dock back multi-leaf floating");
        assert!(space.floating(floating).is_none());
        assert_eq!(space.focused(), None);
        assert_eq!(
            space.main().leaf_tabs(main_leaf),
            Some(&[m, x, y][..]),
            "多叶浮窗应按布局顺序展平追加"
        );
        assert_valid(&space, "flattened dock back");
        assert_unique_tabs(&space, "flattened dock back");
    }
}
