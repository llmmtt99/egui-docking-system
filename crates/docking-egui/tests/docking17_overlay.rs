//! 缺陷 1 回归：拖拽停靠罗盘（中心 / 上 / 下 / 左 / 右）渲染，
//! 指示器高亮与当前 `DropTarget`、半透明预览框严格一致，覆盖单树与多 surface。

use docking_core::{
    project_with_min, Axis, DockSpace, Layout, NodeId, Rect as CoreRect, TabId, Tree, Vec2,
    WindowState,
};
use docking_egui::overlay::{compass_layout, CompassOption};
use docking_egui::window::title_bar_rect;
use docking_egui::{DockArea, EguiStyle, InViewportWindowHost, TabViewer, WorkArea};
use docking_interaction::{Config, DragState, DropTarget, Interaction, Side, SurfaceDropTarget};

const SEED: u64 = 0x17_0E11;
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

fn project_tree(tree: &Tree, style: &EguiStyle) -> Layout {
    project_with_min(
        tree,
        CoreRect::from_min_max(Vec2::ZERO, Vec2::new(WIDTH, HEIGHT)),
        &style.core_style(),
        |_| Vec2::new(60.0, 40.0),
    )
}

fn egui_rect(rect: docking_core::Rect) -> egui::Rect {
    egui::Rect::from_min_max(
        egui::pos2(rect.min.x, rect.min.y),
        egui::pos2(rect.max.x, rect.max.y),
    )
}

fn leaf_frame(layout: &Layout, leaf: NodeId) -> egui::Rect {
    let content = egui_rect(layout.rect_of(leaf).expect("content"));
    let bar = egui_rect(layout.tab_bar_of(leaf).expect("tab bar"));
    content.union(bar)
}

fn split_half(frame: egui::Rect, side: Side) -> egui::Rect {
    let center = frame.center();
    match side {
        Side::Top => egui::Rect::from_min_max(frame.min, egui::pos2(frame.right(), center.y)),
        Side::Bottom => egui::Rect::from_min_max(egui::pos2(frame.left(), center.y), frame.max),
        Side::Left => egui::Rect::from_min_max(frame.min, egui::pos2(center.x, frame.bottom())),
        Side::Right => egui::Rect::from_min_max(egui::pos2(center.x, frame.top()), frame.max),
    }
}

fn collect_rect_fills(shape: &egui::Shape, out: &mut Vec<(egui::Rect, egui::Color32)>) {
    match shape {
        egui::Shape::Rect(rect_shape) => out.push((rect_shape.rect, rect_shape.fill)),
        egui::Shape::Vec(shapes) => {
            for shape in shapes {
                collect_rect_fills(shape, out);
            }
        }
        _ => {}
    }
}

fn rect_fills(shapes: &[egui::epaint::ClippedShape]) -> Vec<(egui::Rect, egui::Color32)> {
    let mut out = Vec::new();
    for clipped in shapes {
        collect_rect_fills(&clipped.shape, &mut out);
    }
    out
}

fn assert_close(a: egui::Rect, b: egui::Rect, context: &str) {
    let eps = 0.5;
    assert!(
        (a.min.x - b.min.x).abs() <= eps
            && (a.min.y - b.min.y).abs() <= eps
            && (a.max.x - b.max.x).abs() <= eps
            && (a.max.y - b.max.y).abs() <= eps,
        "{context}: 期望 {b:?}，实际 {a:?}"
    );
}

fn assert_compass_highlighted(
    fills: &[(egui::Rect, egui::Color32)],
    style: &EguiStyle,
    frame: egui::Rect,
    option: CompassOption,
) {
    let layout = compass_layout(frame, style);
    let normal = fills
        .iter()
        .filter(|(_, fill)| *fill == style.dock_compass_fill)
        .count();
    let hovered: Vec<egui::Rect> = fills
        .iter()
        .filter(|(_, fill)| *fill == style.dock_compass_hover_fill)
        .map(|(rect, _)| *rect)
        .collect();
    assert!(
        normal >= 4,
        "罗盘应至少绘制 4 个未选中的方向指示器，实际 {normal}，fills={fills:?}"
    );
    assert_eq!(
        hovered.len(),
        1,
        "应恰好有 1 个高亮方向指示器，实际 {hovered:?}"
    );
    assert_close(
        hovered[0],
        layout.rect(option),
        &format!("高亮指示器应与 {option:?} 对齐"),
    );
}

