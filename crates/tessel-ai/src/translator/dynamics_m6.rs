//! MCP & Direct AI translator handlers for Phase M6 (`§2.10`):
//! - `mesh_simulate_rope_whip` (Verlet/XPBD rope/whip + Capstan wrapping + swept tube + optional rig bone bake)
//! - `mesh_apply_foliage_sway` (multi-harmonic foliage wind displacement)
//! - `mesh_fracture_voronoi` (3D Voronoi Shatter into watertight shards via Command::Transaction)
//! - `mesh_create_blondel_stairs` (Blondel's Law `2R + T ≈ 0.63m` staircase synced with walkthrough step-up)
//! - `scene_snap_modular_socket` (exact 1-matrix `Socket_A -> Socket_B` architectural snap)
//! - `scene_evaluate_environment_dynamics` (read-only Gerstner buoyancy & Natural Blink / Facial micro-motion)

use glam::{Quat, Vec2, Vec3};
use serde_json::{json, Value};
use tessel_core::math::{
    apply_foliage_sway_to_mesh, bake_rope_frames_to_bone_chain, build_rope_swept_tube_mesh,
    compute_socket_snap_transform, evaluate_archimedes_buoyancy, evaluate_facial_micro_motion,
    fracture_mesh_voronoi, generate_blondel_stair_mesh, step_verlet_rope, BlondelStairParams,
    BuoyancyBodyParams, CapsuleCollider, CylinderCollider, FacialMicroMotionParams,
    FoliageWindParams, GerstnerWaveComponent, ModularSocket, VerletRopeParams, VerletRopeState,
    VisemeKind, VoronoiFractureParams, MAX_ROPE_PARTICLES, MAX_VORONOI_SHARDS, MIN_ROPE_PARTICLES,
    MIN_VORONOI_SHARDS,
};
use tessel_core::{
    check_generated_triangle_limit, CharacterRig, Command, GroupPath, HistoryStack, NodeId,
    SceneState, DEFAULT_GRAVITY_MPS2, DEFAULT_STEP_UP_HEIGHT_M,
};

use super::guards::execute_node_creation;
use super::helpers::{
    parse_opt_bool_default, parse_opt_f32_finite, parse_opt_str, parse_opt_u32, parse_opt_usize,
    parse_opt_vec3, parse_palette_index, resolve_optional_single_node_id,
};
use super::mesh_d2::{effective_node_max_triangles, parse_opt_max_triangles};
use super::mesh_m4::effective_creation_max_triangles;
use crate::error::AiError;

fn resolve_lowpoly_node_id(args: &Value, scene: &SceneState) -> Result<NodeId, AiError> {
    let id = resolve_optional_single_node_id(args, "node_id", "node_name", scene)?
        .or_else(|| scene.active_lowpoly_node())
        .ok_or_else(|| {
            AiError::InvalidArguments("missing 'node_id' (or active Low-Poly mesh node)".into())
        })?;
    if !scene.lowpoly_meshes.contains_key(&id) {
        return Err(tessel_core::CoreError::LowPolyMeshNotFound(id).into());
    }
    Ok(id)
}

fn parse_vec3_req(
    obj: &serde_json::Map<String, Value>,
    key: &str,
    default: Vec3,
) -> Result<Vec3, AiError> {
    match obj.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Array(arr)) if arr.len() == 3 => {
            let x = arr[0]
                .as_f64()
                .ok_or_else(|| AiError::InvalidArguments(format!("'{key}[0]' must be a number")))?
                as f32;
            let y = arr[1]
                .as_f64()
                .ok_or_else(|| AiError::InvalidArguments(format!("'{key}[1]' must be a number")))?
                as f32;
            let z = arr[2]
                .as_f64()
                .ok_or_else(|| AiError::InvalidArguments(format!("'{key}[2]' must be a number")))?
                as f32;
            if !x.is_finite() || !y.is_finite() || !z.is_finite() {
                return Err(AiError::InvalidArguments(format!("'{key}' must be finite")));
            }
            Ok(Vec3::new(x, y, z))
        }
        _ => Err(AiError::InvalidArguments(format!(
            "'{key}' must be [x, y, z]"
        ))),
    }
}

