use crate::settings::{UiVisibilitySettings, UiWorkspacePreset};
use tessel_core::{AppMode, Command, FrameIndex, HistoryStack, PixelTool, SceneState};
use tessel_render::{OrbitCamera, PixelCamera2D};

const FRAME_STEP_SECS: f32 = 1.0 / 24.0;

pub fn step_character_frame(
    scene: &mut SceneState,
    history: &mut HistoryStack,
    delta_frames: i32,
) -> bool {
    let Some((cur_time, duration)) = scene.character_rig.as_ref().map(|rig| {
        let dur = rig
            .animations
            .get(rig.active_animation)
            .map(|c| c.duration_secs.max(0.05))
            .unwrap_or(1.0);
        (rig.playback_time, dur)
    }) else {
        return false;
    };
    let next = (cur_time + delta_frames as f32 * FRAME_STEP_SECS).rem_euclid(duration);
    history
        .execute(
            scene,
            Command::SetAnimationPlaybackTime {
                clip_index: None,
                time_secs: next,
                playing: Some(false),
            },
        )
        .is_ok()
}

pub fn rewind_character(scene: &mut SceneState, history: &mut HistoryStack) -> bool {
    if scene.character_rig.is_none() {
        return false;
    }
    history
        .execute(
            scene,
            Command::SetAnimationPlaybackTime {
                clip_index: None,
                time_secs: 0.0,
                playing: Some(false),
            },
        )
        .is_ok()
}

pub fn toggle_character_playback(scene: &mut SceneState, history: &mut HistoryStack) -> bool {
    let Some((cur_time, next_playing)) = scene.character_rig.as_ref().and_then(|rig| {
        if rig.animations.is_empty() {
            None
        } else {
            Some((rig.playback_time, !rig.playing))
        }
    }) else {
        return false;
    };
    history
        .execute(
            scene,
            Command::SetAnimationPlaybackTime {
                clip_index: None,
                time_secs: cur_time,
                playing: Some(next_playing),
            },
        )
        .is_ok()
}

pub fn step_pixel_frame(scene: &mut SceneState, history: &mut HistoryStack, delta: isize) -> bool {
    let Some(node_id) = scene.active_pixel_node() else {
        return false;
    };
    let Some((active, len)) = scene
        .pixel_canvases
        .get(&node_id)
        .map(|c| (c.active_frame, c.frames.len()))
    else {
        return false;
    };
    if len <= 1 {
        return false;
    }
    let next = (active as isize + delta).rem_euclid(len as isize) as usize;
    if next == active {
        return false;
    }
    history
        .execute(
            scene,
            Command::SetActivePixelFrame {
                node_id,
                frame: FrameIndex(next),
            },
        )
        .is_ok()
}

/// Parameters needed to process global studio keyboard shortcuts.
pub struct GlobalShortcutContext<'a> {
    pub scene: &'a mut SceneState,
    pub history: &'a mut HistoryStack,
    pub camera_3d: &'a mut OrbitCamera,
    pub camera_3d_target: &'a mut Option<OrbitCamera>,
    pub camera_2d: &'a mut PixelCamera2D,
    pub viewport_logical_size: [f32; 2],
    pub requested_mode: &'a mut Option<AppMode>,
}

