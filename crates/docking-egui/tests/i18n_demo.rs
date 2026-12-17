//! 多语言无头回归：
//! Demo 默认简体中文、实时切换 `ZhCn ↔ EnUs`、语言无关快照保存 / 恢复、
//! `Reset Defaults` 恢复默认语言与参数，以及全程 `validate_all().is_ok()`。

#[path = "../examples/demo.rs"]
#[allow(dead_code)]
mod demo;

use demo::{BackendKind, DemoApp};
use docking_core::{SurfaceId, Vec2};
use docking_egui::{CjkFontStatus, DockTexts, Locale, WorkArea};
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

fn all_titles(demo: &DemoApp) -> Vec<String> {
    demo.leaf_entries()
        .into_iter()
        .flat_map(|entry| entry.titles)
        .collect()
}

fn total_tab_count(demo: &DemoApp) -> usize {
    demo.leaf_entries()
        .iter()
        .map(|entry| entry.titles.len())
        .sum()
}

fn float_first_main_leaf(demo: &mut DemoApp) -> SurfaceId {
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
    match effect {
        SpaceApplyEffect::FloatingCreated { surface, .. } => surface,
        other => panic!("expected FloatingCreated, got {other:?}"),
    }
}

#[test]
fn demo_defaults_to_zh_cn_and_switches_live_between_locales() {
    let mut demo = DemoApp::new();
    assert_eq!(demo.locale(), Locale::ZhCn);
    assert_eq!(demo.style().texts, DockTexts::zh_cn());
    let zh_titles = all_titles(&demo);
    assert!(zh_titles.iter().any(|title| title == "资源管理器"));
    assert!(zh_titles.iter().any(|title| title == "大纲"));

    let ctx = egui::Context::default();
    let font_status = demo.install_cjk_fonts(&ctx);
    if cfg!(target_os = "windows") {
        assert!(
            matches!(font_status, CjkFontStatus::Installed { .. }),
            "Windows 环境应挂载系统 CJK 字体，实际: {font_status:?}"
        );
    }
    assert_eq!(demo.font_status(), Some(&font_status));

    demo.set_parameters_open(true);
    let mut output = ctx.run_ui(headless_input(), |ui| {
        demo.parameters_window(ui.ctx());
        demo.show_dock_area(ui);
    });
    output.textures_delta.clear();
    assert!(demo.space().validate_all().is_ok());

    demo.set_locale(Locale::EnUs);
    assert_eq!(demo.locale(), Locale::EnUs);
    assert_eq!(demo.style().texts, DockTexts::en_us());
    assert!(demo.status().contains("English"));
    let en_titles = all_titles(&demo);
    assert!(en_titles.iter().any(|title| title == "Explorer"));
    assert!(en_titles.iter().any(|title| title == "Outline"));

    let mut output = ctx.run_ui(headless_input(), |ui| {
        demo.parameters_window(ui.ctx());
        demo.show_dock_area(ui);
    });
    output.textures_delta.clear();
    assert!(demo.space().validate_all().is_ok());

    demo.set_locale(Locale::ZhCn);
    assert_eq!(demo.style().texts, DockTexts::zh_cn());
    assert_eq!(all_titles(&demo), zh_titles);
    assert!(demo.space().validate_all().is_ok());
}

fn collect_texts(output: &egui::FullOutput, out: &mut Vec<String>) {
    fn visit(shape: &egui::Shape, out: &mut Vec<String>) {
        match shape {
            egui::Shape::Text(text) => out.push(text.galley.text().to_owned()),
            egui::Shape::Vec(shapes) => {
                for shape in shapes {
                    visit(shape, out);
                }
            }
            _ => {}
        }
    }
    for clipped in &output.shapes {
        visit(&clipped.shape, out);
    }
}

fn parameter_frame_texts(ctx: &egui::Context, demo: &mut DemoApp, input: egui::RawInput) -> String {
    let mut output = ctx.run_ui(input, |ui| {
        demo.parameters_window(ui.ctx());
    });
    let mut texts = Vec::new();
    collect_texts(&output, &mut texts);
    output.textures_delta.clear();
    texts.join("\n")
}