pub(super) fn execute_simulate_rope_whip(
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    target_group: Option<&GroupPath>,
) -> Result<Value, AiError> {
    let origin = parse_opt_vec3(args, "origin")?.unwrap_or(Vec3::new(0.0, 2.2, 0.0));
    let direction = parse_opt_vec3(args, "direction")?.unwrap_or(Vec3::X);
    let wind_accel = parse_opt_vec3(args, "wind_accel")?.unwrap_or(Vec3::ZERO);
    let particle_count =
        parse_opt_usize(args, "particle_count", 20)?.clamp(MIN_ROPE_PARTICLES, MAX_ROPE_PARTICLES);
    let total_length = parse_opt_f32_finite(args, "total_length", 2.4)?;
    let mass_taper_gamma = parse_opt_f32_finite(args, "mass_taper_gamma", 1.4)?;
    let substeps = parse_opt_usize(args, "substeps", 6)?.clamp(4, 8);
    let rope_radius = parse_opt_f32_finite(args, "rope_radius", 0.02)?;
    let capstan_mu = parse_opt_f32_finite(args, "capstan_mu", 0.45)?;
    let steps = parse_opt_usize(args, "steps", 24)?.clamp(1, 240);
    let dt = parse_opt_f32_finite(args, "dt", 1.0 / 30.0)?.clamp(0.002, 0.05);
    let radial_sides = parse_opt_usize(args, "radial_sides", 6)?.clamp(6, 12);
    let bake_rig = parse_opt_bool_default(args, "bake_to_rig", false)?;
    let material = parse_palette_index(args, 4)?;
    let name = parse_opt_str(args, "name")?
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("SimulatedRope")
        .to_string();

    let mut cylinders = Vec::new();
    if let Some(arr) = args.get("tree_cylinders").and_then(Value::as_array) {
        for (i, item) in arr.iter().enumerate() {
            let obj = item.as_object().ok_or_else(|| {
                AiError::InvalidArguments(format!("'tree_cylinders[{i}]' must be an object"))
            })?;
            let a = parse_vec3_req(obj, "a", Vec3::new(1.0, 0.0, 0.0))?;
            let b = parse_vec3_req(obj, "b", Vec3::new(1.0, 3.0, 0.0))?;
            let radius = obj.get("radius").and_then(Value::as_f64).unwrap_or(0.25) as f32;
            cylinders.push(CylinderCollider { a, b, radius });
        }
    }
    let mut capsules = Vec::new();
    if let Some(arr) = args.get("capsules").and_then(Value::as_array) {
        for (i, item) in arr.iter().enumerate() {
            let obj = item.as_object().ok_or_else(|| {
                AiError::InvalidArguments(format!("'capsules[{i}]' must be an object"))
            })?;
            let a = parse_vec3_req(obj, "a", Vec3::ZERO)?;
            let b = parse_vec3_req(obj, "b", Vec3::Y)?;
            let radius = obj.get("radius").and_then(Value::as_f64).unwrap_or(0.20) as f32;
            capsules.push(CapsuleCollider { a, b, radius });
        }
    }

    let params = VerletRopeParams {
        particle_count,
        total_length,
        mass_taper_gamma,
        substeps,
        rope_radius,
        capstan_mu,
        ..VerletRopeParams::default()
    };
    let mut state = VerletRopeState::new_chain(origin, direction, &params)?;
    let mut frames = Vec::with_capacity(steps + 1);
    frames.push(state.positions.clone());
    for _ in 0..steps {
        step_verlet_rope(
            &mut state, dt, origin, wind_accel, &capsules, &cylinders, &params,
        )?;
        frames.push(state.positions.clone());
    }

    let mesh = build_rope_swept_tube_mesh(&state.positions, rope_radius, radial_sides, material)?;
    let hard_limit =
        effective_creation_max_triangles(scene, target_group, parse_opt_max_triangles(args)?);
    check_generated_triangle_limit("mesh_simulate_rope_whip", mesh.triangle_count(), hard_limit)?;

    let vertices = mesh.vertices.len();
    let triangles = mesh.triangle_count();
    execute_node_creation(
        history,
        scene,
        Command::ImportLowPolyMesh {
            name: name.clone(),
            mesh: Box::new(mesh),
        },
        target_group,
        None,
    )?;
    let created_id = scene.selected_node.unwrap_or(NodeId(1));

    let mut baked_bone_count = 0usize;
    if bake_rig {
        let (bones, clip) =
            bake_rope_frames_to_bone_chain(&frames, 1.0 / dt, &format!("{name}_Anim"))?;
        baked_bone_count = bones.len();
        let rig = CharacterRig {
            bones,
            animations: vec![clip],
            active_animation: 0,
            ..CharacterRig::default()
        };
        history.execute(scene, Command::SetCharacterRig { rig: Some(rig) })?;
    }

    Ok(json!({
        "ok": true,
        "node_id": created_id.0,
        "name": name,
        "particle_count": state.positions.len(),
        "steps_simulated": steps,
        "contact_count": state.contact_count,
        "wrap_angle_deg": state.wrap_angle_rad.to_degrees(),
        "capstan_hold_ratio": state.capstan_hold_ratio,
        "vertices": vertices,
        "triangles": triangles,
        "baked_bone_count": baked_bone_count
    }))
}

