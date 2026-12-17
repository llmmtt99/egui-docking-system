//! 快照 / 迁移的集成测试。默认构建（未启用 `serde`）时整个文件被编译掉。
#![cfg(feature = "serde")]

use std::collections::HashMap;

use docking_core::{
    from_snapshot, migrate, to_snapshot, Axis, AxisSnapshot, MigrateError, Node, NodeId,
    NodeSnapshot, Placement, RestoreError, RestoreWarning, Snapshot, SurfaceSnapshot, TabId, Tree,
    Vec2Snapshot, SCHEMA_VERSION,
};

/// 手写 LCG：测试不引入 rand。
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

/// `TabId` <-> 稳定 key 的双向映射。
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

fn all_tabs(tree: &Tree) -> Vec<TabId> {
    tree.iter_leaves()
        .flat_map(|(_, node)| match node {
            Node::Leaf { tabs, .. } => tabs.clone(),
            Node::Split { .. } => Vec::new(),
        })
        .collect()
}

fn collect_splits(tree: &Tree) -> Vec<NodeId> {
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

/// 随机生成一棵合法树：随机 split、随机比例、随机 active。
fn random_tree(keys: &mut Keys, lcg: &mut Lcg) -> Tree {
    let initial = 1 + lcg.below(3);
    let mut tree =
        Tree::new_with_leaf((0..initial).map(|_| keys.mint()).collect()).expect("non-empty leaf");

    let rounds = 1 + lcg.below(7);
    for _ in 0..rounds {
        let leaves: Vec<NodeId> = tree.iter_leaves().map(|(id, _)| id).collect();
        if leaves.is_empty() {
            break;
        }
        let leaf = leaves[lcg.below(leaves.len())];
        let axis = if lcg.below(2) == 0 {
            Axis::Horizontal
        } else {
            Axis::Vertical
        };
        let new_tabs: Vec<TabId> = (0..1 + lcg.below(3)).map(|_| keys.mint()).collect();
        let before = lcg.below(2) == 0;
        if tree.split_leaf(leaf, axis, new_tabs, before).is_err() {
            continue;
        }

        let splits = collect_splits(&tree);
        if splits.is_empty() {
            continue;
        }
        let split = splits[lcg.below(splits.len())];
        let child_count = match tree.node(split) {
            Some(Node::Split { children, .. }) => children.len(),
            _ => continue,
        };
        let index = lcg.below(child_count);
        let fraction = 0.1 + (lcg.below(80) as f32) / 100.0;
        tree.set_fraction(split, index, fraction)
            .expect("fraction is finite and in 0..=1");
    }

    let tabs = all_tabs(&tree);
    for _ in 0..lcg.below(4) {
        let tab = tabs[lcg.below(tabs.len())];
        tree.activate(tab).expect("tab exists");
    }
    tree
}

fn key_set(tree: &Tree, keys: &Keys) -> Vec<String> {
    let mut set: Vec<String> = all_tabs(tree)
        .iter()
        .map(|tab| keys.by_id.get(tab).cloned().unwrap_or_default())
        .collect();
    set.sort();
    set
}

#[test]
fn roundtrip_200_random_trees() {
    let mut lcg = Lcg::new(0xC0FFEE);
    for iteration in 0..200 {
        let mut keys = Keys::new();
        let tree = random_tree(&mut keys, &mut lcg);

        let snapshot = to_snapshot(&tree, keys.key_of());
        let json = serde_json::to_string(&snapshot).expect("snapshot serializes");
        // 断言：JSON 里没有任何几何字段。
        for forbidden in ["\"rect\"", "\"viewport\"", "\"scroll\""] {
            assert!(
                !json.contains(forbidden),
                "iteration {iteration}: snapshot JSON leaked {forbidden}: {json}"
            );
        }

        let value: serde_json::Value = serde_json::from_str(&json).expect("snapshot parses");
        let migrated = migrate(snapshot.schema, value).expect("v1 migrates as identity");
        let outcome = from_snapshot(&migrated, keys.resolve());

        assert!(
            outcome.errors.is_empty(),
            "iteration {iteration}: unexpected errors {:?}",
            outcome.errors
        );
        let restored = outcome.tree.expect("tree is restorable");
        restored
            .validate()
            .unwrap_or_else(|violations| panic!("iteration {iteration}: {violations:?}"));
        assert_eq!(
            key_set(&restored, &keys),
            key_set(&tree, &keys),
            "iteration {iteration}: tab key set changed"
        );
    }
}

#[test]
fn snapshot_roundtrip_is_byte_identical() {
    let mut lcg = Lcg::new(0x5EED);
    for iteration in 0..50 {
        let mut keys = Keys::new();
        let tree = random_tree(&mut keys, &mut lcg);

        let first = serde_json::to_string(&to_snapshot(&tree, keys.key_of())).expect("serialize");
        let value: serde_json::Value = serde_json::from_str(&first).expect("parse");
        let snapshot = migrate(SCHEMA_VERSION, value).expect("migrate");
        let outcome = from_snapshot(&snapshot, keys.resolve());
        assert!(
            outcome.errors.is_empty(),
            "iteration {iteration}: {:?}",
            outcome.errors
        );
        let restored = outcome.tree.expect("tree");
        let second =
            serde_json::to_string(&to_snapshot(&restored, keys.key_of())).expect("serialize");
        assert_eq!(
            first, second,
            "iteration {iteration}: JSON is not idempotent"
        );
    }
}

// ---------------------------------------------------------------------------
// 坏存档：每一种都要给出明确的 error / warning，且不 panic。
// ---------------------------------------------------------------------------

fn leaf(tabs: &[&str], active: usize) -> NodeSnapshot {
    NodeSnapshot::Leaf {
        tabs: tabs.iter().map(|key| (*key).to_string()).collect(),
        active,
        policy: docking_core::LeafPolicy::default(),
    }
}

fn split(axis: AxisSnapshot, fractions: &[f32], children: Vec<NodeSnapshot>) -> NodeSnapshot {
    NodeSnapshot::Split {
        axis,
        fractions: fractions.to_vec(),
        children,
    }
}

fn snapshot_with(root: Option<NodeSnapshot>) -> Snapshot {
    Snapshot {
        schema: SCHEMA_VERSION,
        surfaces: vec![SurfaceSnapshot {
            placement: Placement::Main,
            root,
        }],
        focused: Some(0),
    }
}

fn mapping(keys: &[&str]) -> HashMap<String, TabId> {
    keys.iter()
        .map(|key| ((*key).to_string(), TabId::mint()))
        .collect()
}

fn resolve_from(map: &HashMap<String, TabId>) -> impl Fn(&String) -> Option<TabId> + '_ {
    move |key| map.get(key).copied()
}

