use std::f32::consts::TAU;
use std::path::PathBuf;
use std::sync::{mpsc, Arc, Mutex};
use std::time::Duration;

use egui::RichText;
use glam::{Vec2, Vec3};
use tessel_core::mesh::ops as mesh_ops;
use tessel_core::{
    bake_mesh_maps, generate_pattern_texture, generate_smart_material_texture,
    preflight_check_scene, BakeMapKind, BakeParams, BakedMaps, BoneId, Command, HistoryStack,
    NodeId, OnionSkinSettings, PatternFillParams, PreflightSeverity, ProceduralPatternKind,
    RibbonParams, SceneState, SmartMaterialNoiseKind, SmartMaterialOutput, SmartMaterialParams,
};
use tessel_io::{export_mesh_texture_png_bytes, resolve_safe_export_path};

use super::theme::tokens;

const ASYNC_BAKE_JOB_ID: &str = "s4_async_bake_job";
const ACTIVE_EXPORT_DIR_ID: &str = "s4_active_export_dir";

pub fn set_active_export_dir(ctx: &egui::Context, dir: &std::path::Path) {
    ctx.data_mut(|d| d.insert_temp(egui::Id::new(ACTIVE_EXPORT_DIR_ID), dir.to_path_buf()));
}

fn active_export_dir(ctx: &egui::Context) -> PathBuf {
    ctx.data(|d| d.get_temp::<PathBuf>(egui::Id::new(ACTIVE_EXPORT_DIR_ID)))
        .unwrap_or_else(crate::settings::default_export_dir)
}

enum AsyncBakePayload {
    SurfaceMaps {
        baked: BakedMaps,
        export_dir: PathBuf,
        /// Pre-encoded PNG payloads (`(target_path, bytes)`) written on main thread ONLY if scene & node still match.
        pending_pngs: Vec<(PathBuf, Vec<u8>)>,
    },
    SmartMaterial(SmartMaterialOutput),
}

struct AsyncBakeOutcome {
    scene_uid: u64,
    node_id: NodeId,
    resolution: u32,
    result: Result<AsyncBakePayload, String>,
}

#[derive(Clone, Default)]
struct AsyncBakeHandle {
    rx: Arc<Mutex<Option<mpsc::Receiver<AsyncBakeOutcome>>>>,
}

fn async_bake_handle(ctx: &egui::Context) -> AsyncBakeHandle {
    let job_id = egui::Id::new(ASYNC_BAKE_JOB_ID);
    ctx.data(|d| d.get_temp::<AsyncBakeHandle>(job_id))
        .unwrap_or_default()
}

pub fn is_async_bake_busy(ctx: &egui::Context) -> bool {
    let handle = async_bake_handle(ctx);
    handle.rx.lock().map(|g| g.is_some()).unwrap_or(false)
}

fn set_bake_status_for_node(ctx: &egui::Context, scene_uid: u64, node_id: NodeId, msg: String) {
    let state_id = egui::Id::new(("s4_bake_paint_ui", scene_uid, node_id));
    let mut st = ctx
        .data(|d| d.get_temp::<BakeMapsUiState>(state_id))
        .unwrap_or_default();
    st.last_status = Some(msg);
    ctx.data_mut(|d| d.insert_temp(state_id, st));
}

/// Spawns a non-blocking CPU surface map bake (`AO`, `Curvature`, `Thickness`, `Normal`)
/// tagged with `scene.scene_uid()` so stale results from switched/deleted scenes are safely discarded.
pub fn spawn_async_bake_job(
    ctx: &egui::Context,
    scene: &SceneState,
    node_id: NodeId,
    params: BakeParams,
) {
    if is_async_bake_busy(ctx) {
        super::push_ui_error(ctx, "A surface map bake is already running in background.");
        return;
    }
    let Some(mesh) = scene.lowpoly_meshes.get(&node_id).cloned() else {
        return;
    };
    let scene_uid = scene.scene_uid();
    let res_copy = params.resolution;
    let raw_name = scene
        .nodes
        .get(&node_id)
        .map(|n| n.name.as_str())
        .unwrap_or("mesh");
    let safe_prefix: String = raw_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let prefix = if safe_prefix.is_empty() {
        "mesh".to_string()
    } else {
        safe_prefix
    };
    let export_dir = active_export_dir(ctx);
    let job_id = egui::Id::new(ASYNC_BAKE_JOB_ID);
    let handle = async_bake_handle(ctx);
    let (tx, rx) = mpsc::channel();
    if let Ok(mut guard) = handle.rx.lock() {
        *guard = Some(rx);
    }
    ctx.data_mut(|d| d.insert_temp(job_id, handle));
    set_bake_status_for_node(
        ctx,
        scene_uid,
        node_id,
        format!("Baking {res_copy}px in background…"),
    );
    std::thread::spawn(move || {
        let outcome = match bake_mesh_maps(&mesh, &params) {
            Ok(baked) => {
                // Pre-validate paths & encode PNGs in memory; actual disk write runs on main thread
                // ONLY if `scene_uid` & `node_id` still match when the worker finishes.
                let mut pending_pngs = Vec::new();
                let mut enc_err: Option<String> = None;
                for (suffix, maybe_tex) in [
                    ("curvature", baked.curvature.as_ref()),
                    ("thickness", baked.thickness.as_ref()),
                ] {
                    if let Some(tex) = maybe_tex {
                        let rel = format!("{prefix}_{suffix}.png");
                        match resolve_safe_export_path(&export_dir, &rel).and_then(|target| {
                            let png = export_mesh_texture_png_bytes(tex)?;
                            Ok((target, png))
                        }) {
                            Ok(pair) => pending_pngs.push(pair),
                            Err(e) => {
                                enc_err = Some(format!("failed to encode {rel}: {e}"));
                                break;
                            }
                        }
                    }
                }
                if let Some(err) = enc_err {
                    Err(err)
                } else {
                    Ok(AsyncBakePayload::SurfaceMaps {
                        baked,
                        export_dir,
                        pending_pngs,
                    })
                }
            }
            Err(e) => Err(e.to_string()),
        };
        let _ = tx.send(AsyncBakeOutcome {
            scene_uid,
            node_id,
            resolution: res_copy,
            result: outcome,
        });
    });
    ctx.request_repaint_after(Duration::from_millis(50));
}

/// Spawns a non-blocking Smart Material Lite generation job (attaching both Albedo & AO map atomically).
pub fn spawn_async_smart_mat_job(
    ctx: &egui::Context,
    scene: &SceneState,
    node_id: NodeId,
    params: SmartMaterialParams,
) {
    if is_async_bake_busy(ctx) {
        super::push_ui_error(ctx, "A surface map bake is already running in background.");
        return;
    }
    let Some(mesh) = scene.lowpoly_meshes.get(&node_id).cloned() else {
        return;
    };
    let scene_uid = scene.scene_uid();
    let res_copy = params.resolution;
    let job_id = egui::Id::new(ASYNC_BAKE_JOB_ID);
    let handle = async_bake_handle(ctx);
    let (tx, rx) = mpsc::channel();
    if let Ok(mut guard) = handle.rx.lock() {
        *guard = Some(rx);
    }
    ctx.data_mut(|d| d.insert_temp(job_id, handle));
    set_bake_status_for_node(
        ctx,
        scene_uid,
        node_id,
        format!("Generating Smart Material {res_copy}px…"),
    );
    std::thread::spawn(move || {
        let outcome = generate_smart_material_texture(&mesh, &params)
            .map(AsyncBakePayload::SmartMaterial)
            .map_err(|e| e.to_string());
        let _ = tx.send(AsyncBakeOutcome {
            scene_uid,
            node_id,
            resolution: res_copy,
            result: outcome,
        });
    });
    ctx.request_repaint_after(Duration::from_millis(50));
}

