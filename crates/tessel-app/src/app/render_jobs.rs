use std::sync::atomic::Ordering;
use std::sync::Arc;

use tessel_core::{Command, HistoryStack};
use tessel_render::ViewportRenderer;

use crate::settings::rotate_mcp_token;
use crate::tabs::{
    create_character_project_scene, create_project_scene, NewProjectKind, TabSession,
};
use crate::ui;

use super::render_ui::FrameUiOutputs;
use super::state::{
    load_project_or_detect_legacy, normalize_bundle_save_path, resolve_studio_import_placement,
    save_scene_bundle_to_path, write_bytes_atomic, OpenBundleError, PendingModeSwitch,
    SaveJobOutcome, StudioState,
};
use super::GpuState;

pub(super) fn process_post_ui_actions(
    gpu: &mut GpuState,
    studio: &mut StudioState,
    mut out: FrameUiOutputs,
    pixels_per_point: f32,
) -> bool {
    let mut dirty = out.dropped_dirty;
    handle_tab_and_quick_start(gpu, studio, &out, &mut dirty);
    poll_background_jobs(gpu, studio, &mut dirty);
    let export_action = std::mem::replace(
        &mut out.export_action,
        ui::export_dialog::ExportAction::None,
    );
    dispatch_export_action(gpu, studio, export_action, pixels_per_point, &mut dirty);
    dispatch_view_and_virtual_studio(gpu, studio, &out, &mut dirty);
    dispatch_converter_and_file_actions(gpu, studio, &out, &mut dirty);
    if let Some(kind) = studio.dialogs.pending_new_project.take() {
        match create_project_scene(kind) {
            Ok((mut next_scene, next_history)) => {
                studio.settings.apply_default_environment(&mut next_scene);
                studio.replace_scene(next_scene, next_history, true);
                let tab = studio.tabs.active_mut();
                tab.bundle_kind = kind.bundle_kind();
                tab.set_file_path(None);
                tab.project_files.mark_baseline_revision(tab.scene.revision);
                dirty = true;
            }
            Err(err) => {
                tracing::error!("{err}");
                studio.dialogs.last_error = Some(err);
                dirty = true;
            }
        }
    }
    dirty
}

fn handle_tab_and_quick_start(
    gpu: &GpuState,
    studio: &mut StudioState,
    out: &FrameUiOutputs,
    dirty: &mut bool,
) {
    if let Some(removed_ws) = out.removed_workspace_id.as_deref() {
        studio.tabs.detach_workspace(removed_ws);
        *dirty = true;
    }
    if let Some(sel_id) = out.tab_bar_actions.select_tab {
        if studio.switch_to_tab(sel_id, Some(&gpu.egui_ctx)) {
            *dirty = true;
        }
    }
    if let Some(close_id) = out.tab_bar_actions.close_tab {
        let is_dirty = studio
            .tabs
            .by_id(close_id)
            .is_some_and(TabSession::is_dirty);
        if is_dirty {
            studio.dialogs.pending_close_tab = Some(close_id);
        } else {
            studio.close_tab_cleanly(close_id, Some(&gpu.egui_ctx));
        }
        *dirty = true;
    }
    if let Some(ws_opt) = out.tab_bar_actions.new_tab.clone() {
        match create_project_scene(studio.dialogs.new_project_kind) {
            Ok((mut next_scene, next_history)) => {
                studio.settings.apply_default_environment(&mut next_scene);
                studio.finalize_active_tab_interactions(Some(&gpu.egui_ctx));
                match studio
                    .tabs
                    .open_new_tab(ws_opt, next_scene, next_history, None)
                {
                    Ok(_) => studio.reset_transient_ui_state(),
                    Err(err) => studio.dialogs.last_error = Some(err),
                }
            }
            Err(err) => studio.dialogs.last_error = Some(err),
        }
        *dirty = true;
    }

    let quick_action_needs_confirm = matches!(
        out.quick_action,
        ui::quick_start::QuickStartAction::OpenExample(_)
            | ui::quick_start::QuickStartAction::RecoverSession
    ) && studio.tabs.active().is_dirty()
        && !out.quick_action_confirmed;

    if quick_action_needs_confirm {
        studio.dialogs.pending_quick_start_confirm = Some(out.quick_action.clone());
        *dirty = true;
        return;
    }
    match &out.quick_action {
        ui::quick_start::QuickStartAction::OpenExample(example) => match example.load_copy() {
            Ok(loaded) => {
                studio.replace_scene(loaded, HistoryStack::new(), false);
                let tab = studio.tabs.active_mut();
                if let Some((target, yaw_deg, pitch_deg, distance)) = example.camera_pose() {
                    tab.camera_3d.target = glam::Vec3::from(target);
                    tab.camera_3d.yaw = yaw_deg.to_radians();
                    tab.camera_3d.pitch = pitch_deg.to_radians();
                    tab.camera_3d.set_distance(distance);
                }
                tab.set_file_path(None);
                tab.project_files.mark_baseline_revision(tab.scene.revision);
                *dirty = true;
            }
            Err(err) => {
                studio.dialogs.quick_start.open = true;
                studio.dialogs.quick_start.error_message = Some(err);
                *dirty = true;
            }
        },
        ui::quick_start::QuickStartAction::RecoverSession => {
            match studio
                .tabs
                .active_mut()
                .project_files
                .load_recovery_snapshot()
            {
                Ok(loaded) => {
                    studio.replace_scene(loaded, HistoryStack::new(), false);
                    studio.dialogs.quick_start.has_recovery =
                        studio.tabs.active().project_files.has_recovery_snapshot();
                    *dirty = true;
                }
                Err(err) => {
                    studio.dialogs.quick_start.open = true;
                    studio.dialogs.quick_start.error_message = Some(err);
                    *dirty = true;
                }
            }
        }
        ui::quick_start::QuickStartAction::OpenRecent(path) => {
            match load_project_or_detect_legacy(path) {
                Ok(bundle) => {
                    studio.open_loaded_bundle_in_gui(path.clone(), bundle, Some(&gpu.egui_ctx));
                    *dirty = true;
                }
                Err(OpenBundleError::Legacy { schema_version }) => {
                    studio.dialogs.quick_start.open = false;
                    studio
                        .dialogs
                        .converter_dialog
                        .open_for_legacy_file(path.clone(), schema_version);
                    *dirty = true;
                }
                Err(OpenBundleError::Other(err)) => {
                    studio.dialogs.quick_start.open = true;
                    studio.dialogs.quick_start.error_message = Some(err);
                    *dirty = true;
                }
            }
        }
        ui::quick_start::QuickStartAction::NewPixel
        | ui::quick_start::QuickStartAction::NewVoxel
        | ui::quick_start::QuickStartAction::OpenAiWorkspace => {
            let target_kind = match out.quick_action {
                ui::quick_start::QuickStartAction::NewPixel => NewProjectKind::Pixel,
                _ => NewProjectKind::Voxel,
            };
            let tab = studio.tabs.active();
            if tab.is_dirty() || tab.project_files.current_path.is_some() {
                studio.dialogs.pending_mode_switch = Some(PendingModeSwitch { target_kind });
                *dirty = true;
            } else {
                studio.dialogs.pending_new_project = Some(target_kind);
            }
        }
        ui::quick_start::QuickStartAction::NewCharacter => {
            let tab = studio.tabs.active();
            if !tab.is_dirty() && tab.project_files.current_path.is_none() {
                match create_character_project_scene() {
                    Ok((mut next_scene, next_history)) => {
                        studio.settings.apply_default_environment(&mut next_scene);
                        studio.replace_scene(next_scene, next_history, true);
                        let t = studio.tabs.active_mut();
                        t.set_file_path(None);
                        t.project_files.mark_baseline_revision(t.scene.revision);
                        *dirty = true;
                    }
                    Err(err) => {
                        tracing::error!("{err}");
                        studio.dialogs.last_error = Some(err);
                        *dirty = true;
                    }
                }
            } else {
                let tab = studio.tabs.active_mut();
                if let Err(err) = ui::quick_start::apply_quick_start_preset(
                    &out.quick_action,
                    &mut tab.scene,
                    &mut tab.history,
                ) {
                    studio.dialogs.last_error = Some(err);
                }
                *dirty = true;
            }
        }
        ui::quick_start::QuickStartAction::None => {}
    }
}

