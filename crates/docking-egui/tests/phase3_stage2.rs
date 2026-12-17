//! Stage 2 egui 适配层回归：整叶手柄渲染与拖动、Compass 未命中
//! 回落 Float、多叶根外缘 4 键、浮窗内 tab 激活 / 关闭 / 分隔条调整与双击复位、
//! NativeViewportHost 外部定位 / min_size / outer_rect 回读同步。

use std::sync::{Arc, Mutex};

use docking_core::{
    project_with_min, Axis, DockSpace, Layout, LeafDropPolicy, LeafPolicy, NodeId,
    Rect as CoreRect, SurfaceId, TabId, Tree, Vec2, WindowState,
};
use docking_egui::overlay::{compass_layout, CompassOption};
use docking_egui::render::{self, HitMap};
use docking_egui::window::content_rect;
use docking_egui::{
    DockArea, EguiStyle, InViewportWindowHost, NativeViewportHost, PlatformHost, TabViewer,
    WorkArea,
};
use docking_interaction::{
    root_compass_geometry, DropTarget, SpaceApplyEffect, SpaceApplyError, SpaceCommand,
    SurfaceDropTarget,
};

type Fill = (egui::Rect, egui::Color32);
type FrameOutcome = (Result<Vec<SpaceApplyEffect>, SpaceApplyError>, Vec<Fill>);

const SEED: u64 = 0x21_0E11;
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

fn core_rect(rect: egui::Rect) -> CoreRect {
    CoreRect::from_min_max(
        Vec2::new(rect.min.x, rect.min.y),
        Vec2::new(rect.max.x, rect.max.y),
    )
}

fn egui_rect(rect: CoreRect) -> egui::Rect {
    egui::Rect::from_min_max(
        egui::pos2(rect.min.x, rect.min.y),
        egui::pos2(rect.max.x, rect.max.y),
    )
}

fn leaf_frame(layout: &Layout, leaf: NodeId) -> egui::Rect {
    let content = egui_rect(layout.rect_of(leaf).expect("content"));
    let bar = egui_rect(layout.tab_bar_of(leaf).expect("bar"));
    content.union(bar)
}

fn two_leaves(left: Vec<TabId>, right: Vec<TabId>) -> Tree {
    let mut tree = Tree::new_with_leaf(left).expect("left leaf");
    let root = tree.root().expect("root");
    tree.split_leaf(root, Axis::Horizontal, right, false)
        .expect("split");
    tree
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

#[test]
fn leaf_drag_handle_is_rendered_reserved_and_hit_testable() {
    let tabs: Vec<TabId> = (0..12).map(|_| TabId::mint()).collect();
    let tree = Tree::new_with_leaf(tabs).expect("leaf");
    let leaf = tree.root().expect("root");
    let style = EguiStyle {
        tab_min_width: 60.0,
        ..EguiStyle::default()
    };
    let ctx = egui::Context::default();
    let mut hits = HitMap::default();
    let mut output = ctx.run_ui(
        egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_max(
                egui::pos2(0.0, 0.0),
                egui::pos2(300.0, 200.0),
            )),
            ..Default::default()
        },
        |ui| {
            let viewport = ui.available_rect_before_wrap();
            let layout = project_with_min(&tree, core_rect(viewport), &style.core_style(), |_| {
                Vec2::new(60.0, 40.0)
            });
            hits = render::render(ui, &tree, &layout, &style, &mut Tabs, SEED).hits;
        },
    );
    output.textures_delta.clear();
    let handles = hits.leaf_handles();
    assert_eq!(handles.len(), 1);
    assert_eq!(handles[0].leaf, leaf);
    assert!(
        handles[0].rect.width() >= 24.0 - 0.01,
        "Tab 占满时仍应预留至少 24pt 整叶手柄，实际 {}",
        handles[0].rect.width()
    );
    let center = handles[0].rect.center();
    assert_eq!(
        hits.pointer_hit(Vec2::new(center.x, center.y)),
        docking_interaction::PointerHit::LeafDragHandle { leaf }
    );
}