fn collect_all_parameter_texts(demo: &mut DemoApp, ctx: &egui::Context) -> String {
    let base = || egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(900.0, 800.0),
        )),
        ..Default::default()
    };
    // 预热一帧让窗口获得尺寸，再滚动 ScrollArea 收集所有分组与配色标签。
    let mut joined = parameter_frame_texts(ctx, demo, base());
    for _ in 0..24 {
        let input = egui::RawInput {
            events: vec![
                egui::Event::PointerMoved(egui::pos2(180.0, 220.0)),
                egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, -120.0),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Unknown,
                    modifiers: egui::Modifiers::default(),
                },
            ],
            ..base()
        };
        joined.push('\n');
        joined.push_str(&parameter_frame_texts(ctx, demo, input));
    }
    joined
}

#[test]
fn parameters_labels_switch_between_chinese_and_english() {
    let mut demo = DemoApp::new();
    demo.set_parameters_open(true);
    let ctx = egui::Context::default();
    let zh_joined = collect_all_parameter_texts(&mut demo, &ctx);
    let zh_labels = [
        "边缘带比例",
        "横向起拖阈值",
        "浮窗标题栏高度",
        "浮窗最小尺寸",
        "浮窗圆角",
        "分隔条厚度",
        "分隔条抓取扩展",
        "叶子最小尺寸",
        "标签条高度",
        "整叶手柄最小宽度",
        "关闭按钮尺寸",
        "标题字号",
        "拖拽幽灵尺寸",
        "内容区背景",
        "罗盘按钮背景",
        "浮窗边框",
    ];
    let zh_missing: Vec<&str> = zh_labels
        .into_iter()
        .filter(|label| !zh_joined.contains(label))
        .collect();
    assert!(
        zh_missing.is_empty(),
        "中文参数窗口缺少标签: {zh_missing:?}"
    );

    demo.set_locale(Locale::EnUs);
    let en_ctx = egui::Context::default();
    let en_joined = collect_all_parameter_texts(&mut demo, &en_ctx);
    let en_labels = [
        "edge_ratio",
        "drag_threshold_x",
        "window_title_height",
        "window_min_size",
        "window_corner_radius",
        "separator",
        "separator_grab_margin",
        "min_leaf",
        "tab_bar_height",
        "leaf_drag_handle_min_width",
        "close_button_size",
        "font_size",
        "ghost_size",
        "content_fill",
        "dock_compass_fill",
        "window_border",
    ];
    let en_missing: Vec<&str> = en_labels
        .into_iter()
        .filter(|label| !en_joined.contains(label))
        .collect();
    assert!(
        en_missing.is_empty(),
        "英文参数窗口缺少标签: {en_missing:?}"
    );
    assert!(
        !zh_joined.contains("edge_ratio") && !zh_joined.contains("content_fill"),
        "中文参数窗口不应残留英文滑块/配色标签"
    );
    assert!(
        !en_joined.contains("边缘带比例") && !en_joined.contains("内容区背景"),
        "英文参数窗口不应残留中文标签"
    );
}

#[test]
fn snapshot_flow_is_locale_independent_and_reset_restores_zh_defaults() {
    let area = work_area();
    let mut demo = DemoApp::new();
    let _floating = float_first_main_leaf(&mut demo);
    assert!(demo.space().validate_all().is_ok());
    let tabs_before = total_tab_count(&demo);

    demo.save_snapshot();
    let saved = demo
        .saved_snapshot()
        .expect("snapshot should be saved")
        .to_owned();
    for key in ["explorer", "outline", "editor", "console"] {
        assert!(saved.contains(key), "快照应使用稳定 TabKey {key}: {saved}");
    }
    for zh_title in ["资源管理器", "编辑器"] {
        assert!(
            !saved.contains(zh_title),
            "快照不应写入本地化标题 {zh_title}"
        );
    }

    demo.set_locale(Locale::EnUs);
    demo.restore_snapshot(area);
    assert!(demo.space().validate_all().is_ok());
    assert_eq!(total_tab_count(&demo), tabs_before);
    assert!(all_titles(&demo).iter().any(|title| title == "Explorer"));
    assert!(demo
        .leaf_entries()
        .iter()
        .any(|entry| entry.label.contains("Floating")));

    // 切回中文后再次恢复，快照仍完全兼容且不丢 tab。
    demo.set_locale(Locale::ZhCn);
    demo.restore_snapshot(area);
    assert!(demo.space().validate_all().is_ok());
    assert_eq!(total_tab_count(&demo), tabs_before);
    assert!(all_titles(&demo).iter().any(|title| title == "资源管理器"));

    // 修改语言与参数后 Reset Defaults：恢复简体中文 + 默认参数。
    demo.set_locale(Locale::EnUs);
    {
        let params = demo.parameters_mut();
        params.backend = BackendKind::InViewportWindow;
        params.allow_outside_main = false;
        params.overlay_mode = DropOverlayMode::EdgeBand;
        params.style.separator = 18.0;
    }
    demo.apply_parameters();
    assert_eq!(demo.locale(), Locale::EnUs);

    demo.reset_defaults(area);
    assert_eq!(demo.locale(), Locale::ZhCn);
    assert_eq!(demo.style().texts, DockTexts::zh_cn());
    assert_eq!(demo.parameters().backend, BackendKind::NativeViewports);
    assert!(demo.parameters().allow_outside_main);
    assert_eq!(demo.parameters().overlay_mode, DropOverlayMode::Compass);
    assert_eq!(demo.style().separator, 6.0);
    assert!(demo.host_allow_outside_main());
    assert!(all_titles(&demo).iter().any(|title| title == "资源管理器"));
    assert!(demo.space().validate_all().is_ok());

    let ctx = egui::Context::default();
    demo.set_parameters_open(true);
    let mut output = ctx.run_ui(headless_input(), |ui| {
        demo.parameters_window(ui.ctx());
        demo.show_dock_area(ui);
    });
    output.textures_delta.clear();
    assert!(demo.space().validate_all().is_ok());
}

