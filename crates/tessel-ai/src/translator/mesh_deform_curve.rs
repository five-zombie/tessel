//! MCP & Direct AI translator handlers for Phase M4 (`§2.6`):
//! - `mesh_deform_nonlinear` (`bend` | `twist` | `taper` | `ffd_lattice`)
//! - `mesh_solidify_shell` (uniform wall thickness with miter-clamped angle-weighted normals)
//! - `mesh_create_math_curve` (`catenary` | `helix` | `phyllotaxis`)
//! - `mesh_analyze_curvature_uv` (read-only Mean Curvature wear/cavity + UV Texel Density & stretch)
//! - `scene_apply_three_point_lighting` (Key/Fill/Rim 3-Point Studio Light Solver)

use glam::Vec3;
use serde_json::{json, Value};
use tessel_core::math::{
    analyze_mesh_uv_texel_density, compute_mesh_mean_curvature, deform_mesh_bend, deform_mesh_ffd,
    deform_mesh_taper, deform_mesh_twist, generate_curve_tube_mesh_from_points,
    generate_phyllotaxis_points, sample_catenary_curve, sample_helix_curve, solidify_mesh_shell,
    solve_three_point_studio_lights, BendDeformParams, CatenaryParams, DeformAxis, FfdLattice3D,
    HelixParams, PhyllotaxisParams, PhyllotaxisSurface, ShellSolidifyParams, TaperDeformParams,
    ThreePointLightPreset, TwistDeformParams, MAX_FFD_AXIS_POINTS, MAX_MATH_CURVE_SAMPLES,
    MIN_FFD_AXIS_POINTS,
};
use tessel_core::{
    check_generated_triangle_limit, scene_visible_world_bounds, Command, GroupPath, HistoryStack,
    NodeId, PaletteIndex, PolyMesh, SceneState, Transform,
};

use super::guards::execute_node_creation;
use super::helpers::{
    parse_opt_bool_default, parse_opt_f32_finite, parse_opt_str, parse_opt_u32, parse_opt_usize,
    parse_opt_vec3, parse_palette_index, resolve_optional_single_node_id,
};
use super::mesh_csg_uv::{effective_node_max_triangles, parse_opt_max_triangles};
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

pub(super) fn effective_creation_max_triangles(
    scene: &SceneState,
    target_group: Option<&GroupPath>,
    explicit_max: Option<usize>,
) -> Option<usize> {
    let tier_cap = target_group
        .and_then(|gp| scene.render_refs.get(gp).map(|entry| entry.type_file))
        .or_else(|| scene.standalone_asset_type_file_lock())
        .filter(|tf| tf.is_poly())
        .map(|tf| tf.max_triangles_per_mesh())
        .filter(|&cap| cap > 0);
    match (explicit_max, tier_cap) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) => Some(a),
        (None, Some(b)) => Some(b),
        (None, None) => None,
    }
}

fn parse_axis(args: &Value, field: &str, default: DeformAxis) -> Result<DeformAxis, AiError> {
    match parse_opt_str(args, field)? {
        None => Ok(default),
        Some(raw) => DeformAxis::parse(raw).ok_or_else(|| {
            AiError::InvalidArguments(format!(
                "unknown '{field}' '{raw}'; expected 'x', 'y', or 'z'"
            ))
        }),
    }
}

