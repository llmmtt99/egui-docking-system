//! 手写 LCG 随机事件序列：2000 步不 panic、状态不会卡在 Committing、
//! 结束时能回到 Idle，且单步命令数量有界。
//!
//! 种子固定（`0x5EED_0000_D0C4_0001`），便于失败时复现。

use docking_core::{project, Axis, Layout, NodeId, Rect, Style, TabId, Tree, Vec2};
use docking_interaction::{
    Command, Config, DragState, Event, HitConfig, Interaction, InteractionConfig, PointerHit,
    Scene, SplitMetrics, SplitMetricsSource,
};

/// 线性同余生成器（数值配方里的 64 位参数），只用于测试，不引入外部 crate。
struct Lcg(u64);

impl Lcg {
    fn new(seed: u64) -> Self {
        Self(seed)
    }

    fn next_u32(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as u32
    }

    fn below(&mut self, bound: u32) -> u32 {
        self.next_u32() % bound
    }

    fn range(&mut self, min: f32, max: f32) -> f32 {
        let unit = self.next_u32() as f32 / u32::MAX as f32;
        min + (max - min) * unit
    }
}

struct Fixture {
    tree: Tree,
    layout: Layout,
    left: NodeId,
    right: NodeId,
    split: NodeId,
    left_tab: TabId,
    right_tab: TabId,
}

fn fixture() -> Fixture {
    let left_tab = TabId::mint();
    let mut tree = Tree::new_with_leaf(vec![left_tab]).expect("non-empty leaf");
    let split = tree.root().expect("tree has a root");
    let right_tab = TabId::mint();
    let right = tree
        .split_leaf(split, Axis::Horizontal, vec![right_tab], false)
        .expect("split succeeds");
    let left = tree.find_tab(left_tab).expect("tab still exists").0;
    let style = Style {
        separator: 8.0,
        min_leaf: Vec2::new(40.0, 30.0),
        tab_bar_height: 20.0,
    };
    let layout = project(
        &tree,
        Rect::from_min_max(Vec2::ZERO, Vec2::new(400.0, 300.0)),
        &style,
    );
    Fixture {
        tree,
        layout,
        left,
        right,
        split,
        left_tab,
        right_tab,
    }
}

struct FixedSplits {
    split: NodeId,
}

impl SplitMetricsSource for FixedSplits {
    fn split_metrics(&self, split: NodeId, index: usize) -> Option<SplitMetrics> {
        if split == self.split && index == 0 {
            Some(SplitMetrics {
                axis: Axis::Horizontal,
                parent_len: 400.0,
                fraction: 0.5,
                min_a: 40.0,
                min_b: 40.0,
                separator: 8.0,
            })
        } else {
            None
        }
    }
}

#[test]
fn random_event_sequences_are_total_and_return_to_idle() {
    let f = fixture();
    let splits = FixedSplits { split: f.split };
    let scene = Scene::new(&f.layout, &f.tree).with_splits(&splits);
    let config = Config {
        interaction: InteractionConfig {
            drag_threshold_x: 8.0,
            drag_threshold_y: 8.0,
        },
        hit: HitConfig {
            edge_ratio: 0.25,
            mode: docking_interaction::DropOverlayMode::EdgeBand,
            ..HitConfig::default()
        },
    };
    let mut machine = Interaction::new(config);
    let mut rng = Lcg::new(0x5EED_0000_D0C4_0001);
    let mut total_commands = 0usize;

    for step in 0..2000 {
        let at = Vec2::new(rng.range(-100.0, 500.0), rng.range(-100.0, 400.0));
        let event = match rng.below(6) {
            0 => Event::PointerDown {
                at,
                hit: PointerHit::Tab {
                    leaf: f.left,
                    tab: f.left_tab,
                },
            },
            1 => Event::PointerDown {
                at,
                hit: PointerHit::Tab {
                    leaf: f.right,
                    tab: f.right_tab,
                },
            },
            2 => Event::PointerDown {
                at,
                hit: PointerHit::Separator {
                    split: f.split,
                    index: 0,
                },
            },
            3 => Event::PointerDown {
                at,
                hit: PointerHit::Content { leaf: f.left },
            },
            4 => Event::PointerUp { at },
            _ => Event::PointerMove { at },
        };

        let commands: Vec<Command> = machine.step(event, &scene);
        assert!(
            commands.len() <= 1,
            "step {step} produced {} commands",
            commands.len()
        );
        total_commands += commands.len();
        assert!(
            !matches!(machine.state(), DragState::Committing(_)),
            "step {step} left a Committing state behind"
        );

        // 偶尔插入取消事件，模拟焦点丢失。
        if rng.below(97) == 0 {
            assert!(machine.step(Event::FocusLost, &scene).is_empty());
        }
    }

    assert!(machine.step(Event::Escape, &scene).is_empty());
    assert!(machine.is_idle());
    assert!(total_commands <= 2000);
}