struct Harness {
    ctx: egui::Context,
    space: DockSpace,
    interaction: docking_interaction::Interaction,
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
            interaction: docking_interaction::Interaction::new(
                docking_interaction::Config::default(),
            ),
            viewer: Tabs,
            style: EguiStyle::default(),
            host: InViewportWindowHost::new(work_area()),
            time: 0.0,
        }
    }

    fn frame_full(&mut self, events: Vec<egui::Event>) -> FrameOutcome {
        self.time += 0.016;
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_max(
                egui::pos2(0.0, 0.0),
                egui::pos2(WIDTH, HEIGHT),
            )),
            events,
            time: Some(self.time),
            focused: true,
            ..Default::default()
        };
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
        let mut fills = Vec::new();
        fn collect(shape: &egui::Shape, out: &mut Vec<Fill>) {
            match shape {
                egui::Shape::Rect(r) => out.push((r.rect, r.fill)),
                egui::Shape::Vec(shapes) => {
                    for shape in shapes {
                        collect(shape, out);
                    }
                }
                _ => {}
            }
        }
        for clipped in &output.shapes {
            collect(&clipped.shape, &mut fills);
        }
        output.textures_delta.clear();
        if outcome.is_ok() {
            assert!(
                self.space.validate_all().is_ok(),
                "{:?}",
                self.space.validate_all()
            );
        }
        (outcome, fills)
    }

    fn frame(
        &mut self,
        events: Vec<egui::Event>,
    ) -> Result<Vec<SpaceApplyEffect>, SpaceApplyError> {
        self.frame_full(events).0
    }

    fn probe_main_hits(&mut self) -> HitMap {
        self.time += 0.016;
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_max(
                egui::pos2(0.0, 0.0),
                egui::pos2(WIDTH, HEIGHT),
            )),
            time: Some(self.time),
            focused: true,
            ..Default::default()
        };
        let ctx = self.ctx.clone();
        let style = self.style.clone();
        let space = &self.space;
        let viewer = &mut self.viewer;
        let mut hits = HitMap::default();
        let mut output = ctx.run_ui(raw, |ui| {
            let viewport = ui.available_rect_before_wrap();
            let layout = project_with_min(
                space.main(),
                core_rect(viewport),
                &style.core_style(),
                |tab| viewer.min_size(tab),
            );
            hits = render::render(ui, space.main(), &layout, &style, viewer, SEED).hits;
        });
        output.textures_delta.clear();
        hits
    }
}

fn main_layout(space: &DockSpace, style: &EguiStyle) -> Layout {
    project_with_min(
        space.main(),
        CoreRect::from_min_max(Vec2::ZERO, Vec2::new(WIDTH, HEIGHT)),
        &style.core_style(),
        |_| Vec2::new(60.0, 40.0),
    )
}