#[test]
fn bad_fraction_sum_is_renormalized_with_warning() {
    let map = mapping(&["a", "b"]);
    let snapshot = snapshot_with(Some(split(
        AxisSnapshot::Horizontal,
        &[0.3, 0.3],
        vec![leaf(&["a"], 0), leaf(&["b"], 0)],
    )));
    let outcome = from_snapshot(&snapshot, resolve_from(&map));
    assert!(outcome.errors.is_empty(), "{:?}", outcome.errors);
    assert!(outcome
        .warnings
        .iter()
        .any(|warning| matches!(warning, RestoreWarning::FractionsRenormalized { .. })));
    let tree = outcome.tree.expect("repairable snapshot restores");
    tree.validate().expect("restored tree is valid");
    let root = tree.root().expect("root");
    match tree.node(root) {
        Some(Node::Split { fractions, .. }) => {
            let sum: f32 = fractions.iter().sum();
            assert!((sum - 1.0).abs() <= 1e-4, "sum is {sum}");
        }
        other => panic!("expected split, got {other:?}"),
    }
}

#[test]
fn fraction_arity_mismatch_is_an_error() {
    let map = mapping(&["a", "b"]);
    let snapshot = snapshot_with(Some(split(
        AxisSnapshot::Horizontal,
        &[0.5, 0.5, 0.5],
        vec![leaf(&["a"], 0), leaf(&["b"], 0)],
    )));
    let outcome = from_snapshot(&snapshot, resolve_from(&map));
    assert!(outcome.tree.is_none());
    assert!(outcome
        .errors
        .iter()
        .any(|error| matches!(error, RestoreError::FractionArityMismatch { .. })));
}

