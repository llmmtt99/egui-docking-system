//! 浮窗平台层无头端到端测试：`InViewportWindowHost` + mock `PlatformHost` 在
//! `egui::Context::run_ui` 下驱动 `DockArea::show_space`。
//!
//! 覆盖：从主窗拖出成浮窗、点击切换显式 z-order、标题栏拖动回停主窗并销毁源窗、
//! 关闭按钮触发 `ClosePolicy::Hide` vs `Delete`、越界坐标按工作区夹取。

use docking_core::{
    project_with_min, Axis, ClosePolicy, DockSpace, Rect as CoreRect, SurfaceId, TabId, Tree, Vec2,
    WindowState,
};
use docking_egui::render::{self, HitMap};
use docking_egui::window::{title_bar_rect, title_close_rect};
use docking_egui::{
    DockArea, EguiStyle, FloatingWindowSpec, InViewportWindowHost, PlatformHost, TabViewer,
    ViewportMetrics, WindowFrameResult, WorkArea,
};
use docking_interaction::{
    apply_space_command, Config, DragState, Interaction, SpaceApplyEffect, SpaceApplyError,
    SpaceCommand,
};

const SEED: u64 = 0x12;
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

fn work_area() -> WorkArea {
    WorkArea::from_origin_size(Vec2::ZERO, Vec2::new(WIDTH, HEIGHT))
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

fn moved(pos: egui::Pos2) -> egui::Event {
    egui::Event::PointerMoved(pos)
}

struct Harness<H: PlatformHost> {
    ctx: egui::Context,
    space: DockSpace,
    interaction: Interaction,
    viewer: Tabs,
    style: EguiStyle,
    host: H,
    time: f64,
}

impl<H: PlatformHost> Harness<H> {
    fn new(space: DockSpace, host: H) -> Self {
        Self {
            ctx: egui::Context::default(),
            space,
            interaction: Interaction::new(Config {
                hit: docking_interaction::HitConfig {
                    mode: docking_interaction::DropOverlayMode::EdgeBand,
                    ..docking_interaction::HitConfig::default()
                },
                ..Config::default()
            }),
            viewer: Tabs::new(),
            style: EguiStyle::default(),
            host,
            time: 0.0,
        }
    }

    fn raw(&mut self, events: Vec<egui::Event>) -> egui::RawInput {
        self.time += 0.016;
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_max(
                egui::pos2(0.0, 0.0),
                egui::pos2(WIDTH, HEIGHT),
            )),
            events,
            time: Some(self.time),
            focused: true,
            ..Default::default()
        }
    }

    fn frame(
        &mut self,
        events: Vec<egui::Event>,
    ) -> Result<Vec<SpaceApplyEffect>, SpaceApplyError> {
        let raw = self.raw(events);
        let ctx = self.ctx.clone();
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
                "show_space 成功后空间不变量必须保持: {:?}",
                self.space.validate_all()
            );
        }
        outcome
    }

    /// 只读主 surface 的投影与渲染，取主面 tab / 内容命中区。
    fn probe_main_hits(&mut self) -> HitMap {
        let raw = self.raw(Vec::new());
        let ctx = self.ctx.clone();
        let style = self.style.clone();
        let space = &self.space;
        let viewer = &mut self.viewer;
        let mut hits = HitMap::default();
        let mut output = ctx.run_ui(raw, |ui| {
            let viewport = ui.available_rect_before_wrap();
            let core_viewport = CoreRect::from_min_max(
                Vec2::new(viewport.min.x, viewport.min.y),
                Vec2::new(viewport.max.x, viewport.max.y),
            );
            let layout =
                project_with_min(space.main(), core_viewport, &style.core_style(), |tab| {
                    viewer.min_size(tab)
                });
            hits = render::render(ui, space.main(), &layout, &style, viewer, SEED).hits;
        });
        output.textures_delta.clear();
        hits
    }
}

