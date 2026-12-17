//! 伪随机操作序列测试：每步之后校验全部不变式。
//!
//! 随机数用手写 LCG（crate 零依赖，不引入 rand / proptest）。

use docking_core::{Axis, Node, NodeId, TabId, Tree, TreeError};

/// 固定三个种子，每个种子跑 5000 次随机操作。
const SEEDS: [u64; 3] = [
    0x0000_0000_0000_0001,
    0x0000_0000_DEAD_BEEF,
    0x1234_5678_9ABC_DEF0,
];
const OPS_PER_SEED: usize = 5_000;

/// 手写 64 位 LCG（Knuth / MMIX 参数）。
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

fn collect_splits(tree: &Tree) -> Vec<NodeId> {
    let mut splits = Vec::new();
    let mut stack: Vec<NodeId> = tree.root().into_iter().collect();
    while let Some(id) = stack.pop() {
        if let Some(Node::Split { children, .. }) = tree.node(id) {
            splits.push(id);
            stack.extend(children.iter().copied());
        }
    }
    splits
}

#[test]
fn randomized_operations_preserve_invariants() {
    for seed in SEEDS {
        run_seed(seed);
    }
}

fn run_seed(seed: u64) {
    let mut rng = Lcg::new(seed);
    let mut tree = Tree::new();
    let mut live: Vec<TabId> = Vec::new();
    let mut revision = tree.revision();

    for step in 0..OPS_PER_SEED {
        match rng.below(100) {
            0..=29 => {
                let tab = TabId::mint();
                let leaves = collect_leaves(&tree);
                if leaves.is_empty() {
                    // 空树没有「插入叶子」的原语，只能换一个新实例；revision
                    // 的单调性按单个实例计，这里重新建立基线。
                    tree = Tree::new_with_leaf(vec![tab]).expect("single leaf");
                    revision = 0;
                } else {
                    let leaf = leaves[rng.below(leaves.len())];
                    let axis = if rng.below(2) == 0 {
                        Axis::Horizontal
                    } else {
                        Axis::Vertical
                    };
                    let before = rng.below(2) == 0;
                    tree.split_leaf(leaf, axis, vec![tab], before)
                        .expect("split on a live leaf");
                }
                live.push(tab);
            }
            30..=59 => {
                if !live.is_empty() {
                    let index = rng.below(live.len());
                    let tab = live.swap_remove(index);
                    tree.remove_tab(tab).expect("remove a live tab");
                }
            }
            60..=79 => {
                if !live.is_empty() {
                    let tab = live[rng.below(live.len())];
                    tree.activate(tab).expect("activate a live tab");
                }
            }
            _ => {
                let splits = collect_splits(&tree);
                if !splits.is_empty() {
                    let split = splits[rng.below(splits.len())];
                    let arity = match tree.node(split) {
                        Some(Node::Split { children, .. }) => children.len(),
                        _ => unreachable!("split ids come from the tree"),
                    };
                    let index = rng.below(arity);
                    // -0.1..=1.1，覆盖合法区间与两侧越界。
                    let value = -0.1 + (rng.below(1_201) as f32) * 0.001;
                    match tree.set_fraction(split, index, value) {
                        Ok(()) => {}
                        Err(TreeError::InvalidFraction { .. }) => {
                            assert!(!(0.0..=1.0).contains(&value));
                        }
                        Err(error) => {
                            panic!("seed {seed} step {step}: unexpected error {error:?}")
                        }
                    }
                }
            }
        }

        assert!(
            tree.revision() >= revision,
            "seed {seed} step {step}: revision went backwards"
        );
        revision = tree.revision();

        if let Err(errors) = tree.validate() {
            panic!("seed {seed} step {step}: validation failed: {errors:?}");
        }
        assert_eq!(
            tree.tab_count(),
            live.len(),
            "seed {seed} step {step}: tab_count mismatch"
        );
        for tab in &live {
            assert!(
                tree.find_tab(*tab).is_some(),
                "seed {seed} step {step}: a live tab is missing from the tree"
            );
        }
    }
}