fn has_fill_rect(
    fills: &[(egui::Rect, egui::Color32)],
    fill: egui::Color32,
    expected: egui::Rect,
) -> bool {
    fills.iter().any(|(rect, color)| {
        *color == fill && {
            (rect.min.x - expected.min.x).abs() <= 0.5
                && (rect.min.y - expected.min.y).abs() <= 0.5
                && (rect.max.x - expected.max.x).abs() <= 0.5
                && (rect.max.y - expected.max.y).abs() <= 0.5
        }
    })
}

struct SingleHarness {
    ctx: egui::Context,
    tree: Tree,
    interaction: Interaction,
    viewer: Tabs,
    style: EguiStyle,
    time: f64,
}

impl SingleHarness {
    fn new(tree: Tree) -> Self {
        Self {
            ctx: egui::Context::default(),
            tree,
            interaction: Interaction::new(Config::default()),
            viewer: Tabs,
            style: EguiStyle::default(),
            time: 0.0,
        }
    }

    fn frame(&mut self, events: Vec<egui::Event>) -> Vec<(egui::Rect, egui::Color32)> {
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
        let tree = &self.tree;
        let interaction = &mut self.interaction;
        let viewer = &mut self.viewer;
        let mut output = ctx.run_ui(raw, |ui| {
            let _ = DockArea::new(SEED, &style).show(ui, tree, interaction, viewer);
        });
        output.textures_delta.clear();
        rect_fills(&output.shapes)
    }
}

#[test]
fn single_surface_drag_renders_compass_matching_each_drop_target() {
    let dragged = TabId::mint();
    let target = TabId::mint();
    let tree = two_leaves(vec![dragged], vec![target]);
    let style = EguiStyle::default();
    let layout = project_tree(&tree, &style);
    let left_leaf = tree.find_tab(dragged).expect("dragged leaf").0;
    let right_leaf = tree.find_tab(target).expect("target leaf").0;
    let right_frame = leaf_frame(&layout, right_leaf);
    let right_compass = compass_layout(right_frame, &style);

    let mut harness = SingleHarness::new(tree);
    let _ = harness.frame(Vec::new());
    let left_bar = egui_rect(layout.tab_bar_of(left_leaf).expect("left bar"));
    let _ = harness.frame(vec![press(egui::pos2(
        left_bar.left() + 20.0,
        left_bar.center().y,
    ))]);
    let first = harness.frame(vec![moved(
        right_compass.rect(CompassOption::Center).center(),
    )]);
    assert!(matches!(
        harness.interaction.state(),
        DragState::DraggingTab {
            target: Some(DropTarget::Append { leaf }),
            ..
        } if *leaf == right_leaf
    ));
    assert_compass_highlighted(&first, &style, right_frame, CompassOption::Center);
    assert!(
        has_fill_rect(&first, style.drop_preview_fill, right_frame),
        "中心并入应预览整个叶子框"
    );

    let probes = [
        (
            Side::Top,
            right_compass.rect(CompassOption::Top).center(),
            CompassOption::Top,
        ),
        (
            Side::Bottom,
            right_compass.rect(CompassOption::Bottom).center(),
            CompassOption::Bottom,
        ),
        (
            Side::Left,
            right_compass.rect(CompassOption::Left).center(),
            CompassOption::Left,
        ),
        (
            Side::Right,
            right_compass.rect(CompassOption::Right).center(),
            CompassOption::Right,
        ),
    ];
    for (side, point, option) in probes {
        let fills = harness.frame(vec![moved(point)]);
        assert!(
            matches!(
                harness.interaction.state(),
                DragState::DraggingTab {
                    target: Some(DropTarget::SplitOf { leaf, side: actual }),
                    ..
                } if *leaf == right_leaf && *actual == side
            ),
            "落点应为 {side:?}，实际 {:?}",
            harness.interaction.state()
        );
        assert_eq!(
            CompassOption::from_target(DropTarget::SplitOf {
                leaf: right_leaf,
                side,
            }),
            Some(option)
        );
        assert_compass_highlighted(&fills, &style, right_frame, option);
        assert!(
            has_fill_rect(
                &fills,
                style.drop_preview_fill,
                split_half(right_frame, side)
            ),
            "{side:?} 预览框应覆盖对应半边"
        );
    }
}

