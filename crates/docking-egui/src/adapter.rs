//! `DockArea`：一帧内的「只读渲染 → 指针采集 → 状态机 → 待执行命令」闭环。
//!
//! 顺序是固定的：
//!
//! 1. 用 [`docking_core::project_with_min`] 从**只读**树算出本帧 `Layout`；
//! 2. [`crate::render::render`] 只读渲染并收集命中区（同时可能产出关闭按钮命令）；
//! 3. 把指针输入翻译成 [`Event`]，交给 [`Interaction::step`]；
//! 4. 双击分隔条时补一条 [`Command::Resize`]（复位到
//!    [`docking_interaction::double_click_fraction`]）；
//! 5. 画 Overlay，返回本帧全部命令。
//!
//! [`DockArea::show`] 不执行命令、不修改 `Tree`：执行时机与撤销栈属于上层。
//! [`DockArea::show_and_apply`] 在此基础上提供闭环入口：先按上面的顺序只读
//! 渲染并收集本帧全部命令，再统一交给 `docking_interaction::apply_commands`
//! 执行，因此渲染阶段对树保持只读，结构修改只发生在帧末的 `apply`。

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use docking_core::{
    project_with_min, Axis, DockSpace, Layout, Node, NodeId, Style, SurfaceId, TabId, Tree, Vec2,
    WindowState,
};
use docking_interaction::{
    apply_commands, apply_space_command, double_click_fraction, hit_test_surfaces_filtered,
    normalize_source_target, ApplyEffect, ApplyError, Command, CompassMetrics, DragPolicyContext,
    DragState, DropTarget, Event, FloatingSurfaceView, HitConfig, Interaction, MainSurfaceView,
    PointerHit, Scene, SpaceApplyEffect, SpaceApplyError, SpaceCommand, SpaceScene, SplitMetrics,
    SplitMetricsSource, SurfaceDropTarget,
};
use egui::Ui;

use crate::convert::to_core_rect;
use crate::i18n::DockTexts;
use crate::overlay::{self, OverlayContext};
use crate::platform::{FloatingWindowSpec, PlatformHost, WindowFrameResult};
use crate::render::{self, HitMap};
use crate::style::EguiStyle;
use crate::viewer::TabViewer;
use crate::window;

/// 一个 docking 区域的渲染 + 输入适配器。
///
/// 一个 `DockArea` 对应一个 surface：`surface_seed` 参与所有控件 id 的派生，
/// 同一个 `egui::Context` 里渲染多个 surface 时用不同种子即可避免 id 串味。
pub struct DockArea<'a> {
    surface_seed: u64,
    style: &'a EguiStyle,
}

impl<'a> DockArea<'a> {
    /// 用 surface 种子与样式构造。
    pub fn new(surface_seed: u64, style: &'a EguiStyle) -> Self {
        Self {
            surface_seed,
            style,
        }
    }

    /// 渲染一帧并返回本帧待执行的命令。
    ///
    /// 返回的 `Vec` 是本帧**全部**命令，顺序为：渲染期命令（关闭按钮）、双击
    /// 分隔条复位、状态机命令。空 `Vec` 表示这一帧没有结构变化。
    ///
    /// 本方法不会 panic：空树、降级布局（零尺寸叶子）与旧 `Layout` 都只让对应
    /// 部分不画，或在命中测试时返回 `None`。
    pub fn show(
        self,
        ui: &mut Ui,
        tree: &Tree,
        interaction: &mut Interaction,
        viewer: &mut impl TabViewer,
    ) -> Vec<Command> {
        let viewport = ui.available_rect_before_wrap();
        ui.allocate_rect(viewport, egui::Sense::hover());

        let style = self.style.sanitized();
        let core_style = style.core_style();
        interaction.set_compass_metrics(CompassMetrics::new(
            style.dock_compass_size,
            style.dock_compass_gap,
        ));
        let layout = project_with_min(tree, to_core_rect(viewport), &core_style, |tab| {
            viewer.min_size(tab).sanitized()
        });

        let rendered = render::render(ui, tree, &layout, &style, viewer, self.surface_seed);
        let mut commands = rendered.commands;

        {
            // 分割条几何只在状态机真的查 `split_metrics` 时才计算（按下分隔条时），
            // 普通帧不为最小尺寸分配任何表。
            let tab_minimum = |tab: TabId| viewer.min_size(tab).sanitized();
            let metrics = SplitMetricsTable::new(tree, &layout, &core_style, &tab_minimum);
            let scene = Scene::new(&layout, tree).with_splits(&metrics);
            for event in collect_events(ui, &rendered.hits) {
                commands.extend(interaction.step(event, &scene));
            }
        }

        if let Some(resize) = double_click_resize(ui, &rendered.hits) {
            commands.push(resize);
        }

        let ghost = ghost_title(
            interaction.state(),
            interaction.drag_source_surface(),
            Some(tree),
            viewer,
        );
        let overlay_context = make_overlay_context(interaction, Some(tree), &[]);
        overlay::draw_with_context(
            ui,
            interaction.state(),
            &layout,
            &style,
            ghost.as_deref(),
            &overlay_context,
        );

        commands
    }

    /// 渲染一帧并在帧末统一执行本帧命令。
    ///
    /// 这是闭环入口：渲染阶段只读 `tree`（与 [`DockArea::show`] 相同），拿到
    /// 本帧全部命令后再交给 `docking_interaction::apply_commands` 一次性执行。
    /// 本帧的画面仍是执行前的布局；被命令修改的结构与几何从下一帧起生效。
    ///
    /// 返回与命令一一对应的 [`ApplyEffect`] 列表；空列表表示这一帧没有结构
    /// 变化。单树模式下浮出命令返回 [`ApplyEffect::FloatRequested`]，由调用方
    /// 决定如何处理浮窗。
    ///
    /// # Errors
    ///
    /// 本帧命令执行失败时返回 [`ApplyError`]（例如命令引用了已失效的节点）。
    /// 与 `apply_commands` 一致：失败命令之前的命令保持生效，失败命令本身不改树。
    pub fn show_and_apply(
        self,
        ui: &mut Ui,
        tree: &mut Tree,
        interaction: &mut Interaction,
        viewer: &mut impl TabViewer,
    ) -> Result<Vec<ApplyEffect>, ApplyError> {
        let commands = self.show(ui, tree, interaction, viewer);
        apply_commands(tree, &commands)
    }

