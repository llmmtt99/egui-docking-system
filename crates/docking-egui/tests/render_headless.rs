//! 无头渲染 / 输入适配测试：`egui::Context::run_ui` 驱动多帧 `RawInput`。
//!
//! 覆盖以下四件事：
//!
//! - 多叶渲染不 panic，且每个叶子只画激活 tab 的内容；
//! - 控件 id 由 `(surface_seed, NodeId, TabId)` 派生，代际复用不串味；
//! - 指针点击产出 `Command::Activate`，拖拽 tab 产出 `Command::Move`；
//! - 渲染阶段只读：整帧结束后 `Tree` 的 `revision` 不变。

use docking_core::{project_with_min, Axis, NodeId, Rect as CoreRect, TabId, Tree, Vec2};
use docking_egui::render::{self, HitMap};
use docking_egui::{DockArea, EguiStyle, TabViewer};
use docking_interaction::{Command, DragState, DropTarget, Interaction};

/// 测试用 surface 种子。
const SEED: u64 = 7;
/// 测试 viewport 宽。
const WIDTH: f32 = 800.0;
/// 测试 viewport 高。
const HEIGHT: f32 = 600.0;

/// 记录内容区被画过的 tab。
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

/// 一帧的输入 + 状态。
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

    /// 跑一帧，返回命令与绘制形状数量。
    fn frame(&mut self, events: Vec<egui::Event>) -> (Vec<Command>, usize) {
        let raw = self.raw(events);
        let ctx = self.ctx.clone();
        let style = self.style.clone();
        let mut commands = Vec::new();
        let mut output = ctx.run_ui(raw, |ui| {
            commands = DockArea::new(SEED, &style).show(
                ui,
                &self.tree,
                &mut self.interaction,
                &mut self.viewer,
            );
        });
        // 无头测试没有渲染后端消费纹理上传，按 epaint 的要求显式丢弃。
        output.textures_delta.clear();
        (commands, output.shapes.len())
    }

    /// 只跑一帧取命令。
    fn run(&mut self, events: Vec<egui::Event>) -> Vec<Command> {
        self.frame(events).0
    }

    /// 用与 `DockArea::show` 相同的投影 / 渲染取一帧命中区，不传任何输入事件。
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

/// 两叶布局：`left_tab` 在左叶，`right_tab` 在右叶。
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
fn multi_leaf_renders_without_panic() {
    let first = TabId::mint();
    let second = TabId::mint();
    let third = TabId::mint();
    let mut tree = Tree::new_with_leaf(vec![first, second]).expect("leaf");
    let root = tree.root().expect("root");
    tree.split_leaf(root, Axis::Vertical, vec![third], false)
        .expect("split");

    let mut harness = Harness::new(tree);
    let (commands, shapes) = harness.frame(Vec::new());
    assert!(commands.is_empty(), "没有输入时不应产出命令");
    assert!(shapes > 0, "渲染应至少产出一个形状");
    assert_eq!(
        harness.interaction.state(),
        &DragState::Idle,
        "空输入下状态机保持 Idle"
    );

    harness.viewer.painted.clear();
    let (commands, _) = harness.frame(Vec::new());
    assert!(commands.is_empty());
    assert_eq!(
        harness.viewer.painted.len(),
        2,
        "每个叶子只画激活 tab 的内容"
    );

    let hits = harness.probe();
    assert_eq!(hits.contents().len(), 2, "两个叶子都有内容区");
    assert_eq!(hits.tabs().len(), 3, "三个 tab 都有命中区");
    assert_eq!(hits.separators().len(), 1, "一次拆分恰好一条分隔条");
}