pub(super) fn execute_deform_nonlinear(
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

    let kind = args
        .get("kind")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            AiError::InvalidArguments(
                "missing 'kind' ('bend', 'twist', 'taper', or 'ffd_lattice')".into(),
            )
        })?
        .to_ascii_lowercase();

    let deformed = match kind.as_str() {
        "bend" => {
            let axis = parse_axis(args, "axis", DeformAxis::Y)?;
            let curve_axis = parse_axis(args, "curve_axis", axis.default_curve_axis())?;
            let angle_deg = parse_opt_f32_finite(args, "angle_deg", 45.0)?;
            let origin_fraction = parse_opt_f32_finite(args, "origin_fraction", 0.5)?;
            deform_mesh_bend(
                &mesh,
                &BendDeformParams {
                    axis,
                    curve_axis,
                    angle_rad: angle_deg.to_radians(),
                    origin_fraction,
                },
            )?
        }
        "twist" => {
            let axis = parse_axis(args, "axis", DeformAxis::Y)?;
            let angle_deg = parse_opt_f32_finite(args, "angle_deg", 90.0)?;
            let origin_fraction = parse_opt_f32_finite(args, "origin_fraction", 0.5)?;
            deform_mesh_twist(
                &mesh,
                &TwistDeformParams {
                    axis,
                    max_angle_rad: angle_deg.to_radians(),
                    origin_fraction,
                },
            )?
        }
        "taper" => {
            let axis = parse_axis(args, "axis", DeformAxis::Y)?;
            let start_scale = parse_opt_f32_finite(args, "start_scale", 1.0)?;
            let end_scale = parse_opt_f32_finite(args, "end_scale", 0.5)?;
            let power = parse_opt_f32_finite(args, "power", 1.0)?;
            deform_mesh_taper(
                &mesh,
                &TaperDeformParams {
                    axis,
                    start_scale,
                    end_scale,
                    power,
                },
            )?
        }
        "ffd_lattice" | "ffd" | "lattice" => {
            let dims = if let Some(arr) = args.get("lattice_dims").and_then(Value::as_array) {
                if arr.len() != 3 {
                    return Err(AiError::InvalidArguments(
                        "'lattice_dims' must be [nx, ny, nz]".into(),
                    ));
                }
                let mut d = [2usize; 3];
                for (i, item) in arr.iter().enumerate() {
                    let v = item.as_u64().ok_or_else(|| {
                        AiError::InvalidArguments("'lattice_dims' entries must be integers".into())
                    })? as usize;
                    if !(MIN_FFD_AXIS_POINTS..=MAX_FFD_AXIS_POINTS).contains(&v) {
                        return Err(AiError::InvalidArguments(format!(
                            "'lattice_dims[{i}]' must be in {MIN_FFD_AXIS_POINTS}..={MAX_FFD_AXIS_POINTS}"
                        )));
                    }
                    d[i] = v;
                }
                d
            } else {
                [2, 2, 2]
            };
            let (bmin, bmax) = mesh.bounds();
            let mut lattice = FfdLattice3D::from_bounds_identity(bmin, bmax, dims)?;
            if let Some(offsets) = args.get("control_offsets").and_then(Value::as_array) {
                for (oi, item) in offsets.iter().enumerate() {
                    let obj = item.as_object().ok_or_else(|| {
                        AiError::InvalidArguments(format!(
                            "'control_offsets[{oi}]' must be an object {{index:[ix,iy,iz], delta:[dx,dy,dz]}}"
                        ))
                    })?;
                    let idx_arr = obj
                        .get("index")
                        .and_then(Value::as_array)
                        .filter(|a| a.len() == 3)
                        .ok_or_else(|| {
                            AiError::InvalidArguments(format!(
                                "'control_offsets[{oi}].index' must be [ix, iy, iz]"
                            ))
                        })?;
                    let delta_arr = obj
                        .get("delta")
                        .and_then(Value::as_array)
                        .filter(|a| a.len() == 3)
                        .ok_or_else(|| {
                            AiError::InvalidArguments(format!(
                                "'control_offsets[{oi}].delta' must be [dx, dy, dz]"
                            ))
                        })?;
                    let ix = idx_arr[0].as_u64().ok_or_else(|| {
                        AiError::InvalidArguments("lattice index must be integer".into())
                    })? as usize;
                    let iy = idx_arr[1].as_u64().ok_or_else(|| {
                        AiError::InvalidArguments("lattice index must be integer".into())
                    })? as usize;
                    let iz = idx_arr[2].as_u64().ok_or_else(|| {
                        AiError::InvalidArguments("lattice index must be integer".into())
                    })? as usize;
                    let dx = delta_arr[0].as_f64().ok_or_else(|| {
                        AiError::InvalidArguments("lattice delta must be number".into())
                    })? as f32;
                    let dy = delta_arr[1].as_f64().ok_or_else(|| {
                        AiError::InvalidArguments("lattice delta must be number".into())
                    })? as f32;
                    let dz = delta_arr[2].as_f64().ok_or_else(|| {
                        AiError::InvalidArguments("lattice delta must be number".into())
                    })? as f32;
                    lattice.offset_control_point(ix, iy, iz, Vec3::new(dx, dy, dz))?;
                }
            }
            deform_mesh_ffd(&mesh, &lattice)?
        }
        other => {
            return Err(AiError::InvalidArguments(format!(
                "unknown deformer kind '{other}'; expected 'bend', 'twist', 'taper', or 'ffd_lattice'"
            )));
        }
    };

    let (new_min, new_max) = deformed.bounds();
    let vertices = deformed.vertices.len();
    let triangles = deformed.triangle_count();
    history.execute(
        scene,
        Command::ReplaceLowPolyMesh {
            node_id,
            mesh: Box::new(deformed),
        },
    )?;

    Ok(json!({
        "ok": true,
        "node_id": node_id.0,
        "kind": kind,
        "vertices": vertices,
        "triangles": triangles,
        "bounds": { "min": new_min.to_array(), "max": new_max.to_array() }
    }))
}