/// Polls any in-flight background bake / Smart Material job every frame at top level
/// (independent of mode or accordion collapse state), enforcing `scene_uid` & node liveness.
pub fn poll_async_bake_job(
    ctx: &egui::Context,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) {
    let handle = async_bake_handle(ctx);
    let mut completed: Option<AsyncBakeOutcome> = None;
    let mut busy = false;
    if let Ok(mut guard) = handle.rx.lock() {
        if let Some(rx) = guard.as_ref() {
            match rx.try_recv() {
                Ok(outcome) => {
                    completed = Some(outcome);
                    *guard = None;
                }
                Err(mpsc::TryRecvError::Empty) => {
                    busy = true;
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    *guard = None;
                    super::push_ui_error(ctx, "Bake worker interrupted.");
                }
            }
        }
    }
    if busy {
        ctx.request_repaint_after(Duration::from_millis(50));
    }
    let Some(outcome) = completed else {
        return;
    };
    // Guard against cross-scene corruption or deleted target meshes.
    if scene.scene_uid() != outcome.scene_uid
        || !scene.lowpoly_meshes.contains_key(&outcome.node_id)
    {
        return;
    }

    match outcome.result {
        Ok(AsyncBakePayload::SurfaceMaps {
            baked,
            export_dir,
            pending_pngs,
        }) => {
            let mut cmds = Vec::new();
            let mut parts = Vec::new();
            if let Some(ao_tex) = baked.ao {
                cmds.push(Command::SetMeshAoMap {
                    node_id: outcome.node_id,
                    ao_map: Some(ao_tex),
                });
                parts.push("AO (attached)".to_string());
            }
            if let Some(norm_tex) = baked.normal {
                cmds.push(Command::SetMeshNormalMap {
                    node_id: outcome.node_id,
                    normal_map: Some(norm_tex),
                });
                parts.push("Normal (attached)".to_string());
            }
            if let Some(lm_tex) = baked.lightmap {
                cmds.push(Command::SetMeshLightmap {
                    node_id: outcome.node_id,
                    lightmap: Some(lm_tex),
                });
                parts.push("GI Lightmap (attached)".to_string());
            }
            if let Some(vgi_colors) = baked.vertex_gi {
                cmds.push(Command::SetMeshVertexColors {
                    node_id: outcome.node_id,
                    updates: vgi_colors.into_iter().collect(),
                });
                parts.push("Vertex GI (attached)".to_string());
            }
            let executed_attach = !cmds.is_empty();
            let exec_res = if cmds.len() == 1 {
                if let Some(c) = cmds.into_iter().next() {
                    history.execute(scene, c)
                } else {
                    Ok(())
                }
            } else if !cmds.is_empty() {
                history.execute(scene, Command::Transaction(cmds))
            } else {
                Ok(())
            };
            if let Err(err) = exec_res {
                let msg = format!("Bake attach failed: {err}");
                set_bake_status_for_node(ctx, outcome.scene_uid, outcome.node_id, msg.clone());
                super::push_ui_error(ctx, msg);
                return;
            }
            let mut written_paths: Vec<PathBuf> = Vec::new();
            for (target, png) in pending_pngs {
                let write_res =
                    tessel_io::write_sandbox_bytes_atomic(&export_dir, &target, &png, false)
                        .map_err(|e| format!("failed to save {}: {e}", target.display()));
                if let Err(err) = write_res {
                    for p in &written_paths {
                        let _ = std::fs::remove_file(p);
                    }
                    if executed_attach {
                        let _ = history.undo(scene);
                    }
                    set_bake_status_for_node(ctx, outcome.scene_uid, outcome.node_id, err.clone());
                    super::push_ui_error(ctx, err);
                    return;
                }
                parts.push(format!("Saved {}", target.display()));
                written_paths.push(target);
            }
            set_bake_status_for_node(
                ctx,
                outcome.scene_uid,
                outcome.node_id,
                format!(
                    "Baked {}px ({} texels): {}",
                    outcome.resolution,
                    baked.covered_texels,
                    parts.join(", ")
                ),
            );
        }
        Ok(AsyncBakePayload::SmartMaterial(out)) => {
            let mut cmds = vec![Command::SetMeshTexture {
                node_id: outcome.node_id,
                texture: Some(out.albedo),
            }];
            if let Some(ao_tex) = out.ao_map {
                cmds.push(Command::SetMeshAoMap {
                    node_id: outcome.node_id,
                    ao_map: Some(ao_tex),
                });
            }
            if let Some(normal_tex) = out.normal_map {
                cmds.push(Command::SetMeshNormalMap {
                    node_id: outcome.node_id,
                    normal_map: Some(normal_tex),
                });
            }
            let res = if cmds.len() == 1 {
                if let Some(c) = cmds.into_iter().next() {
                    history.execute(scene, c)
                } else {
                    Ok(())
                }
            } else {
                history.execute(scene, Command::Transaction(cmds))
            };
            match res {
                Ok(()) => set_bake_status_for_node(
                    ctx,
                    outcome.scene_uid,
                    outcome.node_id,
                    format!(
                        "Smart Material {}px applied ({} texels)",
                        outcome.resolution, out.covered_texels
                    ),
                ),
                Err(err) => {
                    let msg = format!("Smart Material failed: {err}");
                    set_bake_status_for_node(ctx, outcome.scene_uid, outcome.node_id, msg.clone());
                    super::push_ui_error(ctx, msg);
                }
            }
        }
        Err(err) => {
            let msg = format!("Bake failed (try lower res/samples): {err}");
            set_bake_status_for_node(ctx, outcome.scene_uid, outcome.node_id, msg.clone());
            super::push_ui_error(ctx, msg);
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RibbonSourceMode {
    PresetWave,
    BoneTrajectory,
    NodeTrajectory,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum LathePreset {
    Vase,
    Goblet,
    Column,
}

impl LathePreset {
    const ALL: [Self; 3] = [Self::Vase, Self::Goblet, Self::Column];

    const fn label(self) -> &'static str {
        match self {
            Self::Vase => "Vase",
            Self::Goblet => "Goblet",
            Self::Column => "Column",
        }
    }

    fn profile(self) -> Vec<[f32; 2]> {
        match self {
            Self::Vase => vec![
                [0.24, 0.0],
                [0.42, 0.25],
                [0.46, 0.6],
                [0.22, 1.05],
                [0.28, 1.3],
            ],
            Self::Goblet => vec![
                [0.32, 0.0],
                [0.10, 0.08],
                [0.08, 0.55],
                [0.38, 0.85],
                [0.42, 1.25],
            ],
            Self::Column => vec![
                [0.42, 0.0],
                [0.42, 0.14],
                [0.30, 0.20],
                [0.28, 1.35],
                [0.42, 1.42],
                [0.42, 1.56],
            ],
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CurvePreset {
    Arch,
    SCurve,
    Ring,
}

impl CurvePreset {
    const ALL: [Self; 3] = [Self::Arch, Self::SCurve, Self::Ring];

    const fn label(self) -> &'static str {
        match self {
            Self::Arch => "Arch",
            Self::SCurve => "S-Curve",
            Self::Ring => "Ring",
        }
    }

    fn points(self) -> Vec<Vec3> {
        match self {
            Self::Arch => (0..=8)
                .map(|i| {
                    let a = std::f32::consts::PI * (i as f32 / 8.0);
                    Vec3::new(-a.cos() * 0.8, a.sin() * 0.8, 0.0)
                })
                .collect(),
            Self::SCurve => vec![
                Vec3::new(-0.8, 0.0, 0.0),
                Vec3::new(-0.35, 0.35, 0.25),
                Vec3::new(0.35, 0.70, -0.25),
                Vec3::new(0.8, 1.05, 0.0),
            ],
            Self::Ring => (0..=12)
                .map(|i| {
                    let a = TAU * (i as f32 / 12.0);
                    Vec3::new(a.cos() * 0.65, 0.65 + a.sin() * 0.65, 0.0)
                })
                .collect(),
        }
    }
}

#[derive(Clone)]
struct ProceduralMeshUiState {
    lathe_preset: LathePreset,
    lathe_segments: u32,
    loft_sides: u32,
    loft_bottom_r: f32,
    loft_top_r: f32,
    loft_height: f32,
    poly_sides: u32,
    poly_radius: f32,
    poly_depth: f32,
    curve_preset: CurvePreset,
    curve_radius: f32,
    curve_flatness: f32,
    ribbon_width_start: f32,
    ribbon_width_end: f32,
    ribbon_length: f32,
    ribbon_samples: usize,
    ribbon_source: RibbonSourceMode,
    ribbon_bone: Option<BoneId>,
    ribbon_node: Option<NodeId>,
}

impl Default for ProceduralMeshUiState {
    fn default() -> Self {
        Self {
            lathe_preset: LathePreset::Vase,
            lathe_segments: 16,
            loft_sides: 8,
            loft_bottom_r: 0.5,
            loft_top_r: 0.28,
            loft_height: 1.2,
            poly_sides: 6,
            poly_radius: 0.5,
            poly_depth: 0.35,
            curve_preset: CurvePreset::Arch,
            curve_radius: 0.12,
            curve_flatness: 1.0,
            ribbon_width_start: 0.18,
            ribbon_width_end: 0.03,
            ribbon_length: 1.6,
            ribbon_samples: 14,
            ribbon_source: RibbonSourceMode::PresetWave,
            ribbon_bone: None,
            ribbon_node: None,
        }
    }
}

#[derive(Clone)]
struct DeformerUiState {
    taper_axis: u8,
    taper_start: f32,
    taper_end: f32,
    bend_axis: u8,
    bend_curve_axis: u8,
    bend_angle_deg: f32,
    twist_axis: u8,
    twist_angle_deg: f32,
    displace_strength: f32,
    displace_scale: f32,
    displace_octaves: u32,
    displace_seed: u32,
    displace_noise: tessel_core::DisplaceNoiseKind,
    displace_dir: tessel_core::DisplaceDirection,
    solidify_thickness: f32,
    solidify_offset: f32,
    solidify_rim_bridge: bool,
    // PL-07 parity fields (Knife Cut, SDF Cutout, Fracture Voronoi, Proxy Cage, FFD Lattice)
    knife_face: tessel_core::math::CutoutFaceAxis,
    knife_profile: tessel_core::math::GrooveProfileKind,
    knife_path_preset: u8,
    knife_depth: f32,
    knife_angle_deg: f32,
    knife_taper: f32,
    knife_replace: bool,
    sdf_cut_kind: u8,
    sdf_face: tessel_core::math::CutoutFaceAxis,
    sdf_radius: f32,
    sdf_fraction: f32,
    sdf_smooth_k: f32,
    sdf_resolution: usize,
    sdf_replace: bool,
    fracture_shards: usize,
    fracture_explode: f32,
    fracture_seed: u64,
    fracture_hide_source: bool,
    cage_div: usize,
    cage_region: u8,
    cage_delta: [f32; 3],
    cage_use_floor: bool,
    cage_floor_y: f32,
    cage_bake_morph: bool,
    cage_morph_name: String,
    ffd_dims: usize,
    ffd_preset: u8,
    ffd_axis: u8,
    ffd_amount: f32,
    join_source: Option<NodeId>,
    custom_origin: [f32; 3],
    cleanup_weld_eps: f32,
    preflight_max_tris: usize,
    preflight_tier: Option<tessel_core::GroupTypeFile>,
    // UX4 parity fields (`au-023`..`au-026`)
    mod_mirror_axis: u8,
    mod_bevel_width: f32,
    mod_solidify_thickness: f32,
    mod_decimate_ratio: f32,
    csg_operand: Option<NodeId>,
    csg_op: tessel_core::CsgOperation,
    csg_delete_operand: bool,
    bridge_other: Option<NodeId>,
    bridge_mode: tessel_core::MeshBridgeMode,
    bridge_segments: usize,
    bridge_smoothness: f32,
    bridge_resolution: u32,
    bridge_blend_radius: f32,
    bridge_delete_other: bool,
    unwrap_angle_deg: f32,
    unwrap_margin: f32,
    unwrap_conformal: bool,
    unwrap_report: Option<String>,
}

impl Default for DeformerUiState {
    fn default() -> Self {
        Self {
            taper_axis: 1,
            taper_start: 1.0,
            taper_end: 0.45,
            bend_axis: 1,
            bend_curve_axis: 0,
            bend_angle_deg: 45.0,
            twist_axis: 1,
            twist_angle_deg: 90.0,
            displace_strength: 0.15,
            displace_scale: 2.0,
            displace_octaves: 3,
            displace_seed: 0,
            displace_noise: tessel_core::DisplaceNoiseKind::Perlin,
            displace_dir: tessel_core::DisplaceDirection::Normal,
            solidify_thickness: 0.08,
            solidify_offset: -1.0,
            solidify_rim_bridge: true,
            knife_face: tessel_core::math::CutoutFaceAxis::PosZ,
            knife_profile: tessel_core::math::GrooveProfileKind::VGroove,
            knife_path_preset: 0,
            knife_depth: 0.06,
            knife_angle_deg: 60.0,
            knife_taper: 0.15,
            knife_replace: false,
            sdf_cut_kind: 0,
            sdf_face: tessel_core::math::CutoutFaceAxis::PosZ,
            sdf_radius: 0.25,
            sdf_fraction: 0.5,
            sdf_smooth_k: 0.02,
            sdf_resolution: 18,
            sdf_replace: false,
            fracture_shards: 8,
            fracture_explode: 0.04,
            fracture_seed: 1337,
            fracture_hide_source: true,
            cage_div: 2,
            cage_region: 0,
            cage_delta: [0.0, 0.25, 0.0],
            cage_use_floor: false,
            cage_floor_y: 0.0,
            cage_bake_morph: false,
            cage_morph_name: "CageDeform".to_string(),
            ffd_dims: 3,
            ffd_preset: 0,
            ffd_axis: 1,
            ffd_amount: 0.25,
            join_source: None,
            custom_origin: [0.0, 0.0, 0.0],
            cleanup_weld_eps: 0.001,
            preflight_max_tris: tessel_core::GroupTypeFile::LowPoly.max_triangles_per_mesh(),
            preflight_tier: None,
            mod_mirror_axis: 0,
            mod_bevel_width: 0.10,
            mod_solidify_thickness: 0.05,
            mod_decimate_ratio: 0.5,
            csg_operand: None,
            csg_op: tessel_core::CsgOperation::Union,
            csg_delete_operand: false,
            bridge_other: None,
            bridge_mode: tessel_core::MeshBridgeMode::EdgeLoop,
            bridge_segments: 2,
            bridge_smoothness: 0.35,
            bridge_resolution: 28,
            bridge_blend_radius: 0.08,
            bridge_delete_other: false,
            unwrap_angle_deg: tessel_core::DEFAULT_AUTO_UNWRAP_ANGLE_DEG,
            unwrap_margin: tessel_core::DEFAULT_AUTO_UNWRAP_MARGIN,
            unwrap_conformal: true,
            unwrap_report: None,
        }
    }
}

#[derive(Clone)]
struct BakeMapsUiState {
    ao: bool,
    curvature: bool,
    thickness: bool,
    normal: bool,
    lightmap: bool,
    vertex_gi: bool,
    smart_noise_kind: SmartMaterialNoiseKind,
    smart_triplanar: bool,
    pattern_kind: ProceduralPatternKind,
    pattern_triplanar: bool,
    resolution: u32,
    samples: u32,
    new_layer_name: String,
    last_status: Option<String>,
}

impl Default for BakeMapsUiState {
    fn default() -> Self {
        Self {
            ao: true,
            curvature: false,
            thickness: false,
            normal: true,
            lightmap: false,
            vertex_gi: false,
            smart_noise_kind: SmartMaterialNoiseKind::StoneGrain,
            smart_triplanar: false,
            pattern_kind: ProceduralPatternKind::Brick,
            pattern_triplanar: false,
            resolution: 512,
            samples: 16,
            new_layer_name: "Layer".into(),
            last_status: None,
        }
    }
}

/// Pixel mode Onion Skin settings panel (`S4`: prev/next tint colors, opacity, frame range).
pub fn show_pixel_onion_skin_section(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) {
    let Some(node_id) = scene.active_pixel_node() else {
        ui.label(
            RichText::new("No active pixel canvas.")
                .size(10.5)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        return;
    };
    let Some(canvas) = scene.pixel_canvases.get(&node_id) else {
        return;
    };
    let mut enabled = canvas.onion_skin;
    let mut cfg = canvas.onion_skin_settings;

    ui.horizontal(|ui| {
        if ui.checkbox(&mut enabled, "Enable Onion Skin").changed() {
            super::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::SetPixelOnionSkinSettings {
                    node_id,
                    enabled,
                    settings: cfg,
                },
            );
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .small_button("Reset")
                .on_hover_text("Reset onion skin colors, opacity, and frame range")
                .clicked()
            {
                super::exec_history(
                    ui.ctx(),
                    history,
                    scene,
                    Command::SetPixelOnionSkinSettings {
                        node_id,
                        enabled,
                        settings: OnionSkinSettings::default(),
                    },
                );
            }
        });
    });

    let mut changed = false;
    let mut dragging = false;
    let mut drag_stopped = false;
    let mut track = |r: egui::Response| {
        changed |= r.changed();
        dragging |= r.dragged();
        drag_stopped |= r.drag_stopped();
    };

    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Prev Tint")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        track(ui.color_edit_button_srgb(&mut cfg.prev_color));
        ui.label(
            RichText::new("Next Tint")
                .size(11.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        track(ui.color_edit_button_srgb(&mut cfg.next_color));
    });
    track(ui.add(egui::Slider::new(&mut cfg.opacity, 0.05..=0.95).text("Opacity")));
    ui.horizontal(|ui| {
        let r_prev = ui.add(
            egui::DragValue::new(&mut cfg.prev_frames)
                .range(0..=4)
                .prefix("Prev "),
        );
        let r_next = ui.add(
            egui::DragValue::new(&mut cfg.next_frames)
                .range(0..=4)
                .prefix("Next "),
        );
        track(r_prev);
        track(r_next);
    });

    if changed || drag_stopped {
        super::commit_debounced_command(
            ui.ctx(),
            egui::Id::new(("pixel_onion_skin_debounce", node_id)),
            history,
            scene,
            changed,
            dragging,
            drag_stopped,
            |s| {
                s.pixel_canvases
                    .get(&node_id)
                    .map(|c| Command::SetPixelOnionSkinSettings {
                        node_id,
                        enabled: c.onion_skin,
                        settings: c.onion_skin_settings,
                    })
            },
            Command::SetPixelOnionSkinSettings {
                node_id,
                enabled,
                settings: cfg,
            },
        );
    }
}

/// Low-Poly Procedural Mesh Generators (`S4`: Lathe, Loft, Extruded Polygon, Curve Tube, Ribbon).
pub fn show_procedural_mesh_section(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) {
    let state_id = egui::Id::new(("s4_procedural_mesh_ui", scene.scene_uid()));
    let mut st = ui
        .ctx()
        .data(|d| d.get_temp::<ProceduralMeshUiState>(state_id))
        .unwrap_or_default();
    let mat = scene.active_color;

    // 1. Lathe
    ui.label(
        RichText::new("Lathe")
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    );
    ui.horizontal_wrapped(|ui| {
        for p in LathePreset::ALL {
            if ui
                .selectable_label(st.lathe_preset == p, p.label())
                .clicked()
            {
                st.lathe_preset = p;
            }
        }
        ui.add(
            egui::DragValue::new(&mut st.lathe_segments)
                .range(6..=48)
                .prefix("Seg "),
        );
        if ui.small_button("Create").clicked() {
            let profile = st.lathe_preset.profile();
            match mesh_ops::create_lathe_mesh(&profile, st.lathe_segments, 360.0, true, mat) {
                Ok(mesh) => {
                    super::exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::ImportLowPolyMesh {
                            name: format!("Lathe {}", st.lathe_preset.label()),
                            mesh: Box::new(mesh),
                        },
                    );
                }
                Err(err) => super::push_ui_error(ui.ctx(), format!("Lathe failed: {err}")),
            }
        }
    });

    ui.add_space(4.0);
    // 2. Loft
    ui.label(
        RichText::new("Loft")
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    );
    ui.horizontal_wrapped(|ui| {
        ui.add(
            egui::DragValue::new(&mut st.loft_sides)
                .range(3..=32)
                .prefix("Sides "),
        );
        ui.add(
            egui::DragValue::new(&mut st.loft_bottom_r)
                .speed(0.02)
                .range(0.05..=5.0)
                .prefix("R0 "),
        );
        ui.add(
            egui::DragValue::new(&mut st.loft_top_r)
                .speed(0.02)
                .range(0.05..=5.0)
                .prefix("R1 "),
        );
        ui.add(
            egui::DragValue::new(&mut st.loft_height)
                .speed(0.05)
                .range(0.1..=10.0)
                .prefix("H "),
        );
        if ui.small_button("Create").clicked() {
            let ring = |radius: f32, y: f32, sides: u32| -> Vec<Vec3> {
                (0..sides)
                    .map(|i| {
                        let a = TAU * (i as f32 / sides as f32);
                        Vec3::new(a.cos() * radius, y, a.sin() * radius)
                    })
                    .collect()
            };
            let mid_r = (st.loft_bottom_r + st.loft_top_r) * 0.55;
            let sections = vec![
                ring(st.loft_bottom_r, 0.0, st.loft_sides),
                ring(mid_r, st.loft_height * 0.5, st.loft_sides),
                ring(st.loft_top_r, st.loft_height, st.loft_sides),
            ];
            match mesh_ops::create_loft_mesh(&sections, true, mat) {
                Ok(mesh) => {
                    super::exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::ImportLowPolyMesh {
                            name: "Loft Mesh".into(),
                            mesh: Box::new(mesh),
                        },
                    );
                }
                Err(err) => super::push_ui_error(ui.ctx(), format!("Loft failed: {err}")),
            }
        }
    });

    ui.add_space(4.0);
    // 3. Extruded Polygon
    ui.label(
        RichText::new("Extruded Polygon")
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    );
    ui.horizontal_wrapped(|ui| {
        ui.add(
            egui::DragValue::new(&mut st.poly_sides)
                .range(3..=16)
                .prefix("Sides "),
        );
        ui.add(
            egui::DragValue::new(&mut st.poly_radius)
                .speed(0.02)
                .range(0.05..=5.0)
                .prefix("R "),
        );
        ui.add(
            egui::DragValue::new(&mut st.poly_depth)
                .speed(0.02)
                .range(0.05..=5.0)
                .prefix("D "),
        );
        if ui.small_button("Create").clicked() {
            let pts: Vec<[f32; 2]> = (0..st.poly_sides)
                .map(|i| {
                    let a = TAU * (i as f32 / st.poly_sides as f32);
                    [a.cos() * st.poly_radius, a.sin() * st.poly_radius]
                })
                .collect();
            match mesh_ops::create_extruded_polygon(&pts, st.poly_depth, mat) {
                Ok(mesh) => {
                    super::exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::ImportLowPolyMesh {
                            name: format!("Extruded {}gon", st.poly_sides),
                            mesh: Box::new(mesh),
                        },
                    );
                }
                Err(err) => {
                    super::push_ui_error(ui.ctx(), format!("Extruded polygon failed: {err}"))
                }
            }
        }
    });

    ui.add_space(4.0);
    // 4. Curve Tube
    ui.label(
        RichText::new("Curve Tube")
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    );
    ui.horizontal_wrapped(|ui| {
        for p in CurvePreset::ALL {
            if ui
                .selectable_label(st.curve_preset == p, p.label())
                .clicked()
            {
                st.curve_preset = p;
            }
        }
        ui.add(
            egui::DragValue::new(&mut st.curve_radius)
                .speed(0.01)
                .range(0.02..=2.0)
                .prefix("R "),
        );
        ui.add(
            egui::DragValue::new(&mut st.curve_flatness)
                .speed(0.05)
                .range(0.1..=1.0)
                .prefix("Flat "),
        );
        if ui.small_button("Create").clicked() {
            super::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::CreateCurveTubeMesh {
                    name: format!("Tube {}", st.curve_preset.label()),
                    points: st.curve_preset.points(),
                    radius: st.curve_radius,
                    radii: None,
                    flatness: st.curve_flatness,
                    material: mat,
                },
            );
        }
    });

    ui.add_space(4.0);
    // 5. Procedural Ribbon
    ui.label(
        RichText::new("Ribbon")
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    );
    let rig_bones: Vec<(BoneId, String)> = scene
        .character_rig
        .as_ref()
        .map(|r| r.bones.iter().map(|b| (b.id, b.name.clone())).collect())
        .unwrap_or_default();
    let scene_nodes: Vec<(NodeId, String)> = scene
        .nodes
        .iter()
        .map(|(&id, n)| (id, n.name.clone()))
        .collect();
    if (st.ribbon_source == RibbonSourceMode::BoneTrajectory && rig_bones.is_empty())
        || (st.ribbon_source == RibbonSourceMode::NodeTrajectory && scene_nodes.is_empty())
    {
        st.ribbon_source = RibbonSourceMode::PresetWave;
    }
    ui.horizontal_wrapped(|ui| {
        if ui
            .selectable_label(st.ribbon_source == RibbonSourceMode::PresetWave, "Wave")
            .clicked()
        {
            st.ribbon_source = RibbonSourceMode::PresetWave;
        }
        if !rig_bones.is_empty()
            && ui
                .selectable_label(st.ribbon_source == RibbonSourceMode::BoneTrajectory, "Bone")
                .clicked()
        {
            st.ribbon_source = RibbonSourceMode::BoneTrajectory;
        }
        if !scene_nodes.is_empty()
            && ui
                .selectable_label(st.ribbon_source == RibbonSourceMode::NodeTrajectory, "Node")
                .clicked()
        {
            st.ribbon_source = RibbonSourceMode::NodeTrajectory;
        }
    });
    if st.ribbon_source == RibbonSourceMode::BoneTrajectory && !rig_bones.is_empty() {
        if st
            .ribbon_bone
            .is_none_or(|bid| !rig_bones.iter().any(|(id, _)| *id == bid))
        {
            st.ribbon_bone = rig_bones.first().map(|(id, _)| *id);
        }
        let label = st
            .ribbon_bone
            .and_then(|bid| rig_bones.iter().find(|(id, _)| *id == bid))
            .map(|(_, n)| n.as_str())
            .unwrap_or("Bone");
        egui::ComboBox::from_id_salt("s4_ribbon_bone_combo")
            .width(130.0)
            .selected_text(label)
            .show_ui(ui, |ui| {
                for (id, name) in &rig_bones {
                    ui.selectable_value(&mut st.ribbon_bone, Some(*id), name);
                }
            });
    } else if st.ribbon_source == RibbonSourceMode::NodeTrajectory && !scene_nodes.is_empty() {
        if st
            .ribbon_node
            .is_none_or(|nid| !scene_nodes.iter().any(|(id, _)| *id == nid))
        {
            st.ribbon_node = scene
                .selected_node
                .or_else(|| scene_nodes.first().map(|(id, _)| *id));
        }
        let label = st
            .ribbon_node
            .and_then(|nid| scene_nodes.iter().find(|(id, _)| *id == nid))
            .map(|(_, n)| n.as_str())
            .unwrap_or("Node");
        egui::ComboBox::from_id_salt("s4_ribbon_node_combo")
            .width(130.0)
            .selected_text(label)
            .show_ui(ui, |ui| {
                for (id, name) in &scene_nodes {
                    ui.selectable_value(&mut st.ribbon_node, Some(*id), name);
                }
            });
    }
    ui.horizontal_wrapped(|ui| {
        ui.add(
            egui::DragValue::new(&mut st.ribbon_width_start)
                .speed(0.01)
                .range(0.02..=2.0)
                .prefix("W0 "),
        );
        ui.add(
            egui::DragValue::new(&mut st.ribbon_width_end)
                .speed(0.01)
                .range(0.005..=2.0)
                .prefix("W1 "),
        );
        if st.ribbon_source == RibbonSourceMode::PresetWave {
            ui.add(
                egui::DragValue::new(&mut st.ribbon_length)
                    .speed(0.05)
                    .range(0.2..=8.0)
                    .prefix("L "),
            );
        }
        ui.add(
            egui::DragValue::new(&mut st.ribbon_samples)
                .range(4..=48)
                .prefix("N "),
        );
        if ui.small_button("Create").clicked() {
            let n = st.ribbon_samples.clamp(4, 48);
            let active_clip = scene
                .character_rig
                .as_ref()
                .map(|r| r.active_animation)
                .unwrap_or(0);
            let clip_dur = scene
                .character_rig
                .as_ref()
                .and_then(|r| r.animations.get(active_clip))
                .map(|c| c.duration_secs.max(0.05))
                .unwrap_or(1.0);
            let (source_bone, source_node, explicit_points) = match st.ribbon_source {
                RibbonSourceMode::BoneTrajectory if st.ribbon_bone.is_some() => {
                    (st.ribbon_bone, None, Vec::new())
                }
                RibbonSourceMode::NodeTrajectory if st.ribbon_node.is_some() => {
                    (None, st.ribbon_node, Vec::new())
                }
                _ => {
                    let pts: Vec<Vec3> = (0..n)
                        .map(|i| {
                            let t = i as f32 / (n - 1) as f32;
                            Vec3::new(
                                (t - 0.5) * st.ribbon_length,
                                0.4 + (t * std::f32::consts::PI).sin() * 0.35,
                                (t * TAU).sin() * 0.25,
                            )
                        })
                        .collect();
                    (None, None, pts)
                }
            };
            super::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::BakeProceduralRibbon {
                    params: RibbonParams {
                        name: "Procedural Ribbon".into(),
                        source_bone,
                        source_node,
                        explicit_points,
                        clip_index: active_clip,
                        start_time: 0.0,
                        end_time: clip_dur,
                        samples: n,
                        width_start: st.ribbon_width_start,
                        width_end: st.ribbon_width_end,
                        material: mat,
                        bake_visibility_track: false,
                    },
                },
            );
        }
    });

    ui.add_space(4.0);
    // 6. Alpha Billboard Card (`au-025`)
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Billboard Card")
                .strong()
                .size(11.0)
                .color(tokens::ON_SURFACE),
        );
        if ui.small_button("Options…").clicked() {
            super::open_billboard_dialog(ui.ctx());
        }
        if ui.small_button("Quick Foliage").clicked() {
            let params = tessel_core::BillboardParams {
                material: mat,
                preset: tessel_core::BillboardTexturePreset::Foliage,
                style: tessel_core::BillboardStyle::Crossed,
                ..tessel_core::BillboardParams::default()
            };
            super::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::CreateBillboardMesh {
                    name: "Foliage Billboard".into(),
                    params,
                    transform: tessel_core::Transform::default(),
                },
            );
        }
    });

    ui.ctx().data_mut(|d| d.insert_temp(state_id, st));
}