/// Processes global and contextual studio shortcuts when text inputs do not hold keyboard focus.
/// Returns a user-facing error message if a command or history operation fails.
pub fn handle_global_shortcuts(
    ctx: &egui::Context,
    g: GlobalShortcutContext<'_>,
) -> Option<String> {
    let GlobalShortcutContext {
        scene,
        history,
        camera_3d,
        camera_3d_target,
        camera_2d,
        viewport_logical_size,
        requested_mode,
    } = g;
    if ctx.wants_keyboard_input() {
        return None;
    }

    let (
        undo,
        redo,
        duplicate,
        focus_cam,
        reset_cam,
        delete_selected,
        backspace_pressed,
        escape_pressed,
        copy_cmd,
        paste_cmd,
        mode_switch,
        play_toggle,
        step_prev,
        step_next,
        rewind_home,
        key_b,
        key_e,
        key_g,
        key_i,
        key_l,
        key_r,
        key_o,
        key_m,
        key_x,
        key_y,
        key_brush_dec,
        key_brush_inc,
    ) = ctx.input(|i| {
        let cmd = i.modifiers.command;
        let shift = i.modifiers.shift;
        let alt = i.modifiers.alt;
        let plain = !cmd && !alt && !i.modifiers.ctrl && !shift;

        let undo = cmd && !shift && !alt && i.key_pressed(egui::Key::Z);
        let redo = cmd
            && !alt
            && ((shift && i.key_pressed(egui::Key::Z)) || (!shift && i.key_pressed(egui::Key::Y)));
        let duplicate = cmd && !shift && !alt && i.key_pressed(egui::Key::D);
        let copy_cmd = cmd && !shift && !alt && i.key_pressed(egui::Key::C);
        let paste_cmd = cmd && !shift && !alt && i.key_pressed(egui::Key::V);
        let focus_cam = plain && i.key_pressed(egui::Key::F);
        let reset_cam = !cmd && !alt && !i.modifiers.ctrl && shift && i.key_pressed(egui::Key::F);
        let delete_selected = plain && i.key_pressed(egui::Key::Delete);
        let backspace_pressed = plain && i.key_pressed(egui::Key::Backspace);
        let escape_pressed = plain && i.key_pressed(egui::Key::Escape);
        let play_toggle = plain && i.key_pressed(egui::Key::Space);
        let step_prev = plain && i.key_pressed(egui::Key::ArrowLeft);
        let step_next = plain && i.key_pressed(egui::Key::ArrowRight);
        let rewind_home = plain && i.key_pressed(egui::Key::Home);

        let mode = if plain {
            if i.key_pressed(egui::Key::Num1) {
                Some(AppMode::Pixel)
            } else if i.key_pressed(egui::Key::Num2) {
                Some(AppMode::Voxel)
            } else if i.key_pressed(egui::Key::Num3) {
                Some(AppMode::LowPoly)
            } else if i.key_pressed(egui::Key::Num4) {
                Some(AppMode::Character)
            } else {
                None
            }
        } else {
            None
        };

        (
            undo,
            redo,
            duplicate,
            focus_cam,
            reset_cam,
            delete_selected,
            backspace_pressed,
            escape_pressed,
            copy_cmd,
            paste_cmd,
            mode,
            play_toggle,
            step_prev,
            step_next,
            rewind_home,
            plain && i.key_pressed(egui::Key::B),
            plain && i.key_pressed(egui::Key::E),
            plain && i.key_pressed(egui::Key::G),
            plain && i.key_pressed(egui::Key::I),
            plain && i.key_pressed(egui::Key::L),
            plain && i.key_pressed(egui::Key::R),
            plain && i.key_pressed(egui::Key::O),
            plain && i.key_pressed(egui::Key::M),
            plain && i.key_pressed(egui::Key::X),
            plain && i.key_pressed(egui::Key::Y),
            plain && i.key_pressed(egui::Key::OpenBracket),
            plain && i.key_pressed(egui::Key::CloseBracket),
        )
    });

    let mut last_err: Option<String> = None;

    // View Renderer enforces a strict 100% read-only lock: block all mutating shortcuts,
    // mode switching, and `Space` playback toggle (which is reserved for Character Helper jump).
    if scene.is_view_renderer_locked() {
        if focus_cam {
            let mut goal = *camera_3d;
            crate::ui::viewport::focus_camera_on_selection_or_scene(scene, &mut goal);
            *camera_3d_target = Some(goal);
        } else if reset_cam {
            *camera_3d_target = Some(OrbitCamera::new());
        }
        return None;
    }

    if undo {
        if let Err(err) = history.undo(scene) {
            last_err = Some(format!("Undo failed: {err}"));
        }
    } else if redo {
        if let Err(err) = history.redo(scene) {
            last_err = Some(format!("Redo failed: {err}"));
        }
    }

    if duplicate {
        if let Some(node_id) = scene.selected_node {
            if let Err(err) = history.execute(
                scene,
                Command::DuplicateNode {
                    node_id,
                    name: None,
                },
            ) {
                last_err = Some(format!("Duplicate failed: {err}"));
            }
        }
    }

    let pixel_sel_active = scene.active_mode == AppMode::Pixel && scene.pixel_selection.is_some();
    if delete_selected && !scene.is_mesh_edit_active() && !pixel_sel_active {
        if let Some(id) = scene.selected_node {
            if let Err(err) = history.execute(scene, Command::DeleteNode(id)) {
                last_err = Some(format!("Delete failed: {err}"));
            }
        }
    }

    if let Some(target_mode) = mode_switch {
        if scene.is_mesh_edit_active() {
            match target_mode {
                AppMode::Pixel => scene.set_sub_element_mode(tessel_core::SubElementMode::Vertex),
                AppMode::Voxel => scene.set_sub_element_mode(tessel_core::SubElementMode::Edge),
                AppMode::LowPoly => scene.set_sub_element_mode(tessel_core::SubElementMode::Face),
                AppMode::Character => {}
            }
        } else if scene.active_mode != target_mode {
            *requested_mode = Some(target_mode);
        }
    }

    if focus_cam {
        match scene.active_mode {
            AppMode::Pixel => camera_2d.fit_active_canvas(viewport_logical_size, scene),
            _ => {
                let mut goal = *camera_3d;
                crate::ui::viewport::focus_camera_on_selection_or_scene(scene, &mut goal);
                *camera_3d_target = Some(goal);
            }
        }
    } else if reset_cam {
        match scene.active_mode {
            AppMode::Pixel => camera_2d.fit_active_canvas(viewport_logical_size, scene),
            _ => *camera_3d_target = Some(OrbitCamera::new()),
        }
    }

    match scene.active_mode {
        AppMode::Character => {
            if play_toggle {
                toggle_character_playback(scene, history);
            }
            if step_prev {
                step_character_frame(scene, history, -1);
            } else if step_next {
                step_character_frame(scene, history, 1);
            } else if rewind_home {
                rewind_character(scene, history);
            }
        }
        AppMode::Pixel => {
            if step_prev {
                step_pixel_frame(scene, history, -1);
            } else if step_next {
                step_pixel_frame(scene, history, 1);
            } else if rewind_home {
                if let Some(node_id) = scene.active_pixel_node() {
                    if let Err(err) = history.execute(
                        scene,
                        Command::SetActivePixelFrame {
                            node_id,
                            frame: FrameIndex(0),
                        },
                    ) {
                        last_err = Some(format!("Rewind frame failed: {err}"));
                    }
                }
            }
            if key_b {
                scene.set_pixel_tool(PixelTool::Pencil);
            } else if key_e {
                scene.set_pixel_tool(PixelTool::Eraser);
            } else if key_g {
                scene.set_pixel_tool(PixelTool::Fill);
            } else if key_l {
                scene.set_pixel_tool(PixelTool::Line);
            } else if key_r {
                scene.set_pixel_tool(PixelTool::Rect);
            } else if key_o {
                scene.set_pixel_tool(PixelTool::Circle);
            } else if key_m {
                scene.set_pixel_tool(PixelTool::Select);
            } else if key_i {
                scene.set_pixel_tool(PixelTool::Eyedropper);
            }
            if key_x {
                scene.toggle_pixel_symmetry_x();
            }
            if key_y {
                scene.toggle_pixel_symmetry_y();
            }
            if key_brush_dec {
                scene.set_pixel_brush_size(scene.pixel_brush_size.saturating_sub(1));
            }
            if key_brush_inc {
                scene.set_pixel_brush_size(scene.pixel_brush_size.saturating_add(1));
            }
            if escape_pressed && scene.pixel_selection.is_some() {
                scene.set_pixel_selection(None);
            }
            if (delete_selected || backspace_pressed) && scene.pixel_selection.is_some() {
                if let Some((node_id, frame, layer_id, sel)) =
                    scene.pixel_selection.and_then(|sel| {
                        scene.active_pixel_node().and_then(|nid| {
                            scene.pixel_canvases.get(&nid).and_then(|c| {
                                c.current_frame().and_then(|f| {
                                    f.active_layer_id()
                                        .map(|lid| (nid, FrameIndex(c.active_frame), lid, sel))
                                })
                            })
                        })
                    })
                {
                    if let Err(err) = history.execute(
                        scene,
                        Command::ClearPixelRect {
                            node_id,
                            frame,
                            layer_id,
                            rect: sel,
                        },
                    ) {
                        last_err = Some(format!("Clear selection failed: {err}"));
                    }
                }
            }
            if copy_cmd {
                if let Some(sel) = scene.pixel_selection {
                    if let Some(clip) = scene.active_pixel_node().and_then(|nid| {
                        scene.pixel_canvases.get(&nid).and_then(|c| {
                            c.current_frame()
                                .and_then(|f| f.layers.get(f.active_layer))
                                .and_then(|l| tessel_core::pixel::ops::copy_pixel_rect(l, sel))
                        })
                    }) {
                        scene.pixel_clipboard = Some(clip);
                    }
                }
            }
            if paste_cmd {
                if let Some(clip) = scene.pixel_clipboard.clone() {
                    if let Some((node_id, frame, layer_id, cw, ch)) =
                        scene.active_pixel_node().and_then(|nid| {
                            scene.pixel_canvases.get(&nid).and_then(|c| {
                                c.current_frame().and_then(|f| {
                                    f.active_layer_id().map(|lid| {
                                        (nid, FrameIndex(c.active_frame), lid, c.width, c.height)
                                    })
                                })
                            })
                        })
                    {
                        let dest = scene
                            .pixel_selection
                            .map(|r| tessel_core::PixelCoord::new(r.x, r.y))
                            .unwrap_or(tessel_core::PixelCoord::new(0, 0));
                        if let Err(err) = history.execute(
                            scene,
                            Command::PastePixelClipboard {
                                node_id,
                                frame,
                                layer_id,
                                dest,
                                width: clip.width,
                                height: clip.height,
                                pixels: clip.pixels,
                            },
                        ) {
                            last_err = Some(format!("Paste selection failed: {err}"));
                        } else {
                            scene.set_pixel_selection(
                                tessel_core::PixelRect::new(
                                    dest.x,
                                    dest.y,
                                    clip.width,
                                    clip.height,
                                )
                                .clamp_to(cw, ch),
                            );
                        }
                    }
                }
            }
        }
        AppMode::Voxel | AppMode::LowPoly => {}
    }

    last_err
}