fn two_leaves(left: Vec<TabId>, right: Vec<TabId>) -> Tree {
    let mut tree = Tree::new_with_leaf(left).expect("left leaf");
    let root = tree.root().expect("root");
    tree.split_leaf(root, Axis::Horizontal, right, false)
        .expect("split");
    tree
}

fn window_close_center(pos: Vec2, size: Vec2, style: &EguiStyle) -> egui::Pos2 {
    let frame = egui::Rect::from_min_size(egui::pos2(pos.x, pos.y), egui::vec2(size.x, size.y));
    let title = title_bar_rect(frame, style);
    title_close_rect(title, style).center()
}

fn window_title_point(pos: Vec2, offset: Vec2) -> egui::Pos2 {
    egui::pos2(pos.x + offset.x, pos.y + offset.y)
}

// ---------------------------------------------------------------------------
// 拖出成浮窗
// ---------------------------------------------------------------------------

#[test]
fn dragging_tab_out_of_main_creates_floating_window() {
    let a = TabId::mint();
    let b = TabId::mint();
    let tree = Tree::new_with_leaf(vec![a, b]).expect("leaf");
    let mut harness = Harness::new(tree_dock(tree), InViewportWindowHost::new(work_area()));

    let hits = harness.probe_main_hits();
    let tab_rect = hits
        .tabs()
        .iter()
        .find(|hit| hit.tab == a)
        .expect("tab a hit")
        .rect;
    let start = tab_rect.center();
    let outside = egui::pos2(-30.0, 50.0);

    assert!(harness.frame(vec![press(start)]).expect("press").is_empty());
    assert!(harness
        .frame(vec![moved(outside)])
        .expect("drag move")
        .is_empty());
    assert!(matches!(
        harness.interaction.state(),
        DragState::DraggingTab { .. }
    ));

    let effects = harness.frame(vec![release(outside)]).expect("release");
    assert_eq!(harness.space.floating_count(), 1);
    let floating = harness.space.floating_ids_by_z_order()[0];
    assert_eq!(
        effects,
        vec![SpaceApplyEffect::FloatingCreated {
            surface: floating,
            tabs: vec![a],
        }]
    );
    let window = harness.space.floating(floating).expect("floating").window();
    // 指针在 (-30, 50) 越界，被工作区夹到 (0, 50)；默认浮窗尺寸来自核心。
    assert_eq!(window.pos, Vec2::new(0.0, 50.0));
    assert_eq!(window.size, WindowState::default().size);
    assert!(window.visible);
    assert_eq!(harness.space.focused(), Some(floating));
    assert_eq!(harness.space.main().tab_count(), 1);
    assert!(harness.space.main().find_tab(b).is_some());
    assert!(harness.space.main().find_tab(a).is_none());

    let record = harness
        .host
        .window_record(floating)
        .expect("host created floating window record");
    assert_eq!(record.pos, Vec2::new(0.0, 50.0));
    assert_eq!(record.size, WindowState::default().size);
    assert!(record.visible);
    assert_eq!(harness.host.z_order(), vec![floating]);

    // 下一帧应能正常渲染浮窗且不产生新命令。
    let effects = harness.frame(Vec::new()).expect("idle frame with floating");
    assert!(effects.is_empty());
    assert_eq!(harness.interaction.state(), &DragState::Idle);
}

fn tree_dock(tree: Tree) -> DockSpace {
    DockSpace::new(tree)
}

// ---------------------------------------------------------------------------
// z-order 切换
// ---------------------------------------------------------------------------