    /// 多 surface 闭环入口：渲染主 surface 与全部可见浮窗，帧末统一执行命令。
    ///
    /// 一帧顺序固定：
    /// 1. 主 surface 按 `ui` 可用区域投影并只读渲染；
    /// 2. 可见浮窗按 `DockSpace` 的显式 `z_order` 从前到后构造描述，交给
    ///    [`PlatformHost::show_windows`] 渲染（宿主负责层级与窗口外壳），越界几何
    ///    由宿主工作区夹取并生成持久化命令；
    /// 3. 指针输入先检查浮窗（点按置顶、标题栏拖动进入
    ///    [`DragState::DraggingWindow`]），其余交给跨 surface 状态机；
    /// 4. 绘制主面 / 目标面的停靠 Overlay；
    /// 5. 所有命令交给 [`apply_space_command`] 在帧末执行；整窗回停成功后**先由
    ///    核心提交并销毁浮窗外壳**，再通知 `PlatformHost` 销毁 / 隐藏源窗。执行
    ///    前记录浮窗集合，执行后对账所有已消失的 surface（含单 tab 浮窗再浮出
    ///    时核心自动移除的空源外壳），每窗最多销毁一次；即使某条命令失败，也先
    ///    完成存活可见窗口的 `ensure_window` 与 `sync_z_order`，再返回该错误。
    ///
    /// 浮窗内停靠布局是只读的：标题栏拖动与整窗关闭由本入口驱动；跨面移动 tab
    /// 受核心公开 API 限制的边界见 [`docking_interaction::apply_space_command`]。
    ///
    /// # Errors
    ///
    /// 某条命令执行失败时返回 [`SpaceApplyError`]；此前成功的命令保持生效并已同步
    /// 到宿主，失败命令本身不改变空间。
    pub fn show_space(
        self,
        ui: &mut Ui,
        space: &mut DockSpace,
        interaction: &mut Interaction,
        host: &mut impl PlatformHost,
        viewer: &mut impl TabViewer,
    ) -> Result<Vec<SpaceApplyEffect>, SpaceApplyError> {
        let style = self.style.sanitized();
        let core_style = style.core_style();
        let seed = self.surface_seed;
        interaction.tick_frame();
        let compass_metrics = CompassMetrics::new(style.dock_compass_size, style.dock_compass_gap);
        interaction.set_compass_metrics(compass_metrics);
        host.set_min_window_size(style.window_min_size);
        let main_origin = host.main_viewport_origin().finite();

        // 1. 主 surface：投影 + 只读渲染。
        //
        // 渲染用局部矩形（与主视口 Ui 坐标一致），交互 / 命中 / Overlay 用平移过
        // `+ main_origin` 的屏幕逻辑矩形，与浮窗坐标处于同一屏幕逻辑坐标系。
        let viewport = ui.available_rect_before_wrap();
        ui.allocate_rect(viewport, egui::Sense::hover());
        let main_local_rect = to_core_rect(viewport);
        let main_render_layout =
            project_with_min(space.main(), main_local_rect, &core_style, |tab| {
                viewer.min_size(tab).sanitized()
            });
        let main_layout = project_with_min(
            space.main(),
            translate_core_rect(main_local_rect, main_origin),
            &core_style,
            |tab| viewer.min_size(tab).sanitized(),
        );
        let rendered = render::render(ui, space.main(), &main_render_layout, &style, viewer, seed);
        let mut commands: Vec<SpaceCommand> = rendered
            .commands
            .iter()
            .copied()
            .map(SpaceCommand::Main)
            .collect();

        // 2. 浮窗描述与布局投影：显式 z_order 来自核心，不靠绘制顺序推断。
        let ctx = ui.ctx().clone();
        host.prepare_frame(&ctx);
        let native_viewports = host.uses_native_viewports();
        let main_scale = host.main_viewport_scale();
        let overlay_state = interaction.state().clone();
        let overlay_source = interaction.drag_source_surface();
        let overlay_config = interaction.config().hit;
        let overlay_policy = interaction.current_drag_policy();
        let overlay_leaf = interaction.drag_source_leaf();
        let overlay_dragging_leaf = matches!(overlay_state, DragState::DraggingLeaf { .. });
        let root_pointer = ui
            .input(|input| input.pointer.latest_pos())
            .map(|pos| Vec2::new(pos.x + main_origin.x, pos.y + main_origin.y));
        let overlay_ghost = match &overlay_state {
            DragState::DraggingTab { tab, .. } => Some(viewer.title(*tab)),
            DragState::DraggingLeaf { leaf, .. } => {
                leaf_ghost_title(space, *leaf, overlay_source, viewer)
            }
            _ => None,
        };
        let specs = current_window_specs(space, host, viewer, &style.texts);
        let mut floating_layouts: Vec<(SurfaceId, Layout)> = Vec::with_capacity(specs.len());
        let mut floating_draw_layouts: Vec<(SurfaceId, Layout)> = Vec::with_capacity(specs.len());
        for spec in &specs {
            let Some(surface) = space.floating(spec.surface) else {
                continue;
            };
            let window = surface.window();
            if (spec.pos.x - window.pos.x).abs() > 1e-4
                || (spec.pos.y - window.pos.y).abs() > 1e-4
                || (spec.size.x - window.size.x).abs() > 1e-4
                || (spec.size.y - window.size.y).abs() > 1e-4
            {
                // 越界位置 / 过大尺寸按工作区夹取后在本帧末写回。
                commands.push(SpaceCommand::SetWindowGeometry {
                    surface: spec.surface,
                    pos: spec.pos,
                    size: spec.size,
                });
            }
            let content = window::content_rect(spec.rect(), &style);
            let layout = project_with_min(surface.tree(), content, &core_style, |tab| {
                viewer.min_size(tab).sanitized()
            });
            floating_layouts.push((spec.surface, layout));
            let local_content =
                translate_core_rect(content, Vec2::new(-main_origin.x, -main_origin.y));
            let local_layout =
                project_with_min(surface.tree(), local_content, &core_style, |tab| {
                    viewer.min_size(tab).sanitized()
                });
            floating_draw_layouts.push((spec.surface, local_layout));
        }

        // 3. 通过宿主绘制浮窗，收集每窗的标题栏 / 关闭按钮命中区。
        //
        // 宿主可能传入全局 spec（主视口坐标系），也可能传入局部 spec（egui 子 viewport
        // 的 Ui 原点在本窗口左上角，pos = 0）。这里按宿主实际传入的 spec 重新投影
        // 绘制用 Layout，再把返回的命中矩形平移回全局逻辑坐标，供第 4 步与
        // SpaceScene / Overlay 共用。
        let mut frame_results: Vec<(SurfaceId, WindowFrameResult)> = Vec::new();
        let mut floating_hit_maps: HashMap<SurfaceId, FloatingHitMap> = HashMap::new();
        let mut floating_commands: HashMap<SurfaceId, Vec<Command>> = HashMap::new();
        let mut floating_extra_commands: Vec<SpaceCommand> = Vec::new();
        {
            let space_ref: &DockSpace = space;
            let specs_ref = &specs;
            let style_ref = &style;
            let main_layout_ref = &main_layout;
            let floating_layouts_ref = &floating_layouts;
            let mut draw = |window_ui: &mut Ui,
                            spec: &FloatingWindowSpec,
                            result: &mut WindowFrameResult| {
                let Some(surface) = space_ref.floating(spec.surface) else {
                    return;
                };
                let global_pos = specs_ref
                    .iter()
                    .find(|global| global.surface == spec.surface)
                    .map(|global| global.pos)
                    .unwrap_or(spec.pos);
                let layout = {
                    let content = window::content_rect(spec.rect(), style_ref);
                    project_with_min(surface.tree(), content, &core_style, |tab| {
                        viewer.min_size(tab).sanitized()
                    })
                };
                let (mut drawn, hits, commands) = window::draw_floating_window(
                    window_ui,
                    spec,
                    surface.tree(),
                    &layout,
                    style_ref,
                    viewer,
                    seed,
                );
                if !commands.is_empty() {
                    floating_commands
                        .entry(spec.surface)
                        .or_default()
                        .extend(commands);
                }
                let double_clicked = window_ui.input(|input| {
                    input
                        .pointer
                        .button_double_clicked(egui::PointerButton::Primary)
                });
                if double_clicked {
                    if let Some(pos) = window_ui.input(|input| input.pointer.latest_pos()) {
                        let at = Vec2::new(pos.x, pos.y);
                        if let PointerHit::Separator { split, index } = hits.pointer_hit(at) {
                            floating_extra_commands.push(SpaceCommand::ResizeFloating {
                                surface: spec.surface,
                                split,
                                index,
                                fraction: double_click_fraction(),
                            });
                        }
                    }
                }
                let offset = egui::vec2(global_pos.x - spec.pos.x, global_pos.y - spec.pos.y);
                let child_scale = window_ui.input(|input| input.pixels_per_point);
                let local_to_global = if native_viewports
                    && child_scale.is_finite()
                    && child_scale > 0.0
                    && main_scale.is_finite()
                    && main_scale > 0.0
                {
                    finite_scale(child_scale) / main_scale
                } else {
                    1.0
                };
                if native_viewports {
                    let pointer = window_ui
                        .input(|input| input.pointer.latest_pos())
                        .map(|pos| {
                            Vec2::new(
                                global_pos.x + pos.x * local_to_global,
                                global_pos.y + pos.y * local_to_global,
                            )
                        })
                        .or(root_pointer);
                    let draw_state = pointer.map(|pointer| {
                        provisional_overlay_state(
                            &overlay_state,
                            pointer,
                            space_ref,
                            main_layout_ref,
                            floating_layouts_ref,
                            &overlay_config,
                            overlay_source,
                            overlay_policy,
                            overlay_leaf,
                            overlay_dragging_leaf,
                        )
                    });
                    let state_for_overlay = draw_state.as_ref().unwrap_or(&overlay_state);
                    let floating_trees: Vec<(SurfaceId, &Tree)> = space_ref
                        .floating_ids_by_z_order()
                        .into_iter()
                        .filter_map(|id| space_ref.floating(id).map(|surface| (id, surface.tree())))
                        .collect();
                    let target_context = OverlayContext {
                        hit: overlay_config,
                        main_tree: Some(space_ref.main()),
                        floating_trees: &floating_trees,
                        source_policy: overlay_policy,
                        source_leaf: overlay_leaf,
                        source_surface: overlay_source,
                        dragging_window: matches!(
                            state_for_overlay,
                            DragState::DraggingWindow { .. }
                        ),
                        window_dockable: window_drag_dockable(state_for_overlay, space_ref),
                        dragging_leaf: matches!(state_for_overlay, DragState::DraggingLeaf { .. }),
                    };
                    overlay::draw_floating_target_with_global_scale(
                        window_ui,
                        state_for_overlay,
                        spec.surface,
                        &layout,
                        style_ref,
                        global_pos,
                        overlay_ghost.as_deref(),
                        &target_context,
                        if local_to_global > 0.0 {
                            1.0 / local_to_global
                        } else {
                            1.0
                        },
                    );
                }
                let spec_origin = egui::pos2(spec.pos.x, spec.pos.y);
                let to_global = |rect: egui::Rect| {
                    let local = rect.translate(-spec_origin.to_vec2());
                    egui::Rect::from_min_max(
                        egui::pos2(
                            global_pos.x + local.min.x * local_to_global,
                            global_pos.y + local.min.y * local_to_global,
                        ),
                        egui::pos2(
                            global_pos.x + local.max.x * local_to_global,
                            global_pos.y + local.max.y * local_to_global,
                        ),
                    )
                };
                if offset != egui::Vec2::ZERO || (local_to_global - 1.0).abs() > 1e-4 {
                    drawn.frame = drawn.frame.map(to_global);
                    drawn.title_bar = drawn.title_bar.map(to_global);
                    drawn.close_button = drawn.close_button.map(to_global);
                }
                floating_hit_maps.insert(
                    spec.surface,
                    FloatingHitMap {
                        hits,
                        offset: Vec2::new(offset.x, offset.y),
                        scale: local_to_global,
                    },
                );
                *result = drawn;
                frame_results.push((spec.surface, drawn));
            };
            host.show_windows(&ctx, &specs, &mut draw);
        }
        for (surface, pos, size) in host.take_geometry_updates() {
            if interaction.suppresses_window_readback(surface) {
                continue;
            }
            commands.push(SpaceCommand::SetWindowGeometry { surface, pos, size });
        }
        for (surface, tab_commands) in floating_commands {
            for command in tab_commands {
                if let Command::Close { tab } = command {
                    commands.push(SpaceCommand::CloseFloatingTab { surface, tab });
                }
            }
        }
        commands.extend(floating_extra_commands);
        let floating_hits: Vec<FloatingHit> = specs
            .iter()
            .filter_map(|spec| {
                frame_results
                    .iter()
                    .find(|(id, _)| *id == spec.surface)
                    .map(|(_, result)| FloatingHit {
                        surface: spec.surface,
                        pos: spec.pos,
                        frame: result.frame.unwrap_or_else(|| window::window_frame(spec)),
                        title_bar: result.title_bar.unwrap_or_else(|| {
                            window::title_bar_rect(window::window_frame(spec), &style)
                        }),
                        close_button: result.close_button.unwrap_or_else(|| {
                            window::title_close_rect(
                                window::title_bar_rect(window::window_frame(spec), &style),
                                &style,
                            )
                        }),
                    })
            })
            .collect();

        for (surface, result) in &frame_results {
            if result.close_requested {
                push_unique_close(&mut commands, *surface);
            }
        }
        for surface in host.take_close_requests() {
            push_unique_close(&mut commands, surface);
        }

        // 4. 输入采集：浮窗点按 / 标题栏拖动优先于主面命中。
        //
        // 主视口事件与宿主从 egui 子 viewport 回传的事件（已换算为全局逻辑坐标）合并，
        // 走同一套浮窗命中 / 状态机分支。
        let mut space_events: Vec<Event> = Vec::new();
        let root_focused = ui.input(|input| input.focused);
        let suppress_root_focus_lost = !root_focused && host.floating_viewport_has_focus();
        let mut frame_events: Vec<Event> = collect_events(ui, &rendered.hits)
            .into_iter()
            .map(|event| shift_event_at(event, main_origin))
            .collect();
        frame_events.extend(host.take_window_events());
        if matches!(interaction.state(), DragState::DraggingWindow { .. }) {
            // 拖动期间保持连续重绘；多窗口后端用全局指针钩子接管跨窗口移动与释放，
            // 避免指针离开任何 egui 视口后丢失 PointerMove / PointerUp。
            ctx.request_repaint();
            if let Some(global) = host.global_pointer_state() {
                let at = global.pos.finite();
                if global.primary_down {
                    interaction.set_global_pointer_active(true);
                    frame_events.retain(|event| {
                        !matches!(event, Event::PointerMove { .. } | Event::PointerUp { .. })
                    });
                    frame_events.push(Event::PointerMove { at });
                } else if interaction.global_pointer_active() {
                    frame_events.retain(|event| {
                        !matches!(event, Event::PointerMove { .. } | Event::PointerUp { .. })
                    });
                    frame_events.push(Event::PointerUp { at });
                }
            }
        }
        for event in frame_events {
            match event {
                // egui 多窗口模式下，浮窗子 viewport 持有焦点时根视口本来就不是 focused；
                // 这不是手势取消，忽略根视口的 FocusLost，否则每次移动都会被打断。
                Event::FocusLost if suppress_root_focus_lost => {}
                Event::PointerDown { at, hit } => {
                    if matches!(interaction.state(), DragState::Idle) {
                        let pointer = egui::pos2(at.x, at.y);
                        if let Some(hit_info) = floating_hits
                            .iter()
                            .find(|info| info.frame.contains(pointer))
                        {
                            if hit_info.close_button.contains(pointer) {
                                push_unique_close(&mut commands, hit_info.surface);
                                continue;
                            }
                            let is_top_window = space.floating_ids_by_z_order().first().copied()
                                == Some(hit_info.surface);
                            if space.focused() != Some(hit_info.surface) || !is_top_window {
                                commands.push(SpaceCommand::BringToFront {
                                    surface: hit_info.surface,
                                });
                            }
                            if hit_info.title_bar.contains(pointer) {
                                let grab_offset =
                                    Vec2::new(at.x - hit_info.pos.x, at.y - hit_info.pos.y);
                                interaction.begin_window_drag_at(hit_info.surface, grab_offset, at);
                                ctx.request_repaint();
                                continue;
                            }
                            // 浮窗内部（tab / 整叶手柄 / 分隔条 / 内容区）用该浮窗自己的
                            // HitMap 做局部命中，再把全局指针位置交给跨 surface 状态机。
                            if let Some(hit_map) = floating_hit_maps.get(&hit_info.surface) {
                                let scale = if hit_map.scale.is_finite() && hit_map.scale > 0.0 {
                                    hit_map.scale
                                } else {
                                    1.0
                                };
                                let local = Vec2::new(
                                    (at.x - hit_map.offset.x) / scale,
                                    (at.y - hit_map.offset.y) / scale,
                                );
                                let local_hit = hit_map.hits.pointer_hit(local);
                                match local_hit {
                                    PointerHit::Tab { .. }
                                    | PointerHit::LeafDragHandle { .. }
                                    | PointerHit::Separator { .. }
                                    | PointerHit::Content { .. } => {
                                        space_events
                                            .push(Event::PointerDown { at, hit: local_hit });
                                    }
                                    PointerHit::None => {}
                                }
                            }
                            continue;
                        }
                        if space.focused().is_some() {
                            commands.push(SpaceCommand::FocusMain);
                        }
                    }
                    space_events.push(Event::PointerDown { at, hit });
                }
                other => space_events.push(other),
            }
        }

        let pointer_now = ui.input(|input| input.pointer.latest_pos());
        if let Some(resize) = double_click_resize(ui, &rendered.hits) {
            let over_floating = pointer_now.is_some_and(|pos| {
                let pos = egui::pos2(pos.x + main_origin.x, pos.y + main_origin.y);
                floating_hits.iter().any(|info| info.frame.contains(pos))
            });
            if !over_floating {
                commands.push(SpaceCommand::Main(resize));
            }
        }
        let _ = pointer_now;

        {
            let space_ref: &DockSpace = space;
            let floating_views: Vec<FloatingSurfaceView<'_>> = floating_layouts
                .iter()
                .filter_map(|(id, layout)| {
                    space_ref
                        .floating(*id)
                        .map(|surface| FloatingSurfaceView::new(*id, surface.tree(), layout))
                })
                .collect();
            let tab_minimum = |tab: TabId| viewer.min_size(tab).sanitized();
            let main_metrics =
                SplitMetricsTable::new(space_ref.main(), &main_layout, &core_style, &tab_minimum);
            let floating_metrics: Vec<(SurfaceId, SplitMetricsTable<'_>)> = floating_views
                .iter()
                .map(|view| {
                    (
                        view.surface,
                        SplitMetricsTable::new(view.tree, view.layout, &core_style, &tab_minimum),
                    )
                })
                .collect();
            let metrics = CompositeSplitMetrics {
                main: main_metrics,
                floating: floating_metrics,
            };
            for event in space_events {
                let scene =
                    SpaceScene::new(space_ref, &main_layout, space_ref.main(), &floating_views)
                        .with_splits(&metrics)
                        .with_separator_grab_margin(style.separator_grab_margin);
                commands.extend(interaction.step_space(event, &scene));
            }
        }

        let ghost = ghost_title(
            interaction.state(),
            interaction.drag_source_surface(),
            None,
            viewer,
        )
        .or_else(|| match interaction.state() {
            DragState::DraggingLeaf { leaf, .. } => {
                leaf_ghost_title(space, *leaf, interaction.drag_source_surface(), viewer)
            }
            _ => None,
        });
        {
            let floating_trees: Vec<(SurfaceId, &Tree)> = space
                .floating_ids_by_z_order()
                .into_iter()
                .filter_map(|id| space.floating(id).map(|surface| (id, surface.tree())))
                .collect();
            let overlay_context = OverlayContext {
                hit: interaction.config().hit,
                main_tree: Some(space.main()),
                floating_trees: &floating_trees,
                source_policy: interaction.current_drag_policy(),
                source_leaf: interaction.drag_source_leaf(),
                source_surface: interaction.drag_source_surface(),
                dragging_window: matches!(interaction.state(), DragState::DraggingWindow { .. }),
                window_dockable: window_drag_dockable(interaction.state(), space),
                dragging_leaf: matches!(interaction.state(), DragState::DraggingLeaf { .. }),
            };
            let local_state = shift_drag_state(
                interaction.state(),
                Vec2::new(-main_origin.x, -main_origin.y),
            );
            overlay::draw_space_with_context(
                ui,
                &local_state,
                &main_render_layout,
                &floating_draw_layouts,
                &style,
                ghost.as_deref(),
                &overlay_context,
            );
        }

        // 5. 平台工作区夹取 → 帧末统一执行 → 同步宿主窗口生命周期。
        for command in &mut commands {
            *command = clamp_space_command(*command, host);
        }
        let before_surfaces = space.floating_ids_by_z_order();
        let mut tracked_surfaces: HashSet<SurfaceId> = before_surfaces.iter().copied().collect();
        let mut destroyed_surfaces: HashSet<SurfaceId> = HashSet::new();
        let mut effects = Vec::with_capacity(commands.len());
        let mut first_error: Option<SpaceApplyError> = None;
        for command in &commands {
            match apply_space_command(space, *command) {
                Ok(effect) => {
                    match (command, &effect) {
                        (
                            SpaceCommand::SetWindowGeometry {
                                surface, pos, size, ..
                            },
                            _,
                        ) => host.set_window_geometry(*surface, *pos, *size),
                        (_, SpaceApplyEffect::WindowDockedBack { surface, .. }) => {
                            destroy_window_once(host, &mut destroyed_surfaces, *surface);
                        }
                        (
                            _,
                            SpaceApplyEffect::FloatingClosed {
                                surface, destroyed, ..
                            },
                        ) => {
                            if *destroyed {
                                destroy_window_once(host, &mut destroyed_surfaces, *surface);
                            } else {
                                host.hide_window(*surface);
                            }
                        }
                        (_, SpaceApplyEffect::FloatingReopened { surface }) => {
                            host.show_window(*surface);
                        }
                        _ => {}
                    }
                    effects.push(effect);
                }
                Err(error) => {
                    // 保留错误，但在返回前仍完成本帧已成功命令的宿主同步。
                    first_error = Some(error);
                }
            }
            // 追踪本帧新建与消失的 surface：既覆盖效果显式报告的销毁，也覆盖
            // 单 tab 浮窗再浮出时核心自动移除空源外壳但不进效果的情况。
            let current = space.floating_ids_by_z_order();
            let current_set: HashSet<SurfaceId> = current.iter().copied().collect();
            for id in current {
                tracked_surfaces.insert(id);
            }
            let disappeared: Vec<SurfaceId> = tracked_surfaces
                .iter()
                .copied()
                .filter(|id| !current_set.contains(id))
                .collect();
            for surface in disappeared {
                tracked_surfaces.remove(&surface);
                destroy_window_once(host, &mut destroyed_surfaces, surface);
            }
            if first_error.is_some() {
                break;
            }
        }

        let final_specs = current_window_specs(space, host, viewer, &style.texts);
        for spec in &final_specs {
            host.ensure_window(spec);
        }
        host.sync_z_order(&space.floating_ids_by_z_order(), space.focused());
        if let Some(error) = first_error {
            return Err(error);
        }
        Ok(effects)
    }
}

/// 同一帧内每个已消失的 surface 最多调用一次 `destroy_window`。
fn destroy_window_once(
    host: &mut impl PlatformHost,
    destroyed: &mut HashSet<SurfaceId>,
    surface: SurfaceId,
) {
    if destroyed.insert(surface) {
        host.destroy_window(surface);
    }
}

/// 浮窗一帧内收集的命中区（front-to-back 排列）。
struct FloatingHit {
    surface: SurfaceId,
    pos: Vec2,
    frame: egui::Rect,
    title_bar: egui::Rect,
    close_button: egui::Rect,
}

/// 单个浮窗内部（tab 条 / 内容区）的命中信息。
///
/// `hits` 位于该窗口 `FloatingWindowSpec` 的坐标系（egui 子 viewport 为局部坐标，
/// 嵌入 / 单视口为全局坐标）；`offset` 是全局坐标减该坐标系原点的平移量，
/// 因此局部指针位置恒为 `global - offset`。
struct FloatingHitMap {
    hits: HitMap,
    offset: Vec2,
    scale: f32,
}

fn finite_scale(value: f32) -> f32 {
    if value.is_finite() && value > 0.0 {
        value
    } else {
        1.0
    }
}

/// 基于当前帧指针位置为 egui 子 viewport 的 Overlay 预先重算一份只读落点。
///
/// 只在 `DraggingTab / DraggingLeaf / DraggingWindow` 时构造浮窗视图 `Vec`；
/// 其余状态直接返回克隆，避免额外的每帧分配。
#[allow(clippy::too_many_arguments)]
fn provisional_overlay_state(
    state: &DragState,
    pointer: Vec2,
    space: &DockSpace,
    main_layout: &Layout,
    floating_layouts: &[(SurfaceId, Layout)],
    config: &HitConfig,
    source: Option<SurfaceId>,
    source_policy: docking_core::LeafDragPolicy,
    source_leaf: Option<NodeId>,
    dragging_leaf: bool,
) -> DragState {
    if !matches!(
        state,
        DragState::DraggingTab { .. }
            | DragState::DraggingLeaf { .. }
            | DragState::DraggingWindow { .. }
    ) {
        return state.clone();
    }
    let pointer = pointer.finite();
    let mut next = state.clone();
    let views: Vec<FloatingSurfaceView<'_>> = floating_layouts
        .iter()
        .filter_map(|(id, layout)| {
            space
                .floating(*id)
                .map(|surface| FloatingSurfaceView::new(*id, surface.tree(), layout))
        })
        .collect();
    let main_view = MainSurfaceView {
        tree: space.main(),
        layout: main_layout,
    };
    match &mut next {
        DragState::DraggingTab {
            cursor,
            target,
            surface_target,
            ..
        }
        | DragState::DraggingLeaf {
            cursor,
            target,
            surface_target,
            ..
        } => {
            *cursor = pointer;
            let ctx = DragPolicyContext {
                source_drag: source_policy,
                source_leaf,
                source_surface: source,
                dragging_window: false,
                window_dockable: true,
                dragging_leaf,
            };
            let hit = hit_test_surfaces_filtered(
                pointer, space, &main_view, &views, config, None, &ctx, None,
            );
            let hit = normalize_source_target(hit, source);
            *target = match hit {
                Some(SurfaceDropTarget::Main(target)) => Some(target),
                _ => None,
            };
            *surface_target = hit;
        }
        DragState::DraggingWindow {
            surface: dragged,
            cursor,
            target,
            ..
        } => {
            *cursor = pointer;
            let dockable = space
                .floating(*dragged)
                .is_some_and(|floating| floating_dockable_tree(floating.tree()));
            let ctx = DragPolicyContext {
                source_drag: docking_core::LeafDragPolicy::Free,
                source_leaf: None,
                source_surface: Some(*dragged),
                dragging_window: true,
                window_dockable: dockable,
                dragging_leaf: false,
            };
            *target = hit_test_surfaces_filtered(
                pointer,
                space,
                &main_view,
                &views,
                config,
                None,
                &ctx,
                Some(*dragged),
            );
        }
        _ => {}
    }
    next
}

/// 按显式 `z_order` 从前到后构造可见浮窗描述（几何经宿主夹取）。
fn current_window_specs(
    space: &DockSpace,
    host: &impl PlatformHost,
    viewer: &mut impl TabViewer,
    texts: &DockTexts,
) -> Vec<FloatingWindowSpec> {
    let mut specs = Vec::new();
    for id in space.floating_ids_by_z_order() {
        let Some(surface) = space.floating(id) else {
            continue;
        };
        let window = surface.window();
        if !window.visible || window.minimized {
            continue;
        }
        let (pos, size) = host.clamp_geometry(window.pos, window.size);
        specs.push(FloatingWindowSpec {
            surface: id,
            title: floating_title(surface.tree(), viewer, texts),
            pos,
            size,
            z_order: window.z_order,
            focused: space.focused() == Some(id),
        });
    }
    specs
}

/// 浮窗标题：按布局顺序拼接每个叶子的激活 tab 标题；无标题时回退到
/// [`DockTexts::floating_title`]，分隔符来自 [`DockTexts::title_separator`]。
fn floating_title(tree: &Tree, viewer: &mut impl TabViewer, texts: &DockTexts) -> String {
    let mut titles = Vec::new();
    for (_, node) in tree.iter_leaves() {
        let Node::Leaf { tabs, active, .. } = node else {
            continue;
        };
        if let Some(tab) = tabs.get(*active).or_else(|| tabs.first()) {
            let title = viewer.title(*tab);
            if !title.is_empty() {
                titles.push(title);
            }
        }
    }
    if titles.is_empty() {
        texts.floating_title.clone()
    } else {
        titles.join(&texts.title_separator)
    }
}

fn translate_core_rect(rect: docking_core::Rect, delta: Vec2) -> docking_core::Rect {
    docking_core::Rect::from_min_max(
        Vec2::new(rect.min.x + delta.x, rect.min.y + delta.y),
        Vec2::new(rect.max.x + delta.x, rect.max.y + delta.y),
    )
}

fn shift_event_at(event: Event, delta: Vec2) -> Event {
    match event {
        Event::PointerDown { at, hit } => Event::PointerDown {
            at: Vec2::new(at.x + delta.x, at.y + delta.y),
            hit,
        },
        Event::PointerMove { at } => Event::PointerMove {
            at: Vec2::new(at.x + delta.x, at.y + delta.y),
        },
        Event::PointerUp { at } => Event::PointerUp {
            at: Vec2::new(at.x + delta.x, at.y + delta.y),
        },
        other => other,
    }
}

fn shift_drop_target(target: DropTarget, delta: Vec2) -> DropTarget {
    match target {
        DropTarget::Window { at } => DropTarget::Window {
            at: Vec2::new(at.x + delta.x, at.y + delta.y),
        },
        other => other,
    }
}

fn shift_surface_target(target: SurfaceDropTarget, delta: Vec2) -> SurfaceDropTarget {
    match target {
        SurfaceDropTarget::Main(drop) => SurfaceDropTarget::Main(shift_drop_target(drop, delta)),
        SurfaceDropTarget::Floating { surface, target } => SurfaceDropTarget::Floating {
            surface,
            target: shift_drop_target(target, delta),
        },
        SurfaceDropTarget::Float { at } => SurfaceDropTarget::Float {
            at: Vec2::new(at.x + delta.x, at.y + delta.y),
        },
    }
}

fn shift_drag_state(state: &DragState, delta: Vec2) -> DragState {
    if delta.x == 0.0 && delta.y == 0.0 {
        return state.clone();
    }
    match state {
        DragState::DraggingTab {
            tab,
            origin,
            cursor,
            target,
            surface_target,
        } => DragState::DraggingTab {
            tab: *tab,
            origin: Vec2::new(origin.x + delta.x, origin.y + delta.y),
            cursor: Vec2::new(cursor.x + delta.x, cursor.y + delta.y),
            target: target.map(|target| shift_drop_target(target, delta)),
            surface_target: surface_target.map(|target| shift_surface_target(target, delta)),
        },
        DragState::DraggingLeaf {
            leaf,
            origin,
            cursor,
            target,
            surface_target,
        } => DragState::DraggingLeaf {
            leaf: *leaf,
            origin: Vec2::new(origin.x + delta.x, origin.y + delta.y),
            cursor: Vec2::new(cursor.x + delta.x, cursor.y + delta.y),
            target: target.map(|target| shift_drop_target(target, delta)),
            surface_target: surface_target.map(|target| shift_surface_target(target, delta)),
        },
        DragState::DraggingWindow {
            surface,
            grab_offset,
            cursor,
            target,
        } => DragState::DraggingWindow {
            surface: *surface,
            grab_offset: *grab_offset,
            cursor: Vec2::new(cursor.x + delta.x, cursor.y + delta.y),
            target: target.map(|target| shift_surface_target(target, delta)),
        },
        DragState::Pending { tab, origin, leaf } => DragState::Pending {
            tab: *tab,
            origin: Vec2::new(origin.x + delta.x, origin.y + delta.y),
            leaf: *leaf,
        },
        DragState::PendingLeaf { leaf, origin } => DragState::PendingLeaf {
            leaf: *leaf,
            origin: Vec2::new(origin.x + delta.x, origin.y + delta.y),
        },
        DragState::DraggingSplit {
            split,
            index,
            origin,
            surface,
        } => DragState::DraggingSplit {
            split: *split,
            index: *index,
            origin: Vec2::new(origin.x + delta.x, origin.y + delta.y),
            surface: *surface,
        },
        other => other.clone(),
    }
}

fn push_unique_close(commands: &mut Vec<SpaceCommand>, surface: SurfaceId) {
    let command = SpaceCommand::CloseFloating { surface };
    if !commands.contains(&command) {
        commands.push(command);
    }
}

/// 按宿主工作区夹取与平台相关的几何参数。
fn clamp_space_command(command: SpaceCommand, host: &impl PlatformHost) -> SpaceCommand {
    match command {
        SpaceCommand::SetWindowGeometry { surface, pos, size } => {
            let (pos, size) = host.clamp_geometry(pos, size);
            SpaceCommand::SetWindowGeometry { surface, pos, size }
        }
        SpaceCommand::FloatTab { tab, at, size } => {
            let (pos, size) = host.clamp_geometry(at, size);
            SpaceCommand::FloatTab { tab, at: pos, size }
        }
        SpaceCommand::FloatLeaf { leaf, at, size } => {
            let (pos, size) = host.clamp_geometry(at, size);
            SpaceCommand::FloatLeaf {
                leaf,
                at: pos,
                size,
            }
        }
        SpaceCommand::MoveTab {
            tab,
            target: SurfaceDropTarget::Float { at },
        } => {
            let size = WindowState::default().size;
            let (pos, _) = host.clamp_geometry(at, size);
            SpaceCommand::MoveTab {
                tab,
                target: SurfaceDropTarget::Float { at: pos },
            }
        }
        SpaceCommand::MoveLeaf {
            leaf,
            source,
            target: SurfaceDropTarget::Float { at },
        } => {
            let size = WindowState::default().size;
            let (pos, _) = host.clamp_geometry(at, size);
            SpaceCommand::MoveLeaf {
                leaf,
                source,
                target: SurfaceDropTarget::Float { at: pos },
            }
        }
        other => other,
    }
}

/// 浮窗是否全部叶子允许合并（不含 `StayInLeaf` / `Locked`）。
fn floating_dockable_tree(tree: &Tree) -> bool {
    tree.iter_leaves().all(|(_, node)| match node {
        Node::Leaf { policy, .. } => policy.allows_relocate(),
        Node::Split { .. } => true,
    })
}

fn window_drag_dockable(state: &DragState, space: &DockSpace) -> bool {
    match state {
        DragState::DraggingWindow { surface, .. } => space
            .floating(*surface)
            .is_some_and(|floating| floating_dockable_tree(floating.tree())),
        _ => true,
    }
}

fn make_overlay_context<'a>(
    interaction: &Interaction,
    main_tree: Option<&'a Tree>,
    floating_trees: &'a [(SurfaceId, &'a Tree)],
) -> OverlayContext<'a> {
    OverlayContext {
        hit: interaction.config().hit,
        main_tree,
        floating_trees,
        source_policy: interaction.current_drag_policy(),
        source_leaf: interaction.drag_source_leaf(),
        source_surface: interaction.drag_source_surface(),
        dragging_window: matches!(interaction.state(), DragState::DraggingWindow { .. }),
        window_dockable: true,
        dragging_leaf: matches!(interaction.state(), DragState::DraggingLeaf { .. }),
    }
}

