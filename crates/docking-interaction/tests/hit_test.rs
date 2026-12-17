//! 命中测试：边缘带 → `SplitOf`、中心 → `Append`、外部 → `Window`、tab 条 → `None`。

use docking_core::{project, Axis, Layout, Style, TabId, Tree, Vec2};
use docking_interaction::{hit_test, DropTarget, HitConfig, Side};

const VIEWPORT: Vec2 = Vec2::new(400.0, 300.0);

struct Fixture {
    tree: Tree,
    layout: Layout,
    left: docking_core::NodeId,
    right: docking_core::NodeId,
}

/// 两片等宽叶子，中间 8 点分隔条，tab 条高 20 点。
///
/// 几何（viewport `0,0 .. 400,300`）：
/// - 左叶子 `x 0..196`，内容区 `y 20..300`；
/// - 分隔条 `x 196..204`；
/// - 右叶子 `x 204..400`。
fn fixture() -> Fixture {
    let left_tab = TabId::mint();
    let mut tree = Tree::new_with_leaf(vec![left_tab]).expect("non-empty leaf");
    let root = tree.root().expect("tree has a root");
    let right = tree
        .split_leaf(root, Axis::Horizontal, vec![TabId::mint()], false)
        .expect("split succeeds");
    let left = tree.find_tab(left_tab).expect("tab still exists").0;
    let style = Style {
        separator: 8.0,
        min_leaf: Vec2::new(40.0, 30.0),
        tab_bar_height: 20.0,
    };
    let layout = project(
        &tree,
        docking_core::Rect::from_min_max(Vec2::ZERO, VIEWPORT),
        &style,
    );
    Fixture {
        tree,
        layout,
        left,
        right,
    }
}

fn target(f: &Fixture, point: Vec2, cfg: HitConfig) -> Option<DropTarget> {
    hit_test(point, &f.layout, &f.tree, &cfg)
}

fn edge_band(edge_ratio: f32) -> HitConfig {
    HitConfig {
        edge_ratio,
        mode: docking_interaction::DropOverlayMode::EdgeBand,
        ..HitConfig::default()
    }
}

#[test]
fn center_of_leaf_appends() {
    let f = fixture();
    assert_eq!(
        target(&f, Vec2::new(98.0, 160.0), edge_band(0.25)),
        Some(DropTarget::Append { leaf: f.left })
    );
    assert_eq!(
        target(&f, Vec2::new(302.0, 160.0), edge_band(0.25)),
        Some(DropTarget::Append { leaf: f.right })
    );
}

#[test]
fn edges_split_in_the_expected_direction() {
    let f = fixture();
    let cfg = HitConfig {
        mode: docking_interaction::DropOverlayMode::EdgeBand,
        ..HitConfig::default()
    };
    assert_eq!(
        target(&f, Vec2::new(98.0, 30.0), cfg),
        Some(DropTarget::SplitOf {
            leaf: f.left,
            side: Side::Top
        })
    );
    assert_eq!(
        target(&f, Vec2::new(98.0, 290.0), cfg),
        Some(DropTarget::SplitOf {
            leaf: f.left,
            side: Side::Bottom
        })
    );
    assert_eq!(
        target(&f, Vec2::new(20.0, 160.0), cfg),
        Some(DropTarget::SplitOf {
            leaf: f.left,
            side: Side::Left
        })
    );
    assert_eq!(
        target(&f, Vec2::new(180.0, 160.0), cfg),
        Some(DropTarget::SplitOf {
            leaf: f.left,
            side: Side::Right
        })
    );
}

#[test]
fn corner_uses_fixed_priority_top_before_left() {
    let f = fixture();
    // 左上角同时落在 Top 与 Left 边带里；固定顺序让 Top 胜出。
    assert_eq!(
        target(&f, Vec2::new(20.0, 30.0), edge_band(0.25)),
        Some(DropTarget::SplitOf {
            leaf: f.left,
            side: Side::Top
        })
    );
}

#[test]
fn edge_ratio_is_configurable() {
    let f = fixture();
    // 相对内容区 y = 80 / 280 ≈ 0.286。
    let point = Vec2::new(98.0, 100.0);
    assert_eq!(
        target(&f, point, edge_band(0.25)),
        Some(DropTarget::Append { leaf: f.left })
    );
    assert_eq!(
        target(&f, point, edge_band(0.4)),
        Some(DropTarget::SplitOf {
            leaf: f.left,
            side: Side::Top
        })
    );
}

#[test]
fn tab_bar_and_separator_have_no_drop_target() {
    let f = fixture();
    assert_eq!(target(&f, Vec2::new(98.0, 10.0), edge_band(0.25)), None);
    assert_eq!(target(&f, Vec2::new(200.0, 160.0), edge_band(0.25)), None);
}

#[test]
fn outside_viewport_is_a_window_target() {
    let f = fixture();
    let point = Vec2::new(-5.0, 10.0);
    assert_eq!(
        target(&f, point, edge_band(0.25)),
        Some(DropTarget::Window { at: point })
    );
    let right = Vec2::new(450.0, 160.0);
    assert_eq!(
        target(&f, right, edge_band(0.25)),
        Some(DropTarget::Window { at: right })
    );
}

#[test]
fn invalid_edge_ratio_falls_back_to_default() {
    let f = fixture();
    let point = Vec2::new(98.0, 160.0);
    assert_eq!(
        target(
            &f,
            point,
            HitConfig {
                edge_ratio: f32::NAN,
                mode: docking_interaction::DropOverlayMode::EdgeBand,
                ..HitConfig::default()
            }
        ),
        Some(DropTarget::Append { leaf: f.left })
    );
}

#[test]
fn zero_height_tab_bar_keeps_top_edge_draggable() {
    let tree = Tree::new_with_leaf(vec![TabId::mint()]).expect("non-empty leaf");
    let leaf = tree.root().expect("tree has a root");
    let style = Style {
        separator: 8.0,
        min_leaf: Vec2::new(40.0, 30.0),
        tab_bar_height: 0.0,
    };
    let layout = project(
        &tree,
        docking_core::Rect::from_min_max(Vec2::ZERO, Vec2::new(200.0, 200.0)),
        &style,
    );
    assert_eq!(
        hit_test(
            Vec2::new(100.0, 0.0),
            &layout,
            &tree,
            &HitConfig {
                edge_ratio: 0.25,
                mode: docking_interaction::DropOverlayMode::EdgeBand,
                ..HitConfig::default()
            }
        ),
        Some(DropTarget::SplitOf {
            leaf,
            side: Side::Top
        })
    );
}
