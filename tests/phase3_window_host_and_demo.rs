//! Stage 4 独立 QA：`WindowHost` 纯协议无 egui 依赖边界验证、
//! `WorkArea` / DPI / 双后端工作区语义，以及 Demo「可调参数与限制」窗口无头冒烟。

#[path = "../crates/docking-egui/examples/demo.rs"]
#[allow(dead_code)]
mod demo;

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

use demo::{BackendKind, DemoApp, DemoParameters, LeafKey};
use docking_core::{
    ClosePolicy, DockSpace, LeafDragPolicy, LeafDropPolicy, LeafPolicy, TabId, Tree, Vec2,
};
use docking_egui::{
    DockTexts, EguiStyle, InViewportWindowHost, Locale, NativeViewportHost, PlatformHost,
    PlatformWindowRecord, WorkArea,
};
use docking_interaction::platform::{FloatingWindowSpec, ViewportMetrics, WindowHost};
use docking_interaction::{apply_space_command, DropOverlayMode, SpaceApplyEffect, SpaceCommand};

fn repo_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("tests crate sits inside repo root")
        .to_path_buf()
}

fn read_repo(relative: &str) -> String {
    fs::read_to_string(repo_root().join(relative))
        .unwrap_or_else(|e| panic!("read {relative}: {e}"))
}

fn dependency_lines(manifest: &str, section: &str) -> Vec<String> {
    let mut in_section = false;
    let mut out = Vec::new();
    for raw in manifest.lines() {
        let line = raw.trim();
        if line.starts_with('[') {
            in_section = line == format!("[{section}]");
            continue;
        }
        if in_section && !line.is_empty() && !line.starts_with('#') {
            out.push(line.to_owned());
        }
    }
    out
}

fn section(manifest: &str, name: &str) -> String {
    let header = format!("[{name}]");
    let mut in_section = false;
    let mut out = String::new();
    for raw in manifest.lines() {
        let line = raw.trim();
        if line.starts_with('[') {
            in_section = line == header;
            continue;
        }
        if in_section {
            out.push_str(raw);
            out.push('\n');
        }
    }
    out
}