#[test]
fn pointer_click_activates_tab() {
    let first = TabId::mint();
    let second = TabId::mint();
    let third = TabId::mint();
    let tree = Tree::new_with_leaf(vec![first, second, third]).expect("leaf");
    let leaf = tree.root().expect("root");
    let revision = tree.revision();
    let mut harness = Harness::new(tree);

    let hits = harness.probe();
    let center = hits
        .tabs()
        .iter()
        .find(|hit| hit.tab == second)
        .expect("second tab hit")
        .rect
        .center();

    assert!(
        harness.run(vec![press(center)]).is_empty(),
        "按下只进入 Pending，不产出命令"
    );
    assert_eq!(
        harness.run(vec![release(center)]),
        vec![Command::Activate { leaf, tab: second }]
    );
    assert_eq!(
        harness.tree.revision(),
        revision,
        "渲染适配层不得修改树（命令由上层执行）"
    );
}

#[test]
fn dragging_tab_between_leaves_produces_move() {
    let dragged = TabId::mint();
    let other = TabId::mint();
    let (tree, _left, right) = two_leaf_tree(dragged, other);
    let revision = tree.revision();
    let mut harness = Harness::new(tree);

    let hits = harness.probe();
    let tab_rect = hits
        .tabs()
        .iter()
        .find(|hit| hit.tab == dragged)
        .expect("dragged tab hit")
        .rect;
    let target = hits
        .contents()
        .iter()
        .find(|hit| hit.leaf == right)
        .expect("right content hit")
        .rect
        .center();

    assert!(
        harness.run(vec![press(tab_rect.center())]).is_empty(),
        "按下不起拖"
    );
    assert!(
        harness.run(vec![moved(target)]).is_empty(),
        "拖动中不产出命令"
    );
    assert!(
        matches!(harness.interaction.state(), DragState::DraggingTab { .. }),
        "过阈值后进入 DraggingTab"
    );
    assert_eq!(
        harness.run(vec![release(target)]),
        vec![Command::Move {
            tab: dragged,
            target: DropTarget::Append { leaf: right }
        }]
    );
    assert_eq!(harness.tree.revision(), revision, "树仍未被渲染层修改");
}

#[test]
fn tab_widget_ids_survive_generation_reuse() {
    let first = TabId::mint();
    let second = TabId::mint();
    let third = TabId::mint();

    // 1. 建两叶：原叶（first，槽位 1）与 second 所在叶（槽位 2）。
    let mut tree = Tree::new_with_leaf(vec![first]).expect("leaf");
    let root = tree.root().expect("root");
    let leaf_second = tree
        .split_leaf(root, Axis::Horizontal, vec![second], false)
        .expect("split");

    let mut harness = Harness::new(tree);
    let before = harness.probe();
    let before_id = before
        .tabs()
        .iter()
        .find(|hit| hit.tab == second)
        .expect("second tab hit")
        .id;

    // 2. 删空原叶：父 split 只剩一个孩子而塌缩，原叶与 split 槽位被释放。
    harness.tree.remove_tab(first).expect("remove tab");
    let root_now = harness.tree.root().expect("root after collapse");
    // 3. 再拆一次：分配器复用索引最小的空槽位，新叶子的代际比旧叶子高。
    let leaf_third = harness
        .tree
        .split_leaf(root_now, Axis::Vertical, vec![third], false)
        .expect("split again");

    let after = harness.probe();
    let after_hit = after
        .tabs()
        .iter()
        .find(|hit| hit.tab == second)
        .expect("second tab hit after reuse");

    // 前提：槽位 0..=1 被复用，代际从 0 变成非 0（否则本用例没有测到复用）。
    let reused = [after_hit.leaf, leaf_third]
        .into_iter()
        .find(|leaf| leaf.index() < 2 && leaf.generation() != 0);
    assert!(
        reused.is_some(),
        "测试前提：arena 槽位必须被复用（leaf_second = {leaf_second:?}）"
    );
    assert_ne!(
        before_id, after_hit.id,
        "同一 tab 换了叶子代际后控件 id 必须变化，否则会串味"
    );
    // surface 种子也参与派生：同一个 tab 在不同 surface 上 id 必须不同。
    assert_ne!(
        before_id,
        render::tab_widget_id(SEED + 1, leaf_second, second)
    );
}

