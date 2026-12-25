use tessel_core::{NodeId, ViewRendererHelper, WalkthroughInput};

use crate::input::{handle_global_shortcuts, handle_ui_layout_shortcuts, GlobalShortcutContext};
use crate::tabs::{NewProjectKind, TabSession};
use crate::ui;

use super::camera_mcp::{smooth_step_camera, smooth_step_light};
use super::state::{
    active_reference_plane_root, advance_walkthrough_gait_state, handle_dropped_files,
    is_canvas_mode, request_mode_switch, should_confirm_discard, GaitStepInput, ModeSwitchContext,
    PendingModeSwitch, StudioState,
};
use super::{should_engage_first_person_pointer_lock, GpuState};

#[derive(Clone, Copy)]
struct FrameModalFlags {
    blocking_shortcuts: bool,
    other_blocking_shortcuts_toggle: bool,
    other_blocking_palette: bool,
}

#[derive(Clone, Copy)]
struct TopBarFrameFlags {
    software_fallback: bool,
    is_studio_workspace: bool,
}

#[derive(Clone, Copy, Default)]
struct UiVisDelta {
    changed: bool,
    grid_toggled: Option<bool>,
}

pub(super) struct FrameUiOutputs {
    pub(super) desired_viewport: (u32, u32),
    pub(super) hover_voxel: Option<tessel_core::VoxelCoord>,
    pub(super) active_gizmo_axis: Option<tessel_render::GizmoAxis>,
    pub(super) placement_ghost: Option<tessel_render::PlacementGhost>,
    pub(super) poly_face_handle: Option<tessel_render::PolyFaceHandleOverlay>,
    pub(super) character_overlay: tessel_render::CharacterViewportOverlay,
    pub(super) quick_action: ui::quick_start::QuickStartAction,
    pub(super) quick_action_confirmed: bool,
    pub(super) top_actions: ui::top_bar::TopBarActions,
    pub(super) toggle_mcp_server: bool,
    pub(super) rotate_mcp: bool,
    pub(super) save_and_quit: bool,
    pub(super) export_action: ui::export_dialog::ExportAction,
    pub(super) converter_action: ui::converter_dialog::ConverterAction,
    pub(super) vs_bar_action: ui::virtual_studio_bar::VirtualStudioBarAction,
    pub(super) vr_bar_action: ui::view_renderer_bar::ViewRendererBarAction,
    pub(super) open_vs_node: Option<NodeId>,
    pub(super) palette_open_vs: bool,
    pub(super) rig_io: ui::RigIoRequests,
    pub(super) tab_bar_actions: ui::tab_bar::TabBarActions,
    pub(super) removed_workspace_id: Option<String>,
    pub(super) dropped_dirty: bool,
}

impl FrameUiOutputs {
    fn new(desired_viewport: (u32, u32), save_and_quit: bool) -> Self {
        Self {
            desired_viewport,
            hover_voxel: None,
            active_gizmo_axis: None,
            placement_ghost: None,
            poly_face_handle: None,
            character_overlay: tessel_render::CharacterViewportOverlay::default(),
            quick_action: ui::quick_start::QuickStartAction::None,
            quick_action_confirmed: false,
            top_actions: ui::top_bar::TopBarActions::default(),
            toggle_mcp_server: false,
            rotate_mcp: false,
            save_and_quit,
            export_action: ui::export_dialog::ExportAction::None,
            converter_action: ui::converter_dialog::ConverterAction::None,
            vs_bar_action: ui::virtual_studio_bar::VirtualStudioBarAction::None,
            vr_bar_action: ui::view_renderer_bar::ViewRendererBarAction::None,
            open_vs_node: None,
            palette_open_vs: false,
            rig_io: ui::RigIoRequests::default(),
            tab_bar_actions: ui::tab_bar::TabBarActions::default(),
            removed_workspace_id: None,
            dropped_dirty: false,
        }
    }
}

pub(super) fn run_egui_frame(
    gpu: &mut GpuState,
    studio: &mut StudioState,
) -> (egui::FullOutput, FrameUiOutputs) {
    let raw_input = gpu.egui_state.take_egui_input(&gpu.window);
    let save_and_quit = std::mem::take(&mut studio.dialogs.pending_save_and_quit);
    let mut out = FrameUiOutputs::new(gpu.viewport_renderer.size(), save_and_quit);
    let vp_phys = gpu.viewport_renderer.size();
    let software_fallback = gpu.software_fallback;
    let viewport_texture_id = gpu.viewport_texture_id;
    let window_focused = gpu.window_focused;

    let full_output = gpu.egui_ctx.run(raw_input, |ctx| {
        sync_scene_uid_and_smooth_cameras(ctx, studio);

        let mut requested_mode: Option<tessel_core::AppMode> = None;
        let modal_blocking_shortcuts = studio.any_blocking_modal_open();
        let other_modals_blocking_shortcuts_toggle =
            modal_blocking_shortcuts && !studio.dialogs.shortcuts_open;
        let other_modals_blocking_palette =
            modal_blocking_shortcuts && !studio.dialogs.command_palette.open;
        let modal_flags = FrameModalFlags {
            blocking_shortcuts: modal_blocking_shortcuts,
            other_blocking_shortcuts_toggle: other_modals_blocking_shortcuts_toggle,
            other_blocking_palette: other_modals_blocking_palette,
        };
        let ppp_cur = ctx.pixels_per_point().max(0.5);
        let viewport_logical_size = [vp_phys.0 as f32 / ppp_cur, vp_phys.1 as f32 / ppp_cur];

        step_walkthrough_and_walk_camera(ctx, studio, modal_blocking_shortcuts, &mut out);
        let ui_vis_delta = handle_frame_shortcuts(
            ctx,
            studio,
            viewport_logical_size,
            modal_flags,
            &mut requested_mode,
            &mut out,
        );

        let is_studio_workspace = studio.tabs.active().is_studio_workspace();
        ui::set_active_tab_is_studio_workspace(ctx, is_studio_workspace);
        let requested_poly_entry = show_top_and_bars(
            ctx,
            studio,
            TopBarFrameFlags {
                software_fallback,
                is_studio_workspace,
            },
            ui_vis_delta,
            &mut requested_mode,
            &mut out,
        );
        show_workspace_panels_and_viewport(
            ctx,
            studio,
            viewport_texture_id,
            window_focused,
            modal_blocking_shortcuts,
            &mut out,
        );
        show_dialogs_and_palette(
            ctx,
            studio,
            is_studio_workspace,
            viewport_logical_size,
            other_modals_blocking_shortcuts_toggle,
            &mut requested_mode,
            &mut out,
        );
        handle_mode_and_confirmation_modals(
            ctx,
            studio,
            requested_poly_entry,
            requested_mode,
            &mut out,
        );
    });

    (full_output, out)
}

