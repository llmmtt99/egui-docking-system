//! Stage 3 demo 参数窗口无头回归：
//! 默认参数（Native Viewports + Allow Outside Main Window）、参数实时联动到
//! `Interaction` / `EguiStyle` / `PlatformHost`、逐叶 `LeafPolicy` 动态列表与
//! 受限提示、`Reset Defaults` 一键恢复，以及参数窗口 / docking 区域无头渲染不 panic。

#[path = "../examples/demo.rs"]
#[allow(dead_code)]
mod demo;

use demo::{
    format_work_area, global_work_area_from_ctx, policy_hints, BackendKind, DemoApp,
    DemoParameters, LeafKey,
};
use docking_core::{
    ClosePolicy, LeafDragPolicy, LeafDropPolicy, LeafPolicy, NodeId, SurfaceId, Vec2,
};
use docking_egui::{DockTexts, EguiStyle, Locale, WorkArea};
use docking_interaction::{apply_space_command, DropOverlayMode, SpaceApplyEffect, SpaceCommand};

fn work_area() -> WorkArea {
    WorkArea::from_origin_size(Vec2::ZERO, Vec2::new(900.0, 600.0))
}

fn headless_input() -> egui::RawInput {
    egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(900.0, 600.0),
        )),
        ..Default::default()
    }
}

fn float_first_main_leaf(demo: &mut DemoApp) -> (SurfaceId, NodeId) {
    let leaf = demo
        .space()
        .main()
        .iter_leaves()
        .next()
        .map(|(id, _)| id)
        .expect("main tree has a leaf");
    let effect = apply_space_command(
        demo.space_mut(),
        SpaceCommand::FloatLeaf {
            leaf,
            at: Vec2::new(120.0, 80.0),
            size: Vec2::new(360.0, 240.0),
        },
    )
    .expect("float leaf succeeds");
    let surface = match effect {
        SpaceApplyEffect::FloatingCreated { surface, .. } => surface,
        other => panic!("expected FloatingCreated, got {other:?}"),
    };
    let floating_leaf = demo
        .space()
        .floating(surface)
        .expect("floating surface exists")
        .tree()
        .iter_leaves()
        .next()
        .map(|(id, _)| id)
        .expect("floating tree has a leaf");
    (surface, floating_leaf)
}

#[test]
fn demo_defaults_match_stage3_spec() {
    let demo = DemoApp::new();
    let params = demo.parameters();

    assert_eq!(params.backend, BackendKind::NativeViewports);
    assert!(params.allow_outside_main);
    assert_eq!(params.overlay_mode, DropOverlayMode::Compass);
    assert!(params.root_outer_compass);
    assert_eq!(params.close_policy, ClosePolicy::Hide);
    assert_eq!(params.locale, Locale::ZhCn);
    assert_eq!(
        params.style,
        EguiStyle {
            texts: DockTexts::zh_cn(),
            ..EguiStyle::default()
        }
    );
    assert_eq!(params.viewer_min_size, Vec2::new(140.0, 100.0));

    assert!(demo.host_allow_outside_main());
    let config = demo.interaction().config();
    assert_eq!(config.hit.mode, DropOverlayMode::Compass);
    assert!(config.hit.root_outer_compass);
    assert!((config.hit.edge_ratio - 0.25).abs() < 1e-4);
    assert_eq!(config.hit.compass_button_size, 22.0);
    assert_eq!(config.hit.compass_button_spacing, 4.0);
    assert_eq!(config.interaction.drag_threshold_x, 6.0);
    assert_eq!(config.interaction.drag_threshold_y, 6.0);
    assert!(demo.space().validate_all().is_ok());
}