fn poll_export_and_import_jobs(studio: &mut StudioState, dirty: &mut bool) {
    for polled in [
        studio.jobs.standard_export.poll(),
        studio.jobs.viewport_screenshot.poll(),
        studio.jobs.turntable_gif.poll(),
        studio.jobs.sprite_sheet.poll(),
    ] {
        match polled {
            Ok(Some(res)) => {
                studio.dialogs.export_dialog.status_message = Some(res);
                *dirty = true;
            }
            Ok(None) => {}
            Err(err) => {
                studio.dialogs.export_dialog.status_message = Some(Err(err.into()));
                *dirty = true;
            }
        }
    }

    match studio.jobs.import_vox.poll() {
        Ok(Some(Some((origin_tab_id, origin_gen, _path, res)))) => {
            match res {
                Ok((name, vol, vox_palette)) => {
                    let mut used_indices = std::collections::BTreeSet::new();
                    for (_, color) in vol.iter_voxels() {
                        used_indices.insert(color);
                    }
                    let mut cmds = Vec::with_capacity(used_indices.len() + 2);
                    for idx in used_indices {
                        if let Some(entry) = vox_palette.get(idx) {
                            cmds.push(Command::SetPaletteEntry {
                                index: idx,
                                entry: entry.clone(),
                            });
                        }
                    }
                    cmds.push(Command::ImportVoxelVolume {
                        name,
                        volume: Box::new(vol),
                    });
                    cmds.push(Command::SetMode(tessel_core::AppMode::Voxel));
                    if let Some(tab) = studio
                        .tabs
                        .by_id_mut(origin_tab_id)
                        .filter(|t| t.scene_generation == origin_gen)
                    {
                        if let Err(err) = tab
                            .history
                            .execute(&mut tab.scene, Command::Transaction(cmds))
                        {
                            let msg = format!("Import .vox failed: {err}");
                            tracing::error!("{msg}");
                            studio.dialogs.last_error = Some(msg);
                        }
                    }
                }
                Err(err) => {
                    let msg = format!("Import .vox failed: {err}");
                    tracing::error!("{msg}");
                    studio.dialogs.last_error = Some(msg);
                }
            }
            *dirty = true;
        }
        Ok(Some(None)) | Ok(None) => {}
        Err(err) => {
            studio.dialogs.last_error = Some(err.into());
            *dirty = true;
        }
    }

    match studio.jobs.import_studio_module.poll() {
        Ok(Some(Some((origin_tab_id, origin_gen, _path, res)))) => {
            match res {
                Ok(prepared) => {
                    if let Some(tab) = studio
                        .tabs
                        .by_id_mut(origin_tab_id)
                        .filter(|t| t.scene_generation == origin_gen)
                    {
                        if let Err(err) = tab.history.execute(&mut tab.scene, prepared.command) {
                            let msg = format!("Import studio module failed: {err}");
                            tracing::error!("{msg}");
                            studio.dialogs.last_error = Some(msg);
                        }
                    }
                }
                Err(err) => {
                    let msg = format!("Import studio module failed: {err}");
                    tracing::error!("{msg}");
                    studio.dialogs.last_error = Some(msg);
                }
            }
            *dirty = true;
        }
        Ok(Some(None)) | Ok(None) => {}
        Err(err) => {
            studio.dialogs.last_error = Some(err.into());
            *dirty = true;
        }
    }

    match studio.jobs.import_mesh.poll() {
        Ok(Some(Some((origin_tab_id, origin_gen, _path, res)))) => {
            match res {
                Ok((name, mesh)) => {
                    if let Some(tab) = studio
                        .tabs
                        .by_id_mut(origin_tab_id)
                        .filter(|t| t.scene_generation == origin_gen)
                    {
                        if let Err(err) = tab.history.execute(
                            &mut tab.scene,
                            Command::Transaction(vec![
                                Command::ImportLowPolyMesh {
                                    name,
                                    mesh: Box::new(mesh),
                                },
                                Command::SetMode(tessel_core::AppMode::Poly),
                            ]),
                        ) {
                            let msg = format!("Import 3D mesh failed: {err}");
                            tracing::error!("{msg}");
                            studio.dialogs.last_error = Some(msg);
                        }
                    }
                }
                Err(err) => {
                    let msg = format!("Import 3D mesh failed: {err}");
                    tracing::error!("{msg}");
                    studio.dialogs.last_error = Some(msg);
                }
            }
            *dirty = true;
        }
        Ok(Some(None)) | Ok(None) => {}
        Err(err) => {
            studio.dialogs.last_error = Some(err.into());
            *dirty = true;
        }
    }
}