fn axis_label(axis: u8) -> &'static str {
    match axis {
        0 => "X",
        1 => "Y",
        _ => "Z",
    }
}

const ALL_CUTOUT_FACES: [tessel_core::math::CutoutFaceAxis; 6] = [
    tessel_core::math::CutoutFaceAxis::PosX,
    tessel_core::math::CutoutFaceAxis::NegX,
    tessel_core::math::CutoutFaceAxis::PosY,
    tessel_core::math::CutoutFaceAxis::NegY,
    tessel_core::math::CutoutFaceAxis::PosZ,
    tessel_core::math::CutoutFaceAxis::NegZ,
];

fn commit_generated_mesh_for_node(
    ctx: &egui::Context,
    history: &mut HistoryStack,
    scene: &mut SceneState,
    node_id: NodeId,
    name: String,
    mesh: tessel_core::LowPolyMesh,
    replace_existing: bool,
) {
    if replace_existing {
        super::exec_history(
            ctx,
            history,
            scene,
            Command::ReplaceLowPolyMesh {
                node_id,
                mesh: Box::new(mesh),
            },
        );
        return;
    }
    let source_transform = scene
        .nodes
        .get(&node_id)
        .map(|n| n.transform)
        .unwrap_or_default();
    let source_parent = scene.nodes.get(&node_id).and_then(|n| n.parent);
    let resolved_child = if scene.is_studio_workspace() {
        tessel_core::resolve_studio_child_group_for_node(scene, node_id)
    } else {
        None
    };
    let in_studio_child_group = resolved_child.is_some();
    let predicted_id = NodeId(scene.next_node_id());
    let base_cmd = Command::ImportLowPolyMesh {
        name,
        mesh: Box::new(mesh),
    };
    let create_cmd = if let Some(gp) = resolved_child {
        Command::CreateInStudioChildGroup {
            child_group_path: gp,
            parent_node: None,
            command: Box::new(base_cmd),
        }
    } else {
        base_cmd
    };
    let mut cmds = Vec::with_capacity(3);
    cmds.push(create_cmd);
    if !in_studio_child_group {
        if let Some(parent) = source_parent {
            cmds.push(Command::SetNodeParent {
                node_id: predicted_id,
                parent: Some(parent),
            });
        }
    }
    if source_transform != tessel_core::Transform::default() {
        cmds.push(Command::SetNodeTransform {
            node_id: predicted_id,
            transform: source_transform,
        });
    }
    if cmds.len() == 1 {
        if let Some(single) = cmds.pop() {
            super::exec_history(ctx, history, scene, single);
        }
    } else {
        super::exec_history(ctx, history, scene, Command::Transaction(cmds));
    }
}

