use egui::{Color32, CornerRadius, Frame, Margin, RichText, Stroke};
use glam::{EulerRot, Quat, Vec3};
use tessel_core::{
    AnimationEventKey, AppMode, BoneId, CharacterRig, ClipGroundingRequest, ClipLayer,
    ClipLayerBlendMode, Command, FrameIndex, GroundingOptions, HistoryStack, Keyframe, NodeId,
    NodeKind, ParentSwitchKey, SceneState, SkinnedBoundsCache, SurfaceTarget,
};

use super::icons::{self, ToolIcon};
use super::inspector_rig::InterpChoice;
use super::theme::tokens;
use super::timeline_curve::{
    copy_animation_clip_keys, delete_animation_clip_keys, paste_animation_clip_keys,
    retime_animation_clip_keys, retime_scene_clip_keys, show_mini_bezier_curve_editor,
    DopeClipboard, DopeKeyRef,
};

#[derive(Debug, Clone, Copy)]
struct TimelineViewPrefs {
    timescale: f32,
    fps: u32,
}

impl Default for TimelineViewPrefs {
    fn default() -> Self {
        Self {
            timescale: 1.0,
            fps: 24,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TimelineDrawerTab {
    Layers,
    FloorClamp,
    ParentSwitch,
    Visibility,
    Events,
    NodeTransform,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum TimelineSourceTab {
    #[default]
    CharacterRig,
    SceneClips,
}

#[derive(Clone)]
struct TimelineS5State {
    source_tab: TimelineSourceTab,
    open_tab: Option<TimelineDrawerTab>,
    selected_keys: Vec<DopeKeyRef>,
    drag_key_anchor_time: Option<f32>,
    drag_key_delta_secs: f32,
    drag_layer_idx: Option<usize>,
    drag_layer_orig_offset: f32,
    drag_layer_start_time: f32,
    drag_trim_active: bool,
    clipboard: DopeClipboard,
    scene_ev_name: String,
    scene_ev_payload: String,
    scene_cam_target: [f32; 3],
    scene_cam_yaw_deg: f32,
    scene_cam_pitch_deg: f32,
    scene_cam_distance: f32,
    // Row 1 bone keyframe interpolation & inline clip rename
    bone_interp: InterpChoice,
    bone_bezier: [f32; 4],
    rename_clip_synced: Option<(usize, String)>,
    rename_clip_draft: String,
    // Clip Layers
    layer_clip_idx: usize,
    layer_prefix: String,
    layer_blend: ClipLayerBlendMode,
    layer_weight: f32,
    layer_offset: f32,
    bake_layers_name: String,
    bake_layers_fps: f32,
    bake_layers_use_dur: bool,
    bake_layers_dur: f32,
    bake_layers_use_floor: bool,
    bake_layers_floor_y: f32,
    bake_layers_activate: bool,
    bake_layers_clear: bool,
    // Clamp Clip to Floor
    floor_prefix: String,
    floor_y: f32,
    floor_fps: f32,
    floor_surface_node: Option<NodeId>,
    floor_extra_surfaces: Vec<NodeId>,
    floor_contact_chains: Vec<tessel_core::ContactChain>,
    floor_new_chain: [Option<BoneId>; 3],
    floor_foot_ik: bool,
    floor_align_normal: bool,
    floor_pelvis_tilt: bool,
    floor_clearance: f32,
    floor_footprint: f32,
    // Parent-Switch Keyframe
    ps_node: Option<NodeId>,
    ps_bone: Option<BoneId>,
    ps_pos: [f32; 3],
    ps_rot_deg: [f32; 3],
    // Visibility Keyframe
    vis_node: Option<NodeId>,
    vis_visible: bool,
    // Animation Events
    ev_name: String,
    ev_payload: String,
    // Node Transform Keyframe (non-rig)
    nt_node: Option<NodeId>,
    nt_pos: [f32; 3],
    nt_rot_deg: [f32; 3],
    nt_scale: [f32; 3],
    nt_interp: InterpChoice,
    nt_bezier: [f32; 4],
}

impl Default for TimelineS5State {
    fn default() -> Self {
        Self {
            source_tab: TimelineSourceTab::CharacterRig,
            open_tab: None,
            selected_keys: Vec::new(),
            drag_key_anchor_time: None,
            drag_key_delta_secs: 0.0,
            drag_layer_idx: None,
            drag_layer_orig_offset: 0.0,
            drag_layer_start_time: 0.0,
            drag_trim_active: false,
            clipboard: DopeClipboard::default(),
            scene_ev_name: "Cue".into(),
            scene_ev_payload: String::new(),
            scene_cam_target: [0.0, 0.5, 0.0],
            scene_cam_yaw_deg: 25.0,
            scene_cam_pitch_deg: 18.0,
            scene_cam_distance: 4.5,
            bone_interp: InterpChoice::Linear,
            bone_bezier: [0.25, 0.1, 0.25, 1.0],
            rename_clip_synced: None,
            rename_clip_draft: String::new(),
            layer_clip_idx: 0,
            layer_prefix: String::new(),
            layer_blend: ClipLayerBlendMode::Additive,
            layer_weight: 1.0,
            layer_offset: 0.0,
            bake_layers_name: "BakedLayers".into(),
            bake_layers_fps: 24.0,
            bake_layers_use_dur: false,
            bake_layers_dur: 2.0,
            bake_layers_use_floor: false,
            bake_layers_floor_y: 0.0,
            bake_layers_activate: true,
            bake_layers_clear: false,
            floor_prefix: String::new(),
            floor_y: 0.0,
            floor_fps: 24.0,
            floor_surface_node: None,
            floor_extra_surfaces: Vec::new(),
            floor_contact_chains: Vec::new(),
            floor_new_chain: [None, None, None],
            floor_foot_ik: false,
            floor_align_normal: false,
            floor_pelvis_tilt: false,
            floor_clearance: 1.0,
            floor_footprint: 0.08,
            ps_node: None,
            ps_bone: None,
            ps_pos: [0.0, 0.0, 0.0],
            ps_rot_deg: [0.0, 0.0, 0.0],
            vis_node: None,
            vis_visible: true,
            ev_name: "Footstep".into(),
            ev_payload: String::new(),
            nt_node: None,
            nt_pos: [0.0, 0.0, 0.0],
            nt_rot_deg: [0.0, 0.0, 0.0],
            nt_scale: [1.0, 1.0, 1.0],
            nt_interp: InterpChoice::Linear,
            nt_bezier: [0.25, 0.1, 0.25, 1.0],
        }
    }
}

const TIMESCALE_PRESETS: [f32; 4] = [0.25, 0.5, 1.0, 2.0];
const FPS_PRESETS: [u32; 3] = [12, 24, 30];

fn safe_f32(v: f32, fallback: f32) -> f32 {
    if v.is_finite() {
        v
    } else {
        fallback
    }
}

fn safe_vec3(v: [f32; 3], fallback: Vec3) -> Vec3 {
    if v.iter().all(|x| x.is_finite()) {
        Vec3::from_array(v)
    } else {
        fallback
    }
}

fn next_clip_name(rig: &CharacterRig, base: &str) -> String {
    let mut idx = rig.animations.len().saturating_add(1);
    loop {
        let candidate = format!("{base} {idx}");
        if !rig.animations.iter().any(|c| c.name == candidate) {
            return candidate;
        }
        idx = idx.saturating_add(1);
    }
}

pub fn time_to_frame(time_secs: f32, fps: u32) -> u32 {
    (time_secs.max(0.0) * fps.max(1) as f32).round() as u32
}

pub fn nice_tick_step(duration_secs: f32) -> f32 {
    let d = duration_secs.max(0.1);
    for step in [0.1, 0.25, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0, 60.0, 120.0] {
        if d / step <= 10.0 {
            return step;
        }
    }
    120.0
}

pub fn scrub_x_to_time(x: f32, rect_left: f32, rect_width: f32, duration_secs: f32) -> f32 {
    if rect_width <= 1e-4 {
        return 0.0;
    }
    let frac = ((x - rect_left) / rect_width).clamp(0.0, 1.0);
    frac * duration_secs.max(0.01)
}

pub fn show_timeline_with_camera(
    ctx: &egui::Context,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    live_camera: Option<&tessel_render::OrbitCamera>,
) {
    // View Renderer enforces a strict 100% read-only lock: hide editing timeline & freeze playback mutations.
    if scene.is_view_renderer_locked() {
        return;
    }
    // Advance live character/rig animation in every 3D mode (not only Character mode)
    // so playback started via MCP or timeline stays animated in Low-Poly / Voxel views.
    if scene.active_mode != AppMode::Pixel {
        let prefs_id = egui::Id::new("tessel_timeline_prefs");
        let timescale = ctx
            .data(|d| d.get_temp::<TimelineViewPrefs>(prefs_id))
            .unwrap_or_default()
            .timescale;
        let dt = ctx.input(|i| i.stable_dt).min(0.05) * timescale;
        if scene.advance_animation_playback(dt) {
            ctx.request_repaint();
        }
    }

    match scene.active_mode {
        AppMode::Pixel => show_pixel_timeline(ctx, scene, history),
        AppMode::Character => show_character_timeline(ctx, scene, history, live_camera),
        AppMode::Voxel => {
            if scene.scene_animation.has_clips()
                || !scene.scoped_rigs.is_empty()
                || !scene.master_sequencer.tracks.is_empty()
            {
                show_character_timeline(ctx, scene, history, live_camera);
            }
        }
        AppMode::Poly => {
            if scene.scene_animation.has_clips()
                || !scene.scoped_rigs.is_empty()
                || !scene.master_sequencer.tracks.is_empty()
                || scene
                    .character_rig
                    .as_ref()
                    .is_some_and(|r| r.bones.is_empty() && !r.animations.is_empty())
            {
                show_character_timeline(ctx, scene, history, live_camera);
            }
        }
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct PixelTimelinePlayback {
    playing: bool,
    last_step_time: Option<f64>,
}

fn show_pixel_timeline(ctx: &egui::Context, scene: &mut SceneState, history: &mut HistoryStack) {
    let Some(node_id) = scene.active_pixel_node() else {
        return;
    };

    let (frame_count, mut active_frame, onion_skin, pixel_fps) =
        match scene.pixel_canvases.get(&node_id) {
            Some(c) => (c.frames.len(), c.active_frame, c.onion_skin, c.fps),
            None => return,
        };

    let play_state_id = egui::Id::new(("pixel_timeline_playback", scene.scene_uid(), node_id));
    let mut playback = ctx
        .data(|d| d.get_temp::<PixelTimelinePlayback>(play_state_id))
        .unwrap_or_default();

    if frame_count <= 1 {
        playback.playing = false;
        playback.last_step_time = None;
    } else if playback.playing {
        let now = ctx.input(|i| i.time);
        let frame_dt = 1.0 / f64::from(pixel_fps.max(1));
        match playback.last_step_time {
            None => {
                playback.last_step_time = Some(now);
            }
            Some(prev) => {
                let elapsed = (now - prev).max(0.0);
                if elapsed >= frame_dt {
                    let steps = (elapsed / frame_dt).floor() as usize;
                    let next_frame = (active_frame + steps.max(1)) % frame_count;
                    if scene.set_pixel_playback_frame(node_id, next_frame) {
                        active_frame = next_frame;
                    }
                    playback.last_step_time = Some(now);
                }
            }
        }
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(frame_dt));
    }

    let frame = Frame::NONE
        .fill(tokens::SURFACE_CONTAINER)
        .inner_margin(Margin::symmetric(12, 6))
        .stroke(Stroke::new(1.0_f32, tokens::OUTLINE_VARIANT));

    egui::TopBottomPanel::bottom("tessel_timeline")
        .exact_height(38.0)
        .frame(frame)
        .show(ctx, |ui| {
            ui.horizontal_centered(|ui| {
                let (play_icon, play_tip) = if playback.playing {
                    (ToolIcon::Pause, "Pause pixel animation")
                } else {
                    (ToolIcon::Play, "Play pixel animation")
                };
                ui.add_enabled_ui(frame_count > 1, |ui| {
                    if icons::hud_icon_button(ui, play_icon, play_tip, playback.playing) {
                        playback.playing = !playback.playing;
                        playback.last_step_time = if playback.playing {
                            Some(ctx.input(|i| i.time))
                        } else {
                            None
                        };
                    }
                });

                ui.separator();

                ui.label(
                    RichText::new("Frames")
                        .strong()
                        .size(11.5)
                        .color(tokens::ON_SURFACE_VARIANT),
                );

                egui::ScrollArea::horizontal()
                    .id_salt(("pixel_timeline_frames_scroll", node_id))
                    .max_width(340.0)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            for idx in 0..frame_count {
                                ui.push_id(idx, |ui| {
                                    let selected = idx == active_frame;
                                    let fill = if selected {
                                        tokens::PRIMARY_CONTAINER
                                    } else {
                                        tokens::SURFACE_HIGH
                                    };
                                    let text_color = if selected {
                                        tokens::ON_PRIMARY
                                    } else {
                                        tokens::ON_SURFACE
                                    };
                                    let btn = egui::Button::new(
                                        RichText::new(format!("{}", idx + 1))
                                            .monospace()
                                            .size(11.0)
                                            .color(text_color),
                                    )
                                    .fill(fill)
                                    .corner_radius(CornerRadius::same(4));
                                    if ui.add(btn).clicked() && !selected {
                                        playback.playing = false;
                                        playback.last_step_time = None;
                                        super::exec_history(
                                            ctx,
                                            history,
                                            scene,
                                            Command::SetActivePixelFrame {
                                                node_id,
                                                frame: FrameIndex(idx),
                                            },
                                        );
                                    }
                                });
                            }
                        });
                    });

                if icons::hud_icon_button(ui, ToolIcon::Add, "+ Frame", false) {
                    playback.playing = false;
                    playback.last_step_time = None;
                    super::exec_history(ctx, history, scene, Command::AddPixelFrame { node_id });
                }

                ui.add_enabled_ui(frame_count < 128, |ui| {
                    if ui
                        .small_button("Dup")
                        .on_hover_text("Duplicate active frame (undoable)")
                        .clicked()
                    {
                        playback.playing = false;
                        playback.last_step_time = None;
                        super::exec_history(
                            ctx,
                            history,
                            scene,
                            Command::DuplicatePixelFrame {
                                node_id,
                                frame: FrameIndex(active_frame),
                            },
                        );
                    }
                });

                ui.add_enabled_ui(active_frame > 0, |ui| {
                    if ui
                        .small_button("<")
                        .on_hover_text("Move active frame left")
                        .clicked()
                    {
                        playback.playing = false;
                        playback.last_step_time = None;
                        super::exec_history(
                            ctx,
                            history,
                            scene,
                            Command::ReorderPixelFrame {
                                node_id,
                                from_index: active_frame,
                                to_index: active_frame - 1,
                            },
                        );
                    }
                });

                ui.add_enabled_ui(active_frame + 1 < frame_count, |ui| {
                    if ui
                        .small_button(">")
                        .on_hover_text("Move active frame right")
                        .clicked()
                    {
                        playback.playing = false;
                        playback.last_step_time = None;
                        super::exec_history(
                            ctx,
                            history,
                            scene,
                            Command::ReorderPixelFrame {
                                node_id,
                                from_index: active_frame,
                                to_index: active_frame + 1,
                            },
                        );
                    }
                });

                ui.add_enabled_ui(frame_count > 1, |ui| {
                    if ui
                        .small_button("- Frame")
                        .on_hover_text("Delete active frame (undoable)")
                        .clicked()
                    {
                        playback.playing = false;
                        playback.last_step_time = None;
                        super::exec_history(
                            ctx,
                            history,
                            scene,
                            Command::DeletePixelFrame {
                                node_id,
                                frame: FrameIndex(active_frame),
                            },
                        );
                    }
                });

                ui.separator();

                let mut onion = onion_skin;
                if ui.checkbox(&mut onion, "Onion Skin").changed() {
                    super::exec_history(
                        ctx,
                        history,
                        scene,
                        Command::SetPixelOnionSkin {
                            node_id,
                            enabled: onion,
                        },
                    );
                }

                ui.separator();

                let mut fps = pixel_fps.clamp(1, 60);
                let fps_resp = ui
                    .add(
                        egui::DragValue::new(&mut fps)
                            .range(1..=60)
                            .speed(0.2)
                            .suffix(" fps"),
                    )
                    .on_hover_text("Pixel animation playback FPS");
                if fps_resp.changed() || fps_resp.drag_stopped() {
                    super::commit_debounced_command(
                        ctx,
                        egui::Id::new(("pixel_fps_debounce", node_id)),
                        history,
                        scene,
                        fps_resp.changed(),
                        fps_resp.dragged(),
                        fps_resp.drag_stopped(),
                        |s| {
                            s.pixel_canvases
                                .get(&node_id)
                                .map(|c| Command::SetPixelFps {
                                    node_id,
                                    fps: c.fps,
                                })
                        },
                        Command::SetPixelFps { node_id, fps },
                    );
                }
            });
        });

    ctx.data_mut(|d| d.insert_temp(play_state_id, playback));
}

fn node_name_or(scene: &SceneState, id: Option<NodeId>, fallback: &str) -> String {
    id.and_then(|nid| scene.nodes.get(&nid).map(|n| n.name.clone()))
        .unwrap_or_else(|| fallback.to_string())
}

fn bone_name_or(rig: &CharacterRig, id: Option<BoneId>, fallback: &str) -> String {
    id.and_then(|bid| rig.bone(bid).map(|b| b.name.clone()))
        .unwrap_or_else(|| fallback.to_string())
}

#[derive(Default)]
struct TimelineFrameActions {
    pending_cmds: Vec<Command>,
    pending_dur_edit: Option<(usize, f32, bool, bool, bool)>,
    pending_layer_edit: Option<(usize, f32, f32, bool, bool, bool)>,
    pending_scrub: Option<(f32, bool, bool, bool)>,
    request_bake_layers: bool,
    request_clamp_clip: bool,
    jump_to_time: Option<f32>,
}

fn show_timeline_row1(
    ui: &mut egui::Ui,
    rig: &CharacterRig,
    selected_bone: Option<BoneId>,
    selected_node: Option<NodeId>,
    prefs: &mut TimelineViewPrefs,
    s5: &mut TimelineS5State,
    actions: &mut TimelineFrameActions,
) {
    let duration = rig
        .animations
        .get(rig.active_animation)
        .map(|c| c.duration_secs.max(0.05))
        .unwrap_or(1.0);
    let cur_time = rig.active_clip_time();
    let has_clips = !rig.animations.is_empty();

    ui.horizontal(|ui| {
        let (play_icon, play_tip) = if rig.playing {
            (ToolIcon::Pause, "Pause")
        } else {
            (ToolIcon::Play, "Play")
        };
        ui.add_enabled_ui(has_clips, |ui| {
            if icons::hud_icon_button(ui, play_icon, play_tip, rig.playing) {
                actions
                    .pending_cmds
                    .push(Command::SetAnimationPlaybackTime {
                        clip_index: None,
                        time_secs: rig.playback_time,
                        playing: Some(!rig.playing),
                    });
            }
        });
        if icons::hud_icon_button(ui, ToolIcon::Stop, "Stop & Rewind (0.00s)", false) {
            actions
                .pending_cmds
                .push(Command::SetAnimationPlaybackTime {
                    clip_index: None,
                    time_secs: 0.0,
                    playing: Some(false),
                });
        }
        ui.separator();

        // Bounded horizontal clip strip so many clips never push right-hand controls off-screen at 1280px.
        egui::ScrollArea::horizontal()
            .id_salt("s5_clip_tabs_scroll")
            .max_width(200.0)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    for (i, clip) in rig.animations.iter().enumerate() {
                        ui.push_id(i, |ui| {
                            if ui
                                .selectable_label(rig.active_animation == i, &clip.name)
                                .clicked()
                                && rig.active_animation != i
                            {
                                actions
                                    .pending_cmds
                                    .push(Command::SetActiveAnimationClip { clip_index: i });
                            }
                        });
                    }
                });
            });

        if icons::hud_icon_button(ui, ToolIcon::Add, "+ Clip", false) {
            actions.pending_cmds.push(Command::AddAnimationClip {
                name: next_clip_name(rig, "Clip"),
                duration_secs: 2.0,
            });
        }
        if has_clips
            && ui
                .small_button("- Clip")
                .on_hover_text("Remove the active animation clip (undoable)")
                .clicked()
        {
            actions.pending_cmds.push(Command::RemoveAnimationClip {
                clip_index: rig.active_animation,
            });
        }
        ui.separator();

        let cur_frame = time_to_frame(cur_time, prefs.fps);
        let max_frame = time_to_frame(duration, prefs.fps);
        ui.label(
            RichText::new(format!(
                "{cur_time:.2}s/{duration:.2}s (F{cur_frame:02}/{max_frame:02})"
            ))
            .monospace()
            .size(10.5)
            .color(tokens::PRIMARY),
        );
        ui.separator();

        let active_idx = rig.active_animation;
        if let Some(clip) = rig.animations.get(active_idx) {
            let mut dur = clip.duration_secs;
            let cur_stepped = clip.stepped_fps;
            ui.label(
                RichText::new("Len:")
                    .size(10.5)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            let dur_resp = ui.add(
                egui::DragValue::new(&mut dur)
                    .speed(0.05)
                    .range(0.05..=600.0)
                    .suffix("s"),
            );
            if dur_resp.changed() || dur_resp.drag_stopped() {
                actions.pending_dur_edit = Some((
                    active_idx,
                    safe_f32(dur, 2.0),
                    dur_resp.changed(),
                    dur_resp.dragged(),
                    dur_resp.drag_stopped(),
                ));
            }
            ui.separator();
            ui.label(
                RichText::new("Step:")
                    .size(10.5)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            for (lbl, target) in [("Off", None), ("8", Some(8.0_f32)), ("12", Some(12.0_f32))] {
                let active = match (cur_stepped, target) {
                    (None, None) => true,
                    (Some(a), Some(b)) => (a - b).abs() < 0.1,
                    _ => false,
                };
                if ui.selectable_label(active, lbl).clicked() && !active {
                    let mut updated = clip.clone();
                    updated.stepped_fps = target;
                    actions.pending_cmds.push(Command::ReplaceAnimationClip {
                        clip_index: active_idx,
                        clip: updated,
                        activate: true,
                    });
                }
            }
        }

        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let can_key_action = has_clips || (rig.bones.is_empty() && selected_node.is_some());
            ui.add_enabled_ui(has_clips, |ui| {
                if icons::hud_icon_button(
                    ui,
                    ToolIcon::Remove,
                    "Remove keyframe at playhead",
                    false,
                ) {
                    let clip_index = rig.active_animation;
                    let t = cur_time;
                    if rig.bones.is_empty() {
                        if let Some(nid) = selected_node {
                            actions
                                .pending_cmds
                                .push(Command::RemoveNodeTransformKeyframe {
                                    clip_index,
                                    node_id: nid,
                                    time_secs: t,
                                });
                        }
                    } else if let Some(bone_id) = selected_bone {
                        actions.pending_cmds.push(Command::RemoveAnimationKeyframe {
                            clip_index,
                            bone_id,
                            time_secs: t,
                        });
                    } else if let Some(clip) = rig.animations.get(clip_index) {
                        let cmds: Vec<_> = clip
                            .channels
                            .iter()
                            .map(|ch| Command::RemoveAnimationKeyframe {
                                clip_index,
                                bone_id: ch.bone_id,
                                time_secs: t,
                            })
                            .collect();
                        if !cmds.is_empty() {
                            actions.pending_cmds.push(Command::Transaction(cmds));
                        }
                    }
                }
            });

            ui.add_enabled_ui(can_key_action, |ui| {
                if icons::hud_icon_button(
                    ui,
                    ToolIcon::Keyframe,
                    "Insert keyframe at playhead",
                    false,
                ) {
                    let clip_index = rig.active_animation;
                    let t = cur_time;
                    let interp = s5.bone_interp.to_core(s5.bone_bezier);
                    if rig.bones.is_empty() {
                        if let Some(nid) = selected_node {
                            let kf = rig
                                .node_transform_overrides
                                .get(&nid)
                                .copied()
                                .map(|mut cur| {
                                    cur.time_secs = t;
                                    cur.interpolation = interp;
                                    cur
                                })
                                .unwrap_or_else(|| Keyframe {
                                    time_secs: t,
                                    translation: Vec3::ZERO,
                                    rotation: Quat::IDENTITY,
                                    scale: Vec3::ONE,
                                    interpolation: interp,
                                });
                            actions
                                .pending_cmds
                                .push(Command::SetNodeTransformKeyframe {
                                    clip_index,
                                    node_id: nid,
                                    keyframe: kf,
                                });
                        }
                    } else if has_clips {
                        let make_kf = |b: &tessel_core::Bone| {
                            let rot_delta = tessel_core::safe_quat_normalize(
                                b.rest_local.rotation.inverse() * b.pose_local.rotation,
                            );
                            let trans_delta = b.pose_local.translation - b.rest_local.translation;
                            let scale_delta = Vec3::new(
                                if b.rest_local.scale.x.abs() > 1e-6 {
                                    b.pose_local.scale.x / b.rest_local.scale.x
                                } else {
                                    1.0
                                },
                                if b.rest_local.scale.y.abs() > 1e-6 {
                                    b.pose_local.scale.y / b.rest_local.scale.y
                                } else {
                                    1.0
                                },
                                if b.rest_local.scale.z.abs() > 1e-6 {
                                    b.pose_local.scale.z / b.rest_local.scale.z
                                } else {
                                    1.0
                                },
                            );
                            Keyframe {
                                time_secs: t,
                                translation: trans_delta,
                                rotation: rot_delta,
                                scale: scale_delta,
                                interpolation: interp,
                            }
                        };
                        let targets: Vec<_> = match selected_bone {
                            Some(bid) => rig
                                .bone(bid)
                                .map(|b| vec![(b.id, make_kf(b))])
                                .unwrap_or_default(),
                            None => rig.bones.iter().map(|b| (b.id, make_kf(b))).collect(),
                        };
                        if targets.len() == 1 {
                            let (bone_id, keyframe) = targets[0];
                            actions.pending_cmds.push(Command::SetAnimationKeyframe {
                                clip_index,
                                bone_id,
                                keyframe,
                            });
                        } else if targets.len() > 1 {
                            actions.pending_cmds.push(Command::Transaction(
                                targets
                                    .into_iter()
                                    .map(|(bone_id, keyframe)| Command::SetAnimationKeyframe {
                                        clip_index,
                                        bone_id,
                                        keyframe,
                                    })
                                    .collect(),
                            ));
                        }
                    }
                }
            });

            // Compact keyframe interpolation selector right beside Insert Keyframe
            egui::ComboBox::from_id_salt("s5_tl_bone_interp")
                .width(76.0)
                .selected_text(s5.bone_interp.label())
                .show_ui(ui, |ui| {
                    for ch in InterpChoice::ALL {
                        ui.selectable_value(&mut s5.bone_interp, ch, ch.label());
                    }
                });
        });
    });
}