fn sync_scene_uid_and_smooth_cameras(ctx: &egui::Context, studio: &mut StudioState) {
    ui::set_active_tab_is_virtual_studio(ctx, studio.tabs.active().is_virtual_studio());
    let scene_uid_key = egui::Id::new("tessel_last_scene_uid");
    let cur_uid = studio.tabs.active().scene.scene_uid();
    let prev_uid = ctx.data(|d| d.get_temp::<u64>(scene_uid_key));
    if prev_uid.is_some_and(|uid| uid != cur_uid) {
        ui::clear_rig_status(ctx);
        ui::clear_debounced_commands(ctx);
    }
    ctx.data_mut(|d| d.insert_temp(scene_uid_key, cur_uid));

    let dt = ctx.input(|i| i.unstable_dt).clamp(0.001, 0.05);
    let tab = studio.tabs.active_mut();
    if let Some(goal) = tab.camera_3d_target {
        if smooth_step_camera(&mut tab.camera_3d, goal, dt) {
            ctx.request_repaint();
        } else {
            tab.camera_3d_target = None;
        }
    }
    if let Some(goal) = tab.showcase_camera_target {
        if smooth_step_camera(&mut tab.showcase_camera, goal, dt) {
            ctx.request_repaint();
        } else {
            tab.showcase_camera_target = None;
        }
    }
    let (target_az, target_el, snap_light) = if tab.scene.view_renderer.active
        && !tab.is_studio_workspace()
        && tab.scene.active_mode == tessel_core::AppMode::Voxel
    {
        (
            studio.walkthrough.look_dev.sun_azimuth,
            studio.walkthrough.look_dev.sun_elevation,
            true,
        )
    } else {
        (
            tab.scene.light_azimuth,
            tab.scene.light_elevation,
            matches!(
                studio.interaction.scene_gadget_drag,
                Some(ui::viewport::SceneGadgetDrag::Sun { .. })
            ),
        )
    };
    if snap_light {
        tab.display_light_azimuth = target_az;
        tab.display_light_elevation = target_el;
    } else if smooth_step_light(
        &mut tab.display_light_azimuth,
        &mut tab.display_light_elevation,
        target_az,
        target_el,
        dt,
    ) {
        ctx.request_repaint();
    }
}

fn step_walkthrough_and_walk_camera(
    ctx: &egui::Context,
    studio: &mut StudioState,
    modal_blocking_shortcuts: bool,
    out: &mut FrameUiOutputs,
) {
    let view_renderer_active = studio.tabs.active().scene.view_renderer.active;
    if view_renderer_active {
        studio.interaction.walk_view = false;
        if ctx.wants_keyboard_input() || modal_blocking_shortcuts {
            return;
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            if studio.walkthrough.pointer_lock {
                studio.walkthrough.pointer_lock = false;
                ctx.request_repaint();
            } else {
                out.vr_bar_action = ui::view_renderer_bar::ViewRendererBarAction::ExitViewRenderer;
            }
            return;
        }
        let helper = studio.tabs.active().scene.view_renderer.active_helper;
        let (forward, right, up, sprint, jump_pressed, step_dt) = ctx.input(|i| {
            let mut f = 0.0_f32;
            let mut r = 0.0_f32;
            let mut u = 0.0_f32;
            if i.key_down(egui::Key::W) || i.key_down(egui::Key::ArrowUp) {
                f += 1.0;
            }
            if i.key_down(egui::Key::S) || i.key_down(egui::Key::ArrowDown) {
                f -= 1.0;
            }
            if i.key_down(egui::Key::D) || i.key_down(egui::Key::ArrowRight) {
                r += 1.0;
            }
            if i.key_down(egui::Key::A) || i.key_down(egui::Key::ArrowLeft) {
                r -= 1.0;
            }
            if i.key_down(egui::Key::E) {
                u += 1.0;
            }
            if i.key_down(egui::Key::Q) {
                u -= 1.0;
            }
            (
                f,
                r,
                u,
                i.modifiers.shift,
                i.key_pressed(egui::Key::Space),
                i.stable_dt.clamp(0.0, 0.1),
            )
        });
        match helper {
            ViewRendererHelper::CameraWalkNoclip => {
                studio.walkthrough.character = None;
                if forward != 0.0 || right != 0.0 || up != 0.0 {
                    let speed = if sprint { 11.25_f32 } else { 4.5_f32 };
                    let tab = studio.tabs.active_mut();
                    tab.camera_3d_target = None;
                    tab.camera_3d.walk_noclip(
                        forward * speed * step_dt,
                        right * speed * step_dt,
                        up * speed * step_dt,
                    );
                    ctx.request_repaint();
                }
            }
            ViewRendererHelper::SpawnCharacterHelper => {
                let (toggle_eye_cam, toggle_pointer_lock) = ctx.input(|i| {
                    let plain = !i.modifiers.command
                        && !i.modifiers.ctrl
                        && !i.modifiers.alt
                        && !i.modifiers.shift;
                    (
                        plain && i.key_pressed(egui::Key::C),
                        plain && i.key_pressed(egui::Key::L),
                    )
                });
                if toggle_eye_cam {
                    studio.set_walkthrough_camera_view(studio.walkthrough.camera_view.toggled());
                    ctx.request_repaint();
                } else if toggle_pointer_lock
                    && studio.walkthrough.camera_view
                        == ui::view_renderer_bar::WalkthroughCameraView::FirstPersonEye
                {
                    studio.walkthrough.pointer_lock = !studio.walkthrough.pointer_lock;
                    ctx.request_repaint();
                }
                let tab = studio.tabs.active_mut();
                studio.walkthrough.bvh.sync(&tab.scene);
                if studio.walkthrough.character.is_none() {
                    let t = tab.camera_3d.target;
                    studio.walkthrough.character = Some(tessel_core::spawn_walkthrough_character(
                        &tab.scene,
                        &studio.walkthrough.bvh,
                        [t.x, t.z],
                        t.y,
                        tab.camera_3d.yaw,
                        studio.walkthrough.character_config,
                    ));
                }
                if let Some(ch) = studio.walkthrough.character.as_mut() {
                    let prev_xz = glam::Vec2::new(ch.feet_position.x, ch.feet_position.z);
                    let input = WalkthroughInput {
                        move_forward: forward,
                        move_right: right,
                        sprint,
                        jump_pressed,
                        yaw: tab.camera_3d.yaw,
                    };
                    tessel_core::step_walkthrough_character(
                        ch,
                        &tab.scene,
                        &studio.walkthrough.bvh,
                        input,
                        step_dt,
                    );
                    let next_xz = glam::Vec2::new(ch.feet_position.x, ch.feet_position.z);
                    let moved_dist = (next_xz - prev_xz).length();
                    let (new_phase, new_blend, gait_mode) =
                        advance_walkthrough_gait_state(GaitStepInput {
                            current_phase_rad: studio.walkthrough.walk_phase,
                            current_blend: studio.walkthrough.walk_blend,
                            moved_dist,
                            dt: step_dt,
                            grounded: ch.grounded,
                            character_height_m: ch.config.height,
                            walk_speed_mps: ch.config.walk_speed,
                            gravity: ch.config.gravity,
                        });
                    studio.walkthrough.walk_phase = new_phase;
                    studio.walkthrough.walk_blend = new_blend;
                    studio.walkthrough.gait_mode = gait_mode;
                    tab.camera_3d_target = None;
                    ui::view_renderer_bar::apply_walkthrough_camera_pose(
                        &mut tab.camera_3d,
                        ch,
                        studio.walkthrough.camera_view,
                    );
                    if forward != 0.0
                        || right != 0.0
                        || jump_pressed
                        || !ch.grounded
                        || ch.velocity.length_squared() > 1e-4
                        || studio.walkthrough.walk_blend > 0.005
                        || studio.walkthrough.gait_mode != tessel_core::math::GaitMode::Idle
                    {
                        ctx.request_repaint();
                    }
                }
            }
        }
        return;
    }

    if studio.tabs.active().scene.active_mode == tessel_core::AppMode::Pixel {
        studio.interaction.walk_view = false;
        return;
    }
    if studio.interaction.walk_view
        && !ctx.wants_keyboard_input()
        && !modal_blocking_shortcuts
        && studio.interaction.gizmo_drag.is_none()
        && studio.interaction.scene_gadget_drag.is_none()
    {
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            studio.interaction.walk_view = false;
            studio.interaction.free_view = false;
        } else {
            let (forward, right, sprint, dt) = ctx.input(|i| {
                let mut f = 0.0_f32;
                let mut r = 0.0_f32;
                if i.key_down(egui::Key::W) || i.key_down(egui::Key::ArrowUp) {
                    f += 1.0;
                }
                if i.key_down(egui::Key::S) || i.key_down(egui::Key::ArrowDown) {
                    f -= 1.0;
                }
                if i.key_down(egui::Key::D) || i.key_down(egui::Key::ArrowRight) {
                    r += 1.0;
                }
                if i.key_down(egui::Key::A) || i.key_down(egui::Key::ArrowLeft) {
                    r -= 1.0;
                }
                (f, r, i.modifiers.shift, i.stable_dt.clamp(0.0, 0.1))
            });
            if forward != 0.0 || right != 0.0 {
                let speed = if sprint { 2.5_f32 } else { 1.0_f32 };
                let tab = studio.tabs.active_mut();
                tab.camera_3d_target = None;
                tab.camera_3d.walk(forward * speed * dt, right * speed * dt);
                ctx.request_repaint();
            }
        }
    }
}

