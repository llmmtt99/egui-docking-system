//! `LeafPolicy` 快照序列化、往返与旧 v1 无 `policy` 字段兼容。

#![cfg(feature = "serde")]

use std::collections::HashMap;

use docking_core::{
    from_dock_snapshot, from_snapshot, migrate, to_dock_snapshot, to_snapshot, Axis, DockSpace,
    LeafDragPolicy, LeafDropPolicy, LeafPolicy, Node, NodeId, Snapshot, TabId, Tree, WindowState,
    SCHEMA_VERSION,
};

fn strip_policy(value: &mut serde_json::Value) {
    match value {
        serde_json::Value::Object(map) => {
            map.remove("policy");
            for child in map.values_mut() {
                strip_policy(child);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                strip_policy(item);
            }
        }
        _ => {}
    }
}

fn collect_leaves(tree: &Tree) -> Vec<(NodeId, LeafPolicy)> {
    tree.iter_leaves()
        .map(|(id, node)| match node {
            Node::Leaf { policy, .. } => (id, *policy),
            Node::Split { .. } => panic!("iter_leaves yielded a split"),
        })
        .collect()
}

#[test]
fn old_v1_snapshot_without_policy_deserializes_with_default_policies() {
    let a = TabId::mint();
    let b = TabId::mint();
    let c = TabId::mint();
    let mut tree = Tree::new_with_leaf(vec![a, b]).expect("leaf");
    let root = tree.root().expect("root");
    let right = tree
        .split_leaf(root, Axis::Horizontal, vec![c], false)
        .expect("split");
    tree.set_leaf_policy(
        right,
        LeafPolicy::new(LeafDropPolicy::DenyAll, LeafDragPolicy::Locked),
    )
    .expect("set custom policy");

    let snapshot = to_snapshot(&tree, |tab| format!("tab-{}", tab.index()));
    let mut value = serde_json::to_value(&snapshot).expect("serialize snapshot");
    let serialized = serde_json::to_string(&value).expect("serialize json");
    assert!(
        serialized.contains("\"policy\""),
        "new snapshots must carry policy: {serialized}"
    );
    assert!(serialized.contains("deny_all"));
    assert!(serialized.contains("locked"));

    strip_policy(&mut value);
    let stripped = serde_json::to_string(&value).expect("strip json");
    assert!(
        !stripped.contains("\"policy\""),
        "stripped legacy json still has policy: {stripped}"
    );

    // 旧 v1 JSON 直接反序列化：缺 policy 字段回落默认全放行。
    let parsed: Snapshot = serde_json::from_value(value.clone()).expect("parse legacy v1 snapshot");
    assert_eq!(parsed.schema, SCHEMA_VERSION);
    let migrated = migrate(SCHEMA_VERSION, value.clone()).expect("migrate legacy v1 snapshot");
    assert_eq!(migrated.schema, parsed.schema);
    assert_eq!(migrated.surfaces.len(), parsed.surfaces.len());
    assert_eq!(migrated.focused, parsed.focused);

    let resolve = |key: &String| -> Option<TabId> {
        match key.as_str() {
            k if k == format!("tab-{}", a.index()) => Some(a),
            k if k == format!("tab-{}", b.index()) => Some(b),
            k if k == format!("tab-{}", c.index()) => Some(c),
            _ => None,
        }
    };
    let outcome = from_snapshot(&migrated, resolve);
    assert!(
        outcome.errors.is_empty(),
        "legacy v1 restore errors: {:?}",
        outcome.errors
    );
    assert!(outcome.warnings.is_empty());
    let restored = outcome.tree.expect("restored tree");
    assert_eq!(restored.tab_count(), 3);
    assert_eq!(restored.node_count(), 3);
    assert!(restored.validate().is_ok());
    for (_, policy) in collect_leaves(&restored) {
        assert_eq!(
            policy,
            LeafPolicy::default(),
            "legacy v1 leaves must default to AllowAll + Free"
        );
    }
}

#[test]
fn policy_roundtrip_preserves_main_and_floating_policies() {
    let tabs = [TabId::mint(), TabId::mint(), TabId::mint()];
    let keys: HashMap<TabId, String> = tabs
        .iter()
        .map(|tab| (*tab, format!("tab-{}", tab.index())))
        .collect();

    let mut main = Tree::new_with_leaf(vec![tabs[0], tabs[1]]).expect("leaf");
    let root = main.root().expect("root");
    let _right = main
        .split_leaf(root, Axis::Horizontal, vec![tabs[2]], false)
        .expect("split");
    let main_left_policy = LeafPolicy::new(LeafDropPolicy::SplitOnly, LeafDragPolicy::NoFloat);
    // 浮出要求源叶子 tab_drag == Free；浮出后会在浮窗上覆盖成 StayInLeaf。
    let source_policy = LeafPolicy::new(LeafDropPolicy::DenyAll, LeafDragPolicy::Free);
    assert_eq!(
        main.set_leaf_policy(root, main_left_policy),
        Err(docking_core::TreeError::NotALeaf { node: root })
    );
    let main_leaves: Vec<NodeId> = {
        let mut out = Vec::new();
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
        if let Some(root) = main.root() {
            visit(&main, root, &mut out);
        }
        out
    };
    main.set_leaf_policy(main_leaves[0], main_left_policy)
        .expect("set main left policy");
    main.set_leaf_policy(main_leaves[1], source_policy)
        .expect("set main right policy");
    let mut space = DockSpace::new(main);
    let floating = space
        .tear_out_leaf(main_leaves[1], WindowState::default())
        .expect("tear out P1 leaf");
    let floating_leaf = space
        .floating(floating)
        .expect("floating exists")
        .tree()
        .root()
        .expect("root");
    let float_policy = LeafPolicy::new(LeafDropPolicy::AllowAll, LeafDragPolicy::StayInLeaf);
    space
        .set_leaf_policy(Some(floating), floating_leaf, float_policy)
        .expect("override float policy");

    let snapshot = to_dock_snapshot(&space, |tab| keys[&tab].clone());
    let json = serde_json::to_string(&snapshot).expect("serialize dock snapshot");
    assert!(json.contains("split_only"));
    assert!(json.contains("no_float"));
    assert!(json.contains("stay_in_leaf"));
    let parsed: Snapshot = serde_json::from_str(&json).expect("deserialize dock snapshot");
    let outcome = from_dock_snapshot(&parsed, |key| {
        keys.iter()
            .find_map(|(tab, candidate)| (candidate == key).then_some(*tab))
    });
    assert!(
        outcome.errors.is_empty(),
        "dock restore errors: {:?}",
        outcome.errors
    );
    assert!(outcome.warnings.is_empty());
    let restored = outcome.space.expect("restored space");
    assert!(restored.validate_all().is_ok());
    assert_eq!(restored.floating_count(), 1);
    let restored_float = restored
        .floating_ids_by_z_order()
        .into_iter()
        .next()
        .expect("one floating");
    let restored_float_root = restored
        .floating(restored_float)
        .expect("floating")
        .tree()
        .root()
        .expect("root");
    assert_eq!(
        restored.leaf_policy(Some(restored_float), restored_float_root),
        Some(float_policy)
    );
    let restored_main_policies: Vec<LeafPolicy> = collect_leaves(restored.main())
        .into_iter()
        .map(|(_, policy)| policy)
        .collect();
    assert_eq!(restored_main_policies, vec![main_left_policy]);
}