#[test]
fn parameters_apply_live_without_panic_and_keep_validate_all_green() {
    let mut demo = DemoApp::new();
    {
        let params = demo.parameters_mut();
        params.overlay_mode = DropOverlayMode::EdgeBand;
        params.root_outer_compass = false;
        params.edge_ratio = 0.42;
        params.drag_threshold_x = 11.0;
        params.drag_threshold_y = 17.0;
        params.allow_outside_main = false;
        params.style.dock_compass_size = 36.0;
        params.style.dock_compass_gap = 9.0;

        params.style.separator = 10.0;
        params.style.separator_grab_margin = 4.0;
        params.style.min_leaf = Vec2::new(150.0, 110.0);
        params.style.tab_bar_height = 32.0;
        params.style.tab_padding = 12.0;
        params.style.tab_min_width = 70.0;
        params.style.tab_max_width = 200.0;
        params.style.close_button_size = 14.0;
        params.style.close_button_gap = 8.0;
        params.style.close_button_stroke = 2.0;
        params.style.font_size = 15.0;
        params.style.tab_corner_radius = 5.0;
        params.style.preview_stroke = 3.0;
        params.style.ghost_size = Vec2::new(300.0, 200.0);
        params.style.window_title_height = 30.0;
        params.style.window_min_size = Vec2::new(200.0, 150.0);
        params.style.window_corner_radius = 8.0;
        params.style.content_fill = egui::Color32::from_rgb(1, 2, 3);
        params.style.tab_active_fill = egui::Color32::from_rgb(4, 5, 6);
        params.style.separator_fill = egui::Color32::from_rgb(7, 8, 9);
        params.style.drop_preview_outline = egui::Color32::from_rgb(10, 11, 12);
        params.viewer_min_size = Vec2::new(180.0, 120.0);
    }
    demo.apply_parameters();

    let config = demo.interaction().config();
    assert_eq!(config.hit.mode, DropOverlayMode::EdgeBand);
    assert!(!config.hit.root_outer_compass);
    assert!((config.hit.edge_ratio - 0.42).abs() < 1e-4);
    assert_eq!(config.hit.compass_button_size, 36.0);
    assert_eq!(config.hit.compass_button_spacing, 9.0);
    assert_eq!(config.interaction.drag_threshold_x, 11.0);
    assert_eq!(config.interaction.drag_threshold_y, 17.0);
    assert!(!demo.host_allow_outside_main());

    let style = demo.style();
    assert_eq!(style.separator, 10.0);
    assert_eq!(style.separator_grab_margin, 4.0);
    assert_eq!(style.min_leaf, Vec2::new(150.0, 110.0));
    assert_eq!(style.tab_bar_height, 32.0);
    assert_eq!(style.tab_padding, 12.0);
    assert_eq!(style.tab_min_width, 70.0);
    assert_eq!(style.tab_max_width, 200.0);
    assert_eq!(style.close_button_size, 14.0);
    assert_eq!(style.close_button_gap, 8.0);
    assert_eq!(style.close_button_stroke, 2.0);
    assert_eq!(style.font_size, 15.0);
    assert_eq!(style.tab_corner_radius, 5.0);
    assert_eq!(style.preview_stroke, 3.0);
    assert_eq!(style.ghost_size, Vec2::new(300.0, 200.0));
    assert_eq!(style.window_title_height, 30.0);
    assert_eq!(style.window_min_size, Vec2::new(200.0, 150.0));
    assert_eq!(style.window_corner_radius, 8.0);
    assert_eq!(style.content_fill, egui::Color32::from_rgb(1, 2, 3));
    assert_eq!(demo.parameters().viewer_min_size, Vec2::new(180.0, 120.0));

    // 实时参数进入无头渲染帧：参数窗口（全部可折叠分组）与 dock 区域都不得 panic。
    demo.set_parameters_open(true);
    let ctx = egui::Context::default();
    let mut output = ctx.run_ui(headless_input(), |ui| {
        demo.parameters_window(ui.ctx());
        demo.show_dock_area(ui);
    });
    output.textures_delta.clear();
    assert!(demo.parameters_open());
    assert!(demo.space().validate_all().is_ok());

    // 后端实时切换 + allow-outside 开关联动（In-Viewport 固定夹取，Native 恢复参数值）。
    demo.parameters_mut().allow_outside_main = true;
    demo.apply_parameters();
    assert!(demo.host_allow_outside_main());
    demo.set_backend(BackendKind::InViewportWindow, work_area());
    assert_eq!(demo.parameters().backend, BackendKind::InViewportWindow);
    assert!(!demo.host_allow_outside_main());
    demo.set_backend(BackendKind::NativeViewports, work_area());
    assert_eq!(demo.parameters().backend, BackendKind::NativeViewports);
    assert!(demo.host_allow_outside_main());

    let mut output = ctx.run_ui(headless_input(), |ui| {
        demo.show_dock_area(ui);
    });
    output.textures_delta.clear();
    assert!(demo.space().validate_all().is_ok());
}