fn handle_frame_shortcuts(
    ctx: &egui::Context,
    studio: &mut StudioState,
    viewport_logical_size: [f32; 2],
    modal_flags: FrameModalFlags,
    requested_mode: &mut Option<tessel_core::AppMode>,
    out: &mut FrameUiOutputs,
) -> UiVisDelta {
    let mut ui_vis_delta = UiVisDelta::default();
    let view_renderer_active = studio.tabs.active().scene.view_renderer.active;
    let no_active_drag =
        studio.interaction.gizmo_drag.is_none() && studio.interaction.scene_gadget_drag.is_none();

    if !modal_flags.blocking_shortcuts && no_active_drag {
        let layout_out = handle_ui_layout_shortcuts(ctx, &mut studio.settings.ui_visibility);
        if layout_out.changed {
            ui_vis_delta.changed = true;
            ui_vis_delta.grid_toggled = layout_out.grid_toggled;
        }
        let tab = studio.tabs.active_mut();
        if let Some(err) = handle_global_shortcuts(
            ctx,
            GlobalShortcutContext {
                scene: &mut tab.scene,
                history: &mut tab.history,
                camera_3d: &mut tab.camera_3d,
                camera_3d_target: &mut tab.camera_3d_target,
                camera_2d: &mut tab.camera_2d,
                viewport_logical_size,
                requested_mode,
            },
        ) {
            tracing::error!("{err}");
            studio.dialogs.last_error = Some(err);
        }
        if ui::viewport::handle_viewport_navigation_shortcuts(
            ctx,
            &mut tab.scene,
            &mut studio.interaction.gizmo_mode,
            &mut studio.interaction.show_transform_gizmo,
            &mut studio.interaction.interaction_tool,
            &mut studio.interaction.free_view,
            &mut studio.interaction.pan_view,
            &mut studio.interaction.pan_axis_lock,
            &mut studio.interaction.walk_view,
            &mut tab.render_preview,
            &mut studio.interaction.selected_showcase_camera,
        ) {
            ctx.request_repaint();
        }
    }
    if !ctx.wants_keyboard_input()
        && !modal_flags.other_blocking_shortcuts_toggle
        && no_active_drag
        && ctx.input(|i| {
            !i.modifiers.command
                && !i.modifiers.ctrl
                && !i.modifiers.alt
                && i.events
                    .iter()
                    .any(|e| matches!(e, egui::Event::Text(t) if t == "?"))
        })
    {
        studio.dialogs.shortcuts_open = !studio.dialogs.shortcuts_open;
    }
    if !ctx.wants_keyboard_input()
        && ctx.input(|i| i.modifiers.command && !i.modifiers.alt && i.key_pressed(egui::Key::K))
        && !modal_flags.other_blocking_palette
        && no_active_drag
    {
        studio.dialogs.command_palette.open = !studio.dialogs.command_palette.open;
        if !studio.dialogs.command_palette.open {
            studio.dialogs.command_palette.query.clear();
            studio.dialogs.command_palette.selected_index = 0;
        }
    }
    if !ctx.wants_keyboard_input() && !modal_flags.blocking_shortcuts && no_active_drag {
        if ctx.input(|i| {
            i.modifiers.command
                && !i.modifiers.shift
                && !i.modifiers.alt
                && i.key_pressed(egui::Key::E)
        }) {
            studio.dialogs.export_dialog.open = true;
        }
        if ctx.input(|i| {
            i.modifiers.command
                && i.modifiers.shift
                && !i.modifiers.alt
                && i.key_pressed(egui::Key::S)
        }) {
            out.top_actions.save_as_project = true;
        } else if ctx.input(|i| {
            i.modifiers.command
                && !i.modifiers.shift
                && !i.modifiers.alt
                && i.key_pressed(egui::Key::S)
        }) {
            out.top_actions.save_project = true;
        }
        if ctx.input(|i| {
            i.modifiers.command
                && !i.modifiers.shift
                && !i.modifiers.alt
                && i.key_pressed(egui::Key::O)
        }) {
            out.top_actions.open_bundle_folder = true;
        }
        if !view_renderer_active {
            if ctx.input(|i| {
                i.modifiers.command
                    && !i.modifiers.shift
                    && !i.modifiers.alt
                    && i.key_pressed(egui::Key::I)
            }) {
                if studio.tabs.active().is_studio_workspace() {
                    out.top_actions.import_studio_mesh_module = true;
                } else {
                    out.top_actions.import_mesh = true;
                }
            }
            if ctx.input(|i| {
                i.modifiers.command
                    && !i.modifiers.shift
                    && !i.modifiers.alt
                    && i.key_pressed(egui::Key::N)
            }) {
                out.top_actions.new_project = true;
            }
        }
    }
    ui_vis_delta
}