pub(super) fn execute_apply_foliage_sway(
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) -> Result<Value, AiError> {
    let node_id = resolve_lowpoly_node_id(args, scene)?;
    let mesh = scene
        .lowpoly_meshes
        .get(&node_id)
        .ok_or(tessel_core::CoreError::NodeNotFound(node_id))?
        .clone();

    let time_s = parse_opt_f32_finite(args, "time_s", 1.0)?;
    let wind_dir = parse_opt_vec3(args, "wind_dir")?.unwrap_or(Vec3::new(1.0, 0.0, 0.25));
    let amp_primary = parse_opt_f32_finite(args, "amp_primary", 0.09)?;
    let freq_primary = parse_opt_f32_finite(args, "freq_primary", 2.2)?;
    let amp_secondary = parse_opt_f32_finite(args, "amp_secondary", 0.03)?;
    let freq_secondary = parse_opt_f32_finite(args, "freq_secondary", 5.7)?;
    let seed = parse_opt_u32(args, "seed", 42)?;

    let params = FoliageWindParams {
        wind_dir,
        amp_primary,
        freq_primary,
        amp_secondary,
        freq_secondary,
        seed,
        ..FoliageWindParams::default()
    };
    let swayed = apply_foliage_sway_to_mesh(&mesh, time_s, &params)?;
    let vertices = swayed.vertices.len();
    history.execute(
        scene,
        Command::ReplaceLowPolyMesh {
            node_id,
            mesh: Box::new(swayed),
        },
    )?;

    Ok(json!({
        "ok": true,
        "node_id": node_id.0,
        "time_s": time_s,
        "vertices": vertices
    }))
}