fn show_timeline_row1b(
    ui: &mut egui::Ui,
    rig: &CharacterRig,
    prefs: &mut TimelineViewPrefs,
    s5: &mut TimelineS5State,
    actions: &mut TimelineFrameActions,
) {
    let active_clip_ref = rig.animations.get(rig.active_animation);
    let n_layers = rig.clip_layers.len();
    let n_ps: usize = active_clip_ref
        .map(|c| c.parent_switch_tracks.iter().map(|t| t.keys.len()).sum())
        .unwrap_or(0);
    let n_vis: usize = active_clip_ref
        .map(|c| c.visibility_tracks.iter().map(|t| t.keys.len()).sum())
        .unwrap_or(0);
    let n_events = active_clip_ref.map_or(0, |c| c.events.len());
    let n_node_keys: usize = active_clip_ref
        .map(|c| {
            c.node_transform_tracks
                .iter()
                .map(|t| t.keyframes.len())
                .sum()
        })
        .unwrap_or(0);

    ui.horizontal(|ui| {
        if ui
            .selectable_label(false, RichText::new("Scene").size(10.0))
            .on_hover_text("Switch to standalone SceneClip timeline (independent of CharacterRig)")
            .clicked()
        {
            s5.source_tab = TimelineSourceTab::SceneClips;
        }
        ui.separator();
        ui.label(
            RichText::new("Tracks:")
                .size(10.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        let tabs = [
            (
                TimelineDrawerTab::Layers,
                format!("Clip Layers ({n_layers})"),
            ),
            (TimelineDrawerTab::FloorClamp, "Clamp Floor".to_string()),
            (
                TimelineDrawerTab::ParentSwitch,
                format!("Parent-Switch ({n_ps})"),
            ),
            (
                TimelineDrawerTab::Visibility,
                format!("Visibility ({n_vis})"),
            ),
            (TimelineDrawerTab::Events, format!("Events ({n_events})")),
            (
                TimelineDrawerTab::NodeTransform,
                format!("Node Keys ({n_node_keys})"),
            ),
        ];
        for (tab, lbl) in tabs {
            let selected = s5.open_tab == Some(tab);
            if ui
                .selectable_label(selected, RichText::new(lbl).size(10.5))
                .clicked()
            {
                s5.open_tab = if selected { None } else { Some(tab) };
            }
        }

        ui.separator();
        ui.label(
            RichText::new("Scale:")
                .size(10.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        for spd in TIMESCALE_PRESETS {
            let active = (prefs.timescale - spd).abs() < 1e-3;
            if ui.selectable_label(active, format!("{spd}x")).clicked() {
                prefs.timescale = spd;
            }
        }
        ui.separator();
        ui.label(
            RichText::new("FPS:")
                .size(10.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        for fps in FPS_PRESETS {
            if ui
                .selectable_label(prefs.fps == fps, format!("{fps}"))
                .clicked()
            {
                prefs.fps = fps;
            }
        }

        // Inline clip rename box when a clip is active
        if let Some(clip) = active_clip_ref {
            let sync_key = (rig.active_animation, clip.name.clone());
            if s5.rename_clip_synced.as_ref() != Some(&sync_key) {
                s5.rename_clip_draft = clip.name.clone();
                s5.rename_clip_synced = Some(sync_key);
            }
            ui.separator();
            let resp = ui
                .add(
                    egui::TextEdit::singleline(&mut s5.rename_clip_draft)
                        .desired_width(80.0)
                        .hint_text("Clip name"),
                )
                .on_hover_text("Rename active animation clip (Enter to apply)");
            let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if enter || resp.lost_focus() {
                let trimmed = s5.rename_clip_draft.trim();
                if !trimmed.is_empty() && trimmed != clip.name {
                    actions.pending_cmds.push(Command::UpdateAnimationClipMeta {
                        clip_index: rig.active_animation,
                        name: Some(trimmed.to_string()),
                        duration_secs: None,
                    });
                } else {
                    s5.rename_clip_draft = clip.name.clone();
                }
            }
        }
    });
}

fn show_timeline_drawer(
    ui: &mut egui::Ui,
    scene: &SceneState,
    rig: &CharacterRig,
    s5: &mut TimelineS5State,
    actions: &mut TimelineFrameActions,
) {
    let Some(tab) = s5.open_tab else {
        return;
    };
    ui.separator();
    let active_idx = rig.active_animation;
    let play_t = rig.active_clip_time();
    let valid_node = |opt: Option<NodeId>| opt.filter(|id| scene.nodes.contains_key(id));

    egui::ScrollArea::vertical()
        .id_salt("s5_timeline_drawer_scroll")
        .max_height(130.0)
        .show(ui, |ui| match tab {
            TimelineDrawerTab::Layers => {
                if !rig.animations.is_empty() && s5.layer_clip_idx >= rig.animations.len() {
                    s5.layer_clip_idx = 0;
                }
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("Clip")
                            .size(10.5)
                            .color(tokens::ON_SURFACE_VARIANT),
                    );
                    let sel_clip = rig
                        .animations
                        .get(s5.layer_clip_idx)
                        .map(|c| c.name.as_str())
                        .unwrap_or("None");
                    egui::ComboBox::from_id_salt("s5_tl_layer_clip")
                        .width(96.0)
                        .selected_text(sel_clip)
                        .show_ui(ui, |ui| {
                            for (idx, clip) in rig.animations.iter().enumerate() {
                                ui.push_id(idx, |ui| {
                                    ui.selectable_value(&mut s5.layer_clip_idx, idx, &clip.name);
                                });
                            }
                        });
                    ui.label(
                        RichText::new("Prefix")
                            .size(10.5)
                            .color(tokens::ON_SURFACE_VARIANT),
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut s5.layer_prefix)
                            .desired_width(56.0)
                            .hint_text("''"),
                    );
                    if ui
                        .selectable_label(
                            s5.layer_blend == ClipLayerBlendMode::Override,
                            "Override",
                        )
                        .clicked()
                    {
                        s5.layer_blend = ClipLayerBlendMode::Override;
                    }
                    if ui
                        .selectable_label(
                            s5.layer_blend == ClipLayerBlendMode::Additive,
                            "Additive",
                        )
                        .clicked()
                    {
                        s5.layer_blend = ClipLayerBlendMode::Additive;
                    }
                    ui.add(
                        egui::DragValue::new(&mut s5.layer_weight)
                            .speed(0.02)
                            .range(0.0..=1.0)
                            .prefix("W "),
                    );
                    ui.add(
                        egui::DragValue::new(&mut s5.layer_offset)
                            .speed(0.05)
                            .prefix("Off ")
                            .suffix("s"),
                    );
                    if ui
                        .add_enabled(
                            !rig.animations.is_empty(),
                            egui::Button::new("+ Layer").small(),
                        )
                        .clicked()
                    {
                        let mut next = rig.clip_layers.clone();
                        let pfx = s5.layer_prefix.trim().to_string();
                        let existing = next.iter().position(|l| {
                            l.bone_prefix == pfx
                                && l.blend_mode == s5.layer_blend
                                && (s5.layer_blend == ClipLayerBlendMode::Override
                                    || l.clip_index == s5.layer_clip_idx)
                        });
                        let entry = ClipLayer {
                            clip_index: s5.layer_clip_idx,
                            bone_prefix: pfx,
                            time_offset: safe_f32(s5.layer_offset, 0.0),
                            blend_mode: s5.layer_blend,
                            weight: safe_f32(s5.layer_weight, 1.0).clamp(0.0, 1.0),
                        };
                        if let Some(pos) = existing {
                            next[pos] = entry;
                        } else {
                            next.push(entry);
                        }
                        actions
                            .pending_cmds
                            .push(Command::SetClipLayers { layers: next });
                    }
                    if !rig.clip_layers.is_empty() && ui.small_button("Clear All").clicked() {
                        actions
                            .pending_cmds
                            .push(Command::SetClipLayers { layers: Vec::new() });
                    }
                });

                // Active clip layers list with inline mode/weight/offset/delete
                for (idx, layer) in rig.clip_layers.iter().enumerate() {
                    let cname = rig
                        .animations
                        .get(layer.clip_index)
                        .map(|c| c.name.as_str())
                        .unwrap_or("?");
                    let pfx_lbl = if layer.bone_prefix.is_empty() {
                        "(primary)"
                    } else {
                        layer.bone_prefix.as_str()
                    };
                    let mode_lbl = match layer.blend_mode {
                        ClipLayerBlendMode::Override => "Override",
                        ClipLayerBlendMode::Additive => "Additive",
                    };
                    ui.push_id(("s5_tl_layer_row", idx), |ui| {
                        ui.horizontal(|ui| {
                            ui.label(
                                RichText::new(format!("#{idx} {cname} [{pfx_lbl}] {mode_lbl}"))
                                    .size(10.5),
                            );
                            let mut w = layer.weight;
                            let mut off = layer.time_offset;
                            let rw = ui.add(
                                egui::DragValue::new(&mut w)
                                    .speed(0.02)
                                    .range(0.0..=1.0)
                                    .prefix("w="),
                            );
                            let ro = ui.add(
                                egui::DragValue::new(&mut off)
                                    .speed(0.05)
                                    .prefix("off=")
                                    .suffix("s"),
                            );
                            let layer_changed = rw.changed() || ro.changed();
                            let layer_dragged = rw.dragged() || ro.dragged();
                            let layer_stopped = rw.drag_stopped() || ro.drag_stopped();
                            if layer_changed || layer_stopped {
                                actions.pending_layer_edit = Some((
                                    idx,
                                    safe_f32(w, 1.0).clamp(0.0, 1.0),
                                    safe_f32(off, 0.0),
                                    layer_changed,
                                    layer_dragged,
                                    layer_stopped,
                                ));
                            }
                            if ui.small_button("Toggle Mode").clicked() {
                                let mut next = rig.clip_layers.clone();
                                let new_mode = match next[idx].blend_mode {
                                    ClipLayerBlendMode::Override => ClipLayerBlendMode::Additive,
                                    ClipLayerBlendMode::Additive => ClipLayerBlendMode::Override,
                                };
                                next[idx].blend_mode = new_mode;
                                // Prevent duplicate Override layers on the same bone_prefix
                                if new_mode == ClipLayerBlendMode::Override {
                                    let target_pfx = next[idx].bone_prefix.clone();
                                    let mut keep_idx = idx;
                                    let mut i = 0;
                                    while i < next.len() {
                                        if i != keep_idx
                                            && next[i].blend_mode == ClipLayerBlendMode::Override
                                            && next[i].bone_prefix == target_pfx
                                        {
                                            next.remove(i);
                                            if i < keep_idx {
                                                keep_idx -= 1;
                                            }
                                        } else {
                                            i += 1;
                                        }
                                    }
                                }
                                actions
                                    .pending_cmds
                                    .push(Command::SetClipLayers { layers: next });
                            }
                            if ui.small_button("Del").clicked() {
                                let mut next = rig.clip_layers.clone();
                                next.remove(idx);
                                actions
                                    .pending_cmds
                                    .push(Command::SetClipLayers { layers: next });
                            }
                        });
                    });
                }

                // Bake Clip Layers controls
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Bake:").strong().size(10.5));
                    ui.add(
                        egui::TextEdit::singleline(&mut s5.bake_layers_name).desired_width(88.0),
                    );
                    ui.add(
                        egui::DragValue::new(&mut s5.bake_layers_fps)
                            .range(1.0..=120.0)
                            .prefix("FPS "),
                    );
                    ui.checkbox(&mut s5.bake_layers_use_dur, "Dur");
                    if s5.bake_layers_use_dur {
                        ui.add(
                            egui::DragValue::new(&mut s5.bake_layers_dur)
                                .speed(0.05)
                                .range(0.05..=600.0)
                                .suffix("s"),
                        );
                    }
                    ui.checkbox(&mut s5.bake_layers_use_floor, "Floor Y");
                    if s5.bake_layers_use_floor {
                        ui.add(
                            egui::DragValue::new(&mut s5.bake_layers_floor_y)
                                .speed(0.05)
                                .fixed_decimals(2),
                        );
                    }
                    ui.checkbox(&mut s5.bake_layers_activate, "Activate");
                    ui.checkbox(&mut s5.bake_layers_clear, "Clear Layers");
                    if ui
                        .add_enabled(
                            !rig.animations.is_empty() && !s5.bake_layers_name.trim().is_empty(),
                            egui::Button::new("Bake Layers").small(),
                        )
                        .clicked()
                    {
                        actions.request_bake_layers = true;
                    }
                });
            }
            TimelineDrawerTab::FloorClamp => {
                let surface_nodes: Vec<(NodeId, String)> = scene
                    .nodes
                    .values()
                    .filter(|n| matches!(n.kind, NodeKind::PolyMesh | NodeKind::VoxelVolume))
                    .map(|n| (n.id, n.name.clone()))
                    .collect();
                s5.floor_surface_node = s5
                    .floor_surface_node
                    .filter(|id| surface_nodes.iter().any(|(i, _)| i == id));
                s5.floor_extra_surfaces.retain(|id| {
                    surface_nodes.iter().any(|(i, _)| i == id) && Some(*id) != s5.floor_surface_node
                });
                s5.floor_contact_chains.retain(|c| {
                    rig.bone(c.root).is_some()
                        && rig.bone(c.mid).is_some()
                        && rig.bone(c.end).is_some()
                });

                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("Prefix")
                            .size(10.5)
                            .color(tokens::ON_SURFACE_VARIANT),
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut s5.floor_prefix)
                            .desired_width(60.0)
                            .hint_text("''"),
                    );
                    ui.add(
                        egui::DragValue::new(&mut s5.floor_y)
                            .speed(0.05)
                            .prefix("Floor Y "),
                    );
                    ui.add(
                        egui::DragValue::new(&mut s5.floor_fps)
                            .range(1.0..=120.0)
                            .prefix("FPS "),
                    );
                    ui.label(
                        RichText::new("Surface")
                            .size(10.5)
                            .color(tokens::ON_SURFACE_VARIANT),
                    );
                    let surf_lbl = node_name_or(scene, s5.floor_surface_node, "Flat Floor");
                    egui::ComboBox::from_id_salt("s5_tl_floor_surf")
                        .width(100.0)
                        .selected_text(surf_lbl)
                        .show_ui(ui, |ui| {
                            if ui
                                .selectable_label(s5.floor_surface_node.is_none(), "Flat Floor")
                                .clicked()
                            {
                                s5.floor_surface_node = None;
                            }
                            for (nid, nname) in &surface_nodes {
                                ui.push_id(*nid, |ui| {
                                    if ui
                                        .selectable_label(
                                            s5.floor_surface_node == Some(*nid),
                                            nname,
                                        )
                                        .clicked()
                                    {
                                        s5.floor_surface_node = Some(*nid);
                                    }
                                });
                            }
                        });
                    if !surface_nodes.is_empty() {
                        ui.menu_button(
                            format!("+Surfaces ({})", s5.floor_extra_surfaces.len()),
                            |ui| {
                                for (nid, nname) in &surface_nodes {
                                    if Some(*nid) == s5.floor_surface_node {
                                        continue;
                                    }
                                    let mut checked = s5.floor_extra_surfaces.contains(nid);
                                    if ui.checkbox(&mut checked, nname).changed() {
                                        if checked {
                                            s5.floor_extra_surfaces.push(*nid);
                                        } else {
                                            s5.floor_extra_surfaces.retain(|x| x != nid);
                                        }
                                    }
                                }
                            },
                        );
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!("Chains ({})", s5.floor_contact_chains.len()))
                            .size(10.5)
                            .color(tokens::ON_SURFACE_VARIANT),
                    );
                    let bone_name = |bid: Option<BoneId>| -> String {
                        bid.and_then(|id| rig.bone(id).map(|b| b.name.clone()))
                            .unwrap_or_else(|| "Bone".into())
                    };
                    for (slot_idx, slot_lbl) in [(0, "R"), (1, "M"), (2, "E")] {
                        egui::ComboBox::from_id_salt(("s5_floor_chain_slot", slot_idx))
                            .width(68.0)
                            .selected_text(format!(
                                "{slot_lbl}:{}",
                                bone_name(s5.floor_new_chain[slot_idx])
                            ))
                            .show_ui(ui, |ui| {
                                for b in &rig.bones {
                                    ui.selectable_value(
                                        &mut s5.floor_new_chain[slot_idx],
                                        Some(b.id),
                                        &b.name,
                                    );
                                }
                            });
                    }
                    if let [Some(r), Some(m), Some(e)] = s5.floor_new_chain {
                        if ui.small_button("+ Chain").clicked() {
                            s5.floor_contact_chains.push(tessel_core::ContactChain {
                                root: r,
                                mid: m,
                                end: e,
                            });
                        }
                    }
                    let mut remove_idx: Option<usize> = None;
                    for (idx, ch) in s5.floor_contact_chains.iter().enumerate() {
                        let lbl = format!(
                            "{}→{}×",
                            rig.bone(ch.root).map(|b| b.name.as_str()).unwrap_or("?"),
                            rig.bone(ch.end).map(|b| b.name.as_str()).unwrap_or("?")
                        );
                        if ui
                            .small_button(lbl)
                            .on_hover_text("Remove contact chain")
                            .clicked()
                        {
                            remove_idx = Some(idx);
                        }
                    }
                    if let Some(idx) = remove_idx {
                        s5.floor_contact_chains.remove(idx);
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    let has_surface =
                        s5.floor_surface_node.is_some() || !s5.floor_extra_surfaces.is_empty();
                    ui.add_enabled_ui(has_surface, |ui| {
                        ui.checkbox(&mut s5.floor_foot_ik, "Solve Foot IK")
                            .on_disabled_hover_text(
                                "Select a Mesh or Voxel surface node to enable slope grounding",
                            );
                        ui.checkbox(&mut s5.floor_align_normal, "Align Foot Normal")
                            .on_disabled_hover_text(
                                "Select a Mesh or Voxel surface node to enable slope alignment",
                            );
                        ui.checkbox(&mut s5.floor_pelvis_tilt, "Pelvis Tilt")
                            .on_disabled_hover_text(
                                "Select a Mesh or Voxel surface node to enable pelvis tilt",
                            );
                    });
                    ui.add(
                        egui::DragValue::new(&mut s5.floor_clearance)
                            .speed(0.05)
                            .range(0.05..=20.0)
                            .prefix("Clear "),
                    );
                    ui.add(
                        egui::DragValue::new(&mut s5.floor_footprint)
                            .speed(0.01)
                            .range(0.0..=1.0)
                            .prefix("Foot "),
                    );
                    if ui
                        .add_enabled(
                            !rig.bones.is_empty() && active_idx < rig.animations.len(),
                            egui::Button::new("Clamp Clip to Floor").small(),
                        )
                        .clicked()
                    {
                        actions.request_clamp_clip = true;
                    }
                });
            }
            TimelineDrawerTab::ParentSwitch => {
                s5.ps_node = valid_node(s5.ps_node)
                    .or(scene.selected_node)
                    .or_else(|| scene.nodes.keys().next().copied());
                s5.ps_bone = s5.ps_bone.filter(|bid| rig.bone(*bid).is_some());

                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("Node")
                            .size(10.5)
                            .color(tokens::ON_SURFACE_VARIANT),
                    );
                    egui::ComboBox::from_id_salt("s5_tl_ps_node")
                        .width(96.0)
                        .selected_text(node_name_or(scene, s5.ps_node, "None"))
                        .show_ui(ui, |ui| {
                            for n in scene.nodes.values() {
                                ui.push_id(n.id, |ui| {
                                    ui.selectable_value(&mut s5.ps_node, Some(n.id), &n.name);
                                });
                            }
                        });
                    ui.label(
                        RichText::new("Parent")
                            .size(10.5)
                            .color(tokens::ON_SURFACE_VARIANT),
                    );
                    egui::ComboBox::from_id_salt("s5_tl_ps_bone")
                        .width(104.0)
                        .selected_text(bone_name_or(rig, s5.ps_bone, "World (Detach)"))
                        .show_ui(ui, |ui| {
                            if ui
                                .selectable_label(s5.ps_bone.is_none(), "World (Detach)")
                                .clicked()
                            {
                                s5.ps_bone = None;
                            }
                            for b in &rig.bones {
                                ui.push_id(b.id, |ui| {
                                    ui.selectable_value(&mut s5.ps_bone, Some(b.id), &b.name);
                                });
                            }
                        });
                    for (pfx, val) in ["Px ", "Py ", "Pz "].into_iter().zip(s5.ps_pos.iter_mut()) {
                        ui.add(egui::DragValue::new(val).speed(0.02).prefix(pfx));
                    }
                    for (pfx, val) in ["Rx ", "Ry ", "Rz "]
                        .into_iter()
                        .zip(s5.ps_rot_deg.iter_mut())
                    {
                        ui.add(egui::DragValue::new(val).speed(1.0).prefix(pfx));
                    }
                    if ui
                        .add_enabled(
                            s5.ps_node.is_some() && active_idx < rig.animations.len(),
                            egui::Button::new("Set Parent Key").small(),
                        )
                        .clicked()
                    {
                        if let Some(node_id) = s5.ps_node {
                            let rdeg = safe_vec3(s5.ps_rot_deg, Vec3::ZERO);
                            let rot = Quat::from_euler(
                                EulerRot::XYZ,
                                rdeg.x.to_radians(),
                                rdeg.y.to_radians(),
                                rdeg.z.to_radians(),
                            );
                            actions.pending_cmds.push(Command::SetParentSwitchKeyframe {
                                clip_index: active_idx,
                                node_id,
                                key: ParentSwitchKey {
                                    time_secs: play_t,
                                    bone_id: s5.ps_bone,
                                    position: safe_vec3(s5.ps_pos, Vec3::ZERO),
                                    rotation: rot,
                                },
                            });
                        }
                    }
                });
                if let Some(clip) = rig.animations.get(active_idx) {
                    for tr in &clip.parent_switch_tracks {
                        let nname = node_name_or(scene, Some(tr.node), "None");
                        for (ki, k) in tr.keys.iter().enumerate() {
                            let blbl = bone_name_or(rig, k.bone_id, "World (Detach)");
                            ui.push_id(("s5_tl_ps_row", tr.node, ki), |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "{nname} @ {:.2}s → {blbl}",
                                            k.time_secs
                                        ))
                                        .size(10.5),
                                    );
                                    if ui.small_button("Jump").clicked() {
                                        actions.jump_to_time = Some(k.time_secs);
                                    }
                                    if ui.small_button("Del").clicked() {
                                        actions.pending_cmds.push(
                                            Command::RemoveParentSwitchKeyframe {
                                                clip_index: active_idx,
                                                node_id: tr.node,
                                                time_secs: k.time_secs,
                                            },
                                        );
                                    }
                                });
                            });
                        }
                    }
                }
            }
            TimelineDrawerTab::Visibility => {
                s5.vis_node = valid_node(s5.vis_node)
                    .or(scene.selected_node)
                    .or_else(|| scene.nodes.keys().next().copied());

                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("Node")
                            .size(10.5)
                            .color(tokens::ON_SURFACE_VARIANT),
                    );
                    egui::ComboBox::from_id_salt("s5_tl_vis_node")
                        .width(100.0)
                        .selected_text(node_name_or(scene, s5.vis_node, "None"))
                        .show_ui(ui, |ui| {
                            for n in scene.nodes.values() {
                                ui.push_id(n.id, |ui| {
                                    ui.selectable_value(&mut s5.vis_node, Some(n.id), &n.name);
                                });
                            }
                        });
                    ui.checkbox(&mut s5.vis_visible, "Visible");
                    if ui
                        .add_enabled(
                            s5.vis_node.is_some() && active_idx < rig.animations.len(),
                            egui::Button::new("Set Visibility Key").small(),
                        )
                        .clicked()
                    {
                        if let Some(node_id) = s5.vis_node {
                            actions.pending_cmds.push(Command::SetVisibilityKeyframe {
                                clip_index: active_idx,
                                node_id,
                                time_secs: play_t,
                                visible: s5.vis_visible,
                            });
                        }
                    }
                });
                if let Some(clip) = rig.animations.get(active_idx) {
                    for tr in &clip.visibility_tracks {
                        let nname = node_name_or(scene, Some(tr.node), "None");
                        for (ki, k) in tr.keys.iter().enumerate() {
                            let state = if k.visible { "Show" } else { "Hide" };
                            ui.push_id(("s5_tl_vis_row", tr.node, ki), |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "{nname} @ {:.2}s: {state}",
                                            k.time_secs
                                        ))
                                        .size(10.5),
                                    );
                                    if ui.small_button("Jump").clicked() {
                                        actions.jump_to_time = Some(k.time_secs);
                                    }
                                    if ui.small_button("Del").clicked() {
                                        actions.pending_cmds.push(
                                            Command::RemoveVisibilityKeyframe {
                                                clip_index: active_idx,
                                                node_id: tr.node,
                                                time_secs: k.time_secs,
                                            },
                                        );
                                    }
                                });
                            });
                        }
                    }
                }
            }
            TimelineDrawerTab::Events => {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("Event")
                            .size(10.5)
                            .color(tokens::ON_SURFACE_VARIANT),
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut s5.ev_name)
                            .desired_width(96.0)
                            .hint_text("Event name"),
                    );
                    ui.label(
                        RichText::new("Payload")
                            .size(10.5)
                            .color(tokens::ON_SURFACE_VARIANT),
                    );
                    ui.add(
                        egui::TextEdit::singleline(&mut s5.ev_payload)
                            .desired_width(110.0)
                            .hint_text("Optional payload"),
                    );
                    if ui
                        .add_enabled(
                            !s5.ev_name.trim().is_empty() && active_idx < rig.animations.len(),
                            egui::Button::new("+ Add Event").small(),
                        )
                        .clicked()
                    {
                        actions.pending_cmds.push(Command::AddAnimationEvent {
                            clip_index: active_idx,
                            event: AnimationEventKey {
                                time_secs: play_t,
                                name: s5.ev_name.trim().to_string(),
                                payload: s5.ev_payload.trim().to_string(),
                            },
                        });
                    }
                });
                if let Some(clip) = rig.animations.get(active_idx) {
                    for (ev_idx, ev) in clip.events.iter().enumerate() {
                        let suffix = if ev.payload.is_empty() {
                            String::new()
                        } else {
                            format!(" [{}]", ev.payload)
                        };
                        ui.push_id(("s5_tl_ev_row", ev_idx), |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(format!(
                                        "{:.2}s — {}{suffix}",
                                        ev.time_secs, ev.name
                                    ))
                                    .size(10.5),
                                );
                                if ui.small_button("Jump").clicked() {
                                    actions.jump_to_time = Some(ev.time_secs);
                                }
                                if ui.small_button("Del").clicked() {
                                    actions.pending_cmds.push(Command::RemoveAnimationEvent {
                                        clip_index: active_idx,
                                        event_index: ev_idx,
                                    });
                                }
                            });
                        });
                    }
                }
            }
            TimelineDrawerTab::NodeTransform => {
                s5.nt_node = valid_node(s5.nt_node)
                    .or(scene.selected_node)
                    .or_else(|| scene.nodes.keys().next().copied());

                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new("Node")
                            .size(10.5)
                            .color(tokens::ON_SURFACE_VARIANT),
                    );
                    egui::ComboBox::from_id_salt("s5_tl_nt_node")
                        .width(96.0)
                        .selected_text(node_name_or(scene, s5.nt_node, "None"))
                        .show_ui(ui, |ui| {
                            for n in scene.nodes.values() {
                                ui.push_id(n.id, |ui| {
                                    ui.selectable_value(&mut s5.nt_node, Some(n.id), &n.name);
                                });
                            }
                        });
                    for (pfx, val) in ["dX ", "dY ", "dZ "].into_iter().zip(s5.nt_pos.iter_mut()) {
                        ui.add(egui::DragValue::new(val).speed(0.02).prefix(pfx));
                    }
                    for (pfx, val) in ["rX ", "rY ", "rZ "]
                        .into_iter()
                        .zip(s5.nt_rot_deg.iter_mut())
                    {
                        ui.add(egui::DragValue::new(val).speed(1.0).prefix(pfx));
                    }
                    for (pfx, val) in ["sX ", "sY ", "sZ "]
                        .into_iter()
                        .zip(s5.nt_scale.iter_mut())
                    {
                        ui.add(
                            egui::DragValue::new(val)
                                .speed(0.02)
                                .range(0.01..=100.0)
                                .prefix(pfx),
                        );
                    }
                    egui::ComboBox::from_id_salt("s5_tl_nt_interp")
                        .width(84.0)
                        .selected_text(s5.nt_interp.label())
                        .show_ui(ui, |ui| {
                            for ch in InterpChoice::ALL {
                                ui.selectable_value(&mut s5.nt_interp, ch, ch.label());
                            }
                        });
                    if ui
                        .add_enabled(
                            s5.nt_node.is_some(),
                            egui::Button::new("Set Node Key").small(),
                        )
                        .clicked()
                    {
                        if let Some(node_id) = s5.nt_node {
                            let rdeg = safe_vec3(s5.nt_rot_deg, Vec3::ZERO);
                            let rot = Quat::from_euler(
                                EulerRot::XYZ,
                                rdeg.x.to_radians(),
                                rdeg.y.to_radians(),
                                rdeg.z.to_radians(),
                            );
                            let scl = safe_vec3(s5.nt_scale, Vec3::ONE)
                                .clamp(Vec3::splat(0.01), Vec3::splat(100.0));
                            actions
                                .pending_cmds
                                .push(Command::SetNodeTransformKeyframe {
                                    clip_index: active_idx,
                                    node_id,
                                    keyframe: Keyframe {
                                        time_secs: play_t,
                                        translation: safe_vec3(s5.nt_pos, Vec3::ZERO),
                                        rotation: rot,
                                        scale: scl,
                                        interpolation: s5.nt_interp.to_core(s5.nt_bezier),
                                    },
                                });
                        }
                    }
                });
                if s5.nt_interp == InterpChoice::CubicBezier {
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::DragValue::new(&mut s5.nt_bezier[0])
                                .speed(0.02)
                                .range(0.0..=1.0)
                                .prefix("x1 "),
                        );
                        ui.add(
                            egui::DragValue::new(&mut s5.nt_bezier[1])
                                .speed(0.02)
                                .range(-1.0..=2.0)
                                .prefix("y1 "),
                        );
                        ui.add(
                            egui::DragValue::new(&mut s5.nt_bezier[2])
                                .speed(0.02)
                                .range(0.0..=1.0)
                                .prefix("x2 "),
                        );
                        ui.add(
                            egui::DragValue::new(&mut s5.nt_bezier[3])
                                .speed(0.02)
                                .range(-1.0..=2.0)
                                .prefix("y2 "),
                        );
                        ui.separator();
                        show_mini_bezier_curve_editor(ui, "nt_mini_bezier", &mut s5.nt_bezier);
                    });
                }
                if let Some(clip) = rig.animations.get(active_idx) {
                    for tr in &clip.node_transform_tracks {
                        let nname = node_name_or(scene, Some(tr.node), "None");
                        for (ki, k) in tr.keyframes.iter().enumerate() {
                            ui.push_id(("s5_tl_nt_row", tr.node, ki), |ui| {
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(format!(
                                            "{nname} @ {:.2}s dPos=({:.2},{:.2},{:.2})",
                                            k.time_secs,
                                            k.translation.x,
                                            k.translation.y,
                                            k.translation.z
                                        ))
                                        .size(10.5),
                                    );
                                    if ui.small_button("Jump").clicked() {
                                        actions.jump_to_time = Some(k.time_secs);
                                    }
                                    if ui.small_button("Del").clicked() {
                                        actions.pending_cmds.push(
                                            Command::RemoveNodeTransformKeyframe {
                                                clip_index: active_idx,
                                                node_id: tr.node,
                                                time_secs: k.time_secs,
                                            },
                                        );
                                    }
                                });
                            });
                        }
                    }
                }
            }
        });
}