fn show_top_and_bars(
    ctx: &egui::Context,
    studio: &mut StudioState,
    flags: TopBarFrameFlags,
    mut ui_vis_delta: UiVisDelta,
    requested_mode: &mut Option<tessel_core::AppMode>,
    out: &mut FrameUiOutputs,
) -> Option<tessel_core::GroupTypeFile> {
    let mcp_port = studio.mcp.server.as_ref().map(|h| h.port);
    let bar = {
        let tab = studio.tabs.active_mut();
        ui::top_bar::show_top_bar(
            ctx,
            &mut tab.scene,
            &mut tab.history,
            flags.software_fallback,
            &mut studio.dialogs.export_dialog.open,
            mcp_port,
            flags.is_studio_workspace,
            &mut studio.settings.ui_visibility,
            studio.dialogs.pixel_preview.open,
        )
    };
    if bar.ui_visibility_changed {
        ui_vis_delta.changed = true;
        if bar.grid_toggled.is_some() {
            ui_vis_delta.grid_toggled = bar.grid_toggled;
        }
    }
    if ui_vis_delta.changed {
        studio.interaction.show_transform_gizmo = studio.settings.ui_visibility.transform_gizmo;
        let sg = studio.settings.ui_visibility.sun_camera_gadgets;
        studio.interaction.gadget_visibility.camera = sg;
        studio.interaction.gadget_visibility.sun = sg;
        if !studio.settings.ui_visibility.light_gizmos {
            studio.interaction.light_gizmo_selection.spot_rim_target = None;
        }
        if let Some(show_grid) = ui_vis_delta.grid_toggled {
            let tab = studio.tabs.active_mut();
            tab.camera_2d.show_grid = show_grid;
            if !tab.scene.is_view_renderer_locked() && tab.scene.environment.show_grid != show_grid
            {
                let mut next_env = tab.scene.environment;
                next_env.show_grid = show_grid;
                ui::exec_history(
                    ctx,
                    &mut tab.history,
                    &mut tab.scene,
                    tessel_core::Command::SetEnvironmentSettings(next_env),
                );
            }
        }
        if let Err(err) = studio.settings.save(&studio.paths) {
            tracing::warn!(error = %err, "Failed to save studio settings");
            studio.dialogs.last_error = Some(err.to_string());
        }
    }

    out.top_actions.open_mcp |= bar.open_mcp;
    out.top_actions.save_project |= bar.save_project;
    out.top_actions.save_as_project |= bar.save_as_project;
    out.top_actions.open_project |= bar.open_project;
    out.top_actions.open_bundle_folder |= bar.open_bundle_folder;
    out.top_actions.open_converter |= bar.open_converter;
    out.top_actions.toggle_view_renderer |= bar.toggle_view_renderer;
    out.top_actions.new_project |= bar.new_project;
    out.top_actions.new_studio_project |= bar.new_studio_project;
    out.top_actions.import_mesh |= bar.import_mesh;
    out.top_actions.import_vox |= bar.import_vox;
    out.top_actions.import_studio_tessel_folder |= bar.import_studio_tessel_folder;
    out.top_actions.import_studio_mesh_module |= bar.import_studio_mesh_module;
    out.top_actions.open_settings |= bar.open_settings;
    out.top_actions.open_welcome |= bar.open_welcome;
    out.top_actions.open_about |= bar.open_about;
    out.top_actions.open_shortcuts |= bar.open_shortcuts;
    if let Some(mode) = bar.request_mode_switch {
        *requested_mode = Some(mode);
    }

    out.tab_bar_actions = ui::tab_bar::show_tab_bar(
        ctx,
        studio.tabs.tabs(),
        studio.tabs.active_id(),
        &studio.settings.workspaces,
    );
    if let Some(vs_session) = studio.tabs.active().virtual_studio.as_ref() {
        out.vs_bar_action = ui::virtual_studio_bar::show_virtual_studio_bar(
            ctx,
            vs_session,
            studio.tabs.active().scene.is_view_renderer_locked(),
        );
    }
    if studio.tabs.active().scene.view_renderer.active {
        let ws_kind = studio.active_view_renderer_workspace_kind();
        let active_scene = &studio.tabs.active().scene;
        let available_groups: Vec<tessel_core::GroupPath> =
            active_scene.render_refs.keys().cloned().collect();
        let bar_act = ui::view_renderer_bar::show_view_renderer_bar(
            ctx,
            active_scene.view_renderer,
            ws_kind,
            studio.walkthrough.look_dev,
            studio.walkthrough.character.as_ref(),
            studio.walkthrough.camera_view,
            studio.walkthrough.pointer_lock,
            studio.walkthrough.helper_visual,
            studio.walkthrough.character_preset,
            studio.walkthrough.character_config,
            ui::view_renderer_bar::ViewRendererReviewUi {
                solo_group: active_scene.solo_group.as_ref(),
                available_groups: &available_groups,
                section_plane: active_scene.section_plane,
            },
        );
        if bar_act != ui::view_renderer_bar::ViewRendererBarAction::None {
            out.vr_bar_action = bar_act;
        }
    }
    if studio.settings.ui_visibility.status_bar {
        let tab = studio.tabs.active();
        match ui::status_bar::show_status_bar(
            ctx,
            &tab.scene,
            &tab.history,
            &tab.camera_3d,
            &tab.camera_2d,
            studio.interaction.free_view,
            studio.interaction.pan_view,
            studio.interaction.pan_axis_lock,
            studio.interaction.walk_view,
            tab.is_dirty(),
            flags.is_studio_workspace,
        ) {
            ui::status_bar::StatusBarAction::None => {}
            ui::status_bar::StatusBarAction::NewTessel => out.top_actions.new_project = true,
            ui::status_bar::StatusBarAction::NewTesselStudio => {
                out.top_actions.new_studio_project = true;
            }
        }
    }
    bar.request_poly_entry
}