#[test]
fn clicking_floating_window_switches_explicit_z_order() {
    let a = TabId::mint();
    let b = TabId::mint();
    let c = TabId::mint();
    let mut space = DockSpace::new(Tree::new_with_leaf(vec![a, b, c]).expect("leaf"));
    let first = space
        .tear_out_tab(
            a,
            WindowState::new(Vec2::new(80.0, 80.0), Vec2::new(260.0, 180.0)),
        )
        .expect("tear out a");
    let second = space
        .tear_out_tab(
            b,
            WindowState::new(Vec2::new(440.0, 80.0), Vec2::new(260.0, 180.0)),
        )
        .expect("tear out b");
    assert_eq!(space.focused(), Some(second));
    let mut harness = Harness::new(space, InViewportWindowHost::new(work_area()));

    // 先渲染一帧建立 egui 窗口与宿主记录。
    assert!(harness.frame(Vec::new()).expect("initial frame").is_empty());
    assert_eq!(harness.host.z_order(), vec![second, first]);

    // 点击低层窗口 first 的内容区：置顶 + 聚焦。
    let body = egui::pos2(80.0 + 130.0, 80.0 + 120.0);
    let effects = harness.frame(vec![press(body)]).expect("press body");
    assert_eq!(
        effects,
        vec![SpaceApplyEffect::FocusChanged {
            focused: Some(first)
        }]
    );
    assert!(harness.space.is_in_front_of(first, second));
    assert_eq!(harness.space.focused(), Some(first));
    assert_eq!(harness.host.z_order(), vec![first, second]);
    assert_eq!(harness.host.focused(), Some(first));

    assert!(harness
        .frame(vec![release(body)])
        .expect("release body")
        .is_empty());
    assert_eq!(harness.space.floating_count(), 2);

    // 点击 second 的标题栏但不移动：置顶但绝不触发回停。
    let title_point = window_title_point(Vec2::new(440.0, 80.0), Vec2::new(60.0, 13.0));
    let effects = harness
        .frame(vec![press(title_point)])
        .expect("press title");
    assert_eq!(
        effects,
        vec![SpaceApplyEffect::FocusChanged {
            focused: Some(second)
        }]
    );
    assert!(matches!(
        harness.interaction.state(),
        DragState::DraggingWindow { surface, target: None, .. } if *surface == second
    ));
    let effects = harness
        .frame(vec![release(title_point)])
        .expect("release title");
    assert!(effects.is_empty(), "未移动就抬起不应回停");
    assert_eq!(harness.interaction.state(), &DragState::Idle);
    assert_eq!(harness.space.floating_count(), 2);
    assert!(harness.space.is_in_front_of(second, first));
    assert_eq!(harness.host.z_order(), vec![second, first]);
}

// ---------------------------------------------------------------------------
// 拖动浮窗标题栏回停主窗
// ---------------------------------------------------------------------------

#[test]
fn dragging_floating_title_to_main_docks_back_and_destroys_window() {
    let a = TabId::mint();
    let b = TabId::mint();
    let c = TabId::mint();
    let mut space = DockSpace::new(two_leaves(vec![a], vec![b, c]));
    let floating = space
        .tear_out_tab(
            c,
            WindowState::new(Vec2::new(450.0, 120.0), Vec2::new(280.0, 180.0)),
        )
        .expect("tear out c");
    let left_leaf = space.main().find_tab(a).expect("left leaf").0;
    let mut harness = Harness::new(space, InViewportWindowHost::new(work_area()));
    assert!(harness.frame(Vec::new()).expect("initial frame").is_empty());

    let title_point = window_title_point(Vec2::new(450.0, 120.0), Vec2::new(40.0, 13.0));
    let target_point = egui::pos2(198.0, 300.0);
    assert!(harness
        .frame(vec![press(title_point)])
        .expect("press title")
        .is_empty());
    assert!(matches!(
        harness.interaction.state(),
        DragState::DraggingWindow { surface, .. } if *surface == floating
    ));

    let effects = harness
        .frame(vec![moved(target_point)])
        .expect("move window");
    assert_eq!(
        effects,
        vec![SpaceApplyEffect::Updated],
        "移动浮窗产出 SetWindowGeometry"
    );
    let window = harness
        .space
        .floating(floating)
        .expect("still floating")
        .window();
    assert_eq!(window.pos, Vec2::new(158.0, 287.0));
    assert!(matches!(
        harness.interaction.state(),
        DragState::DraggingWindow {
            target: Some(docking_interaction::SurfaceDropTarget::Main(
                docking_interaction::DropTarget::Append { leaf }
            )),
            ..
        } if *leaf == left_leaf
    ));

    let effects = harness
        .frame(vec![release(target_point)])
        .expect("release to dock");
    assert_eq!(
        effects,
        vec![SpaceApplyEffect::WindowDockedBack {
            surface: floating,
            target_leaf: left_leaf,
        }]
    );
    assert!(harness.space.floating(floating).is_none());
    assert_eq!(harness.space.floating_count(), 0);
    assert_eq!(harness.space.focused(), None);
    assert_eq!(
        harness.space.main().leaf_tabs(left_leaf),
        Some(&[a, c][..]),
        "回停后 tab 并入目标叶子"
    );
    assert!(harness.space.main().find_tab(c).is_some(), "内容先迁回主树");
    assert!(harness.host.window_record(floating).is_none());
    assert!(harness.host.z_order().is_empty());
    assert_eq!(harness.interaction.state(), &DragState::Idle);
}