#[test]
fn leaf_handle_drag_merges_whole_leaf_and_root_outer_compass_splits() {
    // 1) 整叶拖到右叶罗盘中心：整叶并入。
    let left_tabs = vec![TabId::mint(), TabId::mint()];
    let right_tab = TabId::mint();
    let mut harness = Harness::new(DockSpace::new(two_leaves(
        left_tabs.clone(),
        vec![right_tab],
    )));
    assert!(harness.frame(Vec::new()).expect("warmup").is_empty());
    let hits = harness.probe_main_hits();
    let handle = hits
        .leaf_handles()
        .iter()
        .find(|hit| {
            harness
                .space
                .main()
                .leaf_tabs(hit.leaf)
                .is_some_and(|tabs| tabs == left_tabs.as_slice())
        })
        .expect("left leaf handle");
    let handle_point = handle.rect.center();
    let right_leaf = harness
        .space
        .main()
        .find_tab(right_tab)
        .expect("right leaf")
        .0;
    let layout = main_layout(&harness.space, &harness.style);
    let right_frame = leaf_frame(&layout, right_leaf);
    let right_center = compass_layout(right_frame, &harness.style)
        .rect(CompassOption::Center)
        .center();
    assert!(harness
        .frame(vec![press(handle_point)])
        .expect("press handle")
        .is_empty());
    assert!(matches!(
        harness.interaction.state(),
        docking_interaction::DragState::PendingLeaf { .. }
    ));
    assert!(harness
        .frame(vec![moved(right_center)])
        .expect("move leaf")
        .is_empty());
    assert!(matches!(
        harness.interaction.state(),
        docking_interaction::DragState::DraggingLeaf { .. }
    ));
    let effects = harness
        .frame(vec![release(right_center)])
        .expect("release leaf");
    assert_eq!(effects, vec![SpaceApplyEffect::Updated]);
    assert_eq!(
        harness.space.main().leaf_tabs(right_leaf),
        Some(&[right_tab, left_tabs[0], left_tabs[1]][..])
    );
    assert!(harness.space.main().find_tab(left_tabs[0]).is_some());

    // 2) 整叶拖到根外缘 Top 键：RootSplit。
    let (a, b) = (TabId::mint(), TabId::mint());
    let mut harness = Harness::new(DockSpace::new(two_leaves(vec![a], vec![b])));
    assert!(harness.frame(Vec::new()).expect("warmup").is_empty());
    let hits = harness.probe_main_hits();
    let left_leaf = harness.space.main().find_tab(a).expect("a leaf").0;
    let handle = hits
        .leaf_handles()
        .iter()
        .find(|hit| hit.leaf == left_leaf)
        .expect("leaf handle");
    let handle_point = handle.rect.center();
    let cfg = docking_interaction::HitConfig::default();
    let root_geom = root_compass_geometry(
        CoreRect::from_min_max(Vec2::ZERO, Vec2::new(WIDTH, HEIGHT)),
        cfg.compass_metrics(),
        cfg.compass_outer_margin,
    );
    let root_top = root_geom.top;
    let root_point = egui::pos2(
        (root_top.min.x + root_top.max.x) * 0.5,
        (root_top.min.y + root_top.max.y) * 0.5,
    );
    let _ = harness.frame(vec![press(handle_point)]).expect("press");
    let _ = harness.frame(vec![moved(root_point)]).expect("move root");
    let effects = harness
        .frame(vec![release(root_point)])
        .expect("release root");
    assert_eq!(effects, vec![SpaceApplyEffect::Updated]);
    let root = harness.space.main().root().expect("root");
    match harness.space.main().node(root) {
        Some(docking_core::Node::Split { axis, children, .. }) => {
            assert_eq!(*axis, Axis::Vertical);
            assert_eq!(children.len(), 2);
            let top_leaf = children[0];
            let mut tabs = harness
                .space
                .main()
                .leaf_tabs(top_leaf)
                .expect("tabs")
                .to_vec();
            tabs.sort_by_key(|tab| tab.index());
            assert_eq!(tabs, vec![a]);
            assert!(harness.space.main().find_tab(b).is_some());
        }
        other => panic!("expected vertical root split, got {other:?}"),
    }
}

#[test]
fn compass_miss_split_only_target_falls_back_to_float_preview() {
    let (left, right) = (TabId::mint(), TabId::mint());
    let tree = two_leaves(vec![left], vec![right]);
    let mut space = DockSpace::new(tree);
    let right_leaf = space.main().find_tab(right).expect("right").0;
    space
        .main_mut()
        .set_leaf_policy(
            right_leaf,
            LeafPolicy::new(
                LeafDropPolicy::SplitOnly,
                docking_core::LeafDragPolicy::Free,
            ),
        )
        .expect("split only");
    let mut harness = Harness::new(space);
    assert!(harness.frame(Vec::new()).expect("warmup").is_empty());
    let hits = harness.probe_main_hits();
    let left_leaf = harness.space.main().find_tab(left).expect("left").0;
    let tab_hit = hits
        .tabs()
        .iter()
        .find(|hit| hit.leaf == left_leaf && hit.tab == left)
        .expect("left tab");
    let start = egui::pos2(tab_hit.rect.left() + 12.0, tab_hit.rect.center().y);
    let layout = main_layout(&harness.space, &harness.style);
    let right_frame = leaf_frame(&layout, right_leaf);
    let target = compass_layout(right_frame, &harness.style)
        .rect(CompassOption::Center)
        .center();
    let _ = harness.frame(vec![press(start)]).expect("press");
    let _ = harness
        .frame(vec![moved(target)])
        .expect("move to disabled center");
    assert!(matches!(
        harness.interaction.state(),
        docking_interaction::DragState::DraggingTab {
            surface_target: Some(SurfaceDropTarget::Float { .. }),
            ..
        }
    ));
    let effects = harness.frame(vec![release(target)]).expect("release");
    assert!(matches!(
        effects.as_slice(),
        [SpaceApplyEffect::FloatingCreated { tabs, .. }] if tabs == &vec![left]
    ));
    assert_eq!(harness.space.floating_count(), 1);
}