fn ghost_title(
    state: &DragState,
    source: Option<SurfaceId>,
    main_tree: Option<&Tree>,
    viewer: &mut impl TabViewer,
) -> Option<String> {
    match state {
        DragState::DraggingTab { tab, .. } => Some(viewer.title(*tab)),
        DragState::DraggingLeaf { leaf, .. } => main_tree
            .and_then(|tree| tree.active_tab(*leaf))
            .map(|tab| viewer.title(tab)),
        _ => {
            let _ = source;
            None
        }
    }
}

fn leaf_ghost_title(
    space: &DockSpace,
    leaf: NodeId,
    source: Option<SurfaceId>,
    viewer: &mut impl TabViewer,
) -> Option<String> {
    let tree = match source {
        None => space.main(),
        Some(id) => space.floating(id)?.tree(),
    };
    let tab = tree.active_tab(leaf)?;
    Some(viewer.title(tab))
}

/// 组合主 surface 与各浮窗的分隔条几何来源。
struct CompositeSplitMetrics<'a> {
    main: SplitMetricsTable<'a>,
    floating: Vec<(SurfaceId, SplitMetricsTable<'a>)>,
}

impl SplitMetricsSource for CompositeSplitMetrics<'_> {
    fn split_metrics(&self, split: NodeId, index: usize) -> Option<SplitMetrics> {
        self.main.split_metrics(split, index)
    }

    fn split_metrics_in_surface(
        &self,
        surface: Option<SurfaceId>,
        split: NodeId,
        index: usize,
    ) -> Option<SplitMetrics> {
        match surface {
            None => self.main.split_metrics(split, index),
            Some(id) => self
                .floating
                .iter()
                .find(|(surface, _)| *surface == id)
                .and_then(|(_, table)| table.split_metrics(split, index)),
        }
    }
}