#[test]
fn crate_dependency_boundaries_keep_window_protocol_egui_free() {
    // docking-core 默认零依赖：所有列出的依赖都是 optional。
    let core_manifest = read_repo("crates/docking-core/Cargo.toml");
    let core_deps = dependency_lines(&core_manifest, "dependencies");
    assert!(
        !core_deps.is_empty(),
        "serde 可选依赖应存在（用于验证 optional 语义）"
    );
    for line in &core_deps {
        assert!(
            line.contains("optional = true"),
            "docking-core 默认必须零依赖，发现非可选依赖: {line}"
        );
    }
    for table in ["dependencies", "dev-dependencies", "build-dependencies"] {
        let core_table = dependency_lines(&core_manifest, table);
        assert!(
            core_table.iter().all(|line| !line.contains("egui")),
            "docking-core 的 [{table}] 不应出现 egui 依赖: {core_table:?}"
        );
    }

    // docking-interaction 只依赖 docking-core，且源码不引用 egui。
    let interaction_manifest = read_repo("crates/docking-interaction/Cargo.toml");
    let interaction_deps = dependency_lines(&interaction_manifest, "dependencies");
    assert_eq!(
        interaction_deps.len(),
        1,
        "docking-interaction 正式依赖只能有 docking-core: {interaction_deps:?}"
    );
    assert!(
        interaction_deps[0].starts_with("docking-core"),
        "unexpected dependency: {}",
        interaction_deps[0]
    );
    for table in ["dependencies", "dev-dependencies", "build-dependencies"] {
        let interaction_table = dependency_lines(&interaction_manifest, table);
        assert!(
            interaction_table.iter().all(|line| !line.contains("egui")),
            "docking-interaction 的 [{table}] 不应出现 egui 依赖: {interaction_table:?}"
        );
        assert!(
            interaction_table
                .iter()
                .all(|line| !line.contains("eframe")),
            "docking-interaction 的 [{table}] 不应出现 eframe 依赖: {interaction_table:?}"
        );
    }
    let src_dir = repo_root().join("crates/docking-interaction/src");
    let mut source_files = 0usize;
    for entry in fs::read_dir(&src_dir).expect("read interaction src") {
        let entry = entry.expect("dir entry");
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("rs") {
            continue;
        }
        source_files += 1;
        let source = fs::read_to_string(&path).expect("read source");
        for needle in ["use egui", "egui::", "extern crate egui"] {
            assert!(
                !source.contains(needle),
                "{} 不应引用 egui（发现 `{needle}`）",
                path.display()
            );
        }
    }
    assert!(source_files >= 8, "应扫描到 docking-interaction 全部源码");

    // docking-egui 正式依赖不含 eframe；eframe 仅允许出现在 dev-dependencies。
    let egui_manifest = read_repo("crates/docking-egui/Cargo.toml");
    let egui_deps = dependency_lines(&egui_manifest, "dependencies");
    let egui_dev_deps = dependency_lines(&egui_manifest, "dev-dependencies");
    assert!(
        egui_deps.iter().any(|line| line.starts_with("egui ")),
        "docking-egui 应依赖 egui: {egui_deps:?}"
    );
    assert!(
        egui_deps
            .iter()
            .any(|line| line.starts_with("docking-interaction")),
        "docking-egui 应依赖 docking-interaction"
    );
    assert!(
        egui_deps.iter().all(|line| !line.starts_with("eframe")),
        "docking-egui 正式依赖不得包含 eframe: {egui_deps:?}"
    );
    assert!(
        egui_dev_deps.iter().any(|line| line.starts_with("eframe")),
        "示例所需的 eframe 必须只在 dev-dependencies: {egui_dev_deps:?}"
    );
    let build_dep = section(&egui_manifest, "build-dependencies");
    assert_eq!(
        build_dep.trim(),
        "",
        "docking-egui 不应偷偷通过 build-dependencies 引入 eframe"
    );

    // docking-interaction 的 platform 模块只导出纯协议（编译期验证可独立实现 WindowHost）。
    fn assert_object_safe<T: WindowHost + ?Sized>() {}
    assert_object_safe::<dyn WindowHost>();
}

struct PureHost {
    metrics: ViewportMetrics,
    work_area: WorkArea,
    allow_outside: bool,
    records: HashMap<u32, PlatformWindowRecord>,
    order: Vec<u32>,
    focused: Option<u32>,
    close_requests: Vec<u32>,
}

impl WindowHost for PureHost {
    fn viewport_metrics(&self) -> ViewportMetrics {
        self.metrics
    }

    fn work_area(&self) -> WorkArea {
        self.work_area
    }

    fn allow_outside_main(&self) -> bool {
        self.allow_outside
    }

    fn set_allow_outside_main(&mut self, allow: bool) {
        self.allow_outside = allow;
    }

    fn ensure(&mut self, spec: &FloatingWindowSpec) {
        let (pos, size) = self.clamp_geometry(spec.pos, spec.size);
        let id = spec.surface.index();
        let record = self
            .records
            .entry(id)
            .or_insert_with(|| PlatformWindowRecord {
                title: spec.title.clone(),
                pos,
                size,
                visible: true,
            });
        record.title = spec.title.clone();
        record.pos = pos;
        record.size = size;
        record.visible = true;
    }

    fn set_geometry(&mut self, surface: docking_core::SurfaceId, pos: Vec2, size: Vec2) {
        let (pos, size) = self.clamp_geometry(pos, size);
        if let Some(record) = self.records.get_mut(&surface.index()) {
            record.pos = pos;
            record.size = size;
        }
    }