const LEGACY_BACKEND_TERMS: [&str; 4] = [
    "原生多视口",
    "Native Viewports",
    "原生子视口",
    "Native child viewports",
];

fn assert_no_legacy_backend_terms(texts: &str, context: &str) {
    for legacy in LEGACY_BACKEND_TERMS {
        assert!(
            !texts.contains(legacy),
            "{context} 不应再出现旧称 {legacy:?}:\n{texts}"
        );
    }
}

#[test]
fn backend_copy_points_to_egui_builtin_multi_viewport_in_both_locales() {
    assert_eq!(
        BackendKind::NativeViewports.label_for(Locale::ZhCn),
        "egui 多窗口"
    );
    assert_eq!(
        BackendKind::NativeViewports.label_for(Locale::EnUs),
        "egui Multi-Window"
    );
    assert_eq!(
        BackendKind::InViewportWindow.label_for(Locale::ZhCn),
        "单窗口内嵌"
    );
    assert_eq!(
        BackendKind::InViewportWindow.label_for(Locale::EnUs),
        "Single-Window Embedded"
    );

    let mut demo = DemoApp::new();
    demo.set_parameters_open(true);

    // 默认中文 + egui 多窗口：无头环境走回退说明，不再出现旧称。
    let ctx = egui::Context::default();
    let zh_multi = collect_all_parameter_texts(&mut demo, &ctx);
    for expected in [
        "egui 多窗口",
        "单窗口内嵌",
        "已请求 egui 内置 multi-viewport；嵌入 / 无头环境不支持独立窗口，已回退为在当前窗口内用 egui::Window 绘制。",
        "允许浮窗位于主窗口外",
    ] {
        assert!(
            zh_multi.contains(expected),
            "中文参数窗口缺少文案 {expected:?}:\n{zh_multi}"
        );
    }
    assert!(
        !zh_multi.contains("原生"),
        "中文参数窗口仍残留“原生”字样:\n{zh_multi}"
    );
    assert_no_legacy_backend_terms(&zh_multi, "中文参数窗口");

    // 切到单窗口内嵌：显示 egui 单窗口模式与忽略 allow_outside_main 提示。
    demo.set_backend(BackendKind::InViewportWindow, work_area());
    let ctx_zh_single = egui::Context::default();
    let zh_single = collect_all_parameter_texts(&mut demo, &ctx_zh_single);
    for expected in [
        "单窗口内嵌",
        "egui 单窗口模式：浮窗用 egui::Window 在当前窗口内绘制（始终夹取在 WorkArea 内）。",
        "单窗口后端会忽略“允许浮窗位于主窗口外”，始终夹取在 WorkArea 内。",
    ] {
        assert!(
            zh_single.contains(expected),
            "中文单窗口参数窗口缺少文案 {expected:?}:\n{zh_single}"
        );
    }
    assert_no_legacy_backend_terms(&zh_single, "中文单窗口参数窗口");

    // 切英文后同一后端显示英文说明。
    demo.set_locale(Locale::EnUs);
    let ctx_en_single = egui::Context::default();
    let en_single = collect_all_parameter_texts(&mut demo, &ctx_en_single);
    for expected in [
        "Single-Window Embedded",
        "egui single-window mode: floating panels are drawn inside the current window via egui::Window (always clamped to WorkArea).",
        "Single-window backend ignores Allow Outside Main Window and always clamps inside WorkArea.",
    ] {
        assert!(
            en_single.contains(expected),
            "英文单窗口参数窗口缺少文案 {expected:?}:\n{en_single}"
        );
    }
    assert_no_legacy_backend_terms(&en_single, "英文单窗口参数窗口");

    // 切回 egui 多窗口：英文标签与回退说明同步。
    demo.set_backend(BackendKind::NativeViewports, work_area());
    let ctx_en_multi = egui::Context::default();
    let en_multi = collect_all_parameter_texts(&mut demo, &ctx_en_multi);
    for expected in [
        "egui Multi-Window",
        "egui built-in multi-viewport requested; embedded/headless contexts fall back to drawing inside the current window via egui::Window.",
    ] {
        assert!(
            en_multi.contains(expected),
            "英文参数窗口缺少文案 {expected:?}:\n{en_multi}"
        );
    }
    assert!(
        !en_multi.contains("Native"),
        "英文参数窗口仍残留 Native 字样:\n{en_multi}"
    );
    assert_no_legacy_backend_terms(&en_multi, "英文参数窗口");
}