/// Outcome of [`handle_ui_layout_shortcuts`] (`ARP2`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct UiLayoutShortcutOutcome {
    pub changed: bool,
    pub grid_toggled: Option<bool>,
}

/// Handles studio UI panel/preset shortcuts (`T` Left Toolbar, `N` Right Sidebar, `Ctrl/Cmd+\` Clean Viewport).
///
/// Works in both authoring mode and `View Renderer` (non-mutating UI preference).
pub fn handle_ui_layout_shortcuts(
    ctx: &egui::Context,
    ui_vis: &mut UiVisibilitySettings,
) -> UiLayoutShortcutOutcome {
    if ctx.wants_keyboard_input() {
        return UiLayoutShortcutOutcome::default();
    }

    let (toggle_left, toggle_right, toggle_clean) = ctx.input(|i| {
        let plain =
            !i.modifiers.command && !i.modifiers.ctrl && !i.modifiers.alt && !i.modifiers.shift;
        let cmd_only = i.modifiers.command && !i.modifiers.shift && !i.modifiers.alt;
        (
            plain && i.key_pressed(egui::Key::T),
            plain && i.key_pressed(egui::Key::N),
            cmd_only && i.key_pressed(egui::Key::Backslash),
        )
    });

    let mut out = UiLayoutShortcutOutcome::default();
    if toggle_left {
        ui_vis.left_toolbar = !ui_vis.left_toolbar;
        out.changed = true;
    }
    if toggle_right {
        ui_vis.right_sidebar = !ui_vis.right_sidebar;
        out.changed = true;
    }
    if toggle_clean {
        let is_clean_active = !ui_vis.left_toolbar
            && !ui_vis.right_sidebar
            && !ui_vis.viewport_hud
            && !ui_vis.animation_timeline;
        if is_clean_active {
            ui_vis.apply_preset(UiWorkspacePreset::Default);
        } else {
            ui_vis.apply_preset(UiWorkspacePreset::CleanViewport);
        }
        out.changed = true;
        out.grid_toggled = Some(ui_vis.grid_and_axis);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn character_frame_step_and_rewind_wrap_cleanly() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(&mut scene, Command::ApplyHumanoidRig)
            .unwrap();

        let undo_before = history.undo_len();
        assert!(step_character_frame(&mut scene, &mut history, 1));
        assert_eq!(history.undo_len(), undo_before + 1);
        let t1 = scene.character_rig.as_ref().unwrap().playback_time;
        assert!((t1 - FRAME_STEP_SECS).abs() < 1e-4);

        assert!(rewind_character(&mut scene, &mut history));
        assert_eq!(history.undo_len(), undo_before + 2);
        assert!((scene.character_rig.as_ref().unwrap().playback_time - 0.0).abs() < 1e-6);

        // Undo rewind restores stepped playback_time via Command Bus.
        history.undo(&mut scene).unwrap();
        assert!((scene.character_rig.as_ref().unwrap().playback_time - t1).abs() < 1e-6);
        history.redo(&mut scene).unwrap();
        assert!((scene.character_rig.as_ref().unwrap().playback_time - 0.0).abs() < 1e-6);

        // Stepping backwards from 0.0 wraps near duration
        assert!(step_character_frame(&mut scene, &mut history, -1));
        assert!(scene.character_rig.as_ref().unwrap().playback_time > 0.5);

        // Play/pause toggle goes through Command Bus and is undoable
        assert!(!scene.character_rig.as_ref().unwrap().playing);
        assert!(toggle_character_playback(&mut scene, &mut history));
        assert!(scene.character_rig.as_ref().unwrap().playing);
        history.undo(&mut scene).unwrap();
        assert!(!scene.character_rig.as_ref().unwrap().playing);
    }

    #[test]
    fn pixel_frame_step_wraps_across_frames() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(
                &mut scene,
                Command::CreatePixelCanvas {
                    name: "Sprite".into(),
                    width: 8,
                    height: 8,
                },
            )
            .unwrap();
        let node_id = scene.active_pixel_node().unwrap();
        history
            .execute(&mut scene, Command::AddPixelFrame { node_id })
            .unwrap();
        assert_eq!(scene.pixel_canvases[&node_id].active_frame, 1);

        assert!(step_pixel_frame(&mut scene, &mut history, 1));
        assert_eq!(scene.pixel_canvases[&node_id].active_frame, 0);

        assert!(step_pixel_frame(&mut scene, &mut history, -1));
        assert_eq!(scene.pixel_canvases[&node_id].active_frame, 1);
    }

    #[test]
    fn focus_f_and_reset_shift_f_respect_modifiers() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(
                &mut scene,
                Command::CreatePrimitiveMesh {
                    name: "OffCenter".into(),
                    kind: tessel_core::PrimitiveKind::Cube,
                    size: 2.0,
                    material: tessel_core::PaletteIndex::new(1).unwrap(),
                },
            )
            .unwrap();
        let nid = scene.selected_node.unwrap();
        let tx = tessel_core::Transform {
            translation: glam::Vec3::new(20.0, 0.0, 10.0),
            ..Default::default()
        };
        history
            .execute(
                &mut scene,
                Command::SetNodeTransform {
                    node_id: nid,
                    transform: tx,
                },
            )
            .unwrap();
        scene.active_mode = AppMode::LowPoly;

        let ctx = egui::Context::default();
        let mut cam3d = OrbitCamera::new();
        let mut cam2d = PixelCamera2D::new();

        // Alt+F must NOT trigger focus.
        let mut cam_target = None;
        let mut req_mode = None;
        let _ = ctx.run(
            egui::RawInput {
                modifiers: egui::Modifiers::ALT,
                events: vec![egui::Event::Key {
                    key: egui::Key::F,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::ALT,
                }],
                ..Default::default()
            },
            |ctx| {
                handle_global_shortcuts(
                    ctx,
                    GlobalShortcutContext {
                        scene: &mut scene,
                        history: &mut history,
                        camera_3d: &mut cam3d,
                        camera_3d_target: &mut cam_target,
                        camera_2d: &mut cam2d,
                        viewport_logical_size: [800.0, 600.0],
                        requested_mode: &mut req_mode,
                    },
                );
            },
        );
        assert!(cam_target.is_none());

        // Plain F focuses on the off-center object.
        let _ = ctx.run(
            egui::RawInput {
                modifiers: egui::Modifiers::NONE,
                events: vec![egui::Event::Key {
                    key: egui::Key::F,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |ctx| {
                handle_global_shortcuts(
                    ctx,
                    GlobalShortcutContext {
                        scene: &mut scene,
                        history: &mut history,
                        camera_3d: &mut cam3d,
                        camera_3d_target: &mut cam_target,
                        camera_2d: &mut cam2d,
                        viewport_logical_size: [800.0, 600.0],
                        requested_mode: &mut req_mode,
                    },
                );
            },
        );
        let focused = cam_target.expect("F should populate camera_3d_target");
        assert!((focused.target.x - 20.0).abs() < 0.1);

        // Shift+F resets back to default origin.
        let mut reset_target = None;
        let _ = ctx.run(
            egui::RawInput {
                modifiers: egui::Modifiers::SHIFT,
                events: vec![egui::Event::Key {
                    key: egui::Key::F,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::SHIFT,
                }],
                ..Default::default()
            },
            |ctx| {
                handle_global_shortcuts(
                    ctx,
                    GlobalShortcutContext {
                        scene: &mut scene,
                        history: &mut history,
                        camera_3d: &mut cam3d,
                        camera_3d_target: &mut reset_target,
                        camera_2d: &mut cam2d,
                        viewport_logical_size: [800.0, 600.0],
                        requested_mode: &mut req_mode,
                    },
                );
            },
        );
        let reset = reset_target.expect("Shift+F should populate camera_3d_target");
        assert!((reset.target - OrbitCamera::new().target).length() < 1e-5);
    }

    #[test]
    fn view_renderer_lock_blocks_mutating_shortcuts_and_space_playback() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(&mut scene, Command::ApplyHumanoidRig)
            .unwrap();
        // Enable View Renderer read-only lock.
        history
            .execute(
                &mut scene,
                Command::SetViewRenderer {
                    active: true,
                    helper: Some(tessel_core::ViewRendererHelper::SpawnCharacterHelper),
                },
            )
            .unwrap();
        let node_count_before = scene.nodes.len();
        let rev_before = scene.revision;

        let ctx = egui::Context::default();
        let mut cam3d = OrbitCamera::new();
        let mut cam_target = None;
        let mut cam2d = PixelCamera2D::new();
        let mut req_mode = None;

        // Press Delete, Ctrl+Z, Num1, and Space — ALL must be ignored under View Renderer lock!
        let _ = ctx.run(
            egui::RawInput {
                modifiers: egui::Modifiers::NONE,
                events: vec![
                    egui::Event::Key {
                        key: egui::Key::Delete,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    },
                    egui::Event::Key {
                        key: egui::Key::Space,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    },
                    egui::Event::Key {
                        key: egui::Key::Num1,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
            |ctx| {
                let err = handle_global_shortcuts(
                    ctx,
                    GlobalShortcutContext {
                        scene: &mut scene,
                        history: &mut history,
                        camera_3d: &mut cam3d,
                        camera_3d_target: &mut cam_target,
                        camera_2d: &mut cam2d,
                        viewport_logical_size: [800.0, 600.0],
                        requested_mode: &mut req_mode,
                    },
                );
                assert!(err.is_none());
            },
        );
        assert_eq!(scene.nodes.len(), node_count_before);
        assert_eq!(scene.revision, rev_before);
        assert!(req_mode.is_none());
        assert!(!scene.character_rig.as_ref().unwrap().playing);
    }

    #[test]
    fn ux3_edit_mode_routes_num123_to_sub_elements_and_guards_delete_node() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(&mut scene, Command::SetMode(AppMode::LowPoly))
            .unwrap();
        history
            .execute(
                &mut scene,
                Command::CreatePrimitiveMesh {
                    name: "EditBox".into(),
                    kind: tessel_core::PrimitiveKind::Cube,
                    size: 1.0,
                    material: tessel_core::PaletteIndex::DEFAULT_ACTIVE,
                },
            )
            .unwrap();
        assert!(scene.set_mesh_edit_mode(tessel_core::MeshEditMode::Edit));

        let ctx = egui::Context::default();
        let mut cam3d = OrbitCamera::new();
        let mut cam_target = None;
        let mut cam2d = PixelCamera2D::new();
        let mut req_mode = None;

        let press = |key: egui::Key| egui::RawInput {
            events: vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };

        // 1 -> Vertex, 2 -> Edge, 3 -> Face (without triggering AppMode switch).
        for (key, expected) in [
            (egui::Key::Num1, tessel_core::SubElementMode::Vertex),
            (egui::Key::Num2, tessel_core::SubElementMode::Edge),
            (egui::Key::Num3, tessel_core::SubElementMode::Face),
        ] {
            let _ = ctx.run(press(key), |ctx| {
                handle_global_shortcuts(
                    ctx,
                    GlobalShortcutContext {
                        scene: &mut scene,
                        history: &mut history,
                        camera_3d: &mut cam3d,
                        camera_3d_target: &mut cam_target,
                        camera_2d: &mut cam2d,
                        viewport_logical_size: [800.0, 600.0],
                        requested_mode: &mut req_mode,
                    },
                );
            });
            assert_eq!(scene.mesh_sub_element_mode, expected);
            assert!(req_mode.is_none());
        }

        // Delete in Edit Mode must NOT delete the active mesh node.
        let count_before = scene.nodes.len();
        let _ = ctx.run(press(egui::Key::Delete), |ctx| {
            handle_global_shortcuts(
                ctx,
                GlobalShortcutContext {
                    scene: &mut scene,
                    history: &mut history,
                    camera_3d: &mut cam3d,
                    camera_3d_target: &mut cam_target,
                    camera_2d: &mut cam2d,
                    viewport_logical_size: [800.0, 600.0],
                    requested_mode: &mut req_mode,
                },
            );
        });
        assert_eq!(scene.nodes.len(), count_before);
    }

    #[test]
    fn arp2_ui_layout_shortcuts_toggle_sidebars_and_clean_viewport() {
        let ctx = egui::Context::default();
        let mut vis = UiVisibilitySettings::default();
        assert!(vis.left_toolbar);
        assert!(vis.right_sidebar);

        let key_event = |key: egui::Key, cmd: bool| {
            let mods = egui::Modifiers {
                command: cmd,
                ctrl: cmd,
                ..Default::default()
            };
            egui::RawInput {
                modifiers: mods,
                events: vec![egui::Event::Key {
                    key,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: mods,
                }],
                ..Default::default()
            }
        };

        let mut out = UiLayoutShortcutOutcome::default();
        let _ = ctx.run(key_event(egui::Key::T, false), |c| {
            out = handle_ui_layout_shortcuts(c, &mut vis);
        });
        assert!(out.changed);
        assert!(!vis.left_toolbar);
        assert!(vis.right_sidebar);

        let _ = ctx.run(key_event(egui::Key::N, false), |c| {
            out = handle_ui_layout_shortcuts(c, &mut vis);
        });
        assert!(out.changed);
        assert!(!vis.right_sidebar);

        // Cmd/Ctrl + \ toggles Clean Viewport, then back to Default on second press.
        let _ = ctx.run(key_event(egui::Key::Backslash, true), |c| {
            out = handle_ui_layout_shortcuts(c, &mut vis);
        });
        assert!(out.changed);
        assert!(!vis.left_toolbar);
        assert!(!vis.right_sidebar);
        assert!(!vis.viewport_hud);
        assert!(!vis.animation_timeline);
        assert_eq!(out.grid_toggled, Some(vis.grid_and_axis));

        let _ = ctx.run(key_event(egui::Key::Backslash, true), |c| {
            out = handle_ui_layout_shortcuts(c, &mut vis);
        });
        assert!(out.changed);
        assert!(vis.left_toolbar);
        assert!(vis.right_sidebar);
        assert!(vis.viewport_hud);
        assert_eq!(out.grid_toggled, Some(true));
    }

    #[test]
    fn dp3_voxel_mode_blocks_character_rig_playback_shortcuts() {
        let ctx = egui::Context::default();
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(&mut scene, Command::ApplyHumanoidRig)
            .expect("apply humanoid rig");
        history
            .execute(
                &mut scene,
                Command::AddAnimationClip {
                    name: "Idle".into(),
                    duration_secs: 1.0,
                },
            )
            .expect("add clip");
        scene.active_mode = AppMode::Voxel;
        let mut cam3d = OrbitCamera::new();
        let mut cam_target = None;
        let mut cam2d = PixelCamera2D::default();
        let mut req_mode = None;

        let space_input = egui::RawInput {
            events: vec![egui::Event::Key {
                key: egui::Key::Space,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::NONE,
            }],
            ..Default::default()
        };
        let _ = ctx.run(space_input, |c| {
            handle_global_shortcuts(
                c,
                GlobalShortcutContext {
                    scene: &mut scene,
                    history: &mut history,
                    camera_3d: &mut cam3d,
                    camera_3d_target: &mut cam_target,
                    camera_2d: &mut cam2d,
                    viewport_logical_size: [800.0, 600.0],
                    requested_mode: &mut req_mode,
                },
            );
        });
        assert!(
            !scene.character_rig.as_ref().is_some_and(|r| r.playing),
            "Space in AppMode::Voxel must not toggle character rig playback"
        );
    }

    #[test]
    fn px3_pixel_tool_and_selection_shortcuts_work_and_guard_node_delete() {
        let ctx = egui::Context::default();
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(&mut scene, Command::SetMode(AppMode::Pixel))
            .unwrap();
        history
            .execute(
                &mut scene,
                Command::CreatePixelCanvas {
                    name: "PX3".into(),
                    width: 8,
                    height: 8,
                },
            )
            .unwrap();
        let nid = scene.active_pixel_node().unwrap();
        let lid = scene.pixel_canvases[&nid].frames[0].layers[0].id;
        let c1 = tessel_core::PaletteIndex::new(1).unwrap();
        history
            .execute(
                &mut scene,
                Command::DrawPixels {
                    node_id: nid,
                    frame: FrameIndex(0),
                    layer_id: lid,
                    edits: vec![tessel_core::PixelEdit {
                        coord: tessel_core::PixelCoord::new(1, 1),
                        color: Some(c1),
                    }],
                },
            )
            .unwrap();

        let mut cam3d = OrbitCamera::new();
        let mut cam_target = None;
        let mut cam2d = PixelCamera2D::default();
        let mut req_mode = None;

        let mut fire =
            |key: egui::Key, cmd: bool, scene: &mut SceneState, history: &mut HistoryStack| {
                let mods = egui::Modifiers {
                    command: cmd,
                    ctrl: cmd,
                    ..Default::default()
                };
                let raw = egui::RawInput {
                    modifiers: mods,
                    events: vec![egui::Event::Key {
                        key,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: mods,
                    }],
                    ..Default::default()
                };
                let _ = ctx.run(raw, |c| {
                    handle_global_shortcuts(
                        c,
                        GlobalShortcutContext {
                            scene,
                            history,
                            camera_3d: &mut cam3d,
                            camera_3d_target: &mut cam_target,
                            camera_2d: &mut cam2d,
                            viewport_logical_size: [800.0, 600.0],
                            requested_mode: &mut req_mode,
                        },
                    );
                });
            };

        for (key, expected) in [
            (egui::Key::L, PixelTool::Line),
            (egui::Key::R, PixelTool::Rect),
            (egui::Key::O, PixelTool::Circle),
            (egui::Key::M, PixelTool::Select),
        ] {
            fire(key, false, &mut scene, &mut history);
            assert_eq!(scene.pixel_tool, expected);
        }

        // Brush size [ / ]
        fire(egui::Key::CloseBracket, false, &mut scene, &mut history);
        assert_eq!(scene.pixel_brush_size, 2);
        fire(egui::Key::OpenBracket, false, &mut scene, &mut history);
        assert_eq!(scene.pixel_brush_size, 1);

        // Selection Copy -> Clear (Delete must NOT delete canvas node!) -> Paste -> Esc
        scene.set_pixel_selection(Some(tessel_core::PixelRect::new(1, 1, 1, 1)));
        fire(egui::Key::C, true, &mut scene, &mut history);
        assert!(scene.pixel_clipboard.is_some());

        let nodes_before = scene.nodes.len();
        fire(egui::Key::Delete, false, &mut scene, &mut history);
        assert_eq!(scene.nodes.len(), nodes_before);
        assert_eq!(
            scene.pixel_canvases[&nid].frames[0].layers[0].get(tessel_core::PixelCoord::new(1, 1)),
            None
        );

        scene.set_pixel_selection(Some(tessel_core::PixelRect::new(4, 4, 1, 1)));
        fire(egui::Key::V, true, &mut scene, &mut history);
        assert_eq!(
            scene.pixel_canvases[&nid].frames[0].layers[0].get(tessel_core::PixelCoord::new(4, 4)),
            Some(c1)
        );

        fire(egui::Key::Escape, false, &mut scene, &mut history);
        assert!(scene.pixel_selection.is_none());
    }
}