    fn hide(&mut self, surface: docking_core::SurfaceId) {
        if let Some(record) = self.records.get_mut(&surface.index()) {
            record.visible = false;
        }
    }

    fn show(&mut self, surface: docking_core::SurfaceId) {
        if let Some(record) = self.records.get_mut(&surface.index()) {
            record.visible = true;
        }
    }

    fn destroy(&mut self, surface: docking_core::SurfaceId) {
        self.records.remove(&surface.index());
        self.order.retain(|id| *id != surface.index());
        if self.focused == Some(surface.index()) {
            self.focused = None;
        }
    }

    fn sync_z_order(
        &mut self,
        order_front_to_back: &[docking_core::SurfaceId],
        focused: Option<docking_core::SurfaceId>,
    ) {
        self.order = order_front_to_back.iter().map(|id| id.index()).collect();
        self.focused = focused.map(|id| id.index());
    }

    fn take_close_requests(&mut self) -> Vec<docking_core::SurfaceId> {
        let _ = std::mem::take(&mut self.close_requests);
        Vec::new()
    }
}

#[test]
fn window_host_protocol_workarea_dpi_and_lifecycle_contract() {
    // WorkArea 规范化与有限 / 无边界语义。
    let reversed = WorkArea::new(Vec2::new(500.0, 300.0), Vec2::new(100.0, 50.0));
    assert_eq!(reversed.min, Vec2::new(100.0, 50.0));
    assert_eq!(reversed.max, Vec2::new(500.0, 300.0));
    assert_eq!(reversed.size(), Vec2::new(400.0, 250.0));
    let zero = WorkArea::from_origin_size(Vec2::new(10.0, 20.0), Vec2::new(-50.0, f32::NAN));
    assert_eq!(zero.size(), Vec2::new(0.0, 0.0));
    assert_eq!(zero.min, Vec2::new(10.0, 20.0));

    let finite = WorkArea::from_origin_size(Vec2::ZERO, Vec2::new(800.0, 600.0));
    assert!(!finite.is_unbounded());
    assert!(finite.contains(Vec2::new(0.0, 0.0)));
    assert!(finite.contains(Vec2::new(800.0, 600.0)));
    assert!(!finite.contains(Vec2::new(800.1, 0.0)));
    let (pos, size) = finite.clamp_geometry(Vec2::new(9000.0, -50.0), Vec2::new(1200.0, 300.0));
    assert_eq!(size, Vec2::new(800.0, 300.0));
    assert_eq!(pos, Vec2::new(0.0, 0.0));
    let (pos, size) = finite.clamp_geometry(Vec2::new(500.0, 400.0), Vec2::new(300.0, 200.0));
    assert_eq!(size, Vec2::new(300.0, 200.0));
    assert_eq!(pos, Vec2::new(500.0, 400.0));
    let (pos, _) =
        finite.clamp_geometry(Vec2::new(f32::NAN, f32::INFINITY), Vec2::new(300.0, 200.0));
    assert!(pos.x.is_finite() && pos.y.is_finite());

    let unbounded = WorkArea::unbounded();
    assert!(unbounded.is_unbounded());
    assert!(unbounded.contains(Vec2::new(-5000.0, 9000.0)));
    let far = Vec2::new(-400.0, 900.0);
    assert_eq!(
        unbounded.clamp_geometry(far, Vec2::new(300.0, 200.0)),
        (far, Vec2::new(300.0, 200.0))
    );

    // ViewportMetrics 非法值收敛 + DPI 换算往返。
    assert_eq!(ViewportMetrics::new(0.0).pixels_per_point, 1.0);
    assert_eq!(ViewportMetrics::new(f32::NAN).pixels_per_point, 1.0);
    assert_eq!(ViewportMetrics::new(-2.0).pixels_per_point, 1.0);
    let metrics = ViewportMetrics::new(2.0);
    let logical = Vec2::new(12.5, 40.0);
    let physical = metrics.logical_to_physical(logical);
    assert_eq!(physical, Vec2::new(25.0, 80.0));
    assert_eq!(metrics.physical_to_logical(physical), logical);

    // 自定义纯 WindowHost 不依赖 egui：默认 clamp_geometry 遵守 allow_outside_main。
    let mut host = PureHost {
        metrics,
        work_area: finite,
        allow_outside: true,
        records: HashMap::new(),
        order: Vec::new(),
        focused: None,
        close_requests: Vec::new(),
    };
    assert!(host.allow_outside_main());
    assert_eq!(
        host.clamp_geometry(far, Vec2::new(300.0, 200.0)),
        (far, Vec2::new(300.0, 200.0)),
        "允许窗外定位时不夹取位置"
    );
    host.set_allow_outside_main(false);
    assert_eq!(
        host.clamp_geometry(far, Vec2::new(300.0, 200.0)),
        (Vec2::new(0.0, 400.0), Vec2::new(300.0, 200.0))
    );
    assert_eq!(host.screen_to_logical(Vec2::new(25.0, 80.0)), logical);
    assert_eq!(host.logical_to_screen(logical), physical);
    assert!(host.take_close_requests().is_empty());
    assert!(host.take_window_events().is_empty());

    // 双后端工作区语义：Native 默认 allow_outside_main，InViewport 恒定夹取。
    let mut native = NativeViewportHost::new(finite);
    assert!(native.allow_outside_main());
    assert_eq!(
        PlatformHost::clamp_geometry(&native, far, Vec2::new(300.0, 200.0)),
        (far, Vec2::new(300.0, 200.0))
    );
    native.set_allow_outside_main(false);
    assert_eq!(
        PlatformHost::clamp_geometry(&native, far, Vec2::new(300.0, 200.0)),
        (Vec2::new(0.0, 400.0), Vec2::new(300.0, 200.0))
    );
    let mut in_viewport = InViewportWindowHost::new(finite);
    assert!(!in_viewport.allow_outside_main());
    assert_eq!(
        PlatformHost::clamp_geometry(&in_viewport, far, Vec2::new(300.0, 200.0)),
        (Vec2::new(0.0, 400.0), Vec2::new(300.0, 200.0))
    );

    // 生命周期记录：纯协议与 egui 多窗口后端都能独立工作。
    let tree = Tree::new_with_leaf(vec![TabId::mint()]).expect("tree");
    let mut space = DockSpace::new(tree);
    let root = space.main().root().expect("root");
    let tab = space.main().active_tab(root).expect("tab");
    let surface = space
        .tear_out_tab(
            tab,
            docking_core::WindowState::new(Vec2::new(5.0, 6.0), Vec2::new(200.0, 150.0)),
        )
        .expect("floating");
    let spec = FloatingWindowSpec {
        surface,
        title: "Pure".to_owned(),
        pos: far,
        size: Vec2::new(300.0, 200.0),
        z_order: 1,
        focused: true,
    };
    host.set_allow_outside_main(true);
    host.ensure(&spec);
    let record = host.records.get(&surface.index()).expect("record");
    assert_eq!(record.pos, far);
    assert_eq!(record.title, "Pure");
    host.hide(surface);
    assert!(!host.records.get(&surface.index()).expect("record").visible);
    host.show(surface);
    assert!(host.records.get(&surface.index()).expect("record").visible);
    host.sync_z_order(&[surface], Some(surface));
    assert_eq!(host.order, vec![surface.index()]);
    assert_eq!(host.focused, Some(surface.index()));
    host.destroy(surface);
    assert!(host.records.is_empty());

    native.set_allow_outside_main(true);
    native.ensure(&spec);
    let native_record = native
        .window_record(surface)
        .expect("native record")
        .clone();
    assert_eq!(native_record.pos, far, "Native 允许窗外定位");
    assert!(native_record.visible);
    native.hide_window(surface);
    assert!(!native.window_record(surface).expect("record").visible);
    native.destroy_window(surface);
    assert!(native.window_record(surface).is_none());

    in_viewport.ensure(&spec);
    let clamped = in_viewport.window_record(surface).expect("record");
    assert_eq!(clamped.pos, Vec2::new(0.0, 400.0));
    in_viewport.destroy_window(surface);
    assert!(in_viewport.window_record(surface).is_none());
    let _ = PlatformHost::work_area(&in_viewport);
}