#[allow(clippy::too_many_arguments)]
fn show_timeline_canvas(
    ui: &mut egui::Ui,
    scene: &SceneState,
    rig: &CharacterRig,
    selected_bone: Option<BoneId>,
    prefs: TimelineViewPrefs,
    s5: &mut TimelineS5State,
    actions: &mut TimelineFrameActions,
) {
    let duration = rig
        .animations
        .get(rig.active_animation)
        .map(|c| c.duration_secs.max(0.05))
        .unwrap_or(1.0);
    let cur_time = rig.active_clip_time();
    let active_clip = rig.animations.get(rig.active_animation);

    // Build ordered multi-track rows (Bones, NodeTransform, Visibility, ParentSwitch, Morph, Events).
    #[derive(Clone)]
    struct TrackRow {
        label: String,
        color: Color32,
        keys: Vec<(f32, DopeKeyRef)>,
        is_event: bool,
        event_labels: Vec<(f32, String)>,
        is_parent_switch: bool,
        ps_times: Vec<f32>,
    }

    let mut rows: Vec<TrackRow> = Vec::new();
    if let Some(clip) = active_clip {
        let mut bone_ids: Vec<BoneId> = clip.channels.iter().map(|c| c.bone_id).collect();
        if let Some(sb) = selected_bone {
            if !bone_ids.contains(&sb) && rig.bone(sb).is_some() {
                bone_ids.insert(0, sb);
            }
        }
        for bid in bone_ids {
            let bname = bone_name_or(rig, Some(bid), "Bone");
            let keys = clip
                .channels
                .iter()
                .find(|c| c.bone_id == bid)
                .map(|ch| {
                    ch.keyframes
                        .iter()
                        .map(|k| {
                            (
                                k.time_secs,
                                DopeKeyRef::Bone {
                                    bone_id: bid,
                                    time_secs: k.time_secs,
                                },
                            )
                        })
                        .collect()
                })
                .unwrap_or_default();
            let is_sel_bone = selected_bone == Some(bid);
            rows.push(TrackRow {
                label: format!("Bone: {bname}"),
                color: if is_sel_bone {
                    tokens::PRIMARY
                } else {
                    Color32::from_rgb(220, 178, 128)
                },
                keys,
                is_event: false,
                event_labels: Vec::new(),
                is_parent_switch: false,
                ps_times: Vec::new(),
            });
        }
        for tr in &clip.node_transform_tracks {
            let nname = node_name_or(scene, Some(tr.node), "Node");
            rows.push(TrackRow {
                label: format!("Node: {nname}"),
                color: Color32::from_rgb(76, 201, 240),
                keys: tr
                    .keyframes
                    .iter()
                    .map(|k| {
                        (
                            k.time_secs,
                            DopeKeyRef::NodeTransform {
                                node_id: tr.node,
                                time_secs: k.time_secs,
                            },
                        )
                    })
                    .collect(),
                is_event: false,
                event_labels: Vec::new(),
                is_parent_switch: false,
                ps_times: Vec::new(),
            });
        }
        for tr in &clip.visibility_tracks {
            let nname = node_name_or(scene, Some(tr.node), "Node");
            rows.push(TrackRow {
                label: format!("Vis: {nname}"),
                color: Color32::from_rgb(245, 183, 59),
                keys: tr
                    .keys
                    .iter()
                    .map(|k| {
                        (
                            k.time_secs,
                            DopeKeyRef::Visibility {
                                node_id: tr.node,
                                time_secs: k.time_secs,
                            },
                        )
                    })
                    .collect(),
                is_event: false,
                event_labels: Vec::new(),
                is_parent_switch: false,
                ps_times: Vec::new(),
            });
        }
        for tr in &clip.parent_switch_tracks {
            let nname = node_name_or(scene, Some(tr.node), "Node");
            rows.push(TrackRow {
                label: format!("Parent: {nname}"),
                color: Color32::from_rgb(186, 128, 255),
                keys: Vec::new(),
                is_event: false,
                event_labels: Vec::new(),
                is_parent_switch: true,
                ps_times: tr.keys.iter().map(|k| k.time_secs).collect(),
            });
        }
        for tr in &clip.morph_tracks {
            let nname = node_name_or(scene, Some(tr.node), "Node");
            rows.push(TrackRow {
                label: format!("Morph: {nname}.{}", tr.target),
                color: Color32::from_rgb(82, 232, 168),
                keys: tr
                    .keys
                    .iter()
                    .map(|k| {
                        (
                            k.time_secs,
                            DopeKeyRef::Morph {
                                node_id: tr.node,
                                target: tr.target.clone(),
                                time_secs: k.time_secs,
                            },
                        )
                    })
                    .collect(),
                is_event: false,
                event_labels: Vec::new(),
                is_parent_switch: false,
                ps_times: Vec::new(),
            });
        }
        if !clip.events.is_empty() {
            rows.push(TrackRow {
                label: format!("Events ({})", clip.events.len()),
                color: Color32::from_rgb(255, 209, 102),
                keys: Vec::new(),
                is_event: true,
                event_labels: clip
                    .events
                    .iter()
                    .map(|e| (e.time_secs, e.name.clone()))
                    .collect(),
                is_parent_switch: false,
                ps_times: Vec::new(),
            });
        }
    }
    if rows.is_empty() {
        rows.push(TrackRow {
            label: "Active Track".into(),
            color: tokens::ON_SURFACE_VARIANT,
            keys: Vec::new(),
            is_event: false,
            event_labels: Vec::new(),
            is_parent_switch: false,
            ps_times: Vec::new(),
        });
    }

    // Compact Dope Sheet selection action bar when keys are selected or copied
    if !s5.selected_keys.is_empty() || !s5.clipboard.is_empty() {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!(
                    "Dope Sheet: {} key(s) selected",
                    s5.selected_keys.len()
                ))
                .size(10.0)
                .color(tokens::PRIMARY),
            );
            if !s5.selected_keys.is_empty() {
                if ui.small_button("Copy").clicked() {
                    if let Some(clip) = active_clip {
                        s5.clipboard = copy_animation_clip_keys(clip, &s5.selected_keys);
                    }
                }
                if ui.small_button("Del Sel").clicked() {
                    if let Some(clip) = active_clip {
                        if let Some(updated) = delete_animation_clip_keys(clip, &s5.selected_keys) {
                            actions.pending_cmds.push(Command::ReplaceAnimationClip {
                                clip_index: rig.active_animation,
                                clip: updated,
                                activate: true,
                            });
                            s5.selected_keys.clear();
                        }
                    }
                }
                if ui.small_button("Clear Sel").clicked() {
                    s5.selected_keys.clear();
                }
            }
            if !s5.clipboard.is_empty()
                && ui
                    .small_button(format!(
                        "Paste {} @ {cur_time:.2}s",
                        s5.clipboard.total_count()
                    ))
                    .clicked()
            {
                if let Some(clip) = active_clip {
                    if let Some(updated) = paste_animation_clip_keys(clip, &s5.clipboard, cur_time)
                    {
                        actions.pending_cmds.push(Command::ReplaceAnimationClip {
                            clip_index: rig.active_animation,
                            clip: updated,
                            activate: true,
                        });
                    }
                }
            }
        });
    }

    let gutter_w = 132.0;
    let ruler_h = 20.0;
    let nle_h = 22.0;
    let row_h = 18.0;
    let visible_rows = rows.len().clamp(2, 5);
    let total_h = ruler_h + nle_h + visible_rows as f32 * row_h + 6.0;

    let desired = egui::vec2(ui.available_width().max(260.0), total_h);
    let (rect, response) = ui.allocate_exact_size(desired, egui::Sense::click_and_drag());
    let track_left = rect.left() + gutter_w + 8.0;
    let track_right = (rect.right() - 10.0).max(track_left + 1.0);
    let track_w = track_right - track_left;

    let ruler_y = rect.top() + ruler_h;
    let nle_bottom = ruler_y + nle_h;

    let pointer_pos = response.interact_pointer_pos();
    let shift_held = ui.input(|i| i.modifiers.shift);

    // Hit-test NLE clip blocks, right trim handle, and multi-track keyframe markers.
    let mut hit_key: Option<DopeKeyRef> = None;
    let mut hit_nle_layer: Option<(usize, bool)> = None; // (layer_idx, clicked_badge)
    let mut hit_trim_edge = false;

    if let Some(pos) = pointer_pos {
        if pos.x >= track_left - 6.0 && pos.y >= ruler_y && pos.y <= nle_bottom {
            // Check right trim handle of base clip
            if (pos.x - track_right).abs() <= 7.0 {
                hit_trim_edge = true;
            } else {
                // Check NLE ClipLayer blocks
                for (li, layer) in rig.clip_layers.iter().enumerate().rev() {
                    let layer_dur = rig
                        .animations
                        .get(layer.clip_index)
                        .map(|c| c.duration_secs.max(0.05))
                        .unwrap_or(duration);
                    let x0 = track_left + (layer.time_offset / duration).clamp(0.0, 0.95) * track_w;
                    let x1 = track_left
                        + ((layer.time_offset + layer_dur) / duration).clamp(0.05, 1.0) * track_w;
                    if pos.x >= x0 && pos.x <= x1.max(x0 + 28.0) {
                        let on_badge = pos.x <= x0 + 28.0;
                        hit_nle_layer = Some((li, on_badge));
                        break;
                    }
                }
            }
        } else if pos.x >= track_left - 6.0 && pos.y > nle_bottom {
            let row_idx = ((pos.y - nle_bottom) / row_h).floor() as usize;
            if let Some(row) = rows.get(row_idx) {
                for (kt, kref) in &row.keys {
                    let kx = track_left + (*kt / duration).clamp(0.0, 1.0) * track_w;
                    if (pos.x - kx).abs() <= 7.0 {
                        hit_key = Some(kref.clone());
                        break;
                    }
                }
            }
        }
    }

    // Handle click / drag interactions across Ruler, NLE blocks, and Dope Sheet keys.
    if response.clicked() {
        if let Some((li, on_badge)) = hit_nle_layer {
            if on_badge {
                let mut next_layers = rig.clip_layers.clone();
                if let Some(l) = next_layers.get_mut(li) {
                    l.blend_mode = match l.blend_mode {
                        ClipLayerBlendMode::Override => ClipLayerBlendMode::Additive,
                        ClipLayerBlendMode::Additive => ClipLayerBlendMode::Override,
                    };
                    actions.pending_cmds.push(Command::SetClipLayers {
                        layers: next_layers,
                    });
                }
            }
        } else if let Some(kref) = hit_key.clone() {
            if shift_held {
                if let Some(pos) = s5.selected_keys.iter().position(|k| k.approx_eq(&kref)) {
                    s5.selected_keys.remove(pos);
                } else {
                    s5.selected_keys.push(kref);
                }
            } else {
                s5.selected_keys = vec![kref];
            }
        } else if let Some(pos) = pointer_pos {
            if pos.x >= track_left - 4.0 {
                let t = scrub_x_to_time(pos.x, track_left, track_w, duration);
                actions.pending_scrub = Some((t, true, false, false));
            }
        }
    }

    if response.drag_started() {
        if hit_trim_edge {
            s5.drag_trim_active = true;
        } else if let Some((li, _)) = hit_nle_layer {
            if let (Some(layer), Some(pos)) = (rig.clip_layers.get(li), pointer_pos) {
                s5.drag_layer_idx = Some(li);
                s5.drag_layer_orig_offset = layer.time_offset;
                s5.drag_layer_start_time = scrub_x_to_time(pos.x, track_left, track_w, duration);
            }
        } else if let Some(kref) = hit_key {
            if !s5.selected_keys.iter().any(|k| k.approx_eq(&kref)) {
                if shift_held {
                    s5.selected_keys.push(kref.clone());
                } else {
                    s5.selected_keys = vec![kref.clone()];
                }
            }
            if let Some(pos) = pointer_pos {
                s5.drag_key_anchor_time =
                    Some(scrub_x_to_time(pos.x, track_left, track_w, duration));
                s5.drag_key_delta_secs = 0.0;
            }
        }
    }

    if response.dragged() {
        if s5.drag_trim_active {
            if let Some(pos) = pointer_pos {
                let next_dur =
                    (((pos.x - track_left) / track_w.max(1.0)) * duration).clamp(0.1, 600.0);
                actions.pending_dur_edit =
                    Some((rig.active_animation, next_dur, true, true, false));
            }
        } else if let (Some(li), Some(pos)) = (s5.drag_layer_idx, pointer_pos) {
            if let Some(layer) = rig.clip_layers.get(li) {
                let now_t = scrub_x_to_time(pos.x, track_left, track_w, duration);
                let next_off = (s5.drag_layer_orig_offset + (now_t - s5.drag_layer_start_time))
                    .clamp(-60.0, 60.0);
                actions.pending_layer_edit = Some((li, layer.weight, next_off, true, true, false));
            }
        } else if let (Some(anchor_t), Some(pos)) = (s5.drag_key_anchor_time, pointer_pos) {
            let now_t = scrub_x_to_time(pos.x, track_left, track_w, duration);
            s5.drag_key_delta_secs = now_t - anchor_t;
        } else if let Some(pos) = pointer_pos {
            let t = scrub_x_to_time(pos.x, track_left, track_w, duration);
            actions.pending_scrub = Some((t, true, true, false));
        }
    }

    if response.drag_stopped() {
        if s5.drag_trim_active {
            s5.drag_trim_active = false;
            actions.pending_dur_edit = Some((rig.active_animation, duration, false, false, true));
        } else if let Some(li) = s5.drag_layer_idx.take() {
            if let Some(layer) = rig.clip_layers.get(li) {
                actions.pending_layer_edit =
                    Some((li, layer.weight, layer.time_offset, false, false, true));
            }
        } else if s5.drag_key_anchor_time.take().is_some() {
            let dt = s5.drag_key_delta_secs;
            s5.drag_key_delta_secs = 0.0;
            if let Some(clip) = active_clip {
                if let Some((updated, next_sel)) =
                    retime_animation_clip_keys(clip, &s5.selected_keys, dt)
                {
                    s5.selected_keys = next_sel;
                    actions.pending_cmds.push(Command::ReplaceAnimationClip {
                        clip_index: rig.active_animation,
                        clip: updated,
                        activate: true,
                    });
                }
            }
        } else {
            let target_time = pointer_pos
                .map(|pos| scrub_x_to_time(pos.x, track_left, track_w, duration))
                .unwrap_or(rig.playback_time);
            actions.pending_scrub = Some((target_time, false, false, true));
        }
    }

    // Paint Multi-Track Dope Sheet & NLE Clip Blocks
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, CornerRadius::same(4), tokens::SURFACE_LOW);
    painter.rect_stroke(
        rect,
        CornerRadius::same(4),
        Stroke::new(1.0_f32, tokens::OUTLINE_VARIANT),
        egui::StrokeKind::Inside,
    );

    // Left track gutter background + separator
    let gutter_rect =
        egui::Rect::from_min_max(rect.min, egui::pos2(rect.left() + gutter_w, rect.bottom()));
    painter.rect_filled(gutter_rect, CornerRadius::ZERO, tokens::SURFACE_CONTAINER);
    painter.line_segment(
        [
            egui::pos2(rect.left() + gutter_w, rect.top()),
            egui::pos2(rect.left() + gutter_w, rect.bottom()),
        ],
        Stroke::new(1.0_f32, tokens::OUTLINE_VARIANT),
    );
    painter.text(
        egui::pos2(rect.left() + 6.0, rect.top() + 4.0),
        egui::Align2::LEFT_TOP,
        "TRACKS (NLE)",
        egui::FontId::monospace(9.0),
        tokens::ON_SURFACE_VARIANT,
    );

    // Ruler & NLE horizontal dividers
    painter.line_segment(
        [
            egui::pos2(rect.left(), ruler_y),
            egui::pos2(rect.right(), ruler_y),
        ],
        Stroke::new(1.0_f32, tokens::OUTLINE_VARIANT),
    );
    painter.line_segment(
        [
            egui::pos2(rect.left(), nle_bottom),
            egui::pos2(rect.right(), nle_bottom),
        ],
        Stroke::new(1.0_f32, tokens::OUTLINE_VARIANT),
    );

    // Minor frame ticks
    let total_frames = time_to_frame(duration, prefs.fps).max(1);
    let frame_tick_stride = (total_frames / 60).max(1);
    for f in (0..=total_frames).step_by(frame_tick_stride as usize) {
        let frac = (f as f32 / total_frames as f32).clamp(0.0, 1.0);
        let x = track_left + frac * track_w;
        painter.line_segment(
            [egui::pos2(x, ruler_y - 4.0), egui::pos2(x, ruler_y)],
            Stroke::new(1.0_f32, tokens::OUTLINE_VARIANT),
        );
    }

    // Major time ticks + labels
    let step = nice_tick_step(duration);
    let mut t = 0.0f32;
    while t <= duration + 1e-4 {
        let frac = (t / duration).clamp(0.0, 1.0);
        let x = track_left + frac * track_w;
        painter.line_segment(
            [
                egui::pos2(x, ruler_y - 9.0),
                egui::pos2(x, rect.bottom() - 2.0),
            ],
            Stroke::new(1.0_f32, tokens::SURFACE_HIGH),
        );
        painter.text(
            egui::pos2(x + 2.0, rect.top() + 3.0),
            egui::Align2::LEFT_TOP,
            format!("{t:.2}s"),
            egui::FontId::monospace(9.5),
            tokens::ON_SURFACE_VARIANT,
        );
        t += step;
    }

    // NLE Clip Blocks lane: Base clip block + ClipLayer blocks
    painter.text(
        egui::pos2(rect.left() + 6.0, ruler_y + 5.0),
        egui::Align2::LEFT_TOP,
        "NLE Clips",
        egui::FontId::proportional(10.0),
        tokens::PRIMARY,
    );
    if let Some(clip) = active_clip {
        let base_rect = egui::Rect::from_min_max(
            egui::pos2(track_left, ruler_y + 2.0),
            egui::pos2(track_right, nle_bottom - 2.0),
        );
        painter.rect_filled(
            base_rect,
            CornerRadius::same(3),
            Color32::from_rgba_unmultiplied(46, 118, 152, 130),
        );
        painter.rect_stroke(
            base_rect,
            CornerRadius::same(3),
            Stroke::new(1.0_f32, Color32::from_rgb(76, 178, 218)),
            egui::StrokeKind::Inside,
        );
        painter.text(
            egui::pos2(base_rect.left() + 5.0, base_rect.top() + 3.0),
            egui::Align2::LEFT_TOP,
            format!("{} ({:.2}s)", clip.name, clip.duration_secs),
            egui::FontId::proportional(9.5),
            Color32::WHITE,
        );
        // Trim right handle bar
        let trim_rect = egui::Rect::from_min_max(
            egui::pos2(track_right - 4.0, ruler_y + 3.0),
            egui::pos2(track_right, nle_bottom - 3.0),
        );
        painter.rect_filled(trim_rect, CornerRadius::same(1), tokens::PRIMARY);
    }
    for (li, layer) in rig.clip_layers.iter().enumerate() {
        let lname = rig
            .animations
            .get(layer.clip_index)
            .map(|c| c.name.as_str())
            .unwrap_or("Layer");
        let layer_dur = rig
            .animations
            .get(layer.clip_index)
            .map(|c| c.duration_secs.max(0.05))
            .unwrap_or(duration);
        let x0 = track_left + (layer.time_offset / duration).clamp(0.0, 0.92) * track_w;
        let x1 = (track_left
            + ((layer.time_offset + layer_dur) / duration).clamp(0.08, 1.0) * track_w)
            .max(x0 + 44.0)
            .min(track_right);
        let block_rect = egui::Rect::from_min_max(
            egui::pos2(x0, ruler_y + 3.0 + (li % 2) as f32 * 2.0),
            egui::pos2(x1, nle_bottom - 2.0),
        );
        let (fill, stroke, badge) = match layer.blend_mode {
            ClipLayerBlendMode::Override => (
                Color32::from_rgba_unmultiplied(44, 152, 168, 195),
                Color32::from_rgb(90, 220, 235),
                "OVR",
            ),
            ClipLayerBlendMode::Additive => (
                Color32::from_rgba_unmultiplied(166, 102, 206, 195),
                Color32::from_rgb(225, 168, 255),
                "ADD",
            ),
        };
        painter.rect_filled(block_rect, CornerRadius::same(3), fill);
        painter.rect_stroke(
            block_rect,
            CornerRadius::same(3),
            Stroke::new(1.0_f32, stroke),
            egui::StrokeKind::Inside,
        );
        painter.text(
            egui::pos2(block_rect.left() + 4.0, block_rect.top() + 2.0),
            egui::Align2::LEFT_TOP,
            format!("[{badge}] {lname} {:.0}%", layer.weight * 100.0),
            egui::FontId::monospace(8.5),
            Color32::WHITE,
        );
    }

    // Paint multi-track Dope Sheet rows
    for (idx, row) in rows.iter().take(visible_rows).enumerate() {
        let y0 = nle_bottom + idx as f32 * row_h;
        let y_mid = y0 + row_h * 0.5;
        if idx % 2 == 1 {
            painter.rect_filled(
                egui::Rect::from_min_max(
                    egui::pos2(rect.left() + gutter_w + 1.0, y0),
                    egui::pos2(rect.right(), y0 + row_h),
                ),
                CornerRadius::ZERO,
                Color32::from_rgba_unmultiplied(255, 255, 255, 7),
            );
        }
        painter.line_segment(
            [
                egui::pos2(rect.left(), y0 + row_h),
                egui::pos2(rect.right(), y0 + row_h),
            ],
            Stroke::new(0.5_f32, tokens::SURFACE_HIGH),
        );
        let short_lbl: String = row.label.chars().take(18).collect();
        painter.text(
            egui::pos2(rect.left() + 6.0, y_mid),
            egui::Align2::LEFT_CENTER,
            short_lbl,
            egui::FontId::proportional(9.5),
            row.color,
        );

        for (kt, kref) in &row.keys {
            let is_sel = s5.selected_keys.iter().any(|k| k.approx_eq(kref));
            let display_t = if is_sel && s5.drag_key_anchor_time.is_some() {
                (*kt + s5.drag_key_delta_secs).clamp(0.0, duration)
            } else {
                *kt
            };
            let x = track_left + (display_t / duration).clamp(0.0, 1.0) * track_w;
            let active = is_sel || (cur_time - display_t).abs() <= 0.025;
            let fill = if is_sel {
                Color32::from_rgb(255, 232, 92)
            } else if active {
                tokens::PRIMARY
            } else {
                row.color
            };
            match kref {
                DopeKeyRef::NodeTransform { .. } => {
                    let s = if active { 6.5 } else { 5.2 };
                    painter.rect_filled(
                        egui::Rect::from_center_size(egui::pos2(x, y_mid), egui::vec2(s, s)),
                        CornerRadius::same(1),
                        fill,
                    );
                }
                DopeKeyRef::Visibility { .. } => {
                    painter.circle_filled(
                        egui::pos2(x, y_mid),
                        if active { 4.2 } else { 3.3 },
                        fill,
                    );
                }
                _ => {
                    let r = if active { 5.2 } else { 4.0 };
                    let diamond = vec![
                        egui::pos2(x, y_mid - r),
                        egui::pos2(x + r, y_mid),
                        egui::pos2(x, y_mid + r),
                        egui::pos2(x - r, y_mid),
                    ];
                    painter.add(egui::Shape::convex_polygon(
                        diamond,
                        fill,
                        Stroke::new(0.8_f32, tokens::SURFACE_LOW),
                    ));
                }
            }
        }

        if row.is_parent_switch {
            for pt in &row.ps_times {
                let x = track_left + (*pt / duration).clamp(0.0, 1.0) * track_w;
                let tri = vec![
                    egui::pos2(x, y_mid - 4.5),
                    egui::pos2(x + 4.0, y_mid + 3.5),
                    egui::pos2(x - 4.0, y_mid + 3.5),
                ];
                painter.add(egui::Shape::convex_polygon(tri, row.color, Stroke::NONE));
            }
        }

        if row.is_event {
            for (et, ename) in &row.event_labels {
                let x = track_left + (*et / duration).clamp(0.0, 1.0) * track_w;
                painter.line_segment(
                    [egui::pos2(x, y0 + 2.0), egui::pos2(x, y0 + row_h - 2.0)],
                    Stroke::new(1.5_f32, row.color),
                );
                painter.text(
                    egui::pos2(x + 3.0, y_mid),
                    egui::Align2::LEFT_CENTER,
                    ename,
                    egui::FontId::proportional(9.0),
                    row.color,
                );
            }
        }
    }

    // Playhead vertical line + handle
    let play_frac = (cur_time / duration).clamp(0.0, 1.0);
    let play_x = track_left + play_frac * track_w;
    painter.line_segment(
        [
            egui::pos2(play_x, rect.top()),
            egui::pos2(play_x, rect.bottom()),
        ],
        Stroke::new(2.0_f32, tokens::PRIMARY),
    );
    let handle = vec![
        egui::pos2(play_x - 5.0, rect.top()),
        egui::pos2(play_x + 5.0, rect.top()),
        egui::pos2(play_x, rect.top() + 7.0),
    ];
    painter.add(egui::Shape::convex_polygon(
        handle,
        tokens::PRIMARY,
        Stroke::NONE,
    ));
}

