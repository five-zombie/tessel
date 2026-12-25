use std::path::Path;

use serde_json::{json, Value};
use tessel_core::{BoneId, Command, HistoryStack, NodeId, PaletteIndex, SceneState, VoxelCoord};

use crate::error::AiError;

pub(super) const MAX_COORD_ABS: i32 = tessel_core::MAX_VOXEL_COORD_ABS;
pub(super) const MAX_BATCH_VOXELS: usize = tessel_core::MAX_VOXEL_OP_EDITS;
pub(super) const MAX_RAW_VERTICES: usize = 65_536;
pub(super) const MAX_RAW_FACES: usize = 65_536;
pub(super) const MAX_VERTEX_EDIT_BATCH: usize = 65_536;
pub(super) const MAX_RIBBON_POINTS: usize = 2_048;

/// Normalizes a Level-1 exact-string enum token, rejecting control characters (other than `\t`),
/// NBSP (`\u{00A0}`), BOM (`\u{FEFF}`), and zero-width characters (`D21-02`, `D22-02`).
pub(super) fn normalize_strict_enum_str(raw: &str, field: &str) -> Result<String, AiError> {
    if raw.contains(|c: char| {
        (c.is_control() && c != '\t')
            || matches!(
                c,
                '\u{00A0}' | '\u{FEFF}' | '\u{200B}' | '\u{200C}' | '\u{200D}'
            )
    }) {
        return Err(AiError::InvalidArguments(format!(
            "'{field}' contains forbidden control or invisible characters"
        )));
    }
    Ok(raw.trim_matches([' ', '\t']).to_ascii_lowercase())
}

pub(super) fn parse_opt_bool_default(
    args: &Value,
    field: &str,
    default: bool,
) -> Result<bool, AiError> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(AiError::InvalidArguments(format!(
            "'{field}' must be a boolean"
        ))),
    }
}

pub(super) fn parse_opt_f32_opt(args: &Value, field: &str) -> Result<Option<f32>, AiError> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => {
            let n = v
                .as_f64()
                .ok_or_else(|| AiError::InvalidArguments(format!("'{field}' must be a number")))?
                as f32;
            if !n.is_finite() {
                return Err(AiError::InvalidArguments(format!(
                    "'{field}' must be finite"
                )));
            }
            Ok(Some(n))
        }
    }
}

pub(super) fn parse_opt_f32_finite(
    args: &Value,
    field: &str,
    default: f32,
) -> Result<f32, AiError> {
    Ok(parse_opt_f32_opt(args, field)?.unwrap_or(default))
}

pub(super) fn execute_commands(
    history: &mut HistoryStack,
    scene: &mut SceneState,
    mut cmds: Vec<Command>,
) -> Result<(), AiError> {
    match cmds.len() {
        0 => Ok(()),
        1 => {
            if let Some(cmd) = cmds.pop() {
                history.execute(scene, cmd)?;
            }
            Ok(())
        }
        _ => {
            history.execute(scene, Command::Transaction(cmds))?;
            Ok(())
        }
    }
}

pub(super) fn parse_opt_u32(args: &Value, field: &str, default: u32) -> Result<u32, AiError> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => {
            let raw = v.as_u64().ok_or_else(|| {
                AiError::InvalidArguments(format!("'{field}' must be a non-negative integer"))
            })?;
            u32::try_from(raw)
                .map_err(|_| AiError::InvalidArguments(format!("'{field}' out of u32 range")))
        }
    }
}

pub(super) fn parse_opt_usize(args: &Value, field: &str, default: usize) -> Result<usize, AiError> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(default),
        Some(v) => {
            let raw = v.as_u64().ok_or_else(|| {
                AiError::InvalidArguments(format!("'{field}' must be a non-negative integer"))
            })?;
            usize::try_from(raw)
                .map_err(|_| AiError::InvalidArguments(format!("'{field}' out of usize range")))
        }
    }
}

pub(super) fn parse_opt_str<'a>(args: &'a Value, field: &str) -> Result<Option<&'a str>, AiError> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(s)) => Ok(Some(s.as_str())),
        Some(_) => Err(AiError::InvalidArguments(format!(
            "'{field}' must be a string"
        ))),
    }
}

pub(super) fn parse_opt_bool_opt(args: &Value, field: &str) -> Result<Option<bool>, AiError> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Bool(b)) => Ok(Some(*b)),
        Some(_) => Err(AiError::InvalidArguments(format!(
            "'{field}' must be a boolean"
        ))),
    }
}

pub(super) fn parse_opt_usize_opt(args: &Value, field: &str) -> Result<Option<usize>, AiError> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => {
            let raw = v.as_u64().ok_or_else(|| {
                AiError::InvalidArguments(format!("'{field}' must be a non-negative integer"))
            })?;
            usize::try_from(raw)
                .map(Some)
                .map_err(|_| AiError::InvalidArguments(format!("'{field}' out of usize range")))
        }
    }
}