fn headless_raw(events: Vec<egui::Event>, time: f64) -> egui::RawInput {
    egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::pos2(0.0, 0.0),
            egui::vec2(900.0, 600.0),
        )),
        events,
        time: Some(time),
        focused: true,
        ..Default::default()
    }
}

#[test]
fn demo_parameters_window_headless_smoke_and_live_bindings() {
    let work_area = WorkArea::from_origin_size(Vec2::ZERO, Vec2::new(900.0, 600.0));
    let mut demo = DemoApp::new();
    assert_eq!(demo.parameters(), &DemoParameters::default());
    assert_eq!(demo.parameters().backend, BackendKind::NativeViewports);
    assert!(demo.host_allow_outside_main());
    assert_eq!(demo.parameters().overlay_mode, DropOverlayMode::Compass);
    assert!(demo.parameters().root_outer_compass);
    assert_eq!(demo.parameters().close_policy, ClosePolicy::Hide);
    assert!(demo.space().validate_all().is_ok());

    // 打开参数窗口并做无头渲染冒烟（顶栏 / 参数窗口 / docking 区域均不得 panic）。
    demo.set_parameters_open(true);
    assert!(demo.parameters_open());
    let ctx = egui::Context::default();
    let mut output = ctx.run_ui(headless_raw(Vec::new(), 0.016), |ui| {
        demo.parameters_window(ui.ctx());
        demo.show_dock_area(ui);
    });
    output.textures_delta.clear();
    assert!(demo.parameters_open());
    assert!(demo.space().validate_all().is_ok());

    // 实时改参数：EdgeBand、关根外缘、罗盘尺寸/间距、样式 window_min_size、ClosePolicy。
    {
        let params = demo.parameters_mut();
        params.overlay_mode = DropOverlayMode::EdgeBand;
        params.root_outer_compass = false;
        params.edge_ratio = 0.33;
        params.drag_threshold_x = 9.0;
        params.drag_threshold_y = 13.0;
        params.allow_outside_main = false;
        params.style.dock_compass_size = 30.0;
        params.style.dock_compass_gap = 6.0;
        params.style.window_min_size = Vec2::new(210.0, 140.0);
        params.style.separator = 9.0;
        params.style.font_size = 16.0;
        params.viewer_min_size = Vec2::new(170.0, 120.0);
    }
    demo.apply_parameters();
    let config = demo.interaction().config();
    assert_eq!(config.hit.mode, DropOverlayMode::EdgeBand);
    assert!(!config.hit.root_outer_compass);
    assert!((config.hit.edge_ratio - 0.33).abs() < 1e-4);
    assert_eq!(config.hit.compass_button_size, 30.0);
    assert_eq!(config.hit.compass_button_spacing, 6.0);
    assert_eq!(config.interaction.drag_threshold_x, 9.0);
    assert_eq!(config.interaction.drag_threshold_y, 13.0);
    assert!(!demo.host_allow_outside_main());
    assert_eq!(demo.style().window_min_size, Vec2::new(210.0, 140.0));
    assert_eq!(demo.style().separator, 9.0);

    // 造一个浮窗并设置受限 LeafPolicy：动态 LeafPolicy 列表应覆盖主树与浮窗全部叶子。
    let first_leaf = demo
        .space()
        .main()
        .iter_leaves()
        .next()
        .map(|(id, _)| id)
        .expect("main leaf");
    let effect = apply_space_command(
        demo.space_mut(),
        SpaceCommand::FloatLeaf {
            leaf: first_leaf,
            at: Vec2::new(120.0, 80.0),
            size: Vec2::new(320.0, 220.0),
        },
    )
    .expect("float leaf in demo");
    let surface = match effect {
        SpaceApplyEffect::FloatingCreated { surface, .. } => surface,
        other => panic!("expected FloatingCreated, got {other:?}"),
    };
    let entries = demo.leaf_entries();
    assert!(entries
        .iter()
        .any(|entry| entry.key.surface == Some(surface)));
    assert!(entries.iter().any(|entry| entry.key.surface.is_none()));
    let floating_key = entries
        .iter()
        .find(|entry| entry.key.surface == Some(surface))
        .expect("floating entry")
        .key;
    let locked = LeafPolicy::new(LeafDropPolicy::DenyAll, LeafDragPolicy::Locked);
    demo.set_leaf_policy_for(floating_key, locked)
        .expect("set floating policy");
    assert_eq!(
        demo.space().leaf_policy(Some(surface), floating_key.leaf),
        Some(locked)
    );
    demo.set_close_policy(ClosePolicy::Detach);
    assert_eq!(
        demo.space()
            .floating(surface)
            .expect("floating")
            .window()
            .close_policy,
        ClosePolicy::Detach
    );
    assert!(demo.space().validate_all().is_ok());

    // 应用参数后的下一帧：参数窗口与 dock 区域（含浮窗）无头渲染仍不 panic。
    let mut output = ctx.run_ui(headless_raw(Vec::new(), 0.032), |ui| {
        demo.parameters_window(ui.ctx());
        demo.show_dock_area(ui);
    });
    output.textures_delta.clear();
    assert!(demo.space().validate_all().is_ok());
    assert_eq!(demo.parameters().close_policy, ClosePolicy::Detach);
    let _ = LeafKey {
        surface: Some(surface),
        leaf: floating_key.leaf,
    };

    // 运行时切后端与 Reset Defaults：恢复 Native Viewports、allow_outside=true、全部默认策略/样式。
    demo.set_backend(BackendKind::InViewportWindow, work_area);
    assert!(!demo.host_allow_outside_main());
    demo.parameters_mut().allow_outside_main = true;
    demo.apply_parameters();
    demo.set_backend(BackendKind::NativeViewports, work_area);
    assert!(demo.host_allow_outside_main());
    demo.reset_defaults(work_area);
    assert_eq!(demo.parameters(), &DemoParameters::default());
    assert_eq!(demo.parameters().backend, BackendKind::NativeViewports);
    assert!(demo.host_allow_outside_main());
    assert_eq!(demo.locale(), Locale::ZhCn);
    assert_eq!(
        demo.style(),
        &EguiStyle {
            texts: DockTexts::zh_cn(),
            ..EguiStyle::default()
        }
    );
    assert_eq!(demo.parameters().overlay_mode, DropOverlayMode::Compass);
    assert!(demo.parameters().root_outer_compass);
    assert_eq!(demo.parameters().close_policy, ClosePolicy::Hide);
    for entry in demo.leaf_entries() {
        assert_eq!(
            demo.space().leaf_policy(entry.key.surface, entry.key.leaf),
            Some(LeafPolicy::default()),
            "Reset Defaults 必须恢复全部叶子的 LeafPolicy"
        );
    }
    assert_eq!(
        demo.space()
            .floating(surface)
            .expect("floating still exists")
            .window()
            .close_policy,
        ClosePolicy::Hide
    );
    assert!(demo.space().validate_all().is_ok());

    let mut output = ctx.run_ui(headless_raw(Vec::new(), 0.048), |ui| {
        demo.parameters_window(ui.ctx());
        demo.show_dock_area(ui);
    });
    output.textures_delta.clear();
    assert!(demo.space().validate_all().is_ok());
}
