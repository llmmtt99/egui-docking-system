//! 3000 步固定种子 LCG 多 Surface 随机操作，每步校验全部不变式。
//!
//! 随机数用手写 64 位 LCG（crate 零依赖），种子固定以保证可复现。

use std::collections::HashSet;

use docking_core::{
    Axis, ClosePolicy, DockSpace, LeafDragPolicy, LeafDropPolicy, LeafPolicy, Node, NodeId,
    SurfaceId, TabId, Tree, Vec2, WindowState,
};

/// 固定种子（写死以保证可复现）。
const SEED: u64 = 0x00D0_2020_1215_0001;
/// 随机操作步数。
const STEPS: usize = 3_000;

/// 手写 64 位 LCG（Knuth / MMIX 参数）。
struct Lcg {
    state: u64,
}

impl Lcg {
    fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    fn next_u32(&mut self) -> u32 {
        self.state = self
            .state
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.state >> 32) as u32
    }

    fn below(&mut self, upper: usize) -> usize {
        assert!(upper > 0, "upper bound must be positive");
        (self.next_u32() as usize) % upper
    }
}

fn rand_axis(rng: &mut Lcg) -> Axis {
    if rng.below(2) == 0 {
        Axis::Horizontal
    } else {
        Axis::Vertical
    }
}

fn rand_window(rng: &mut Lcg) -> WindowState {
    let pos = Vec2::new(
        (rng.below(800) as f32) - 400.0,
        (rng.below(600) as f32) - 300.0,
    );
    let size = Vec2::new(160.0 + rng.below(400) as f32, 120.0 + rng.below(300) as f32);
    WindowState::new(pos, size)
}

fn rand_policy(rng: &mut Lcg) -> LeafPolicy {
    if rng.below(2) == 0 {
        return LeafPolicy::default();
    }
    let accept = match rng.below(3) {
        0 => LeafDropPolicy::AllowAll,
        1 => LeafDropPolicy::SplitOnly,
        _ => LeafDropPolicy::DenyAll,
    };
    let drag = match rng.below(4) {
        0 => LeafDragPolicy::Free,
        1 => LeafDragPolicy::NoFloat,
        2 => LeafDragPolicy::StayInLeaf,
        _ => LeafDragPolicy::Locked,
    };
    LeafPolicy::new(accept, drag)
}

fn tree_of(space: &DockSpace, surface: Option<SurfaceId>) -> &Tree {
    match surface {
        None => space.main(),
        Some(id) => space.floating(id).expect("floating exists").tree(),
    }
}

fn floats(space: &DockSpace) -> Vec<SurfaceId> {
    space.floating_ids_by_z_order()
}

fn targets(space: &DockSpace) -> Vec<Option<SurfaceId>> {
    let mut out = vec![None];
    out.extend(floats(space).into_iter().map(Some));
    out
}

fn leaves_of(space: &DockSpace, surface: Option<SurfaceId>) -> Vec<NodeId> {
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
    let tree = tree_of(space, surface);
    let mut out = Vec::new();
    if let Some(root) = tree.root() {
        visit(tree, root, &mut out);
    }
    out
}

fn splits_of(space: &DockSpace, surface: Option<SurfaceId>) -> Vec<NodeId> {
    fn visit(tree: &Tree, id: NodeId, out: &mut Vec<NodeId>) {
        if let Some(Node::Split { children, .. }) = tree.node(id) {
            out.push(id);
            for child in children {
                visit(tree, *child, out);
            }
        }
    }
    let tree = tree_of(space, surface);
    let mut out = Vec::new();
    if let Some(root) = tree.root() {
        visit(tree, root, &mut out);
    }
    out
}

fn tabs_in_surface(space: &DockSpace, surface: Option<SurfaceId>) -> Vec<TabId> {
    let mut out = Vec::new();
    for (_, node) in tree_of(space, surface).iter_leaves() {
        if let Node::Leaf { tabs, .. } = node {
            out.extend(tabs.iter().copied());
        }
    }
    out
}

fn all_tabs(space: &DockSpace) -> Vec<(Option<SurfaceId>, TabId)> {
    let mut out = Vec::new();
    for tab in tabs_in_surface(space, None) {
        out.push((None, tab));
    }
    for id in floats(space) {
        for tab in tabs_in_surface(space, Some(id)) {
            out.push((Some(id), tab));
        }
    }
    out
}

fn remove_live(live: &mut Vec<TabId>, tab: TabId) {
    if let Some(position) = live.iter().position(|candidate| *candidate == tab) {
        live.swap_remove(position);
    }
}

