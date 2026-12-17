//! 独立 QA 回归：`docking-egui` 无头渲染 ID 稳定性、渲染只读纪律与
//! `PlatformHost` 工作区夹取 / 关闭拦截。

use std::collections::HashMap;

use docking_core::{
    project_with_min, Axis, ClosePolicy, DockSpace, Node, Rect as CoreRect, SurfaceId, TabId, Tree,
    Vec2, WindowState,
};
use docking_egui::platform::floating_window_id;
use docking_egui::render::{self, HitMap};
use docking_egui::{
    DockArea, EguiStyle, FloatingWindowSpec, InViewportWindowHost, NativeViewportHost,
    PlatformHost, PlatformWindowRecord, TabViewer, ViewportMetrics, WindowFrameResult, WorkArea,
};
use docking_interaction::{
    ApplyEffect, ApplyError, Config, DragState, Interaction, SpaceApplyEffect,
};

const SEED: u64 = 0x14F1_0003;
const WIDTH: f32 = 800.0;
const HEIGHT: f32 = 600.0;

struct Tabs {
    painted: Vec<TabId>,
}

impl Tabs {
    fn new() -> Self {
        Self {
            painted: Vec::new(),
        }
    }
}

impl TabViewer for Tabs {
    fn title(&mut self, tab: TabId) -> String {
        format!("tab {}", tab.index())
    }

    fn ui(&mut self, ui: &mut egui::Ui, tab: TabId) {
        self.painted.push(tab);
        ui.label("content");
    }

    fn closable(&self, _tab: TabId) -> bool {
        true
    }

    fn min_size(&self, _tab: TabId) -> Vec2 {
        Vec2::new(60.0, 40.0)
    }
}

fn press(pos: egui::Pos2) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: egui::Modifiers::default(),
    }
}

fn release(pos: egui::Pos2) -> egui::Event {
    egui::Event::PointerButton {
        pos,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: egui::Modifiers::default(),
    }
}

struct Headless {
    ctx: egui::Context,
    time: f64,
    screen: egui::Rect,
}

impl Headless {
    fn new() -> Self {
        Self::with_screen(egui::Rect::from_min_max(
            egui::pos2(0.0, 0.0),
            egui::pos2(WIDTH, HEIGHT),
        ))
    }

    fn with_screen(screen: egui::Rect) -> Self {
        Self {
            ctx: egui::Context::default(),
            time: 0.0,
            screen,
        }
    }

    fn raw(&mut self, events: Vec<egui::Event>) -> egui::RawInput {
        self.time += 0.016;
        egui::RawInput {
            screen_rect: Some(self.screen),
            events,
            time: Some(self.time),
            focused: true,
            ..Default::default()
        }
    }
}

/// 用与 `DockArea::show` 相同的投影 / 渲染取一帧命中区（无输入）。
fn probe(
    headless: &mut Headless,
    tree: &Tree,
    viewer: &mut Tabs,
    style: &EguiStyle,
    seed: u64,
) -> HitMap {
    let raw = headless.raw(Vec::new());
    let ctx = headless.ctx.clone();
    let style = style.clone();
    let mut hits = HitMap::default();
    let mut output = ctx.run_ui(raw, |ui| {
        let viewport = ui.available_rect_before_wrap();
        let core_viewport = CoreRect::from_min_max(
            Vec2::new(viewport.min.x, viewport.min.y),
            Vec2::new(viewport.max.x, viewport.max.y),
        );
        let layout = project_with_min(tree, core_viewport, &style.core_style(), |tab| {
            viewer.min_size(tab)
        });
        hits = render::render(ui, tree, &layout, &style, viewer, seed).hits;
    });
    output.textures_delta.clear();
    hits
}

fn two_leaves(
    left: Vec<TabId>,
    right: Vec<TabId>,
) -> (Tree, docking_core::NodeId, docking_core::NodeId) {
    let left_tab = *left.first().expect("left non-empty");
    let mut tree = Tree::new_with_leaf(left).expect("leaf");
    let root = tree.root().expect("root");
    let right_leaf = tree
        .split_leaf(root, Axis::Horizontal, right, false)
        .expect("split right");
    let left_leaf = tree.find_tab(left_tab).expect("left tab").0;
    (tree, left_leaf, right_leaf)
}

// ---------------------------------------------------------------------------
// 无头渲染 ID 稳定性与边界
// ---------------------------------------------------------------------------

