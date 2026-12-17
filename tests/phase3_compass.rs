//! Stage 4 独立 QA：Compass / EdgeBand 双模式、未命中默认浮动、
//! 多叶根外缘 4 键、单叶隐藏外缘，以及命中几何与 overlay 渲染一致性。

use docking_core::{
    project, Axis, Layout, LeafDragPolicy, LeafDropPolicy, LeafPolicy, NodeId, Rect as CoreRect,
    Style, TabId, Tree, Vec2,
};
use docking_egui::overlay::{compass_layout, root_compass_layout, OverlayContext};
use docking_egui::EguiStyle;
use docking_interaction::compass::{
    compass_geometry, leaf_frame, root_compass_geometry, CompassMetrics, CompassOption,
};
use docking_interaction::{
    hit_test, hit_test_filtered, DragPolicyContext, DragState, DropOverlayMode, DropTarget,
    HitConfig, Side,
};

const WIDTH: f32 = 800.0;
const HEIGHT: f32 = 600.0;

fn viewport() -> CoreRect {
    CoreRect::from_min_max(Vec2::ZERO, Vec2::new(WIDTH, HEIGHT))
}

fn style() -> Style {
    Style {
        separator: 6.0,
        min_leaf: Vec2::new(80.0, 60.0),
        tab_bar_height: 26.0,
    }
}

fn two_leaves(left: Vec<TabId>, right: Vec<TabId>) -> (Tree, NodeId, NodeId) {
    let first_left = left[0];
    let mut tree = Tree::new_with_leaf(left).expect("tree");
    let root = tree.root().expect("root");
    let right_leaf = tree
        .split_leaf(root, Axis::Horizontal, right, false)
        .expect("split");
    let left_leaf = tree.find_tab(first_left).expect("left").0;
    (tree, left_leaf, right_leaf)
}

fn center(rect: CoreRect) -> Vec2 {
    Vec2::new(
        (rect.min.x + rect.max.x) * 0.5,
        (rect.min.y + rect.max.y) * 0.5,
    )
}

fn egui_rect(rect: CoreRect) -> egui::Rect {
    egui::Rect::from_min_max(
        egui::pos2(rect.min.x, rect.min.y),
        egui::pos2(rect.max.x, rect.max.y),
    )
}

fn core_rect_from_egui(rect: egui::Rect) -> CoreRect {
    CoreRect::from_min_max(
        Vec2::new(rect.min.x, rect.min.y),
        Vec2::new(rect.max.x, rect.max.y),
    )
}

fn approx(a: f32, b: f32) {
    assert!(
        (a - b).abs() < 1e-3,
        "float mismatch: {a} vs {b} (diff {})",
        (a - b).abs()
    );
}

fn assert_rect_matches(core: CoreRect, egui: egui::Rect) {
    approx(core.min.x, egui.min.x);
    approx(core.min.y, egui.min.y);
    approx(core.max.x, egui.max.x);
    approx(core.max.y, egui.max.y);
}

fn collect_compass_button_fills(output: &egui::FullOutput, style: &EguiStyle) -> usize {
    fn visit(shape: &egui::Shape, style: &EguiStyle, count: &mut usize) {
        match shape {
            egui::Shape::Rect(rect) => {
                if rect.fill == style.dock_compass_fill
                    || rect.fill == style.dock_compass_hover_fill
                {
                    *count += 1;
                }
            }
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    visit(shape, style, count);
                }
            }
            _ => {}
        }
    }
    let mut count = 0;
    for clipped in &output.shapes {
        visit(&clipped.shape, style, &mut count);
    }
    count
}