pub(super) fn parse_interpolation_strict(
    obj: &Value,
) -> Result<tessel_core::KeyframeInterpolation, AiError> {
    let mode = match obj.get("interpolation") {
        None | Some(Value::Null) => "linear",
        Some(Value::String(s)) => s.as_str(),
        Some(_) => {
            return Err(AiError::InvalidArguments(
                "'interpolation' must be a string".into(),
            ));
        }
    };
    match mode {
        "linear" => Ok(tessel_core::KeyframeInterpolation::Linear),
        "step" => Ok(tessel_core::KeyframeInterpolation::Step),
        "ease_in" => Ok(tessel_core::KeyframeInterpolation::EaseIn),
        "ease_out" => Ok(tessel_core::KeyframeInterpolation::EaseOut),
        "ease_in_out" => Ok(tessel_core::KeyframeInterpolation::EaseInOut),
        "cubic_bezier" => {
            let (p1x, p1y, p2x, p2y) = match obj.get("bezier") {
                None | Some(Value::Null) => (0.25, 0.1, 0.25, 1.0),
                Some(val) => {
                    let a = val.as_array().ok_or_else(|| {
                        AiError::InvalidArguments(
                            "'bezier' must be an array of 4 numbers [p1x,p1y,p2x,p2y]".into(),
                        )
                    })?;
                    if a.len() != 4 {
                        return Err(AiError::InvalidArguments(
                            "'bezier' must have exactly 4 numbers [p1x,p1y,p2x,p2y]".into(),
                        ));
                    }
                    let mut pts = [0.0f32; 4];
                    for (i, item) in a.iter().enumerate() {
                        let v = item.as_f64().ok_or_else(|| {
                            AiError::InvalidArguments(
                                "'bezier' entries must be finite numbers".into(),
                            )
                        })? as f32;
                        if !v.is_finite() {
                            return Err(AiError::InvalidArguments(
                                "'bezier' entries must be finite numbers".into(),
                            ));
                        }
                        pts[i] = v;
                    }
                    if !(0.0..=1.0).contains(&pts[0])
                        || !(-1.0..=2.0).contains(&pts[1])
                        || !(0.0..=1.0).contains(&pts[2])
                        || !(-1.0..=2.0).contains(&pts[3])
                    {
                        return Err(AiError::InvalidArguments(
                            "'bezier' control points must satisfy p1x,p2x in 0.0..=1.0 and p1y,p2y in -1.0..=2.0".into(),
                        ));
                    }
                    (pts[0], pts[1], pts[2], pts[3])
                }
            };
            Ok(tessel_core::KeyframeInterpolation::CubicBezier { p1x, p1y, p2x, p2y })
        }
        other => Err(AiError::InvalidArguments(format!(
            "unsupported interpolation '{other}'; use linear|step|ease_in|ease_out|ease_in_out|cubic_bezier"
        ))),
    }
}

pub(super) fn bone_world_rest_transform(
    rig: &tessel_core::CharacterRig,
    bone_id: BoneId,
) -> Option<(glam::Vec3, glam::Quat)> {
    let mut chain = Vec::new();
    let mut cur = Some(bone_id);
    while let Some(id) = cur {
        if chain.len() > rig.bones.len() {
            return None;
        }
        let b = rig.bones.iter().find(|b| b.id == id)?;
        chain.push(b);
        cur = b.parent;
    }
    let mut world_pos = glam::Vec3::ZERO;
    let mut world_rot = glam::Quat::IDENTITY;
    for b in chain.into_iter().rev() {
        world_pos += world_rot * b.rest_local.translation;
        world_rot = tessel_core::safe_quat_normalize(world_rot * b.rest_local.rotation);
    }
    Some((world_pos, world_rot))
}

pub(super) fn is_disk_write_tool(name: &str) -> bool {
    matches!(
        name,
        "project_save"
            | "project_export"
            | "project_prefab_save"
            | "project_convert_legacy"
            | "workspace_mkdir"
            | "workspace_move_file"
            | "character_export_rig"
            | "mesh_bake_vat"
            | "mesh_bake_maps"
            | "pixel_export_sprite_sheet"
            | "voxel_export"
            | "viewport_render_turntable_gif"
            | "viewport_render_bookmarks"
    )
}

/// Removes any node in `ids` whose ancestor is also present in `ids`, preventing double-shifting
/// when applying world-space bulk deltas or bulk grounding across hierarchical matches.
pub(super) fn filter_out_descendants(scene: &SceneState, ids: &[NodeId]) -> Vec<NodeId> {
    if ids.len() <= 1 {
        return ids.to_vec();
    }
    let id_set: std::collections::BTreeSet<NodeId> = ids.iter().copied().collect();
    ids.iter()
        .copied()
        .filter(|&id| {
            let mut cur = scene.nodes.get(&id).and_then(|n| n.parent);
            let mut hops = 0usize;
            while let Some(pid) = cur {
                if id_set.contains(&pid) {
                    return false;
                }
                hops += 1;
                if hops > scene.nodes.len() {
                    break;
                }
                cur = scene.nodes.get(&pid).and_then(|n| n.parent);
            }
            true
        })
        .collect()
}

/// Returns a canonical (or absolute fallback) display string for the sandboxed export directory.
pub(crate) fn canonical_export_dir_string(allowed_export_dir: &Path) -> String {
    std::fs::canonicalize(allowed_export_dir)
        .or_else(|_| std::path::absolute(allowed_export_dir))
        .unwrap_or_else(|_| allowed_export_dir.to_path_buf())
        .display()
        .to_string()
}