pub(super) fn execute_solidify_shell(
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

    let thickness = parse_opt_f32_finite(args, "thickness", 0.08)?;
    let offset = parse_opt_f32_finite(args, "offset", -1.0)?;
    let miter_limit = parse_opt_f32_finite(args, "miter_limit", 2.5)?;
    let rim_bridge = parse_opt_bool_default(args, "rim_bridge", true)?;
    let inner_material = if args
        .get("inner_palette_index")
        .is_some_and(|v| !v.is_null())
    {
        let raw = args
            .get("inner_palette_index")
            .and_then(Value::as_u64)
            .ok_or_else(|| {
                AiError::InvalidArguments("'inner_palette_index' must be an integer 1..=255".into())
            })?;
        let idx = u8::try_from(raw)
            .ok()
            .and_then(|v| PaletteIndex::new(v).ok())
            .ok_or_else(|| {
                AiError::InvalidArguments("'inner_palette_index' must be in 1..=255".into())
            })?;
        Some(idx)
    } else {
        None
    };

    let res = solidify_mesh_shell(
        &mesh,
        &ShellSolidifyParams {
            thickness,
            offset,
            miter_limit,
            rim_bridge,
            inner_material,
        },
    )?;

    let hard_limit = effective_node_max_triangles(scene, node_id, parse_opt_max_triangles(args)?);
    check_generated_triangle_limit("mesh_solidify_shell", res.mesh.triangle_count(), hard_limit)?;

    let vertices = res.mesh.vertices.len();
    let triangles = res.mesh.triangle_count();
    history.execute(
        scene,
        Command::ReplaceLowPolyMesh {
            node_id,
            mesh: Box::new(res.mesh),
        },
    )?;

    Ok(json!({
        "ok": true,
        "node_id": node_id.0,
        "thickness": thickness,
        "offset": offset,
        "miter_limit": miter_limit,
        "outer_faces": res.outer_face_count,
        "inner_faces": res.inner_face_count,
        "rim_faces": res.rim_face_count,
        "clamped_miter_vertices": res.clamped_miter_vertices,
        "vertices": vertices,
        "triangles": triangles
    }))
}