#[test]
fn qa_render_widget_ids_are_stable_across_frames_and_generation_reuse() {
    let (a, b) = (TabId::mint(), TabId::mint());
    let (tree, left, _right) = two_leaves(vec![a], vec![b]);
    let style = EguiStyle::default();
    let mut viewer = Tabs::new();
    let mut headless = Headless::new();

    let first = probe(&mut headless, &tree, &mut viewer, &style, SEED);
    let second = probe(&mut headless, &tree, &mut viewer, &style, SEED);
    assert_eq!(first.tabs().len(), 2);
    for tab in [a, b] {
        let first_hit = first
            .tabs()
            .iter()
            .find(|hit| hit.tab == tab)
            .expect("tab hit");
        let second_hit = second
            .tabs()
            .iter()
            .find(|hit| hit.tab == tab)
            .expect("tab hit");
        assert_eq!(first_hit.id, second_hit.id, "同一帧几何下控件 id 必须稳定");
        assert_eq!(first_hit.leaf, second_hit.leaf);
        let close_first = first
            .close_buttons()
            .iter()
            .find(|hit| hit.tab == tab)
            .expect("close hit");
        let close_second = second
            .close_buttons()
            .iter()
            .find(|hit| hit.tab == tab)
            .expect("close hit");
        assert_eq!(close_first.id, close_second.id);
        assert_ne!(close_first.id, first_hit.id);
        assert_ne!(
            first_hit.id,
            render::tab_widget_id(SEED + 1, first_hit.leaf, tab),
            "surface_seed 必须参与 id 派生"
        );
    }
    assert_ne!(
        render::tab_widget_id(SEED, left, a),
        render::tab_widget_id(SEED, left, b),
        "不同 tab 的 id 必须不同"
    );
    assert_eq!(
        render::close_widget_id(SEED, left, a),
        render::close_widget_id(SEED, left, a)
    );

    // 代际复用：删空单 tab 叶触发塌缩，再 split 会复用 Arena 最小空闲槽位并递增 generation。
    let (first_tab, second_tab, third_tab) = (TabId::mint(), TabId::mint(), TabId::mint());
    let mut reuse_tree = Tree::new_with_leaf(vec![first_tab]).expect("leaf");
    let root = reuse_tree.root().expect("root");
    let second_leaf = reuse_tree
        .split_leaf(root, Axis::Horizontal, vec![second_tab], false)
        .expect("split");
    let before = probe(&mut headless, &reuse_tree, &mut viewer, &style, SEED);
    let before_hit = before
        .tabs()
        .iter()
        .find(|hit| hit.tab == second_tab)
        .expect("second hit");
    let before_id = before_hit.id;
    let before_leaf = before_hit.leaf;
    let first_leaf = reuse_tree.find_tab(first_tab).expect("first leaf").0;

    reuse_tree.remove_tab(first_tab).expect("remove first");
    let root_now = reuse_tree.root().expect("root after collapse");
    let new_leaf = reuse_tree
        .split_leaf(root_now, Axis::Vertical, vec![third_tab], false)
        .expect("split again");
    assert!(
        new_leaf.index() < 3 && new_leaf.generation() > 0 && second_leaf.generation() == 0,
        "测试前提：arena 必须复用空闲槽位并提升 generation（new_leaf={new_leaf:?}）"
    );
    let after = probe(&mut headless, &reuse_tree, &mut viewer, &style, SEED);
    let after_hit = after
        .tabs()
        .iter()
        .find(|hit| hit.tab == second_tab)
        .expect("second hit after reuse");
    assert_eq!(reuse_tree.tab_count(), 2);
    assert_ne!(
        before_leaf, after_hit.leaf,
        "second_tab 所在叶子槽位应被复用且 generation 改变"
    );
    assert_ne!(
        before_id, after_hit.id,
        "同一 tab 换叶子代际后控件 id 必须变化"
    );
    // old first leaf 槽位可能被新叶复用，id 仍因 generation 不同而不同。
    let after_third = after
        .tabs()
        .iter()
        .find(|hit| hit.tab == third_tab)
        .expect("third hit");
    assert_ne!(
        render::tab_widget_id(SEED, first_leaf, first_tab),
        after_third.id
    );
}