fn poll_background_jobs(gpu: &GpuState, studio: &mut StudioState, dirty: &mut bool) {
    poll_export_and_import_jobs(studio, dirty);

    match studio.jobs.open_project.poll() {
        Ok(Some(Some((path, res)))) => {
            match res {
                Ok(bundle) => {
                    studio.open_loaded_bundle_in_gui(path, bundle, Some(&gpu.egui_ctx));
                }
                Err(OpenBundleError::Legacy { schema_version }) => {
                    studio.dialogs.quick_start.open = false;
                    studio
                        .dialogs
                        .converter_dialog
                        .open_for_legacy_file(path, schema_version);
                }
                Err(OpenBundleError::Other(err)) => {
                    let msg = format!("Open project failed: {err}");
                    tracing::error!("{msg}");
                    studio.dialogs.last_error = Some(msg);
                }
            }
            *dirty = true;
        }
        Ok(Some(None)) | Ok(None) => {}
        Err(err) => {
            studio.dialogs.last_error = Some(err.into());
            *dirty = true;
        }
    }
    match studio.jobs.browse_converter_files.poll() {
        Ok(Some(Some(paths))) => {
            studio.dialogs.converter_dialog.add_source_paths(paths);
            *dirty = true;
        }
        Ok(Some(None)) | Ok(None) => {}
        Err(err) => {
            studio.dialogs.last_error = Some(err.into());
            *dirty = true;
        }
    }
    match studio.jobs.browse_converter_output_dir.poll() {
        Ok(Some(Some(dir))) => {
            studio.dialogs.converter_dialog.output_dir = Some(dir);
            *dirty = true;
        }
        Ok(Some(None)) | Ok(None) => {}
        Err(err) => {
            studio.dialogs.last_error = Some(err.into());
            *dirty = true;
        }
    }
    match studio.jobs.convert_legacy.poll() {
        Ok(Some(outcomes)) => {
            studio.dialogs.converter_dialog.is_running = false;
            let auto_open_target =
                if studio.dialogs.converter_dialog.auto_open_converted && outcomes.len() == 1 {
                    outcomes[0]
                        .result
                        .as_ref()
                        .ok()
                        .map(|rep| rep.output_path.clone())
                } else {
                    None
                };
            studio.dialogs.converter_dialog.results = outcomes;
            if let Some(out_path) = auto_open_target {
                match load_project_or_detect_legacy(&out_path) {
                    Ok(bundle) => {
                        studio.open_loaded_bundle_in_gui(out_path, bundle, Some(&gpu.egui_ctx));
                        studio.dialogs.converter_dialog.open = false;
                    }
                    Err(OpenBundleError::Other(err)) => {
                        studio.dialogs.last_error =
                            Some(format!("Converted bundle failed to open: {err}"));
                    }
                    Err(OpenBundleError::Legacy { .. }) => {}
                }
            }
            *dirty = true;
        }
        Ok(None) => {}
        Err(err) => {
            studio.dialogs.converter_dialog.is_running = false;
            studio.dialogs.last_error = Some(err.into());
            *dirty = true;
        }
    }
    poll_save_and_rig_jobs(gpu, studio, dirty);
}