#[test]
fn close_button_click_produces_close_command() {
    let first = TabId::mint();
    let second = TabId::mint();
    let tree = Tree::new_with_leaf(vec![first, second]).expect("leaf");
    let revision = tree.revision();
    let mut harness = Harness::new(tree);

    let hits = harness.probe();
    let close_rect = hits
        .close_buttons()
        .iter()
        .find(|hit| hit.tab == second)
        .expect("close button hit")
        .rect;
    let center = close_rect.center();

    assert!(harness.run(vec![press(center)]).is_empty());
    assert_eq!(
        harness.run(vec![release(center)]),
        vec![Command::Close { tab: second }]
    );
    assert_eq!(harness.tree.revision(), revision);
}

#[test]
fn dragging_separator_produces_clamped_resize() {
    let left = TabId::mint();
    let right = TabId::mint();
    let (tree, _left_leaf, _right_leaf) = two_leaf_tree(left, right);
    let mut harness = Harness::new(tree);

    let hits = harness.probe();
    let separator = *hits.separators().first().expect("separator hit");
    let split = separator.split;
    let index = separator.index;
    let center = separator.rect.center();

    // 两叶各一个 tab：最小宽度都是 max(min_leaf.x, tab_min.x) = 120。
    let style = harness.style.clone();
    let expected = docking_interaction::drag_fraction(
        0.5,
        style.tab_padding,
        WIDTH,
        120.0,
        120.0,
        style.separator,
    );

    assert!(harness.run(vec![press(center)]).is_empty(), "按下只记起点");
    assert!(matches!(
        harness.interaction.state(),
        DragState::DraggingSplit { split: s, index: i, .. } if *s == split && *i == index
    ));
    let moved_to = egui::pos2(center.x + style.tab_padding, center.y);
    let commands = harness.run(vec![moved(moved_to)]);
    match commands.as_slice() {
        [Command::Resize {
            split: s,
            index: i,
            fraction,
        }] => {
            assert_eq!((*s, *i), (split, index));
            assert!(
                (fraction - expected).abs() < 1e-4,
                "fraction {fraction} 应等于交互层换算值 {expected}"
            );
            assert!(*fraction > 0.5, "向右拖动应增大左侧比例");
        }
        other => panic!("应产出一条 Resize，实际 {other:?}"),
    }

    // 拖到远超上限的位置：夹到「右侧仍保留最小宽度」的上界。
    let far = harness.run(vec![moved(egui::pos2(WIDTH - 1.0, center.y))]);
    let upper = 1.0 - 120.0 / (WIDTH - style.separator);
    match far.as_slice() {
        [Command::Resize { fraction, .. }] => {
            assert!(
                (*fraction - upper).abs() < 1e-4,
                "fraction {fraction} 应夹到上界 {upper}"
            );
        }
        other => panic!("应产出一条 Resize，实际 {other:?}"),
    }

    assert!(
        harness
            .run(vec![release(egui::pos2(WIDTH - 1.0, center.y))])
            .is_empty(),
        "抬起结束拖动，不再产出命令"
    );
    assert_eq!(harness.interaction.state(), &DragState::Idle);
}

#[test]
fn double_click_on_separator_resets_fraction() {
    let left = TabId::mint();
    let right = TabId::mint();
    let (tree, _left_leaf, _right_leaf) = two_leaf_tree(left, right);
    let mut harness = Harness::new(tree);

    let hits = harness.probe();
    let separator = hits.separators().first().expect("separator hit");
    let split = separator.split;
    let index = separator.index;
    let center = separator.rect.center();

    // 单击一次：不产出命令（分隔条拖动在按下时只记起点）。
    assert!(harness.run(vec![press(center)]).is_empty());
    assert!(harness.run(vec![release(center)]).is_empty());
    // 第二次点击落在双击窗口内：复位到两侧各一半。
    assert!(harness.run(vec![press(center)]).is_empty());
    assert_eq!(
        harness.run(vec![release(center)]),
        vec![Command::Resize {
            split,
            index,
            fraction: docking_interaction::double_click_fraction()
        }]
    );
}