pub(super) fn parse_opt_bool(args: &Value, field: &str) -> Result<bool, AiError> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(false),
        Some(Value::Bool(b)) => Ok(*b),
        Some(_) => Err(AiError::InvalidArguments(format!(
            "'{field}' must be a boolean"
        ))),
    }
}

pub(super) fn check_coord(c: VoxelCoord) -> Result<(), AiError> {
    if c.x.abs() > MAX_COORD_ABS || c.y.abs() > MAX_COORD_ABS || c.z.abs() > MAX_COORD_ABS {
        return Err(AiError::OutOfBounds);
    }
    Ok(())
}

pub(super) fn parse_ivec3(val: &Value, field: &str) -> Result<VoxelCoord, AiError> {
    let arr = val
        .get(field)
        .and_then(Value::as_array)
        .ok_or_else(|| AiError::InvalidArguments(format!("missing array '{field}'")))?;
    if arr.len() != 3 {
        return Err(AiError::InvalidArguments(format!(
            "'{field}' must have 3 integers"
        )));
    }
    let x_raw = arr[0]
        .as_i64()
        .ok_or_else(|| AiError::InvalidArguments(format!("'{field}[0]' must be int")))?;
    let y_raw = arr[1]
        .as_i64()
        .ok_or_else(|| AiError::InvalidArguments(format!("'{field}[1]' must be int")))?;
    let z_raw = arr[2]
        .as_i64()
        .ok_or_else(|| AiError::InvalidArguments(format!("'{field}[2]' must be int")))?;
    let x = i32::try_from(x_raw).map_err(|_| AiError::OutOfBounds)?;
    let y = i32::try_from(y_raw).map_err(|_| AiError::OutOfBounds)?;
    let z = i32::try_from(z_raw).map_err(|_| AiError::OutOfBounds)?;
    let c = VoxelCoord::new(x, y, z);
    check_coord(c)?;
    Ok(c)
}

pub(super) fn parse_opt_vec3(val: &Value, field: &str) -> Result<Option<glam::Vec3>, AiError> {
    let Some(raw) = val.get(field) else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    let arr = raw.as_array().ok_or_else(|| {
        AiError::InvalidArguments(format!("'{field}' must be an array of 3 numbers"))
    })?;
    if arr.len() != 3 {
        return Err(AiError::InvalidArguments(format!(
            "'{field}' must have 3 numbers"
        )));
    }
    let mut out = [0.0f32; 3];
    for (i, item) in arr.iter().enumerate() {
        let v = item
            .as_f64()
            .ok_or_else(|| AiError::InvalidArguments(format!("'{field}[{i}]' must be number")))?
            as f32;
        if !v.is_finite() {
            return Err(AiError::InvalidArguments(format!(
                "'{field}[{i}]' must be finite"
            )));
        }
        out[i] = v;
    }
    Ok(Some(glam::Vec3::from_array(out)))
}

pub(super) fn parse_grounding_args(
    args: &Value,
) -> Result<(Vec<NodeId>, tessel_core::GroundingOptions), AiError> {
    let mut surface_ids = Vec::new();
    match args.get("surface_node_id") {
        None | Some(Value::Null) => {}
        Some(v) => {
            let id = v.as_u64().filter(|&n| n >= 1).ok_or_else(|| {
                AiError::InvalidArguments("'surface_node_id' must be an integer >= 1".into())
            })?;
            surface_ids.push(NodeId(id));
        }
    }
    match args.get("surface_node_ids") {
        None | Some(Value::Null) => {}
        Some(v) => {
            let arr = v.as_array().ok_or_else(|| {
                AiError::InvalidArguments("'surface_node_ids' must be an array of node IDs".into())
            })?;
            if arr.len() > 64 {
                return Err(AiError::InvalidArguments(
                    "'surface_node_ids' may contain at most 64 entries".into(),
                ));
            }
            for item in arr {
                let id = item.as_u64().filter(|&n| n >= 1).ok_or_else(|| {
                    AiError::InvalidArguments(
                        "'surface_node_ids' entries must be integers >= 1".into(),
                    )
                })?;
                let nid = NodeId(id);
                if !surface_ids.contains(&nid) {
                    surface_ids.push(nid);
                }
            }
        }
    }

    let mut contact_chains = Vec::new();
    match args.get("contact_chains") {
        None | Some(Value::Null) => {}
        Some(v) => {
            let arr = v.as_array().ok_or_else(|| {
                AiError::InvalidArguments(
                    "'contact_chains' must be an array of [root_id, mid_id, end_id]".into(),
                )
            })?;
            if arr.len() > 16 {
                return Err(AiError::InvalidArguments(
                    "'contact_chains' may contain at most 16 entries".into(),
                ));
            }
            for item in arr {
                let ids = item.as_array().ok_or_else(|| {
                    AiError::InvalidArguments(
                        "'contact_chains' entries must be [root_id, mid_id, end_id]".into(),
                    )
                })?;
                if ids.len() != 3 {
                    return Err(AiError::InvalidArguments(
                        "'contact_chains' entries must have 3 bone IDs".into(),
                    ));
                }
                let parse_bid = |v: &Value| -> Result<BoneId, AiError> {
                    let raw = v
                        .as_u64()
                        .and_then(|n| u32::try_from(n).ok())
                        .ok_or_else(|| {
                            AiError::InvalidArguments("contact chain bone_id must be u32".into())
                        })?;
                    Ok(BoneId(raw))
                };
                contact_chains.push(tessel_core::ContactChain {
                    root: parse_bid(&ids[0])?,
                    mid: parse_bid(&ids[1])?,
                    end: parse_bid(&ids[2])?,
                });
            }
        }
    }

    let defaults = tessel_core::GroundingOptions::default();
    let step_up_clearance =
        parse_opt_f32_finite(args, "step_up_clearance", defaults.step_up_clearance)?;
    if !(0.05..=20.0).contains(&step_up_clearance) {
        return Err(AiError::InvalidArguments(
            "'step_up_clearance' must be in 0.05..=20.0".into(),
        ));
    }
    let footprint_half_length = parse_opt_f32_finite(
        args,
        "footprint_half_length",
        defaults.footprint_half_length,
    )?;
    if !(0.0..=1.0).contains(&footprint_half_length) {
        return Err(AiError::InvalidArguments(
            "'footprint_half_length' must be in 0.0..=1.0".into(),
        ));
    }

    Ok((
        surface_ids,
        tessel_core::GroundingOptions {
            solve_foot_ik: parse_opt_bool_default(args, "solve_foot_ik", false)?,
            align_foot_normal: parse_opt_bool_default(args, "align_foot_normal", false)?,
            pelvis_tilt: parse_opt_bool_default(args, "pelvis_tilt", false)?,
            step_up_clearance,
            footprint_half_length,
            contact_chains,
        },
    ))
}