fn show_workspace_panels_and_viewport(
    ctx: &egui::Context,
    studio: &mut StudioState,
    viewport_texture_id: egui::TextureId,
    window_focused: bool,
    modal_blocking_shortcuts: bool,
    out: &mut FrameUiOutputs,
) {
    {
        let tab = studio.tabs.active_mut();
        if studio.settings.ui_visibility.animation_timeline {
            let live_cam = if tab.render_preview {
                &tab.showcase_camera
            } else {
                &tab.camera_3d
            };
            ui::timeline::show_timeline_with_camera(
                ctx,
                &mut tab.scene,
                &mut tab.history,
                Some(live_cam),
            );
        }
        if studio.settings.ui_visibility.left_toolbar {
            let prev_compact = studio.settings.ui_visibility.left_toolbar_compact;
            if tab.is_studio_workspace() {
                let studio_tb = ui::studio_panel::show_studio_left_toolbar(
                    ctx,
                    &mut tab.scene,
                    &mut tab.history,
                    &mut studio.interaction.interaction_tool,
                    &mut studio.interaction.show_transform_gizmo,
                    &mut studio.interaction.gizmo_mode,
                    &mut studio.interaction.free_view,
                    &mut studio.settings.ui_visibility.left_toolbar_compact,
                );
                out.top_actions.import_studio_tessel_folder |= studio_tb.import_tessel_folder;
                out.top_actions.import_studio_mesh_module |= studio_tb.import_mesh_module;
                out.top_actions.toggle_view_renderer |= studio_tb.toggle_view_renderer;
            } else {
                out.rig_io.merge(ui::toolbar::show_toolbar(
                    ctx,
                    &mut tab.scene,
                    &mut tab.history,
                    &mut studio.interaction.interaction_tool,
                    &mut studio.interaction.free_view,
                    &mut studio.settings.ui_visibility.left_toolbar_compact,
                ));
            }
            if studio.settings.ui_visibility.left_toolbar_compact != prev_compact {
                if let Err(err) = studio.settings.save(&studio.paths) {
                    tracing::warn!(error = %err, "Failed to save studio settings");
                    studio.dialogs.last_error = Some(err.to_string());
                }
            }
        }
    }

    let prev_uid_before_inspector = studio.tabs.active().scene.scene_uid();
    if studio.settings.ui_visibility.right_sidebar {
        let mut ui_vis = studio.settings.ui_visibility;
        let prev_tab = ui_vis.active_inspector_tab;
        let active_tab_id = studio.tabs.active_id();
        let ref_plane_root = active_reference_plane_root(
            studio.tabs.active(),
            &studio.settings.workspaces,
            &studio.dialogs.export_dialog.output_dir,
        );
        ui::inspector::set_active_reference_plane_root(ctx, ref_plane_root.as_deref());
        let tab = studio.tabs.active_mut();
        out.rig_io.merge(ui::inspector::show_inspector(
            ctx,
            active_tab_id,
            &mut tab.scene,
            &mut tab.history,
            &mut studio.dialogs.ai_state,
            &studio.dialogs.export_dialog.output_dir,
            &studio.settings,
            ui::inspector::InspectorCameraRefs {
                camera_3d: &mut tab.camera_3d,
                camera_3d_target: &mut tab.camera_3d_target,
                showcase_camera: &mut tab.showcase_camera,
                showcase_camera_target: &mut tab.showcase_camera_target,
            },
            &mut studio.interaction.show_transform_gizmo,
            &mut studio.interaction.gizmo_mode,
            &mut studio.interaction.free_view,
            &mut tab.render_preview,
            &mut studio.interaction.interaction_tool,
            &mut studio.interaction.outliner_rename,
            &mut ui_vis,
        ));
        studio.settings.ui_visibility = ui_vis;
        if ui_vis.active_inspector_tab != prev_tab {
            if let Err(err) = studio.settings.save(&studio.paths) {
                tracing::warn!(error = %err, "Failed to save studio settings");
                studio.dialogs.last_error = Some(err.to_string());
            }
        }
    }
    if studio.tabs.active().scene.scene_uid() != prev_uid_before_inspector {
        studio.sync_after_external_scene_replace();
    }
    if let Some(nid) = ui::take_open_virtual_studio_request(ctx) {
        out.open_vs_node = Some(nid);
    }
    if let Some(saved_path) = studio.dialogs.ai_state.last_saved_path.take() {
        let tab = studio.tabs.active_mut();
        let rev = tab.scene.revision;
        tab.finish_save(saved_path, rev);
        studio.dialogs.new_project_kind = studio.tabs.active().inferred_project_kind();
    }
    if let Some(opened_path) = studio.dialogs.ai_state.last_opened_path.take() {
        let tab = studio.tabs.active_mut();
        let rev = tab.scene.revision;
        tab.finish_open(opened_path, rev);
        studio.dialogs.new_project_kind = studio.tabs.active().inferred_project_kind();
    }
    ui::set_converter_dialog_open(ctx, studio.dialogs.converter_dialog.open);

    let pointer_lock_active = {
        let vr = studio.tabs.active().scene.view_renderer;
        should_engage_first_person_pointer_lock(
            vr.active,
            vr.active_helper,
            studio.walkthrough.camera_view,
            studio.walkthrough.pointer_lock,
            window_focused,
            modal_blocking_shortcuts,
        )
    };
    let vp_out = {
        let tab = studio.tabs.active_mut();
        let vp = ui::viewport::show_viewport(
            ctx,
            viewport_texture_id,
            &mut tab.scene,
            &mut tab.history,
            &mut tab.camera_3d,
            &mut tab.camera_3d_target,
            &mut tab.showcase_camera,
            &mut tab.showcase_camera_target,
            (tab.display_light_azimuth, tab.display_light_elevation),
            &mut tab.camera_2d,
            &mut studio.interaction.pixel_drag_start,
            &mut studio.interaction.gizmo_drag,
            &mut studio.interaction.gizmo_mode,
            &mut studio.interaction.rotate_axis_mode,
            &mut studio.interaction.show_transform_gizmo,
            &mut studio.interaction.scene_gadget_drag,
            &mut studio.interaction.selected_showcase_camera,
            &mut studio.interaction.light_gizmo_selection,
            &mut studio.interaction.gadget_visibility,
            &mut studio.interaction.interaction_tool,
            &mut studio.interaction.free_view,
            &mut studio.interaction.pan_view,
            &mut studio.interaction.pan_axis_lock,
            &mut studio.interaction.walk_view,
            &mut tab.render_preview,
            &studio.settings.ui_visibility,
            pointer_lock_active,
        );
        if tab.scene.view_renderer.active
            && tab.scene.view_renderer.active_helper == ViewRendererHelper::SpawnCharacterHelper
            && studio.walkthrough.camera_view
                == ui::view_renderer_bar::WalkthroughCameraView::FirstPersonEye
        {
            if let Some(ch) = studio.walkthrough.character.as_ref() {
                ui::view_renderer_bar::apply_walkthrough_camera_pose(
                    &mut tab.camera_3d,
                    ch,
                    studio.walkthrough.camera_view,
                );
            }
        }
        vp
    };
    out.desired_viewport = vp_out.desired_size;
    out.hover_voxel = vp_out.hover_voxel;
    out.active_gizmo_axis = vp_out.active_gizmo_axis;
    out.placement_ghost = vp_out.placement_ghost;
    out.poly_face_handle = vp_out.poly_face_handle;
    out.character_overlay = vp_out.character_overlay;
}