#[test]
fn active_multi_viewport_and_reset_defaults_copy_stay_consistent() {
    // 非嵌入 egui 上下文（eframe 桌面默认）走 multi-viewport 激活说明。
    let ctx = egui::Context::default();
    ctx.set_embed_viewports(false);
    let area = work_area();
    let mut demo = DemoApp::new();
    demo.set_parameters_open(true);
    let mut output = ctx.run_ui(headless_input(), |ui| {
        demo.show_dock_area(ui);
    });
    output.textures_delta.clear();

    // `show_dock_area` 已把支持 multi-viewport 的上下文绑定到宿主，后续参数窗走激活分支。
    let zh_active = collect_all_parameter_texts(&mut demo, &ctx);
    assert!(
        zh_active.contains("已启用 egui 内置 multi-viewport：浮窗由 eframe 渲染为独立系统窗口。"),
        "激活分支缺少中文说明:\n{zh_active}"
    );
    assert_no_legacy_backend_terms(&zh_active, "中文激活分支");

    demo.set_locale(Locale::EnUs);
    let en_active = collect_all_parameter_texts(&mut demo, &egui::Context::default());
    assert!(
        en_active.contains(
            "egui built-in multi-viewport active: floating panels are rendered as separate OS windows by eframe."
        ),
        "激活分支缺少英文说明:\n{en_active}"
    );
    assert_no_legacy_backend_terms(&en_active, "英文激活分支");

    // Reset Defaults 恢复中文默认状态消息与新口径，不残留旧称。
    demo.set_backend(BackendKind::InViewportWindow, area);
    demo.parameters_mut().allow_outside_main = false;
    demo.apply_parameters();
    assert_eq!(demo.locale(), Locale::EnUs);
    demo.reset_defaults(area);
    assert_eq!(demo.locale(), Locale::ZhCn);
    assert_eq!(demo.parameters().backend, BackendKind::NativeViewports);
    assert_eq!(
        demo.status(),
        "已恢复默认：罗盘、egui 多窗口、允许浮窗位于主窗口外 = true、简体中文"
    );
    assert_no_legacy_backend_terms(demo.status(), "Reset Defaults 状态消息");

    let zh_after_reset = collect_all_parameter_texts(&mut demo, &egui::Context::default());
    for expected in [
        "egui 多窗口",
        "单窗口内嵌",
        "已请求 egui 内置 multi-viewport；嵌入 / 无头环境不支持独立窗口，已回退为在当前窗口内用 egui::Window 绘制。",
    ] {
        assert!(
            zh_after_reset.contains(expected),
            "Reset Defaults 后参数窗口缺少文案 {expected:?}:\n{zh_after_reset}"
        );
    }
    assert_no_legacy_backend_terms(&zh_after_reset, "Reset Defaults 后参数窗口");
}