pub(super) fn parse_rotation_deg(val: &Value) -> Result<glam::Quat, AiError> {
    let arr = val
        .get("rotation_deg")
        .and_then(Value::as_array)
        .ok_or_else(|| AiError::InvalidArguments("missing array 'rotation_deg'".into()))?;
    if arr.len() != 3 {
        return Err(AiError::InvalidArguments(
            "'rotation_deg' must have 3 numbers [pitch, yaw, roll]".into(),
        ));
    }
    let rx = arr[0]
        .as_f64()
        .ok_or_else(|| AiError::InvalidArguments("'rotation_deg[0]' must be number".into()))?
        as f32;
    let ry = arr[1]
        .as_f64()
        .ok_or_else(|| AiError::InvalidArguments("'rotation_deg[1]' must be number".into()))?
        as f32;
    let rz = arr[2]
        .as_f64()
        .ok_or_else(|| AiError::InvalidArguments("'rotation_deg[2]' must be number".into()))?
        as f32;
    if !rx.is_finite() || !ry.is_finite() || !rz.is_finite() {
        return Err(AiError::InvalidArguments(
            "'rotation_deg' values must be finite".into(),
        ));
    }
    Ok(glam::Quat::from_euler(
        glam::EulerRot::XYZ,
        rx.to_radians(),
        ry.to_radians(),
        rz.to_radians(),
    ))
}

/// Parses a `bone_id` u64 argument into a [`BoneId`] (rejects overflow).
pub(super) fn parse_bone_id(args: &Value, key: &str) -> Result<BoneId, AiError> {
    let raw = args
        .get(key)
        .and_then(Value::as_u64)
        .ok_or_else(|| AiError::InvalidArguments(format!("missing '{key}'")))?;
    Ok(BoneId(u32::try_from(raw).map_err(|_| {
        AiError::InvalidArguments(format!("'{key}' overflows u32"))
    })?))
}

/// Converts a quaternion to XYZ euler degrees (matches `rotation_deg` input order).
/// Preserves clean pure-Y rotations (e.g. `[0, 180, 0]`) without XYZ gimbal flip and strips `-0.0`.
pub(super) fn quat_to_degrees(q: glam::Quat) -> [f32; 3] {
    let qn = tessel_core::safe_quat_normalize(q);
    let clean = |v: f32| if v.abs() < 1e-5 { 0.0 } else { v };
    if qn.x.abs() <= 1e-6 && qn.z.abs() <= 1e-6 && qn.y.abs() > 1e-6 {
        let mut deg = (2.0 * qn.y.atan2(qn.w)).to_degrees();
        while deg > 180.0 {
            deg -= 360.0;
        }
        while deg <= -180.0 {
            deg += 360.0;
        }
        return [0.0, clean(deg), 0.0];
    }
    let (x, y, z) = qn.to_euler(glam::EulerRot::XYZ);
    [
        clean(x.to_degrees()),
        clean(y.to_degrees()),
        clean(z.to_degrees()),
    ]
}

pub(super) fn parse_palette_index(val: &Value, default: u8) -> Result<PaletteIndex, AiError> {
    let raw = val
        .get("palette_index")
        .and_then(Value::as_u64)
        .unwrap_or(u64::from(default));
    let byte =
        u8::try_from(raw).map_err(|_| AiError::InvalidArguments("palette_index > 255".into()))?;
    Ok(PaletteIndex::new(byte)?)
}