fn show_dialogs_and_palette(
    ctx: &egui::Context,
    studio: &mut StudioState,
    is_studio_workspace: bool,
    viewport_logical_size: [f32; 2],
    other_modals_blocking_shortcuts_toggle: bool,
    requested_mode: &mut Option<tessel_core::AppMode>,
    out: &mut FrameUiOutputs,
) {
    out.export_action = ui::export_dialog::show_export_dialog(
        ctx,
        &studio.tabs.active().scene,
        &studio.tabs.active().camera_3d,
        &mut studio.dialogs.export_dialog,
    );
    out.converter_action =
        ui::converter_dialog::show_converter_dialog(ctx, &mut studio.dialogs.converter_dialog);
    {
        let tab = studio.tabs.active_mut();
        ui::show_ux4_dialogs(ctx, &mut tab.scene, &mut tab.history);
    }
    ui::show_ui_warning_toast(ctx);
    if handle_dropped_files(ctx, studio) {
        out.dropped_dirty = true;
    }
    out.removed_workspace_id = ui::settings_dialog::show_settings_dialog(
        ctx,
        ui::settings_dialog::SettingsDialogContext {
            state: &mut studio.dialogs.settings_dialog,
            settings: &mut studio.settings,
            paths: &studio.paths,
            ai_config: &mut studio.dialogs.ai_state.config,
            export_dir: &mut studio.dialogs.export_dialog.output_dir,
            live_mcp: studio.mcp.server.as_ref(),
            mcp_dialog_open: &mut studio.dialogs.mcp_dialog.open,
        },
    );
    let mcp_action = ui::mcp_dialog::show_mcp_dialog(
        ctx,
        &mut studio.dialogs.mcp_dialog,
        studio.mcp.server.as_ref(),
        &studio.mcp.token,
        &studio.dialogs.export_dialog.output_dir,
    );
    out.toggle_mcp_server |= mcp_action.toggle_server;
    out.rotate_mcp |= mcp_action.rotate_token;
    if studio
        .mcp
        .debouncer
        .set_enabled(studio.dialogs.mcp_dialog.debounce_redraw)
    {
        ctx.request_repaint();
    }
    out.quick_action = ui::quick_start::show_quick_start(
        ctx,
        &mut studio.dialogs.quick_start,
        &studio.settings.recent_projects,
    );
    if out.top_actions.open_shortcuts && !other_modals_blocking_shortcuts_toggle {
        studio.dialogs.shortcuts_open = true;
    }
    if studio.dialogs.shortcuts_open && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        studio.dialogs.shortcuts_open = false;
    } else {
        ui::shortcuts_dialog::show_shortcuts_dialog(ctx, &mut studio.dialogs.shortcuts_open);
    }
    ui::quick_start::show_about_dialog(ctx, &mut studio.dialogs.about_open);
    ui::pixel_preview::show_pixel_preview(
        ctx,
        &studio.tabs.active().scene,
        is_studio_workspace,
        &mut studio.dialogs.pixel_preview,
    );
    let tab = studio.tabs.active_mut();
    ui::command_palette::show_command_palette(
        ctx,
        ui::command_palette::CommandPaletteContext {
            state: &mut studio.dialogs.command_palette,
            scene: &mut tab.scene,
            history: &mut tab.history,
            camera_3d: &mut tab.camera_3d,
            camera_3d_target: &mut tab.camera_3d_target,
            camera_2d: &mut tab.camera_2d,
            viewport_logical_size,
            export_open: &mut studio.dialogs.export_dialog.open,
            import_mesh: &mut out.top_actions.import_mesh,
            new_project: &mut out.top_actions.new_project,
            requested_mode,
            free_view: &mut studio.interaction.free_view,
            pan_view: &mut studio.interaction.pan_view,
            walk_view: &mut studio.interaction.walk_view,
            toggle_view_renderer: &mut out.top_actions.toggle_view_renderer,
            open_virtual_studio: &mut out.palette_open_vs,
            open_converter: &mut out.top_actions.open_converter,
        },
    );
}