// ---------------------------------------------------------------------------
// 关闭策略：Hide vs Delete
// ---------------------------------------------------------------------------

#[test]
fn close_button_triggers_hide_or_delete_by_policy() {
    let a = TabId::mint();
    let b = TabId::mint();
    let c = TabId::mint();
    let mut space = DockSpace::new(Tree::new_with_leaf(vec![a, b, c]).expect("leaf"));
    let hidden = space
        .tear_out_tab(
            a,
            WindowState::new(Vec2::new(60.0, 80.0), Vec2::new(260.0, 180.0)),
        )
        .expect("tear out a");
    let deleted = space
        .tear_out_tab(
            b,
            WindowState::new(Vec2::new(400.0, 80.0), Vec2::new(260.0, 180.0)),
        )
        .expect("tear out b");
    space
        .set_close_policy(deleted, ClosePolicy::Delete)
        .expect("delete policy");
    let mut harness = Harness::new(space, InViewportWindowHost::new(work_area()));
    assert!(harness.frame(Vec::new()).expect("initial frame").is_empty());

    // 关闭隐藏策略窗口：内容保留、宿主隐藏而非销毁。
    let style = harness.style.clone();
    let close_hidden = window_close_center(Vec2::new(60.0, 80.0), Vec2::new(260.0, 180.0), &style);
    let effects = harness
        .frame(vec![press(close_hidden)])
        .expect("press close hidden");
    assert_eq!(
        effects,
        vec![SpaceApplyEffect::FloatingClosed {
            surface: hidden,
            policy: ClosePolicy::Hide,
            destroyed: false,
        }]
    );
    assert!(harness
        .frame(vec![release(close_hidden)])
        .expect("release close hidden")
        .is_empty());
    assert!(harness.space.floating(hidden).is_some());
    assert!(
        !harness
            .space
            .floating(hidden)
            .expect("hidden")
            .window()
            .visible
    );
    let record = harness
        .host
        .window_record(hidden)
        .expect("Hide 保留宿主记录");
    assert!(!record.visible);
    assert!(harness
        .frame(Vec::new())
        .expect("idle after hide")
        .is_empty());

    // 关闭删除策略窗口：外壳与内容都销毁，宿主销毁记录。
    let close_deleted =
        window_close_center(Vec2::new(400.0, 80.0), Vec2::new(260.0, 180.0), &style);
    let effects = harness
        .frame(vec![press(close_deleted)])
        .expect("press close delete");
    assert_eq!(
        effects,
        vec![SpaceApplyEffect::FloatingClosed {
            surface: deleted,
            policy: ClosePolicy::Delete,
            destroyed: true,
        }]
    );
    assert!(harness
        .frame(vec![release(close_deleted)])
        .expect("release close delete")
        .is_empty());
    assert!(harness.space.floating(deleted).is_none());
    assert!(
        harness.host.window_record(deleted).is_none(),
        "Delete 销毁宿主窗口"
    );
    assert!(harness.space.main().find_tab(b).is_none());
    assert!(harness.space.main().find_tab(c).is_some());

    // 恢复被隐藏的浮窗：重新显示并同步到宿主。
    apply_space_command(
        &mut harness.space,
        SpaceCommand::ReopenFloating { surface: hidden },
    )
    .expect("reopen hidden");
    let effects = harness.frame(Vec::new()).expect("frame after reopen");
    assert!(effects.is_empty());
    assert!(
        harness
            .space
            .floating(hidden)
            .expect("hidden")
            .window()
            .visible
    );
    assert!(harness.host.window_record(hidden).expect("record").visible);
    assert_eq!(harness.host.z_order(), vec![hidden]);
}