pub(super) fn parse_opt_palette_index(
    args: &Value,
    default_if_missing: Option<u8>,
) -> Result<Option<PaletteIndex>, AiError> {
    match args.get("palette_index") {
        Some(Value::Null) => Ok(None),
        Some(v) => {
            let raw = v.as_u64().ok_or_else(|| {
                AiError::InvalidArguments(
                    "'palette_index' must be an integer 1..=255 or null".into(),
                )
            })?;
            let byte = u8::try_from(raw)
                .map_err(|_| AiError::InvalidArguments("'palette_index' must be 1..=255".into()))?;
            Ok(Some(PaletteIndex::new(byte)?))
        }
        None => match default_if_missing {
            Some(d) => Ok(Some(PaletteIndex::new(d)?)),
            None => Ok(None),
        },
    }
}

pub(super) fn find_voxel_node(args: &Value, scene: &SceneState) -> Result<NodeId, AiError> {
    if let Some(raw_id) = args.get("node_id").and_then(Value::as_u64) {
        let id = NodeId(raw_id);
        if scene.voxel_volumes.contains_key(&id) {
            return Ok(id);
        }
        return Err(AiError::InvalidArguments(format!(
            "voxel volume node {} not found",
            id.0
        )));
    }
    scene
        .active_voxel_node()
        .ok_or_else(|| AiError::InvalidArguments("no voxel volume node in scene".into()))
}

pub(super) fn find_pixel_node(args: &Value, scene: &SceneState) -> Result<NodeId, AiError> {
    if let Some(raw_id) = args.get("node_id").and_then(Value::as_u64) {
        let id = NodeId(raw_id);
        if scene.pixel_canvases.contains_key(&id) {
            return Ok(id);
        }
        return Err(AiError::InvalidArguments(format!(
            "pixel canvas node {} not found",
            id.0
        )));
    }
    scene
        .active_pixel_node()
        .ok_or_else(|| AiError::InvalidArguments("no pixel canvas node in scene".into()))
}

pub(super) fn resolve_voxel_node(
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) -> Result<NodeId, AiError> {
    if let Some(raw_id) = args.get("node_id").and_then(Value::as_u64) {
        return Ok(NodeId(raw_id));
    }
    if let Some(existing) = scene.active_voxel_node() {
        return Ok(existing);
    }
    history.execute(
        scene,
        Command::CreateVoxelVolume {
            name: "AI Voxel".into(),
        },
    )?;
    scene
        .active_voxel_node()
        .ok_or_else(|| AiError::InvalidArguments("failed to create voxel volume".into()))
}

/// Resolves `node_id` to a pixel canvas, creating a default 32x32 canvas when
/// neither an explicit id nor an active pixel node exists (routing through
/// [`super::guards::execute_node_creation`] so `.tesselstudio` group invariants are preserved).
pub(super) fn resolve_pixel_node(
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    target_group: Option<&tessel_core::GroupPath>,
) -> Result<NodeId, AiError> {
    if let Some(raw_id) = args.get("node_id").and_then(Value::as_u64) {
        return Ok(NodeId(raw_id));
    }
    if let Some(existing) = scene.active_pixel_node() {
        return Ok(existing);
    }
    super::guards::execute_node_creation(
        history,
        scene,
        Command::CreatePixelCanvas {
            name: "AI Pixel".into(),
            width: 32,
            height: 32,
        },
        target_group,
        None,
    )?;
    scene
        .active_pixel_node()
        .ok_or_else(|| AiError::InvalidArguments("failed to create pixel canvas".into()))
}

/// Resolves `frame` to a canvas frame index, defaulting to the active frame.
pub(super) fn resolve_pixel_frame(
    args: &Value,
    frame_count: usize,
    active_frame: usize,
) -> Result<usize, AiError> {
    let frame = args
        .get("frame")
        .and_then(Value::as_u64)
        .map_or(active_frame, |f| f as usize);
    if frame >= frame_count {
        return Err(AiError::InvalidArguments(format!(
            "pixel frame {frame} out of range (0..{frame_count})"
        )));
    }
    Ok(frame)
}

/// Builds a JSON summary of one canvas frame's layers for MCP responses.
pub(super) fn pixel_frame_summary(frame: &tessel_core::PixelFrame) -> Vec<Value> {
    frame
        .layers
        .iter()
        .enumerate()
        .map(|(idx, l)| {
            json!({
                "id": l.id.0,
                "name": l.name,
                "visible": l.visible,
                "opacity": l.opacity,
                "active": idx == frame.active_layer,
                "painted_pixels": l.pixels().iter().flatten().count(),
            })
        })
        .collect()
}