fn poll_save_and_rig_jobs(gpu: &GpuState, studio: &mut StudioState, dirty: &mut bool) {
    match studio.jobs.save_project.poll() {
        Ok(Some(Some(SaveJobOutcome::Saved {
            tab_id,
            path,
            kind,
            revision,
            generation,
            save_and_quit,
            result,
        }))) => {
            match result {
                Ok(()) => {
                    let mut up_to_date = false;
                    if let Some(tab) = studio.tabs.by_id_mut(tab_id) {
                        let same_gen = generation == tab.scene_generation;
                        up_to_date = same_gen && tab.scene.revision == revision;
                        if same_gen {
                            if up_to_date {
                                tab.finish_save_bundle(path.clone(), kind, revision);
                                for entry in tab.scene.render_refs.values_mut() {
                                    entry.dirty = false;
                                }
                                studio.dialogs.quick_start.has_recovery =
                                    tab.project_files.has_recovery_snapshot();
                            } else {
                                tab.bundle_kind = kind;
                                tab.set_file_path(Some(path.clone()));
                            }
                            studio.settings.record_recent_project(path);
                            if let Err(err) = studio.settings.save(&studio.paths) {
                                tracing::error!("{err}");
                                studio.dialogs.last_error = Some(err.to_string());
                            }
                        }
                    }
                    if save_and_quit {
                        if !up_to_date {
                            studio.dialogs.confirm_exit = true;
                            studio.dialogs.last_error = Some(
                                "Scene was modified while saving; please save again before quitting."
                                    .into(),
                            );
                        } else if let Some(next_dirty) = studio.tabs.first_dirty_id() {
                            studio.switch_to_tab(next_dirty, Some(&gpu.egui_ctx));
                            studio.dialogs.pending_save_and_quit = true;
                        } else {
                            studio.dialogs.quit_confirmed = true;
                        }
                    }
                }
                Err(err) => {
                    let msg = format!("Save project failed: {err}");
                    tracing::error!("{msg}");
                    studio.dialogs.last_error = Some(msg);
                    if save_and_quit {
                        studio.dialogs.confirm_exit = true;
                    }
                }
            }
            *dirty = true;
        }
        Ok(Some(Some(SaveJobOutcome::Cancelled { save_and_quit }))) => {
            if save_and_quit {
                studio.dialogs.confirm_exit = true;
                *dirty = true;
            }
        }
        Ok(Some(None)) | Ok(None) => {}
        Err(err) => {
            studio.dialogs.last_error = Some(err.into());
            *dirty = true;
        }
    }
    match studio.jobs.import_rig.poll() {
        Ok(Some(Some((origin_tab_id, origin_gen, path, res)))) => {
            match res {
                Ok(rig) => {
                    let bone_count = rig.bones.len();
                    let first_bone = rig.bones.first().map(|b| b.id);
                    if let Some(tab) = studio
                        .tabs
                        .by_id_mut(origin_tab_id)
                        .filter(|t| t.scene_generation == origin_gen)
                    {
                        if let Err(err) = tab
                            .history
                            .execute(&mut tab.scene, Command::SetCharacterRig { rig: Some(rig) })
                        {
                            let msg = format!("Import rig failed: {err}");
                            tracing::error!("{msg}");
                            studio.dialogs.last_error = Some(msg);
                        } else {
                            if tab.scene.selected_bone.is_none_or(|bid| {
                                tab.scene
                                    .character_rig
                                    .as_ref()
                                    .is_none_or(|r| r.bone(bid).is_none())
                            }) {
                                tab.scene.selected_bone = first_bone;
                            }
                            let file_label =
                                path.file_name().and_then(|n| n.to_str()).unwrap_or("rig");
                            ui::set_rig_status(
                                &gpu.egui_ctx,
                                format!("Imported '{file_label}' ({bone_count} bones)"),
                            );
                            tracing::info!(
                                "Imported character rig from {} ({bone_count} bones)",
                                path.display()
                            );
                        }
                    }
                }
                Err(err) => {
                    let msg = format!("Import rig failed: {err}");
                    tracing::error!("{msg}");
                    studio.dialogs.last_error = Some(msg);
                }
            }
            *dirty = true;
        }
        Ok(Some(None)) | Ok(None) => {}
        Err(err) => {
            studio.dialogs.last_error = Some(err.into());
            *dirty = true;
        }
    }
    match studio.jobs.export_rig.poll() {
        Ok(Some(Some((path, res)))) => {
            match res {
                Ok(()) => {
                    let file_label = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("character.tesselrig.json");
                    ui::set_rig_status(&gpu.egui_ctx, format!("Exported rig to {file_label}"));
                    tracing::info!("Exported character rig to {}", path.display());
                }
                Err(err) => {
                    let msg = format!("Export rig failed: {err}");
                    tracing::error!("{msg}");
                    studio.dialogs.last_error = Some(msg);
                }
            }
            *dirty = true;
        }
        Ok(Some(None)) | Ok(None) => {}
        Err(err) => {
            studio.dialogs.last_error = Some(err.into());
            *dirty = true;
        }
    }
}