// ---------------------------------------------------------------------------
// 越界几何按工作区夹取
// ---------------------------------------------------------------------------

#[test]
fn out_of_bounds_floating_geometry_is_clamped_to_work_area() {
    let a = TabId::mint();
    let b = TabId::mint();
    let mut space = DockSpace::new(two_leaves(vec![a], vec![b]));
    let floating = space
        .tear_out_tab(
            b,
            WindowState::new(Vec2::new(-200.0, -150.0), Vec2::new(300.0, 200.0)),
        )
        .expect("tear out b");
    // 核心层允许负位置，越界夹取属于平台层职责。
    assert_eq!(
        space.floating(floating).expect("floating").window().pos,
        Vec2::new(-200.0, -150.0)
    );
    let mut harness = Harness::new(space, InViewportWindowHost::new(work_area()));

    let effects = harness.frame(Vec::new()).expect("clamp frame");
    assert_eq!(effects, vec![SpaceApplyEffect::Updated]);
    let window = harness.space.floating(floating).expect("floating").window();
    assert_eq!(window.pos, Vec2::ZERO);
    assert_eq!(window.size, Vec2::new(300.0, 200.0));
    let record = harness.host.window_record(floating).expect("record");
    assert_eq!(record.pos, Vec2::ZERO);

    // 拖到屏幕右下方之外：位置被夹到 work_area - size。
    let title_point = window_title_point(Vec2::ZERO, Vec2::new(10.0, 10.0));
    assert!(harness
        .frame(vec![press(title_point)])
        .expect("press title")
        .is_empty());
    let far = egui::pos2(2000.0, 2000.0);
    let effects = harness.frame(vec![moved(far)]).expect("move far");
    assert_eq!(effects, vec![SpaceApplyEffect::Updated]);
    let window = harness.space.floating(floating).expect("floating").window();
    assert_eq!(window.pos, Vec2::new(500.0, 400.0));
    assert!(window.pos.x + window.size.x <= WIDTH + 1e-4);
    assert!(window.pos.y + window.size.y <= HEIGHT + 1e-4);
    let record = harness.host.window_record(floating).expect("record");
    assert_eq!(record.pos, Vec2::new(500.0, 400.0));

    // 松手：落点在所有 surface 之外，不回停。
    let effects = harness.frame(vec![release(far)]).expect("release far");
    assert!(effects.is_empty());
    assert!(harness.space.floating(floating).is_some());
    assert_eq!(harness.interaction.state(), &DragState::Idle);
}

// ---------------------------------------------------------------------------
// mock PlatformHost 生命周期与调用顺序
// ---------------------------------------------------------------------------

#[derive(Debug, PartialEq)]
enum HostEvent {
    Hide(SurfaceId),
    Show(SurfaceId),
    Destroy(SurfaceId),
    SetGeometry(SurfaceId),
    Sync(Vec<SurfaceId>, Option<SurfaceId>),
}

struct MockHost {
    renderer: InViewportWindowHost,
    events: Vec<HostEvent>,
    last_order: Vec<SurfaceId>,
    last_focused: Option<SurfaceId>,
    pending_close: Vec<SurfaceId>,
}