fn floating_layout(space: &DockSpace, surface: SurfaceId, style: &EguiStyle) -> Layout {
    let window = *space.floating(surface).expect("floating").window();
    let frame = CoreRect::from_origin_size(window.pos, window.size);
    let content = content_rect(frame, style);
    project_with_min(
        space.floating(surface).expect("floating").tree(),
        content,
        &style.core_style(),
        |_| Vec2::new(60.0, 40.0),
    )
}

#[test]
fn floating_internal_tab_activate_close_and_separator_resize_and_reset() {
    // 1) 浮窗内 tab 激活与关闭。
    let (a, b, c) = (TabId::mint(), TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(two_leaves(vec![a], vec![b, c]));
    let right = space.main().find_tab(b).expect("right leaf").0;
    let floating = space
        .tear_out_leaf(
            right,
            WindowState::new(Vec2::new(300.0, 100.0), Vec2::new(320.0, 220.0)),
        )
        .expect("tear out floating leaf");
    let mut harness = Harness::new(space);
    assert!(harness.frame(Vec::new()).expect("warmup").is_empty());
    let layout = floating_layout(&harness.space, floating, &harness.style);
    let leaf = harness
        .space
        .floating(floating)
        .expect("floating")
        .tree()
        .root()
        .expect("root");
    let bar = egui_rect(layout.tab_bar_of(leaf).expect("bar"));
    let avail = (bar.width() - harness.style.leaf_drag_handle_min_width).max(0.0);
    let slot_width = (avail / 2.0).clamp(
        harness.style.tab_min_width.min(avail),
        harness
            .style
            .tab_max_width
            .max(harness.style.tab_min_width)
            .min(avail),
    );
    let c_center = egui::pos2(bar.left() + slot_width * 1.5, bar.center().y);
    let _ = harness.frame(vec![press(c_center)]).expect("press c");
    let effects = harness.frame(vec![release(c_center)]).expect("release c");
    assert_eq!(effects, vec![SpaceApplyEffect::Updated]);
    let f_tree = harness.space.floating(floating).expect("floating").tree();
    assert_eq!(f_tree.active_tab(leaf), Some(c));

    // 点击第二个 tab 的关闭按钮：移除 c，浮窗保留 b。
    let slot_rect = egui::Rect::from_min_size(
        egui::pos2(bar.left() + slot_width, bar.top()),
        egui::vec2(slot_width, bar.height()),
    );
    let close_size = harness
        .style
        .close_button_size
        .min(slot_rect.height())
        .min(slot_rect.width() * 0.5);
    let close_center = egui::pos2(
        slot_rect.right() - harness.style.close_button_gap - close_size * 0.5,
        slot_rect.center().y,
    );
    let _ = harness
        .frame(vec![press(close_center)])
        .expect("press close c");
    let effects = harness
        .frame(vec![release(close_center)])
        .expect("release close c");
    assert_eq!(effects, vec![SpaceApplyEffect::Updated]);
    let f_tree = harness.space.floating(floating).expect("floating").tree();
    assert!(f_tree.find_tab(c).is_none());
    assert!(f_tree.find_tab(b).is_some());
    assert!(harness.space.validate_all().is_ok());

    // 2) 浮窗内分隔条拖拽与双击复位。
    let (a, b, c) = (TabId::mint(), TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(two_leaves(vec![a], vec![b, c]));
    let right = space.main().find_tab(b).expect("right leaf").0;
    let floating = space
        .tear_out_leaf(
            right,
            WindowState::new(Vec2::new(260.0, 90.0), Vec2::new(340.0, 230.0)),
        )
        .expect("tear out floating leaf");
    let fl_leaf = space
        .floating(floating)
        .expect("floating")
        .tree()
        .root()
        .expect("root");
    docking_interaction::apply_space_command(
        &mut space,
        SpaceCommand::MoveTab {
            tab: c,
            target: SurfaceDropTarget::Floating {
                surface: floating,
                target: DropTarget::SplitOf {
                    leaf: fl_leaf,
                    side: docking_interaction::Side::Right,
                },
            },
        },
    )
    .expect("split floating");
    let mut harness = Harness::new(space);
    assert!(harness.frame(Vec::new()).expect("warmup").is_empty());
    let layout = floating_layout(&harness.space, floating, &harness.style);
    let separator = layout.separators()[0].rect;
    let sep_center = egui::pos2(
        (separator.min.x + separator.max.x) * 0.5,
        (separator.min.y + separator.max.y) * 0.5,
    );
    let _ = harness.frame(vec![press(sep_center)]).expect("press sep");
    assert!(matches!(
        harness.interaction.state(),
        docking_interaction::DragState::DraggingSplit {
            surface: Some(id),
            ..
        } if *id == floating
    ));
    let _ = harness
        .frame(vec![moved(egui::pos2(sep_center.x + 40.0, sep_center.y))])
        .expect("move sep");
    let f_tree = harness.space.floating(floating).expect("floating").tree();
    let split = f_tree.root().expect("root");
    let moved_fraction = match f_tree.node(split) {
        Some(docking_core::Node::Split { fractions, .. }) => fractions[0],
        other => panic!("expected split, got {other:?}"),
    };
    assert!(moved_fraction > 0.5, "fraction {moved_fraction}");
    assert!(harness
        .frame(vec![release(egui::pos2(sep_center.x + 40.0, sep_center.y))])
        .expect("release sep")
        .is_empty());
    assert!(harness.space.validate_all().is_ok());

    // 双击分隔条复位到 0.5（egui 双击识别需要两次点击落在同一控件上）。
    let layout = floating_layout(&harness.space, floating, &harness.style);
    let separator = layout.separators()[0].rect;
    let sep_center = egui::pos2(
        (separator.min.x + separator.max.x) * 0.5,
        (separator.min.y + separator.max.y) * 0.5,
    );
    let _ = harness.frame(vec![press(sep_center)]).expect("dbl 1 down");
    let _ = harness.frame(vec![release(sep_center)]).expect("dbl 1 up");
    let _ = harness.frame(vec![press(sep_center)]).expect("dbl 2 down");
    let _ = harness.frame(vec![release(sep_center)]).expect("dbl 2 up");
    let f_tree = harness.space.floating(floating).expect("floating").tree();
    let split = f_tree.root().expect("root");
    let reset_fraction = match f_tree.node(split) {
        Some(docking_core::Node::Split { fractions, .. }) => fractions[0],
        other => panic!("expected split, got {other:?}"),
    };
    assert!(
        (reset_fraction - 0.5).abs() < 1e-4,
        "double click should reset to 0.5, got {reset_fraction}"
    );
}

#[derive(Default)]
struct ChildCapture {
    min_inner_size: Option<egui::Vec2>,
    outer_rect: Option<egui::Rect>,
}

fn install_child_renderer(ctx: &egui::Context) -> Arc<Mutex<ChildCapture>> {
    let capture = Arc::new(Mutex::new(ChildCapture::default()));
    let shared = Arc::clone(&capture);
    ctx.set_embed_viewports(false);
    egui::Context::set_immediate_viewport_renderer(move |child_ctx, immediate| {
        let egui::ImmediateViewport {
            ids,
            builder,
            mut viewport_ui_cb,
        } = immediate;
        let id = ids.this;
        let outer_rect = {
            let mut guard = shared.lock().expect("capture lock");
            guard.min_inner_size = builder.min_inner_size;
            guard.outer_rect
        };
        let size = builder
            .inner_size
            .map(|size| Vec2::new(size.x, size.y))
            .unwrap_or(Vec2::new(300.0, 200.0));
        let mut raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(size.x, size.y),
            )),
            time: Some(1.0),
            focused: true,
            ..Default::default()
        };
        raw.viewport_id = id;
        raw.viewports.insert(
            id,
            egui::ViewportInfo {
                outer_rect,
                ..Default::default()
            },
        );
        let mut output = child_ctx.run_ui(raw, |ui| {
            viewport_ui_cb(ui);
        });
        output.textures_delta.clear();
    });
    capture
}