/// Resolves `clip_index` or `clip_name` without mutating the scene.
/// When `auto_create` is true and `clip_name` does not yet exist, returns the planned
/// index along with `Some(Command::AddAnimationClip { .. })` so the caller can bundle it
/// atomically into a single `Command::Transaction`.
pub(super) fn plan_clip_index_or_create(
    args: &Value,
    scene: &SceneState,
    auto_create: bool,
    default_duration: f32,
) -> Result<(usize, Option<Command>), AiError> {
    if let Some(idx) = parse_opt_usize_opt(args, "clip_index")? {
        return Ok((idx, None));
    }
    if let Some(name) = parse_opt_str(args, "clip_name")? {
        if name.trim().is_empty() {
            return Err(AiError::InvalidArguments(
                "'clip_name' must not be empty".into(),
            ));
        }
        let existing = scene
            .character_rig
            .as_ref()
            .and_then(|r| r.animations.iter().position(|c| c.name == name));
        if let Some(i) = existing {
            return Ok((i, None));
        }
        if !auto_create {
            return Err(AiError::InvalidArguments(format!(
                "unknown animation clip '{name}'"
            )));
        }
        let fallback_dur = default_duration.clamp(0.05, 600.0);
        let duration_secs = parse_opt_f32_finite(args, "duration_secs", fallback_dur)?;
        if !(0.05..=600.0).contains(&duration_secs) {
            return Err(AiError::InvalidArguments(
                "'duration_secs' must be finite in 0.05..=600.0".into(),
            ));
        }
        let planned_idx = scene
            .character_rig
            .as_ref()
            .map_or(0, |r| r.animations.len());
        return Ok((
            planned_idx,
            Some(Command::AddAnimationClip {
                name: name.to_string(),
                duration_secs,
            }),
        ));
    }
    Ok((
        scene
            .character_rig
            .as_ref()
            .map_or(0, |r| r.active_animation),
        None,
    ))
}

/// Resolves `clip_index` or `clip_name` without creating a clip.
pub(super) fn resolve_clip_index_readonly(
    args: &Value,
    scene: &SceneState,
) -> Result<usize, AiError> {
    plan_clip_index_or_create(args, scene, false, 2.0).map(|(idx, _)| idx)
}

/// Resolves `clip_index` or `clip_name` to a clip index. With `auto_create`,
/// a missing clip name creates a new clip (needs `duration_secs`, default 2.0);
/// otherwise unknown names are an error. Falls back to the active clip.
pub(super) fn resolve_clip_index(
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    auto_create: bool,
) -> Result<usize, AiError> {
    let (idx, create_cmd) = plan_clip_index_or_create(args, scene, auto_create, 2.0)?;
    if let Some(cmd) = create_cmd {
        history.execute(scene, cmd)?;
    }
    Ok(idx)
}

/// Resolves `"$N.field"` / `"$N.a.b"` placeholders in `scene_batch` arguments against prior results.
pub(super) fn resolve_batch_refs(value: &Value, results: &[Value]) -> Result<Value, AiError> {
    match value {
        Value::String(s) if s.starts_with('$') => {
            let rest = &s[1..];
            let Some((idx_str, path)) = rest.split_once('.') else {
                return Ok(value.clone());
            };
            let Ok(idx) = idx_str.parse::<usize>() else {
                return Ok(value.clone());
            };
            let mut cur = results.get(idx).ok_or_else(|| {
                AiError::InvalidArguments(format!(
                    "batch reference '{s}' out of range (only {} prior results)",
                    results.len()
                ))
            })?;
            if cur.get("ok") == Some(&Value::Bool(false)) && cur.get("error").is_some() {
                return Err(AiError::InvalidArguments(format!(
                    "batch reference '{s}' targets failed call #{idx}"
                )));
            }
            for seg in path.split('.') {
                cur = if let Some(obj) = cur.as_object() {
                    obj.get(seg)
                } else if let Some(arr) = cur.as_array() {
                    seg.parse::<usize>().ok().and_then(|i| arr.get(i))
                } else {
                    None
                }
                .ok_or_else(|| {
                    AiError::InvalidArguments(format!(
                        "batch reference '{s}' missing segment '{seg}'"
                    ))
                })?;
            }
            Ok(cur.clone())
        }
        Value::Array(items) => {
            let mut out = Vec::with_capacity(items.len());
            for item in items {
                out.push(resolve_batch_refs(item, results)?);
            }
            Ok(Value::Array(out))
        }
        Value::Object(map) => {
            let mut out = serde_json::Map::with_capacity(map.len());
            for (k, v) in map {
                out.insert(k.clone(), resolve_batch_refs(v, results)?);
            }
            Ok(Value::Object(out))
        }
        _ => Ok(value.clone()),
    }
}

pub(super) fn parse_symmetry_3d(args: &Value) -> Result<tessel_core::Symmetry3D, AiError> {
    Ok(tessel_core::Symmetry3D {
        x: parse_opt_bool(args, "mirror_x")?,
        y: parse_opt_bool(args, "mirror_y")?,
        z: parse_opt_bool(args, "mirror_z")?,
    })
}

pub(super) fn parse_symmetry_2d(args: &Value) -> Result<tessel_core::Symmetry2D, AiError> {
    Ok(tessel_core::Symmetry2D {
        x: parse_opt_bool(args, "mirror_x")?,
        y: parse_opt_bool(args, "mirror_y")?,
    })
}

