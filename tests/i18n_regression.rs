//! 独立 QA 回归：库层 `Locale` / `DockTexts` 契约、`EguiStyle.texts`
//! 驱动浮窗默认标题、系统 CJK 字体探测降级、Demo 默认 `zh-CN` / 实时切换 /
//! 语言无关快照 / `Reset Defaults`，以及依赖边界与零仓库字体文件约束。

#[path = "../crates/docking-egui/examples/demo.rs"]
#[allow(dead_code)]
mod demo;

use std::fs;
use std::path::{Path, PathBuf};

use demo::{BackendKind, DemoApp, DemoParameters};
use docking_core::snapshot::to_dock_snapshot;
use docking_core::{DockSpace, TabId, Tree, Vec2};
use docking_egui::{
    install_cjk_fallback_from_paths, install_system_cjk_fallback, CjkFontStatus, DockArea,
    DockTexts, EguiStyle, InViewportWindowHost, Locale, TabViewer, WorkArea,
};
use docking_interaction::{apply_space_command, Interaction, SpaceApplyEffect, SpaceCommand};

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

#[test]
fn locale_and_dock_texts_contract_matches_spec() {
    assert_eq!(Locale::ZhCn.code(), "zh-CN");
    assert_eq!(Locale::EnUs.code(), "en-US");
    assert_eq!(Locale::ZhCn.display_name(), "简体中文");
    assert_eq!(Locale::EnUs.display_name(), "English");

    let en = DockTexts::en_us();
    let zh = DockTexts::zh_cn();
    for text in en.all_fields() {
        assert!(!text.is_empty(), "en_us 字段不得为空");
    }
    for text in zh.all_fields() {
        assert!(!text.is_empty(), "zh_cn 字段不得为空");
    }
    assert_eq!(DockTexts::default(), en, "Default 必须保持 en_us 向后兼容");
    assert_eq!(DockTexts::for_locale(Locale::EnUs), en);
    assert_eq!(DockTexts::for_locale(Locale::ZhCn), zh);
    assert_eq!(en.floating_title, "Floating");
    assert_eq!(zh.floating_title, "浮窗");
    assert_eq!(zh.compass_merge, "合并");
    assert_eq!(zh.compass_top, "上");
    assert_eq!(zh.compass_bottom, "下");
    assert_eq!(zh.compass_left, "左");
    assert_eq!(zh.compass_right, "右");
    assert_eq!(zh.compass_root_split, "根外缘拆分");
    assert_eq!(zh.close_tab, "关闭标签");
    assert_eq!(zh.close_window, "关闭浮窗");

    // EguiStyle 默认文案保持英文，clone / sanitized 不丢本地化文案。
    let default_style = EguiStyle::default();
    assert_eq!(default_style.texts, DockTexts::en_us());
    let zh_style = EguiStyle {
        texts: DockTexts::zh_cn(),
        ..EguiStyle::default()
    };
    assert_eq!(zh_style.clone().texts, DockTexts::zh_cn());
    let sanitized = EguiStyle {
        separator: -5.0,
        ..zh_style
    }
    .sanitized();
    assert_eq!(sanitized.separator, 0.0);
    assert_eq!(sanitized.texts, DockTexts::zh_cn());
}

struct EmptyTitleViewer;

impl TabViewer for EmptyTitleViewer {
    fn title(&mut self, _tab: TabId) -> String {
        String::new()
    }

    fn ui(&mut self, ui: &mut egui::Ui, _tab: TabId) {
        ui.label("");
    }

    fn closable(&self, _tab: TabId) -> bool {
        true
    }

    fn min_size(&self, _tab: TabId) -> Vec2 {
        Vec2::new(80.0, 60.0)
    }
}

fn render_floating_title(style: EguiStyle) -> String {
    let a = TabId::mint();
    let b = TabId::mint();
    let mut space = DockSpace::new(Tree::new_with_leaf(vec![a, b]).expect("leaf"));
    let surface = space
        .tear_out_tab(
            b,
            docking_core::WindowState::new(Vec2::new(120.0, 80.0), Vec2::new(280.0, 180.0)),
        )
        .expect("tear out");
    let mut interaction = Interaction::default();
    let mut host = InViewportWindowHost::new(work_area());
    let mut viewer = EmptyTitleViewer;
    let ctx = egui::Context::default();
    for _ in 0..3 {
        let mut outcome = Ok(Vec::new());
        let mut output = ctx.run_ui(headless_input(), |ui| {
            outcome = DockArea::new(11, &style).show_space(
                ui,
                &mut space,
                &mut interaction,
                &mut host,
                &mut viewer,
            );
        });
        output.textures_delta.clear();
        outcome.expect("show_space");
    }
    host.window_record(surface)
        .expect("floating window record")
        .title
        .clone()
}