#[test]
fn compass_hit_geometry_matches_egui_overlay_layout_and_hits_all_buttons() {
    let (tree, left, right) = two_leaves(vec![TabId::mint()], vec![TabId::mint()]);
    let layout: Layout = project(&tree, viewport(), &style());
    let cfg = HitConfig::default();
    let egui_style = EguiStyle::default();
    assert_eq!(cfg.mode, DropOverlayMode::Compass);
    assert!(cfg.root_outer_compass);
    assert_eq!(cfg.compass_button_size, egui_style.dock_compass_size);
    assert_eq!(cfg.compass_button_spacing, egui_style.dock_compass_gap);

    // 每个叶子的 5 个罗盘按钮：互动层几何 == egui overlay 几何，且中心命中对应落点。
    for (leaf, is_left) in [(left, true), (right, false)] {
        let frame = leaf_frame(&layout, leaf).expect("leaf frame");
        let core_geometry = compass_geometry(frame, cfg.compass_metrics());
        let egui_layout = compass_layout(egui_rect(frame), &egui_style);
        for option in CompassOption::ALL {
            let rect = core_geometry.rect(option);
            assert_rect_matches(rect, egui_layout.rect(option));
            let p = center(rect);
            assert_eq!(
                egui_layout.option_at(egui::pos2(p.x, p.y)),
                Some(option),
                "egui overlay 与互动层同一按钮"
            );
            assert_eq!(
                hit_test(p, &layout, &tree, &cfg),
                Some(option.drop_target(leaf)),
                "leaf={leaf:?} left={is_left} option={option:?} point={p:?}"
            );
        }

        // 未命中任何按钮（叶子角落、远离十字罗盘）：Compass 默认回落 Float。
        let miss = Vec2::new(frame.min.x + 4.0, frame.max.y - 4.0);
        assert_eq!(
            core_geometry.option_at(miss),
            None,
            "测试点必须在罗盘按钮之外"
        );
        assert_eq!(
            hit_test(miss, &layout, &tree, &cfg),
            Some(DropTarget::Window { at: miss })
        );
    }

    // 多叶 surface 的四边外缘 4 键：几何一致且命中 RootSplit。
    let core_root =
        root_compass_geometry(viewport(), cfg.compass_metrics(), cfg.compass_outer_margin);
    let egui_root = root_compass_layout(egui_rect(viewport()), &egui_style);
    for side in [Side::Top, Side::Bottom, Side::Left, Side::Right] {
        assert_rect_matches(core_root.rect(side), egui_root.rect(side));
        let p = center(core_root.rect(side));
        assert_eq!(core_root.side_at(p), Some(side), "根外缘命中自身方向");
        assert_eq!(
            hit_test(p, &layout, &tree, &cfg),
            Some(DropTarget::RootSplit { side })
        );
    }

    // 关闭 root_outer_compass 后外缘 4 键不再命中 RootSplit。
    let disabled = HitConfig {
        root_outer_compass: false,
        ..cfg
    };
    for side in [Side::Top, Side::Bottom, Side::Left, Side::Right] {
        let p = center(core_root.rect(side));
        assert!(
            !matches!(
                hit_test(p, &layout, &tree, &disabled),
                Some(DropTarget::RootSplit { .. })
            ),
            "关闭 root_outer_compass 后 {side:?} 不应再命中 RootSplit"
        );
    }
}