fn build_ffd_preset_lattice(
    bmin: Vec3,
    bmax: Vec3,
    dims: usize,
    preset: u8,
    axis: u8,
    amount: f32,
) -> Result<tessel_core::math::FfdLattice3D, tessel_core::CoreError> {
    let d = dims.clamp(
        tessel_core::math::MIN_FFD_AXIS_POINTS,
        tessel_core::math::MAX_FFD_AXIS_POINTS,
    );
    let mut lattice = tessel_core::math::FfdLattice3D::from_bounds_identity(bmin, bmax, [d, d, d])?;
    let ext = (bmax - bmin).max(Vec3::splat(0.1));
    let denom = (d - 1) as f32;
    let prim_axis = match axis {
        0 => tessel_core::math::DeformAxis::X,
        1 => tessel_core::math::DeformAxis::Y,
        _ => tessel_core::math::DeformAxis::Z,
    };
    let prim_v = prim_axis.unit_vec();
    let (u_v, v_v) = prim_axis.perp_axes();
    let prim_span = prim_axis.component(ext);
    let u_span = ext.dot(u_v.abs());
    let v_span = ext.dot(v_v.abs());

    for ix in 0..d {
        let fx = ix as f32 / denom;
        for iy in 0..d {
            let fy = iy as f32 / denom;
            for iz in 0..d {
                let fz = iz as f32 / denom;
                let (fp, fu, fv) = match axis {
                    0 => (fx, fy, fz),
                    1 => (fy, fz, fx),
                    _ => (fz, fx, fy),
                };
                let delta = match preset {
                    // Shear perpendicular U linearly along primary axis
                    0 => u_v * ((fp - 0.5) * amount * u_span),
                    // Bulge radially outward at mid-span along primary axis
                    1 => {
                        let w = (std::f32::consts::PI * fp).sin();
                        (u_v * ((fu - 0.5) * u_span) + v_v * ((fv - 0.5) * v_span)) * (amount * w)
                    }
                    // Pinch radially inward at mid-span along primary axis
                    2 => {
                        let w = (std::f32::consts::PI * fp).sin();
                        (u_v * ((fu - 0.5) * u_span) + v_v * ((fv - 0.5) * v_span))
                            * (-amount * 0.5 * w)
                    }
                    // Crown / Arch along primary axis over U span
                    _ => {
                        let w = (std::f32::consts::PI * fu).sin();
                        prim_v * (amount * w * prim_span * 0.5)
                    }
                };
                if delta.length_squared() > 1e-10 {
                    lattice.offset_control_point(ix, iy, iz, delta)?;
                }
            }
        }
    }
    Ok(lattice)
}