#[test]
fn floating_window_default_title_follows_style_texts_live() {
    let zh_style = EguiStyle {
        texts: DockTexts::zh_cn(),
        ..EguiStyle::default()
    };
    assert_eq!(render_floating_title(zh_style), "浮窗");
    assert_eq!(render_floating_title(EguiStyle::default()), "Floating");
}

#[test]
fn cjk_fallback_degrades_gracefully_and_installs_on_windows() {
    let ctx = egui::Context::default();
    assert_eq!(
        install_cjk_fallback_from_paths(&ctx, &[]),
        CjkFontStatus::NotFound
    );
    let missing = vec![
        PathBuf::from("does/not/exist/cjk-one.ttf"),
        PathBuf::from("does/not/exist/cjk-two.ttc"),
    ];
    assert_eq!(
        install_cjk_fallback_from_paths(&ctx, &missing),
        CjkFontStatus::NotFound
    );
    // 存在但内容不是字体的文件也必须优雅跳过，不 panic。
    let not_a_font = vec![repo_root().join("Cargo.toml")];
    assert_eq!(
        install_cjk_fallback_from_paths(&ctx, &not_a_font),
        CjkFontStatus::NotFound
    );

    #[cfg(target_os = "windows")]
    {
        let probe = egui::Context::default();
        let status = install_system_cjk_fallback(&probe);
        let CjkFontStatus::Installed { path, .. } = &status else {
            panic!("Windows 应能挂载系统 CJK 字体，实际: {status:?}");
        };
        assert!(Path::new(path).is_file(), "挂载字体文件应存在: {path}");
        let sample = "停靠布局：简体中文标签与浮窗";
        let supported = probe.fonts_mut(|fonts| {
            let proportional = egui::FontId::proportional(16.0);
            let monospace = egui::FontId::monospace(16.0);
            fonts.has_glyphs(&proportional, sample) && fonts.has_glyphs(&monospace, sample)
        });
        assert!(supported, "挂载后的字体应覆盖常用汉字字形");
    }
}

#[test]
fn demo_defaults_zh_switches_live_and_snapshot_keys_stay_locale_independent() {
    let area = work_area();
    let mut demo = DemoApp::new();
    assert_eq!(demo.parameters(), &DemoParameters::default());
    assert_eq!(demo.locale(), Locale::ZhCn);
    assert_eq!(demo.style().texts, DockTexts::zh_cn());
    assert!(demo.status().contains("就绪"));
    assert!(all_titles(&demo).iter().any(|title| title == "资源管理器"));

    // 制造浮窗并保存快照：只写语言无关稳定 key。
    let leaf = demo
        .space()
        .main()
        .iter_leaves()
        .next()
        .map(|(id, _)| id)
        .expect("main leaf");
    let effect = apply_space_command(
        demo.space_mut(),
        SpaceCommand::FloatLeaf {
            leaf,
            at: Vec2::new(120.0, 80.0),
            size: Vec2::new(320.0, 220.0),
        },
    )
    .expect("float leaf");
    assert!(matches!(effect, SpaceApplyEffect::FloatingCreated { .. }));
    let tabs_before = total_tab_count(&demo);

    demo.save_snapshot();
    let saved = demo.saved_snapshot().expect("snapshot saved").to_owned();
    for key in ["explorer", "outline", "editor", "console"] {
        assert!(saved.contains(key), "快照应包含稳定 TabKey {key}");
    }
    for localized in ["资源管理器", "编辑器", "标签"] {
        assert!(
            !saved.contains(localized),
            "快照不得写入本地化标题 {localized}"
        );
    }

    // 直接通过 snapshot API 验证键与语言无关。
    let direct = to_dock_snapshot(demo.space(), |tab| format!("k{}", tab.index()));
    let direct_json = serde_json::to_string(&direct).expect("serialize snapshot");
    assert!(direct_json.contains("\"k"));

    // 切到英文：标题与库文案实时变化，状态栏给出英文提示。
    demo.set_locale(Locale::EnUs);
    assert_eq!(demo.locale(), Locale::EnUs);
    assert_eq!(demo.style().texts, DockTexts::en_us());
    assert!(demo.status().contains("English"));
    let en_titles = all_titles(&demo);
    assert!(en_titles.iter().any(|title| title == "Explorer"));
    assert!(en_titles.iter().any(|title| title == "Editor"));

    let ctx = egui::Context::default();
    demo.set_parameters_open(true);
    let mut output = ctx.run_ui(headless_input(), |ui| {
        demo.parameters_window(ui.ctx());
        demo.show_dock_area(ui);
    });
    output.textures_delta.clear();
    assert!(demo.space().validate_all().is_ok());

    // 英文状态下恢复中文时期保存的快照：不丢 tab，标题按当前语言渲染。
    demo.restore_snapshot(area);
    assert!(demo.space().validate_all().is_ok());
    assert_eq!(total_tab_count(&demo), tabs_before);
    assert!(all_titles(&demo).iter().any(|title| title == "Explorer"));
    assert!(demo
        .leaf_entries()
        .iter()
        .any(|entry| entry.label.contains("Floating")));

    demo.set_locale(Locale::ZhCn);
    demo.restore_snapshot(area);
    assert!(demo.space().validate_all().is_ok());
    assert_eq!(total_tab_count(&demo), tabs_before);
    assert!(all_titles(&demo).iter().any(|title| title == "资源管理器"));
}