struct SpaceHarness {
    ctx: egui::Context,
    space: DockSpace,
    interaction: Interaction,
    viewer: Tabs,
    style: EguiStyle,
    host: InViewportWindowHost,
    time: f64,
}

impl SpaceHarness {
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

    fn frame(&mut self, events: Vec<egui::Event>) -> Vec<(egui::Rect, egui::Color32)> {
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
        let mut output = ctx.run_ui(raw, |ui| {
            let _ = DockArea::new(SEED, &style).show_space(
                ui,
                &mut self.space,
                &mut self.interaction,
                &mut self.host,
                &mut self.viewer,
            );
        });
        output.textures_delta.clear();
        rect_fills(&output.shapes)
    }
}

#[test]
fn window_drag_over_main_renders_compass_for_append_and_split() {
    let (a, b, c) = (TabId::mint(), TabId::mint(), TabId::mint());
    let mut space = DockSpace::new(two_leaves(vec![a], vec![b, c]));
    let floating = space
        .tear_out_tab(
            c,
            WindowState::new(Vec2::new(450.0, 120.0), Vec2::new(280.0, 180.0)),
        )
        .expect("tear out c");
    let style = EguiStyle::default();
    let main_layout = project_tree(space.main(), &style);
    let left_leaf = space.main().find_tab(a).expect("left leaf").0;
    let right_leaf = space.main().find_tab(b).expect("right leaf").0;
    let left_frame_layout = leaf_frame(&main_layout, left_leaf);
    let right_frame_layout = leaf_frame(&main_layout, right_leaf);
    let left_compass = compass_layout(left_frame_layout, &style);
    let right_compass = compass_layout(right_frame_layout, &style);
    let mut harness = SpaceHarness::new(space);
    let _ = harness.frame(Vec::new());

    let window = *harness.space.floating(floating).expect("floating").window();
    let frame = egui::Rect::from_min_size(
        egui::pos2(window.pos.x, window.pos.y),
        egui::vec2(window.size.x, window.size.y),
    );
    let title = title_bar_rect(frame, &style).center();
    let _ = harness.frame(vec![press(title)]);
    assert!(matches!(
        harness.interaction.state(),
        DragState::DraggingWindow { surface, .. } if *surface == floating
    ));

    let fills = harness.frame(vec![moved(
        left_compass.rect(CompassOption::Center).center(),
    )]);
    assert!(matches!(
        harness.interaction.state(),
        DragState::DraggingWindow {
            target: Some(SurfaceDropTarget::Main(DropTarget::Append { leaf })),
            ..
        } if *leaf == left_leaf
    ));
    let left_frame = leaf_frame(&main_layout, left_leaf);
    assert_compass_highlighted(&fills, &style, left_frame, CompassOption::Center);

    let top_edge = right_compass.rect(CompassOption::Top).center();
    let fills = harness.frame(vec![moved(top_edge)]);
    assert!(matches!(
        harness.interaction.state(),
        DragState::DraggingWindow {
            target: Some(SurfaceDropTarget::Main(DropTarget::SplitOf {
                leaf,
                side: Side::Top
            })),
            ..
        } if *leaf == right_leaf
    ));
    let right_frame = leaf_frame(&main_layout, right_leaf);
    assert_compass_highlighted(&fills, &style, right_frame, CompassOption::Top);
    assert!(has_fill_rect(
        &fills,
        style.drop_preview_fill,
        split_half(right_frame, Side::Top)
    ));
}