#[test]
fn single_leaf_hides_root_outer_compass_in_hit_and_render() {
    let tree = Tree::new_with_leaf(vec![TabId::mint()]).expect("leaf");
    let leaf = tree.root().expect("root");
    let layout = project(&tree, viewport(), &style());
    let cfg = HitConfig::default();
    let core_root =
        root_compass_geometry(viewport(), cfg.compass_metrics(), cfg.compass_outer_margin);
    let top = center(core_root.rect(Side::Top));
    assert!(
        !matches!(
            hit_test(top, &layout, &tree, &cfg),
            Some(DropTarget::RootSplit { .. })
        ),
        "单叶必须隐藏根外缘 4 键"
    );

    // 渲染一致性：单叶 Append 目标只画 5 个叶子罗盘按钮；双叶画 5 + 4 = 9 个。
    let egui_style = EguiStyle::default();
    let make_state = |tab: TabId| DragState::DraggingTab {
        tab,
        origin: Vec2::new(10.0, 10.0),
        cursor: Vec2::new(30.0, 30.0),
        target: Some(DropTarget::Append { leaf }),
        surface_target: None,
    };
    let tick = |tree: &Tree,
                layout: &Layout,
                state: &DragState,
                hits: &HitConfig,
                tabs: &docking_egui::overlay::OverlayContext<'_>| {
        let ctx = egui::Context::default();
        let state = state.clone();
        let context = docking_egui::overlay::OverlayContext {
            hit: *hits,
            main_tree: tabs.main_tree,
            floating_trees: tabs.floating_trees,
            source_policy: tabs.source_policy,
            source_leaf: tabs.source_leaf,
            source_surface: tabs.source_surface,
            dragging_window: tabs.dragging_window,
            window_dockable: tabs.window_dockable,
            dragging_leaf: tabs.dragging_leaf,
        };
        let style_copy = egui_style.clone();
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_max(
                    egui::pos2(0.0, 0.0),
                    egui::pos2(WIDTH, HEIGHT),
                )),
                ..Default::default()
            },
            |ui| {
                let _ = tree;
                docking_egui::overlay::draw_with_context(
                    ui,
                    &state,
                    layout,
                    &style_copy,
                    Some("ghost"),
                    &context,
                );
            },
        );
        output.textures_delta.clear();
        collect_compass_button_fills(&output, &egui_style)
    };
    let tab = tree.leaf_tabs(leaf).expect("tabs")[0];
    let state = make_state(tab);
    let but_one = tick(
        &tree,
        &layout,
        &state,
        &cfg,
        &OverlayContext {
            hit: cfg,
            main_tree: Some(&tree),
            floating_trees: &[],
            source_policy: LeafDragPolicy::Free,
            source_leaf: Some(leaf),
            source_surface: None,
            dragging_window: false,
            window_dockable: true,
            dragging_leaf: false,
        },
    );
    assert_eq!(but_one, 5, "单叶只画 5 个叶子罗盘按钮");

    let (two_tree, l2, r2) = two_leaves(vec![TabId::mint()], vec![TabId::mint()]);
    let two_layout = project(&two_tree, viewport(), &style());
    let tab2 = two_tree.leaf_tabs(l2).expect("tabs")[0];
    let state2 = DragState::DraggingTab {
        tab: tab2,
        origin: Vec2::new(10.0, 10.0),
        cursor: Vec2::new(30.0, 30.0),
        target: Some(DropTarget::Append { leaf: l2 }),
        surface_target: None,
    };
    let nine = tick(
        &two_tree,
        &two_layout,
        &state2,
        &cfg,
        &OverlayContext {
            hit: cfg,
            main_tree: Some(&two_tree),
            floating_trees: &[],
            source_policy: LeafDragPolicy::Free,
            source_leaf: Some(l2),
            source_surface: None,
            dragging_window: false,
            window_dockable: true,
            dragging_leaf: false,
        },
    );
    assert_eq!(nine, 9, "双叶画 5 个叶子罗盘 + 4 个根外缘键");
    let _ = r2;
}

#[test]
fn edge_band_mode_hides_compass_and_keeps_legacy_edges() {
    let (tree, left, _right) = two_leaves(vec![TabId::mint()], vec![TabId::mint()]);
    let layout = project(&tree, viewport(), &style());
    let edge_cfg = HitConfig {
        mode: DropOverlayMode::EdgeBand,
        edge_ratio: 0.25,
        ..HitConfig::default()
    };
    let content = layout.rect_of(left).expect("content");
    let top_edge = Vec2::new(content.min.x + content.width() * 0.5, content.min.y + 1.0);
    assert_eq!(
        hit_test(top_edge, &layout, &tree, &edge_cfg),
        Some(DropTarget::SplitOf {
            leaf: left,
            side: Side::Top
        })
    );
    let mid = center(content);
    assert_eq!(
        hit_test(mid, &layout, &tree, &edge_cfg),
        Some(DropTarget::Append { leaf: left })
    );
    let outside = Vec2::new(-12.0, 40.0);
    assert_eq!(
        hit_test(outside, &layout, &tree, &edge_cfg),
        Some(DropTarget::Window { at: outside })
    );

    // EdgeBand 不画罗盘按钮。
    let style = EguiStyle::default();
    let state = DragState::DraggingTab {
        tab: tree.leaf_tabs(left).expect("tabs")[0],
        origin: Vec2::new(10.0, 10.0),
        cursor: Vec2::new(50.0, 50.0),
        target: Some(DropTarget::Append { leaf: left }),
        surface_target: None,
    };
    let ctx = egui::Context::default();
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_max(
                egui::pos2(0.0, 0.0),
                egui::pos2(WIDTH, HEIGHT),
            )),
            ..Default::default()
        },
        |ui| {
            docking_egui::overlay::draw_with_context(
                ui,
                &state,
                &layout,
                &style,
                None,
                &OverlayContext {
                    hit: edge_cfg,
                    main_tree: Some(&tree),
                    floating_trees: &[],
                    source_policy: LeafDragPolicy::Free,
                    source_leaf: Some(left),
                    source_surface: None,
                    dragging_window: false,
                    window_dockable: true,
                    dragging_leaf: false,
                },
            );
        },
    );
    output.textures_delta.clear();
    assert_eq!(
        collect_compass_button_fills(&output, &style),
        0,
        "EdgeBand 不应绘制任何罗盘按钮"
    );

    // 运行时切回 Compass：同一指针位置不再按边缘带判定。
    let compass_cfg = HitConfig {
        mode: DropOverlayMode::Compass,
        root_outer_compass: false,
        ..HitConfig::default()
    };
    let target = hit_test(top_edge, &layout, &tree, &compass_cfg);
    assert!(
        !matches!(target, Some(DropTarget::SplitOf { .. })),
        "Compass 模式下顶部边缘带坐标不应再产生 SplitOf: {target:?}"
    );
}