pub(super) fn execute_create_math_curve(
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    target_group: Option<&GroupPath>,
) -> Result<Value, AiError> {
    let kind = args
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or("catenary")
        .trim()
        .to_ascii_lowercase();
    let material = parse_palette_index(args, 4)?;
    let tube_radius = parse_opt_f32_finite(args, "tube_radius", 0.035)?;
    let radial_sides = parse_opt_usize(args, "radial_sides", 6)?.clamp(3, 16);
    let cap_ends = parse_opt_bool_default(args, "cap_ends", true)?;
    let position = parse_opt_vec3(args, "position")?;

    let (default_name, mesh, extra_meta) = match kind.as_str() {
        "catenary" => {
            let start = parse_opt_vec3(args, "start")?.unwrap_or(Vec3::new(-1.0, 1.5, 0.0));
            let end = parse_opt_vec3(args, "end")?.unwrap_or(Vec3::new(1.0, 1.5, 0.0));
            let sag = parse_opt_f32_finite(args, "sag", 0.35)?;
            let segments = parse_opt_usize(args, "segments", 24)?.clamp(2, MAX_MATH_CURVE_SAMPLES);
            let pts = sample_catenary_curve(&CatenaryParams {
                start,
                end,
                sag,
                segments,
            })?;
            let mesh = generate_curve_tube_mesh_from_points(
                &pts,
                tube_radius,
                radial_sides,
                material,
                cap_ends,
            )?;
            (
                "CatenaryCable",
                mesh,
                json!({ "point_count": pts.len(), "sag": sag }),
            )
        }
        "helix" | "spiral" => {
            let center = parse_opt_vec3(args, "center")?.unwrap_or(Vec3::ZERO);
            let start_radius = parse_opt_f32_finite(args, "start_radius", 0.4)?;
            let end_radius = parse_opt_f32_finite(args, "end_radius", start_radius)?;
            let height = parse_opt_f32_finite(args, "height", 1.6)?;
            let turns = parse_opt_f32_finite(args, "turns", 3.0)?;
            let segments = parse_opt_usize(args, "segments", 48)?.clamp(4, MAX_MATH_CURVE_SAMPLES);
            let phase_rad = parse_opt_f32_finite(args, "phase_deg", 0.0)?.to_radians();
            let pts = sample_helix_curve(&HelixParams {
                center,
                start_radius,
                end_radius,
                height,
                turns,
                segments,
                phase_rad,
            })?;
            let mesh = generate_curve_tube_mesh_from_points(
                &pts,
                tube_radius,
                radial_sides,
                material,
                cap_ends,
            )?;
            (
                "HelixCoil",
                mesh,
                json!({ "point_count": pts.len(), "turns": turns, "height": height }),
            )
        }
        "phyllotaxis" => {
            let center = parse_opt_vec3(args, "center")?.unwrap_or(Vec3::ZERO);
            let count = parse_opt_usize(args, "count", 36)?.clamp(1, MAX_MATH_CURVE_SAMPLES);
            let radius = parse_opt_f32_finite(args, "radius", 0.6)?;
            let height = parse_opt_f32_finite(args, "height", 0.5)?;
            let surface = match parse_opt_str(args, "surface")? {
                None => PhyllotaxisSurface::Disk,
                Some(raw) => PhyllotaxisSurface::parse(raw).ok_or_else(|| {
                    AiError::InvalidArguments(format!(
                        "unknown phyllotaxis surface '{raw}'; expected 'disk', 'dome', or 'cylinder'"
                    ))
                })?,
            };
            let petal_size = parse_opt_f32_finite(args, "petal_size", 0.06)?.clamp(0.005, 2.0);
            let pts = generate_phyllotaxis_points(&PhyllotaxisParams {
                center,
                count,
                radius,
                height,
                surface,
            })?;
            // Build lightweight diamond/pyramid petals oriented radially by `pt.angle_rad` and
            // carrying valid `[0, 1]` UVs (`IM-30`).
            let mut mesh = PolyMesh::new();
            let tri_uv = vec![[0.0, 0.0], [1.0, 0.0], [0.5, 1.0]];
            let quad_uv = vec![[0.0, 0.0], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]];
            for pt in &pts {
                let n = pt.normal.normalize_or_zero();
                let up = if n.length_squared() > 1e-6 {
                    n
                } else {
                    Vec3::Y
                };
                let radial_hint = Vec3::new(pt.angle_rad.cos(), 0.0, pt.angle_rad.sin());
                let raw_tan = radial_hint - up * radial_hint.dot(up);
                let tangent = if raw_tan.length_squared() > 1e-6 {
                    raw_tan.normalize()
                } else {
                    let seed = if up.y.abs() < 0.9 { Vec3::Y } else { Vec3::X };
                    (seed - up * seed.dot(up)).normalize()
                };
                let bitangent = up.cross(tangent).normalize();
                let base = mesh.vertices.len();
                let s = petal_size;
                mesh.vertices.push(pt.position + tangent * (s * 1.25));
                mesh.vertices.push(pt.position + bitangent * (s * 0.8));
                mesh.vertices.push(pt.position - tangent * (s * 0.85));
                mesh.vertices.push(pt.position - bitangent * (s * 0.8));
                mesh.vertices.push(pt.position + up * (s * 1.4));
                mesh.faces.push(tessel_core::Face::with_uvs(
                    vec![base, base + 1, base + 4],
                    material,
                    tri_uv.clone(),
                ));
                mesh.faces.push(tessel_core::Face::with_uvs(
                    vec![base + 1, base + 2, base + 4],
                    material,
                    tri_uv.clone(),
                ));
                mesh.faces.push(tessel_core::Face::with_uvs(
                    vec![base + 2, base + 3, base + 4],
                    material,
                    tri_uv.clone(),
                ));
                mesh.faces.push(tessel_core::Face::with_uvs(
                    vec![base + 3, base, base + 4],
                    material,
                    tri_uv.clone(),
                ));
                mesh.faces.push(tessel_core::Face::with_uvs(
                    vec![base + 3, base + 2, base + 1, base],
                    material,
                    quad_uv.clone(),
                ));
            }
            (
                "PhyllotaxisCluster",
                mesh,
                json!({
                    "point_count": pts.len(),
                    "golden_angle_deg": tessel_core::math::GOLDEN_ANGLE_DEG
                }),
            )
        }
        other => {
            return Err(AiError::InvalidArguments(format!(
                "unknown curve kind '{other}'; expected 'catenary', 'helix', or 'phyllotaxis'"
            )));
        }
    };

    let hard_limit =
        effective_creation_max_triangles(scene, target_group, parse_opt_max_triangles(args)?);
    check_generated_triangle_limit("mesh_create_math_curve", mesh.triangle_count(), hard_limit)?;

    let name = parse_opt_str(args, "name")?
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(default_name)
        .to_string();
    let vertices = mesh.vertices.len();
    let triangles = mesh.triangle_count();

    let import_cmd = Command::ImportLowPolyMesh {
        name: name.clone(),
        mesh: Box::new(mesh),
    };
    let created_id = if let Some(pos) = position {
        let predicted_id = NodeId(scene.next_node_id());
        let create_cmd = if scene.is_studio_workspace() {
            let resolved_child = target_group
                .filter(|gp| gp.is_studio_direct_child_group())
                .cloned()
                .or_else(|| {
                    scene
                        .selected_node
                        .and_then(|nid| tessel_core::resolve_studio_child_group_for_node(scene, nid))
                })
                .ok_or_else(|| {
                    AiError::Core(tessel_core::CoreError::StudioHierarchyViolation(
                        "TesselStudio requires creating objects inside a registered Child Group ('group-scenes/<main>/<child>'); select a Child Group or pass group_path via tessel_change".into(),
                    ))
                })?;
            Command::CreateInStudioChildGroup {
                child_group_path: resolved_child,
                parent_node: None,
                command: Box::new(import_cmd),
            }
        } else {
            import_cmd
        };
        history.execute(
            scene,
            Command::Transaction(vec![
                create_cmd,
                Command::SetNodeTransform {
                    node_id: predicted_id,
                    transform: Transform {
                        translation: pos,
                        ..Transform::default()
                    },
                },
            ]),
        )?;
        predicted_id
    } else {
        execute_node_creation(history, scene, import_cmd, target_group, None)?;
        scene.selected_node.ok_or_else(|| {
            AiError::InvalidArguments("failed to create math curve mesh node".into())
        })?
    };

    Ok(json!({
        "ok": true,
        "node_id": created_id.0,
        "name": name,
        "kind": kind,
        "vertices": vertices,
        "triangles": triangles,
        "curve": extra_meta
    }))
}