fn handle_mode_and_confirmation_modals(
    ctx: &egui::Context,
    studio: &mut StudioState,
    requested_poly_entry: Option<tessel_core::GroupTypeFile>,
    mut requested_mode: Option<tessel_core::AppMode>,
    out: &mut FrameUiOutputs,
) {
    if is_canvas_mode(studio.tabs.active().scene.active_mode) {
        let inferred = crate::tabs::infer_canvas_origin(&studio.tabs.active().scene);
        studio.tabs.active_mut().character_origin = inferred;
    }
    if let Some(target_tier) = requested_poly_entry {
        let target_kind = NewProjectKind::from_poly_entry_tier(target_tier);
        let tab = studio.tabs.active();
        let returning_from_character = !tab.is_studio_workspace()
            && tab.scene.active_mode == tessel_core::AppMode::Character
            && tab.character_origin.matches_poly_entry_tier(target_tier);
        let already_active = !tab.is_studio_workspace()
            && tab.scene.active_mode == tessel_core::AppMode::Poly
            && tab.scene.single_asset_type_file() == target_tier;
        if returning_from_character {
            requested_mode = Some(tessel_core::AppMode::Poly);
        } else if !already_active {
            let has_unsaved = tab.is_dirty();
            let has_saved_file = tab.project_files.current_path.is_some();
            if should_confirm_discard(&tab.scene, has_unsaved, has_saved_file) {
                studio.dialogs.pending_mode_switch = Some(PendingModeSwitch { target_kind });
            } else {
                studio.dialogs.pending_mode_switch = None;
                studio.dialogs.new_project_kind = target_kind;
                studio.dialogs.pending_new_project = Some(target_kind);
            }
        }
    }
    if out.top_actions.new_studio_project {
        out.top_actions.new_studio_project = false;
        let tab = studio.tabs.active();
        let has_unsaved = tab.is_dirty();
        let has_saved_file = tab.project_files.current_path.is_some();
        if should_confirm_discard(&tab.scene, has_unsaved, has_saved_file) {
            studio.dialogs.pending_mode_switch = Some(PendingModeSwitch {
                target_kind: NewProjectKind::TesselStudio,
            });
        } else {
            studio.dialogs.pending_mode_switch = None;
            studio.dialogs.new_project_kind = NewProjectKind::TesselStudio;
            studio.dialogs.pending_new_project = Some(NewProjectKind::TesselStudio);
        }
    }
    if let Some(target_mode) = requested_mode {
        let tab = studio.tabs.active_mut();
        let has_unsaved = tab.is_dirty();
        let has_saved_file = tab.project_files.current_path.is_some();
        if let Err(err) = request_mode_switch(
            ModeSwitchContext {
                scene: &mut tab.scene,
                history: &mut tab.history,
                character_origin: &mut tab.character_origin,
                pending: &mut studio.dialogs.pending_mode_switch,
                pending_new_project: &mut studio.dialogs.pending_new_project,
                has_unsaved_changes: has_unsaved,
                has_saved_file,
            },
            target_mode,
        ) {
            tracing::error!("{err}");
            studio.dialogs.last_error = Some(err);
        }
    }

    show_pending_mode_switch_modal(ctx, studio);
    if let Some(ui_err) = ui::take_ui_error(ctx) {
        studio.dialogs.last_error = Some(ui_err);
    }
    if out.top_actions.new_project {
        studio.dialogs.confirm_new_project = true;
        out.top_actions.new_project = false;
    }
    show_new_project_modal(ctx, studio);
    show_close_tab_modal(ctx, studio);
    show_exit_confirm_modal(ctx, studio, &mut out.save_and_quit);
    show_quick_start_confirm_modal(ctx, studio, out);
    show_error_modal(ctx, studio);
}

fn show_pending_mode_switch_modal(ctx: &egui::Context, studio: &mut StudioState) {
    let Some(pending) = studio.dialogs.pending_mode_switch.take() else {
        return;
    };
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        return;
    }
    let mut open = true;
    let mut keep_open = true;
    let target_kind = pending.target_kind;
    let mode_label = target_kind.label();
    let has_unsaved = studio.tabs.active().is_dirty();
    egui::Window::new(format!("Switch to {mode_label} (New Project)"))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .fixed_size(egui::vec2(420.0, 165.0))
        .show(ctx, |ui| {
            ui.label(
                egui::RichText::new(format!(
                    "Switching to {mode_label} starts a new empty project and discards the current scene. To bring existing objects into another mode, use the Convert tool instead."
                ))
                .size(12.0)
                .color(ui::theme::tokens::ON_SURFACE),
            );
            if has_unsaved {
                ui.add_space(8.0);
                ui.label(
                    egui::RichText::new("Unsaved changes in the current scene will be lost.")
                        .size(11.5)
                        .color(ui::theme::tokens::ERROR),
                );
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                let create_btn = egui::Button::new(
                    egui::RichText::new(format!("New {mode_label} Project"))
                        .strong()
                        .color(ui::theme::tokens::ON_PRIMARY),
                )
                .fill(ui::theme::tokens::PRIMARY_CONTAINER)
                .corner_radius(egui::CornerRadius::same(4));
                if ui.add(create_btn).clicked() {
                    studio.dialogs.new_project_kind = target_kind;
                    studio.dialogs.pending_new_project = Some(target_kind);
                    keep_open = false;
                }
                if ui.button("Cancel").clicked() {
                    keep_open = false;
                }
            });
        });
    if open && keep_open {
        studio.dialogs.pending_mode_switch = Some(pending);
    }
}

fn show_new_project_modal(ctx: &egui::Context, studio: &mut StudioState) {
    if !studio.dialogs.confirm_new_project {
        return;
    }
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        studio.dialogs.confirm_new_project = false;
        return;
    }
    let mut open = studio.dialogs.confirm_new_project;
    let has_unsaved = studio.tabs.active().is_dirty();
    egui::Window::new("New Project")
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .fixed_size(egui::vec2(420.0, 210.0))
        .show(ctx, |ui| {
            ui.label(
                egui::RichText::new("Select workspace:")
                    .strong()
                    .size(12.0)
                    .color(ui::theme::tokens::ON_SURFACE),
            );
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                let is_tessel = !studio.dialogs.new_project_kind.is_studio();
                if ui
                    .selectable_label(is_tessel, "Tessel (.tessel Asset)")
                    .clicked()
                    && !is_tessel
                {
                    studio.dialogs.new_project_kind = NewProjectKind::Voxel;
                }
                if ui
                    .selectable_label(!is_tessel, "Tessel Studio (.tesselstudio)")
                    .clicked()
                {
                    studio.dialogs.new_project_kind = NewProjectKind::TesselStudio;
                }
            });
            ui.add_space(8.0);
            if studio.dialogs.new_project_kind.is_studio() {
                ui.label(
                    egui::RichText::new(
                        "Modular multi-group assembly workspace: all mediums render together with Structural Clay Pass & View Renderer walkthrough.",
                    )
                    .size(11.0)
                    .color(ui::theme::tokens::ON_SURFACE_VARIANT),
                );
            } else {
                ui.label(
                    egui::RichText::new("Asset medium / poly entry tier:")
                        .size(11.0)
                        .color(ui::theme::tokens::ON_SURFACE_VARIANT),
                );
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    for kind in NewProjectKind::TESSEL_ASSET_KINDS {
                        let selected = studio.dialogs.new_project_kind == kind;
                        if ui.selectable_label(selected, kind.label()).clicked() {
                            studio.dialogs.new_project_kind = kind;
                        }
                    }
                });
            }
            if has_unsaved {
                ui.add_space(8.0);
                ui.label(
                    egui::RichText::new("Unsaved changes in the current scene will be lost.")
                        .size(11.5)
                        .color(ui::theme::tokens::ERROR),
                );
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                let confirm_btn = egui::Button::new(
                    egui::RichText::new("Create New Project")
                        .strong()
                        .color(ui::theme::tokens::ON_PRIMARY),
                )
                .fill(ui::theme::tokens::PRIMARY_CONTAINER)
                .corner_radius(egui::CornerRadius::same(4));
                if ui.add(confirm_btn).clicked() {
                    studio.dialogs.pending_new_project = Some(studio.dialogs.new_project_kind);
                    studio.dialogs.confirm_new_project = false;
                }
                if ui.button("Cancel").clicked() {
                    studio.dialogs.confirm_new_project = false;
                }
            });
        });
    studio.dialogs.confirm_new_project = open && studio.dialogs.confirm_new_project;
}