/// 收集本帧的指针 / 键盘事件。
///
/// 规则：按下这一帧只发 `PointerDown`；按住期间每帧发 `PointerMove`；抬起这一帧
/// 发 `PointerUp`（即使同帧按下又抬起，也是先 Down 后 Up，恰好落到「点击」分支）。
fn collect_events(ui: &Ui, hits: &HitMap) -> Vec<Event> {
    let (pointer, pressed, released, down, focused, escape) = ui.input(|input| {
        (
            input.pointer.latest_pos(),
            input.pointer.primary_pressed(),
            input.pointer.primary_released(),
            input.pointer.primary_down(),
            input.focused,
            input.key_pressed(egui::Key::Escape),
        )
    });

    let mut events = Vec::new();
    if escape {
        events.push(Event::Escape);
    }
    if !focused {
        // 窗口失焦时取消进行中的手势，避免松开事件丢失后状态机卡在拖拽态。
        events.push(Event::FocusLost);
    }
    if let Some(pos) = pointer {
        let at = Vec2::new(pos.x, pos.y);
        if pressed {
            events.push(Event::PointerDown {
                at,
                hit: hits.pointer_hit(at),
            });
        } else if down {
            events.push(Event::PointerMove { at });
        }
        if released {
            events.push(Event::PointerUp { at });
        }
    }
    events
}