fn dispatch_export_action(
    gpu: &GpuState,
    studio: &mut StudioState,
    export_action: ui::export_dialog::ExportAction,
    pixels_per_point: f32,
    dirty: &mut bool,
) {
    if !matches!(export_action, ui::export_dialog::ExportAction::None) {
        *dirty = true;
    }
    match export_action {
        ui::export_dialog::ExportAction::None => {}
        ui::export_dialog::ExportAction::StandardExport {
            output_dir,
            filename,
            format,
            options,
            glb_options,
        } => {
            if studio.jobs.standard_export.is_busy() {
                studio.dialogs.export_dialog.status_message =
                    Some(Err("An export is already in progress.".into()));
            } else {
                let scene = studio.tabs.active().scene.clone();
                studio.dialogs.export_dialog.status_message =
                    Some(Ok("Exporting in background...".into()));
                studio.jobs.standard_export.spawn(move || {
                    std::fs::create_dir_all(&output_dir)
                        .map_err(|err| format!("Failed to create output dir: {err}"))?;
                    let res = if format == tessel_io::ExportFormat::Glb {
                        tessel_io::export_scene_to_dir_in_sandbox_with_glb_options(
                            &scene,
                            &output_dir,
                            &filename,
                            format,
                            glb_options,
                            false,
                        )
                    } else {
                        tessel_io::export_scene_to_dir_with_options(
                            &scene,
                            &output_dir,
                            &filename,
                            format,
                            options,
                        )
                    };
                    res.map(|report| {
                        format!(
                            "Saved {} ({} bytes, {} tris)",
                            report.output_path, report.file_size_bytes, report.triangles
                        )
                    })
                    .map_err(|err| err.to_string())
                });
            }
        }
        ui::export_dialog::ExportAction::SpriteSheet {
            output_dir,
            target_path,
            options: sheet_opts,
        } => {
            if studio.jobs.sprite_sheet.is_busy() {
                studio.dialogs.export_dialog.status_message =
                    Some(Err("A sprite sheet export is already in progress.".into()));
            } else if let Some(pixel_id) = studio.tabs.active().scene.active_pixel_node() {
                if let Some(canvas) = studio
                    .tabs
                    .active()
                    .scene
                    .pixel_canvases
                    .get(&pixel_id)
                    .cloned()
                {
                    let palette = studio.tabs.active().scene.palette.clone();
                    studio.dialogs.export_dialog.status_message =
                        Some(Ok("Exporting sprite sheet in background...".into()));
                    studio.jobs.sprite_sheet.spawn(move || {
                        std::fs::create_dir_all(&output_dir)
                            .map_err(|err| format!("Failed to create output dir: {err}"))?;
                        let (png, meta) = tessel_io::export_sprite_sheet_bytes_with_options(
                            &canvas, &palette, sheet_opts,
                        )
                        .map_err(|e| e.to_string())?;
                        tessel_io::write_sandbox_bytes_atomic(
                            &output_dir,
                            &target_path,
                            &png,
                            false,
                        )
                        .map_err(|e| e.to_string())?;
                        Ok(format!(
                            "Saved {} ({} bytes, {} frames {}x{})",
                            target_path.display(),
                            png.len(),
                            meta.frames.len(),
                            meta.sheet_width,
                            meta.sheet_height
                        ))
                    });
                }
            }
        }
        ui::export_dialog::ExportAction::ViewportScreenshot {
            output_dir,
            target_path,
        } => {
            if studio.jobs.viewport_screenshot.is_busy() {
                studio.dialogs.export_dialog.status_message = Some(Err(
                    "A viewport screenshot save is already in progress.".into(),
                ));
            } else {
                let device = gpu.device.clone();
                let queue = gpu.queue.clone();
                let device_lost = Arc::clone(&gpu.device_lost);
                let (vp_w, vp_h) = gpu.viewport_renderer.size();
                let render_w = vp_w.clamp(16, 4096);
                let render_h = vp_h.clamp(16, 4096);
                let tab = studio.tabs.active();
                let scene = tab.scene.clone();
                let camera_3d = tab.camera_3d_target.unwrap_or(tab.camera_3d);
                let camera_2d = tab.camera_2d;
                let render_preview = tab.render_preview;
                let light_az = tab.display_light_azimuth;
                let light_el = tab.display_light_elevation;
                studio.dialogs.export_dialog.status_message =
                    Some(Ok("Saving viewport screenshot in background...".into()));
                studio.jobs.viewport_screenshot.spawn(move || {
                    if device_lost.load(Ordering::Acquire) {
                        return Err("GPU device lost; retry after viewport recovery".to_string());
                    }
                    std::fs::create_dir_all(&output_dir)
                        .map_err(|err| format!("Failed to create output dir: {err}"))?;
                    let mut vp = ViewportRenderer::new(&device, render_w, render_h);
                    let png = tessel_ai::headless::render_viewport_png_offscreen_cancellable(
                        &mut vp,
                        &device,
                        &queue,
                        &scene,
                        &camera_3d,
                        &camera_2d,
                        render_w,
                        render_h,
                        pixels_per_point,
                        render_preview,
                        light_az,
                        light_el,
                        || device_lost.load(Ordering::Acquire),
                    )
                    .map_err(|e| format!("Viewport screenshot failed: {e}"))?;
                    tessel_io::write_sandbox_bytes_atomic(&output_dir, &target_path, &png, false)
                        .map_err(|e| e.to_string())?;
                    Ok(format!(
                        "Saved {} ({} bytes)",
                        target_path.display(),
                        png.len()
                    ))
                });
            }
        }
        ui::export_dialog::ExportAction::TurntableGif(args) => {
            if studio.jobs.turntable_gif.is_busy() {
                studio.dialogs.export_dialog.status_message =
                    Some(Err("A turntable GIF render is already in progress.".into()));
            } else {
                let device = gpu.device.clone();
                let queue = gpu.queue.clone();
                let scene = studio.tabs.active().scene.clone();
                studio.dialogs.export_dialog.status_message =
                    Some(Ok("Rendering turntable GIF in background...".into()));
                studio.jobs.turntable_gif.spawn(move || {
                    std::fs::create_dir_all(&args.allowed_export_dir)
                        .map_err(|err| format!("Failed to create output dir: {err}"))?;
                    let mut vp = ViewportRenderer::new(&device, args.width, args.height);
                    tessel_ai::headless::render_turntable_gif_with_renderer(
                        &mut vp, &device, &queue, &scene, &args,
                    )
                    .map(|val| {
                        let path = val
                            .get("output_path")
                            .and_then(|v| v.as_str())
                            .unwrap_or("turntable.gif");
                        let bytes = val
                            .get("file_size_bytes")
                            .and_then(|v| v.as_u64())
                            .unwrap_or(0);
                        format!(
                            "Saved {path} ({bytes} bytes, {} frames @ {} fps)",
                            args.frames, args.fps
                        )
                    })
                    .map_err(|e| e.to_string())
                });
            }
        }
    }
}