#[test]
fn qa_render_empty_degraded_and_tiny_viewports_do_not_panic() {
    let style = EguiStyle::default();
    let mut viewer = Tabs::new();

    // 空树：没有命中区、没有命令、不 panic。
    let empty = Tree::new();
    let mut headless = Headless::new();
    let hits = probe(&mut headless, &empty, &mut viewer, &style, SEED);
    assert!(hits.tabs().is_empty());
    assert!(hits.contents().is_empty());
    let raw = headless.raw(Vec::new());
    let ctx = headless.ctx.clone();
    let mut commands = Vec::new();
    let mut interaction = Interaction::new(Config::default());
    let mut output = ctx.run_ui(raw, |ui| {
        commands = DockArea::new(SEED, &style).show(ui, &empty, &mut interaction, &mut viewer);
    });
    output.textures_delta.clear();
    assert!(commands.is_empty());
    assert_eq!(interaction.state(), &DragState::Idle);

    // 极小视口：布局退化但仍不 panic，且所有产出的命中矩形尺寸非负。
    let (a, b) = (TabId::mint(), TabId::mint());
    let (tree, _, _) = two_leaves(vec![a], vec![b]);
    let mut tiny = Headless::with_screen(egui::Rect::from_min_max(
        egui::pos2(0.0, 0.0),
        egui::pos2(30.0, 20.0),
    ));
    let hits = probe(&mut tiny, &tree, &mut viewer, &style, SEED);
    for hit in hits.tabs().iter().chain(hits.close_buttons().iter()) {
        assert!(hit.rect.width() >= 0.0 && hit.rect.height() >= 0.0);
    }
    for content in hits.contents() {
        assert!(content.rect.width() >= 0.0 && content.rect.height() >= 0.0);
    }
    assert!(
        viewer.painted.is_empty(),
        "高度退化到 0 的内容区不应调用 TabViewer::ui"
    );
}

// ---------------------------------------------------------------------------
// 渲染只读与 show_and_apply 帧末执行
// ---------------------------------------------------------------------------

#[test]
fn qa_show_is_read_only_and_show_and_apply_commits_at_frame_end() {
    let style = EguiStyle::default();
    let (a, b) = (TabId::mint(), TabId::mint());
    let tree = Tree::new_with_leaf(vec![a, b]).expect("leaf");
    let leaf = tree.root().expect("root");
    let mut viewer = Tabs::new();
    let mut headless = Headless::new();
    let hits = probe(&mut headless, &tree, &mut viewer, &style, SEED);
    let tab_rect = hits
        .tabs()
        .iter()
        .find(|hit| hit.tab == b)
        .expect("tab b hit")
        .rect;
    let tab_center = tab_rect.center();
    let close_rect = hits
        .close_buttons()
        .iter()
        .find(|hit| hit.tab == b)
        .expect("close b hit")
        .rect;
    let close_center = close_rect.center();
    drop(hits);

    // DockArea::show 只产出命令，不改树（包括 revision 与 active）。
    let show_tree = Tree::new_with_leaf(vec![a, b]).expect("leaf");
    let rev0 = show_tree.revision();
    let mut interaction = Interaction::new(Config::default());
    let ctx = headless.ctx.clone();
    let raw = headless.raw(vec![press(tab_center)]);
    let mut output = ctx.run_ui(raw, |ui| {
        let cmds = DockArea::new(SEED, &style).show(ui, &show_tree, &mut interaction, &mut viewer);
        assert!(cmds.is_empty());
    });
    output.textures_delta.clear();
    let mut released_commands = Vec::new();
    let raw = headless.raw(vec![release(tab_center)]);
    let mut output = ctx.run_ui(raw, |ui| {
        released_commands =
            DockArea::new(SEED, &style).show(ui, &show_tree, &mut interaction, &mut viewer);
    });
    output.textures_delta.clear();
    assert_eq!(
        released_commands,
        vec![docking_interaction::Command::Activate { leaf, tab: b }]
    );
    assert_eq!(show_tree.revision(), rev0, "show 渲染阶段必须保持只读");
    assert_eq!(show_tree.active_tab(leaf), Some(a));

    // show_and_apply：同一帧序列在帧末执行 Activate，树发生一次 revision 变化。
    let mut apply_tree = Tree::new_with_leaf(vec![a, b]).expect("leaf");
    let rev0 = apply_tree.revision();
    let mut interaction = Interaction::new(Config::default());
    let mut effects: Result<Vec<ApplyEffect>, ApplyError> = Ok(Vec::new());
    let ctx = headless.ctx.clone();
    let raw = headless.raw(vec![press(tab_center)]);
    let mut output = ctx.run_ui(raw, |ui| {
        effects = DockArea::new(SEED, &style).show_and_apply(
            ui,
            &mut apply_tree,
            &mut interaction,
            &mut viewer,
        );
    });
    output.textures_delta.clear();
    assert_eq!(effects, Ok(Vec::new()));
    let raw = headless.raw(vec![release(tab_center)]);
    let mut output = ctx.run_ui(raw, |ui| {
        effects = DockArea::new(SEED, &style).show_and_apply(
            ui,
            &mut apply_tree,
            &mut interaction,
            &mut viewer,
        );
    });
    output.textures_delta.clear();
    assert_eq!(effects, Ok(vec![ApplyEffect::Applied]));
    assert_eq!(apply_tree.revision(), rev0 + 1);
    assert_eq!(apply_tree.active_tab(leaf), Some(b));
    apply_tree.validate().expect("after show_and_apply");

    // 关闭按钮：show_and_apply 在抬起帧执行 Close，树中移除 tab。
    let mut close_tree = Tree::new_with_leaf(vec![a, b]).expect("leaf");
    let rev0 = close_tree.revision();
    let mut interaction = Interaction::new(Config::default());
    let ctx = headless.ctx.clone();
    let raw = headless.raw(vec![press(close_center)]);
    let mut output = ctx.run_ui(raw, |ui| {
        let result = DockArea::new(SEED, &style).show_and_apply(
            ui,
            &mut close_tree,
            &mut interaction,
            &mut viewer,
        );
        assert_eq!(result, Ok(Vec::new()));
    });
    output.textures_delta.clear();
    let mut close_effects: Result<Vec<ApplyEffect>, ApplyError> = Ok(Vec::new());
    let raw = headless.raw(vec![release(close_center)]);
    let mut output = ctx.run_ui(raw, |ui| {
        close_effects = DockArea::new(SEED, &style).show_and_apply(
            ui,
            &mut close_tree,
            &mut interaction,
            &mut viewer,
        );
    });
    output.textures_delta.clear();
    assert_eq!(close_effects, Ok(vec![ApplyEffect::Closed { tab: b }]));
    assert_eq!(close_tree.revision(), rev0 + 1);
    assert_eq!(close_tree.tab_count(), 1);
    assert!(close_tree.find_tab(a).is_some());
    close_tree.validate().expect("after close apply");
}