pub(super) fn execute_fracture_voronoi(
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    target_group: Option<&GroupPath>,
) -> Result<Value, AiError> {
    let node_id = resolve_lowpoly_node_id(args, scene)?;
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
    let mesh = scene
        .lowpoly_meshes
        .get(&node_id)
        .ok_or(tessel_core::CoreError::NodeNotFound(node_id))?
        .clone();

    let seed_count =
        parse_opt_usize(args, "seed_count", 8)?.clamp(MIN_VORONOI_SHARDS, MAX_VORONOI_SHARDS);
    let impact_point = parse_opt_vec3(args, "impact_point")?;
    let impact_concentration = parse_opt_f32_finite(args, "impact_concentration", 0.65)?;
    let explode_offset = parse_opt_f32_finite(args, "explode_offset", 0.04)?;
    let seed = u64::from(parse_opt_u32(args, "seed", 1337)?);
    let interior_material = parse_palette_index(args, 2)?;
    let hide_source = parse_opt_bool_default(args, "hide_source", true)?;

    let res = fracture_mesh_voronoi(
        &mesh,
        &VoronoiFractureParams {
            seed_count,
            impact_point,
            impact_concentration,
            explode_offset,
            seed,
            interior_material,
        },
    )?;

    let hard_limit = effective_node_max_triangles(scene, node_id, parse_opt_max_triangles(args)?);
    check_generated_triangle_limit("mesh_fracture_voronoi", res.total_triangles, hard_limit)?;

    let resolved_child = if scene.is_studio_workspace() {
        target_group
            .filter(|gp| gp.is_studio_direct_child_group())
            .cloned()
            .or_else(|| tessel_core::resolve_studio_child_group_for_node(scene, node_id))
    } else {
        None
    };

    let mut cmds = Vec::with_capacity(res.shards.len() + 1);
    for (idx, shard) in res.shards.iter().enumerate() {
        let mut s_mesh = shard.mesh.clone();
        // Bake source scale/translation offset cleanly into spawned shard transforms.
        let shard_name = format!("{source_name}_Shard_{}", idx + 1);
        let base_cmd = Command::ImportLowPolyMesh {
            name: shard_name,
            mesh: Box::new(std::mem::take(&mut s_mesh)),
        };
        if let Some(gp) = &resolved_child {
            cmds.push(Command::CreateInStudioChildGroup {
                child_group_path: gp.clone(),
                parent_node: None,
                command: Box::new(base_cmd),
            });
        } else {
            cmds.push(base_cmd);
        }
    }
    if hide_source {
        cmds.push(Command::SetNodeVisibility {
            node_id,
            visible: false,
        });
    }

    let before_ids: std::collections::BTreeSet<NodeId> = scene.nodes.keys().copied().collect();
    history.execute(scene, Command::Transaction(cmds))?;

    let created_ids: Vec<NodeId> = scene
        .nodes
        .keys()
        .copied()
        .filter(|id| !before_ids.contains(id))
        .collect();
    if source_transform != tessel_core::Transform::default() && !created_ids.is_empty() {
        let xform_cmds: Vec<Command> = created_ids
            .iter()
            .map(|&cid| Command::SetNodeTransform {
                node_id: cid,
                transform: source_transform,
            })
            .collect();
        history.execute(scene, Command::Transaction(xform_cmds))?;
    }

    Ok(json!({
        "ok": true,
        "source_node_id": node_id.0,
        "shard_count": res.shards.len(),
        "watertight_shard_count": res.watertight_shard_count,
        "total_triangles": res.total_triangles,
        "shard_node_ids": created_ids.iter().map(|id| id.0).collect::<Vec<_>>()
    }))
}

pub(super) fn execute_create_blondel_stairs(
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    target_group: Option<&GroupPath>,
) -> Result<Value, AiError> {
    let total_rise_m = parse_opt_f32_finite(args, "total_rise_m", 2.72)?;
    let width_m = parse_opt_f32_finite(args, "width_m", 1.2)?;
    let target_blondel_m = parse_opt_f32_finite(args, "target_blondel_m", 0.63)?;
    let preferred_riser_m = parse_opt_f32_finite(args, "preferred_riser_m", 0.17)?;
    let max_character_step_up_m =
        parse_opt_f32_finite(args, "max_character_step_up_m", DEFAULT_STEP_UP_HEIGHT_M)?;
    let material = parse_palette_index(args, 4)?;
    let position = parse_opt_vec3(args, "position")?;
    let name = parse_opt_str(args, "name")?
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("BlondelStairs")
        .to_string();

    let (spec, mesh) = generate_blondel_stair_mesh(&BlondelStairParams {
        total_rise_m,
        width_m,
        target_blondel_m,
        preferred_riser_m,
        max_character_step_up_m,
        material,
    })?;

    let hard_limit =
        effective_creation_max_triangles(scene, target_group, parse_opt_max_triangles(args)?);
    check_generated_triangle_limit(
        "mesh_create_blondel_stairs",
        mesh.triangle_count(),
        hard_limit,
    )?;

    let vertices = mesh.vertices.len();
    let triangles = mesh.triangle_count();
    execute_node_creation(
        history,
        scene,
        Command::ImportLowPolyMesh {
            name: name.clone(),
            mesh: Box::new(mesh),
        },
        target_group,
        None,
    )?;
    let created_id = scene.selected_node.unwrap_or(NodeId(1));
    if let Some(pos) = position {
        let mut tr = scene
            .nodes
            .get(&created_id)
            .map(|n| n.transform)
            .unwrap_or_default();
        tr.translation = pos;
        history.execute(
            scene,
            Command::SetNodeTransform {
                node_id: created_id,
                transform: tr,
            },
        )?;
    }

    Ok(json!({
        "ok": true,
        "node_id": created_id.0,
        "name": name,
        "vertices": vertices,
        "triangles": triangles,
        "spec": spec
    }))
}