/// Low-Poly Mesh Deformers & Pipeline (`S4`: Taper, Bend, Join, Set Origin, Cleanup, Preflight).
pub fn show_mesh_deformers_and_pipeline_section(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    node_id: NodeId,
) {
    let state_id = egui::Id::new(("s4_deformer_ui", scene.scene_uid(), node_id));
    let mut st = ui
        .ctx()
        .data(|d| d.get_temp::<DeformerUiState>(state_id))
        .unwrap_or_default();

    // 1. Taper
    ui.label(
        RichText::new("Taper")
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    );
    ui.horizontal_wrapped(|ui| {
        for ax in 0u8..3 {
            if ui
                .selectable_label(st.taper_axis == ax, axis_label(ax))
                .clicked()
            {
                st.taper_axis = ax;
            }
        }
        ui.add(
            egui::DragValue::new(&mut st.taper_start)
                .speed(0.05)
                .range(0.05..=4.0)
                .prefix("S0 "),
        );
        ui.add(
            egui::DragValue::new(&mut st.taper_end)
                .speed(0.05)
                .range(0.05..=4.0)
                .prefix("S1 "),
        );
        if ui.small_button("Apply").clicked() {
            super::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::TaperLowPolyMesh {
                    node_id,
                    axis: st.taper_axis,
                    start_scale: st.taper_start,
                    end_scale: st.taper_end,
                },
            );
        }
    });

    ui.add_space(4.0);
    // 2. Bend
    ui.label(
        RichText::new("Bend")
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    );
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Along").size(10.5));
        for ax in 0u8..3 {
            if ui
                .selectable_label(st.bend_axis == ax, axis_label(ax))
                .clicked()
            {
                st.bend_axis = ax;
                if st.bend_curve_axis == ax {
                    st.bend_curve_axis = (ax + 1) % 3;
                }
            }
        }
        ui.label(RichText::new("To").size(10.5));
        for ax in 0u8..3 {
            if ax != st.bend_axis
                && ui
                    .selectable_label(st.bend_curve_axis == ax, axis_label(ax))
                    .clicked()
            {
                st.bend_curve_axis = ax;
            }
        }
        ui.add(
            egui::DragValue::new(&mut st.bend_angle_deg)
                .speed(1.0)
                .range(-360.0..=360.0)
                .suffix("°"),
        );
        if ui.small_button("Apply").clicked() {
            super::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::BendLowPolyMesh {
                    node_id,
                    bend_axis: st.bend_axis,
                    curve_axis: st.bend_curve_axis,
                    angle_rad: st.bend_angle_deg.to_radians(),
                },
            );
        }
    });

    ui.add_space(4.0);
    // 2b. Twist (Nonlinear Deform)
    ui.label(
        RichText::new("Twist (Nonlinear)")
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    );
    ui.horizontal_wrapped(|ui| {
        for ax in 0u8..3 {
            if ui
                .selectable_label(st.twist_axis == ax, axis_label(ax))
                .clicked()
            {
                st.twist_axis = ax;
            }
        }
        ui.add(
            egui::DragValue::new(&mut st.twist_angle_deg)
                .speed(1.0)
                .range(-720.0..=720.0)
                .suffix("°"),
        );
        if ui.small_button("Apply").clicked() {
            if let Some(mesh) = scene.lowpoly_meshes.get(&node_id).cloned() {
                let axis = match st.twist_axis {
                    0 => tessel_core::math::DeformAxis::X,
                    1 => tessel_core::math::DeformAxis::Y,
                    _ => tessel_core::math::DeformAxis::Z,
                };
                match tessel_core::math::deform_mesh_twist(
                    &mesh,
                    &tessel_core::math::TwistDeformParams {
                        axis,
                        max_angle_rad: st.twist_angle_deg.to_radians(),
                        origin_fraction: 0.5,
                    },
                ) {
                    Ok(deformed) => {
                        super::exec_history(
                            ui.ctx(),
                            history,
                            scene,
                            Command::ReplaceLowPolyMesh {
                                node_id,
                                mesh: Box::new(deformed),
                            },
                        );
                    }
                    Err(err) => super::push_ui_error(ui.ctx(), format!("Twist failed: {err}")),
                }
            }
        }
    });

    ui.add_space(4.0);
    // 2c. Displace Noise
    ui.label(
        RichText::new("Displace Noise")
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    );
    ui.horizontal_wrapped(|ui| {
        for (kind, lbl) in [
            (tessel_core::DisplaceNoiseKind::Perlin, "Perlin"),
            (tessel_core::DisplaceNoiseKind::Simplex, "Simplex"),
        ] {
            if ui
                .selectable_label(st.displace_noise == kind, lbl)
                .clicked()
            {
                st.displace_noise = kind;
            }
        }
        for (dir, lbl) in [
            (tessel_core::DisplaceDirection::Normal, "Nrm"),
            (tessel_core::DisplaceDirection::Xyz, "XYZ"),
        ] {
            if ui.selectable_label(st.displace_dir == dir, lbl).clicked() {
                st.displace_dir = dir;
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.add(
            egui::DragValue::new(&mut st.displace_strength)
                .speed(0.01)
                .range(-10.0..=10.0)
                .prefix("Str "),
        );
        ui.add(
            egui::DragValue::new(&mut st.displace_scale)
                .speed(0.05)
                .range(0.01..=100.0)
                .prefix("Scl "),
        );
        ui.add(
            egui::DragValue::new(&mut st.displace_octaves)
                .range(1..=6)
                .prefix("Oct "),
        );
        ui.add(
            egui::DragValue::new(&mut st.displace_seed)
                .range(0..=9999)
                .prefix("Seed "),
        );
        if ui.small_button("Apply").clicked() {
            super::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::DisplaceMeshNoise {
                    node_id,
                    params: tessel_core::DisplaceNoiseParams {
                        strength: st.displace_strength,
                        scale: st.displace_scale,
                        octaves: st.displace_octaves,
                        persistence: 0.5,
                        lacunarity: 2.0,
                        seed: st.displace_seed,
                        noise_type: st.displace_noise,
                        direction: st.displace_dir,
                        vertex_ids: None,
                    },
                },
            );
        }
    });

    ui.add_space(4.0);
    // 2d. Solidify Shell
    ui.label(
        RichText::new("Solidify Shell")
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    );
    ui.horizontal_wrapped(|ui| {
        ui.add(
            egui::DragValue::new(&mut st.solidify_thickness)
                .speed(0.005)
                .range(0.001..=5.0)
                .prefix("Thk "),
        );
        ui.add(
            egui::DragValue::new(&mut st.solidify_offset)
                .speed(0.05)
                .range(-1.0..=1.0)
                .prefix("Off "),
        );
        ui.checkbox(&mut st.solidify_rim_bridge, "Rim");
        if ui.small_button("Apply").clicked() {
            if let Some(mesh) = scene.lowpoly_meshes.get(&node_id).cloned() {
                match tessel_core::math::solidify_mesh_shell(
                    &mesh,
                    &tessel_core::math::ShellSolidifyParams {
                        thickness: st.solidify_thickness,
                        offset: st.solidify_offset,
                        miter_limit: 2.5,
                        rim_bridge: st.solidify_rim_bridge,
                        inner_material: None,
                    },
                ) {
                    Ok(res) => {
                        let tier_cap = scene
                            .render_ref_for_node(node_id)
                            .map(|e| e.type_file)
                            .unwrap_or_else(|| scene.single_asset_type_file())
                            .max_triangles_per_mesh();
                        if tier_cap > 0 && res.mesh.triangle_count() > tier_cap {
                            super::push_ui_error(
                                ui.ctx(),
                                format!(
                                    "Solidify Shell produces {} tris, exceeding active tier cap ({tier_cap}).",
                                    res.mesh.triangle_count()
                                ),
                            );
                        } else {
                            super::exec_history(
                                ui.ctx(),
                                history,
                                scene,
                                Command::ReplaceLowPolyMesh {
                                    node_id,
                                    mesh: Box::new(res.mesh),
                                },
                            );
                        }
                    }
                    Err(err) => {
                        super::push_ui_error(ui.ctx(), format!("Solidify failed: {err}"));
                    }
                }
            }
        }
    });

    ui.add_space(4.0);
    // 3. Join another Low-Poly Mesh
    let other_meshes: Vec<(NodeId, String)> = scene
        .lowpoly_meshes
        .keys()
        .filter(|&&id| id != node_id)
        .filter_map(|&id| scene.nodes.get(&id).map(|n| (id, n.name.clone())))
        .collect();
    if !other_meshes.is_empty() {
        if st
            .join_source
            .is_none_or(|sid| !other_meshes.iter().any(|(id, _)| *id == sid))
        {
            st.join_source = other_meshes.first().map(|(id, _)| *id);
        }
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Join")
                    .strong()
                    .size(11.0)
                    .color(tokens::ON_SURFACE),
            );
            let sel_label = st
                .join_source
                .and_then(|sid| other_meshes.iter().find(|(id, _)| *id == sid))
                .map(|(_, name)| name.as_str())
                .unwrap_or("Select mesh");
            egui::ComboBox::from_id_salt(("s4_join_mesh_combo", node_id))
                .width(105.0)
                .selected_text(sel_label)
                .show_ui(ui, |ui| {
                    for (id, name) in &other_meshes {
                        ui.selectable_value(&mut st.join_source, Some(*id), name);
                    }
                });
            if ui.small_button("Join").clicked() {
                if let Some(src_id) = st.join_source {
                    super::exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::JoinLowPolyMeshes {
                            target_node_id: node_id,
                            source_node_ids: vec![src_id],
                        },
                    );
                }
            }
        });
        ui.add_space(4.0);
    } else {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Join")
                    .strong()
                    .size(11.0)
                    .color(tokens::ON_SURFACE),
            );
            ui.label(
                RichText::new("Add another low-poly mesh to join")
                    .size(10.5)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
        });
        ui.add_space(4.0);
    }

    // 4. Set Origin
    ui.label(
        RichText::new("Set Origin")
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    );
    ui.horizontal_wrapped(|ui| {
        if ui.small_button("Bounds Center").clicked() {
            if let Some(mesh) = scene.lowpoly_meshes.get(&node_id) {
                let (mn, mx) = mesh.bounds();
                let center = (mn + mx) * 0.5;
                if center.is_finite() {
                    super::exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::SetMeshOrigin {
                            node_id,
                            origin_local: center,
                        },
                    );
                }
            }
        }
        if ui.small_button("Bottom Center").clicked() {
            if let Some(mesh) = scene.lowpoly_meshes.get(&node_id) {
                let (mn, mx) = mesh.bounds();
                let bottom = Vec3::new((mn.x + mx.x) * 0.5, mn.y, (mn.z + mx.z) * 0.5);
                if bottom.is_finite() {
                    super::exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::SetMeshOrigin {
                            node_id,
                            origin_local: bottom,
                        },
                    );
                }
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.add(
            egui::DragValue::new(&mut st.custom_origin[0])
                .speed(0.05)
                .prefix("X "),
        );
        ui.add(
            egui::DragValue::new(&mut st.custom_origin[1])
                .speed(0.05)
                .prefix("Y "),
        );
        ui.add(
            egui::DragValue::new(&mut st.custom_origin[2])
                .speed(0.05)
                .prefix("Z "),
        );
        if ui.small_button("Apply").clicked() {
            let origin_local = Vec3::from_array(st.custom_origin);
            if origin_local.is_finite() {
                super::exec_history(
                    ui.ctx(),
                    history,
                    scene,
                    Command::SetMeshOrigin {
                        node_id,
                        origin_local,
                    },
                );
            }
        }
    });

    ui.add_space(4.0);
    // 5. Cleanup & Preflight
    ui.horizontal_wrapped(|ui| {
        ui.add(
            egui::DragValue::new(&mut st.cleanup_weld_eps)
                .speed(0.0005)
                .range(0.00001..=0.1)
                .prefix("Weld "),
        );
        if ui
            .small_button("Cleanup")
            .on_hover_text("Weld vertices, drop degenerate faces, recompute UVs")
            .clicked()
        {
            super::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::CleanupMesh {
                    node_id,
                    weld_epsilon: st.cleanup_weld_eps,
                },
            );
        }
    });
    let active_preflight_tier = scene.active_type_file();
    if st.preflight_tier != Some(active_preflight_tier) {
        st.preflight_max_tris = scene.active_preflight_max_triangles();
        st.preflight_tier = Some(active_preflight_tier);
    }
    ui.horizontal_wrapped(|ui| {
        ui.add(
            egui::DragValue::new(&mut st.preflight_max_tris)
                .speed(100.0)
                .range(100..=tessel_core::ABSOLUTE_POLYGUARD_MAX_TRIANGLES)
                .prefix("Max Tris "),
        );
        if ui
            .small_button("Preflight")
            .on_hover_text("Run export preflight checks across the scene")
            .clicked()
        {
            let report = preflight_check_scene(scene, st.preflight_max_tris);
            let fails = report
                .issues
                .iter()
                .filter(|i| i.severity == PreflightSeverity::Fail)
                .count();
            let warns = report
                .issues
                .iter()
                .filter(|i| i.severity == PreflightSeverity::Warn)
                .count();
            let mut lines = Vec::new();
            if report.issues.is_empty() {
                lines.push(format!(
                    "Preflight PASS ({} / {} tris)",
                    report.total_triangles, report.max_triangles
                ));
            } else {
                lines.push(format!(
                    "Preflight: {fails} fail, {warns} warn ({} / {} tris)",
                    report.total_triangles, report.max_triangles
                ));
                for issue in &report.issues {
                    let tag = match issue.severity {
                        PreflightSeverity::Fail => "FAIL",
                        PreflightSeverity::Warn => "WARN",
                        PreflightSeverity::Pass => "PASS",
                    };
                    lines.push(format!("[{tag}] {}", issue.message));
                }
            }
            ui.ctx().data_mut(|d| {
                d.insert_temp(
                    egui::Id::new(("s4_preflight_summary", scene.scene_uid())),
                    lines.join("\n"),
                );
            });
        }
    });
    if let Some(summary) = ui
        .ctx()
        .data(|d| d.get_temp::<String>(egui::Id::new(("s4_preflight_summary", scene.scene_uid()))))
    {
        ui.label(
            RichText::new(summary)
                .size(10.5)
                .color(tokens::ON_SURFACE_VARIANT),
        );
    }

    ui.add_space(6.0);
    ui.separator();
    ui.add_space(4.0);

    // 6. Live Mirror-X & Non-Destructive Modifier Stack (`au-023`, `au-024`)
    ui.checkbox(&mut scene.lowpoly_mirror_x, "Live Mirror-X (Symmetry)")
        .on_hover_text(
            "Enable live X-mirror symmetry for Edit Mode, Extrude, Inset, Paint & Sculpt",
        );

    ui.add_space(4.0);
    ui.label(
        RichText::new("Modifier Stack")
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    );
    ui.horizontal_wrapped(|ui| {
        ui.add(
            egui::DragValue::new(&mut st.mod_solidify_thickness)
                .speed(0.005)
                .range(0.005..=2.0)
                .prefix("Sol "),
        );
        ui.add(
            egui::DragValue::new(&mut st.mod_decimate_ratio)
                .speed(0.02)
                .range(0.1..=0.95)
                .prefix("Dec "),
        );
    });
    ui.horizontal_wrapped(|ui| {
        if ui.small_button("+ Mirror").clicked() {
            super::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::AddMeshModifier {
                    node_id,
                    modifier: tessel_core::MeshModifier::Mirror {
                        axis: st.mod_mirror_axis,
                        enabled: true,
                    },
                },
            );
        }
        if ui.small_button("+ Bevel").clicked() {
            super::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::AddMeshModifier {
                    node_id,
                    modifier: tessel_core::MeshModifier::Bevel {
                        width: st.mod_bevel_width,
                        enabled: true,
                    },
                },
            );
        }
        if ui.small_button("+ Solidify").clicked() {
            super::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::AddMeshModifier {
                    node_id,
                    modifier: tessel_core::MeshModifier::Solidify {
                        thickness: st.mod_solidify_thickness,
                        enabled: true,
                    },
                },
            );
        }
        if ui.small_button("+ Decimate").clicked() {
            super::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::AddMeshModifier {
                    node_id,
                    modifier: tessel_core::MeshModifier::Decimate {
                        ratio: st.mod_decimate_ratio,
                        enabled: true,
                    },
                },
            );
        }
    });
    let modifiers_snapshot = scene
        .lowpoly_meshes
        .get(&node_id)
        .map(|m| m.modifiers.clone())
        .unwrap_or_default();
    if modifiers_snapshot.is_empty() {
        ui.label(
            RichText::new("No modifiers in stack.")
                .size(10.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
    } else {
        let mod_count = modifiers_snapshot.len();
        let mut pending_mod_cmd: Option<Command> = None;
        for (idx, m) in modifiers_snapshot.iter().enumerate() {
            let desc = match *m {
                tessel_core::MeshModifier::Mirror { axis, enabled } => {
                    format!(
                        "Mirror ({}) {}",
                        axis_label(axis),
                        if enabled { "" } else { "[off]" }
                    )
                }
                tessel_core::MeshModifier::Bevel { width, enabled } => {
                    format!("Bevel ({width:.2}) {}", if enabled { "" } else { "[off]" })
                }
                tessel_core::MeshModifier::Solidify { thickness, enabled } => {
                    format!(
                        "Solidify ({thickness:.2}) {}",
                        if enabled { "" } else { "[off]" }
                    )
                }
                tessel_core::MeshModifier::Decimate { ratio, enabled } => {
                    format!(
                        "Decimate ({ratio:.2}) {}",
                        if enabled { "" } else { "[off]" }
                    )
                }
            };
            ui.push_id(("mod_row", idx), |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{}. {desc}", idx + 1)).size(10.5));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .small_button("×")
                            .on_hover_text("Remove modifier")
                            .clicked()
                            && pending_mod_cmd.is_none()
                        {
                            pending_mod_cmd = Some(Command::RemoveMeshModifier {
                                node_id,
                                index: idx,
                            });
                        }
                        if ui
                            .add_enabled(idx + 1 < mod_count, egui::Button::new("↓").small())
                            .on_hover_text("Move modifier down")
                            .clicked()
                            && pending_mod_cmd.is_none()
                        {
                            pending_mod_cmd = Some(Command::MoveMeshModifier {
                                node_id,
                                from_index: idx,
                                to_index: idx + 1,
                            });
                        }
                        if ui
                            .add_enabled(idx > 0, egui::Button::new("↑").small())
                            .on_hover_text("Move modifier up")
                            .clicked()
                            && pending_mod_cmd.is_none()
                        {
                            pending_mod_cmd = Some(Command::MoveMeshModifier {
                                node_id,
                                from_index: idx,
                                to_index: idx - 1,
                            });
                        }
                    });
                });
            });
        }
        if ui
            .small_button("Apply All Modifiers")
            .on_hover_text("Evaluate and bake all enabled modifiers into base geometry")
            .clicked()
            && pending_mod_cmd.is_none()
        {
            pending_mod_cmd = Some(Command::ApplyMeshModifiers { node_id });
        }
        if let Some(cmd) = pending_mod_cmd {
            super::exec_history(ui.ctx(), history, scene, cmd);
        }
    }

    ui.add_space(6.0);
    ui.separator();
    ui.add_space(4.0);

    // 7. CSG Boolean & Bridge/Stitch (`au-024`)
    ui.label(
        RichText::new("CSG Boolean")
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    );
    if other_meshes.is_empty() {
        ui.label(
            RichText::new("Add a second Low-Poly mesh for Boolean / Bridge.")
                .size(10.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
    } else {
        if st
            .csg_operand
            .is_none_or(|oid| !other_meshes.iter().any(|(id, _)| *id == oid))
        {
            st.csg_operand = other_meshes.first().map(|(id, _)| *id);
        }
        let op_lbl = st
            .csg_operand
            .and_then(|oid| other_meshes.iter().find(|(id, _)| *id == oid))
            .map(|(_, name)| name.as_str())
            .unwrap_or("Operand");
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt(("ux4_csg_operand", node_id))
                .width(105.0)
                .selected_text(op_lbl)
                .show_ui(ui, |ui| {
                    for (id, name) in &other_meshes {
                        ui.selectable_value(&mut st.csg_operand, Some(*id), name);
                    }
                });
            for (lbl, op) in [
                ("Union", tessel_core::CsgOperation::Union),
                ("Diff", tessel_core::CsgOperation::Difference),
                ("Isect", tessel_core::CsgOperation::Intersection),
            ] {
                if ui.selectable_label(st.csg_op == op, lbl).clicked() {
                    st.csg_op = op;
                }
            }
        });
        ui.horizontal(|ui| {
            ui.checkbox(&mut st.csg_delete_operand, "Delete Operand");
            if ui.small_button("Run Boolean").clicked() {
                if let Some(operand_node_id) = st.csg_operand {
                    super::exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::BooleanLowPolyMesh {
                            target_node_id: node_id,
                            operand_node_id,
                            operation: st.csg_op,
                            delete_operand: st.csg_delete_operand,
                            output_name: None,
                        },
                    );
                }
            }
        });
    }

    ui.add_space(4.0);
    ui.label(
        RichText::new("Bridge / Stitch")
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    );
    if st
        .bridge_other
        .is_some_and(|oid| !other_meshes.iter().any(|(id, _)| *id == oid))
    {
        st.bridge_other = None;
    }
    let bridge_tier = scene
        .render_ref_for_node(node_id)
        .map(|e| e.type_file)
        .unwrap_or_else(|| scene.single_asset_type_file());
    let allow_sdf_remesh = !bridge_tier.is_poly() || bridge_tier.allows_volumetric_sdf_remesh();
    if !allow_sdf_remesh && st.bridge_mode == tessel_core::MeshBridgeMode::VoxelRemesh {
        st.bridge_mode = tessel_core::MeshBridgeMode::EdgeLoop;
    }
    let bridge_lbl = st
        .bridge_other
        .and_then(|oid| other_meshes.iter().find(|(id, _)| *id == oid))
        .map(|(_, name)| name.as_str())
        .unwrap_or("Self (same mesh)");
    ui.horizontal_wrapped(|ui| {
        egui::ComboBox::from_id_salt(("ux4_bridge_other", node_id))
            .width(115.0)
            .selected_text(bridge_lbl)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut st.bridge_other, None, "Self (same mesh)");
                for (id, name) in &other_meshes {
                    ui.selectable_value(&mut st.bridge_other, Some(*id), name);
                }
            });
        if ui
            .selectable_label(
                st.bridge_mode == tessel_core::MeshBridgeMode::EdgeLoop,
                "EdgeLoop (Poly)",
            )
            .clicked()
        {
            st.bridge_mode = tessel_core::MeshBridgeMode::EdgeLoop;
        }
        ui.add_enabled_ui(allow_sdf_remesh, |ui| {
            if ui
                .selectable_label(
                    st.bridge_mode == tessel_core::MeshBridgeMode::VoxelRemesh,
                    "SDF Remesh (Volumetric)",
                )
                .on_hover_text(if allow_sdf_remesh {
                    "Volumetric voxel-grid SDF union & remesh (available on Low-Mid-Poly..Mid-High-Poly)"
                } else {
                    "Volumetric SDF Remesh is restricted from pure Low-Poly tier (use EdgeLoop stitching or upgrade tier)"
                })
                .clicked()
            {
                st.bridge_mode = tessel_core::MeshBridgeMode::VoxelRemesh;
            }
        });
    });
    ui.horizontal_wrapped(|ui| {
        if st.bridge_mode == tessel_core::MeshBridgeMode::EdgeLoop {
            ui.add(
                egui::DragValue::new(&mut st.bridge_segments)
                    .range(1..=tessel_core::MAX_BRIDGE_SEGMENTS)
                    .prefix("Seg "),
            );
            ui.add(
                egui::DragValue::new(&mut st.bridge_smoothness)
                    .speed(0.02)
                    .range(0.0..=1.0)
                    .prefix("Smooth "),
            );
        } else {
            ui.add(
                egui::DragValue::new(&mut st.bridge_resolution)
                    .range(
                        tessel_core::MIN_BRIDGE_REMESH_RESOLUTION
                            ..=tessel_core::MAX_BRIDGE_REMESH_RESOLUTION,
                    )
                    .prefix("Res "),
            );
            ui.add(
                egui::DragValue::new(&mut st.bridge_blend_radius)
                    .speed(0.01)
                    .range(0.0..=2.0)
                    .prefix("Blend "),
            );
        }
        if st.bridge_other.is_some() {
            ui.checkbox(&mut st.bridge_delete_other, "Del Other");
        }
        if ui.small_button("Run Bridge").clicked() {
            let params = tessel_core::MeshBridgeParams {
                mode: st.bridge_mode,
                segments: st.bridge_segments,
                smoothness: st.bridge_smoothness,
                resolution: st.bridge_resolution,
                blend_radius: st.bridge_blend_radius,
                ..tessel_core::MeshBridgeParams::default()
            };
            let tier_cap = Some(bridge_tier.max_triangles_per_mesh()).filter(|&c| c > 0);
            let blocked = scene
                .lowpoly_meshes
                .get(&node_id)
                .is_some_and(|target_mesh| {
                    let other_mesh = st
                        .bridge_other
                        .and_then(|oid| scene.lowpoly_meshes.get(&oid))
                        .map(|m| m.as_ref());
                    let report = tessel_core::evaluate_bridge_remesh_guard(
                        target_mesh,
                        other_mesh,
                        &params,
                        tier_cap,
                    );
                    super::report_polyguard_warnings(ui.ctx(), &report)
                });
            if !blocked {
                super::exec_history(
                    ui.ctx(),
                    history,
                    scene,
                    Command::BridgeLowPolyMeshes {
                        target_node_id: node_id,
                        other_node_id: st.bridge_other,
                        params,
                        delete_other: st.bridge_other.is_some() && st.bridge_delete_other,
                        output_name: None,
                    },
                );
            }
        }
    });

    ui.add_space(6.0);
    ui.separator();
    ui.add_space(4.0);

    // 8. Auto-Unwrap UV (`au-026`)
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Auto-Unwrap UV")
                .strong()
                .size(11.0)
                .color(tokens::ON_SURFACE),
        );
        if ui.small_button("Dialog…").clicked() {
            super::open_auto_unwrap_dialog(ui.ctx());
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.add(
            egui::DragValue::new(&mut st.unwrap_angle_deg)
                .speed(1.0)
                .range(
                    tessel_core::MIN_AUTO_UNWRAP_ANGLE_DEG..=tessel_core::MAX_AUTO_UNWRAP_ANGLE_DEG,
                )
                .suffix("°")
                .prefix("Ang "),
        );
        ui.add(
            egui::DragValue::new(&mut st.unwrap_margin)
                .speed(0.002)
                .range(0.0..=tessel_core::MAX_AUTO_UNWRAP_MARGIN)
                .prefix("Mrg "),
        );
        ui.checkbox(&mut st.unwrap_conformal, "LSCM");
        if ui.small_button("Unwrap").clicked() {
            let params = tessel_core::AutoUnwrapParams {
                angle_limit_deg: st.unwrap_angle_deg,
                island_margin: st.unwrap_margin,
                conformal: st.unwrap_conformal,
                ..tessel_core::AutoUnwrapParams::default()
            };
            super::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::AutoUnwrapMesh { node_id, params },
            );
            if let Some(m) = scene.lowpoly_meshes.get(&node_id) {
                let audit = tessel_core::audit_mesh_uvs(m);
                st.unwrap_report = Some(format!(
                    "UV: {} faces, {} overlaps, {:.1}% cov",
                    audit.face_count,
                    audit.overlapping_triangles,
                    audit.uv_coverage * 100.0
                ));
            }
        }
    });
    if let Some(ref rep) = st.unwrap_report {
        ui.label(RichText::new(rep).size(10.0).color(tokens::PRIMARY));
    }

    ui.add_space(6.0);
    ui.separator();
    ui.add_space(4.0);
    let node_tier = scene
        .render_ref_for_node(node_id)
        .map(|e| e.type_file)
        .unwrap_or_else(|| scene.single_asset_type_file());
    let tier_max_tris = Some(node_tier.max_triangles_per_mesh()).filter(|&c| c > 0);
    let allow_sdf_cutout = !node_tier.is_poly() || node_tier.allows_volumetric_sdf_remesh();
    let allow_morph_bake = !node_tier.is_poly() || node_tier.allows_morph_targets();

    ui.add_space(4.0);
    // 2e. Knife Cut (`PL-07`)
    ui.label(
        RichText::new("Knife Cut")
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    );
    ui.horizontal_wrapped(|ui| {
        for face in ALL_CUTOUT_FACES {
            if ui
                .selectable_label(st.knife_face == face, face.as_str())
                .clicked()
            {
                st.knife_face = face;
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        for (prof, lbl) in [
            (tessel_core::math::GrooveProfileKind::VGroove, "V"),
            (tessel_core::math::GrooveProfileKind::UGroove, "U"),
        ] {
            if ui.selectable_label(st.knife_profile == prof, lbl).clicked() {
                st.knife_profile = prof;
            }
        }
        for (preset, lbl) in [(0u8, "Line"), (1, "S-Curve"), (2, "Diag")] {
            if ui
                .selectable_label(st.knife_path_preset == preset, lbl)
                .clicked()
            {
                st.knife_path_preset = preset;
            }
        }
        ui.add(
            egui::DragValue::new(&mut st.knife_depth)
                .speed(0.005)
                .range(0.005..=2.0)
                .prefix("Dep "),
        );
        ui.add(
            egui::DragValue::new(&mut st.knife_angle_deg)
                .speed(1.0)
                .range(5.0..=160.0)
                .suffix("°"),
        );
        ui.add(
            egui::DragValue::new(&mut st.knife_taper)
                .speed(0.01)
                .range(0.0..=0.49)
                .prefix("Tap "),
        );
        ui.checkbox(&mut st.knife_replace, "Replace")
            .on_hover_text("Replace selected mesh instead of creating a new engraved block");
        if ui.small_button("Apply").clicked() {
            if let Some(mesh) = scene.lowpoly_meshes.get(&node_id).cloned() {
                let (lo, hi) = mesh.bounds();
                let host_center = (lo + hi) * 0.5;
                let host_half_extents = ((hi - lo) * 0.5).max(Vec3::splat(0.05));
                let (u_ax, v_ax, _) = st.knife_face.basis();
                let eu = u_ax.abs().dot(host_half_extents).max(0.05);
                let ev = v_ax.abs().dot(host_half_extents).max(0.05);
                let points_2d = match st.knife_path_preset {
                    1 => vec![
                        Vec2::new(-0.65 * eu, -0.35 * ev),
                        Vec2::new(-0.20 * eu, 0.35 * ev),
                        Vec2::new(0.20 * eu, -0.35 * ev),
                        Vec2::new(0.65 * eu, 0.35 * ev),
                    ],
                    2 => vec![
                        Vec2::new(-0.60 * eu, -0.60 * ev),
                        Vec2::new(0.60 * eu, 0.60 * ev),
                    ],
                    _ => vec![Vec2::new(-0.65 * eu, 0.0), Vec2::new(0.65 * eu, 0.0)],
                };
                match tessel_core::math::generate_knife_cut_mesh(
                    &tessel_core::math::KnifeCutParams {
                        host_center,
                        host_half_extents,
                        face_axis: st.knife_face,
                        points_2d,
                        profile: st.knife_profile,
                        max_depth: st.knife_depth,
                        half_width: None,
                        blade_angle_deg: st.knife_angle_deg,
                        tip_taper: st.knife_taper,
                        lip_ridge_height: 0.0,
                        subdivisions_per_segment: 4,
                        material: scene.active_color,
                        max_triangles: tier_max_tris,
                    },
                ) {
                    Ok(res) => {
                        let base_name = scene
                            .nodes
                            .get(&node_id)
                            .map(|n| format!("{}_KnifeCut", n.name))
                            .unwrap_or_else(|| "EngravedBlock".to_string());
                        commit_generated_mesh_for_node(
                            ui.ctx(),
                            history,
                            scene,
                            node_id,
                            base_name,
                            res.mesh,
                            st.knife_replace,
                        );
                    }
                    Err(err) => {
                        super::push_ui_error(ui.ctx(), format!("Knife Cut failed: {err}"));
                    }
                }
            }
        }
    });

    ui.add_space(4.0);
    // 2f. SDF Cutout (`PL-07`, strictly gated by `tier.allows_volumetric_sdf_remesh()`)
    ui.label(
        RichText::new("SDF Cutout")
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    );
    if !allow_sdf_cutout {
        ui.label(
            RichText::new(
                "SDF Cutout requires Low-Mid-Poly or higher tier (volumetric SDF remesh is disabled on Low-Poly).",
            )
            .size(9.5)
            .color(tokens::ON_SURFACE_VARIANT),
        );
    }
    ui.add_enabled_ui(allow_sdf_cutout, |ui| {
        ui.horizontal_wrapped(|ui| {
            for (kind_id, lbl) in [
                (0u8, "Box"),
                (1, "Cyl"),
                (2, "Sphere"),
                (3, "Organic"),
                (4, "Slit"),
            ] {
                if ui
                    .selectable_label(st.sdf_cut_kind == kind_id, lbl)
                    .clicked()
                {
                    st.sdf_cut_kind = kind_id;
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            for face in ALL_CUTOUT_FACES {
                if ui
                    .selectable_label(st.sdf_face == face, face.as_str())
                    .clicked()
                {
                    st.sdf_face = face;
                }
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.add(
                egui::DragValue::new(&mut st.sdf_radius)
                    .speed(0.01)
                    .range(0.02..=5.0)
                    .prefix("Rad "),
            );
            if st.sdf_cut_kind == 1 || st.sdf_cut_kind == 2 {
                ui.add(
                    egui::DragValue::new(&mut st.sdf_fraction)
                        .speed(0.02)
                        .range(0.05..=0.95)
                        .prefix("Frac "),
                );
            }
            ui.add(
                egui::DragValue::new(&mut st.sdf_smooth_k)
                    .speed(0.005)
                    .range(0.0..=1.0)
                    .prefix("Smooth "),
            );
            ui.add(
                egui::DragValue::new(&mut st.sdf_resolution)
                    .range(8..=tessel_core::math::MAX_SDF_LOCAL_AXIS_RES)
                    .prefix("Res "),
            );
            ui.checkbox(&mut st.sdf_replace, "Replace")
                .on_hover_text("Replace selected mesh instead of creating a new cutout block");
            if ui.small_button("Apply").clicked() {
                if let Some(mesh) = scene.lowpoly_meshes.get(&node_id).cloned() {
                    let (lo, hi) = mesh.bounds();
                    let host_center = (lo + hi) * 0.5;
                    let host_half_extents = ((hi - lo) * 0.5).max(Vec3::splat(0.05));
                    let (u_ax, v_ax, n_ax) = st.sdf_face.basis();
                    let u_ext = u_ax.abs().dot(host_half_extents).max(0.05);
                    let v_ext = v_ax.abs().dot(host_half_extents).max(0.05);
                    let face_dist = st.sdf_face.face_coord(host_half_extents);
                    let face_pos = n_ax * (face_dist * 0.75);
                    let rad = st.sdf_radius.max(0.02);
                    let cutout = match st.sdf_cut_kind {
                        1 => tessel_core::math::SdfCutoutKind::CylinderFraction {
                            face_axis: st.sdf_face,
                            center_uv: [0.0, 0.0],
                            radius: rad,
                            fraction: st.sdf_fraction.clamp(0.05, 0.95),
                            axis_length: (v_ext * 1.4).max(0.1),
                        },
                        2 => tessel_core::math::SdfCutoutKind::SphereFraction {
                            face_axis: st.sdf_face,
                            center_uv: [0.0, 0.0],
                            radius: rad,
                            fraction: st.sdf_fraction.clamp(0.05, 0.95),
                        },
                        3 => tessel_core::math::SdfCutoutKind::Organic {
                            base: Box::new(tessel_core::math::OrganicCutoutBase::Sphere {
                                center: face_pos,
                                radius: rad,
                            }),
                            noise_amplitude: (rad * 0.25).max(0.02),
                            noise_frequency: 3.0,
                            octaves: 3,
                            seed: 42,
                        },
                        4 => tessel_core::math::SdfCutoutKind::ThinSlit {
                            curve_points: vec![
                                face_pos - u_ax * (u_ext * 0.55),
                                face_pos + u_ax * (u_ext * 0.55),
                            ],
                            slit_width: (rad * 0.25).clamp(0.02, 0.5),
                            depth: (rad * 0.8).max(0.04),
                        },
                        _ => tessel_core::math::SdfCutoutKind::Box {
                            center: face_pos,
                            half_extents: Vec3::splat(rad),
                            corner_radius: st.sdf_smooth_k.min(rad * 0.4),
                        },
                    };
                    match tessel_core::math::generate_sdf_cutout_mesh(
                        &tessel_core::math::SdfCutoutParams {
                            host_center,
                            host_half_extents,
                            cutout,
                            smooth_k: st.sdf_smooth_k,
                            local_resolution: st.sdf_resolution,
                            material: scene.active_color,
                            max_triangles: tier_max_tris,
                        },
                    ) {
                        Ok(res) => {
                            let base_name = scene
                                .nodes
                                .get(&node_id)
                                .map(|n| format!("{}_SdfCutout", n.name))
                                .unwrap_or_else(|| "SdfCutoutBox".to_string());
                            commit_generated_mesh_for_node(
                                ui.ctx(),
                                history,
                                scene,
                                node_id,
                                base_name,
                                res.mesh,
                                st.sdf_replace,
                            );
                        }
                        Err(err) => {
                            super::push_ui_error(ui.ctx(), format!("SDF Cutout failed: {err}"));
                        }
                    }
                }
            }
        });
    });

    ui.add_space(4.0);
    // 2g. Fracture Voronoi (`PL-07`)
    ui.label(
        RichText::new("Fracture Voronoi")
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    );
    ui.horizontal_wrapped(|ui| {
        ui.add(
            egui::DragValue::new(&mut st.fracture_shards)
                .range(
                    tessel_core::math::MIN_VORONOI_SHARDS..=tessel_core::math::MAX_VORONOI_SHARDS,
                )
                .prefix("Shards "),
        );
        ui.add(
            egui::DragValue::new(&mut st.fracture_explode)
                .speed(0.01)
                .range(0.0..=5.0)
                .prefix("Exp "),
        );
        ui.add(
            egui::DragValue::new(&mut st.fracture_seed)
                .range(0..=999_999)
                .prefix("Seed "),
        );
        ui.checkbox(&mut st.fracture_hide_source, "Hide Src");
        if ui
            .small_button("Fracture")
            .on_hover_text("Shatter a closed convex mesh into watertight 3D Voronoi shard nodes")
            .clicked()
        {
            if let Some(mesh) = scene.lowpoly_meshes.get(&node_id).cloned() {
                let source_name = scene
                    .nodes
                    .get(&node_id)
                    .map(|n| n.name.clone())
                    .unwrap_or_else(|| "Mesh".to_string());
                let source_transform = scene
                    .nodes
                    .get(&node_id)
                    .map(|n| n.transform)
                    .unwrap_or_default();
                let source_parent = scene.nodes.get(&node_id).and_then(|n| n.parent);
                match tessel_core::math::fracture_mesh_voronoi(
                    &mesh,
                    &tessel_core::math::VoronoiFractureParams {
                        seed_count: st.fracture_shards,
                        impact_point: None,
                        impact_concentration: 0.65,
                        explode_offset: st.fracture_explode,
                        seed: st.fracture_seed,
                        interior_material: scene.active_color,
                    },
                ) {
                    Ok(res) => {
                        if let Err(err) = tessel_core::check_generated_triangle_limit(
                            "mesh_fracture_voronoi",
                            res.total_triangles,
                            tier_max_tris,
                        ) {
                            super::push_ui_error(
                                ui.ctx(),
                                format!("Fracture Voronoi failed: {err}"),
                            );
                        } else {
                            let resolved_child = if scene.is_studio_workspace() {
                                tessel_core::resolve_studio_child_group_for_node(scene, node_id)
                            } else {
                                None
                            };
                            let apply_xform = source_transform != tessel_core::Transform::default();
                            let first_new_id = scene.next_node_id();
                            let mut cmds = Vec::with_capacity(
                                res.shards.len() * if apply_xform { 2 } else { 1 } + 1,
                            );
                            for (idx, shard) in res.shards.into_iter().enumerate() {
                                let predicted_id = NodeId(first_new_id.saturating_add(idx as u64));
                                let base_cmd = Command::ImportLowPolyMesh {
                                    name: format!("{source_name}_Shard_{}", idx + 1),
                                    mesh: Box::new(shard.mesh),
                                };
                                if let Some(gp) = &resolved_child {
                                    cmds.push(Command::CreateInStudioChildGroup {
                                        child_group_path: gp.clone(),
                                        parent_node: None,
                                        command: Box::new(base_cmd),
                                    });
                                } else {
                                    cmds.push(base_cmd);
                                    if let Some(parent) = source_parent {
                                        cmds.push(Command::SetNodeParent {
                                            node_id: predicted_id,
                                            parent: Some(parent),
                                        });
                                    }
                                }
                                if apply_xform {
                                    cmds.push(Command::SetNodeTransform {
                                        node_id: predicted_id,
                                        transform: source_transform,
                                    });
                                }
                            }
                            if st.fracture_hide_source {
                                cmds.push(Command::SetNodeVisibility {
                                    node_id,
                                    visible: false,
                                });
                            }
                            if !cmds.is_empty() {
                                super::exec_history(
                                    ui.ctx(),
                                    history,
                                    scene,
                                    Command::Transaction(cmds),
                                );
                            }
                        }
                    }
                    Err(err) => {
                        super::push_ui_error(ui.ctx(), format!("Fracture Voronoi failed: {err}"));
                    }
                }
            }
        }
    });

    ui.add_space(4.0);
    // 2h. Proxy Cage Deform (`PL-07`)
    ui.label(
        RichText::new("Proxy Cage Deform")
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    );
    if !allow_morph_bake {
        st.cage_bake_morph = false;
    }
    ui.horizontal_wrapped(|ui| {
        ui.add(
            egui::DragValue::new(&mut st.cage_div)
                .range(2..=6)
                .prefix("Div "),
        );
        for (reg, lbl) in [(0u8, "Top"), (1, "Mid"), (2, "Bottom"), (3, "All")] {
            if ui.selectable_label(st.cage_region == reg, lbl).clicked() {
                st.cage_region = reg;
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.add(
            egui::DragValue::new(&mut st.cage_delta[0])
                .speed(0.02)
                .range(-10.0..=10.0)
                .prefix("dX "),
        );
        ui.add(
            egui::DragValue::new(&mut st.cage_delta[1])
                .speed(0.02)
                .range(-10.0..=10.0)
                .prefix("dY "),
        );
        ui.add(
            egui::DragValue::new(&mut st.cage_delta[2])
                .speed(0.02)
                .range(-10.0..=10.0)
                .prefix("dZ "),
        );
    });
    ui.horizontal_wrapped(|ui| {
        ui.checkbox(&mut st.cage_use_floor, "Floor Y");
        if st.cage_use_floor {
            ui.add(
                egui::DragValue::new(&mut st.cage_floor_y)
                    .speed(0.02)
                    .range(-100.0..=100.0),
            );
        }
        ui.add_enabled(
            allow_morph_bake,
            egui::Checkbox::new(&mut st.cage_bake_morph, "Bake Morph"),
        )
        .on_hover_text(if allow_morph_bake {
            "Bake cage deformation as a Morph Target instead of mutating base vertices"
        } else {
            "Morph Target baking requires Low-Mid-Poly or higher tier"
        });
        if st.cage_bake_morph && allow_morph_bake {
            ui.add(
                egui::TextEdit::singleline(&mut st.cage_morph_name)
                    .desired_width(84.0)
                    .hint_text("Morph name"),
            );
        }
        if ui.small_button("Apply").clicked() {
            if let Some(mesh) = scene.lowpoly_meshes.get(&node_id).cloned() {
                let d = st.cage_div.clamp(2, 6);
                let divisions = [d, d, d];
                let cage = tessel_core::ProxyCage::from_mesh_bounds(&mesh, divisions, 0.0);
                let delta = Vec3::from_array(st.cage_delta);
                let mut control_deltas = Vec::new();
                for iz in 0..d {
                    for iy in 0..d {
                        let include = match st.cage_region {
                            0 => iy == d - 1,
                            1 => iy == d / 2,
                            2 => iy == 0,
                            _ => true,
                        };
                        if !include {
                            continue;
                        }
                        for ix in 0..d {
                            if let Some(idx) = cage.control_point_index(ix, iy, iz) {
                                control_deltas.push((idx, delta));
                            }
                        }
                    }
                }
                let bake_as_morph = if st.cage_bake_morph && allow_morph_bake {
                    let trimmed = st.cage_morph_name.trim();
                    if trimmed.is_empty() {
                        super::push_ui_error(
                            ui.ctx(),
                            "Proxy Cage Deform: enter a morph target name or uncheck Bake Morph.",
                        );
                        None
                    } else {
                        Some(trimmed.to_string())
                    }
                } else {
                    None
                };
                if !(st.cage_bake_morph && allow_morph_bake && bake_as_morph.is_none()) {
                    super::exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::ApplyProxyCageDeform {
                            node_id,
                            divisions,
                            control_deltas,
                            floor_y: st.cage_use_floor.then_some(st.cage_floor_y),
                            bake_as_morph,
                        },
                    );
                }
            }
        }
    });

    ui.add_space(4.0);
    // 2i. FFD Lattice (`PL-07`)
    ui.label(
        RichText::new("FFD Lattice")
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    );
    ui.horizontal_wrapped(|ui| {
        ui.add(
            egui::DragValue::new(&mut st.ffd_dims)
                .range(
                    tessel_core::math::MIN_FFD_AXIS_POINTS..=tessel_core::math::MAX_FFD_AXIS_POINTS,
                )
                .prefix("Grid "),
        );
        for (preset, lbl) in [(0u8, "Shear"), (1, "Bulge"), (2, "Pinch"), (3, "Arch")] {
            if ui.selectable_label(st.ffd_preset == preset, lbl).clicked() {
                st.ffd_preset = preset;
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        for ax in 0u8..3 {
            if ui
                .selectable_label(st.ffd_axis == ax, axis_label(ax))
                .clicked()
            {
                st.ffd_axis = ax;
            }
        }
        ui.add(
            egui::DragValue::new(&mut st.ffd_amount)
                .speed(0.02)
                .range(-2.0..=2.0)
                .prefix("Amt "),
        );
        if ui.small_button("Apply").clicked() {
            if let Some(mesh) = scene.lowpoly_meshes.get(&node_id).cloned() {
                let (bmin, bmax) = mesh.bounds();
                match build_ffd_preset_lattice(
                    bmin,
                    bmax,
                    st.ffd_dims,
                    st.ffd_preset,
                    st.ffd_axis,
                    st.ffd_amount,
                )
                .and_then(|lattice| tessel_core::math::deform_mesh_ffd(&mesh, &lattice))
                {
                    Ok(deformed) => {
                        super::exec_history(
                            ui.ctx(),
                            history,
                            scene,
                            Command::ReplaceLowPolyMesh {
                                node_id,
                                mesh: Box::new(deformed),
                            },
                        );
                    }
                    Err(err) => {
                        super::push_ui_error(ui.ctx(), format!("FFD Lattice failed: {err}"));
                    }
                }
            }
        }
    });

    ui.ctx().data_mut(|d| d.insert_temp(state_id, st));
}

/// 3D Texture Paint Layers & Full CPU Map Baker (`S4`: AO/Curvature/Thickness/Normal up to 4096px).
pub fn show_paint_layers_and_bake_section(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    node_id: NodeId,
) {
    let state_id = egui::Id::new(("s4_bake_paint_ui", scene.scene_uid(), node_id));
    let mut st = ui
        .ctx()
        .data(|d| d.get_temp::<BakeMapsUiState>(state_id))
        .unwrap_or_default();

    // 1. 3D Texture Paint Layers & Soft-Paint Brush (`au-025`)
    let mut brush = super::get_paint_brush_settings(ui.ctx());
    ui.label(
        RichText::new("Soft-Paint Brush")
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    );
    ui.horizontal_wrapped(|ui| {
        for curve in tessel_core::SculptFalloff::ALL {
            if ui
                .selectable_label(brush.falloff == curve, curve.label())
                .clicked()
            {
                brush.falloff = curve;
            }
        }
    });
    ui.add(egui::Slider::new(&mut brush.hardness, 0.05..=1.0).text("Hardness"));
    ui.add(egui::Slider::new(&mut brush.opacity, 0.05..=1.0).text("Opacity"));
    super::set_paint_brush_settings(ui.ctx(), brush);

    ui.add_space(4.0);
    ui.label(
        RichText::new("3D Paint Layers")
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    );
    ui.horizontal(|ui| {
        ui.add(
            egui::TextEdit::singleline(&mut st.new_layer_name)
                .desired_width(110.0)
                .hint_text("Layer name"),
        );
        if ui.small_button("+ Layer").clicked() {
            let name = if st.new_layer_name.trim().is_empty() {
                "Layer".to_string()
            } else {
                st.new_layer_name.trim().to_string()
            };
            super::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::AddMeshPaintLayer {
                    node_id,
                    name,
                    opacity: 1.0,
                    fill_color: None,
                },
            );
        }
    });

    let layer_snapshot: Vec<(u32, String, bool, f32, bool)> = scene
        .lowpoly_meshes
        .get(&node_id)
        .map(|m| {
            m.paint_layers
                .iter()
                .map(|l| {
                    (
                        l.id,
                        l.name.clone(),
                        l.visible,
                        l.opacity,
                        m.active_paint_layer == Some(l.id),
                    )
                })
                .collect()
        })
        .unwrap_or_default();

    if layer_snapshot.is_empty() {
        ui.label(
            RichText::new("No paint layers yet (click + Layer to enable non-destructive layers).")
                .size(10.0)
                .color(tokens::ON_SURFACE_VARIANT),
        );
    } else {
        for (layer_id, name, mut visible, mut opacity, is_active) in layer_snapshot {
            ui.push_id(layer_id, |ui| {
                ui.horizontal(|ui| {
                    if ui.checkbox(&mut visible, "").changed() {
                        super::exec_history(
                            ui.ctx(),
                            history,
                            scene,
                            Command::SetMeshPaintLayer {
                                node_id,
                                layer_id,
                                name: None,
                                visible: Some(visible),
                                opacity: None,
                                set_active: false,
                            },
                        );
                    }
                    if ui.selectable_label(is_active, &name).clicked() && !is_active {
                        super::exec_history(
                            ui.ctx(),
                            history,
                            scene,
                            Command::SetMeshPaintLayer {
                                node_id,
                                layer_id,
                                name: None,
                                visible: None,
                                opacity: None,
                                set_active: true,
                            },
                        );
                    }
                    let r_op = ui.add(
                        egui::DragValue::new(&mut opacity)
                            .speed(0.02)
                            .range(0.0..=1.0)
                            .max_decimals(2),
                    );
                    if r_op.changed() || r_op.drag_stopped() {
                        super::commit_debounced_command(
                            ui.ctx(),
                            egui::Id::new(("mesh_layer_opacity_debounce", node_id, layer_id)),
                            history,
                            scene,
                            r_op.changed(),
                            r_op.dragged(),
                            r_op.drag_stopped(),
                            |s| {
                                s.lowpoly_meshes
                                    .get(&node_id)
                                    .and_then(|m| m.paint_layers.iter().find(|l| l.id == layer_id))
                                    .map(|l| Command::SetMeshPaintLayer {
                                        node_id,
                                        layer_id,
                                        name: None,
                                        visible: None,
                                        opacity: Some(l.opacity),
                                        set_active: false,
                                    })
                            },
                            Command::SetMeshPaintLayer {
                                node_id,
                                layer_id,
                                name: None,
                                visible: None,
                                opacity: Some(opacity),
                                set_active: false,
                            },
                        );
                    }
                    if ui
                        .small_button("×")
                        .on_hover_text("Delete paint layer")
                        .clicked()
                    {
                        super::exec_history(
                            ui.ctx(),
                            history,
                            scene,
                            Command::DeleteMeshPaintLayer { node_id, layer_id },
                        );
                    }
                });
            });
        }
    }

    ui.add_space(6.0);
    ui.separator();
    ui.add_space(4.0);

    // 2. Full Bake Maps (AO, Curvature, Thickness, Normal — up to 4096px, async background worker)
    // Top-level polling runs every frame via `poll_async_bake_job`; refresh local `st` after poll.
    let bake_busy = is_async_bake_busy(ui.ctx());
    if let Some(updated) = ui.ctx().data(|d| d.get_temp::<BakeMapsUiState>(state_id)) {
        st.last_status = updated.last_status;
    }

    // 1b. Smart Material & Procedural Pattern Fill (au-021)
    ui.label(
        RichText::new("Smart Material & Pattern Fill")
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    );
    ui.horizontal_wrapped(|ui| {
        egui::ComboBox::from_id_salt(("s4_smart_noise_kind", node_id))
            .width(105.0)
            .selected_text(format!("{:?}", st.smart_noise_kind))
            .show_ui(ui, |ui| {
                for kind in [
                    SmartMaterialNoiseKind::None,
                    SmartMaterialNoiseKind::StoneGrain,
                    SmartMaterialNoiseKind::Plaster,
                    SmartMaterialNoiseKind::Wood,
                    SmartMaterialNoiseKind::OrganicMuscle,
                ] {
                    ui.selectable_value(&mut st.smart_noise_kind, kind, format!("{kind:?}"));
                }
            });
        ui.checkbox(&mut st.smart_triplanar, "Triplanar");
        if ui
            .add_enabled(!bake_busy, egui::Button::new("Smart Mat").small())
            .on_hover_text("Generate procedural wear/AO Smart Material texture")
            .clicked()
        {
            let base_col = scene
                .palette
                .get(scene.active_color)
                .map(|e| e.color)
                .unwrap_or(tessel_core::Rgba8::rgb(176, 176, 184));
            let mut params = SmartMaterialParams::from_base(base_col);
            params.resolution = st.resolution.min(1024);
            params.noise_kind = st.smart_noise_kind;
            params.triplanar = st.smart_triplanar;
            ui.ctx().data_mut(|d| d.insert_temp(state_id, st.clone()));
            spawn_async_smart_mat_job(ui.ctx(), scene, node_id, params);
        }
    });
    ui.horizontal_wrapped(|ui| {
        egui::ComboBox::from_id_salt(("s4_pattern_kind", node_id))
            .width(105.0)
            .selected_text(st.pattern_kind.as_str())
            .show_ui(ui, |ui| {
                for kind in [
                    ProceduralPatternKind::Brick,
                    ProceduralPatternKind::Shingles,
                    ProceduralPatternKind::Cobblestone,
                    ProceduralPatternKind::Stripes,
                ] {
                    ui.selectable_value(&mut st.pattern_kind, kind, kind.as_str());
                }
            });
        ui.checkbox(&mut st.pattern_triplanar, "Triplanar");
        if ui
            .small_button("Pattern Fill")
            .on_hover_text("Generate procedural brick/shingles/cobblestone/stripes texture")
            .clicked()
        {
            let base_col = scene
                .palette
                .get(scene.active_color)
                .map(|e| e.color)
                .unwrap_or(tessel_core::Rgba8::rgb(160, 96, 76));
            let mut params = PatternFillParams::from_primary(st.pattern_kind, base_col);
            params.resolution = st.resolution.min(1024);
            params.triplanar = st.pattern_triplanar;
            let mesh_opt = scene.lowpoly_meshes.get(&node_id).map(|v| &**v);
            match generate_pattern_texture(mesh_opt, &params) {
                Ok(out) => {
                    super::exec_history(
                        ui.ctx(),
                        history,
                        scene,
                        Command::SetMeshTexture {
                            node_id,
                            texture: Some(out.albedo),
                        },
                    );
                    st.last_status = Some(format!(
                        "Pattern '{}' ({}px) applied",
                        st.pattern_kind.as_str(),
                        params.resolution
                    ));
                }
                Err(err) => {
                    super::push_ui_error(ui.ctx(), format!("Pattern Fill failed: {err}"));
                }
            }
        }
    });

    ui.add_space(6.0);
    ui.separator();
    ui.add_space(4.0);

    // 2. Full Bake Maps (AO, Curvature, Thickness, Normal, GI Lightmap, Vertex GI)
    let bake_tier = scene
        .render_ref_for_node(node_id)
        .map(|e| e.type_file)
        .unwrap_or_else(|| scene.single_asset_type_file());
    let allows_dense_bake =
        !bake_tier.is_poly() || bake_tier.allows_dense_sculpt_or_smooth_subdivide();
    if !allows_dense_bake {
        st.curvature = false;
        st.thickness = false;
        st.normal = false;
    }
    ui.label(
        RichText::new("Bake Surface & GI Maps")
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    );
    ui.horizontal_wrapped(|ui| {
        ui.checkbox(&mut st.ao, "AO");
        ui.add_enabled(
            allows_dense_bake,
            egui::Checkbox::new(&mut st.curvature, "Curv"),
        )
        .on_hover_text("Exports curvature PNG to default export folder (Low-Mid-Poly+)");
        ui.add_enabled(
            allows_dense_bake,
            egui::Checkbox::new(&mut st.thickness, "Thick"),
        )
        .on_hover_text("Exports thickness PNG to default export folder (Low-Mid-Poly+)");
        ui.add_enabled(
            allows_dense_bake,
            egui::Checkbox::new(&mut st.normal, "Normal"),
        )
        .on_hover_text("Tangent-space normal map baking (Low-Mid-Poly+)");
        ui.checkbox(&mut st.lightmap, "GI Lightmap");
        ui.checkbox(&mut st.vertex_gi, "Vertex GI");
    });
    if !allows_dense_bake {
        ui.label(
            RichText::new("Low-Poly tier: AO / GI Lightmap / Vertex GI active; upgrade to Low-Mid-Poly+ for Normal / Curvature / Thickness.")
                .size(9.5)
                .color(tokens::ON_SURFACE_VARIANT),
        );
    }
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Res:").size(10.5));
        for res in [256u32, 512, 1024, 2048, 4096] {
            if ui
                .selectable_label(st.resolution == res, format!("{res}"))
                .clicked()
            {
                st.resolution = res;
            }
        }
    });
    ui.add(egui::Slider::new(&mut st.samples, 4..=64).text("Samples"));

    let btn_label = if bake_busy {
        "Baking…"
    } else {
        "Bake Selected Maps"
    };
    if ui
        .add_enabled(!bake_busy, egui::Button::new(btn_label))
        .clicked()
    {
        let mut maps = Vec::new();
        if st.ao {
            maps.push(BakeMapKind::Ao);
        }
        if st.curvature {
            maps.push(BakeMapKind::Curvature);
        }
        if st.thickness {
            maps.push(BakeMapKind::Thickness);
        }
        if st.normal {
            maps.push(BakeMapKind::Normal);
        }
        if st.lightmap {
            maps.push(BakeMapKind::Lightmap);
        }
        if st.vertex_gi {
            maps.push(BakeMapKind::VertexGi);
        }
        if maps.is_empty() {
            st.last_status = Some("Select at least one map to bake.".into());
        } else {
            let tri_count = scene
                .lowpoly_meshes
                .get(&node_id)
                .map_or(0, |m| m.triangle_count());
            let ray_maps = u32::from(st.ao) + u32::from(st.curvature) + u32::from(st.thickness);
            let pg = tessel_core::evaluate_texture_bake_guard(
                "mesh_bake_maps",
                tri_count,
                st.resolution,
                st.samples,
                ray_maps,
                None,
            );
            if super::report_polyguard_warnings(ui.ctx(), &pg) {
                st.last_status = pg.warnings.first().map(|w| w.message.clone());
            } else {
                let params = BakeParams {
                    resolution: st.resolution,
                    samples: st.samples,
                    maps,
                    ..BakeParams::default()
                };
                ui.ctx().data_mut(|d| d.insert_temp(state_id, st.clone()));
                spawn_async_bake_job(ui.ctx(), scene, node_id, params);
                if let Some(updated) = ui.ctx().data(|d| d.get_temp::<BakeMapsUiState>(state_id)) {
                    st.last_status = updated.last_status;
                }
            }
        }
    }
    if let Some(status) = &st.last_status {
        ui.label(
            RichText::new(status)
                .size(10.5)
                .color(tokens::ON_SURFACE_VARIANT),
        );
    }

    ui.ctx().data_mut(|d| d.insert_temp(state_id, st));
}