// ---------------------------------------------------------------------------
// WorkArea / ViewportMetrics / 双后端记录夹取
// ---------------------------------------------------------------------------

fn sample_surface_pair() -> (SurfaceId, SurfaceId) {
    let (a, b) = (TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(Tree::new_with_leaf(vec![a, b]).expect("leaf"));
    let first = space
        .tear_out_tab(a, WindowState::default())
        .expect("tear out a");
    space
        .set_close_policy(first, ClosePolicy::Delete)
        .expect("set delete");
    space.close_floating(first).expect("delete first");
    let second = space
        .tear_out_tab(b, WindowState::default())
        .expect("tear out b");
    assert_eq!(first.index(), second.index(), "测试前提：复用同一槽位");
    assert_ne!(first.generation(), second.generation());
    (first, second)
}

#[test]
fn qa_work_area_and_viewport_metrics_clamp_and_sanitize() {
    let area = WorkArea::from_origin_size(Vec2::new(100.0, 200.0), Vec2::new(800.0, 600.0));
    assert_eq!(area.width(), 800.0);
    assert_eq!(area.height(), 600.0);
    assert_eq!(area.size(), Vec2::new(800.0, 600.0));
    assert!(area.contains(Vec2::new(100.0, 200.0)));
    assert!(area.contains(Vec2::new(900.0, 800.0)));
    assert!(!area.contains(Vec2::new(99.9, 300.0)));
    assert!(!area.contains(Vec2::new(500.0, 800.1)));

    // 角点倒置自动规范化。
    let inverted = WorkArea::new(Vec2::new(900.0, 800.0), Vec2::new(100.0, 200.0));
    assert_eq!(inverted.min, Vec2::new(100.0, 200.0));
    assert_eq!(inverted.max, Vec2::new(900.0, 800.0));

    // 尺寸夹取：非法尺寸归零，超大尺寸贴满工作区。
    assert_eq!(area.clamp_size(Vec2::new(f32::NAN, -5.0)), Vec2::ZERO);
    assert_eq!(
        area.clamp_size(Vec2::new(2000.0, 2000.0)),
        Vec2::new(800.0, 600.0)
    );

    // 位置夹取：负值贴左上，越界贴右下；窗口大于工作区时贴左上。
    assert_eq!(
        area.clamp_geometry(Vec2::new(-50.0, -60.0), Vec2::new(200.0, 150.0)),
        (Vec2::new(100.0, 200.0), Vec2::new(200.0, 150.0))
    );
    assert_eq!(
        area.clamp_geometry(Vec2::new(2000.0, 2000.0), Vec2::new(200.0, 150.0)),
        (Vec2::new(700.0, 650.0), Vec2::new(200.0, 150.0))
    );
    assert_eq!(
        area.clamp_geometry(Vec2::new(500.0, 500.0), Vec2::new(2000.0, 1500.0)),
        (Vec2::new(100.0, 200.0), Vec2::new(800.0, 600.0))
    );
    assert_eq!(
        area.clamp_position(Vec2::new(f32::INFINITY, 300.0), Vec2::new(200.0, 150.0)),
        Vec2::new(100.0, 300.0),
        "非有限坐标先收敛为 0，再被夹到工作区 min"
    );
    // 零尺寸工作区：位置固定到 min，尺寸为 0。
    let empty = WorkArea::from_origin_size(Vec2::new(10.0, 20.0), Vec2::new(-10.0, f32::NAN));
    assert_eq!(empty.size(), Vec2::ZERO);
    assert_eq!(
        empty.clamp_geometry(Vec2::new(500.0, 500.0), Vec2::new(200.0, 150.0)),
        (Vec2::new(10.0, 20.0), Vec2::ZERO)
    );

    // ViewportMetrics：DPI 换算与非法值回落。
    let metrics = ViewportMetrics::new(2.0);
    let physical = metrics.logical_to_physical(Vec2::new(12.5, 20.0));
    assert_eq!(physical, Vec2::new(25.0, 40.0));
    let logical = metrics.physical_to_logical(physical);
    assert!((logical.x - 12.5).abs() < 1e-4 && (logical.y - 20.0).abs() < 1e-4);
    for invalid in [0.0, -1.0, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
        assert_eq!(ViewportMetrics::new(invalid).pixels_per_point, 1.0);
        assert_eq!(
            ViewportMetrics {
                pixels_per_point: invalid
            }
            .sanitized()
            .pixels_per_point,
            1.0
        );
    }
    assert_eq!(ViewportMetrics::default().pixels_per_point, 1.0);
}

#[test]
fn qa_platform_hosts_clamp_records_and_generation_isolated_ids() {
    let work_area = WorkArea::from_origin_size(Vec2::ZERO, Vec2::new(800.0, 600.0));
    let (first, second) = sample_surface_pair();
    assert_ne!(
        floating_window_id(first),
        floating_window_id(second),
        "ID 必须区分同槽位不同 generation"
    );
    assert_eq!(floating_window_id(first), floating_window_id(first));
    assert_ne!(
        NativeViewportHost::viewport_id(first),
        NativeViewportHost::viewport_id(second)
    );
    assert_eq!(
        NativeViewportHost::viewport_id(first),
        NativeViewportHost::viewport_id(first)
    );

    let mut native = NativeViewportHost::with_metrics(work_area, ViewportMetrics::new(2.0));
    native.set_allow_outside_main(false);
    assert_eq!(native.viewport_metrics().pixels_per_point, 2.0);
    assert_eq!(native.work_area(), work_area);
    assert!(native.context().is_none());
    assert!(native.window_record(first).is_none());
    assert!(native.take_close_requests().is_empty());
    assert_eq!(
        native.clamp_geometry(Vec2::new(-50.0, -40.0), Vec2::new(300.0, 200.0)),
        (Vec2::ZERO, Vec2::new(300.0, 200.0))
    );

    let mut inview = InViewportWindowHost::new(work_area);
    assert_eq!(inview.viewport_metrics().pixels_per_point, 1.0);
    assert!(inview.take_close_requests().is_empty());

    exercise_host_clamping(&mut native, first, second);
    exercise_host_clamping(&mut inview, first, second);
}

trait InspectHost: PlatformHost {
    fn inspect_record(&self, surface: SurfaceId) -> Option<PlatformWindowRecord>;
    fn inspect_order(&self) -> Vec<SurfaceId>;
    fn inspect_focused(&self) -> Option<SurfaceId>;
}

impl InspectHost for NativeViewportHost {
    fn inspect_record(&self, surface: SurfaceId) -> Option<PlatformWindowRecord> {
        self.window_record(surface).cloned()
    }

    fn inspect_order(&self) -> Vec<SurfaceId> {
        self.z_order().to_vec()
    }

    fn inspect_focused(&self) -> Option<SurfaceId> {
        self.focused()
    }
}

impl InspectHost for InViewportWindowHost {
    fn inspect_record(&self, surface: SurfaceId) -> Option<PlatformWindowRecord> {
        self.window_record(surface).cloned()
    }

    fn inspect_order(&self) -> Vec<SurfaceId> {
        self.z_order().to_vec()
    }

    fn inspect_focused(&self) -> Option<SurfaceId> {
        self.focused()
    }
}

fn exercise_host_clamping<H: InspectHost>(host: &mut H, first: SurfaceId, second: SurfaceId) {
    let spec = |surface, pos, size, title: &str| FloatingWindowSpec {
        surface,
        title: title.to_owned(),
        pos,
        size,
        z_order: 1,
        focused: false,
    };
    host.ensure_window(&spec(
        first,
        Vec2::new(-50.0, -40.0),
        Vec2::new(300.0, 200.0),
        "first",
    ));
    let record = host.inspect_record(first).expect("native/inview record");
    assert_eq!(
        (record.pos, record.size, record.visible),
        (Vec2::ZERO, Vec2::new(300.0, 200.0), true)
    );
    // 超大尺寸与越界位置被工作区夹取。
    host.ensure_window(&spec(
        first,
        Vec2::new(900.0, 700.0),
        Vec2::new(2000.0, 1500.0),
        "resized",
    ));
    let record = host.inspect_record(first).expect("record");
    assert_eq!(record.title, "resized");
    assert_eq!(
        (record.pos, record.size),
        (Vec2::new(0.0, 0.0), Vec2::new(800.0, 600.0))
    );
    host.set_window_geometry(first, Vec2::new(700.0, 500.0), Vec2::new(200.0, 150.0));
    let record = host.inspect_record(first).expect("record");
    assert_eq!(
        (record.pos, record.size),
        (Vec2::new(600.0, 450.0), Vec2::new(200.0, 150.0))
    );
    host.hide_window(first);
    assert!(!host.inspect_record(first).expect("record").visible);
    host.show_window(first);
    assert!(host.inspect_record(first).expect("record").visible);
    host.ensure_window(&spec(
        second,
        Vec2::new(10.0, 20.0),
        Vec2::new(220.0, 140.0),
        "second",
    ));
    host.sync_z_order(&[second, first], Some(second));
    assert_eq!(host.inspect_order(), vec![second, first]);
    assert_eq!(host.inspect_focused(), Some(second));
    host.destroy_window(second);
    assert!(host.inspect_record(second).is_none());
    assert!(!host.inspect_order().contains(&second));
    assert_eq!(host.inspect_focused(), None);
    host.destroy_window(first);
    assert!(host.inspect_record(first).is_none());
    assert!(host.inspect_order().is_empty());
}

// ---------------------------------------------------------------------------
// Mock PlatformHost：工作区夹取命令 + 关闭拦截 + 生命周期同步
// ---------------------------------------------------------------------------

#[derive(Default)]
struct RecordingHost {
    work_area: WorkArea,
    metrics: ViewportMetrics,
    records: HashMap<SurfaceId, PlatformWindowRecord>,
    order: Vec<SurfaceId>,
    focused: Option<SurfaceId>,
    pending_close: Vec<SurfaceId>,
    shown: Vec<Vec<SurfaceId>>,
    events: Vec<String>,
}

impl RecordingHost {
    fn new(work_area: WorkArea) -> Self {
        Self {
            work_area,
            metrics: ViewportMetrics::default(),
            ..Self::default()
        }
    }

    fn record(&self, surface: SurfaceId) -> Option<&PlatformWindowRecord> {
        self.records.get(&surface)
    }
}

impl PlatformHost for RecordingHost {
    fn viewport_metrics(&self) -> ViewportMetrics {
        self.metrics
    }

    fn work_area(&self) -> WorkArea {
        self.work_area
    }

    fn ensure_window(&mut self, spec: &FloatingWindowSpec) {
        let (pos, size) = self.clamp_geometry(spec.pos, spec.size);
        self.events
            .push(format!("ensure:{:?}:{pos:?}:{size:?}", spec.surface));
        self.records.insert(
            spec.surface,
            PlatformWindowRecord {
                title: spec.title.clone(),
                pos,
                size,
                visible: true,
            },
        );
    }

    fn set_window_geometry(&mut self, surface: SurfaceId, pos: Vec2, size: Vec2) {
        let (pos, size) = self.clamp_geometry(pos, size);
        self.events
            .push(format!("geometry:{surface:?}:{pos:?}:{size:?}"));
        if let Some(record) = self.records.get_mut(&surface) {
            record.pos = pos;
            record.size = size;
        }
    }

    fn hide_window(&mut self, surface: SurfaceId) {
        self.events.push(format!("hide:{surface:?}"));
        if let Some(record) = self.records.get_mut(&surface) {
            record.visible = false;
        }
    }

    fn show_window(&mut self, surface: SurfaceId) {
        self.events.push(format!("show:{surface:?}"));
        if let Some(record) = self.records.get_mut(&surface) {
            record.visible = true;
        }
    }

    fn destroy_window(&mut self, surface: SurfaceId) {
        self.events.push(format!("destroy:{surface:?}"));
        self.records.remove(&surface);
        self.order.retain(|id| *id != surface);
        if self.focused == Some(surface) {
            self.focused = None;
        }
    }

    fn sync_z_order(&mut self, order_front_to_back: &[SurfaceId], focused: Option<SurfaceId>) {
        self.order = order_front_to_back.to_vec();
        self.focused = focused;
        self.events
            .push(format!("sync:{order_front_to_back:?}:{focused:?}"));
    }

    fn take_close_requests(&mut self) -> Vec<SurfaceId> {
        let requests = std::mem::take(&mut self.pending_close);
        if !requests.is_empty() {
            self.events.push(format!("close_requests:{requests:?}"));
        }
        requests
    }

    fn show_windows(
        &mut self,
        _ctx: &egui::Context,
        windows: &[FloatingWindowSpec],
        _draw: &mut dyn FnMut(&mut egui::Ui, &FloatingWindowSpec, &mut WindowFrameResult),
    ) {
        self.shown
            .push(windows.iter().map(|spec| spec.surface).collect());
    }
}

struct SpaceHarness {
    headless: Headless,
    space: DockSpace,
    interaction: Interaction,
    viewer: Tabs,
    style: EguiStyle,
    host: RecordingHost,
}

impl SpaceHarness {
    fn new(space: DockSpace, host: RecordingHost) -> Self {
        Self {
            headless: Headless::new(),
            space,
            interaction: Interaction::new(Config::default()),
            viewer: Tabs::new(),
            style: EguiStyle::default(),
            host,
        }
    }

    fn frame(
        &mut self,
        events: Vec<egui::Event>,
    ) -> Result<Vec<SpaceApplyEffect>, docking_interaction::SpaceApplyError> {
        let raw = self.headless.raw(events);
        let ctx = self.headless.ctx.clone();
        let style = self.style.clone();
        let mut outcome = Ok(Vec::new());
        let mut output = ctx.run_ui(raw, |ui| {
            outcome = DockArea::new(SEED, &style).show_space(
                ui,
                &mut self.space,
                &mut self.interaction,
                &mut self.host,
                &mut self.viewer,
            );
        });
        output.textures_delta.clear();
        if outcome.is_ok() {
            assert!(
                self.space.validate_all().is_ok(),
                "show_space 成功后不变量必须保持: {:?}",
                self.space.validate_all()
            );
        }
        outcome
    }
}

#[test]
fn qa_show_space_intercepts_platform_close_requests_and_syncs_host_lifecycle() {
    let work_area = WorkArea::from_origin_size(Vec2::ZERO, Vec2::new(WIDTH, HEIGHT));
    let (a, b, c) = (TabId::mint(), TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(Tree::new_with_leaf(vec![a, b, c]).expect("leaf"));
    let hide_surface = space
        .tear_out_tab(
            a,
            WindowState::new(Vec2::new(60.0, 80.0), Vec2::new(260.0, 180.0)),
        )
        .expect("tear out a");
    let delete_surface = space
        .tear_out_tab(
            b,
            WindowState::new(Vec2::new(400.0, 80.0), Vec2::new(260.0, 180.0)),
        )
        .expect("tear out b");
    space
        .set_close_policy(delete_surface, ClosePolicy::Delete)
        .expect("delete policy");
    let mut harness = SpaceHarness::new(space, RecordingHost::new(work_area));

    assert!(harness.frame(Vec::new()).expect("initial frame").is_empty());
    assert_eq!(
        harness.host.order,
        vec![delete_surface, hide_surface],
        "显式 z_order 从前到后同步到宿主"
    );
    assert_eq!(harness.host.focused, Some(delete_surface));
    assert_eq!(harness.host.records.len(), 2);
    assert_eq!(
        harness.host.shown.last().map(Vec::as_slice),
        Some(&[delete_surface, hide_surface][..])
    );

    // 平台捕获关闭请求（例如 egui 独立 viewport 子窗的 close_requested）→ 适配器转成命令并按策略处理。
    harness.host.pending_close.push(hide_surface);
    let effects = harness.frame(Vec::new()).expect("host close hide frame");
    assert_eq!(
        effects,
        vec![SpaceApplyEffect::FloatingClosed {
            surface: hide_surface,
            policy: ClosePolicy::Hide,
            destroyed: false,
        }]
    );
    assert!(
        harness
            .host
            .events
            .iter()
            .any(|event| event == &format!("hide:{hide_surface:?}")),
        "Hide 策略应通知宿主隐藏而非销毁"
    );
    assert!(!harness
        .host
        .events
        .iter()
        .any(|event| event == &format!("destroy:{hide_surface:?}")));
    assert!(harness.space.floating(hide_surface).is_some());
    assert!(
        !harness
            .space
            .floating(hide_surface)
            .expect("still exists")
            .window()
            .visible
    );
    assert!(
        !harness
            .host
            .record(hide_surface)
            .expect("record kept")
            .visible
    );

    // 下一帧没有新关闭请求：不应重复产出关闭效果，且隐藏窗不再出现在 show_windows 列表。
    harness.host.events.clear();
    assert!(harness
        .frame(Vec::new())
        .expect("idle after hide")
        .is_empty());
    assert_eq!(
        harness.host.shown.last().map(Vec::as_slice),
        Some(&[delete_surface][..]),
        "隐藏浮窗不应再传给宿主绘制"
    );

    harness.host.pending_close.push(delete_surface);
    let effects = harness.frame(Vec::new()).expect("host close delete frame");
    assert_eq!(
        effects,
        vec![SpaceApplyEffect::FloatingClosed {
            surface: delete_surface,
            policy: ClosePolicy::Delete,
            destroyed: true,
        }]
    );
    assert!(harness.space.floating(delete_surface).is_none());
    assert!(harness.host.record(delete_surface).is_none());
    assert!(harness
        .host
        .events
        .iter()
        .any(|event| event == &format!("destroy:{delete_surface:?}")));
    assert!(harness.space.main().find_tab(b).is_none());
    assert!(harness.space.main().find_tab(c).is_some());
}

#[test]
fn qa_show_space_clamps_restored_out_of_bounds_geometry_and_syncs_host_records() {
    let work_area = WorkArea::from_origin_size(Vec2::ZERO, Vec2::new(WIDTH, HEIGHT));
    let (a, b, c) = (TabId::mint(), TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(Tree::new_with_leaf(vec![a, b, c]).expect("leaf"));
    let negative = space
        .tear_out_tab(
            a,
            WindowState::new(Vec2::new(-200.0, -150.0), Vec2::new(300.0, 200.0)),
        )
        .expect("tear out negative geometry");
    let oversized = space
        .tear_out_tab(
            b,
            WindowState::new(Vec2::new(100.0, 100.0), Vec2::new(2000.0, 1500.0)),
        )
        .expect("tear out oversized geometry");
    let mut harness = SpaceHarness::new(space, RecordingHost::new(work_area));

    let effects = harness.frame(Vec::new()).expect("clamp frame");
    assert_eq!(
        effects,
        vec![SpaceApplyEffect::Updated, SpaceApplyEffect::Updated]
    );
    let neg_window = *harness
        .space
        .floating(negative)
        .expect("negative surface")
        .window();
    assert_eq!(neg_window.pos, Vec2::ZERO);
    assert_eq!(neg_window.size, Vec2::new(300.0, 200.0));
    let big_window = *harness
        .space
        .floating(oversized)
        .expect("oversized surface")
        .window();
    assert_eq!(big_window.pos, Vec2::ZERO, "过大窗口贴工作区左上角");
    assert_eq!(big_window.size, Vec2::new(WIDTH, HEIGHT));
    assert_space_valid(&harness.space, "after clamp frame");

    let neg_record = harness.host.record(negative).expect("neg record");
    assert_eq!(
        (neg_record.pos, neg_record.size),
        (Vec2::ZERO, Vec2::new(300.0, 200.0))
    );
    let big_record = harness.host.record(oversized).expect("big record");
    assert_eq!(
        (big_record.pos, big_record.size),
        (Vec2::ZERO, Vec2::new(WIDTH, HEIGHT))
    );
    assert!(
        harness
            .host
            .events
            .iter()
            .any(|event| event.starts_with("geometry:")),
        "夹取写回应通知宿主 set_window_geometry"
    );

    // 下一帧几何已落在工作区内，不再反复产出 Updated。
    harness.host.events.clear();
    let effects = harness.frame(Vec::new()).expect("stable frame");
    assert!(
        effects.is_empty(),
        "夹取写回后下一帧应稳定，实际 {effects:?}"
    );
    assert!(harness
        .host
        .events
        .iter()
        .all(|event| !event.starts_with("geometry:")));

    // 最小化浮窗从绘制列表排除，但仍保留在核心与宿主记录里。
    harness
        .space
        .set_minimized(oversized, true)
        .expect("minimize oversized");
    assert!(harness
        .frame(Vec::new())
        .expect("minimized frame")
        .is_empty());
    assert_eq!(
        harness.host.shown.last().map(Vec::as_slice),
        Some(&[negative][..]),
        "最小化浮窗不应传给宿主绘制"
    );
    assert!(harness.space.floating(oversized).is_some());
    assert!(harness.host.record(oversized).is_some());
}

fn assert_space_valid(space: &DockSpace, context: &str) {
    if let Err(errors) = space.validate_all() {
        panic!("{context}: validate_all failed: {errors:?}");
    }
    let mut tabs = Vec::new();
    for (_, node) in space.main().iter_leaves() {
        if let Node::Leaf {
            tabs: leaf_tabs, ..
        } = node
        {
            tabs.extend(leaf_tabs.iter().copied());
        }
    }
    for id in space.floating_ids_by_z_order() {
        if let Some(surface) = space.floating(id) {
            for (_, node) in surface.tree().iter_leaves() {
                if let Node::Leaf {
                    tabs: leaf_tabs, ..
                } = node
                {
                    tabs.extend(leaf_tabs.iter().copied());
                }
            }
        }
    }
    let unique: std::collections::HashSet<TabId> = tabs.iter().copied().collect();
    assert_eq!(unique.len(), tabs.len(), "{context}: tab 重复");
}