pub(super) fn execute_snap_modular_socket(
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) -> Result<Value, AiError> {
    let node_id = args
        .get("node_id")
        .and_then(Value::as_u64)
        .map(NodeId)
        .filter(|id| scene.nodes.contains_key(id))
        .ok_or_else(|| {
            AiError::InvalidArguments("missing valid 'node_id' (or 'node_name')".into())
        })?;

    let src_obj = args
        .get("source_socket")
        .and_then(Value::as_object)
        .ok_or_else(|| {
            AiError::InvalidArguments(
                "missing 'source_socket' {position:[x,y,z], forward:[x,y,z], up:[x,y,z]}".into(),
            )
        })?;
    let dst_obj = args
        .get("target_socket")
        .and_then(Value::as_object)
        .ok_or_else(|| {
            AiError::InvalidArguments(
                "missing 'target_socket' {position:[x,y,z], forward:[x,y,z], up:[x,y,z]}".into(),
            )
        })?;
    let oppose_forward = parse_opt_bool_default(args, "oppose_forward", true)?;

    let source_socket = ModularSocket {
        name: src_obj
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("Socket_A")
            .to_string(),
        position: parse_vec3_req(src_obj, "position", Vec3::ZERO)?,
        forward: parse_vec3_req(src_obj, "forward", Vec3::Z)?,
        up: parse_vec3_req(src_obj, "up", Vec3::Y)?,
    };
    let mut target_socket = ModularSocket {
        name: dst_obj
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or("Socket_B")
            .to_string(),
        position: parse_vec3_req(dst_obj, "position", Vec3::ZERO)?,
        forward: parse_vec3_req(dst_obj, "forward", Vec3::Z)?,
        up: parse_vec3_req(dst_obj, "up", Vec3::Y)?,
    };

    // Optional target_node_id lifts target_socket from target node's local space to world space.
    if let Some(target_nid) = args
        .get("target_node_id")
        .and_then(Value::as_u64)
        .map(NodeId)
    {
        if !scene.nodes.contains_key(&target_nid) {
            return Err(tessel_core::CoreError::NodeNotFound(target_nid).into());
        }
        let table = scene.cached_world_matrices();
        let mat = table.get(target_nid).unwrap_or(glam::Mat4::IDENTITY);
        target_socket.position = mat.transform_point3(target_socket.position);
        target_socket.forward = mat
            .transform_vector3(target_socket.forward)
            .normalize_or_zero();
        target_socket.up = mat.transform_vector3(target_socket.up).normalize_or_zero();
    }

    let snap = compute_socket_snap_transform(&source_socket, &target_socket, oppose_forward)?;
    let existing_scale = scene
        .nodes
        .get(&node_id)
        .map(|n| n.transform.scale)
        .unwrap_or(Vec3::ONE);
    let mut applied = snap.transform;
    applied.scale = existing_scale;

    history.execute(
        scene,
        Command::SetNodeTransform {
            node_id,
            transform: applied,
        },
    )?;

    Ok(json!({
        "ok": true,
        "node_id": node_id.0,
        "position": applied.translation.to_array(),
        "rotation_xyzw": applied.rotation.to_array(),
        "alignment_error_deg": snap.alignment_error_rad.to_degrees(),
        "gap_distance_m": snap.gap_distance_m
    }))
}

