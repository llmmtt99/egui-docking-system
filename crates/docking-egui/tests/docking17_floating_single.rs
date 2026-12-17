//! 缺陷 2 回归（单视口 `InViewportWindowHost` 后端）：
//! 浮窗拖出后仍可反复拖动标题栏移动 / 回停，浮窗内的标签页也能再次拖起、
//! 拆成新浮窗并回停主窗口。

use docking_core::{
    project_with_min, Axis, DockSpace, Layout, Rect as CoreRect, SurfaceId, TabId, Tree, Vec2,
    WindowState,
};
use docking_egui::overlay::{compass_layout, CompassOption};
use docking_egui::render::HitMap;
use docking_egui::window::content_rect;
use docking_egui::{DockArea, EguiStyle, InViewportWindowHost, TabViewer, WorkArea};
use docking_interaction::{
    Config, DragState, DropTarget, Interaction, SpaceApplyEffect, SpaceApplyError,
    SurfaceDropTarget,
};

const SEED: u64 = 0x17_51;
const WIDTH: f32 = 800.0;
const HEIGHT: f32 = 600.0;

struct Tabs;

impl TabViewer for Tabs {
    fn title(&mut self, tab: TabId) -> String {
        format!("tab {}", tab.index())
    }

    fn ui(&mut self, ui: &mut egui::Ui, _tab: TabId) {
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

fn two_leaves(left: Vec<TabId>, right: Vec<TabId>) -> Tree {
    let mut tree = Tree::new_with_leaf(left).expect("left leaf");
    let root = tree.root().expect("root");
    tree.split_leaf(root, Axis::Horizontal, right, false)
        .expect("split");
    tree
}

fn main_layout(space: &DockSpace, style: &EguiStyle) -> Layout {
    project_with_min(
        space.main(),
        CoreRect::from_min_max(Vec2::ZERO, Vec2::new(WIDTH, HEIGHT)),
        &style.core_style(),
        |_| Vec2::new(60.0, 40.0),
    )
}

struct Harness {
    ctx: egui::Context,
    space: DockSpace,
    interaction: Interaction,
    viewer: Tabs,
    style: EguiStyle,
    host: InViewportWindowHost,
    time: f64,
}

impl Harness {
    fn new(space: DockSpace) -> Self {
        Self {
            ctx: egui::Context::default(),
            space,
            interaction: Interaction::new(Config::default()),
            viewer: Tabs,
            style: EguiStyle::default(),
            host: InViewportWindowHost::new(work_area()),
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
            hits =
                docking_egui::render::render(ui, space.main(), &layout, &style, viewer, SEED).hits;
        });
        output.textures_delta.clear();
        hits
    }

    fn floating_title_point(&self, surface: SurfaceId) -> egui::Pos2 {
        let window = self
            .space
            .floating(surface)
            .expect("floating surface")
            .window();
        egui::pos2(
            window.pos.x + 40.0,
            window.pos.y + self.style.window_title_height * 0.5,
        )
    }

    fn floating_tab_point(&self, surface: SurfaceId) -> egui::Pos2 {
        let floating = self.space.floating(surface).expect("floating surface");
        let window = *floating.window();
        let frame = docking_core::Rect::from_origin_size(window.pos, window.size);
        let content = content_rect(frame, &self.style);
        let layout = project_with_min(floating.tree(), content, &self.style.core_style(), |_| {
            Vec2::new(60.0, 40.0)
        });
        let leaf = floating.tree().root().expect("floating leaf");
        let bar = layout.tab_bar_of(leaf).expect("floating tab bar");
        egui::pos2(bar.min.x + 30.0, (bar.min.y + bar.max.y) * 0.5)
    }
}

fn tear_out_c(harness: &mut Harness) -> SurfaceId {
    let a = TabId::mint();
    let b = TabId::mint();
    let c = TabId::mint();
    let tree = two_leaves(vec![a], vec![b, c]);
    *harness = Harness::new(DockSpace::new(tree));
    let _ = harness.frame(Vec::new());
    let hits = harness.probe_main_hits();
    let tab_rect = hits
        .tabs()
        .iter()
        .find(|hit| hit.tab == c)
        .expect("tab c hit")
        .rect;
    let outside = egui::pos2(-30.0, 80.0);
    assert!(harness
        .frame(vec![press(tab_rect.center())])
        .expect("press c")
        .is_empty());
    assert!(harness
        .frame(vec![moved(outside)])
        .expect("drag c out")
        .is_empty());
    let effects = harness
        .frame(vec![release(outside)])
        .expect("release c outside");
    match effects.as_slice() {
        [SpaceApplyEffect::FloatingCreated { surface, tabs }] => {
            assert_eq!(tabs, &vec![c]);
            *surface
        }
        other => panic!("expected FloatingCreated, got {other:?}"),
    }
}

#[test]
fn single_viewport_repeated_window_drag_and_dock_back_after_tear_out() {
    let mut harness = Harness::new(DockSpace::new(two_leaves(
        vec![TabId::mint()],
        vec![TabId::mint(), TabId::mint()],
    )));
    let floating = tear_out_c(&mut harness);
    // 避免 tear_out_c 生成的初始 tab 与新建 harness 不一致：直接检查浮窗存在。
    assert!(harness.space.floating(floating).is_some());
    assert!(harness.frame(Vec::new()).expect("idle frame").is_empty());

    // 第一次拖动浮窗标题栏：移到屏幕右下方之外，被工作区夹取，松手不回停。
    let title = harness.floating_title_point(floating);
    assert!(harness
        .frame(vec![press(title)])
        .expect("press title")
        .is_empty());
    assert!(matches!(
        harness.interaction.state(),
        DragState::DraggingWindow { surface, .. } if *surface == floating
    ));
    let far = egui::pos2(2000.0, 2000.0);
    let effects = harness.frame(vec![moved(far)]).expect("move window far");
    assert_eq!(effects, vec![SpaceApplyEffect::Updated]);
    let size = harness
        .space
        .floating(floating)
        .expect("still floating")
        .window()
        .size;
    let expected_pos = Vec2::new(WIDTH - size.x, HEIGHT - size.y);
    {
        let window = harness
            .space
            .floating(floating)
            .expect("still floating")
            .window();
        assert!((window.pos.x - expected_pos.x).abs() < 1e-4);
        assert!((window.pos.y - expected_pos.y).abs() < 1e-4);
    }
    assert_eq!(
        harness
            .host
            .window_record(floating)
            .expect("host record")
            .pos,
        expected_pos
    );
    let effects = harness.frame(vec![release(far)]).expect("release far");
    assert!(effects.is_empty(), "落在所有 surface 之外不应回停");
    assert_eq!(harness.interaction.state(), &DragState::Idle);
    assert!(harness.space.floating(floating).is_some());

    // 第二次拖动同一个浮窗：回停到主面左叶并合并。
    let a_leaf = harness
        .space
        .main()
        .find_tab(
            harness
                .space
                .main()
                .iter_leaves()
                .find_map(|(_, node)| match node {
                    docking_core::Node::Leaf { tabs, .. } => tabs.first().copied(),
                    _ => None,
                })
                .expect("main tab"),
        )
        .expect("main leaf")
        .0;
    let layout = main_layout(&harness.space, &harness.style);
    let left_content = layout.rect_of(a_leaf).expect("left rect");
    let left_bar = layout.tab_bar_of(a_leaf).expect("left bar");
    let left_frame = egui::Rect::from_min_max(
        egui::pos2(
            left_content.min.x.min(left_bar.min.x),
            left_content.min.y.min(left_bar.min.y),
        ),
        egui::pos2(
            left_content.max.x.max(left_bar.max.x),
            left_content.max.y.max(left_bar.max.y),
        ),
    );
    let target = compass_layout(left_frame, &harness.style)
        .rect(CompassOption::Center)
        .center();
    let title = harness.floating_title_point(floating);
    assert!(harness
        .frame(vec![press(title)])
        .expect("press title again")
        .is_empty());
    let effects = harness
        .frame(vec![moved(target)])
        .expect("move back to main");
    assert_eq!(effects, vec![SpaceApplyEffect::Updated]);
    assert!(matches!(
        harness.interaction.state(),
        DragState::DraggingWindow {
            target: Some(SurfaceDropTarget::Main(DropTarget::Append { leaf })),
            ..
        } if *leaf == a_leaf
    ));
    let effects = harness
        .frame(vec![release(target)])
        .expect("release dock back");
    assert_eq!(
        effects,
        vec![SpaceApplyEffect::WindowDockedBack {
            surface: floating,
            target_leaf: a_leaf,
        }]
    );
    assert!(harness.space.floating(floating).is_none());
    assert!(harness.host.window_record(floating).is_none());
    assert_eq!(
        harness
            .space
            .main()
            .leaf_tabs(a_leaf)
            .expect("left tabs")
            .len(),
        2
    );
    assert_eq!(harness.interaction.state(), &DragState::Idle);
    assert!(harness
        .frame(Vec::new())
        .expect("idle after dock")
        .is_empty());
}

#[test]
fn single_viewport_floating_tab_click_refloat_and_dock_back() {
    let (a, b, c) = (TabId::mint(), TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(two_leaves(vec![a], vec![b, c]));
    let old = space
        .tear_out_tab(
            c,
            WindowState::new(Vec2::new(200.0, 80.0), Vec2::new(280.0, 180.0)),
        )
        .expect("tear out c");
    let right_leaf = space.main().find_tab(b).expect("right leaf").0;
    let mut harness = Harness::new(space);
    assert!(harness.frame(Vec::new()).expect("warmup").is_empty());
    assert!(harness.host.window_record(old).is_some());

    // 1) 点击浮窗 tab 原地松手：不应产出会失败的 Activate，浮窗保持不变。
    let tab_point = harness.floating_tab_point(old);
    assert!(harness
        .frame(vec![press(tab_point)])
        .expect("press floating tab")
        .is_empty());
    assert!(matches!(
        harness.interaction.state(),
        DragState::Pending { tab, .. } if *tab == c
    ));
    assert_eq!(
        harness
            .frame(vec![release(tab_point)])
            .expect("release floating tab"),
        vec![SpaceApplyEffect::Updated]
    );
    assert_eq!(harness.interaction.state(), &DragState::Idle);
    assert!(harness.space.floating(old).is_some());

    // 2) 把浮窗里的 tab 再次拖出成新的浮窗：旧单 tab 浮窗被销毁、新浮窗替代它。
    let outside = egui::pos2(-40.0, 300.0);
    assert!(harness
        .frame(vec![press(tab_point)])
        .expect("press floating tab to drag")
        .is_empty());
    assert!(harness
        .frame(vec![moved(outside)])
        .expect("drag floating tab out")
        .is_empty());
    assert!(matches!(
        harness.interaction.state(),
        DragState::DraggingTab {
            tab,
            surface_target: Some(SurfaceDropTarget::Float { .. }),
            ..
        } if *tab == c
    ));
    let effects = harness
        .frame(vec![release(outside)])
        .expect("release floating tab outside");
    let new = match effects.as_slice() {
        [SpaceApplyEffect::FloatingCreated { surface, tabs }] => {
            assert_eq!(tabs, &vec![c]);
            *surface
        }
        other => panic!("expected FloatingCreated, got {other:?}"),
    };
    assert_ne!(new, old);
    assert!(harness.space.floating(old).is_none());
    assert!(harness.space.floating(new).is_some());
    assert!(harness.host.window_record(old).is_none());
    assert!(harness.host.window_record(new).is_some());
    assert_eq!(harness.space.floating_count(), 1);
    assert_eq!(harness.interaction.state(), &DragState::Idle);

    // 3) 再把新浮窗里的 tab 拖回主面右叶：整窗回停并销毁新浮窗。
    let layout = main_layout(&harness.space, &harness.style);
    let right_content = layout.rect_of(right_leaf).expect("right rect");
    let right_bar = layout.tab_bar_of(right_leaf).expect("right bar");
    let right_frame = egui::Rect::from_min_max(
        egui::pos2(
            right_content.min.x.min(right_bar.min.x),
            right_content.min.y.min(right_bar.min.y),
        ),
        egui::pos2(
            right_content.max.x.max(right_bar.max.x),
            right_content.max.y.max(right_bar.max.y),
        ),
    );
    let target = compass_layout(right_frame, &harness.style)
        .rect(CompassOption::Center)
        .center();
    let tab_point = harness.floating_tab_point(new);
    assert!(harness
        .frame(vec![press(tab_point)])
        .expect("press new floating tab")
        .is_empty());
    let _ = harness
        .frame(vec![moved(target)])
        .expect("move tab over main");
    assert!(matches!(
        harness.interaction.state(),
        DragState::DraggingTab {
            tab,
            surface_target: Some(SurfaceDropTarget::Main(DropTarget::Append { leaf })),
            ..
        } if *tab == c && *leaf == right_leaf
    ));
    let effects = harness
        .frame(vec![release(target)])
        .expect("release tab on main");
    assert_eq!(
        effects,
        vec![SpaceApplyEffect::WindowDockedBack {
            surface: new,
            target_leaf: right_leaf,
        }]
    );
    assert!(harness.space.floating(new).is_none());
    assert_eq!(harness.space.floating_count(), 0);
    assert!(harness.space.main().find_tab(c).is_some());
    assert!(harness.host.window_record(new).is_none());
    assert!(harness
        .frame(Vec::new())
        .expect("idle after dock")
        .is_empty());
}