impl MockHost {
    fn new(work_area: WorkArea) -> Self {
        Self {
            renderer: InViewportWindowHost::with_metrics(work_area, ViewportMetrics::default()),
            events: Vec::new(),
            last_order: Vec::new(),
            last_focused: None,
            pending_close: Vec::new(),
        }
    }
}

impl PlatformHost for MockHost {
    fn viewport_metrics(&self) -> ViewportMetrics {
        self.renderer.viewport_metrics()
    }

    fn work_area(&self) -> WorkArea {
        self.renderer.work_area()
    }

    fn ensure_window(&mut self, spec: &FloatingWindowSpec) {
        self.renderer.ensure_window(spec);
    }

    fn set_window_geometry(&mut self, surface: SurfaceId, pos: Vec2, size: Vec2) {
        self.events.push(HostEvent::SetGeometry(surface));
        self.renderer.set_window_geometry(surface, pos, size);
    }

    fn hide_window(&mut self, surface: SurfaceId) {
        self.events.push(HostEvent::Hide(surface));
        self.renderer.hide_window(surface);
    }

    fn show_window(&mut self, surface: SurfaceId) {
        self.events.push(HostEvent::Show(surface));
        self.renderer.show_window(surface);
    }

    fn destroy_window(&mut self, surface: SurfaceId) {
        self.events.push(HostEvent::Destroy(surface));
        self.renderer.destroy_window(surface);
    }

    fn sync_z_order(&mut self, order_front_to_back: &[SurfaceId], focused: Option<SurfaceId>) {
        self.last_order = order_front_to_back.to_vec();
        self.last_focused = focused;
        self.events
            .push(HostEvent::Sync(order_front_to_back.to_vec(), focused));
        self.renderer.sync_z_order(order_front_to_back, focused);
    }

    fn take_close_requests(&mut self) -> Vec<SurfaceId> {
        let mut requests = std::mem::take(&mut self.pending_close);
        requests.extend(self.renderer.take_close_requests());
        requests
    }

    fn show_windows(
        &mut self,
        ctx: &egui::Context,
        windows: &[FloatingWindowSpec],
        draw: &mut dyn FnMut(&mut egui::Ui, &FloatingWindowSpec, &mut WindowFrameResult),
    ) {
        self.renderer.show_windows(ctx, windows, draw);
    }
}