/// 双击分隔条：复位到两侧各一半。
fn double_click_resize(ui: &Ui, hits: &HitMap) -> Option<Command> {
    let double = ui.input(|input| {
        input
            .pointer
            .button_double_clicked(egui::PointerButton::Primary)
    });
    if !double {
        return None;
    }
    let pos = ui.input(|input| input.pointer.latest_pos())?;
    match hits.pointer_hit(Vec2::new(pos.x, pos.y)) {
        PointerHit::Separator { split, index } => Some(Command::Resize {
            split,
            index,
            fraction: double_click_fraction(),
        }),
        _ => None,
    }
}

/// 按 `(split, index)` 提供分隔条几何：两侧最小长度、父长度与当前比例。
///
/// 节点最小占位尺寸是纯只读的派生数据，首次查询时惰性计算并缓存。
struct SplitMetricsTable<'a> {
    tree: &'a Tree,
    layout: &'a Layout,
    style: Style,
    tab_minimum: &'a dyn Fn(TabId) -> Vec2,
    minima: RefCell<Option<HashMap<NodeId, Vec2>>>,
}

impl<'a> SplitMetricsTable<'a> {
    fn new(
        tree: &'a Tree,
        layout: &'a Layout,
        style: &Style,
        tab_minimum: &'a dyn Fn(TabId) -> Vec2,
    ) -> Self {
        Self {
            tree,
            layout,
            style: style.sanitized(),
            tab_minimum,
            minima: RefCell::new(None),
        }
    }
}