fn show_close_tab_modal(ctx: &egui::Context, studio: &mut StudioState) {
    let Some(close_id) = studio.dialogs.pending_close_tab.take() else {
        return;
    };
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        return;
    }
    let mut open = true;
    let mut keep_open = true;
    let tab_title = studio
        .tabs
        .by_id(close_id)
        .map(TabSession::title)
        .unwrap_or_else(|| "Untitled".into());
    egui::Window::new("Close Unsaved Tab?")
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .fixed_size(egui::vec2(380.0, 130.0))
        .show(ctx, |ui| {
            ui.label(
                egui::RichText::new(format!(
                    "Tab '{tab_title}' has unsaved changes. Discard changes and close this tab?"
                ))
                .size(12.0)
                .color(ui::theme::tokens::ON_SURFACE),
            );
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                let discard_btn = egui::Button::new(
                    egui::RichText::new("Discard & Close")
                        .strong()
                        .color(ui::theme::tokens::ON_PRIMARY),
                )
                .fill(ui::theme::tokens::ERROR)
                .corner_radius(egui::CornerRadius::same(4));
                if ui.add(discard_btn).clicked() {
                    studio.close_tab_cleanly(close_id, Some(ctx));
                    keep_open = false;
                }
                if ui.button("Cancel").clicked() {
                    keep_open = false;
                }
            });
        });
    if open && keep_open {
        studio.dialogs.pending_close_tab = Some(close_id);
    }
}

fn show_exit_confirm_modal(
    ctx: &egui::Context,
    studio: &mut StudioState,
    save_and_quit: &mut bool,
) {
    if !studio.dialogs.confirm_exit {
        return;
    }
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        studio.dialogs.confirm_exit = false;
        return;
    }
    let mut open = studio.dialogs.confirm_exit;
    let dirty_titles = studio.tabs.dirty_titles();
    let exit_msg = if dirty_titles.len() <= 1 {
        "You have unsaved changes in this project. Would you like to save before closing Tessel?"
            .to_string()
    } else {
        format!(
            "You have unsaved changes in {} open tabs ({}). Save each dirty tab before closing Tessel?",
            dirty_titles.len(),
            dirty_titles.join(", ")
        )
    };
    egui::Window::new("Unsaved Changes")
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .fixed_size(egui::vec2(400.0, 145.0))
        .show(ctx, |ui| {
            ui.label(
                egui::RichText::new(exit_msg)
                    .size(12.0)
                    .color(ui::theme::tokens::ON_SURFACE),
            );
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                let save_btn = egui::Button::new(
                    egui::RichText::new("Save & Quit")
                        .strong()
                        .color(ui::theme::tokens::ON_PRIMARY),
                )
                .fill(ui::theme::tokens::PRIMARY_CONTAINER)
                .corner_radius(egui::CornerRadius::same(4));
                if ui.add(save_btn).clicked() {
                    if let Some(dirty_id) = studio.tabs.first_dirty_id() {
                        studio.switch_to_tab(dirty_id, Some(ctx));
                        *save_and_quit = true;
                    } else {
                        studio.dialogs.quit_confirmed = true;
                    }
                    studio.dialogs.confirm_exit = false;
                }
                let discard_btn = egui::Button::new(
                    egui::RichText::new("Discard & Quit")
                        .strong()
                        .color(ui::theme::tokens::ON_PRIMARY),
                )
                .fill(ui::theme::tokens::ERROR)
                .corner_radius(egui::CornerRadius::same(4));
                if ui.add(discard_btn).clicked() {
                    studio.dialogs.quit_confirmed = true;
                    studio.dialogs.confirm_exit = false;
                }
                if ui.button("Cancel").clicked() {
                    studio.dialogs.confirm_exit = false;
                }
            });
        });
    studio.dialogs.confirm_exit = open && studio.dialogs.confirm_exit;
}

fn show_quick_start_confirm_modal(
    ctx: &egui::Context,
    studio: &mut StudioState,
    out: &mut FrameUiOutputs,
) {
    let Some(pending_qs) = studio.dialogs.pending_quick_start_confirm.take() else {
        return;
    };
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        return;
    }
    let mut open = true;
    let mut keep_open = true;
    egui::Window::new("Discard Unsaved Changes?")
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .fixed_size(egui::vec2(400.0, 145.0))
        .show(ctx, |ui| {
            ui.label(
                egui::RichText::new(
                    "Opening this project will discard unsaved changes in your current scene.",
                )
                .size(12.0)
                .color(ui::theme::tokens::ON_SURFACE),
            );
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                let continue_btn = egui::Button::new(
                    egui::RichText::new("Discard & Open")
                        .strong()
                        .color(ui::theme::tokens::ON_PRIMARY),
                )
                .fill(ui::theme::tokens::PRIMARY_CONTAINER)
                .corner_radius(egui::CornerRadius::same(4));
                if ui.add(continue_btn).clicked() {
                    out.quick_action = pending_qs.clone();
                    out.quick_action_confirmed = true;
                    keep_open = false;
                }
                if ui.button("Cancel").clicked() {
                    keep_open = false;
                }
            });
        });
    if open && keep_open {
        studio.dialogs.pending_quick_start_confirm = Some(pending_qs);
    }
}

fn show_error_modal(ctx: &egui::Context, studio: &mut StudioState) {
    let Some(err_msg) = studio.dialogs.last_error.clone() else {
        return;
    };
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        studio.dialogs.last_error = None;
        return;
    }
    let mut open = true;
    egui::Window::new("Operation Failed")
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .fixed_size(egui::vec2(400.0, 120.0))
        .show(ctx, |ui| {
            ui.label(
                egui::RichText::new(&err_msg)
                    .size(12.0)
                    .color(ui::theme::tokens::ERROR),
            );
            ui.add_space(12.0);
            if ui.button("Dismiss").clicked() {
                studio.dialogs.last_error = None;
            }
        });
    if !open {
        studio.dialogs.last_error = None;
    }
}