#[test]
fn mock_platform_host_observes_hide_destroy_and_dock_back_ordering() {
    let a = TabId::mint();
    let b = TabId::mint();
    let c = TabId::mint();
    let mut space = DockSpace::new(Tree::new_with_leaf(vec![a, b, c]).expect("leaf"));
    let hidden = space
        .tear_out_tab(
            a,
            WindowState::new(Vec2::new(60.0, 80.0), Vec2::new(260.0, 180.0)),
        )
        .expect("tear out a");
    let deleted = space
        .tear_out_tab(
            b,
            WindowState::new(Vec2::new(400.0, 80.0), Vec2::new(260.0, 180.0)),
        )
        .expect("tear out b");
    space
        .set_close_policy(deleted, ClosePolicy::Delete)
        .expect("delete policy");
    let mut harness = Harness::new(space, MockHost::new(work_area()));
    assert!(harness.frame(Vec::new()).expect("initial frame").is_empty());
    assert_eq!(harness.host.last_order, vec![deleted, hidden]);
    assert_eq!(harness.host.last_focused, Some(deleted));
    harness.host.events.clear();

    let style = harness.style.clone();
    // Hide 策略：宿主收到 Hide 而非 Destroy。
    let close_hidden = window_close_center(Vec2::new(60.0, 80.0), Vec2::new(260.0, 180.0), &style);
    let effects = harness
        .frame(vec![press(close_hidden)])
        .expect("press hidden");
    assert!(matches!(
        effects.as_slice(),
        [SpaceApplyEffect::FloatingClosed {
            surface,
            policy: ClosePolicy::Hide,
            destroyed: false,
        }] if *surface == hidden
    ));
    assert!(harness
        .frame(vec![release(close_hidden)])
        .expect("release hidden")
        .is_empty());
    assert!(harness.host.events.contains(&HostEvent::Hide(hidden)));
    assert!(!harness.host.events.contains(&HostEvent::Destroy(hidden)));
    assert!(harness.space.floating(hidden).is_some());
    harness.host.events.clear();

    // Delete 策略：宿主收到 Destroy，核心已先销毁浮窗。
    let close_deleted =
        window_close_center(Vec2::new(400.0, 80.0), Vec2::new(260.0, 180.0), &style);
    let effects = harness
        .frame(vec![press(close_deleted)])
        .expect("press delete");
    assert!(matches!(
        effects.as_slice(),
        [SpaceApplyEffect::FloatingClosed {
            surface,
            policy: ClosePolicy::Delete,
            destroyed: true,
        }] if *surface == deleted
    ));
    assert!(harness
        .frame(vec![release(close_deleted)])
        .expect("release delete")
        .is_empty());
    assert!(harness.host.events.contains(&HostEvent::Destroy(deleted)));
    assert!(harness.space.floating(deleted).is_none());
    harness.host.events.clear();

    // 重新显示被隐藏的浮窗：应用层提交 ReopenFloating 后，下一帧同步宿主可见性。
    apply_space_command(
        &mut harness.space,
        SpaceCommand::ReopenFloating { surface: hidden },
    )
    .expect("reopen");
    assert!(harness.frame(Vec::new()).expect("reopen frame").is_empty());
    assert!(
        harness
            .host
            .renderer
            .window_record(hidden)
            .expect("record")
            .visible
    );
    assert_eq!(harness.host.last_order, vec![hidden]);
    harness.host.events.clear();

    // 拖动回停主面：DockBackWindow 生效后宿主才销毁源窗。
    let a2 = TabId::mint();
    let b2 = TabId::mint();
    let mut space2 = DockSpace::new(Tree::new_with_leaf(vec![a2]).expect("leaf"));
    let root2 = space2.main().root().expect("root");
    space2
        .main_mut()
        .split_leaf(root2, Axis::Horizontal, vec![b2], false)
        .expect("split");
    let floating = space2
        .tear_out_tab(
            b2,
            WindowState::new(Vec2::new(450.0, 120.0), Vec2::new(280.0, 180.0)),
        )
        .expect("tear out b2");
    let mut harness2 = Harness::new(space2, MockHost::new(work_area()));
    assert!(harness2
        .frame(Vec::new())
        .expect("initial frame 2")
        .is_empty());
    harness2.host.events.clear();

    let title_point = window_title_point(Vec2::new(450.0, 120.0), Vec2::new(40.0, 13.0));
    let target_point = egui::pos2(198.0, 300.0);
    assert!(harness2
        .frame(vec![press(title_point)])
        .expect("press")
        .is_empty());
    let effects = harness2.frame(vec![moved(target_point)]).expect("move");
    assert_eq!(effects, vec![SpaceApplyEffect::Updated]);
    assert!(harness2
        .host
        .events
        .contains(&HostEvent::SetGeometry(floating)));
    let effects = harness2
        .frame(vec![release(target_point)])
        .expect("dock back");
    assert!(matches!(
        effects.as_slice(),
        [SpaceApplyEffect::WindowDockedBack { surface, .. }] if *surface == floating
    ));
    // 核心先完成回停并销毁浮窗外壳，随后 PlatformHost 才销毁窗口记录。
    assert!(harness2.space.floating(floating).is_none());
    assert!(harness2.host.events.contains(&HostEvent::Destroy(floating)));
    assert!(harness2.host.renderer.window_record(floating).is_none());
    assert!(harness2.host.last_order.is_empty());
    assert_eq!(harness2.space.main().tab_count(), 2);
}