impl SplitMetricsSource for SplitMetricsTable<'_> {
    fn split_metrics(&self, split: NodeId, index: usize) -> Option<SplitMetrics> {
        let Some(Node::Split {
            axis,
            children,
            fractions,
        }) = self.tree.node(split)
        else {
            return None;
        };
        let child_a = *children.get(index)?;
        let child_b = *children.get(index + 1)?;
        let parent = self.layout.rect_of(split)?;
        let parent_len = match axis {
            Axis::Horizontal => parent.width(),
            Axis::Vertical => parent.height(),
        };

        let mut cached = self.minima.borrow_mut();
        let minima =
            cached.get_or_insert_with(|| minimum_sizes(self.tree, &self.style, self.tab_minimum));
        let extent = |node: NodeId| {
            let size = minima.get(&node).copied().unwrap_or(Vec2::ZERO);
            match axis {
                Axis::Horizontal => size.x,
                Axis::Vertical => size.y,
            }
        };
        Some(SplitMetrics {
            axis: *axis,
            parent_len,
            fraction: fractions.get(index).copied().unwrap_or(0.5),
            min_a: extent(child_a),
            min_b: extent(child_b),
            separator: self.style.separator,
        })
    }
}

/// 每个节点的最小占位尺寸。
///
/// 与 `docking-core/src/min_size.rs` 同一规则：叶子取 `min_leaf` 与该叶子所有 tab
/// 最小尺寸的逐分量最大值、高度再加 tab 条；Split 沿分割方向累加孩子、再加分隔条。
/// `docking-core` 没有公开这组中间结果，而 `SplitMetrics` 需要两侧最小长度才能做
/// 夹取，所以这里按公开的 `Tree` / `Style` / viewer 值重算——它不产生任何节点几何
/// 矩形，几何仍然只来自 `Layout`。
fn minimum_sizes(
    tree: &Tree,
    style: &Style,
    tab_minimum: &dyn Fn(TabId) -> Vec2,
) -> HashMap<NodeId, Vec2> {
    let style = style.sanitized();
    let mut sizes: HashMap<NodeId, Vec2> = HashMap::new();
    let Some(root) = tree.root() else {
        return sizes;
    };

    // 显式后序 DFS：展开标记 + `on_path` 环保护，避免递归与无限循环。
    let mut pending: Vec<(NodeId, bool)> = vec![(root, false)];
    let mut on_path: HashSet<NodeId> = HashSet::new();
    while let Some((node, expanded)) = pending.pop() {
        if expanded {
            on_path.remove(&node);
            if let Some(value) = node_minimum(tree, &style, &sizes, node, tab_minimum) {
                sizes.insert(node, value);
            }
            continue;
        }
        if sizes.contains_key(&node) || !on_path.insert(node) {
            continue;
        }
        pending.push((node, true));
        if let Some(Node::Split { children, .. }) = tree.node(node) {
            for child in children.iter().rev() {
                pending.push((*child, false));
            }
        }
    }
    sizes
}