pub(super) fn execute_evaluate_environment_dynamics(args: &Value) -> Result<Value, AiError> {
    let mode = args
        .get("mode")
        .and_then(Value::as_str)
        .unwrap_or("gerstner_buoyancy")
        .trim()
        .to_ascii_lowercase();
    let time_s = parse_opt_f32_finite(args, "time_s", 0.0)?;

    match mode.as_str() {
        "gerstner_buoyancy" | "buoyancy" => {
            let pos = parse_opt_vec3(args, "position")?.unwrap_or(Vec3::ZERO);
            let amplitude = parse_opt_f32_finite(args, "wave_amplitude", 0.25)?;
            let wavelength = parse_opt_f32_finite(args, "wavelength", 6.0)?;
            let steepness = parse_opt_f32_finite(args, "steepness", 0.55)?;
            let water_density_kg_m3 = parse_opt_f32_finite(args, "water_density_kg_m3", 1025.0)?;
            let body_mass_kg = parse_opt_f32_finite(args, "body_mass_kg", 180.0)?;
            let waves = [
                GerstnerWaveComponent {
                    direction_xz: Vec2::new(1.0, 0.35).normalize(),
                    amplitude,
                    wavelength,
                    steepness,
                    speed_scale: 1.0,
                },
                GerstnerWaveComponent {
                    direction_xz: Vec2::new(-0.4, 0.92).normalize(),
                    amplitude: amplitude * 0.45,
                    wavelength: wavelength * 0.6,
                    steepness: steepness * 0.75,
                    speed_scale: 1.15,
                },
            ];
            let body = BuoyancyBodyParams {
                water_density_kg_m3,
                gravity: DEFAULT_GRAVITY_MPS2,
                body_mass_kg,
                ..BuoyancyBodyParams::default()
            };
            let res = evaluate_archimedes_buoyancy(pos, Quat::IDENTITY, time_s, &waves, &body)?;
            Ok(json!({
                "ok": true,
                "mode": "gerstner_buoyancy",
                "time_s": time_s,
                "equilibrium_position": res.equilibrium_position.to_array(),
                "aligned_rotation_xyzw": res.aligned_rotation.to_array(),
                "submerged_volume_m3": res.submerged_volume_m3,
                "buoyancy_force_n": res.buoyancy_force_n,
                "weight_force_n": res.weight_force_n,
                "net_vertical_force_n": res.net_vertical_force_n,
                "average_water_normal": res.average_water_normal.to_array(),
                "is_floating": res.is_floating
            }))
        }
        "facial_micro_motion" | "facial" => {
            let viseme = match parse_opt_str(args, "viseme")? {
                None => VisemeKind::Neutral,
                Some(raw) => VisemeKind::parse(raw).ok_or_else(|| {
                    AiError::InvalidArguments(format!(
                        "unknown viseme '{raw}'; expected 'neutral', 'a', 'i', 'u', 'e', 'o', or 'm'"
                    ))
                })?,
            };
            let viseme_strength = parse_opt_f32_finite(args, "viseme_strength", 0.0)?;
            let seed = parse_opt_u32(args, "seed", 7)?;
            let params = FacialMicroMotionParams {
                seed,
                ..FacialMicroMotionParams::default()
            };
            let sample = evaluate_facial_micro_motion(time_s, viseme, viseme_strength, &params);
            Ok(json!({
                "ok": true,
                "mode": "facial_micro_motion",
                "time_s": time_s,
                "blink_weight": sample.blink_weight,
                "saccade_yaw_deg": sample.saccade_yaw_deg,
                "saccade_pitch_deg": sample.saccade_pitch_deg,
                "jaw_pitch_deg": sample.jaw_pitch_deg,
                "brow_raise": sample.brow_raise,
                "cheek_squint": sample.cheek_squint,
                "viseme_weights": sample.viseme_weights
            }))
        }
        other => Err(AiError::InvalidArguments(format!(
            "unknown environment dynamics mode '{other}'; expected 'gerstner_buoyancy' or 'facial_micro_motion'"
        ))),
    }
}