fn dispatch_view_and_virtual_studio(
    gpu: &GpuState,
    studio: &mut StudioState,
    out: &FrameUiOutputs,
    dirty: &mut bool,
) {
    if out.top_actions.toggle_view_renderer {
        studio.toggle_preview_or_view_renderer(Some(&gpu.egui_ctx));
        *dirty = true;
    }
    match &out.vr_bar_action {
        ui::view_renderer_bar::ViewRendererBarAction::None => {}
        ui::view_renderer_bar::ViewRendererBarAction::SetHelper(helper) => {
            studio.set_view_renderer_mode(true, Some(*helper), Some(&gpu.egui_ctx));
            *dirty = true;
        }
        ui::view_renderer_bar::ViewRendererBarAction::RespawnCharacter => {
            studio.respawn_walkthrough_character();
            *dirty = true;
        }
        ui::view_renderer_bar::ViewRendererBarAction::SetCameraView(view) => {
            studio.set_walkthrough_camera_view(*view);
            *dirty = true;
        }
        ui::view_renderer_bar::ViewRendererBarAction::SetPointerLock(enabled) => {
            studio.walkthrough.pointer_lock = *enabled
                && studio.walkthrough.camera_view
                    == ui::view_renderer_bar::WalkthroughCameraView::FirstPersonEye;
            *dirty = true;
        }
        ui::view_renderer_bar::ViewRendererBarAction::SetHelperVisual(visual) => {
            studio.walkthrough.helper_visual = *visual;
            *dirty = true;
        }
        ui::view_renderer_bar::ViewRendererBarAction::SetCharacterPreset(preset) => {
            studio.walkthrough.character_preset = *preset;
            let updated = preset.apply_to(studio.walkthrough.character_config);
            studio.walkthrough.character_config = updated;
            if let Some(ch) = studio.walkthrough.character.as_mut() {
                ch.config = updated;
                ui::view_renderer_bar::apply_walkthrough_camera_pose(
                    &mut studio.tabs.active_mut().camera_3d,
                    ch,
                    studio.walkthrough.camera_view,
                );
            }
            studio.sync_active_gui_walkthrough_to_session();
            *dirty = true;
        }
        ui::view_renderer_bar::ViewRendererBarAction::UpdateCharacterConfig(cfg) => {
            let sanitized = cfg.sanitized();
            studio.walkthrough.character_preset =
                ui::view_renderer_bar::WalkthroughCharacterPreset::Custom;
            studio.walkthrough.character_config = sanitized;
            if let Some(ch) = studio.walkthrough.character.as_mut() {
                ch.config = sanitized;
                ui::view_renderer_bar::apply_walkthrough_camera_pose(
                    &mut studio.tabs.active_mut().camera_3d,
                    ch,
                    studio.walkthrough.camera_view,
                );
            }
            studio.sync_active_gui_walkthrough_to_session();
            *dirty = true;
        }
        ui::view_renderer_bar::ViewRendererBarAction::SetLookDev(look_dev) => {
            studio.walkthrough.look_dev = *look_dev;
            let tab = studio.tabs.active_mut();
            tab.display_light_azimuth = look_dev.sun_azimuth;
            tab.display_light_elevation = look_dev.sun_elevation;
            *dirty = true;
        }
        ui::view_renderer_bar::ViewRendererBarAction::SetSoloGroup(gp_opt) => {
            let tab = studio.tabs.active_mut();
            if let Err(err) = tab.history.execute(
                &mut tab.scene,
                tessel_core::Command::SetSoloGroup(gp_opt.clone()),
            ) {
                studio.dialogs.last_error = Some(err.to_string());
            }
            *dirty = true;
        }
        ui::view_renderer_bar::ViewRendererBarAction::SetSectionPlane(plane) => {
            let tab = studio.tabs.active_mut();
            if let Err(err) = tab.history.execute(
                &mut tab.scene,
                tessel_core::Command::SetSectionPlane(*plane),
            ) {
                studio.dialogs.last_error = Some(err.to_string());
            }
            *dirty = true;
        }
        ui::view_renderer_bar::ViewRendererBarAction::ExitViewRenderer => {
            studio.set_view_renderer_mode(false, None, Some(&gpu.egui_ctx));
            *dirty = true;
        }
    }
    match out.vs_bar_action {
        ui::virtual_studio_bar::VirtualStudioBarAction::None => {}
        ui::virtual_studio_bar::VirtualStudioBarAction::SwitchStage(stage) => {
            let tab = studio.tabs.active_mut();
            tessel_core::apply_virtual_studio_stage(&mut tab.scene, stage);
            if let Some(vs) = tab.virtual_studio.as_mut() {
                vs.stage = stage;
            }
            *dirty = true;
        }
        ui::virtual_studio_bar::VirtualStudioBarAction::SaveAndClose => {
            if let Err(err) = studio.commit_active_virtual_studio(Some(&gpu.egui_ctx)) {
                studio.dialogs.last_error = Some(err);
            }
            *dirty = true;
        }
        ui::virtual_studio_bar::VirtualStudioBarAction::DiscardAndClose => {
            studio.discard_active_virtual_studio(Some(&gpu.egui_ctx));
            *dirty = true;
        }
    }
    let mut open_vs_node = out.open_vs_node;
    if out.palette_open_vs && open_vs_node.is_none() {
        open_vs_node = studio.tabs.active().scene.selected_node;
        if open_vs_node.is_none() {
            studio.dialogs.last_error =
                Some("Select a node or group in the Scene Outliner first.".into());
            *dirty = true;
        }
    }
    if let Some(nid) = open_vs_node {
        if let Err(err) = studio.open_virtual_studio_for_node(nid, Some(&gpu.egui_ctx)) {
            studio.dialogs.last_error = Some(err);
        }
        *dirty = true;
    }
}

fn dispatch_converter_and_file_actions(
    gpu: &GpuState,
    studio: &mut StudioState,
    out: &FrameUiOutputs,
    dirty: &mut bool,
) {
    if out.top_actions.open_converter {
        studio.dialogs.converter_dialog.open_batch_dialog();
        *dirty = true;
    }
    match &out.converter_action {
        ui::converter_dialog::ConverterAction::None => {}
        ui::converter_dialog::ConverterAction::BrowseFiles => {
            if !studio.jobs.browse_converter_files.is_busy() {
                studio.jobs.browse_converter_files.spawn(|| {
                    rfd::FileDialog::new()
                        .set_title("Select Legacy .tessel (v1/v2) Files")
                        .add_filter("Legacy Tessel (.tessel)", &["tessel"])
                        .pick_files()
                });
            }
        }
        ui::converter_dialog::ConverterAction::BrowseOutputDir => {
            if !studio.jobs.browse_converter_output_dir.is_busy() {
                studio.jobs.browse_converter_output_dir.spawn(|| {
                    rfd::FileDialog::new()
                        .set_title("Select Converter Output Directory")
                        .pick_folder()
                });
            }
        }
        ui::converter_dialog::ConverterAction::RunConversion => {
            if !studio.jobs.convert_legacy.is_busy()
                && !studio.dialogs.converter_dialog.source_paths.is_empty()
            {
                let sources = studio.dialogs.converter_dialog.source_paths.clone();
                let output_dir = studio.dialogs.converter_dialog.output_dir.clone();
                let opts = studio.dialogs.converter_dialog.to_conversion_options();
                studio.dialogs.converter_dialog.is_running = true;
                studio.dialogs.converter_dialog.results.clear();
                studio.jobs.convert_legacy.spawn(move || {
                    sources
                        .into_iter()
                        .map(|src| {
                            let explicit_out = output_dir.as_ref().map(|dir| {
                                let fname = src
                                    .file_name()
                                    .and_then(|n| n.to_str())
                                    .filter(|s| !s.is_empty())
                                    .unwrap_or("converted.tessel");
                                dir.join(fname)
                            });
                            let result = tessel_io::convert_legacy_tessel(
                                &src,
                                explicit_out.as_deref(),
                                &opts,
                            )
                            .map_err(|e| e.to_string());
                            ui::converter_dialog::ConverterFileOutcome {
                                source_path: src,
                                result,
                            }
                        })
                        .collect()
                });
                *dirty = true;
            }
        }
        ui::converter_dialog::ConverterAction::OpenConverted(path) => {
            match load_project_or_detect_legacy(path) {
                Ok(bundle) => {
                    studio.open_loaded_bundle_in_gui(path.clone(), bundle, Some(&gpu.egui_ctx));
                    studio.dialogs.converter_dialog.open = false;
                }
                Err(OpenBundleError::Other(err)) => {
                    studio.dialogs.last_error =
                        Some(format!("Open converted bundle failed: {err}"));
                }
                Err(OpenBundleError::Legacy { schema_version }) => {
                    studio
                        .dialogs
                        .converter_dialog
                        .open_for_legacy_file(path.clone(), schema_version);
                }
            }
            *dirty = true;
        }
    }

    if out.top_actions.open_settings {
        studio.dialogs.settings_dialog.open = true;
    }
    if out.top_actions.open_welcome {
        studio.dialogs.quick_start.error_message = None;
        studio.dialogs.quick_start.has_recovery =
            studio.tabs.active().project_files.has_recovery_snapshot();
        studio.dialogs.quick_start.open = true;
    }
    if out.top_actions.open_about {
        studio.dialogs.about_open = true;
    }
    if out.top_actions.open_mcp {
        studio.dialogs.mcp_dialog.open = true;
    }
    if out.toggle_mcp_server {
        studio.toggle_live_mcp();
    }
    if out.rotate_mcp {
        match rotate_mcp_token(&studio.paths) {
            Ok(next) => {
                studio.mcp.token = next.clone();
                if let Some(handle) = studio.mcp.server.as_mut() {
                    handle.set_token(next);
                }
                studio.dialogs.mcp_dialog.status_message =
                    Some("Rotated MCP token. Update your client config.".into());
            }
            Err(err) => {
                tracing::warn!(error = %err, "Failed to rotate MCP token");
                studio.dialogs.last_error = Some(err.clone());
                studio.dialogs.mcp_dialog.status_message =
                    Some(format!("Token rotation failed: {err}"));
            }
        }
    }

    spawn_import_and_save_jobs(gpu, studio, out, dirty);
}