fn dispatch_timeline_actions(
    ctx: &egui::Context,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    s5: &TimelineS5State,
    actions: TimelineFrameActions,
) {
    if let Some((target_time, changed, dragged, stopped)) = actions.pending_scrub {
        super::commit_debounced_command(
            ctx,
            egui::Id::new("timeline_playhead_scrub_debounce"),
            history,
            scene,
            changed,
            dragged,
            stopped,
            |_| None,
            Command::SetAnimationPlaybackTime {
                clip_index: None,
                time_secs: target_time.max(0.0),
                playing: Some(false),
            },
        );
    }

    if let Some(jt) = actions.jump_to_time {
        super::exec_history(
            ctx,
            history,
            scene,
            Command::SetAnimationPlaybackTime {
                clip_index: None,
                time_secs: jt.max(0.0),
                playing: Some(false),
            },
        );
    }

    if let Some((clip_index, dur, changed, dragged, stopped)) = actions.pending_dur_edit {
        super::commit_debounced_command(
            ctx,
            egui::Id::new(("timeline_clip_dur_debounce", clip_index)),
            history,
            scene,
            changed,
            dragged,
            stopped,
            |s| {
                s.character_rig
                    .as_ref()
                    .and_then(|r| r.animations.get(clip_index))
                    .map(|c| Command::UpdateAnimationClipMeta {
                        clip_index,
                        name: None,
                        duration_secs: Some(c.duration_secs),
                    })
            },
            Command::UpdateAnimationClipMeta {
                clip_index,
                name: None,
                duration_secs: Some(dur.clamp(0.05, 600.0)),
            },
        );
    }

    if let Some((layer_idx, weight, time_offset, changed, dragged, stopped)) =
        actions.pending_layer_edit
    {
        if let Some(mut next_layers) = scene.character_rig.as_ref().map(|r| r.clip_layers.clone()) {
            if let Some(target) = next_layers.get_mut(layer_idx) {
                target.weight = weight;
                target.time_offset = time_offset;
                super::commit_debounced_command(
                    ctx,
                    egui::Id::new(("s5_tl_layer_edit_debounce", layer_idx)),
                    history,
                    scene,
                    changed,
                    dragged,
                    stopped,
                    |s| {
                        s.character_rig.as_ref().map(|r| Command::SetClipLayers {
                            layers: r.clip_layers.clone(),
                        })
                    },
                    Command::SetClipLayers {
                        layers: next_layers,
                    },
                );
            }
        }
    }

    if actions.request_bake_layers {
        if let Some(rig) = scene.character_rig.as_ref() {
            let bounds = SkinnedBoundsCache::from_scene(scene, rig);
            let floor_opt = s5
                .bake_layers_use_floor
                .then_some(safe_f32(s5.bake_layers_floor_y, 0.0));
            let dur_opt = s5
                .bake_layers_use_dur
                .then_some(safe_f32(s5.bake_layers_dur, 2.0).clamp(0.05, 600.0));
            match rig.bake_clip_layers_with_bounds(
                s5.bake_layers_name.trim().to_string(),
                safe_f32(s5.bake_layers_fps, 24.0).clamp(1.0, 120.0),
                dur_opt,
                floor_opt,
                bounds.as_ref(),
            ) {
                Some(baked) => {
                    let mut cmds = vec![Command::UpsertAnimationClip {
                        clip: baked,
                        activate: s5.bake_layers_activate,
                    }];
                    if s5.bake_layers_clear {
                        cmds.push(Command::SetClipLayers { layers: Vec::new() });
                    }
                    let cmd = if cmds.len() == 1 {
                        cmds.remove(0)
                    } else {
                        Command::Transaction(cmds)
                    };
                    super::exec_history(ctx, history, scene, cmd);
                }
                None => super::push_ui_error(ctx, "Rig has no animations to bake."),
            }
        }
    }

    if actions.request_clamp_clip {
        let mut surface_ids: Vec<NodeId> = s5.floor_surface_node.into_iter().collect();
        for id in &s5.floor_extra_surfaces {
            if !surface_ids.contains(id) {
                surface_ids.push(*id);
            }
        }
        let surface = if !surface_ids.is_empty() {
            match SurfaceTarget::from_scene_nodes(scene, &surface_ids) {
                Some(s) => Some(s),
                None => {
                    super::push_ui_error(
                        ctx,
                        "Selected surface node has no mesh faces or voxels to ground against.",
                    );
                    return;
                }
            }
        } else {
            None
        };
        let has_surface = surface.is_some();
        let options = GroundingOptions {
            solve_foot_ik: has_surface && s5.floor_foot_ik,
            align_foot_normal: has_surface && s5.floor_align_normal,
            pelvis_tilt: has_surface && s5.floor_pelvis_tilt,
            step_up_clearance: safe_f32(s5.floor_clearance, 1.0).clamp(0.05, 20.0),
            footprint_half_length: safe_f32(s5.floor_footprint, 0.08).clamp(0.0, 1.0),
            contact_chains: s5.floor_contact_chains.clone(),
        };
        let target_clip_idx = scene.character_rig.as_ref().map(|r| r.active_animation);
        let baked_opt = scene.character_rig.as_ref().and_then(|rig| {
            let bounds = SkinnedBoundsCache::from_scene_excluding_many(scene, rig, &surface_ids);
            rig.clamp_clip_to_surface_with(ClipGroundingRequest {
                clip_index: rig.active_animation,
                bone_prefix: s5.floor_prefix.trim(),
                fallback_floor_y: safe_f32(s5.floor_y, 0.0),
                fps: safe_f32(s5.floor_fps, 24.0).clamp(1.0, 120.0),
                bounds: bounds.as_ref(),
                surface: surface.as_ref(),
                options: &options,
            })
        });
        match (target_clip_idx, baked_opt) {
            (Some(clip_index), Some(clamped)) => {
                super::exec_history(
                    ctx,
                    history,
                    scene,
                    Command::ReplaceAnimationClip {
                        clip_index,
                        clip: clamped,
                        activate: false,
                    },
                );
            }
            _ => super::push_ui_error(
                ctx,
                "Unable to clamp clip to floor (verify bone prefix and active clip).",
            ),
        }
    }

    for cmd in actions.pending_cmds {
        super::exec_history(ctx, history, scene, cmd);
    }
}