#[test]
fn split_with_one_child_is_an_error() {
    let map = mapping(&["a"]);
    let snapshot = snapshot_with(Some(split(
        AxisSnapshot::Vertical,
        &[1.0],
        vec![leaf(&["a"], 0)],
    )));
    let outcome = from_snapshot(&snapshot, resolve_from(&map));
    assert!(outcome.tree.is_none());
    assert!(outcome
        .errors
        .iter()
        .any(|error| matches!(error, RestoreError::SplitTooFewChildren { count: 1, .. })));
}

#[test]
fn non_positive_fraction_sum_is_an_error() {
    let map = mapping(&["a", "b"]);
    let snapshot = snapshot_with(Some(split(
        AxisSnapshot::Vertical,
        &[0.0, 0.0],
        vec![leaf(&["a"], 0), leaf(&["b"], 0)],
    )));
    let outcome = from_snapshot(&snapshot, resolve_from(&map));
    assert!(outcome.tree.is_none());
    assert!(outcome
        .errors
        .iter()
        .any(|error| matches!(error, RestoreError::FractionSumNotPositive { .. })));
}

#[test]
fn active_out_of_range_is_clamped_with_warning() {
    let map = mapping(&["a", "b"]);
    let snapshot = snapshot_with(Some(leaf(&["a", "b"], 9)));
    let outcome = from_snapshot(&snapshot, resolve_from(&map));
    assert!(outcome.errors.is_empty(), "{:?}", outcome.errors);
    assert!(outcome
        .warnings
        .iter()
        .any(|warning| matches!(warning, RestoreWarning::ActiveOutOfRange { .. })));
    let tree = outcome.tree.expect("tree");
    tree.validate().expect("valid");
    let root = tree.root().expect("root");
    assert_eq!(tree.active_tab(root), Some(map["b"]));
}

#[test]
fn duplicate_tab_key_is_an_error() {
    let map = mapping(&["a"]);
    let snapshot = snapshot_with(Some(split(
        AxisSnapshot::Horizontal,
        &[0.5, 0.5],
        vec![leaf(&["a"], 0), leaf(&["a"], 0)],
    )));
    let outcome = from_snapshot(&snapshot, resolve_from(&map));
    assert!(outcome.tree.is_none());
    assert!(outcome
        .errors
        .iter()
        .any(|error| matches!(error, RestoreError::DuplicateTabKey { .. })));
}

#[test]
fn unknown_schema_is_rejected_by_both_entry_points() {
    let map = mapping(&["a"]);
    let mut snapshot = snapshot_with(Some(leaf(&["a"], 0)));
    snapshot.schema = 7;
    let outcome = from_snapshot(&snapshot, resolve_from(&map));
    assert!(outcome.tree.is_none());
    assert!(outcome
        .errors
        .iter()
        .any(|error| matches!(error, RestoreError::UnsupportedSchema { found: 7, .. })));

    let error =
        migrate(7, serde_json::json!({"schema": 7})).expect_err("unknown schema must not migrate");
    assert!(matches!(error, MigrateError::Unsupported { found: 7, .. }));
}

#[test]
fn invalid_payload_is_reported_not_panicked() {
    let error = migrate(
        SCHEMA_VERSION,
        serde_json::json!({"schema": 1, "surfaces": "nope"}),
    )
    .expect_err("wrong shape");
    assert!(matches!(error, MigrateError::InvalidSnapshot { .. }));
}