fn check_step(space: &DockSpace, live: &[TabId], step: usize) {
    if let Err(errors) = space.validate_all() {
        panic!("step {step}: validate_all failed: {errors:?}");
    }
    let total: usize = space.main().tab_count()
        + floats(space)
            .into_iter()
            .map(|id| {
                space
                    .floating(id)
                    .expect("floating exists")
                    .tree()
                    .tab_count()
            })
            .sum::<usize>();
    assert_eq!(
        total,
        live.len(),
        "step {step}: total tab count drifted from live set"
    );
    let mut seen = HashSet::new();
    for (_, tab) in all_tabs(space) {
        assert!(
            seen.insert(tab),
            "step {step}: tab {tab:?} appears more than once"
        );
        assert!(
            live.contains(&tab),
            "step {step}: tab {tab:?} is not in the live set"
        );
    }
    for tab in live {
        assert!(
            seen.contains(tab),
            "step {step}: live tab {tab:?} is missing from all surfaces"
        );
    }
}

#[test]
fn randomized_multi_surface_operations_preserve_invariants() {
    let mut rng = Lcg::new(SEED);
    let initial = [TabId::mint(), TabId::mint(), TabId::mint()];
    let mut main = Tree::new_with_leaf(vec![initial[0], initial[1]]).expect("initial leaf");
    let root = main.root().expect("root");
    main.split_leaf(root, Axis::Horizontal, vec![initial[2]], false)
        .expect("initial split");
    let mut space = DockSpace::new(main);
    let mut live: Vec<TabId> = initial.to_vec();

    for step in 0..STEPS {
        match rng.below(24) {
            0..=1 => {
                // 主树根级拆分（新签发的 tab）。
                let count = 1 + rng.below(2);
                let mut new_tabs = Vec::new();
                for _ in 0..count {
                    let tab = TabId::mint();
                    live.push(tab);
                    new_tabs.push(tab);
                }
                let axis = rand_axis(&mut rng);
                let insert_before = rng.below(2) == 0;
                space
                    .main_mut()
                    .split_root(axis, new_tabs, insert_before)
                    .expect("split_root with fresh tabs must succeed");
            }
            2..=3 => {
                // 单 tab 浮出。
                if !live.is_empty() {
                    let tab = live[rng.below(live.len())];
                    let _ = space.tear_out_tab(tab, rand_window(&mut rng));
                }
            }
            4 => {
                // 整叶浮出（仅主树叶子）。
                let leaves = leaves_of(&space, None);
                if !leaves.is_empty() {
                    let leaf = leaves[rng.below(leaves.len())];
                    let _ = space.tear_out_leaf(leaf, rand_window(&mut rng));
                }
            }
            5..=6 => {
                // 单 tab 并入浮窗叶子。
                let float_ids = floats(&space);
                if !float_ids.is_empty() && !live.is_empty() {
                    let target = float_ids[rng.below(float_ids.len())];
                    let leaves = leaves_of(&space, Some(target));
                    if !leaves.is_empty() {
                        let target_leaf = leaves[rng.below(leaves.len())];
                        let tab = live[rng.below(live.len())];
                        let _ = space.move_tab_to_floating_leaf(tab, target, target_leaf);
                    }
                }
            }
            7 => {
                // 单 tab 拆到浮窗叶子旁。
                let float_ids = floats(&space);
                if !float_ids.is_empty() && !live.is_empty() {
                    let target = float_ids[rng.below(float_ids.len())];
                    let leaves = leaves_of(&space, Some(target));
                    if !leaves.is_empty() {
                        let target_leaf = leaves[rng.below(leaves.len())];
                        let tab = live[rng.below(live.len())];
                        let axis = rand_axis(&mut rng);
                        let insert_before = rng.below(2) == 0;
                        let _ = space.move_tab_to_floating_split(
                            tab,
                            target,
                            target_leaf,
                            axis,
                            insert_before,
                        );
                    }
                }
            }
            8 => {
                // 单 tab 放到任意 surface 的根边缘。
                let all_targets = targets(&space);
                if !live.is_empty() {
                    let target = all_targets[rng.below(all_targets.len())];
                    let tab = live[rng.below(live.len())];
                    let axis = rand_axis(&mut rng);
                    let insert_before = rng.below(2) == 0;
                    let _ = space.move_tab_to_surface_root_split(tab, target, axis, insert_before);
                }
            }
            9 => {
                // 整叶并入任意 surface 的叶子。
                let all_targets = targets(&space);
                let source = all_targets[rng.below(all_targets.len())];
                let src_leaves = leaves_of(&space, source);
                if !src_leaves.is_empty() {
                    let src_leaf = src_leaves[rng.below(src_leaves.len())];
                    let target = all_targets[rng.below(all_targets.len())];
                    let dst_leaves = leaves_of(&space, target);
                    if !dst_leaves.is_empty() {
                        let dst_leaf = dst_leaves[rng.below(dst_leaves.len())];
                        let _ = space.move_leaf_to_surface_leaf(source, src_leaf, target, dst_leaf);
                    }
                }
            }
            10 => {
                // 整叶拆到任意 surface 的叶子旁。
                let all_targets = targets(&space);
                let source = all_targets[rng.below(all_targets.len())];
                let src_leaves = leaves_of(&space, source);
                if !src_leaves.is_empty() {
                    let src_leaf = src_leaves[rng.below(src_leaves.len())];
                    let target = all_targets[rng.below(all_targets.len())];
                    let dst_leaves = leaves_of(&space, target);
                    if !dst_leaves.is_empty() {
                        let dst_leaf = dst_leaves[rng.below(dst_leaves.len())];
                        let axis = rand_axis(&mut rng);
                        let insert_before = rng.below(2) == 0;
                        let _ = space.move_leaf_to_surface_split(
                            source,
                            src_leaf,
                            target,
                            dst_leaf,
                            axis,
                            insert_before,
                        );
                    }
                }
            }
            11 => {
                // 整叶放到任意 surface 的根边缘。
                let all_targets = targets(&space);
                let source = all_targets[rng.below(all_targets.len())];
                let src_leaves = leaves_of(&space, source);
                if !src_leaves.is_empty() {
                    let src_leaf = src_leaves[rng.below(src_leaves.len())];
                    let target = all_targets[rng.below(all_targets.len())];
                    let axis = rand_axis(&mut rng);
                    let insert_before = rng.below(2) == 0;
                    let _ = space.move_leaf_to_surface_root_split(
                        source,
                        src_leaf,
                        target,
                        axis,
                        insert_before,
                    );
                }
            }
            12 => {
                // 浮窗整窗并入另一个浮窗的叶子。
                let float_ids = floats(&space);
                if float_ids.len() >= 2 {
                    let src_index = rng.below(float_ids.len());
                    let mut dst_index = rng.below(float_ids.len() - 1);
                    if dst_index >= src_index {
                        dst_index += 1;
                    }
                    let src = float_ids[src_index];
                    let dst = float_ids[dst_index];
                    let leaves = leaves_of(&space, Some(dst));
                    if !leaves.is_empty() {
                        let target_leaf = leaves[rng.below(leaves.len())];
                        let _ = space.dock_floating_to_floating_leaf(src, dst, target_leaf);
                    }
                }
            }
            13 => {
                // 浮窗整窗拆到另一个浮窗的叶子旁。
                let float_ids = floats(&space);
                if float_ids.len() >= 2 {
                    let src_index = rng.below(float_ids.len());
                    let mut dst_index = rng.below(float_ids.len() - 1);
                    if dst_index >= src_index {
                        dst_index += 1;
                    }
                    let src = float_ids[src_index];
                    let dst = float_ids[dst_index];
                    let leaves = leaves_of(&space, Some(dst));
                    if !leaves.is_empty() {
                        let target_leaf = leaves[rng.below(leaves.len())];
                        let axis = rand_axis(&mut rng);
                        let insert_before = rng.below(2) == 0;
                        let _ = space.dock_floating_to_floating_split(
                            src,
                            dst,
                            target_leaf,
                            axis,
                            insert_before,
                        );
                    }
                }
            }
            14 => {
                // 浮窗整窗放到目标 surface 的根边缘。
                let float_ids = floats(&space);
                if !float_ids.is_empty() {
                    let src = float_ids[rng.below(float_ids.len())];
                    let all_targets = targets(&space);
                    let target = all_targets[rng.below(all_targets.len())];
                    let axis = rand_axis(&mut rng);
                    let insert_before = rng.below(2) == 0;
                    let _ = space.dock_floating_to_root_split(src, target, axis, insert_before);
                }
            }
            15 => {
                // 浮窗内激活 tab。
                let float_ids = floats(&space);
                if !float_ids.is_empty() {
                    let surface = float_ids[rng.below(float_ids.len())];
                    let leaves = leaves_of(&space, Some(surface));
                    if !leaves.is_empty() {
                        let leaf = leaves[rng.below(leaves.len())];
                        if let Some(Node::Leaf { tabs, .. }) =
                            tree_of(&space, Some(surface)).node(leaf)
                        {
                            if !tabs.is_empty() {
                                let tab = tabs[rng.below(tabs.len())];
                                space
                                    .activate_in_floating(surface, leaf, tab)
                                    .expect("activate a tab present in the floating leaf");
                            }
                        }
                    }
                }
            }
            16 => {
                // 浮窗内关闭 tab（清空则自动销毁外壳）。
                let float_ids = floats(&space);
                if !float_ids.is_empty() {
                    let surface = float_ids[rng.below(float_ids.len())];
                    let tabs = tabs_in_surface(&space, Some(surface));
                    if !tabs.is_empty() {
                        let tab = tabs[rng.below(tabs.len())];
                        space
                            .remove_tab_in_floating(surface, tab)
                            .expect("remove a tab present in the floating surface");
                        remove_live(&mut live, tab);
                    }
                }
            }
            17 => {
                // 浮窗内调整分隔条比例（含非法值）。
                let float_ids = floats(&space);
                if !float_ids.is_empty() {
                    let surface = float_ids[rng.below(float_ids.len())];
                    let splits = splits_of(&space, Some(surface));
                    if !splits.is_empty() {
                        let split = splits[rng.below(splits.len())];
                        let arity = match tree_of(&space, Some(surface)).node(split) {
                            Some(Node::Split { fractions, .. }) => fractions.len(),
                            other => panic!("expected split, got {other:?}"),
                        };
                        let index = rng.below(arity);
                        let value = match rng.below(10) {
                            0 => -0.1,
                            1 => 1.1,
                            2 => f32::NAN,
                            _ => rng.below(101) as f32 / 100.0,
                        };
                        let _ = space.set_fraction_in_floating(surface, split, index, value);
                    }
                }
            }
            18 => {
                // 随机设置叶子策略。
                let all_targets = targets(&space);
                let surface = all_targets[rng.below(all_targets.len())];
                let leaves = leaves_of(&space, surface);
                if !leaves.is_empty() {
                    let leaf = leaves[rng.below(leaves.len())];
                    let policy = rand_policy(&mut rng);
                    space
                        .set_leaf_policy(surface, leaf, policy)
                        .expect("setting policy on a live leaf succeeds");
                }
            }
            19 => {
                // 既有回停原语：浮窗回停到主树叶子 / 叶子旁。
                let float_ids = floats(&space);
                let main_leaves = leaves_of(&space, None);
                if !float_ids.is_empty() && !main_leaves.is_empty() {
                    let surface = float_ids[rng.below(float_ids.len())];
                    let leaf = main_leaves[rng.below(main_leaves.len())];
                    let axis = rand_axis(&mut rng);
                    if rng.below(2) == 0 {
                        let _ = space.dock_back_to_leaf(surface, leaf);
                    } else {
                        let insert_before = rng.below(2) == 0;
                        let _ = space.dock_back_to_split(surface, leaf, axis, insert_before);
                    }
                }
            }
            20..=21 => {
                // 隐藏 / 摘回浮窗（只选保留 tab 的关闭策略，避免删除内容）。
                let float_ids = floats(&space);
                if !float_ids.is_empty() {
                    let surface = float_ids[rng.below(float_ids.len())];
                    let policy = if rng.below(2) == 0 {
                        ClosePolicy::Hide
                    } else {
                        ClosePolicy::Detach
                    };
                    let _ = space.set_close_policy(surface, policy);
                    let _ = space.close_floating(surface);
                }
            }
            22 => {
                // 重新显示被隐藏的浮窗。
                let hidden: Vec<SurfaceId> = floats(&space)
                    .into_iter()
                    .filter(|id| {
                        space
                            .floating(*id)
                            .is_some_and(|floating| !floating.window().visible)
                    })
                    .collect();
                if !hidden.is_empty() {
                    let id = hidden[rng.below(hidden.len())];
                    let _ = space.reopen_floating(id);
                }
            }
            _ => {
                // 主树内 tab 移动 / 激活。
                let main_tabs = tabs_in_surface(&space, None);
                let main_leaves = leaves_of(&space, None);
                if !main_tabs.is_empty() && !main_leaves.is_empty() {
                    let tab = main_tabs[rng.below(main_tabs.len())];
                    let leaf = main_leaves[rng.below(main_leaves.len())];
                    let _ = space.main_mut().move_tab_to_leaf(tab, leaf);
                }
            }
        }

        check_step(&space, &live, step);
    }
}