fn show_character_timeline(
    ctx: &egui::Context,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    live_camera: Option<&tessel_render::OrbitCamera>,
) {
    let frame = Frame::NONE
        .fill(tokens::SURFACE_CONTAINER)
        .inner_margin(Margin::symmetric(12, 6))
        .stroke(Stroke::new(1.0_f32, tokens::OUTLINE_VARIANT));

    if scene.character_rig.is_none()
        && !scene.scene_animation.has_clips()
        && scene.scoped_rigs.is_empty()
        && scene.master_sequencer.tracks.is_empty()
    {
        let mut pending_cmds: Vec<Command> = Vec::new();
        egui::TopBottomPanel::bottom("tessel_character_timeline")
            .exact_height(44.0)
            .frame(frame)
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.label(
                        RichText::new("Scene & Character Timeline")
                            .strong()
                            .size(11.5)
                            .color(tokens::ON_SURFACE),
                    );
                    ui.separator();
                    ui.label(
                        RichText::new(
                            "Apply a character skeleton or create a standalone Scene Clip (no rig required):",
                        )
                        .size(11.0)
                        .color(tokens::ON_SURFACE_VARIANT),
                    );
                    if ui.button("Apply Humanoid (19)").clicked() {
                        pending_cmds.push(Command::ApplyHumanoidRig);
                    }
                    if ui.button("Apply Biped (7)").clicked() {
                        pending_cmds.push(Command::ApplyBipedRig);
                    }
                    if ui
                        .button("+ Scene Clip (No Rig)")
                        .on_hover_text(
                            "Create a standalone SceneClip on SceneState (node transform, visibility, morph, camera, events — zero bones)",
                        )
                        .clicked()
                    {
                        pending_cmds.push(Command::AddSceneClip {
                            name: "SceneAnim".into(),
                            duration_secs: 2.0,
                            activate: true,
                        });
                    }
                });
            });
        for cmd in pending_cmds {
            super::exec_history(ctx, history, scene, cmd);
        }
        return;
    }

    if (!scene.scoped_rigs.is_empty() || !scene.master_sequencer.tracks.is_empty())
        && scene.character_rig.is_none()
        && !scene.scene_animation.has_clips()
    {
        let mut pending_seq_cmd: Option<Command> = None;
        egui::TopBottomPanel::bottom("tessel_master_sequencer_bar")
            .exact_height(40.0)
            .frame(frame)
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "Master Sequencer ({} rigs, {} tracks)",
                            scene.scoped_rigs.len(),
                            scene.master_sequencer.tracks.len()
                        ))
                        .strong()
                        .size(11.5)
                        .color(tokens::ON_SURFACE),
                    );
                    ui.separator();
                    let playing = scene.master_sequencer.playing;
                    let (icon, tip) = if playing {
                        (ToolIcon::Pause, "Pause Master Sequencer")
                    } else {
                        (ToolIcon::Play, "Play Master Sequencer")
                    };
                    if icons::hud_icon_button(ui, icon, tip, playing) {
                        pending_seq_cmd = Some(Command::SetMasterSequencerPlayback {
                            time_secs: None,
                            playing: Some(!playing),
                            duration_secs: None,
                            looping: None,
                        });
                    }
                    if icons::hud_icon_button(
                        ui,
                        ToolIcon::Stop,
                        "Rewind Master Sequencer (0.00s)",
                        false,
                    ) {
                        pending_seq_cmd = Some(Command::SetMasterSequencerPlayback {
                            time_secs: Some(0.0),
                            playing: Some(false),
                            duration_secs: None,
                            looping: None,
                        });
                    }
                    let dur = scene.master_sequencer.duration_secs.max(0.05);
                    let mut t = scene.master_sequencer.playback_time;
                    if ui
                        .add(egui::Slider::new(&mut t, 0.0..=dur).suffix(" s"))
                        .changed()
                    {
                        pending_seq_cmd = Some(Command::SetMasterSequencerPlayback {
                            time_secs: Some(t),
                            playing: None,
                            duration_secs: None,
                            looping: None,
                        });
                    }
                });
            });
        if let Some(cmd) = pending_seq_cmd {
            super::exec_history(ctx, history, scene, cmd);
        }
        return;
    }

    let prefs_id = egui::Id::new("tessel_timeline_prefs");
    let mut prefs = ctx.data_mut(|d| {
        d.get_temp::<TimelineViewPrefs>(prefs_id)
            .unwrap_or_default()
    });

    let s5_id = egui::Id::new(("tessel_timeline_s5_state", scene.scene_uid()));
    let mut s5 = ctx
        .data(|d| d.get_temp::<TimelineS5State>(s5_id))
        .unwrap_or_default();

    // Auto-select SceneClips tab when there is no CharacterRig or user explicitly selected it
    if scene.character_rig.is_none() {
        s5.source_tab = TimelineSourceTab::SceneClips;
    } else if !scene.scene_animation.has_clips() && s5.source_tab == TimelineSourceTab::SceneClips {
        // Allow staying on SceneClips if user just switched, or default to CharacterRig if empty & mode is Character
    }

    if s5.source_tab == TimelineSourceTab::SceneClips {
        show_standalone_scene_timeline(
            ctx,
            scene,
            history,
            frame,
            &mut prefs,
            &mut s5,
            live_camera,
        );
        ctx.data_mut(|d| {
            d.insert_temp(prefs_id, prefs);
            d.insert_temp(s5_id, s5);
        });
        return;
    }

    let mut actions = TimelineFrameActions::default();
    let bezier_extra = if s5.bone_interp == InterpChoice::CubicBezier {
        64.0
    } else {
        0.0
    };
    let sel_bar_extra = if !s5.selected_keys.is_empty() || !s5.clipboard.is_empty() {
        22.0
    } else {
        0.0
    };
    let panel_height =
        if s5.open_tab.is_some() { 324.0 } else { 196.0 } + bezier_extra + sel_bar_extra;

    egui::TopBottomPanel::bottom("tessel_character_timeline")
        .exact_height(panel_height)
        .frame(frame)
        .show(ctx, |ui| {
            let selected_bone = scene.selected_bone;
            let selected_node = scene.selected_node;

            if let Some(rig) = scene.character_rig.as_ref() {
                show_timeline_row1(
                    ui,
                    rig,
                    selected_bone,
                    selected_node,
                    &mut prefs,
                    &mut s5,
                    &mut actions,
                );
                if s5.bone_interp == InterpChoice::CubicBezier {
                    ui.horizontal(|ui| {
                        ui.label(
                            RichText::new("Bone Bezier:")
                                .size(10.0)
                                .color(tokens::ON_SURFACE_VARIANT),
                        );
                        ui.add(
                            egui::DragValue::new(&mut s5.bone_bezier[0])
                                .speed(0.02)
                                .range(0.0..=1.0)
                                .prefix("x1 "),
                        );
                        ui.add(
                            egui::DragValue::new(&mut s5.bone_bezier[1])
                                .speed(0.02)
                                .range(-1.0..=2.0)
                                .prefix("y1 "),
                        );
                        ui.add(
                            egui::DragValue::new(&mut s5.bone_bezier[2])
                                .speed(0.02)
                                .range(0.0..=1.0)
                                .prefix("x2 "),
                        );
                        ui.add(
                            egui::DragValue::new(&mut s5.bone_bezier[3])
                                .speed(0.02)
                                .range(-1.0..=2.0)
                                .prefix("y2 "),
                        );
                        ui.separator();
                        show_mini_bezier_curve_editor(ui, "bone_mini_bezier", &mut s5.bone_bezier);
                    });
                }
                show_timeline_row1b(ui, rig, &mut prefs, &mut s5, &mut actions);
                show_timeline_drawer(ui, scene, rig, &mut s5, &mut actions);
                ui.add_space(4.0);
                show_timeline_canvas(ui, scene, rig, selected_bone, prefs, &mut s5, &mut actions);
            }
        });

    dispatch_timeline_actions(ctx, scene, history, &s5, actions);

    ctx.data_mut(|d| {
        d.insert_temp(prefs_id, prefs);
        d.insert_temp(s5_id, s5);
    });
}