#[test]
fn leaf_policy_ui_lists_all_surfaces_and_updates_live() {
    let mut demo = DemoApp::new();
    let (surface, floating_leaf) = float_first_main_leaf(&mut demo);

    let entries = demo.leaf_entries();
    assert_eq!(entries.len(), 3, "2 main leaves + 1 floating leaf");
    let main_entry = entries
        .iter()
        .find(|entry| entry.key.surface.is_none())
        .expect("main leaf entry");
    assert_eq!(main_entry.surface, "Main");
    assert!(!main_entry.titles.is_empty());
    assert!(main_entry.label.contains("主界面"));
    let (main_key, main_title) = (main_entry.key, main_entry.titles[0].clone());

    let floating_entry = entries
        .iter()
        .find(|entry| {
            entry.key
                == LeafKey {
                    surface: Some(surface),
                    leaf: floating_leaf,
                }
        })
        .expect("floating leaf entry");
    assert!(floating_entry.label.contains("浮窗"));
    assert!(floating_entry
        .titles
        .iter()
        .any(|title| title == "资源管理器" || title == "大纲"));
    assert!(entries
        .iter()
        .all(|entry| entry.policy == LeafPolicy::default()));

    // 遍历全部 accept_drop × tab_drag 组合：每种受限组合都有非空提示且默认无限制提示明确。
    let drops = [
        LeafDropPolicy::AllowAll,
        LeafDropPolicy::SplitOnly,
        LeafDropPolicy::DenyAll,
    ];
    let drags = [
        LeafDragPolicy::Free,
        LeafDragPolicy::NoFloat,
        LeafDragPolicy::StayInLeaf,
        LeafDragPolicy::Locked,
    ];
    for drop in drops {
        for drag in drags {
            let policy = LeafPolicy::new(drop, drag);
            let hints = policy_hints(policy);
            assert!(!hints.is_empty());
            if policy == LeafPolicy::default() {
                assert!(hints[0].contains("No restrictions"));
            } else {
                assert!(!hints.iter().any(|hint| hint.contains("No restrictions")));
            }
        }
    }

    // 实时修改主叶策略：revision +1、validate_all 仍绿、列表回读一致。
    let before_revision = demo.space().main().revision();
    let restricted = LeafPolicy::new(LeafDropPolicy::SplitOnly, LeafDragPolicy::NoFloat);
    demo.set_leaf_policy_for(
        LeafKey {
            surface: None,
            leaf: main_key.leaf,
        },
        restricted,
    )
    .expect("set main leaf policy");
    assert_eq!(
        demo.space().leaf_policy(None, main_key.leaf),
        Some(restricted)
    );
    assert_eq!(demo.space().main().revision(), before_revision + 1);
    assert!(demo.space().validate_all().is_ok());
    let refreshed = demo.leaf_entries();
    let updated_main = refreshed
        .iter()
        .find(|entry| entry.key.surface.is_none())
        .expect("main entry after update");
    assert_eq!(updated_main.policy, restricted);
    let main_hints = policy_hints(restricted);
    assert!(main_hints.iter().any(|hint| hint.contains("split")));
    assert!(main_hints.iter().any(|hint| hint.contains("float")));
    assert!(main_title == main_entry.titles[0]);

    // 实时修改浮窗叶策略（DenyAll + Locked），并在参数窗口无头渲染中覆盖动态列表路径。
    let locked = LeafPolicy::new(LeafDropPolicy::DenyAll, LeafDragPolicy::Locked);
    let floating_key = LeafKey {
        surface: Some(surface),
        leaf: floating_leaf,
    };
    demo.set_leaf_policy_for(floating_key, locked)
        .expect("set floating leaf policy");
    assert_eq!(
        demo.space().leaf_policy(Some(surface), floating_leaf),
        Some(locked)
    );
    assert!(demo.space().validate_all().is_ok());

    demo.set_parameters_open(true);
    let ctx = egui::Context::default();
    let mut output = ctx.run_ui(headless_input(), |ui| {
        demo.parameters_window(ui.ctx());
    });
    output.textures_delta.clear();
    assert!(demo.space().validate_all().is_ok());
}