#[test]
fn reset_defaults_restores_zh_defaults_and_native_allow_outside() {
    let area = work_area();
    let mut demo = DemoApp::new();
    demo.set_locale(Locale::EnUs);
    {
        let params = demo.parameters_mut();
        params.backend = BackendKind::InViewportWindow;
        params.allow_outside_main = false;
        params.close_policy = docking_core::ClosePolicy::Detach;
        params.style.separator = 18.0;
    }
    demo.apply_parameters();

    demo.reset_defaults(area);
    assert_eq!(demo.locale(), Locale::ZhCn);
    assert_eq!(demo.style().texts, DockTexts::zh_cn());
    assert_eq!(demo.parameters(), &DemoParameters::default());
    assert_eq!(demo.parameters().backend, BackendKind::NativeViewports);
    assert!(demo.parameters().allow_outside_main);
    assert!(demo.host_allow_outside_main());
    assert_eq!(demo.style().separator, 6.0);
    assert!(all_titles(&demo).iter().any(|title| title == "资源管理器"));
    assert!(demo.space().validate_all().is_ok());
}

#[test]
fn docking_egui_dependency_boundary_and_no_repo_font_files() {
    let manifest = read_repo("crates/docking-egui/Cargo.toml");
    let deps = dependency_lines(&manifest, "dependencies");
    assert_eq!(
        deps.len(),
        3,
        "docking-egui 正式依赖应仅限 docking-core / docking-interaction / egui: {deps:?}"
    );
    assert!(deps.iter().any(|line| line.starts_with("egui ")));
    assert!(deps.iter().any(|line| line.starts_with("docking-core")));
    assert!(deps
        .iter()
        .any(|line| line.starts_with("docking-interaction")));
    assert!(
        deps.iter().all(|line| !line.starts_with("eframe")),
        "eframe 不得进入正式依赖: {deps:?}"
    );

    // 仓库内（排除 target 与只读参考仓库）不得提交二进制字体文件。
    let mut font_files = Vec::new();
    collect_font_files(&repo_root(), &mut font_files);
    assert!(
        font_files.is_empty(),
        "仓库内不得提交 .ttf/.otf/.ttc 字体文件: {font_files:?}"
    );
}

fn collect_font_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name == "target" || name == "egui_dock" || name == "Qt-Advanced-Docking-System" {
            continue;
        }
        if path.is_dir() {
            collect_font_files(&path, out);
            continue;
        }
        let ext = path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.to_ascii_lowercase());
        if matches!(ext.as_deref(), Some("ttf" | "otf" | "ttc")) {
            out.push(path);
        }
    }
}