/// Linear-time glob matcher supporting `*` (0+ chars) and `?` (single char).
/// Safe against catastrophic backtracking on untrusted patterns.
pub fn glob_match(pattern: &str, text: &str) -> bool {
    const MAX_GLOB_CHARS: usize = 256;
    let p: Vec<char> = pattern.chars().take(MAX_GLOB_CHARS).collect();
    let t: Vec<char> = text.chars().collect();
    let (mut pi, mut ti) = (0usize, 0usize);
    let mut star_pi: Option<usize> = None;
    let mut star_ti: usize = 0;

    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star_pi = Some(pi);
            star_ti = ti;
            pi += 1;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

pub(super) fn pattern_has_glob_wildcard(pattern: &str) -> bool {
    pattern.contains('*') || pattern.contains('?')
}

/// Matches scene node IDs by exact name or glob pattern (`*`, `?`) in deterministic `NodeId` order.
pub(super) fn match_node_ids_by_name_pattern(
    scene: &SceneState,
    raw_pattern: &str,
) -> Result<Vec<NodeId>, AiError> {
    let pattern = raw_pattern.trim();
    if pattern.is_empty() {
        return Err(AiError::InvalidArguments(
            "'node_name' must not be empty".into(),
        ));
    }
    let has_glob = pattern_has_glob_wildcard(pattern);
    let matched: Vec<NodeId> = scene
        .nodes
        .iter()
        .filter_map(|(&id, node)| {
            let ok = if has_glob {
                glob_match(pattern, &node.name)
            } else {
                node.name == pattern
            };
            ok.then_some(id)
        })
        .collect();
    Ok(matched)
}

/// Extracts `(tool_or_name, arguments)` from a `scene_batch` `calls[i]` or `tessel_change` `targets[i]` entry.
/// Supports both legacy/flat `{ "name": "...", "arguments": { ... } }` and grouped shorthand
/// `{ "tool": "<group>", "action": "<action>", "arguments": { ... } }` (`ER2`, `#11`).
pub(super) fn extract_batch_call_spec(
    item: &Value,
    index: usize,
    container_field: &str,
) -> Result<(String, Value), AiError> {
    let name_opt = match item.get("name") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s.trim()),
        Some(_) => {
            return Err(AiError::InvalidArguments(format!(
                "{container_field}[{index}] 'name' must be a non-empty string"
            )));
        }
    };
    let tool_opt = match item.get("tool") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) if !s.trim().is_empty() => Some(s.trim()),
        Some(_) => {
            return Err(AiError::InvalidArguments(format!(
                "{container_field}[{index}] 'tool' must be a non-empty string"
            )));
        }
    };
    let resolved_name = match (name_opt, tool_opt) {
        (Some(n), Some(t)) if n != t => {
            return Err(AiError::InvalidArguments(format!(
                "{container_field}[{index}] has conflicting 'name' ('{n}') and 'tool' ('{t}')"
            )));
        }
        (Some(n), _) => n.to_string(),
        (None, Some(t)) => t.to_string(),
        (None, None) => {
            return Err(AiError::InvalidArguments(format!(
                "{container_field}[{index}] missing 'name' (or grouped 'tool' + 'action')"
            )));
        }
    };

    let mut args_map = match item.get("arguments") {
        None | Some(Value::Null) => serde_json::Map::new(),
        Some(Value::Object(m)) => m.clone(),
        Some(_) => {
            return Err(AiError::InvalidArguments(format!(
                "{container_field}[{index}] 'arguments' must be a JSON object"
            )));
        }
    };

    if let Some(action_val) = item.get("action").filter(|v| !v.is_null()) {
        let action_str = action_val
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| {
                AiError::InvalidArguments(format!(
                    "{container_field}[{index}] 'action' must be a non-empty string"
                ))
            })?;
        if let Some(existing) = args_map.get("action").and_then(Value::as_str) {
            if existing.trim() != action_str {
                return Err(AiError::InvalidArguments(format!(
                    "{container_field}[{index}] has conflicting top-level 'action' ('{action_str}') and 'arguments.action' ('{}')",
                    existing.trim()
                )));
            }
        } else {
            args_map.insert("action".to_string(), Value::String(action_str.to_string()));
        }
    }

    Ok((resolved_name, Value::Object(args_map)))
}

/// Filters `ids` against an optional `exclude_pattern` (exact name or `*`/`?` glob),
/// returning `(kept_ids, excluded_ids)` in deterministic input order.
pub(super) fn filter_excluded_node_ids(
    scene: &SceneState,
    ids: Vec<NodeId>,
    exclude_pattern: Option<&str>,
) -> Result<(Vec<NodeId>, Vec<NodeId>), AiError> {
    let Some(raw) = exclude_pattern else {
        return Ok((ids, Vec::new()));
    };
    let pattern = raw.trim();
    if pattern.is_empty() {
        return Err(AiError::InvalidArguments(
            "'exclude_pattern' must not be empty".into(),
        ));
    }
    let has_glob = pattern_has_glob_wildcard(pattern);
    let mut kept = Vec::with_capacity(ids.len());
    let mut excluded = Vec::new();
    for id in ids {
        let matches_exclude = scene.nodes.get(&id).is_some_and(|node| {
            if has_glob {
                glob_match(pattern, &node.name)
            } else {
                node.name == pattern
            }
        });
        if matches_exclude {
            excluded.push(id);
        } else {
            kept.push(id);
        }
    }
    Ok((kept, excluded))
}