#[test]
fn reset_defaults_restores_native_backend_and_all_parameters() {
    let area = work_area();
    let mut demo = DemoApp::new();
    let (surface, floating_leaf) = float_first_main_leaf(&mut demo);
    let main_leaf = demo
        .space()
        .main()
        .iter_leaves()
        .next()
        .map(|(id, _)| id)
        .expect("main leaf");

    {
        let params = demo.parameters_mut();
        params.backend = BackendKind::InViewportWindow;
        params.allow_outside_main = false;
        params.overlay_mode = DropOverlayMode::EdgeBand;
        params.root_outer_compass = false;
        params.style.separator = 18.0;
        params.style.font_size = 20.0;
        params.viewer_min_size = Vec2::new(300.0, 200.0);
        params.close_policy = ClosePolicy::Detach;
    }
    demo.set_backend(BackendKind::InViewportWindow, area);
    demo.apply_parameters();
    demo.set_close_policy(ClosePolicy::Detach);
    demo.set_leaf_policy_for(
        LeafKey {
            surface: None,
            leaf: main_leaf,
        },
        LeafPolicy::new(LeafDropPolicy::DenyAll, LeafDragPolicy::Locked),
    )
    .expect("set main policy");
    demo.set_leaf_policy_for(
        LeafKey {
            surface: Some(surface),
            leaf: floating_leaf,
        },
        LeafPolicy::new(LeafDropPolicy::SplitOnly, LeafDragPolicy::StayInLeaf),
    )
    .expect("set floating policy");

    demo.reset_defaults(area);

    assert_eq!(demo.parameters(), &DemoParameters::default());
    assert_eq!(demo.parameters().backend, BackendKind::NativeViewports);
    assert!(demo.parameters().allow_outside_main);
    assert_eq!(demo.parameters().locale, Locale::ZhCn);
    assert_eq!(
        demo.parameters().style,
        EguiStyle {
            texts: DockTexts::zh_cn(),
            ..EguiStyle::default()
        }
    );
    assert_eq!(demo.parameters().viewer_min_size, Vec2::new(140.0, 100.0));
    assert!(demo.host_allow_outside_main());
    let config = demo.interaction().config();
    assert_eq!(config.hit.mode, DropOverlayMode::Compass);
    assert!(config.hit.root_outer_compass);
    assert_eq!(config.interaction.drag_threshold_x, 6.0);
    assert_eq!(
        demo.space().leaf_policy(None, main_leaf),
        Some(LeafPolicy::default())
    );
    assert_eq!(
        demo.space().leaf_policy(Some(surface), floating_leaf),
        Some(LeafPolicy::default())
    );
    assert_eq!(
        demo.space()
            .floating(surface)
            .expect("floating still exists")
            .window()
            .close_policy,
        ClosePolicy::Hide
    );
    assert!(demo.space().validate_all().is_ok());
}

#[test]
fn work_area_helpers_expose_local_and_global_rects() {
    let local = DemoApp::work_area_from_rect(egui::Rect::from_min_size(
        egui::pos2(10.0, 20.0),
        egui::vec2(640.0, 480.0),
    ));
    assert_eq!(local.min, Vec2::new(10.0, 20.0));
    assert_eq!(local.size(), Vec2::new(640.0, 480.0));
    let text = format_work_area(local);
    assert!(text.contains("min (10.0, 20.0)"));
    assert!(text.contains("640.0 x 480.0"));

    let ctx = egui::Context::default();
    if let Some(global) = global_work_area_from_ctx(&ctx) {
        assert!(global.width() >= 0.0);
        assert!(global.height() >= 0.0);
    }
}