pub(super) fn execute_analyze_curvature_uv(
    args: &Value,
    scene: &SceneState,
) -> Result<Value, AiError> {
    let node_id = resolve_lowpoly_node_id(args, scene)?;
    let mesh = scene
        .lowpoly_meshes
        .get(&node_id)
        .ok_or(tessel_core::CoreError::NodeNotFound(node_id))?;
    let tex_res = parse_opt_u32(args, "texture_resolution", 512)?.clamp(16, 16384);
    let include_samples = parse_opt_bool_default(args, "include_samples", false)?;

    let curv = compute_mesh_mean_curvature(mesh);
    let uv = analyze_mesh_uv_texel_density(mesh, tex_res);

    let mut out = json!({
        "ok": true,
        "node_id": node_id.0,
        "curvature": {
            "vertex_count": curv.samples.len(),
            "min_curvature": curv.min_curvature,
            "max_curvature": curv.max_curvature,
            "mean_abs_curvature": curv.mean_abs_curvature,
            "convex_vertex_count": curv.convex_vertex_count,
            "concave_vertex_count": curv.concave_vertex_count
        },
        "uv_texel_density": {
            "texture_resolution": uv.texture_resolution,
            "face_count": uv.face_count,
            "has_uvs": uv.has_uvs,
            "missing_uv_face_count": uv.missing_uv_face_count,
            "min_texels_per_meter": uv.min_texels_per_meter,
            "max_texels_per_meter": uv.max_texels_per_meter,
            "mean_texels_per_meter": uv.mean_texels_per_meter,
            "std_dev_texels_per_meter": uv.std_dev_texels_per_meter,
            "uniformity_ratio": uv.uniformity_ratio,
            "max_stretch_ratio": uv.max_stretch_ratio,
            "flipped_face_count": uv.flipped_face_count,
            "out_of_bounds_face_count": uv.out_of_bounds_face_count
        }
    });

    if include_samples {
        out["curvature"]["samples"] = serde_json::to_value(&curv.samples)?;
        out["uv_texel_density"]["faces"] = serde_json::to_value(&uv.faces)?;
    }

    Ok(out)
}