#[test]
fn compass_miss_is_filtered_by_source_and_target_policies() {
    let (mut tree, left, right) = two_leaves(vec![TabId::mint()], vec![TabId::mint()]);
    tree.set_leaf_policy(
        right,
        LeafPolicy::new(LeafDropPolicy::SplitOnly, LeafDragPolicy::Free),
    )
    .expect("SplitOnly");
    let layout = project(&tree, viewport(), &style());
    let cfg = HitConfig::default();
    let right_frame = leaf_frame(&layout, right).expect("frame");
    let right_center_geom = compass_geometry(right_frame, CompassMetrics::default());
    let center_point = center(right_center_geom.center);
    // SplitOnly 禁用 Append：中心按钮不命中 -> Free 源回落 Float。
    assert_eq!(
        hit_test(center_point, &layout, &tree, &cfg),
        Some(DropTarget::Window { at: center_point })
    );

    // NoFloat 源：未命中按钮时不能 Float -> None；仍可命中四向拆分与根外缘。
    let no_float = DragPolicyContext::for_leaf(LeafDragPolicy::NoFloat, left, None, false);
    let miss = Vec2::new(right_frame.min.x + 4.0, right_frame.max.y - 4.0);
    assert_eq!(
        hit_test_filtered(miss, &layout, &tree, &cfg, None, &no_float),
        None,
        "NoFloat 未命中罗盘必须取消（返回 None）"
    );
    let right_top = center(right_center_geom.top);
    assert_eq!(
        hit_test_filtered(right_top, &layout, &tree, &cfg, None, &no_float),
        Some(DropTarget::SplitOf {
            leaf: right,
            side: Side::Top
        })
    );

    // StayInLeaf 源：仅本叶并入可选；其他叶、根外缘、浮出都被取消。
    let stay = DragPolicyContext::for_leaf(LeafDragPolicy::StayInLeaf, left, None, false);
    assert_eq!(
        hit_test_filtered(right_top, &layout, &tree, &cfg, None, &stay),
        None
    );
    let left_center = center(
        compass_geometry(
            leaf_frame(&layout, left).expect("left frame"),
            CompassMetrics::default(),
        )
        .center,
    );
    assert_eq!(
        hit_test_filtered(left_center, &layout, &tree, &cfg, None, &stay),
        Some(DropTarget::Append { leaf: left })
    );
    let root_top = center(
        root_compass_geometry(viewport(), cfg.compass_metrics(), cfg.compass_outer_margin).top,
    );
    assert_eq!(
        hit_test_filtered(root_top, &layout, &tree, &cfg, None, &stay),
        None
    );

    // DenyAll 目标：Append 与 SplitOf 均不命中，根外缘仍可用。
    let mut denied_tree = tree.clone();
    denied_tree
        .set_leaf_policy(
            right,
            LeafPolicy::new(LeafDropPolicy::DenyAll, LeafDragPolicy::Free),
        )
        .expect("DenyAll");
    let denied_layout = project(&denied_tree, viewport(), &style());
    let denied_frame = leaf_frame(&denied_layout, right).expect("frame");
    let denied_geom = compass_geometry(denied_frame, CompassMetrics::default());
    let denied_center = center(denied_geom.center);
    assert_eq!(
        hit_test(denied_center, &denied_layout, &denied_tree, &cfg),
        Some(DropTarget::Window { at: denied_center })
    );
    let denied_top = center(denied_geom.top);
    assert_eq!(
        hit_test(denied_top, &denied_layout, &denied_tree, &cfg),
        Some(DropTarget::Window { at: denied_top })
    );
    assert_eq!(
        hit_test(root_top, &denied_layout, &denied_tree, &cfg),
        Some(DropTarget::RootSplit { side: Side::Top })
    );
    let _ = core_rect_from_egui(egui::Rect::from_min_size(
        egui::Pos2::ZERO,
        egui::vec2(1.0, 1.0),
    ));
}