#[test]
fn null_root_restores_empty_tree_with_warning() {
    let snapshot = snapshot_with(None);
    let outcome = from_snapshot(&snapshot, |_| None);
    assert!(outcome.errors.is_empty(), "{:?}", outcome.errors);
    assert!(outcome
        .warnings
        .iter()
        .any(|warning| matches!(warning, RestoreWarning::EmptySurface { index: 0 })));
    let tree = outcome.tree.expect("empty tree");
    assert_eq!(tree.root(), None);
    tree.validate().expect("empty tree is valid");
}

#[test]
fn unknown_keys_collapse_emptied_leaves() {
    let map = mapping(&["known"]);
    let snapshot = snapshot_with(Some(split(
        AxisSnapshot::Horizontal,
        &[0.5, 0.5],
        vec![leaf(&["known"], 0), leaf(&["gone"], 0)],
    )));
    let outcome = from_snapshot(&snapshot, resolve_from(&map));
    assert!(outcome.errors.is_empty(), "{:?}", outcome.errors);
    assert!(outcome
        .warnings
        .iter()
        .any(|warning| matches!(warning, RestoreWarning::UnknownTabKey { .. })));
    assert!(outcome
        .warnings
        .iter()
        .any(|warning| matches!(warning, RestoreWarning::DroppedEmptyLeaf { .. })));
    assert!(outcome
        .warnings
        .iter()
        .any(|warning| matches!(warning, RestoreWarning::CollapsedSplit { .. })));
    let tree = outcome.tree.expect("tree");
    tree.validate().expect("valid");
    assert_eq!(tree.tab_count(), 1);
    let root = tree.root().expect("root");
    assert!(matches!(tree.node(root), Some(Node::Leaf { .. })));
}

#[test]
fn all_unknown_keys_restore_empty_tree() {
    let snapshot = snapshot_with(Some(split(
        AxisSnapshot::Vertical,
        &[0.5, 0.5],
        vec![leaf(&["gone-a"], 0), leaf(&["gone-b"], 0)],
    )));
    let outcome = from_snapshot(&snapshot, |_| None);
    assert!(outcome.errors.is_empty(), "{:?}", outcome.errors);
    assert!(outcome
        .warnings
        .iter()
        .any(|warning| matches!(warning, RestoreWarning::DroppedEmptySplit { .. })));
    let tree = outcome.tree.expect("empty tree");
    assert_eq!(tree.root(), None);
    tree.validate().expect("valid");
}

#[test]
fn deeply_nested_snapshot_is_rejected_without_stack_overflow() {
    let mut node = leaf(&["k0"], 0);
    for index in 1..200 {
        let key = format!("k{index}");
        node = split(
            AxisSnapshot::Horizontal,
            &[0.5, 0.5],
            vec![node, leaf(&[key.as_str()], 0)],
        );
    }
    let outcome = from_snapshot(&snapshot_with(Some(node)), |_| None);
    assert!(outcome.tree.is_none());
    assert!(outcome
        .errors
        .iter()
        .any(|error| matches!(error, RestoreError::NestingTooDeep { .. })));
}

#[test]
fn floating_placement_is_reported() {
    let map = mapping(&["a"]);
    let snapshot = Snapshot {
        schema: SCHEMA_VERSION,
        surfaces: vec![SurfaceSnapshot {
            placement: Placement::Floating {
                pos: Vec2Snapshot::new(120.0, 80.0),
                size: Vec2Snapshot::new(640.0, 480.0),
                minimized: false,
            },
            root: Some(leaf(&["a"], 0)),
        }],
        focused: Some(0),
    };
    let outcome = from_snapshot(&snapshot, resolve_from(&map));
    assert!(outcome.errors.is_empty(), "{:?}", outcome.errors);
    assert!(outcome.warnings.iter().any(|warning| matches!(
        warning,
        RestoreWarning::FloatingPlacementDropped { index: 0 }
    )));
    assert!(outcome.tree.is_some());
}