fn spawn_import_and_save_jobs(
    gpu: &GpuState,
    studio: &mut StudioState,
    out: &FrameUiOutputs,
    dirty: &mut bool,
) {
    if out.top_actions.import_vox {
        if studio.jobs.import_vox.is_busy() {
            studio.dialogs.last_error = Some("A VOX import dialog is already open.".into());
            *dirty = true;
        } else {
            let origin_tab_id = studio.tabs.active_id();
            let origin_gen = studio.tabs.active().scene_generation;
            studio.jobs.import_vox.spawn(move || {
                let path = rfd::FileDialog::new()
                    .add_filter("MagicaVoxel (.vox)", &["vox"])
                    .pick_file()?;
                let res = (|| -> Result<(String, tessel_core::VoxelVolume, tessel_core::Palette), String> {
                    let meta = std::fs::metadata(&path).map_err(|e| e.to_string())?;
                    if !meta.is_file() {
                        return Err("VOX import path must be a regular file".into());
                    }
                    if meta.len() > 64 * 1024 * 1024 {
                        return Err("VOX file exceeds 64 MiB safety limit".into());
                    }
                    let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
                    let (vol, palette) =
                        tessel_io::import_vox_bytes(&bytes).map_err(|e| e.to_string())?;
                    let name = path
                        .file_stem()
                        .and_then(|s| s.to_str())
                        .filter(|s| !s.is_empty())
                        .unwrap_or("Imported Voxel")
                        .to_string();
                    Ok((name, vol, palette))
                })();
                Some((origin_tab_id, origin_gen, path, res))
            });
        }
    }
    let studio_import_mesh_requested = out.top_actions.import_studio_mesh_module
        || (out.top_actions.import_mesh && studio.tabs.active().is_studio_workspace());
    if out.top_actions.import_studio_tessel_folder || studio_import_mesh_requested {
        if studio.jobs.import_studio_module.is_busy() {
            studio.dialogs.last_error =
                Some("A studio module import dialog is already open.".into());
            *dirty = true;
        } else {
            let pick_folder = out.top_actions.import_studio_tessel_folder;
            let origin_tab_id = studio.tabs.active_id();
            let origin_gen = studio.tabs.active().scene_generation;
            let scene_snapshot = studio.tabs.active().scene.clone();
            let placement = resolve_studio_import_placement(
                &scene_snapshot,
                &studio.interaction.outliner_rename.checked_groups,
            );
            let opts = tessel_io::ModuleImportOptions {
                target: tessel_io::ModuleImportTarget::Studio,
                placement,
                ..tessel_io::ModuleImportOptions::default()
            };
            studio.jobs.import_studio_module.spawn(move || {
                let path = if pick_folder {
                    rfd::FileDialog::new()
                        .set_title("Import Standalone .tessel Asset Folder")
                        .pick_folder()?
                } else {
                    rfd::FileDialog::new()
                        .set_title("Import 3D Studio Module (.glb / .obj)")
                        .add_filter("3D Module (.glb, .obj)", &["glb", "obj"])
                        .pick_file()?
                };
                let res = tessel_io::prepare_module_import(&scene_snapshot, &path, &opts)
                    .map_err(|e| e.to_string());
                Some((origin_tab_id, origin_gen, path, res))
            });
        }
    }
    if out.top_actions.import_mesh && !studio.tabs.active().is_studio_workspace() {
        if studio.jobs.import_mesh.is_busy() {
            studio.dialogs.last_error = Some("A mesh import dialog is already open.".into());
            *dirty = true;
        } else {
            let origin_tab_id = studio.tabs.active_id();
            let origin_gen = studio.tabs.active().scene_generation;
            let active_color = studio.tabs.active().scene.active_color;
            studio.jobs.import_mesh.spawn(move || {
                let path = rfd::FileDialog::new()
                    .add_filter("3D Mesh (.obj, .glb)", &["obj", "glb"])
                    .pick_file()?;
                let res = tessel_io::import_mesh_from_path(&path, active_color)
                    .map_err(|e| e.to_string());
                Some((origin_tab_id, origin_gen, path, res))
            });
        }
    }
    if out.top_actions.save_project || out.top_actions.save_as_project || out.save_and_quit {
        spawn_save_project_job(gpu, studio, out, dirty);
    }
    if out.top_actions.open_bundle_folder {
        if studio.jobs.open_project.is_busy() {
            studio.dialogs.last_error = Some("A project open dialog is already open.".into());
            *dirty = true;
        } else {
            studio.jobs.open_project.spawn(|| {
                let path = rfd::FileDialog::new()
                    .set_title("Open Tessel Bundle Folder (.tessel / .tesselstudio)")
                    .pick_folder()?;
                let res = load_project_or_detect_legacy(&path);
                Some((path, res))
            });
        }
    }
    if out.top_actions.open_project {
        if studio.jobs.open_project.is_busy() {
            studio.dialogs.last_error = Some("A project open dialog is already open.".into());
            *dirty = true;
        } else {
            studio.jobs.open_project.spawn(|| {
                let path = rfd::FileDialog::new()
                    .set_title("Open Legacy .tessel File (v1/v2)")
                    .add_filter("Tessel Project (.tessel)", &["tessel"])
                    .pick_file()?;
                let res = load_project_or_detect_legacy(&path);
                Some((path, res))
            });
        }
    }
    if out.rig_io.import_rig {
        if studio.jobs.import_rig.is_busy() {
            studio.dialogs.last_error = Some("A rig import dialog is already open.".into());
            *dirty = true;
        } else {
            let origin_tab_id = studio.tabs.active_id();
            let origin_gen = studio.tabs.active().scene_generation;
            studio.jobs.import_rig.spawn(move || {
                let path = rfd::FileDialog::new()
                    .add_filter(
                        "Rig Template / GLB (*.tesselrig.json, *.json, *.glb)",
                        &["json", "glb"],
                    )
                    .pick_file()?;
                let res = tessel_io::import_rig_from_path(&path).map_err(|e| e.to_string());
                Some((origin_tab_id, origin_gen, path, res))
            });
        }
    }
    if out.rig_io.export_rig {
        if studio.jobs.export_rig.is_busy() {
            studio.dialogs.last_error = Some("A rig export dialog is already open.".into());
            *dirty = true;
        } else if let Some(rig) = studio.tabs.active().scene.character_rig.clone() {
            studio.jobs.export_rig.spawn(move || {
                let path = rfd::FileDialog::new()
                    .add_filter("Tessel Rig Template (*.tesselrig.json)", &["json"])
                    .set_file_name("character.tesselrig.json")
                    .save_file()?;
                let stem = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .map(|s| s.strip_suffix(".tesselrig").unwrap_or(s))
                    .unwrap_or("character")
                    .to_string();
                let res = tessel_io::export_rig_json_bytes(&rig, &stem)
                    .map_err(|e| e.to_string())
                    .and_then(|bytes| write_bytes_atomic(&path, &bytes));
                Some((path, res))
            });
        } else {
            studio.dialogs.last_error = Some("No character rig to export.".into());
            *dirty = true;
        }
    }
}

