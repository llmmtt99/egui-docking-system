//! 多窗口无头端到端测试：`RawInput` 多帧驱动 `DockArea::show_space`。
//!
//! 完整链路：从主 window 拖出单个 tab 成浮动窗口 →
//! `to_dock_snapshot` 序列化 JSON → 反序列化并经 `from_dock_snapshot` 恢复 →
//! 拖动浮窗标题栏回停到主窗叶子合并，每一步都断言 `DockSpace::validate_all()`。

use std::collections::HashMap;

use docking_core::snapshot::{from_dock_snapshot, to_dock_snapshot, Snapshot};
use docking_core::{
    project_with_min, Axis, DockSpace, Rect as CoreRect, TabId, Tree, Vec2, WindowState,
};
use docking_egui::render::{self, HitMap};
use docking_egui::{DockArea, EguiStyle, InViewportWindowHost, TabViewer};
use docking_interaction::{
    Config, DragState, DropTarget, Interaction, SpaceApplyEffect, SpaceApplyError,
    SurfaceDropTarget,
};

const SEED: u64 = 41;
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

fn work_area() -> docking_egui::WorkArea {
    docking_egui::WorkArea::from_origin_size(Vec2::ZERO, Vec2::new(WIDTH, HEIGHT))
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
            viewer: Tabs::new(),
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

    /// 只读主 surface 的投影与渲染，取主面 tab 命中区。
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

#[test]
fn tear_out_snapshot_restore_then_dock_back_merges_into_main() {
    let a = TabId::mint();
    let b = TabId::mint();
    let c = TabId::mint();
    let mut keys: HashMap<TabId, String> = HashMap::new();
    keys.insert(a, "explorer".to_owned());
    keys.insert(b, "outline".to_owned());
    keys.insert(c, "editor".to_owned());

    let tree = two_leaves(vec![a, b], vec![c]);
    let mut harness = Harness::new(DockSpace::new(tree));
    assert!(harness.frame(Vec::new()).expect("initial frame").is_empty());

    // 1. 从主窗拖出 tab a：按下 tab -> 拖到窗口外 -> 松开。
    let hits = harness.probe_main_hits();
    let tab_rect = hits
        .tabs()
        .iter()
        .find(|hit| hit.tab == a)
        .expect("tab a hit")
        .rect;
    let start = tab_rect.center();
    let outside = egui::pos2(-30.0, 50.0);

    assert!(harness
        .frame(vec![press(start)])
        .expect("press tab")
        .is_empty());
    assert!(harness
        .frame(vec![moved(outside)])
        .expect("drag outside")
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
    let window_before = *harness.space.floating(floating).expect("floating").window();
    assert!(harness.space.main().find_tab(a).is_none());
    assert!(harness.space.main().find_tab(b).is_some());
    assert!(harness.space.main().find_tab(c).is_some());
    assert_eq!(harness.space.focused(), Some(floating));
    assert!(harness.space.validate_all().is_ok());

    // 2. 多 Surface 快照 JSON 往返恢复。
    let snapshot = to_dock_snapshot(&harness.space, |tab| keys[&tab].clone());
    assert_eq!(snapshot.surfaces.len(), 2);
    let json = serde_json::to_string_pretty(&snapshot).expect("serialize snapshot");
    let parsed: Snapshot = serde_json::from_str(&json).expect("deserialize snapshot");
    let lookup = keys.clone();
    let outcome = from_dock_snapshot(&parsed, |key| {
        lookup
            .iter()
            .find_map(|(tab, existing)| (existing == key).then_some(*tab))
    });
    assert!(
        outcome.errors.is_empty(),
        "snapshot restore errors: {:?}",
        outcome.errors
    );
    let restored = outcome.space.expect("restored DockSpace");
    assert!(
        outcome.warnings.is_empty(),
        "unexpected warnings: {:?}",
        outcome.warnings
    );
    assert!(restored.validate_all().is_ok());
    assert_eq!(restored.floating_count(), 1);
    assert!(restored.main().find_tab(a).is_none());
    assert!(restored.main().find_tab(b).is_some());
    assert!(restored.main().find_tab(c).is_some());
    let restored_floating = restored.floating_ids_by_z_order()[0];
    let restored_window = *restored
        .floating(restored_floating)
        .expect("restored floating")
        .window();
    assert_eq!(restored_window.pos, window_before.pos);
    assert_eq!(restored_window.size, window_before.size);
    assert_eq!(restored_window.pos, Vec2::new(0.0, 50.0));
    assert_eq!(restored_window.size, WindowState::default().size);
    assert_eq!(restored.focused(), Some(restored_floating));
    assert!(restored
        .floating(restored_floating)
        .expect("restored floating")
        .tree()
        .find_tab(a)
        .is_some());

    // 3. 用恢复后的空间继续跑：拖动浮窗标题栏回停到主窗右侧叶子并合并。
    let right_leaf = restored.main().find_tab(c).expect("right leaf").0;
    let mut harness = Harness::new(restored);
    assert!(harness
        .frame(Vec::new())
        .expect("frame after restore")
        .is_empty());

    let title_point = egui::pos2(restored_window.pos.x + 40.0, restored_window.pos.y + 13.0);
    let target_point = egui::pos2(600.0, 300.0);
    assert!(harness
        .frame(vec![press(title_point)])
        .expect("press title")
        .is_empty());
    assert!(matches!(
        harness.interaction.state(),
        DragState::DraggingWindow { surface, .. } if *surface == restored_floating
    ));

    let effects = harness
        .frame(vec![moved(target_point)])
        .expect("move window");
    assert_eq!(effects, vec![SpaceApplyEffect::Updated]);
    assert!(matches!(
        harness.interaction.state(),
        DragState::DraggingWindow {
            target: Some(SurfaceDropTarget::Main(DropTarget::Append { leaf })),
            ..
        } if *leaf == right_leaf
    ));

    let effects = harness
        .frame(vec![release(target_point)])
        .expect("release to dock");
    assert_eq!(
        effects,
        vec![SpaceApplyEffect::WindowDockedBack {
            surface: restored_floating,
            target_leaf: right_leaf,
        }]
    );
    assert_eq!(harness.space.floating_count(), 0);
    assert!(harness.space.floating(restored_floating).is_none());
    assert_eq!(harness.space.focused(), None);
    assert_eq!(
        harness.space.main().leaf_tabs(right_leaf),
        Some(&[c, a][..]),
        "回停后 tab a 并入主窗右侧叶子"
    );
    assert!(harness.space.main().find_tab(a).is_some());
    assert!(harness.space.main().find_tab(b).is_some());
    assert!(harness.space.validate_all().is_ok());
    assert!(harness.host.window_record(restored_floating).is_none());
    assert_eq!(harness.interaction.state(), &DragState::Idle);

    // 4. 回停后下一帧稳定渲染且无新命令。
    assert!(harness
        .frame(Vec::new())
        .expect("idle frame after dock back")
        .is_empty());
    assert!(harness.space.validate_all().is_ok());
}