fn show_standalone_scene_timeline(
    ctx: &egui::Context,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    frame: Frame,
    prefs: &mut TimelineViewPrefs,
    s5: &mut TimelineS5State,
    live_camera: Option<&tessel_render::OrbitCamera>,
) {
    if let Some(cam) = live_camera {
        s5.scene_cam_target = cam.target.to_array();
        s5.scene_cam_yaw_deg = cam.yaw.to_degrees();
        s5.scene_cam_pitch_deg = cam.pitch.to_degrees();
        s5.scene_cam_distance = cam.distance;
    }
    let mut pending_cmds: Vec<Command> = Vec::new();
    let mut pending_scrub: Option<(f32, bool, bool, bool)> = None;
    let mut pending_duration: Option<(f32, bool, bool, bool)> = None;
    let active_idx = scene.scene_animation.active_clip;
    let clip_opt = scene.scene_animation.clips.get(active_idx).cloned();
    let duration = clip_opt
        .as_ref()
        .map(|c| c.duration_secs.max(0.05))
        .unwrap_or(2.0);
    let cur_time = scene.scene_animation.active_clip_time();
    let playing = scene.scene_animation.playing;

    egui::TopBottomPanel::bottom("tessel_character_timeline")
        .exact_height(198.0)
        .frame(frame)
        .show(ctx, |ui| {
            // Top bar: source switcher + playback + clip selector + quick key buttons
            ui.horizontal(|ui| {
                if scene.character_rig.is_some() {
                    if ui
                        .selectable_label(false, RichText::new("Rig").size(10.5))
                        .clicked()
                    {
                        s5.source_tab = TimelineSourceTab::CharacterRig;
                    }
                    let _ = ui.selectable_label(true, RichText::new("Scene").strong().size(10.5));
                    ui.separator();
                } else {
                    ui.label(
                        RichText::new("Scene Timeline (No Rig)")
                            .strong()
                            .size(11.0)
                            .color(tokens::PRIMARY),
                    );
                    ui.separator();
                }

                let (play_icon, play_tip) = if playing {
                    (ToolIcon::Pause, "Pause Scene Clip")
                } else {
                    (ToolIcon::Play, "Play Scene Clip")
                };
                ui.add_enabled_ui(clip_opt.is_some(), |ui| {
                    if icons::hud_icon_button(ui, play_icon, play_tip, playing) {
                        pending_cmds.push(Command::SetScenePlayback {
                            time_secs: scene.scene_animation.playback_time,
                            playing: Some(!playing),
                        });
                    }
                });
                if icons::hud_icon_button(ui, ToolIcon::Stop, "Stop & Rewind", false) {
                    pending_cmds.push(Command::SetScenePlayback {
                        time_secs: 0.0,
                        playing: Some(false),
                    });
                }

                let active_label = clip_opt
                    .as_ref()
                    .map(|c| c.name.as_str())
                    .unwrap_or("No Scene Clip");
                egui::ComboBox::from_id_salt("dp5_scene_clip_combo")
                    .width(105.0)
                    .selected_text(active_label)
                    .show_ui(ui, |ui| {
                        for (idx, c) in scene.scene_animation.clips.iter().enumerate() {
                            if ui.selectable_label(idx == active_idx, &c.name).clicked()
                                && idx != active_idx
                            {
                                pending_cmds.push(Command::SetActiveSceneClip { clip_index: idx });
                            }
                        }
                    });
                if ui.small_button("+ Clip").clicked() {
                    let next_n = format!("SceneAnim {}", scene.scene_animation.clips.len() + 1);
                    pending_cmds.push(Command::AddSceneClip {
                        name: next_n,
                        duration_secs: 2.0,
                        activate: true,
                    });
                }
                if let Some(clip) = &clip_opt {
                    if ui.small_button("- Clip").clicked() {
                        pending_cmds.push(Command::RemoveSceneClip {
                            clip_index: active_idx,
                        });
                    }
                    let mut dur = clip.duration_secs;
                    let dur_resp = ui.add(
                        egui::DragValue::new(&mut dur)
                            .speed(0.05)
                            .range(0.05..=600.0)
                            .suffix("s"),
                    );
                    if dur_resp.changed() || dur_resp.drag_stopped() {
                        pending_duration = Some((
                            dur,
                            dur_resp.changed(),
                            dur_resp.dragged(),
                            dur_resp.drag_stopped(),
                        ));
                    }
                    let mut looping = clip.looping;
                    if ui.checkbox(&mut looping, "Loop").changed() {
                        pending_cmds.push(Command::UpdateSceneClipMeta {
                            clip_index: active_idx,
                            name: None,
                            duration_secs: None,
                            looping: Some(looping),
                            stepped_fps: None,
                        });
                    }
                }
                ui.label(
                    RichText::new(format!(
                        "{cur_time:.2}s / {duration:.2}s (f{})",
                        time_to_frame(cur_time, prefs.fps)
                    ))
                    .monospace()
                    .size(10.5)
                    .color(tokens::ON_SURFACE_VARIANT),
                );
            });

            // Quick track authoring row for SceneClip (Node TRS, Visibility, Camera, Event)
            if clip_opt.is_some() {
                ui.horizontal(|ui| {
                    if let Some(sel_nid) = scene.selected_node {
                        if ui.small_button("+ Node Key").clicked() {
                            let kf = scene
                                .effective_node_transform_override(sel_nid)
                                .map(|mut cur| {
                                    cur.time_secs = cur_time;
                                    cur
                                })
                                .unwrap_or(Keyframe {
                                    time_secs: cur_time,
                                    translation: Vec3::ZERO,
                                    rotation: Quat::IDENTITY,
                                    scale: Vec3::ONE,
                                    interpolation: s5.bone_interp.to_core(s5.bone_bezier),
                                });
                            pending_cmds.push(Command::SetSceneNodeTransformKeyframe {
                                clip_index: active_idx,
                                node_id: sel_nid,
                                keyframe: kf,
                            });
                        }
                        if ui.small_button("+ Vis Key").clicked() {
                            let vis = scene
                                .effective_node_visibility_override(sel_nid)
                                .unwrap_or_else(|| {
                                    scene.nodes.get(&sel_nid).is_none_or(|n| n.visible)
                                });
                            pending_cmds.push(Command::SetSceneVisibilityKeyframe {
                                clip_index: active_idx,
                                node_id: sel_nid,
                                time_secs: cur_time,
                                visible: !vis,
                            });
                        }
                    }
                    if ui.small_button("+ Camera Key").clicked() {
                        pending_cmds.push(Command::SetSceneCameraKeyframe {
                            clip_index: active_idx,
                            keyframe: tessel_core::CameraKeyframe {
                                time_secs: cur_time,
                                target: s5.scene_cam_target,
                                yaw: s5.scene_cam_yaw_deg.to_radians(),
                                pitch: s5.scene_cam_pitch_deg.to_radians(),
                                distance: s5.scene_cam_distance,
                                interpolation: s5.bone_interp.to_core(s5.bone_bezier),
                            },
                        });
                    }
                    ui.add(
                        egui::TextEdit::singleline(&mut s5.scene_ev_name)
                            .desired_width(68.0)
                            .hint_text("Event"),
                    );
                    if ui.small_button("+ Event").clicked() && !s5.scene_ev_name.trim().is_empty() {
                        pending_cmds.push(Command::AddSceneClipEvent {
                            clip_index: active_idx,
                            event: AnimationEventKey {
                                time_secs: cur_time,
                                name: s5.scene_ev_name.trim().to_string(),
                                payload: s5.scene_ev_payload.trim().to_string(),
                            },
                        });
                    }
                    ui.separator();
                    for spd in TIMESCALE_PRESETS {
                        if ui
                            .selectable_label(
                                (prefs.timescale - spd).abs() < 1e-3,
                                format!("{spd}x"),
                            )
                            .clicked()
                        {
                            prefs.timescale = spd;
                        }
                    }
                });
            }

            // Multi-track Scene Dope Sheet Canvas
            if let Some(clip) = &clip_opt {
                let gutter_w = 132.0;
                let ruler_h = 20.0;
                let row_h = 18.0;
                type SceneDopeTrack = (String, Color32, Vec<(f32, DopeKeyRef)>);
                let mut rows: Vec<SceneDopeTrack> = Vec::new();
                for tr in &clip.node_transform_tracks {
                    rows.push((
                        format!("Node: {}", node_name_or(scene, Some(tr.node), "Node")),
                        Color32::from_rgb(76, 201, 240),
                        tr.keyframes
                            .iter()
                            .map(|k| {
                                (
                                    k.time_secs,
                                    DopeKeyRef::NodeTransform {
                                        node_id: tr.node,
                                        time_secs: k.time_secs,
                                    },
                                )
                            })
                            .collect(),
                    ));
                }
                for tr in &clip.visibility_tracks {
                    rows.push((
                        format!("Vis: {}", node_name_or(scene, Some(tr.node), "Node")),
                        Color32::from_rgb(245, 183, 59),
                        tr.keys
                            .iter()
                            .map(|k| {
                                (
                                    k.time_secs,
                                    DopeKeyRef::Visibility {
                                        node_id: tr.node,
                                        time_secs: k.time_secs,
                                    },
                                )
                            })
                            .collect(),
                    ));
                }
                for tr in &clip.morph_tracks {
                    rows.push((
                        format!(
                            "Morph: {}.{}",
                            node_name_or(scene, Some(tr.node), "Node"),
                            tr.target
                        ),
                        Color32::from_rgb(82, 232, 168),
                        tr.keys
                            .iter()
                            .map(|k| {
                                (
                                    k.time_secs,
                                    DopeKeyRef::Morph {
                                        node_id: tr.node,
                                        target: tr.target.clone(),
                                        time_secs: k.time_secs,
                                    },
                                )
                            })
                            .collect(),
                    ));
                }
                if let Some(cam) = &clip.camera_track {
                    rows.push((
                        "Camera Track".into(),
                        Color32::from_rgb(130, 195, 255),
                        cam.keys
                            .iter()
                            .map(|k| {
                                (
                                    k.time_secs,
                                    DopeKeyRef::Camera {
                                        time_secs: k.time_secs,
                                    },
                                )
                            })
                            .collect(),
                    ));
                }
                if rows.is_empty() {
                    rows.push((
                        "Scene Tracks".into(),
                        tokens::ON_SURFACE_VARIANT,
                        Vec::new(),
                    ));
                }
                let vis_rows = rows.len().clamp(2, 5);
                let desired = egui::vec2(
                    ui.available_width().max(260.0),
                    ruler_h + vis_rows as f32 * row_h + 6.0,
                );
                let (rect, response) =
                    ui.allocate_exact_size(desired, egui::Sense::click_and_drag());
                let track_left = rect.left() + gutter_w + 8.0;
                let track_right = (rect.right() - 10.0).max(track_left + 1.0);
                let track_w = track_right - track_left;
                let ruler_y = rect.top() + ruler_h;
                let pointer_pos = response.interact_pointer_pos();
                let shift_held = ui.input(|i| i.modifiers.shift);

                let mut hit_key: Option<DopeKeyRef> = None;
                if let Some(pos) = pointer_pos {
                    if pos.x >= track_left - 6.0 && pos.y > ruler_y {
                        let r_idx = ((pos.y - ruler_y) / row_h).floor() as usize;
                        if let Some((_, _, keys)) = rows.get(r_idx) {
                            for (kt, kref) in keys {
                                let kx = track_left + (*kt / duration).clamp(0.0, 1.0) * track_w;
                                if (pos.x - kx).abs() <= 7.0 {
                                    hit_key = Some(kref.clone());
                                    break;
                                }
                            }
                        }
                    }
                }
                if response.clicked() {
                    if let Some(kref) = hit_key.clone() {
                        if shift_held {
                            if let Some(p) =
                                s5.selected_keys.iter().position(|k| k.approx_eq(&kref))
                            {
                                s5.selected_keys.remove(p);
                            } else {
                                s5.selected_keys.push(kref);
                            }
                        } else {
                            s5.selected_keys = vec![kref];
                        }
                    } else if let Some(pos) = pointer_pos {
                        let t = scrub_x_to_time(pos.x, track_left, track_w, duration);
                        pending_scrub = Some((t, true, false, false));
                    }
                }
                if response.drag_started() {
                    if let Some(kref) = hit_key {
                        if !s5.selected_keys.iter().any(|k| k.approx_eq(&kref)) {
                            s5.selected_keys = vec![kref];
                        }
                        if let Some(pos) = pointer_pos {
                            s5.drag_key_anchor_time =
                                Some(scrub_x_to_time(pos.x, track_left, track_w, duration));
                            s5.drag_key_delta_secs = 0.0;
                        }
                    }
                }
                if response.dragged() {
                    if let (Some(anchor_t), Some(pos)) = (s5.drag_key_anchor_time, pointer_pos) {
                        s5.drag_key_delta_secs =
                            scrub_x_to_time(pos.x, track_left, track_w, duration) - anchor_t;
                    } else if let Some(pos) = pointer_pos {
                        let t = scrub_x_to_time(pos.x, track_left, track_w, duration);
                        pending_scrub = Some((t, true, true, false));
                    }
                }
                if response.drag_stopped() {
                    if s5.drag_key_anchor_time.take().is_some() {
                        let dt = s5.drag_key_delta_secs;
                        s5.drag_key_delta_secs = 0.0;
                        if let Some((updated, next_sel)) =
                            retime_scene_clip_keys(clip, &s5.selected_keys, dt)
                        {
                            s5.selected_keys = next_sel;
                            pending_cmds.push(Command::ReplaceSceneClip {
                                clip_index: active_idx,
                                clip: updated,
                                activate: true,
                            });
                        }
                    } else {
                        let t = pointer_pos
                            .map(|pos| scrub_x_to_time(pos.x, track_left, track_w, duration))
                            .unwrap_or(cur_time);
                        pending_scrub = Some((t, false, false, true));
                    }
                }

                let painter = ui.painter_at(rect);
                painter.rect_filled(rect, CornerRadius::same(4), tokens::SURFACE_LOW);
                painter.rect_stroke(
                    rect,
                    CornerRadius::same(4),
                    Stroke::new(1.0_f32, tokens::OUTLINE_VARIANT),
                    egui::StrokeKind::Inside,
                );
                painter.line_segment(
                    [
                        egui::pos2(rect.left() + gutter_w, rect.top()),
                        egui::pos2(rect.left() + gutter_w, rect.bottom()),
                    ],
                    Stroke::new(1.0_f32, tokens::OUTLINE_VARIANT),
                );
                painter.line_segment(
                    [
                        egui::pos2(rect.left(), ruler_y),
                        egui::pos2(rect.right(), ruler_y),
                    ],
                    Stroke::new(1.0_f32, tokens::OUTLINE_VARIANT),
                );
                let step = nice_tick_step(duration);
                let mut t = 0.0f32;
                while t <= duration + 1e-4 {
                    let x = track_left + (t / duration).clamp(0.0, 1.0) * track_w;
                    painter.text(
                        egui::pos2(x + 2.0, rect.top() + 3.0),
                        egui::Align2::LEFT_TOP,
                        format!("{t:.2}s"),
                        egui::FontId::monospace(9.5),
                        tokens::ON_SURFACE_VARIANT,
                    );
                    t += step;
                }
                for (r_i, (label, color, keys)) in rows.iter().take(vis_rows).enumerate() {
                    let y0 = ruler_y + r_i as f32 * row_h;
                    let y_mid = y0 + row_h * 0.5;
                    let short: String = label.chars().take(18).collect();
                    painter.text(
                        egui::pos2(rect.left() + 6.0, y_mid),
                        egui::Align2::LEFT_CENTER,
                        short,
                        egui::FontId::proportional(9.5),
                        *color,
                    );
                    for (kt, kref) in keys {
                        let is_sel = s5.selected_keys.iter().any(|k| k.approx_eq(kref));
                        let dt = if is_sel && s5.drag_key_anchor_time.is_some() {
                            (*kt + s5.drag_key_delta_secs).clamp(0.0, duration)
                        } else {
                            *kt
                        };
                        let x = track_left + (dt / duration).clamp(0.0, 1.0) * track_w;
                        let fill = if is_sel {
                            Color32::from_rgb(255, 232, 92)
                        } else {
                            *color
                        };
                        painter.rect_filled(
                            egui::Rect::from_center_size(
                                egui::pos2(x, y_mid),
                                egui::vec2(6.0, 6.0),
                            ),
                            CornerRadius::same(1),
                            fill,
                        );
                    }
                }
                for ev in &clip.events {
                    let x = track_left + (ev.time_secs / duration).clamp(0.0, 1.0) * track_w;
                    let gold = Color32::from_rgb(255, 209, 102);
                    painter.line_segment(
                        [egui::pos2(x, ruler_y), egui::pos2(x, rect.bottom() - 2.0)],
                        Stroke::new(1.5_f32, gold),
                    );
                }
                let play_x = track_left + (cur_time / duration).clamp(0.0, 1.0) * track_w;
                painter.line_segment(
                    [
                        egui::pos2(play_x, rect.top()),
                        egui::pos2(play_x, rect.bottom()),
                    ],
                    Stroke::new(2.0_f32, tokens::PRIMARY),
                );
            }
        });

    if let Some((new_dur, changed, dragged, stopped)) = pending_duration {
        super::commit_debounced_command(
            ctx,
            egui::Id::new(("scene_timeline_duration_debounce", active_idx)),
            history,
            scene,
            changed,
            dragged,
            stopped,
            |s| {
                s.scene_animation
                    .clips
                    .get(active_idx)
                    .map(|c| Command::UpdateSceneClipMeta {
                        clip_index: active_idx,
                        name: None,
                        duration_secs: Some(c.duration_secs),
                        looping: None,
                        stepped_fps: None,
                    })
            },
            Command::UpdateSceneClipMeta {
                clip_index: active_idx,
                name: None,
                duration_secs: Some(new_dur),
                looping: None,
                stepped_fps: None,
            },
        );
    }
    if let Some((target_time, changed, dragged, stopped)) = pending_scrub {
        super::commit_debounced_command(
            ctx,
            egui::Id::new("scene_timeline_scrub_debounce"),
            history,
            scene,
            changed,
            dragged,
            stopped,
            |_| None,
            Command::SetScenePlayback {
                time_secs: target_time.max(0.0),
                playing: Some(false),
            },
        );
    }
    for cmd in pending_cmds {
        super::exec_history(ctx, history, scene, cmd);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn show_timeline(ctx: &egui::Context, scene: &mut SceneState, history: &mut HistoryStack) {
        show_timeline_with_camera(ctx, scene, history, None);
    }

    #[test]
    fn timeline_frame_and_scrub_math() {
        assert_eq!(time_to_frame(0.5, 24), 12);
        assert_eq!(time_to_frame(1.0, 30), 30);
        assert!((nice_tick_step(1.0) - 0.1).abs() < 1e-6);
        assert!((nice_tick_step(2.0) - 0.25).abs() < 1e-6);
        assert!((nice_tick_step(600.0) - 60.0).abs() < 1e-6);
        assert!((scrub_x_to_time(150.0, 100.0, 200.0, 2.0) - 0.5).abs() < 1e-6);
        assert!((scrub_x_to_time(50.0, 100.0, 200.0, 2.0) - 0.0).abs() < 1e-6);
        assert!((scrub_x_to_time(500.0, 100.0, 200.0, 2.0) - 2.0).abs() < 1e-6);
    }

    #[test]
    fn character_timeline_renders_without_and_with_rig() {
        let mut scene = SceneState::new();
        scene.active_mode = AppMode::Character;
        let mut history = HistoryStack::new();
        let ctx = egui::Context::default();
        let raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 720.0),
            )),
            ..Default::default()
        };

        // Without rig: shows prompt bar instead of nothing
        let out_empty = ctx.run(raw_input.clone(), |ctx| {
            show_timeline(ctx, &mut scene, &mut history);
        });
        assert!(!out_empty.shapes.is_empty());

        // With Humanoid rig: shows ruler, timescale, keyframe diamonds & playhead
        history
            .execute(&mut scene, Command::ApplyHumanoidRig)
            .unwrap();
        let out_rig = ctx.run(raw_input.clone(), |ctx| {
            show_timeline(ctx, &mut scene, &mut history);
        });
        assert!(!out_rig.shapes.is_empty());

        // DP2: LowPoly mode isolates Character Timeline even when rig has animations.
        scene.active_mode = AppMode::Poly;
        let out_lowpoly = ctx.run(raw_input, |ctx| {
            show_timeline(ctx, &mut scene, &mut history);
        });
        assert!(
            out_lowpoly.shapes.is_empty(),
            "Character Timeline must not leak into AppMode::LowPoly"
        );
    }

    fn find_text_center_after_x(
        shape: &egui::epaint::Shape,
        target: &str,
        min_x: f32,
    ) -> Option<egui::Pos2> {
        match shape {
            egui::epaint::Shape::Text(t) if t.galley.job.text == target && t.pos.x > min_x => {
                Some(t.pos + t.galley.size() * 0.5)
            }
            egui::epaint::Shape::Vec(v) => v
                .iter()
                .find_map(|s| find_text_center_after_x(s, target, min_x)),
            _ => None,
        }
    }

    #[test]
    fn c1_click_simulation_stepped_fps_is_undoable() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(&mut scene, Command::SetMode(AppMode::Character))
            .unwrap();
        history
            .execute(&mut scene, Command::ApplyHumanoidRig)
            .unwrap();

        let ctx = egui::Context::default();
        let base_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1920.0, 720.0),
            )),
            ..Default::default()
        };
        let out = ctx.run(base_input, |c| show_timeline(c, &mut scene, &mut history));
        let step_lbl_pos = out
            .shapes
            .iter()
            .find_map(|cs| find_text_center_after_x(&cs.shape, "Step:", f32::NEG_INFINITY))
            .unwrap();
        let step8_pos = out
            .shapes
            .iter()
            .find_map(|cs| find_text_center_after_x(&cs.shape, "8", step_lbl_pos.x))
            .unwrap();

        let press = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1920.0, 720.0),
            )),
            events: vec![
                egui::Event::PointerMoved(step8_pos),
                egui::Event::PointerButton {
                    pos: step8_pos,
                    button: egui::PointerButton::Primary,
                    pressed: true,
                    modifiers: egui::Modifiers::NONE,
                },
            ],
            ..Default::default()
        };
        let _ = ctx.run(press, |c| show_timeline(c, &mut scene, &mut history));
        let release = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1920.0, 720.0),
            )),
            events: vec![egui::Event::PointerButton {
                pos: step8_pos,
                button: egui::PointerButton::Primary,
                pressed: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        let _ = ctx.run(release, |c| show_timeline(c, &mut scene, &mut history));

        assert_eq!(
            scene.character_rig.as_ref().unwrap().animations[0].stepped_fps,
            Some(8.0)
        );
        history.undo(&mut scene).unwrap();
        assert_eq!(
            scene.character_rig.as_ref().unwrap().animations[0].stepped_fps,
            None
        );
    }

    #[test]
    fn pixel_timeline_renders_fps_control() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(
                &mut scene,
                Command::CreatePixelCanvas {
                    name: "Sprite".into(),
                    width: 16,
                    height: 16,
                },
            )
            .unwrap();
        history
            .execute(&mut scene, Command::SetMode(AppMode::Pixel))
            .unwrap();

        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 720.0),
            )),
            ..Default::default()
        };
        let out = ctx.run(input, |c| show_timeline(c, &mut scene, &mut history));
        let has_text = |needle: &str| -> bool {
            fn walk(s: &egui::epaint::Shape, needle: &str) -> bool {
                match s {
                    egui::epaint::Shape::Text(t) => t.galley.text().contains(needle),
                    egui::epaint::Shape::Vec(v) => v.iter().any(|c| walk(c, needle)),
                    _ => false,
                }
            }
            out.shapes.iter().any(|cs| walk(&cs.shape, needle))
        };
        assert!(
            has_text("Onion Skin"),
            "pixel timeline should render Onion Skin"
        );
        assert!(
            has_text("fps"),
            "pixel timeline should render FPS DragValue"
        );
    }

    #[test]
    fn s5_timeline_remove_clip_and_non_rig_node_key_work_and_undo() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(&mut scene, Command::SetMode(AppMode::Character))
            .unwrap();
        history
            .execute(&mut scene, Command::ApplyHumanoidRig)
            .unwrap();
        assert_eq!(scene.character_rig.as_ref().unwrap().animations.len(), 2);

        let ctx = egui::Context::default();
        let base_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1920.0, 900.0),
            )),
            ..Default::default()
        };
        let out = ctx.run(base_input.clone(), |c| {
            show_timeline(c, &mut scene, &mut history)
        });
        let click = |pos: egui::Pos2, scene: &mut SceneState, history: &mut HistoryStack| {
            let press = egui::RawInput {
                screen_rect: base_input.screen_rect,
                events: vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                ..Default::default()
            };
            let _ = ctx.run(press, |c| show_timeline(c, scene, history));
            let release = egui::RawInput {
                screen_rect: base_input.screen_rect,
                events: vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            };
            ctx.run(release, |c| show_timeline(c, scene, history))
        };

        // Click "- Clip" to remove active clip and verify undo restores it
        let rm_pos = out
            .shapes
            .iter()
            .find_map(|cs| find_text_center_after_x(&cs.shape, "- Clip", f32::NEG_INFINITY))
            .expect("'- Clip' button must be rendered");
        let _ = click(rm_pos, &mut scene, &mut history);
        assert_eq!(scene.character_rig.as_ref().unwrap().animations.len(), 1);
        history.undo(&mut scene).unwrap();
        assert_eq!(scene.character_rig.as_ref().unwrap().animations.len(), 2);

        // Open Events drawer tab and verify "+ Add Event" renders & commits
        let ev_tab_pos = out
            .shapes
            .iter()
            .find_map(|cs| find_text_center_after_x(&cs.shape, "Events (0)", f32::NEG_INFINITY))
            .expect("Events tab must be rendered");
        let out_ev = click(ev_tab_pos, &mut scene, &mut history);
        let add_ev_pos = out_ev
            .shapes
            .iter()
            .find_map(|cs| find_text_center_after_x(&cs.shape, "+ Add Event", f32::NEG_INFINITY))
            .expect("+ Add Event button must be rendered");
        let _ = click(add_ev_pos, &mut scene, &mut history);
        assert_eq!(
            scene.character_rig.as_ref().unwrap().animations[0]
                .events
                .len(),
            1
        );
        history.undo(&mut scene).unwrap();
        assert!(scene.character_rig.as_ref().unwrap().animations[0]
            .events
            .is_empty());

        // Non-rig LowPoly timeline visibility when a SceneAnim clip exists
        let mut non_rig_scene = SceneState::new();
        let mut non_rig_hist = HistoryStack::new();
        non_rig_hist
            .execute(&mut non_rig_scene, Command::SetMode(AppMode::Poly))
            .unwrap();
        non_rig_hist
            .execute(
                &mut non_rig_scene,
                Command::CreatePrimitiveMesh {
                    name: "Mover".into(),
                    kind: tessel_core::PrimitiveKind::Cube,
                    size: 1.0,
                    material: tessel_core::PaletteIndex::new(1).unwrap(),
                },
            )
            .unwrap();
        let nid = non_rig_scene.selected_node.unwrap();
        non_rig_hist
            .execute(
                &mut non_rig_scene,
                Command::SetNodeTransformKeyframe {
                    clip_index: 0,
                    node_id: nid,
                    keyframe: Keyframe {
                        time_secs: 0.5,
                        translation: Vec3::new(0.0, 1.0, 0.0),
                        rotation: Quat::IDENTITY,
                        scale: Vec3::ONE,
                        interpolation: tessel_core::KeyframeInterpolation::Linear,
                    },
                },
            )
            .unwrap();
        let out_non_rig = ctx.run(base_input, |c| {
            show_timeline(c, &mut non_rig_scene, &mut non_rig_hist)
        });
        assert!(
            out_non_rig.shapes.iter().any(|cs| find_text_center_after_x(
                &cs.shape,
                "Node Keys (1)",
                f32::NEG_INFINITY
            )
            .is_some()),
            "LowPoly non-rig animation timeline should render Node Keys (1)"
        );
    }

    #[test]
    fn audit_timeline_1280px_layout_looped_playhead_and_unique_clip_names() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(&mut scene, Command::SetMode(AppMode::Character))
            .unwrap();
        history
            .execute(&mut scene, Command::ApplyHumanoidRig)
            .unwrap();

        // 1. At 1280px width, Row 1 & Row 1b controls ("Step:", "- Clip", "Events (0)") must stay visible inside x < 1280
        let ctx = egui::Context::default();
        let input_1280 = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 720.0),
            )),
            ..Default::default()
        };
        let out_1280 = ctx.run(input_1280.clone(), |c| {
            show_timeline(c, &mut scene, &mut history)
        });
        for label in ["Step:", "- Clip", "Events (0)", "Clip Layers (0)"] {
            let pos = out_1280
                .shapes
                .iter()
                .find_map(|cs| find_text_center_after_x(&cs.shape, label, f32::NEG_INFINITY))
                .unwrap_or_else(|| panic!("expected '{label}' to render at 1280px"));
            assert!(
                pos.x < 1280.0,
                "control '{label}' overflowed 1280px width (x={})",
                pos.x
            );
        }

        // 2. Looped playback_time > duration wraps cleanly during playback and keys inside [0, duration]
        let dur = scene.character_rig.as_ref().unwrap().animations[0].duration_secs;
        {
            let rig = scene.character_rig.as_mut().unwrap();
            rig.playing = true;
            rig.playback_time = dur + 0.35;
        }
        let _ = ctx.run(input_1280.clone(), |c| {
            show_timeline(c, &mut scene, &mut history)
        });
        let wrapped_t = scene.character_rig.as_ref().unwrap().playback_time;
        assert!(
            wrapped_t < dur,
            "playing timeline must wrap playback_time inside [0, duration), got {wrapped_t} vs {dur}"
        );

        // 3. next_clip_name produces unique clip names even after deleting an earlier clip
        let rig = scene.character_rig.as_ref().unwrap();
        let n1 = next_clip_name(rig, "Clip");
        assert_eq!(n1, "Clip 3");
        history
            .execute(
                &mut scene,
                Command::AddAnimationClip {
                    name: "Clip 3".into(),
                    duration_secs: 1.0,
                },
            )
            .unwrap();
        history
            .execute(&mut scene, Command::RemoveAnimationClip { clip_index: 0 })
            .unwrap();
        let n2 = next_clip_name(scene.character_rig.as_ref().unwrap(), "Clip");
        assert_ne!(
            n2, "Clip 3",
            "next_clip_name must never collide with existing clip 'Clip 3'"
        );

        // 4. Empty surface node in FloorClamp fails closed with UI error (does not silently fall back)
        let empty_mesh_id = scene.allocate_node_id();
        scene.nodes.insert(
            empty_mesh_id,
            tessel_core::SceneNode {
                id: empty_mesh_id,
                name: "EmptyMesh".into(),
                kind: NodeKind::PolyMesh,
                visible: true,
                parent: None,
                transform: tessel_core::Transform::default(),
            },
        );
        scene.lowpoly_meshes.insert(
            empty_mesh_id,
            std::sync::Arc::new(tessel_core::PolyMesh::default()),
        );
        let s5 = TimelineS5State {
            floor_surface_node: Some(empty_mesh_id),
            floor_extra_surfaces: Vec::new(),
            floor_contact_chains: Vec::new(),
            ..Default::default()
        };
        let actions = TimelineFrameActions {
            request_clamp_clip: true,
            ..Default::default()
        };
        dispatch_timeline_actions(&ctx, &mut scene, &mut history, &s5, actions);
        let err = super::super::take_ui_error(&ctx);
        assert!(
            err.is_some(),
            "FloorClamp on empty surface mesh must push UI error instead of silently falling back"
        );
    }

    #[test]
    fn timeline_scrub_and_jump_dispatch_through_command_bus() {
        let ctx = egui::Context::default();
        let mut scene = SceneState::new();
        let mut history = HistoryStack::default();
        history
            .execute(&mut scene, Command::ApplyHumanoidRig)
            .unwrap();
        let s5 = TimelineS5State::default();
        // Manually pose bone 0 without keyframing so we prove scrub-drag Undo restores exact unkeyed pose_local.
        let bone_id = scene.character_rig.as_ref().unwrap().bones[0].id;
        history
            .execute(
                &mut scene,
                Command::SetBoneRotation {
                    bone_id,
                    rotation: Quat::from_rotation_y(0.55),
                },
            )
            .unwrap();
        let manual_pose_before = scene.character_rig.as_ref().unwrap().bones[0].pose_local;
        let base_undo = history.undo_len();

        // Continuous scrub drag collapses into 1 Undo entry.
        for t in [0.2_f32, 0.5, 0.75] {
            let actions = TimelineFrameActions {
                pending_scrub: Some((t, true, true, false)),
                ..Default::default()
            };
            dispatch_timeline_actions(&ctx, &mut scene, &mut history, &s5, actions);
        }
        assert_eq!(history.undo_len(), base_undo);
        assert!((scene.character_rig.as_ref().unwrap().playback_time - 0.75).abs() < 1e-6);

        let stop_actions = TimelineFrameActions {
            pending_scrub: Some((0.75, false, false, true)),
            ..Default::default()
        };
        dispatch_timeline_actions(&ctx, &mut scene, &mut history, &s5, stop_actions);
        assert_eq!(history.undo_len(), base_undo + 1);
        assert!((scene.character_rig.as_ref().unwrap().playback_time - 0.75).abs() < 1e-6);

        // Undo reverts entire scrub drag back to 0.0s AND restores exact manual unkeyed bone pose.
        history.undo(&mut scene).unwrap();
        assert!((scene.character_rig.as_ref().unwrap().playback_time - 0.0).abs() < 1e-6);
        assert_eq!(
            scene.character_rig.as_ref().unwrap().bones[0].pose_local,
            manual_pose_before
        );
        history.redo(&mut scene).unwrap();
        assert!((scene.character_rig.as_ref().unwrap().playback_time - 0.75).abs() < 1e-6);

        // Keyframe/event jump goes through Command Bus and is undoable.
        let jump_actions = TimelineFrameActions {
            jump_to_time: Some(0.3),
            ..Default::default()
        };
        dispatch_timeline_actions(&ctx, &mut scene, &mut history, &s5, jump_actions);
        assert_eq!(history.undo_len(), base_undo + 2);
        assert!((scene.character_rig.as_ref().unwrap().playback_time - 0.3).abs() < 1e-6);
        history.undo(&mut scene).unwrap();
        assert!((scene.character_rig.as_ref().unwrap().playback_time - 0.75).abs() < 1e-6);
    }

    #[test]
    fn s5_clip_layer_drag_debounce_and_bone_cubic_bezier_controls() {
        let ctx = egui::Context::default();
        let mut scene = SceneState::new();
        let mut history = HistoryStack::default();
        history
            .execute(&mut scene, Command::SetMode(AppMode::Character))
            .unwrap();
        history
            .execute(&mut scene, Command::ApplyHumanoidRig)
            .unwrap();
        history
            .execute(
                &mut scene,
                Command::SetClipLayers {
                    layers: vec![ClipLayer {
                        clip_index: 1,
                        bone_prefix: String::new(),
                        time_offset: 0.0,
                        blend_mode: ClipLayerBlendMode::Additive,
                        weight: 1.0,
                    }],
                },
            )
            .unwrap();

        let s5_default = TimelineS5State::default();
        let base_undo = history.undo_len();

        // 1. Live drag of clip layer weight + offset applies immediately and collapses to 1 Undo entry.
        for (w, off) in [(0.8_f32, 0.1_f32), (0.5, 0.25), (0.35, 0.4)] {
            let actions = TimelineFrameActions {
                pending_layer_edit: Some((0, w, off, true, true, false)),
                ..Default::default()
            };
            dispatch_timeline_actions(&ctx, &mut scene, &mut history, &s5_default, actions);
        }
        assert_eq!(history.undo_len(), base_undo);
        let live_layer = &scene.character_rig.as_ref().unwrap().clip_layers[0];
        assert!((live_layer.weight - 0.35).abs() < 1e-6);
        assert!((live_layer.time_offset - 0.4).abs() < 1e-6);

        let stop_actions = TimelineFrameActions {
            pending_layer_edit: Some((0, 0.35, 0.4, false, false, true)),
            ..Default::default()
        };
        dispatch_timeline_actions(&ctx, &mut scene, &mut history, &s5_default, stop_actions);
        assert_eq!(history.undo_len(), base_undo + 1);
        history.undo(&mut scene).unwrap();
        let undone_layer = &scene.character_rig.as_ref().unwrap().clip_layers[0];
        assert!((undone_layer.weight - 1.0).abs() < 1e-6);
        assert!((undone_layer.time_offset - 0.0).abs() < 1e-6);
        history.redo(&mut scene).unwrap();
        let redone_layer = &scene.character_rig.as_ref().unwrap().clip_layers[0];
        assert!((redone_layer.weight - 0.35).abs() < 1e-6);
        assert!((redone_layer.time_offset - 0.4).abs() < 1e-6);

        // 2. Selecting CubicBezier renders the Bone Bezier control bar.
        let s5_id = egui::Id::new(("tessel_timeline_s5_state", scene.scene_uid()));
        ctx.data_mut(|d| {
            d.insert_temp(
                s5_id,
                TimelineS5State {
                    bone_interp: InterpChoice::CubicBezier,
                    bone_bezier: [0.2, 0.8, 0.4, 1.0],
                    ..Default::default()
                },
            );
        });
        let raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 720.0),
            )),
            ..Default::default()
        };
        let out = ctx.run(raw_input, |c| show_timeline(c, &mut scene, &mut history));
        assert!(
            out.shapes.iter().any(|cs| find_text_center_after_x(
                &cs.shape,
                "Bone Bezier:",
                f32::NEG_INFINITY
            )
            .is_some()),
            "CubicBezier mode must render the Bone Bezier control row"
        );
    }

    #[test]
    fn dp5_standalone_scene_timeline_dope_sheet_retime_and_copy_paste() {
        let ctx = egui::Context::default();
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(&mut scene, Command::SetMode(AppMode::Poly))
            .unwrap();
        history
            .execute(
                &mut scene,
                Command::CreatePrimitiveMesh {
                    name: "Door".into(),
                    kind: tessel_core::PrimitiveKind::Cube,
                    size: 1.0,
                    material: tessel_core::PaletteIndex::new(1).unwrap(),
                },
            )
            .unwrap();
        let nid = scene.selected_node.unwrap();

        // CH-01: Create standalone SceneClip without creating CharacterRig
        history
            .execute(
                &mut scene,
                Command::AddSceneClip {
                    name: "DoorShot".into(),
                    duration_secs: 2.0,
                    activate: true,
                },
            )
            .unwrap();
        assert!(scene.character_rig.is_none());
        history
            .execute(
                &mut scene,
                Command::SetSceneNodeTransformKeyframe {
                    clip_index: 0,
                    node_id: nid,
                    keyframe: Keyframe {
                        time_secs: 0.5,
                        translation: Vec3::new(0.0, 1.0, 0.0),
                        rotation: Quat::IDENTITY,
                        scale: Vec3::ONE,
                        interpolation: tessel_core::KeyframeInterpolation::Linear,
                    },
                },
            )
            .unwrap();
        assert!(scene.character_rig.is_none());

        // Renders Scene Timeline in LowPoly mode without CharacterRig
        let raw_input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 720.0),
            )),
            ..Default::default()
        };
        let out = ctx.run(raw_input, |c| show_timeline(c, &mut scene, &mut history));
        assert!(
            out.shapes.iter().any(|cs| find_text_center_after_x(
                &cs.shape,
                "Scene Timeline (No Rig)",
                f32::NEG_INFINITY
            )
            .is_some()),
            "Standalone Scene Timeline must render without CharacterRig"
        );

        // CH-05: Dope Sheet keyframe retime on standalone SceneClip
        let clip = &scene.scene_animation.clips[0];
        let sel = vec![DopeKeyRef::NodeTransform {
            node_id: nid,
            time_secs: 0.5,
        }];
        let (retimed, next_sel) = retime_scene_clip_keys(clip, &sel, 0.4).expect("retime ok");
        assert!((retimed.node_transform_tracks[0].keyframes[0].time_secs - 0.9).abs() < 1e-4);
        assert!((next_sel[0].time_secs() - 0.9).abs() < 1e-4);

        // CH-05: Copy/Paste/Delete on AnimationClip Dope Sheet
        let mut char_clip = tessel_core::AnimationClip::humanoid_idle();
        let b_sel = vec![DopeKeyRef::Bone {
            bone_id: BoneId(1),
            time_secs: 1.0,
        }];
        let cb = copy_animation_clip_keys(&char_clip, &b_sel);
        assert_eq!(cb.total_count(), 1);
        char_clip = paste_animation_clip_keys(&char_clip, &cb, 1.5).expect("paste ok");
        assert!(char_clip
            .channels
            .iter()
            .find(|c| c.bone_id == BoneId(1))
            .unwrap()
            .keyframes
            .iter()
            .any(|k| (k.time_secs - 1.5).abs() < 1e-3));
        let deleted = delete_animation_clip_keys(&char_clip, &b_sel).expect("delete ok");
        assert!(!deleted
            .channels
            .iter()
            .find(|c| c.bone_id == BoneId(1))
            .unwrap()
            .keyframes
            .iter()
            .any(|k| (k.time_secs - 1.0).abs() < 1e-3));
    }
}