fn spawn_save_project_job(
    gpu: &GpuState,
    studio: &mut StudioState,
    out: &FrameUiOutputs,
    dirty: &mut bool,
) {
    let save_and_quit = out.save_and_quit;
    if studio.tabs.active().is_virtual_studio()
        && !out.top_actions.save_as_project
        && !save_and_quit
    {
        if let Err(err) = studio.commit_active_virtual_studio(Some(&gpu.egui_ctx)) {
            studio.dialogs.last_error = Some(err);
        }
        *dirty = true;
        return;
    }
    if studio.jobs.save_project.is_busy() {
        if save_and_quit {
            studio.dialogs.confirm_exit = true;
        }
        studio.dialogs.last_error = Some("A save operation is already in progress.".into());
        return;
    }
    let thumb = gpu
        .viewport_renderer
        .capture_png_bytes(&gpu.device, &gpu.queue)
        .map_err(|err| tracing::warn!("project thumbnail PNG capture failed: {err}"))
        .ok();
    let force_save_as = out.top_actions.save_as_project && !save_and_quit;
    let active_tab = studio.tabs.active();
    let tab_id = active_tab.tab_id;
    let raw_current_path = if force_save_as {
        None
    } else {
        active_tab.project_files.current_path.clone()
    };
    let current_path = raw_current_path.filter(|p| !p.exists() || p.is_dir());
    let kind = crate::tabs::infer_bundle_kind(&active_tab.scene, current_path.as_deref());
    let scene_snapshot = active_tab.scene.clone();
    let generation = active_tab.scene_generation;
    studio.jobs.save_project.spawn(move || {
        let target = match current_path {
            Some(p) => Some(p),
            None => {
                let (filter_name, ext, default_name) = match kind {
                    tessel_io::BundleKind::Studio => (
                        "Tessel Studio Bundle (.tesselstudio)",
                        "tesselstudio",
                        "untitled.tesselstudio",
                    ),
                    tessel_io::BundleKind::Asset => {
                        ("Tessel Asset Bundle (.tessel)", "tessel", "untitled.tessel")
                    }
                };
                rfd::FileDialog::new()
                    .add_filter(filter_name, &[ext])
                    .set_file_name(default_name)
                    .save_file()
                    .map(|p| normalize_bundle_save_path(p, kind))
            }
        };
        let Some(path) = target else {
            return Some(SaveJobOutcome::Cancelled { save_and_quit });
        };
        let effective_kind = crate::tabs::infer_bundle_kind(&scene_snapshot, Some(&path));
        let revision = scene_snapshot.revision;
        let result =
            save_scene_bundle_to_path(&path, effective_kind, &scene_snapshot, thumb.as_deref())
                .map(|_| ());
        Some(SaveJobOutcome::Saved {
            tab_id,
            path,
            kind: effective_kind,
            revision,
            generation,
            save_and_quit,
            result,
        })
    });
}