pub(super) fn execute_apply_three_point_lighting(
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    target_group: Option<&GroupPath>,
) -> Result<Value, AiError> {
    let preset = match parse_opt_str(args, "preset")? {
        None => ThreePointLightPreset::NeutralStudio,
        Some(raw) => ThreePointLightPreset::parse(raw).ok_or_else(|| {
            AiError::InvalidArguments(format!(
                "unknown preset '{raw}'; expected 'neutral_studio', 'dramatic_rembrandt', 'soft_product', or 'rim_silhouette'"
            ))
        })?,
    };
    let name_prefix = parse_opt_str(args, "name_prefix")?
        .filter(|s| !s.trim().is_empty())
        .unwrap_or("Studio");

    let target_node = resolve_optional_single_node_id(args, "node_id", "node_name", scene)?;
    let (bmin, bmax) = if let Some(nid) = target_node {
        let table = scene.cached_world_matrices();
        scene
            .node_world_bounds_with_table(nid, table)
            .unwrap_or((Vec3::splat(-0.5), Vec3::splat(0.5)))
    } else {
        scene_visible_world_bounds(scene).unwrap_or((Vec3::splat(-0.5), Vec3::splat(0.5)))
    };

    let center = (bmin + bmax) * 0.5;
    let radius = ((bmax - bmin).length() * 0.5).max(0.25);
    let camera_pos = parse_opt_vec3(args, "camera_position")?
        .unwrap_or(center + Vec3::new(0.0, radius * 0.75, radius * 3.0));

    let sol = solve_three_point_studio_lights(bmin, bmax, camera_pos, preset)?;

    let mut light_entries = Vec::with_capacity(3);
    let mut cmds = Vec::with_capacity(3);
    for solved in [&sol.key, &sol.fill, &sol.rim] {
        let light_name = format!("{name_prefix}_{}", solved.role);
        let tr = Transform {
            translation: solved.position,
            rotation: solved.rotation,
            scale: Vec3::ONE,
        };
        if let Some(existing_id) = scene.nodes.values().find_map(|n| {
            (n.kind == tessel_core::NodeKind::Light && n.name == light_name).then_some(n.id)
        }) {
            cmds.push(Command::UpdateLightNode {
                node_id: existing_id,
                light: solved.light,
            });
            cmds.push(Command::SetNodeTransform {
                node_id: existing_id,
                transform: tr,
            });
        } else {
            let add_cmd = Command::AddLightNode {
                name: light_name.clone(),
                light: solved.light,
                transform: tr,
                parent: None,
            };
            if scene.is_studio_workspace() {
                let child_gp = target_group
                    .filter(|gp| gp.is_studio_direct_child_group())
                    .cloned()
                    .or_else(|| {
                        target_node.and_then(|nid| {
                            tessel_core::resolve_studio_child_group_for_node(scene, nid)
                        })
                    })
                    .or_else(|| {
                        scene.selected_node.and_then(|nid| {
                            tessel_core::resolve_studio_child_group_for_node(scene, nid)
                        })
                    })
                    .ok_or_else(|| {
                        AiError::Core(tessel_core::CoreError::StudioHierarchyViolation(
                            "TesselStudio requires creating 3-point lights inside a registered Child Group ('group-scenes/<main>/<child>'); select a Child Group, pass node_id, or pass group_path via tessel_change".into(),
                        ))
                    })?;
                cmds.push(Command::CreateInStudioChildGroup {
                    child_group_path: child_gp,
                    parent_node: None,
                    command: Box::new(add_cmd),
                });
            } else {
                cmds.push(add_cmd);
            }
        }
        light_entries.push(json!({
            "role": solved.role,
            "name": light_name,
            "kind": solved.light.kind.as_str(),
            "position": solved.position.to_array(),
            "direction": solved.direction.to_array(),
            "color": solved.light.color,
            "intensity": solved.light.intensity,
            "range": solved.light.range
        }));
    }

    history.execute(scene, Command::Transaction(cmds))?;

    Ok(json!({
        "ok": true,
        "preset": preset.as_str(),
        "target_center": sol.target_center.to_array(),
        "bounding_radius": sol.bounding_radius,
        "lights": light_entries
    }))
}