/// 单个节点的最小占位尺寸（自底向上；孩子缺失按 0）。
fn node_minimum(
    tree: &Tree,
    style: &Style,
    sizes: &HashMap<NodeId, Vec2>,
    node: NodeId,
    tab_minimum: &dyn Fn(TabId) -> Vec2,
) -> Option<Vec2> {
    match tree.node(node)? {
        Node::Leaf { tabs, .. } => {
            let mut content = style.min_leaf;
            for tab in tabs {
                content = content.max(tab_minimum(*tab).sanitized());
            }
            Some(Vec2::new(content.x, content.y + style.tab_bar_height))
        }
        Node::Split { axis, children, .. } => {
            let mut along = 0.0_f32;
            let mut across = 0.0_f32;
            for child in children {
                let size = sizes.get(child).copied().unwrap_or(Vec2::ZERO);
                match axis {
                    Axis::Horizontal => {
                        along += size.x;
                        across = across.max(size.y);
                    }
                    Axis::Vertical => {
                        along += size.y;
                        across = across.max(size.x);
                    }
                }
            }
            along += style.separator * children.len().saturating_sub(1) as f32;
            Some(match axis {
                Axis::Horizontal => Vec2::new(along, across),
                Axis::Vertical => Vec2::new(across, along),
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::i18n::DockTexts;

    struct FixedTitles(&'static str);

    impl TabViewer for FixedTitles {
        fn title(&mut self, _tab: TabId) -> String {
            self.0.to_owned()
        }

        fn ui(&mut self, _ui: &mut Ui, _tab: TabId) {}

        fn closable(&self, _tab: TabId) -> bool {
            true
        }

        fn min_size(&self, _tab: TabId) -> Vec2 {
            Vec2::new(40.0, 30.0)
        }
    }

    #[test]
    fn floating_default_title_follows_style_texts() {
        let empty = Tree::new();
        let mut viewer = FixedTitles("");
        let mut texts = DockTexts::default();
        assert_eq!(floating_title(&empty, &mut viewer, &texts), "Floating");

        texts = DockTexts::zh_cn();
        assert_eq!(floating_title(&empty, &mut viewer, &texts), "浮窗");

        let single = Tree::new_with_leaf(vec![TabId::mint()]).expect("leaf");
        assert_eq!(floating_title(&single, &mut viewer, &texts), "浮窗");
    }

    #[test]
    fn floating_title_joins_with_localized_separator() {
        let first = TabId::mint();
        let second = TabId::mint();
        let mut tree = Tree::new_with_leaf(vec![first]).expect("leaf");
        let root = tree.root().expect("root");
        tree.split_leaf(root, Axis::Horizontal, vec![second], false)
            .expect("split");
        let mut viewer = FixedTitles("标签");
        let mut texts = DockTexts::zh_cn();
        texts.title_separator = " / ".to_owned();
        assert_eq!(floating_title(&tree, &mut viewer, &texts), "标签 / 标签");
    }
}