/// Resolves an optional pair `(id_key, name_key)` to a single unique `NodeId`.
pub(super) fn resolve_optional_single_node_id(
    args: &Value,
    id_key: &str,
    name_key: &str,
    scene: &SceneState,
) -> Result<Option<NodeId>, AiError> {
    let id_val = match args.get(id_key) {
        None | Some(Value::Null) => None,
        Some(v) => {
            let raw = v.as_u64().filter(|&n| n >= 1).ok_or_else(|| {
                AiError::InvalidArguments(format!("'{id_key}' must be an integer >= 1"))
            })?;
            Some(NodeId(raw))
        }
    };
    let name_val = parse_opt_str(args, name_key)?;
    match (id_val, name_val) {
        (Some(id), Some(name)) => {
            let matched = match_node_ids_by_name_pattern(scene, name)?;
            if !matched.contains(&id) {
                return Err(AiError::InvalidArguments(format!(
                    "conflicting '{id_key}' ({}) and '{name_key}' ('{name}')",
                    id.0
                )));
            }
            Ok(Some(id))
        }
        (Some(id), None) => Ok(Some(id)),
        (None, Some(name)) => {
            let matched = match_node_ids_by_name_pattern(scene, name)?;
            match matched.as_slice() {
                [] => Err(AiError::InvalidArguments(format!(
                    "no node matching '{name_key}' = '{name}'"
                ))),
                [only] => Ok(Some(*only)),
                many => {
                    let preview: Vec<String> = many
                        .iter()
                        .take(6)
                        .map(|id| {
                            let n = scene.nodes.get(id).map(|nd| nd.name.as_str()).unwrap_or("");
                            format!("{} ({n})", id.0)
                        })
                        .collect();
                    Err(AiError::InvalidArguments(format!(
                        "'{name_key}' = '{name}' matched {} nodes [{}]; pass explicit '{id_key}' or a unique name",
                        many.len(),
                        preview.join(", ")
                    )))
                }
            }
        }
        (None, None) => Ok(None),
    }
}

/// Resolves `(id_key, name_key)` to a single `NodeId`, optionally falling back to `scene.selected_node`.
pub(super) fn resolve_single_node_id(
    args: &Value,
    id_key: &str,
    name_key: &str,
    scene: &SceneState,
    allow_selected_fallback: bool,
) -> Result<NodeId, AiError> {
    if let Some(id) = resolve_optional_single_node_id(args, id_key, name_key, scene)? {
        return Ok(id);
    }
    if allow_selected_fallback {
        if let Some(sel) = scene.selected_node {
            return Ok(sel);
        }
    }
    Err(AiError::InvalidArguments(format!(
        "missing '{id_key}' (or '{name_key}')"
    )))
}

/// Resolves `node_id` or `node_name` (supporting `*`/`?` glob patterns for bulk ops) to one or more `NodeId`s.
pub(super) fn resolve_multi_node_ids(
    args: &Value,
    scene: &SceneState,
    allow_selected_fallback: bool,
) -> Result<Vec<NodeId>, AiError> {
    if let Some(v) = args.get("node_id").filter(|v| !v.is_null()) {
        let raw = v
            .as_u64()
            .filter(|&n| n >= 1)
            .ok_or_else(|| AiError::InvalidArguments("'node_id' must be an integer >= 1".into()))?;
        let id = NodeId(raw);
        if let Some(name) = parse_opt_str(args, "node_name")? {
            let matched = match_node_ids_by_name_pattern(scene, name)?;
            if !matched.contains(&id) {
                return Err(AiError::InvalidArguments(format!(
                    "conflicting 'node_id' ({}) and 'node_name' ('{name}')",
                    id.0
                )));
            }
        }
        return Ok(vec![id]);
    }
    if let Some(name) = parse_opt_str(args, "node_name")? {
        let matched = match_node_ids_by_name_pattern(scene, name)?;
        if matched.is_empty() {
            return Err(AiError::InvalidArguments(format!(
                "no nodes matching 'node_name' = '{name}'"
            )));
        }
        return Ok(matched);
    }
    if allow_selected_fallback {
        if let Some(sel) = scene.selected_node {
            return Ok(vec![sel]);
        }
    }
    Err(AiError::InvalidArguments(
        "missing 'node_id' or 'node_name'".into(),
    ))
}

/// Parses an Euler rotation `[pitch, yaw, roll]` in degrees from an arbitrary JSON field key.
pub(super) fn parse_euler_deg_field(
    val: &Value,
    field: &str,
) -> Result<Option<glam::Quat>, AiError> {
    let Some(raw) = val.get(field) else {
        return Ok(None);
    };
    if raw.is_null() {
        return Ok(None);
    }
    let arr = raw.as_array().ok_or_else(|| {
        AiError::InvalidArguments(format!(
            "'{field}' must be an array of 3 numbers [pitch, yaw, roll]"
        ))
    })?;
    if arr.len() != 3 {
        return Err(AiError::InvalidArguments(format!(
            "'{field}' must have 3 numbers [pitch, yaw, roll]"
        )));
    }
    let mut deg = [0.0f32; 3];
    for (i, item) in arr.iter().enumerate() {
        let n = item
            .as_f64()
            .ok_or_else(|| AiError::InvalidArguments(format!("'{field}[{i}]' must be a number")))?
            as f32;
        if !n.is_finite() {
            return Err(AiError::InvalidArguments(format!(
                "'{field}[{i}]' must be finite"
            )));
        }
        deg[i] = n;
    }
    Ok(Some(glam::Quat::from_euler(
        glam::EulerRot::XYZ,
        deg[0].to_radians(),
        deg[1].to_radians(),
        deg[2].to_radians(),
    )))
}
