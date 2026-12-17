//! 无头端到端测试：`egui::RawInput` 多帧驱动 `DockArea::show_and_apply` 闭环。
//!
//! 覆盖以下四类交互：
//!
//! - 点击 tab 切换激活页；
//! - 拖动分隔条并夹取，以及双击复位；
//! - 拖动 tab 到叶子边缘拆分；
//! - 关闭 tab 并让空叶子塌缩。
//!
//! 每个场景都断言 `Tree` 结构、`revision` 变化、`validate().is_ok()`，并确认渲染
//! 阶段本身不直接改树（命令由帧末 `apply` 统一执行）。

use docking_core::{project_with_min, Axis, Node, NodeId, Rect as CoreRect, TabId, Tree, Vec2};
use docking_egui::render::{self, HitMap};
use docking_egui::{DockArea, EguiStyle, TabViewer};
use docking_interaction::{ApplyEffect, DragState, Interaction};

const SEED: u64 = 11;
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

struct Harness {
    ctx: egui::Context,
    tree: Tree,
    interaction: Interaction,
    viewer: Tabs,
    style: EguiStyle,
    time: f64,
}

impl Harness {
    fn new(tree: Tree) -> Self {
        Self {
            ctx: egui::Context::default(),
            tree,
            interaction: Interaction::new(docking_interaction::Config {
                hit: docking_interaction::HitConfig {
                    mode: docking_interaction::DropOverlayMode::EdgeBand,
                    ..docking_interaction::HitConfig::default()
                },
                ..docking_interaction::Config::default()
            }),
            viewer: Tabs::new(),
            style: EguiStyle::default(),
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

    /// 跑一帧并执行帧末 `apply`。
    fn frame(
        &mut self,
        events: Vec<egui::Event>,
    ) -> Result<Vec<ApplyEffect>, docking_interaction::ApplyError> {
        let raw = self.raw(events);
        let ctx = self.ctx.clone();
        let style = self.style.clone();
        let mut outcome = Ok(Vec::new());
        let mut output = ctx.run_ui(raw, |ui| {
            let viewer = &mut self.viewer;
            outcome = DockArea::new(SEED, &style).show_and_apply(
                ui,
                &mut self.tree,
                &mut self.interaction,
                viewer,
            );
        });
        output.textures_delta.clear();
        outcome
    }

    /// 用与 `DockArea::show` 相同的投影 / 渲染取一帧命中区，不发送输入。
    fn probe(&mut self) -> HitMap {
        let raw = self.raw(Vec::new());
        let ctx = self.ctx.clone();
        let style = self.style.clone();
        let tree = &self.tree;
        let viewer = &mut self.viewer;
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
            hits = render::render(ui, tree, &layout, &style, viewer, SEED).hits;
        });
        output.textures_delta.clear();
        hits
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

fn moved(pos: egui::Pos2) -> egui::Event {
    egui::Event::PointerMoved(pos)
}

fn two_leaf_tree(left_tab: TabId, right_tab: TabId) -> (Tree, NodeId, NodeId) {
    let mut tree = Tree::new_with_leaf(vec![left_tab]).expect("leaf");
    let root = tree.root().expect("root");
    let right = tree
        .split_leaf(root, Axis::Horizontal, vec![right_tab], false)
        .expect("split");
    let left = tree.find_tab(left_tab).expect("left tab").0;
    (tree, left, right)
}

#[test]
fn click_switches_active_tab() {
    let first = TabId::mint();
    let second = TabId::mint();
    let tree = Tree::new_with_leaf(vec![first, second]).expect("leaf");
    let leaf = tree.root().expect("root");
    let before = tree.revision();
    let mut harness = Harness::new(tree);

    let hits = harness.probe();
    let center = hits
        .tabs()
        .iter()
        .find(|hit| hit.tab == second)
        .expect("second tab hit")
        .rect
        .center();

    assert!(harness
        .frame(vec![press(center)])
        .expect("press")
        .is_empty());
    assert!(harness
        .frame(vec![moved(center + egui::vec2(1.0, 0.0))])
        .expect("move")
        .is_empty());
    let effects = harness.frame(vec![release(center)]).expect("release");
    assert_eq!(effects, vec![ApplyEffect::Applied]);
    assert_eq!(harness.tree.active_tab(leaf), Some(second));
    assert_eq!(harness.tree.revision(), before + 1);
    assert!(harness.tree.validate().is_ok());
    assert_eq!(harness.interaction.state(), &DragState::Idle);

    // 下一次渲染画出的是新激活页。
    harness.viewer.painted.clear();
    assert!(harness.frame(Vec::new()).expect("idle frame").is_empty());
    assert_eq!(harness.viewer.painted, vec![second]);
    assert_eq!(harness.tree.revision(), before + 1);
}

#[test]
fn drag_separator_resizes_and_double_click_resets() {
    let left_tab = TabId::mint();
    let right_tab = TabId::mint();
    let (tree, _left, _right) = two_leaf_tree(left_tab, right_tab);
    let split = tree.root().expect("root");
    let mut harness = Harness::new(tree);

    let hits = harness.probe();
    let separator = *hits.separators().first().expect("separator hit");
    let center = separator.rect.center();
    let style = harness.style.clone();
    let expected = docking_interaction::drag_fraction(
        0.5,
        style.tab_padding,
        WIDTH,
        120.0,
        120.0,
        style.separator,
    );

    assert!(harness
        .frame(vec![press(center)])
        .expect("press")
        .is_empty());
    assert!(matches!(
        harness.interaction.state(),
        DragState::DraggingSplit { split: s, index: i, .. } if *s == split && *i == separator.index
    ));
    let moved_to = egui::pos2(center.x + style.tab_padding, center.y);
    let effects = harness.frame(vec![moved(moved_to)]).expect("move");
    assert_eq!(effects, vec![ApplyEffect::Applied]);
    let fraction = match harness.tree.node(split) {
        Some(Node::Split { fractions, .. }) => fractions[0],
        other => panic!("根应为 split，实际 {other:?}"),
    };
    assert!(
        (fraction - expected).abs() < 1e-4,
        "fraction {fraction} 应等于交互层换算值 {expected}"
    );
    assert!(fraction > 0.5);
    assert!(harness.tree.validate().is_ok());

    // 拖到远超上限：夹取到右侧仍保留最小宽度的上界。
    let far_x = WIDTH - 1.0;
    harness
        .frame(vec![moved(egui::pos2(far_x, center.y))])
        .expect("far move");
    let clamped = match harness.tree.node(split) {
        Some(Node::Split { fractions, .. }) => fractions[0],
        other => panic!("根应为 split，实际 {other:?}"),
    };
    let upper = 1.0 - 120.0 / (WIDTH - style.separator);
    assert!(
        (clamped - upper).abs() < 1e-4,
        "fraction {clamped} 应夹到上界 {upper}"
    );
    assert!(harness
        .frame(vec![release(egui::pos2(far_x, center.y))])
        .expect("release")
        .is_empty());
    assert_eq!(harness.interaction.state(), &DragState::Idle);
    assert!(harness.tree.validate().is_ok());

    // 双击分隔条：复位到两侧各一半。
    let hits = harness.probe();
    let center = hits
        .separators()
        .first()
        .expect("separator hit")
        .rect
        .center();
    assert!(harness
        .frame(vec![press(center)])
        .expect("click 1 down")
        .is_empty());
    assert!(harness
        .frame(vec![release(center)])
        .expect("click 1 up")
        .is_empty());
    assert!(harness
        .frame(vec![press(center)])
        .expect("click 2 down")
        .is_empty());
    let effects = harness.frame(vec![release(center)]).expect("click 2 up");
    assert_eq!(effects, vec![ApplyEffect::Applied]);
    let reset = match harness.tree.node(split) {
        Some(Node::Split { fractions, .. }) => fractions[0],
        other => panic!("根应为 split，实际 {other:?}"),
    };
    assert!(
        (reset - docking_interaction::double_click_fraction()).abs() < 1e-4,
        "双击后 fraction {reset} 应复位到 0.5"
    );
    assert!(harness.tree.validate().is_ok());
}

#[test]
fn drag_tab_to_leaf_edge_splits_layout() {
    let dragged = TabId::mint();
    let other = TabId::mint();
    let (tree, _left, right) = two_leaf_tree(dragged, other);
    let before_nodes = tree.node_count();
    let before_revision = tree.revision();
    let mut harness = Harness::new(tree);

    let hits = harness.probe();
    let tab_rect = hits
        .tabs()
        .iter()
        .find(|hit| hit.tab == dragged)
        .expect("dragged tab hit")
        .rect;
    let right_leaf_rect = hits
        .contents()
        .iter()
        .find(|hit| hit.leaf == right)
        .expect("right content hit")
        .rect;
    // 右叶内容区的左侧边缘带（edge_ratio 0.25 内）：命中 SplitOf { Left }。
    let target = egui::pos2(
        right_leaf_rect.left() + right_leaf_rect.width() * 0.1,
        right_leaf_rect.center().y,
    );

    assert!(harness
        .frame(vec![press(tab_rect.center())])
        .expect("press")
        .is_empty());
    assert!(harness
        .frame(vec![moved(target)])
        .expect("drag move")
        .is_empty());
    assert!(matches!(
        harness.interaction.state(),
        DragState::DraggingTab {
            target: Some(docking_interaction::DropTarget::SplitOf {
                leaf,
                side: docking_interaction::Side::Left,
            }),
            ..
        } if *leaf == right
    ));
    // 拖动中树仍未被渲染层修改。
    assert_eq!(harness.tree.revision(), before_revision);

    let effects = harness.frame(vec![release(target)]).expect("release");
    assert_eq!(effects, vec![ApplyEffect::Applied]);
    assert_eq!(harness.tree.revision(), before_revision + 1);
    // 原左叶塌缩、原 root split 被上提释放；右叶原地变成 split 并新增两个叶子。
    // 节点数从 3（split + 两叶）回到 3（新 split + 两叶）。
    assert_eq!(harness.tree.node_count(), before_nodes);
    assert_eq!(harness.tree.tab_count(), 2);
    // 新布局根应为水平 split（右叶原地变 split 并成为新 root）。
    let root = harness.tree.root().expect("root");
    match harness.tree.node(root) {
        Some(Node::Split {
            axis,
            children,
            fractions,
        }) => {
            assert_eq!(*axis, Axis::Horizontal);
            assert_eq!(children.len(), 2);
            assert_eq!(fractions, &vec![0.5, 0.5]);
            let left_new = children[0];
            let right_new = children[1];
            assert_eq!(harness.tree.leaf_tabs(left_new), Some(&[dragged][..]));
            assert_eq!(harness.tree.leaf_tabs(right_new), Some(&[other][..]));
        }
        other => panic!("根应为 split，实际 {other:?}"),
    }
    assert!(harness.tree.validate().is_ok());
    assert_eq!(harness.interaction.state(), &DragState::Idle);
}

#[test]
fn close_tab_collapses_empty_leaf() {
    let left_tab = TabId::mint();
    let right_tab = TabId::mint();
    let (tree, _left, right) = two_leaf_tree(left_tab, right_tab);
    let before = tree.revision();
    let mut harness = Harness::new(tree);

    let hits = harness.probe();
    let close_center = hits
        .close_buttons()
        .iter()
        .find(|hit| hit.tab == left_tab)
        .expect("left close hit")
        .rect
        .center();

    assert!(harness
        .frame(vec![press(close_center)])
        .expect("press")
        .is_empty());
    let effects = harness.frame(vec![release(close_center)]).expect("release");
    assert_eq!(effects, vec![ApplyEffect::Closed { tab: left_tab }]);
    assert_eq!(harness.tree.revision(), before + 1);
    assert_eq!(harness.tree.tab_count(), 1);
    assert_eq!(harness.tree.root(), Some(right));
    assert!(harness.tree.find_tab(left_tab).is_none());
    assert!(harness.tree.validate().is_ok());

    // 再次渲染不 panic，且只画剩下的 tab。
    harness.viewer.painted.clear();
    assert!(harness
        .frame(Vec::new())
        .expect("render after close")
        .is_empty());
    assert_eq!(harness.viewer.painted, vec![right_tab]);
}

#[test]
fn drag_tab_out_of_viewport_requests_float() {
    let dragged = TabId::mint();
    let other = TabId::mint();
    let (tree, _left, right) = two_leaf_tree(dragged, other);
    let mut harness = Harness::new(tree);

    let hits = harness.probe();
    let tab_rect = hits
        .tabs()
        .iter()
        .find(|hit| hit.tab == dragged)
        .expect("dragged tab hit")
        .rect;
    let outside = egui::pos2(-30.0, 50.0);

    assert!(harness
        .frame(vec![press(tab_rect.center())])
        .expect("press")
        .is_empty());
    assert!(harness
        .frame(vec![moved(egui::pos2(5.0, 50.0))])
        .expect("start drag")
        .is_empty());
    assert!(matches!(
        harness.interaction.state(),
        DragState::DraggingTab { .. }
    ));
    let effects = harness.frame(vec![moved(outside)]).expect("outside move");
    assert!(effects.is_empty());
    let effects = harness
        .frame(vec![release(outside)])
        .expect("outside release");
    assert_eq!(
        effects,
        vec![ApplyEffect::FloatRequested {
            tabs: vec![dragged],
            at: Vec2::new(outside.x, outside.y),
        }]
    );
    assert!(harness.tree.find_tab(dragged).is_none());
    assert_eq!(harness.tree.leaf_tabs(right), Some(&[other][..]));
    assert!(harness.tree.validate().is_ok());
}

#[test]
fn idle_frames_leave_tree_untouched() {
    let first = TabId::mint();
    let second = TabId::mint();
    let tree = Tree::new_with_leaf(vec![first, second]).expect("leaf");
    let revision = tree.revision();
    let mut harness = Harness::new(tree);

    for _ in 0..3 {
        let effects = harness.frame(Vec::new()).expect("idle frame");
        assert!(effects.is_empty());
        assert_eq!(harness.tree.revision(), revision);
        assert!(harness.tree.validate().is_ok());
    }
}