#[test]
fn native_host_allow_outside_min_size_and_outer_rect_readback() {
    let mut host = NativeViewportHost::new(WorkArea::from_origin_size(
        Vec2::ZERO,
        Vec2::new(WIDTH, HEIGHT),
    ));
    assert!(host.allow_outside_main(), "默认允许浮窗定位到主窗口之外");
    let far = Vec2::new(-400.0, 900.0);
    assert_eq!(
        host.clamp_geometry(far, Vec2::new(300.0, 200.0)),
        (far, Vec2::new(300.0, 200.0))
    );
    host.set_allow_outside_main(false);
    assert_eq!(
        host.clamp_geometry(far, Vec2::new(300.0, 200.0)),
        (Vec2::new(0.0, HEIGHT - 200.0), Vec2::new(300.0, 200.0))
    );

    // 通过适配器接入 EguiStyle::window_min_size，并验证 outer_rect 回读同步。
    let ctx = egui::Context::default();
    let capture = install_child_renderer(&ctx);
    {
        let mut guard = capture.lock().expect("capture lock");
        guard.outer_rect = Some(egui::Rect::from_min_size(
            egui::pos2(55.0, 65.0),
            egui::vec2(290.0, 190.0),
        ));
    }
    let mut host = NativeViewportHost::new(WorkArea::from_origin_size(
        Vec2::ZERO,
        Vec2::new(WIDTH, HEIGHT),
    ));
    let (a, b) = (TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(two_leaves(vec![a], vec![b]));
    let floating = space
        .tear_out_tab(
            b,
            WindowState::new(Vec2::new(300.0, 120.0), Vec2::new(260.0, 180.0)),
        )
        .expect("tear out b");
    let style = EguiStyle {
        window_min_size: Vec2::new(222.0, 133.0),
        ..EguiStyle::default()
    };
    let mut interaction = docking_interaction::Interaction::default();
    let mut viewer = Tabs;
    let raw = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_max(
            egui::pos2(0.0, 0.0),
            egui::pos2(WIDTH, HEIGHT),
        )),
        time: Some(1.0),
        focused: true,
        ..Default::default()
    };
    let mut outcome = Ok(Vec::new());
    let mut output = ctx.run_ui(raw, |ui| {
        outcome = DockArea::new(SEED, &style).show_space(
            ui,
            &mut space,
            &mut interaction,
            &mut host,
            &mut viewer,
        );
    });
    output.textures_delta.clear();
    assert!(outcome.is_ok(), "{outcome:?}");
    assert_eq!(host.min_window_size(), Vec2::new(222.0, 133.0));
    let captured = capture.lock().expect("capture lock");
    assert_eq!(
        captured.min_inner_size,
        Some(egui::vec2(222.0, 133.0)),
        "NativeViewportHost 必须把样式 window_min_size 传给 egui 独立 viewport 子窗"
    );
    // outer_rect 回读生成 SetWindowGeometry，核心窗口几何被同步为回读值。
    let window = *space.floating(floating).expect("floating").window();
    assert!((window.pos.x - 55.0).abs() < 0.01, "pos={:?}", window.pos);
    assert!((window.pos.y - 65.0).abs() < 0.01, "pos={:?}", window.pos);
    assert!(
        (window.size.x - 290.0).abs() < 0.01,
        "size={:?}",
        window.size
    );
    assert!(
        (window.size.y - 190.0).abs() < 0.01,
        "size={:?}",
        window.size
    );
    assert!(space.validate_all().is_ok());
}
