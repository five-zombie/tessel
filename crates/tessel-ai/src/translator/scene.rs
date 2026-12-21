use std::path::Path;

use serde_json::{json, Value};
use tessel_core::{
    AppMode, Command, HistoryStack, NodeId, PaletteEntry, PaletteIndex, Rgba8, SceneState,
};

use super::helpers::*;
use super::{palette_summary_json, scene_summary_json_with_options, SceneInspectOptions};
use crate::error::AiError;
use crate::tools::ToolMode;

#[allow(clippy::too_many_arguments)]
pub(super) fn execute(
    name: &str,
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    allowed_export_dir: &Path,
    tool_modes: &[ToolMode],
    active_workspace: Option<&tessel_io::WorkspaceEntry>,
    target_group: Option<&tessel_core::GroupPath>,
) -> Result<Value, AiError> {
    match name {
        "scene_set_mode" => {
            let mode_str = args
                .get("mode")
                .and_then(Value::as_str)
                .ok_or_else(|| AiError::InvalidArguments("missing 'mode'".into()))?;
            let normalized: String = mode_str
                .chars()
                .filter(|c| c.is_ascii_alphanumeric())
                .map(|c| c.to_ascii_lowercase())
                .collect();
            let mode = match normalized.as_str() {
                "pixel" => AppMode::Pixel,
                "voxel" => AppMode::Voxel,
                "poly" | "lowpoly" => AppMode::LowPoly,
                "character" => AppMode::Character,
                _ => {
                    return Err(AiError::InvalidArguments(format!(
                        "unsupported mode '{mode_str}'"
                    )));
                }
            };
            history.execute(scene, Command::SetMode(mode))?;
            Ok(json!({
                "ok": true,
                "active_mode": scene.active_mode_label(),
                "type_file": scene.active_type_file().as_str()
            }))
        }
        "scene_inspect" | "scene_list_nodes" => {
            const MAX_INSPECT_LIMIT: usize = 500;
            let parent_filter = match args.get("parent_id") {
                None => None,
                Some(Value::Null) => Some(None),
                Some(v) => {
                    let raw = v.as_u64().filter(|&n| n >= 1).ok_or_else(|| {
                        AiError::InvalidArguments(
                            "'parent_id' must be an integer >= 1 or null".into(),
                        )
                    })?;
                    Some(Some(NodeId(raw)))
                }
            };
            let name_glob = parse_opt_str(args, "name_glob")?.or(parse_opt_str(args, "node_name")?);
            let group_path = match parse_opt_str(args, "group_path")? {
                None => None,
                Some(raw) => {
                    let gp = tessel_core::GroupPath::new(raw.trim())?;
                    if !scene.render_refs.contains_key(&gp) {
                        return Err(
                            tessel_core::CoreError::RenderRefNotFound(gp.to_string()).into()
                        );
                    }
                    Some(gp)
                }
            };
            let limit = match parse_opt_usize_opt(args, "limit")? {
                None => None,
                Some(0) => {
                    return Err(AiError::InvalidArguments(format!(
                        "'limit' must be an integer in 1..={MAX_INSPECT_LIMIT}"
                    )));
                }
                Some(n) if n > MAX_INSPECT_LIMIT => {
                    return Err(AiError::InvalidArguments(format!(
                        "'limit' must be an integer in 1..={MAX_INSPECT_LIMIT}"
                    )));
                }
                Some(n) => Some(n),
            };
            let offset = parse_opt_usize(args, "offset", 0)?;
            let include_bounds = parse_opt_bool_default(args, "include_bounds", true)?;
            let include_groups = parse_opt_bool_opt(args, "include_groups")?;
            let summary_only = parse_opt_bool(args, "summary_only")?;
            let include_palette = match args.get("include_palette") {
                None | Some(Value::Null) => true,
                Some(Value::Bool(b)) => *b,
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'include_palette' must be a boolean".into(),
                    ))
                }
            };
            let opts = SceneInspectOptions {
                parent_filter,
                name_glob,
                group_path: group_path.as_ref(),
                limit,
                offset,
                include_bounds,
                include_groups,
                summary_only,
            };
            let mut out = if let Some(ws) = active_workspace {
                json!({
                    "ok": true,
                    "export_dir": ".",
                    "workspace_name": ws.name,
                    "scene": scene_summary_json_with_options(scene, opts),
                })
            } else {
                json!({
                    "ok": true,
                    "export_dir": canonical_export_dir_string(allowed_export_dir),
                    "scene": scene_summary_json_with_options(scene, opts),
                })
            };
            if include_palette {
                out["palette"] = palette_summary_json(scene)["colors"].clone();
            }
            Ok(out)
        }
        "palette_set_color" => {
            let index = parse_palette_index(args, 0)?;
            let preset = match args.get("preset") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) => {
                    let p = tessel_core::PbrMaterialPreset::parse(s).ok_or_else(|| {
                        AiError::InvalidArguments(format!(
                            "unknown preset '{s}'; expected stone_weathered|terracotta|dark_iron|organic_matte|water"
                        ))
                    })?;
                    Some(p)
                }
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'preset' must be a string".into(),
                    ));
                }
            };
            let parsed_color = if let Some(arr) = args.get("rgb").and_then(Value::as_array) {
                if arr.len() != 3 {
                    return Err(AiError::InvalidArguments(
                        "'rgb' must have 3 integers [r, g, b]".into(),
                    ));
                }
                let parse_ch = |i: usize| -> Result<u8, AiError> {
                    let v = arr[i].as_u64().ok_or_else(|| {
                        AiError::InvalidArguments(format!("'rgb[{i}]' must be an integer 0..=255"))
                    })?;
                    u8::try_from(v).map_err(|_| {
                        AiError::InvalidArguments(format!("'rgb[{i}]' out of range 0..=255"))
                    })
                };
                let (r, g, b) = (parse_ch(0)?, parse_ch(1)?, parse_ch(2)?);
                Some(Rgba8::rgb(r, g, b))
            } else if let Some(hex_raw) = args.get("hex").and_then(Value::as_str) {
                let hex = hex_raw.trim().trim_start_matches('#');
                if hex.len() != 6 && hex.len() != 8 {
                    return Err(AiError::InvalidArguments(
                        "'hex' must be 6 or 8 hex digits '#RRGGBB' or '#RRGGBBAA'".into(),
                    ));
                }
                let r = u8::from_str_radix(&hex[0..2], 16)
                    .map_err(|_| AiError::InvalidArguments("invalid hex red".into()))?;
                let g = u8::from_str_radix(&hex[2..4], 16)
                    .map_err(|_| AiError::InvalidArguments("invalid hex green".into()))?;
                let b = u8::from_str_radix(&hex[4..6], 16)
                    .map_err(|_| AiError::InvalidArguments("invalid hex blue".into()))?;
                let a = if hex.len() == 8 {
                    u8::from_str_radix(&hex[6..8], 16)
                        .map_err(|_| AiError::InvalidArguments("invalid hex alpha".into()))?
                } else {
                    255
                };
                Some(Rgba8::rgba(r, g, b, a))
            } else {
                None
            };
            let custom_name = args
                .get("name")
                .and_then(Value::as_str)
                .map(ToString::to_string);
            let mut entry = if let Some(p) = preset {
                let mut e = p.to_palette_entry(custom_name);
                if let Some(c) = parsed_color {
                    e.color = c;
                }
                e
            } else {
                let c = parsed_color.ok_or_else(|| {
                    AiError::InvalidArguments(
                        "provide 'preset', 'rgb': [r,g,b], or 'hex': '#RRGGBB'".into(),
                    )
                })?;
                let fallback_name = custom_name.unwrap_or_else(|| format!("Color {}", index.get()));
                PaletteEntry::matte(fallback_name, c)
            };
            if let Some(a_val) = args.get("alpha").and_then(Value::as_u64) {
                entry.color.a = u8::try_from(a_val)
                    .map_err(|_| AiError::InvalidArguments("'alpha' must be 0..=255".into()))?;
            }
            let color = entry.color;
            let name = entry.name.clone();
            if let Some(r) = args.get("roughness").and_then(Value::as_f64) {
                let rf = r as f32;
                if rf.is_finite() {
                    entry.roughness = rf.clamp(0.05, 1.0);
                }
            }
            if let Some(m) = args.get("metallic").and_then(Value::as_f64) {
                let mf = m as f32;
                if mf.is_finite() {
                    entry.metallic = mf.clamp(0.0, 1.0);
                }
            }
            if let Some(val) = args.get("emissive").filter(|v| !v.is_null()) {
                let ef = val.as_f64().ok_or_else(|| {
                    AiError::InvalidArguments("'emissive' must be a finite number".into())
                })? as f32;
                if !ef.is_finite() || !(0.0..=20.0).contains(&ef) {
                    return Err(AiError::InvalidArguments(
                        "'emissive' must be a finite number in 0.0..=20.0".into(),
                    ));
                }
                entry.emissive = ef;
            }
            if let Some(val) = args.get("transmission").filter(|v| !v.is_null()) {
                let tf = val.as_f64().ok_or_else(|| {
                    AiError::InvalidArguments("'transmission' must be a finite number".into())
                })? as f32;
                if !tf.is_finite() || !(0.0..=1.0).contains(&tf) {
                    return Err(AiError::InvalidArguments(
                        "'transmission' must be a finite number in 0.0..=1.0".into(),
                    ));
                }
                entry.transmission = tf;
            }
            if let Some(val) = args.get("ior").filter(|v| !v.is_null()) {
                let ior = val.as_f64().ok_or_else(|| {
                    AiError::InvalidArguments("'ior' must be a finite number".into())
                })? as f32;
                if !ior.is_finite() || !(1.0..=2.5).contains(&ior) {
                    return Err(AiError::InvalidArguments(
                        "'ior' must be a finite number in 1.0..=2.5".into(),
                    ));
                }
                entry.ior = ior;
            }
            if let Some(v) = read_opt_bounded_f32(args, "wrap_sss_strength", 0.0, 1.0)? {
                entry.wrap_sss_strength = v;
            }
            if let Some(rgb) = read_opt_rgb(args, "sss_tint", 0.0, 1.0)? {
                entry.sss_tint = rgb;
            }
            if let Some(v) = read_opt_bounded_f32(args, "fresnel_fade_power", 0.0, 8.0)? {
                entry.fresnel_fade_power = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "dissolve_noise_scale", 0.5, 64.0)? {
                entry.dissolve_noise_scale = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "dissolve_threshold", 0.0, 1.0)? {
                entry.dissolve_threshold = v;
            }
            let out_entry = entry.clone();
            history.execute(scene, Command::SetPaletteEntry { index, entry })?;
            Ok(json!({
                "ok": true,
                "palette_index": index.get(),
                "name": name,
                "alpha": color.a,
                "hex": format!("#{:02X}{:02X}{:02X}", color.r, color.g, color.b),
                "roughness": out_entry.roughness,
                "metallic": out_entry.metallic,
                "emissive": out_entry.emissive,
                "transmission": out_entry.transmission,
                "ior": out_entry.ior,
                "wrap_sss_strength": out_entry.wrap_sss_strength,
                "sss_tint": out_entry.sss_tint,
                "fresnel_fade_power": out_entry.fresnel_fade_power,
                "dissolve_noise_scale": out_entry.dissolve_noise_scale,
                "dissolve_threshold": out_entry.dissolve_threshold
            }))
        }
        "palette_set_material" => {
            let index = parse_palette_index(args, 0)?;
            let mut entry = scene.palette.get(index).cloned().ok_or_else(|| {
                AiError::InvalidArguments(format!(
                    "palette slot {} is empty; create it first with palette_set_color",
                    index.get()
                ))
            })?;
            match args.get("preset") {
                None | Some(Value::Null) => {}
                Some(Value::String(s)) => {
                    let p = tessel_core::PbrMaterialPreset::parse(s).ok_or_else(|| {
                        AiError::InvalidArguments(format!(
                            "unknown preset '{s}'; expected stone_weathered|terracotta|dark_iron|organic_matte|water"
                        ))
                    })?;
                    p.apply_to_palette_entry(&mut entry);
                }
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'preset' must be a string".into(),
                    ));
                }
            }
            if let Some(v) = read_opt_bounded_f32(args, "roughness", 0.05, 1.0)? {
                entry.roughness = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "metallic", 0.0, 1.0)? {
                entry.metallic = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "emissive", 0.0, 20.0)? {
                entry.emissive = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "transmission", 0.0, 1.0)? {
                entry.transmission = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "ior", 1.0, 2.5)? {
                entry.ior = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "wrap_sss_strength", 0.0, 1.0)? {
                entry.wrap_sss_strength = v;
            }
            if let Some(rgb) = read_opt_rgb(args, "sss_tint", 0.0, 1.0)? {
                entry.sss_tint = rgb;
            }
            if let Some(v) = read_opt_bounded_f32(args, "fresnel_fade_power", 0.0, 8.0)? {
                entry.fresnel_fade_power = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "dissolve_noise_scale", 0.5, 64.0)? {
                entry.dissolve_noise_scale = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "dissolve_threshold", 0.0, 1.0)? {
                entry.dissolve_threshold = v;
            }
            let out_entry = entry.clone();
            history.execute(scene, Command::SetPaletteEntry { index, entry })?;
            Ok(json!({
                "ok": true,
                "palette_index": index.get(),
                "name": out_entry.name,
                "roughness": out_entry.roughness,
                "metallic": out_entry.metallic,
                "emissive": out_entry.emissive,
                "transmission": out_entry.transmission,
                "ior": out_entry.ior,
                "wrap_sss_strength": out_entry.wrap_sss_strength,
                "sss_tint": out_entry.sss_tint,
                "fresnel_fade_power": out_entry.fresnel_fade_power,
                "dissolve_noise_scale": out_entry.dissolve_noise_scale,
                "dissolve_threshold": out_entry.dissolve_threshold
            }))
        }
        "palette_remap" => {
            let from_raw = args.get("from").and_then(Value::as_u64).ok_or_else(|| {
                AiError::InvalidArguments("'from' must be an integer 1..=255".into())
            })?;
            let to_raw = args.get("to").and_then(Value::as_u64).ok_or_else(|| {
                AiError::InvalidArguments("'to' must be an integer 1..=255".into())
            })?;
            let from_u8 = u8::try_from(from_raw)
                .map_err(|_| AiError::InvalidArguments("'from' must be 1..=255".into()))?;
            let to_u8 = u8::try_from(to_raw)
                .map_err(|_| AiError::InvalidArguments("'to' must be 1..=255".into()))?;
            let from = PaletteIndex::new(from_u8)
                .map_err(|_| AiError::InvalidArguments("'from' must be 1..=255".into()))?;
            let to = PaletteIndex::new(to_u8)
                .map_err(|_| AiError::InvalidArguments("'to' must be 1..=255".into()))?;
            let remove_source = parse_opt_bool_opt(args, "remove_source")?.unwrap_or(false);
            history.execute(
                scene,
                Command::RemapPaletteIndex {
                    from,
                    to,
                    remove_source,
                },
            )?;
            Ok(json!({
                "ok": true,
                "from": from.get(),
                "to": to.get(),
                "remove_source": remove_source,
                "palette_count": scene.palette.len()
            }))
        }
        "palette_prune" => {
            let before = scene.palette.len();
            history.execute(scene, Command::PruneUnusedPalette)?;
            let after = scene.palette.len();
            Ok(json!({
                "ok": true,
                "removed_count": before.saturating_sub(after),
                "remaining_count": after
            }))
        }
        "palette_list_presets" => {
            let presets: Vec<Value> = tessel_core::PbrMaterialPreset::ALL
                .iter()
                .map(|&p| {
                    let e = p.to_palette_entry(None);
                    json!({
                        "preset": p.as_str(),
                        "label": p.label(),
                        "hex": format!("#{:02X}{:02X}{:02X}", e.color.r, e.color.g, e.color.b),
                        "rgba": [e.color.r, e.color.g, e.color.b, e.color.a],
                        "roughness": e.roughness,
                        "metallic": e.metallic,
                        "transmission": e.transmission,
                        "ior": e.ior,
                        "wrap_sss_strength": e.wrap_sss_strength,
                        "sss_tint": e.sss_tint,
                        "recommended_noise_kind": p.recommended_noise_kind().as_str(),
                        "recommended_bump_strength": p.recommended_bump_strength(),
                    })
                })
                .collect();
            Ok(json!({
                "ok": true,
                "count": presets.len(),
                "presets": presets
            }))
        }
        "scene_set_node_tint" => {
            let node_id = resolve_single_node_id(args, "node_id", "node_name", scene, true)?;
            let reset = parse_opt_bool_opt(args, "reset")?.unwrap_or(false);
            let next_ov = if reset {
                None
            } else {
                let mut ov = scene
                    .node_material_overrides
                    .get(&node_id)
                    .copied()
                    .unwrap_or_default();
                if let Some(rgb) = read_opt_rgb(args, "color_tint", 0.0, 2.0)? {
                    ov.color_tint = rgb;
                }
                if let Some(ro) = read_opt_bounded_f32(args, "roughness_offset", -1.0, 1.0)? {
                    ov.roughness_offset = ro;
                }
                Some(ov)
            };
            history.execute(
                scene,
                Command::SetNodeMaterialOverride {
                    node_id,
                    override_data: next_ov,
                },
            )?;
            let effective = scene
                .node_material_overrides
                .get(&node_id)
                .copied()
                .unwrap_or_default();
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "color_tint": effective.color_tint,
                "roughness_offset": effective.roughness_offset
            }))
        }
        "scene_set_node_shading" => {
            let node_id = resolve_single_node_id(args, "node_id", "node_name", scene, true)?;
            let reset = parse_opt_bool_opt(args, "reset")?.unwrap_or(false);
            let next_ov = if reset {
                None
            } else {
                let mut ov = scene
                    .node_material_overrides
                    .get(&node_id)
                    .copied()
                    .unwrap_or_default();
                if let Some(v) = read_opt_bounded_f32(args, "wrap_sss_strength", 0.0, 1.0)? {
                    ov.wrap_sss_strength = v;
                }
                if let Some(rgb) = read_opt_rgb(args, "sss_tint", 0.0, 1.0)? {
                    ov.sss_tint = rgb;
                }
                if let Some(v) = read_opt_bounded_f32(args, "fresnel_fade_power", 0.0, 8.0)? {
                    ov.fresnel_fade_power = v;
                }
                if let Some(v) = read_opt_bounded_f32(args, "dissolve_noise_scale", 0.5, 64.0)? {
                    ov.dissolve_noise_scale = v;
                }
                if let Some(v) = read_opt_bounded_f32(args, "dissolve_threshold", 0.0, 1.0)? {
                    ov.dissolve_threshold = v;
                }
                if let Some(rgb) = read_opt_rgb(args, "color_tint", 0.0, 2.0)? {
                    ov.color_tint = rgb;
                }
                if let Some(ro) = read_opt_bounded_f32(args, "roughness_offset", -1.0, 1.0)? {
                    ov.roughness_offset = ro;
                }
                Some(ov)
            };
            history.execute(
                scene,
                Command::SetNodeMaterialOverride {
                    node_id,
                    override_data: next_ov,
                },
            )?;
            let effective = scene
                .node_material_overrides
                .get(&node_id)
                .copied()
                .unwrap_or_default();
            Ok(json!({
                "ok": true,
                "node_id": node_id.0,
                "wrap_sss_strength": effective.wrap_sss_strength,
                "sss_tint": effective.sss_tint,
                "fresnel_fade_power": effective.fresnel_fade_power,
                "dissolve_noise_scale": effective.dissolve_noise_scale,
                "dissolve_threshold": effective.dissolve_threshold,
                "color_tint": effective.color_tint,
                "roughness_offset": effective.roughness_offset
            }))
        }
        "scene_select_node" => {
            let target = match args.get("node_id") {
                None | Some(Value::Null) => None,
                Some(v) => {
                    let raw = v.as_u64().ok_or_else(|| {
                        AiError::InvalidArguments("'node_id' must be integer or null".into())
                    })?;
                    let id = NodeId(raw);
                    if !scene.nodes.contains_key(&id) {
                        return Err(AiError::InvalidArguments(format!(
                            "node {} not found",
                            id.0
                        )));
                    }
                    Some(id)
                }
            };
            history.execute(scene, Command::SelectNode(target))?;
            Ok(json!({ "ok": true, "selected_node_id": target.map(|n| n.0) }))
        }
        "scene_delete_node" => {
            let target_ids = resolve_multi_node_ids(args, scene, false)?;
            let recursive = parse_opt_bool(args, "recursive")?;
            let mut to_delete: Vec<NodeId> = Vec::new();
            let mut seen = std::collections::BTreeSet::new();
            for node_id in &target_ids {
                if recursive {
                    let subtree = scene.collect_subtree_postorder(*node_id);
                    if subtree.is_empty() {
                        return Err(tessel_core::CoreError::NodeNotFound(*node_id).into());
                    }
                    for nid in subtree {
                        if seen.insert(nid) {
                            to_delete.push(nid);
                        }
                    }
                } else {
                    if !scene.nodes.contains_key(node_id) {
                        return Err(tessel_core::CoreError::NodeNotFound(*node_id).into());
                    }
                    if seen.insert(*node_id) {
                        to_delete.push(*node_id);
                    }
                }
            }
            let cmds: Vec<Command> = to_delete.iter().copied().map(Command::DeleteNode).collect();
            execute_commands(history, scene, cmds)?;
            let deleted_ids: Vec<u64> = to_delete.iter().map(|id| id.0).collect();
            let primary_deleted = target_ids[0].0;
            Ok(json!({
                "ok": true,
                "deleted_node_id": primary_deleted,
                "recursive": recursive,
                "deleted_node_ids": deleted_ids,
                "deleted_count": deleted_ids.len()
            }))
        }
        "scene_rename_node" => {
            let raw_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .ok_or_else(|| AiError::InvalidArguments("missing 'node_id'".into()))?;
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .ok_or_else(|| AiError::InvalidArguments("missing 'name'".into()))?
                .trim()
                .to_string();
            if name.is_empty() {
                return Err(AiError::InvalidArguments("'name' cannot be empty".into()));
            }
            history.execute(
                scene,
                Command::RenameNode {
                    node_id: NodeId(raw_id),
                    name: name.clone(),
                },
            )?;
            Ok(json!({ "ok": true, "node_id": raw_id, "name": name }))
        }
        "scene_clear" => {
            let removed = scene.nodes.len();
            history.execute(scene, Command::ClearScene)?;
            Ok(json!({ "ok": true, "removed_nodes": removed }))
        }
        "scene_batch" => {
            const MAX_BATCH_CALLS: usize = 512;
            let calls = args
                .get("calls")
                .and_then(Value::as_array)
                .ok_or_else(|| AiError::InvalidArguments("missing 'calls' array".into()))?;
            if calls.is_empty() {
                return Err(AiError::InvalidArguments(
                    "'calls' must contain at least 1 tool call".into(),
                ));
            }
            if calls.len() > MAX_BATCH_CALLS {
                return Err(AiError::BatchLimitExceeded);
            }
            let continue_on_error = parse_opt_bool(args, "continue_on_error")?;
            let compact = parse_opt_bool(args, "compact")?;
            let dry_run = parse_opt_bool(args, "dry_run")?;

            let initial_node_ids: std::collections::BTreeSet<NodeId> =
                scene.nodes.keys().copied().collect();
            let nodes_before = scene.nodes.len();
            let triangles_before = total_scene_triangles(scene);

            // Zero-clone Delta-Journal rollback (`B1`) for normal atomic batches; falls back to
            // snapshot only if the batch contains wholesale scene replacement calls (`project_new`/`project_open`).
            // `dry_run` executes on an isolated scene clone with a fresh empty history (never cloning 256 undo deltas).
            let mut dry_scene_buf = dry_run.then(|| scene.clone());
            let mut dry_history_buf = dry_run.then(HistoryStack::new);
            let replaces_whole_scene = calls
                .iter()
                .any(super::tessel_change::target_replaces_whole_scene);
            let atomic_mode = !dry_run && !continue_on_error;
            let using_delta_journal = atomic_mode && !replaces_whole_scene;
            let rollback_snapshot =
                (atomic_mode && replaces_whole_scene).then(|| (scene.clone(), history.clone()));

            let (work_scene, work_history): (&mut SceneState, &mut HistoryStack) =
                match (dry_scene_buf.as_mut(), dry_history_buf.as_mut()) {
                    (Some(s), Some(h)) => (s, h),
                    _ => (scene, history),
                };

            if using_delta_journal {
                work_history.begin_rollback_batch(work_scene)?;
            } else {
                work_history.begin_diff_batch(work_scene);
            }
            let mut results = Vec::with_capacity(calls.len());
            let mut errors: Vec<Value> = Vec::new();
            let mut succeeded = 0usize;
            let mut disk_side_effects: Vec<String> = Vec::new();

            let abort_or_record = |idx: usize,
                                   sub_name: &str,
                                   err_msg: String,
                                   disk_side_effects: &[String],
                                   results: &mut Vec<Value>,
                                   errors: &mut Vec<Value>|
             -> Result<(), AiError> {
                if continue_on_error {
                    errors.push(json!({
                        "index": idx,
                        "name": sub_name,
                        "error": err_msg
                    }));
                    results.push(json!({
                        "ok": false,
                        "error": err_msg
                    }));
                    Ok(())
                } else {
                    let note = if disk_side_effects.is_empty() {
                        String::new()
                    } else {
                        format!(
                            "; note: in-memory scene was rolled back, but prior disk-write calls already committed files: [{}]",
                            disk_side_effects.join(", ")
                        )
                    };
                    Err(AiError::InvalidArguments(format!(
                        "batch aborted at calls[{idx}] ({sub_name}): {err_msg}{note}"
                    )))
                }
            };

            let mut batch_err: Option<AiError> = None;
            for (idx, item) in calls.iter().enumerate() {
                let Some(sub_name) = item.get("name").and_then(Value::as_str) else {
                    if let Err(e) = abort_or_record(
                        idx,
                        "<missing>",
                        format!("calls[{idx}] missing 'name'"),
                        &disk_side_effects,
                        &mut results,
                        &mut errors,
                    ) {
                        batch_err = Some(e);
                        break;
                    }
                    continue;
                };
                if matches!(sub_name, "scene_batch" | "tessel_change") {
                    if let Err(e) = abort_or_record(
                        idx,
                        sub_name,
                        format!("nested '{sub_name}' is not allowed"),
                        &disk_side_effects,
                        &mut results,
                        &mut errors,
                    ) {
                        batch_err = Some(e);
                        break;
                    }
                    continue;
                }
                if sub_name == "workspace_load_to_gui" {
                    if let Err(e) = abort_or_record(
                        idx,
                        sub_name,
                        "workspace_load_to_gui cannot be invoked inside scene_batch; call it directly".into(),
                        &disk_side_effects,
                        &mut results,
                        &mut errors,
                    ) {
                        batch_err = Some(e);
                        break;
                    }
                    continue;
                }
                if let Err(mode_err) = crate::mcp::check_tool_mode_allowed(sub_name, tool_modes) {
                    if let Err(e) = abort_or_record(
                        idx,
                        sub_name,
                        mode_err.to_string(),
                        &disk_side_effects,
                        &mut results,
                        &mut errors,
                    ) {
                        batch_err = Some(e);
                        break;
                    }
                    continue;
                }
                let raw_args = match item.get("arguments") {
                    None | Some(Value::Null) => json!({}),
                    Some(v @ Value::Object(_)) => v.clone(),
                    Some(_) => {
                        if let Err(e) = abort_or_record(
                            idx,
                            sub_name,
                            format!("calls[{idx}] 'arguments' must be a JSON object"),
                            &disk_side_effects,
                            &mut results,
                            &mut errors,
                        ) {
                            batch_err = Some(e);
                            break;
                        }
                        continue;
                    }
                };
                let sub_args = match resolve_batch_refs(&raw_args, &results) {
                    Ok(v) => v,
                    Err(err) => {
                        if let Err(e) = abort_or_record(
                            idx,
                            sub_name,
                            err.to_string(),
                            &disk_side_effects,
                            &mut results,
                            &mut errors,
                        ) {
                            batch_err = Some(e);
                            break;
                        }
                        continue;
                    }
                };
                let sub_grouped_ctx: Option<(&'static str, String)> =
                    super::dispatch::grouped_tool_static_name(sub_name).and_then(|g| {
                        super::dispatch::extract_grouped_action(&sub_args).map(|a| (g, a))
                    });
                let (sub_name, sub_args) =
                    match super::dispatch::resolve_grouped_tool_call(sub_name, &sub_args) {
                        Ok(Some((legacy_name, legacy_args))) => (legacy_name, legacy_args),
                        Ok(None) => (sub_name, sub_args),
                        Err(err) => {
                            if let Err(e) = abort_or_record(
                                idx,
                                sub_name,
                                err.to_string(),
                                &disk_side_effects,
                                &mut results,
                                &mut errors,
                            ) {
                                batch_err = Some(e);
                                break;
                            }
                            continue;
                        }
                    };
                if matches!(sub_name, "scene_batch" | "tessel_change") {
                    if let Err(e) = abort_or_record(
                        idx,
                        sub_name,
                        format!("nested '{sub_name}' is not allowed"),
                        &disk_side_effects,
                        &mut results,
                        &mut errors,
                    ) {
                        batch_err = Some(e);
                        break;
                    }
                    continue;
                }
                if sub_name == "workspace_load_to_gui" {
                    if let Err(e) = abort_or_record(
                        idx,
                        sub_name,
                        "workspace_load_to_gui cannot be invoked inside scene_batch; call it directly".into(),
                        &disk_side_effects,
                        &mut results,
                        &mut errors,
                    ) {
                        batch_err = Some(e);
                        break;
                    }
                    continue;
                }
                if let Some(sub_ws_val) = sub_args.get("workspace_id").filter(|v| !v.is_null()) {
                    let sub_ws_err: Option<AiError> = match sub_ws_val.as_str() {
                        Some(sub_ws) => {
                            let trimmed = sub_ws.trim();
                            if trimmed.is_empty() || trimmed.chars().any(char::is_control) {
                                Some(AiError::InvalidArguments(
                                    "'workspace_id' must be a non-empty string without control characters".into(),
                                ))
                            } else {
                                let matches = match active_workspace {
                                    Some(ws) => crate::mcp::workspace::constant_time_eq(
                                        trimmed.as_bytes(),
                                        ws.id.as_bytes(),
                                    ),
                                    None => false,
                                };
                                (!matches).then_some(AiError::WorkspaceMismatch)
                            }
                        }
                        None => Some(AiError::InvalidArguments(
                            "'workspace_id' must be a string".into(),
                        )),
                    };
                    if let Some(ws_err) = sub_ws_err {
                        if continue_on_error {
                            let _ = abort_or_record(
                                idx,
                                sub_name,
                                ws_err.to_string(),
                                &disk_side_effects,
                                &mut results,
                                &mut errors,
                            );
                        } else {
                            batch_err = Some(ws_err);
                            break;
                        }
                        continue;
                    }
                }
                if dry_run && is_disk_write_tool(sub_name) {
                    // Validate workspace auth & sandbox paths even during dry_run so security denials are never bypassed (SEC-10).
                    let dry_check = super::guards::validate_dry_run_disk_write(
                        sub_name,
                        &sub_args,
                        allowed_export_dir,
                        active_workspace,
                    );
                    if let Err(err) = dry_check {
                        if continue_on_error {
                            let _ = abort_or_record(
                                idx,
                                sub_name,
                                err.to_string(),
                                &disk_side_effects,
                                &mut results,
                                &mut errors,
                            );
                        } else {
                            batch_err = Some(err);
                            break;
                        }
                        continue;
                    }
                    results.push(json!({
                        "ok": true,
                        "dry_run_skipped": true,
                        "tool": sub_name
                    }));
                    succeeded += 1;
                    continue;
                }
                match super::execute_tool_call_with_runtime(
                    sub_name,
                    &sub_args,
                    work_scene,
                    work_history,
                    allowed_export_dir,
                    tool_modes,
                    active_workspace,
                    None,
                    super::TranslatorRuntime {
                        grouped_call_ctx: sub_grouped_ctx.as_ref().map(|(g, a)| (*g, a.as_str())),
                        ..Default::default()
                    },
                ) {
                    Ok(val) => {
                        if !dry_run && is_disk_write_tool(sub_name) {
                            if sub_name == "mesh_bake_maps" {
                                if let Some(files) = val.get("files").and_then(Value::as_object) {
                                    for p in files.values().filter_map(Value::as_str) {
                                        disk_side_effects.push(format!("{sub_name}({p})"));
                                    }
                                }
                            } else {
                                let target = val
                                    .get("path")
                                    .or_else(|| val.get("output_path"))
                                    .and_then(Value::as_str)
                                    .unwrap_or(sub_name);
                                disk_side_effects.push(format!("{sub_name}({target})"));
                            }
                        }
                        results.push(val);
                        succeeded += 1;
                    }
                    Err(err) => {
                        let preserve_variant = matches!(
                            err,
                            AiError::WorkspaceRequired
                                | AiError::WorkspaceNotFound
                                | AiError::WorkspaceMismatch
                                | AiError::Core(tessel_core::CoreError::ViewRendererReadOnly)
                                | AiError::Core(tessel_core::CoreError::GroupTypeMismatch { .. })
                                | AiError::Core(tessel_core::CoreError::InvalidGroupTypeFile(_))
                                | AiError::Core(tessel_core::CoreError::InvalidGroupPath(_))
                                | AiError::Core(tessel_core::CoreError::RenderRefNotFound(_))
                                | AiError::Core(tessel_core::CoreError::StudioHierarchyViolation(
                                    _
                                ),)
                                | AiError::Io(tessel_io::IoError::WorkspaceAccessDenied(_))
                                | AiError::Io(tessel_io::IoError::ExportPathDenied(_))
                                | AiError::Io(tessel_io::IoError::UnsupportedNestedStudioImport(_))
                                | AiError::Io(
                                    tessel_io::IoError::LegacyFormatRequiresConverter { .. }
                                )
                        );
                        if !continue_on_error && preserve_variant {
                            batch_err = Some(err);
                            break;
                        }
                        if let Err(e) = abort_or_record(
                            idx,
                            sub_name,
                            err.to_string(),
                            &disk_side_effects,
                            &mut results,
                            &mut errors,
                        ) {
                            batch_err = Some(e);
                            break;
                        }
                    }
                }
            }

            if let Some(err) = batch_err {
                if using_delta_journal {
                    let _ = work_history.rollback_batch(work_scene);
                } else {
                    work_history.end_diff_batch(work_scene);
                    if let Some((prev_scene, prev_history)) = rollback_snapshot {
                        *scene = prev_scene;
                        *history = prev_history;
                    }
                }
                return Err(err);
            }
            if using_delta_journal {
                work_history.commit_rollback_batch(work_scene)?;
            } else {
                work_history.end_diff_batch(work_scene);
            }

            let created_node_ids: Vec<u64> = work_scene
                .nodes
                .keys()
                .filter(|id| !initial_node_ids.contains(id))
                .map(|id| id.0)
                .collect();
            let nodes_after = work_scene.nodes.len();
            let triangles_after = total_scene_triangles(work_scene);
            let warnings = collect_scene_batch_warnings(work_scene);

            let ok = errors.is_empty();
            let partial = !errors.is_empty() && succeeded > 0;
            let mut response = json!({
                "ok": ok,
                "count": results.len(),
                "warnings": warnings
            });
            if compact {
                response["succeeded"] = json!(succeeded);
                response["failed"] = json!(errors.len());
                response["created_node_ids"] = json!(created_node_ids);
            } else {
                response["results"] = json!(results);
            }
            if continue_on_error {
                response["succeeded"] = json!(succeeded);
                response["failed"] = json!(errors.len());
                response["partial"] = json!(partial);
                response["errors"] = json!(errors);
            }
            if dry_run {
                response["dry_run"] = json!(true);
                response["nodes_before"] = json!(nodes_before);
                response["nodes_after"] = json!(nodes_after);
                response["triangles_before"] = json!(triangles_before);
                response["triangles_after"] = json!(triangles_after);
                response["estimated_triangle_delta"] =
                    json!(triangles_after as i64 - triangles_before as i64);
                response["created_node_ids"] = json!(created_node_ids);
            }
            Ok(response)
        }
        "scene_create_group" => {
            let name = args
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("Group")
                .to_string();
            let mut transform = tessel_core::Transform::default();
            if let Some(pos) = parse_opt_vec3(args, "position")? {
                transform.translation = pos;
            }
            if args.get("rotation_deg").is_some() {
                transform.rotation = parse_rotation_deg(args)?;
            }
            if let Some(sc) = parse_opt_vec3(args, "scale")? {
                transform.scale = sc;
            }
            let parent =
                resolve_optional_single_node_id(args, "parent_node_id", "parent_node_name", scene)?;
            super::guards::execute_node_creation(
                history,
                scene,
                Command::CreateGroupNode {
                    name: name.clone(),
                    transform,
                    parent,
                },
                target_group,
                parent,
            )?;
            let id = scene.selected_node.ok_or_else(|| {
                AiError::InvalidArguments("group creation produced no node".into())
            })?;
            Ok(json!({
                "ok": true,
                "node_id": id.0,
                "name": name,
                "parent_node_id": parent.map(|p| p.0)
            }))
        }
        "scene_set_node_transform" | "set_node_transform" => {
            let target_ids = resolve_multi_node_ids(args, scene, true)?;
            let space = match parse_opt_str(args, "space")? {
                None => "world",
                Some("world") => "world",
                Some("local") => "local",
                Some(other) => {
                    return Err(AiError::InvalidArguments(format!(
                        "unsupported space '{other}'; expected 'world' or 'local'"
                    )));
                }
            };
            let abs_pos = parse_opt_vec3(args, "position")?;
            let abs_rot = if args.get("rotation_deg").is_some_and(|v| !v.is_null()) {
                Some(parse_rotation_deg(args)?)
            } else {
                None
            };
            let abs_scale = parse_opt_vec3(args, "scale")?;
            let delta_pos = parse_opt_vec3(args, "delta_position")?;
            let delta_rot = parse_euler_deg_field(args, "delta_rotation_deg")?;
            let delta_scale = parse_opt_vec3(args, "delta_scale")?;
            let dry_run = parse_opt_bool(args, "dry_run")?;

            let compute_next = |node_id: NodeId| -> Result<tessel_core::Transform, AiError> {
                let node = scene.nodes.get(&node_id).ok_or_else(|| {
                    AiError::InvalidArguments(format!("node {} not found", node_id.0))
                })?;
                let mut transform = node.transform;
                if let Some(pos) = abs_pos {
                    transform.translation = pos;
                }
                if let Some(rot) = abs_rot {
                    transform.rotation = rot;
                }
                if let Some(sc) = abs_scale {
                    transform.scale = sc;
                }
                if let Some(dp) = delta_pos {
                    if space == "local" {
                        transform.translation += transform.rotation * dp;
                    } else {
                        let local_dp =
                            tessel_core::world_delta_to_local_translation(scene, node_id, dp)?;
                        transform.translation += local_dp;
                    }
                }
                if let Some(dr) = delta_rot {
                    if space == "local" {
                        transform.rotation =
                            tessel_core::safe_quat_normalize(transform.rotation * dr);
                    } else {
                        let parent_rot = node
                            .parent
                            .map(|pid| {
                                let (_, r, _) =
                                    tessel_core::safe_decompose_trs(scene.node_world_matrix(pid));
                                tessel_core::safe_quat_normalize(r)
                            })
                            .unwrap_or(glam::Quat::IDENTITY);
                        let world_rot =
                            tessel_core::safe_quat_normalize(dr * parent_rot * transform.rotation);
                        transform.rotation =
                            tessel_core::safe_quat_normalize(parent_rot.inverse() * world_rot);
                    }
                }
                if let Some(ds) = delta_scale {
                    transform.scale += ds;
                }
                if transform.scale.x.abs() < 1e-4
                    || transform.scale.y.abs() < 1e-4
                    || transform.scale.z.abs() < 1e-4
                {
                    return Err(AiError::InvalidArguments(
                        "resulting scale components must have magnitude >= 0.0001 (non-singular)"
                            .into(),
                    ));
                }
                Ok(transform)
            };

            if target_ids.len() == 1 {
                let node_id = target_ids[0];
                let transform = compute_next(node_id)?;
                let parent_mat = scene
                    .nodes
                    .get(&node_id)
                    .and_then(|n| n.parent)
                    .map(|pid| scene.node_world_matrix(pid))
                    .unwrap_or(glam::Mat4::IDENTITY);
                let local_mat = glam::Mat4::from_scale_rotation_translation(
                    transform.scale,
                    transform.rotation,
                    transform.translation,
                );
                let world_mat = parent_mat * local_mat;
                let world_pos = world_mat.transform_point3(glam::Vec3::ZERO);
                if dry_run {
                    let world_up = world_mat
                        .transform_vector3(glam::Vec3::Y)
                        .normalize_or_zero();
                    let world_fwd = world_mat
                        .transform_vector3(glam::Vec3::Z)
                        .normalize_or_zero();
                    let world_bounds = tessel_core::node_world_bounds_with_override(
                        scene, node_id, transform,
                    )
                    .map(|(bmin, bmax)| json!({ "min": bmin.to_array(), "max": bmax.to_array() }));
                    return Ok(json!({
                        "ok": true,
                        "dry_run": true,
                        "space": space,
                        "node_id": node_id.0,
                        "position": transform.translation.to_array(),
                        "rotation_deg": quat_to_degrees(transform.rotation),
                        "scale": transform.scale.to_array(),
                        "world_position": world_pos.to_array(),
                        "world_up_dir": world_up.to_array(),
                        "world_forward_dir": world_fwd.to_array(),
                        "world_bounds": world_bounds
                    }));
                }
                history.execute(scene, Command::SetNodeTransform { node_id, transform })?;
                return Ok(json!({
                    "ok": true,
                    "space": space,
                    "node_id": node_id.0,
                    "position": transform.translation.to_array(),
                    "world_position": world_pos.to_array(),
                    "rotation_deg": quat_to_degrees(transform.rotation),
                    "scale": transform.scale.to_array()
                }));
            }

            let effective_ids = if space == "world"
                && (delta_pos.is_some() || delta_rot.is_some())
                && abs_pos.is_none()
                && abs_rot.is_none()
            {
                filter_out_descendants(scene, &target_ids)
            } else {
                target_ids
            };
            let mut cmds = Vec::with_capacity(effective_ids.len());
            let mut updated = Vec::with_capacity(effective_ids.len());
            for node_id in effective_ids {
                let transform = compute_next(node_id)?;
                updated.push(json!({
                    "node_id": node_id.0,
                    "position": transform.translation.to_array(),
                    "rotation_deg": quat_to_degrees(transform.rotation),
                    "scale": transform.scale.to_array()
                }));
                cmds.push(Command::SetNodeTransform { node_id, transform });
            }
            if !dry_run && !cmds.is_empty() {
                history.execute(scene, Command::Transaction(cmds))?;
            }
            Ok(json!({
                "ok": true,
                "dry_run": dry_run,
                "space": space,
                "updated_count": updated.len(),
                "nodes": updated
            }))
        }
        "scene_set_parent" => {
            let target_ids = resolve_multi_node_ids(args, scene, false)?;
            let parent =
                resolve_optional_single_node_id(args, "parent_node_id", "parent_node_name", scene)?;
            if target_ids.len() == 1 {
                let node_id = target_ids[0];
                history.execute(scene, Command::SetNodeParent { node_id, parent })?;
                Ok(json!({
                    "ok": true,
                    "node_id": node_id.0,
                    "parent_node_id": parent.map(|p| p.0)
                }))
            } else {
                let cmds: Vec<Command> = target_ids
                    .iter()
                    .copied()
                    .map(|node_id| Command::SetNodeParent { node_id, parent })
                    .collect();
                history.execute(scene, Command::Transaction(cmds))?;
                let ids: Vec<u64> = target_ids.iter().map(|id| id.0).collect();
                Ok(json!({
                    "ok": true,
                    "node_ids": ids,
                    "updated_count": ids.len(),
                    "parent_node_id": parent.map(|p| p.0)
                }))
            }
        }
        "scene_set_lighting" => {
            let reset = parse_opt_bool_opt(args, "reset")?.unwrap_or(false);
            let has_dir = args.get("azimuth_deg").is_some_and(|v| !v.is_null())
                || args.get("elevation_deg").is_some_and(|v| !v.is_null());
            let mut cmds = Vec::new();
            if has_dir {
                let azimuth = match args.get("azimuth_deg") {
                    None | Some(Value::Null) => scene.light_azimuth,
                    Some(v) => {
                        let d = v.as_f64().ok_or_else(|| {
                            AiError::InvalidArguments(
                                "'azimuth_deg' must be a finite number".into(),
                            )
                        })? as f32;
                        if !d.is_finite() {
                            return Err(AiError::InvalidArguments(
                                "'azimuth_deg' must be a finite number".into(),
                            ));
                        }
                        d.to_radians()
                    }
                };
                let elevation = match args.get("elevation_deg") {
                    None | Some(Value::Null) => scene.light_elevation,
                    Some(v) => {
                        let d = v.as_f64().ok_or_else(|| {
                            AiError::InvalidArguments(
                                "'elevation_deg' must be a finite number in 5.0..=85.0".into(),
                            )
                        })? as f32;
                        if !d.is_finite() || !(5.0..=85.0).contains(&d) {
                            return Err(AiError::InvalidArguments(
                                "'elevation_deg' must be a finite number in 5.0..=85.0".into(),
                            ));
                        }
                        d.to_radians()
                    }
                };
                cmds.push(Command::SetLightDirection { azimuth, elevation });
            }

            let has_lighting_fields = reset
                || args.get("shadow_strength").is_some_and(|v| !v.is_null())
                || args.get("key_light_color").is_some_and(|v| !v.is_null())
                || args.get("key_intensity").is_some_and(|v| !v.is_null())
                || args.get("ambient_intensity").is_some_and(|v| !v.is_null())
                || args.get("fill_intensity").is_some_and(|v| !v.is_null())
                || args.get("rim_intensity").is_some_and(|v| !v.is_null());
            if has_lighting_fields {
                let mut lighting = if reset {
                    tessel_core::LightingSettings::default()
                } else {
                    scene.lighting
                };
                if let Some(v) = read_opt_bounded_f32(args, "shadow_strength", 0.0, 1.0)? {
                    lighting.shadow_strength = v;
                }
                if let Some(rgb) = read_opt_rgb(args, "key_light_color", 0.0, 1.0)? {
                    lighting.key_light_color = rgb;
                }
                if let Some(v) = read_opt_bounded_f32(args, "key_intensity", 0.0, 3.0)? {
                    lighting.key_intensity = v;
                }
                if let Some(v) = read_opt_bounded_f32(args, "ambient_intensity", 0.0, 2.0)? {
                    lighting.ambient_intensity = v;
                }
                if let Some(v) = read_opt_bounded_f32(args, "fill_intensity", 0.0, 2.0)? {
                    lighting.fill_intensity = v;
                }
                if let Some(v) = read_opt_bounded_f32(args, "rim_intensity", 0.0, 2.0)? {
                    lighting.rim_intensity = v;
                }
                cmds.push(Command::SetLightingSettings(lighting));
            }

            execute_commands(history, scene, cmds)?;
            Ok(json!({
                "ok": true,
                "azimuth_deg": scene.light_azimuth.to_degrees(),
                "elevation_deg": scene.light_elevation.to_degrees(),
                "lighting": scene.lighting
            }))
        }
        "scene_add_light" => {
            if scene.scene_lights.len() >= tessel_core::MAX_SCENE_LIGHT_NODES {
                return Err(AiError::InvalidArguments(format!(
                    "scene light limit ({}) reached; delete an unused light first",
                    tessel_core::MAX_SCENE_LIGHT_NODES
                )));
            }
            let kind = match args.get("kind") {
                None | Some(Value::Null) => tessel_core::SceneLightKind::Point,
                Some(v) => parse_scene_light_kind_value(v)?,
            };
            let mut light = tessel_core::SceneLight::default_for_kind(kind);
            apply_scene_light_args(args, &mut light)?;

            let name = match args.get("name") {
                None | Some(Value::Null) => match kind {
                    tessel_core::SceneLightKind::Point => "Point Light".to_string(),
                    tessel_core::SceneLightKind::Spot => "Spot Light".to_string(),
                    tessel_core::SceneLightKind::Rim => "Rim Light".to_string(),
                },
                Some(Value::String(s)) => s.clone(),
                Some(_) => {
                    return Err(AiError::InvalidArguments("'name' must be a string".into()));
                }
            };
            let parent =
                resolve_optional_single_node_id(args, "parent_node_id", "parent_node_name", scene)?;
            let parent_mat = parent
                .map(|pid| scene.node_world_matrix(pid))
                .unwrap_or(glam::Mat4::IDENTITY);
            let translation =
                parse_opt_vec3(args, "position")?.unwrap_or(glam::Vec3::new(0.0, 2.0, 0.0));
            let rotation = parse_opt_light_local_rotation(args, translation, parent_mat)?
                .unwrap_or(glam::Quat::IDENTITY);
            let transform = tessel_core::Transform {
                translation,
                rotation,
                scale: glam::Vec3::ONE,
            };

            super::guards::execute_node_creation(
                history,
                scene,
                Command::AddLightNode {
                    name,
                    light,
                    transform,
                    parent,
                },
                target_group,
                parent,
            )?;
            let id = scene.selected_node.ok_or_else(|| {
                AiError::InvalidArguments("light creation produced no node".into())
            })?;
            let mut out = scene_light_entry_json(scene, id, None);
            let (_, active_count) = tessel_core::select_active_scene_lights(scene);
            out["ok"] = json!(true);
            out["active_in_shader_count"] = json!(active_count);
            out["max_active_lights"] = json!(tessel_core::MAX_ACTIVE_SCENE_LIGHTS);
            Ok(out)
        }
        "scene_update_light" => {
            let node_id = resolve_single_node_id(args, "node_id", "node_name", scene, false)?;
            let existing_light = *scene.scene_lights.get(&node_id).ok_or_else(|| {
                AiError::InvalidArguments(format!("node {} is not a scene light node", node_id.0))
            })?;
            let existing_node = scene
                .nodes
                .get(&node_id)
                .ok_or_else(|| AiError::InvalidArguments(format!("node {} not found", node_id.0)))?
                .clone();

            let mut updated_light = existing_light;
            if let Some(v) = args.get("kind").filter(|v| !v.is_null()) {
                updated_light.kind = parse_scene_light_kind_value(v)?;
            }
            let light_fields_changed = args.get("kind").is_some_and(|v| !v.is_null())
                | apply_scene_light_args(args, &mut updated_light)?;

            let mut next_transform = existing_node.transform;
            let mut transform_changed = false;
            if let Some(pos) = parse_opt_vec3(args, "position")? {
                next_transform.translation = pos;
                transform_changed = true;
            }
            let parent_mat = existing_node
                .parent
                .map(|pid| scene.node_world_matrix(pid))
                .unwrap_or(glam::Mat4::IDENTITY);
            if let Some(rot) =
                parse_opt_light_local_rotation(args, next_transform.translation, parent_mat)?
            {
                next_transform.rotation = rot;
                transform_changed = true;
            }

            let visible_override = parse_opt_bool_opt(args, "visible")?;

            let mut cmds = Vec::new();
            if light_fields_changed {
                cmds.push(Command::UpdateLightNode {
                    node_id,
                    light: updated_light,
                });
            }
            if transform_changed {
                cmds.push(Command::SetNodeTransform {
                    node_id,
                    transform: next_transform,
                });
            }
            if let Some(visible) = visible_override {
                cmds.push(Command::SetNodeVisibility { node_id, visible });
            }
            execute_commands(history, scene, cmds)?;

            let mut out = scene_light_entry_json(scene, node_id, None);
            let (_, active_count) = tessel_core::select_active_scene_lights(scene);
            out["ok"] = json!(true);
            out["active_in_shader_count"] = json!(active_count);
            out["max_active_lights"] = json!(tessel_core::MAX_ACTIVE_SCENE_LIGHTS);
            Ok(out)
        }
        "scene_list_lights" => {
            let kind_filter = match args.get("kind") {
                None | Some(Value::Null) => None,
                Some(v) => Some(parse_scene_light_kind_value(v)?),
            };
            let enabled_only = parse_opt_bool_opt(args, "enabled_only")?.unwrap_or(false);
            let name_glob = parse_opt_str(args, "name_glob")?;

            let (active_slots, active_count) = tessel_core::select_active_scene_lights(scene);
            let active_ids: std::collections::BTreeSet<NodeId> = active_slots
                .iter()
                .take(active_count)
                .flatten()
                .map(|entry| entry.node_id)
                .collect();

            let mut lights = Vec::new();
            for (&node_id, light) in &scene.scene_lights {
                let Some(node) = scene.nodes.get(&node_id) else {
                    continue;
                };
                if let Some(expected_kind) = kind_filter {
                    if light.kind != expected_kind {
                        continue;
                    }
                }
                if enabled_only
                    && (!light.enabled
                        || !tessel_core::is_light_node_effectively_visible(scene, node_id))
                {
                    continue;
                }
                if let Some(pat) = name_glob {
                    let matched = if pat.contains('*') || pat.contains('?') {
                        super::glob_match(pat, &node.name)
                    } else {
                        node.name == pat
                    };
                    if !matched {
                        continue;
                    }
                }
                lights.push(scene_light_entry_json(
                    scene,
                    node_id,
                    Some(active_ids.contains(&node_id)),
                ));
            }

            Ok(json!({
                "ok": true,
                "count": lights.len(),
                "total_lights": scene.scene_lights.len(),
                "active_in_shader_count": active_count,
                "max_active_lights": tessel_core::MAX_ACTIVE_SCENE_LIGHTS,
                "max_scene_lights": tessel_core::MAX_SCENE_LIGHT_NODES,
                "lights": lights
            }))
        }
        "scene_add_decal" => {
            if scene.decals.len() >= tessel_core::MAX_SCENE_DECAL_NODES {
                return Err(AiError::InvalidArguments(format!(
                    "scene decal limit ({}) reached; delete an unused decal first",
                    tessel_core::MAX_SCENE_DECAL_NODES
                )));
            }
            let texture_id = match args.get("texture_id") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) => {
                    let trimmed = s.trim();
                    if trimmed.is_empty() {
                        None
                    } else if trimmed.chars().count() > tessel_core::MAX_DECAL_TEXTURE_ID_LEN
                        || trimmed.chars().any(char::is_control)
                    {
                        return Err(AiError::InvalidArguments(
                            "'texture_id' must be <= 256 printable characters".into(),
                        ));
                    } else {
                        Some(trimmed.to_string())
                    }
                }
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'texture_id' must be a string".into(),
                    ));
                }
            };
            let preset = match args.get("preset") {
                None | Some(Value::Null) => match texture_id.as_deref() {
                    Some(tid) => tessel_core::DecalPreset::parse(tid)
                        .unwrap_or(tessel_core::DecalPreset::Custom),
                    None => tessel_core::DecalPreset::Crack,
                },
                Some(Value::String(s)) => tessel_core::DecalPreset::parse(s).map_err(|_| {
                    AiError::InvalidArguments(
                        "'preset' must be one of 'crack', 'moss', 'stain', or 'custom'".into(),
                    )
                })?,
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'preset' must be a string".into(),
                    ));
                }
            };
            let mut decal = tessel_core::DecalNode::default_for_preset(preset);
            decal.texture_id = texture_id;
            if let Some(ext) = parse_opt_vec3(args, "box_extents")? {
                if ext.x <= 0.0 || ext.y <= 0.0 || ext.z <= 0.0 {
                    return Err(AiError::InvalidArguments(
                        "'box_extents' components must be positive finite meters".into(),
                    ));
                }
                decal.box_extents = [
                    ext.x.clamp(0.01, 100.0),
                    ext.y.clamp(0.01, 100.0),
                    ext.z.clamp(0.01, 100.0),
                ];
            }
            let has_color = args.get("color").is_some_and(|v| !v.is_null());
            let has_hex = args.get("hex").is_some_and(|v| !v.is_null());
            if has_color && has_hex {
                return Err(AiError::InvalidArguments(
                    "specify either 'color' or 'hex', not both".into(),
                ));
            }
            if let Some(rgb) = read_opt_rgb(args, "color", 0.0, 1.0)? {
                decal.color = rgb;
            } else if has_hex {
                let hex_str = args.get("hex").and_then(Value::as_str).ok_or_else(|| {
                    AiError::InvalidArguments("'hex' must be a string '#RRGGBB'".into())
                })?;
                decal.color = parse_hex_srgb_rgb(hex_str)?;
            }
            if let Some(op) = read_opt_bounded_f32(args, "opacity", 0.0, 1.0)? {
                decal.opacity = op;
            }
            if let Some(bm_val) = args.get("blend_mode").filter(|v| !v.is_null()) {
                let bm_str = bm_val.as_str().ok_or_else(|| {
                    AiError::InvalidArguments("'blend_mode' must be a string".into())
                })?;
                decal.blend_mode = tessel_core::DecalBlendMode::parse(bm_str).map_err(|_| {
                    AiError::InvalidArguments(
                        "'blend_mode' must be one of 'alpha', 'multiply', or 'additive'".into(),
                    )
                })?;
            }
            if let Some(nf) = read_opt_bounded_f32(args, "normal_fade", 0.0, 0.99)? {
                decal.normal_fade = nf;
            }
            if let Some(seed_val) = args.get("seed").filter(|v| !v.is_null()) {
                let raw = seed_val.as_u64().ok_or_else(|| {
                    AiError::InvalidArguments("'seed' must be a non-negative integer".into())
                })?;
                decal.seed = (raw.min(u64::from(u32::MAX))) as u32;
            }
            if let Some(enabled) = parse_opt_bool_opt(args, "enabled")? {
                decal.enabled = enabled;
            }

            let name = match args.get("name") {
                None | Some(Value::Null) => match preset {
                    tessel_core::DecalPreset::Crack => "Crack Decal".to_string(),
                    tessel_core::DecalPreset::Moss => "Moss Decal".to_string(),
                    tessel_core::DecalPreset::Stain => "Stain Decal".to_string(),
                    tessel_core::DecalPreset::Custom => "Decal".to_string(),
                },
                Some(Value::String(s)) => s.clone(),
                Some(_) => {
                    return Err(AiError::InvalidArguments("'name' must be a string".into()));
                }
            };
            let parent =
                resolve_optional_single_node_id(args, "parent_node_id", "parent_node_name", scene)?;
            let parent_mat = parent
                .map(|pid| scene.node_world_matrix(pid))
                .unwrap_or(glam::Mat4::IDENTITY);
            let translation = parse_opt_vec3(args, "position")?.unwrap_or(glam::Vec3::ZERO);
            let has_rot = args.get("rotation_deg").is_some_and(|v| !v.is_null());
            let has_normal = args.get("normal").is_some_and(|v| !v.is_null());
            if has_rot && has_normal {
                return Err(AiError::InvalidArguments(
                    "specify at most one of 'rotation_deg' or 'normal'".into(),
                ));
            }
            let rotation = if has_rot {
                parse_rotation_deg(args)?
            } else if has_normal {
                let world_n = parse_opt_vec3(args, "normal")?.ok_or_else(|| {
                    AiError::InvalidArguments("'normal' must be [nx, ny, nz]".into())
                })?;
                if world_n.length_squared() <= 1e-8 {
                    return Err(AiError::InvalidArguments(
                        "'normal' must be a non-zero finite vector".into(),
                    ));
                }
                let parent_rot = tessel_core::safe_matrix_rotation(parent_mat);
                let local_n = parent_rot.inverse() * world_n;
                tessel_core::quat_from_decal_normal(local_n).map_err(|_| {
                    AiError::InvalidArguments("'normal' must be a non-zero finite vector".into())
                })?
            } else {
                glam::Quat::IDENTITY
            };
            let transform = tessel_core::Transform {
                translation,
                rotation,
                scale: glam::Vec3::ONE,
            };

            super::guards::execute_node_creation(
                history,
                scene,
                Command::AddDecalNode {
                    name,
                    decal,
                    transform,
                    parent,
                },
                target_group,
                parent,
            )?;
            let id = scene.selected_node.ok_or_else(|| {
                AiError::InvalidArguments("decal creation produced no node".into())
            })?;
            let stored = scene.decals.get(&id).cloned().unwrap_or_default();
            let active_count = tessel_core::select_active_scene_decals(scene).len();
            let node = scene.nodes.get(&id);
            let (rx, ry, rz) = node
                .map(|n| n.transform.rotation.to_euler(glam::EulerRot::XYZ))
                .unwrap_or((0.0, 0.0, 0.0));
            Ok(json!({
                "ok": true,
                "node_id": id.0,
                "name": node.map_or("", |n| n.name.as_str()),
                "preset": stored.preset.as_str(),
                "texture_id": stored.texture_id,
                "box_extents": stored.box_extents,
                "color": stored.color,
                "opacity": stored.opacity,
                "blend_mode": stored.blend_mode.as_str(),
                "normal_fade": stored.normal_fade,
                "seed": stored.seed,
                "enabled": stored.enabled,
                "position": node.map_or([0.0, 0.0, 0.0], |n| n.transform.translation.to_array()),
                "rotation_deg": [rx.to_degrees(), ry.to_degrees(), rz.to_degrees()],
                "parent": node.and_then(|n| n.parent.map(|p| p.0)),
                "active_decal_count": active_count,
                "max_active_decals": tessel_core::MAX_ACTIVE_SCENE_DECALS
            }))
        }
        "scene_set_environment" => {
            let reset = parse_opt_bool_opt(args, "reset")?.unwrap_or(false);
            let mut env = if reset {
                tessel_core::EnvironmentSettings::default()
            } else {
                scene.environment
            };
            apply_environment_background_args(
                args,
                &mut env,
                "background_mode",
                "background_color",
                "background_secondary_color",
                true,
            )?;
            let _ = apply_environment_ibl_and_hemisphere_args(args, &mut env)?;
            if let Some(v) = parse_opt_bool_opt(args, "show_ground_shadow")? {
                env.show_ground_shadow = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "ground_shadow_opacity", 0.0, 1.0)? {
                env.ground_shadow_opacity = v;
            }
            if let Some(rgb) = read_opt_rgb(args, "pedestal_color", 0.0, 1.0)? {
                env.pedestal_color = rgb;
            }
            if let Some(v) = read_opt_bounded_f32(args, "shadow_softness", 0.0, 4.0)? {
                env.shadow_softness = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "shadow_bias", 0.0, 0.02)? {
                env.shadow_bias = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "shadow_normal_bias", 0.0, 4.0)? {
                env.shadow_normal_bias = v;
            }
            if let Some(v) = parse_opt_bool_opt(args, "reflection_probe_enabled")? {
                env.reflection_probe_enabled = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "reflection_probe_intensity", 0.0, 3.0)? {
                env.reflection_probe_intensity = v;
            }
            if let Some(v) = parse_opt_bool_opt(args, "planar_reflection_enabled")? {
                env.planar_reflection_enabled = v;
            }
            if let Some(v) =
                read_opt_bounded_f32(args, "planar_reflection_height", -1000.0, 1000.0)?
            {
                env.planar_reflection_height = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "planar_reflection_intensity", 0.0, 2.0)? {
                env.planar_reflection_intensity = v;
            }
            if let Some(v) =
                read_opt_bounded_f32(args, "planar_reflection_roughness_cutoff", 0.05, 1.0)?
            {
                env.planar_reflection_roughness_cutoff = v;
            }
            history.execute(scene, Command::SetEnvironmentSettings(env))?;
            Ok(json!({
                "ok": true,
                "environment": scene.environment
            }))
        }
        "viewport_set_background" => {
            let reset = parse_opt_bool_opt(args, "reset")?.unwrap_or(false);
            let mut env = scene.environment;
            if reset {
                let def = tessel_core::EnvironmentSettings::default();
                env.background_mode = def.background_mode;
                env.background_color = def.background_color;
                env.background_secondary_color = def.background_secondary_color;
                env.sky_preset = def.sky_preset;
                env.sky_horizon_color = def.sky_horizon_color;
                env.sky_zenith_color = def.sky_zenith_color;
                env.sky_sun_glow = def.sky_sun_glow;
                env.ibl_intensity = def.ibl_intensity;
                env.hemisphere_sky_color = def.hemisphere_sky_color;
                env.hemisphere_ground_color = def.hemisphere_ground_color;
                env.hemisphere_intensity = def.hemisphere_intensity;
            }
            apply_environment_background_args(
                args,
                &mut env,
                "mode",
                "color",
                "secondary_color",
                false,
            )?;
            history.execute(scene, Command::SetEnvironmentSettings(env))?;
            Ok(json!({
                "ok": true,
                "background_mode": scene.environment.background_mode,
                "background_color": scene.environment.background_color,
                "background_secondary_color": scene.environment.background_secondary_color,
                "sky_preset": scene.environment.sky_preset,
                "sky_horizon_color": scene.environment.sky_horizon_color,
                "sky_zenith_color": scene.environment.sky_zenith_color,
                "sky_sun_glow": scene.environment.sky_sun_glow
            }))
        }
        "viewport_set_grid" => {
            let reset = parse_opt_bool_opt(args, "reset")?.unwrap_or(false);
            let mut env = scene.environment;
            if reset {
                let def = tessel_core::EnvironmentSettings::default();
                env.show_grid = def.show_grid;
                env.grid_spacing = def.grid_spacing;
                env.grid_opacity = def.grid_opacity;
                env.grid_color = def.grid_color;
                env.show_ground_shadow = def.show_ground_shadow;
                env.ground_shadow_opacity = def.ground_shadow_opacity;
                env.pedestal_color = def.pedestal_color;
            }
            if let Some(v) = parse_opt_bool_opt(args, "show_grid")? {
                env.show_grid = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "grid_spacing", 0.1, 10.0)? {
                env.grid_spacing = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "grid_opacity", 0.0, 1.0)? {
                env.grid_opacity = v;
            }
            if let Some(rgb) = read_opt_rgb(args, "grid_color", 0.0, 1.0)? {
                env.grid_color = rgb;
            }
            if let Some(v) = parse_opt_bool_opt(args, "show_ground_shadow")? {
                env.show_ground_shadow = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "ground_shadow_opacity", 0.0, 1.0)? {
                env.ground_shadow_opacity = v;
            } else if let Some(v) = read_opt_bounded_f32(args, "shadow_opacity", 0.0, 1.0)? {
                env.ground_shadow_opacity = v;
            }
            if let Some(rgb) = read_opt_rgb(args, "pedestal_color", 0.0, 1.0)? {
                env.pedestal_color = rgb;
            }
            history.execute(scene, Command::SetEnvironmentSettings(env))?;
            Ok(json!({
                "ok": true,
                "environment": scene.environment
            }))
        }
        "viewport_set_shading_mode" => {
            let mode_opt = match args.get("mode") {
                None | Some(Value::Null) => None,
                Some(Value::String(mode_str)) => {
                    let parsed = match mode_str.to_ascii_lowercase().as_str() {
                        "pbr" => tessel_core::ViewportShadingMode::Pbr,
                        "npr_sumie" | "npr" | "sumie" => tessel_core::ViewportShadingMode::NprSumie,
                        "silhouette_check" | "silhouette" => {
                            tessel_core::ViewportShadingMode::SilhouetteCheck
                        }
                        "luminance_value_check" | "luminance" => {
                            tessel_core::ViewportShadingMode::LuminanceValueCheck
                        }
                        other => {
                            return Err(AiError::InvalidArguments(format!(
                                "unknown shading mode '{other}', expected pbr|npr_sumie|silhouette_check|luminance_value_check"
                            )));
                        }
                    };
                    Some(parsed)
                }
                Some(_) => {
                    return Err(AiError::InvalidArguments("'mode' must be a string".into()));
                }
            };
            let draft_opt = match args.get("draft_mode") {
                None | Some(Value::Null) => None,
                Some(Value::Bool(b)) => Some(*b),
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'draft_mode' must be a boolean".into(),
                    ));
                }
            };
            if mode_opt.is_none() && draft_opt.is_none() {
                return Err(AiError::InvalidArguments(
                    "provide 'mode' and/or 'draft_mode'".into(),
                ));
            }
            let mut cmds = Vec::with_capacity(2);
            if let Some(m) = mode_opt {
                cmds.push(Command::SetShadingMode(m));
            }
            if let Some(d) = draft_opt {
                cmds.push(Command::SetDraftMode(d));
            }
            execute_commands(history, scene, cmds)?;
            Ok(json!({
                "ok": true,
                "shading_mode": scene.shading_mode,
                "draft_mode": scene.draft_mode
            }))
        }
        "viewport_set_view_renderer" => {
            let active_opt = parse_opt_bool_opt(args, "active")?;
            let helper_opt = match args.get("helper") {
                None | Some(Value::Null) => None,
                Some(Value::String(raw)) => match raw.as_str() {
                    "camera_walk_noclip" => Some(tessel_core::ViewRendererHelper::CameraWalkNoclip),
                    "spawn_character_helper" => {
                        Some(tessel_core::ViewRendererHelper::SpawnCharacterHelper)
                    }
                    other => {
                        return Err(AiError::InvalidArguments(format!(
                            "unsupported View Renderer helper '{other}'; expected 'camera_walk_noclip' or 'spawn_character_helper'"
                        )));
                    }
                },
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'helper' must be 'camera_walk_noclip' or 'spawn_character_helper'".into(),
                    ));
                }
            };
            if active_opt.is_none() && helper_opt.is_none() {
                return Err(AiError::InvalidArguments(
                    "provide 'active' (boolean) and/or 'helper' ('camera_walk_noclip' | 'spawn_character_helper')".into(),
                ));
            }
            let next_active = active_opt.unwrap_or(scene.view_renderer.active);
            history.execute(
                scene,
                Command::SetViewRenderer {
                    active: next_active,
                    helper: helper_opt,
                },
            )?;
            Ok(json!({
                "ok": true,
                "active": scene.view_renderer.active,
                "read_only": scene.view_renderer.is_read_only(),
                "active_helper": scene.view_renderer.active_helper
            }))
        }
        "scene_duplicate_node" => {
            let node_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .map(NodeId)
                .or_else(|| scene.active_lowpoly_node())
                .ok_or_else(|| AiError::InvalidArguments("no node found".into()))?;
            let name = args.get("name").and_then(Value::as_str).map(str::to_string);
            let pos_override = parse_opt_vec3(args, "position")?;
            let rot_override = if args.get("rotation_deg").is_some() {
                Some(parse_rotation_deg(args)?)
            } else {
                None
            };
            let scale_override = parse_opt_vec3(args, "scale")?;
            let has_transform =
                pos_override.is_some() || rot_override.is_some() || scale_override.is_some();

            if has_transform {
                let mut transform = scene
                    .nodes
                    .get(&node_id)
                    .ok_or_else(|| {
                        AiError::InvalidArguments(format!("node {} not found", node_id.0))
                    })?
                    .transform;
                if let Some(p) = pos_override {
                    transform.translation = p;
                } else {
                    transform.translation += glam::Vec3::new(0.5, 0.0, 0.0);
                }
                if let Some(r) = rot_override {
                    transform.rotation = r;
                }
                if let Some(s) = scale_override {
                    transform.scale = s;
                }
                history.execute(scene, Command::DuplicateNode { node_id, name })?;
                let new_id = scene.selected_node.ok_or_else(|| {
                    AiError::InvalidArguments("duplicate produced no node".into())
                })?;
                history.execute(
                    scene,
                    Command::SetNodeTransform {
                        node_id: new_id,
                        transform,
                    },
                )?;
                Ok(json!({ "ok": true, "node_id": new_id.0 }))
            } else {
                history.execute(scene, Command::DuplicateNode { node_id, name })?;
                let new_id = scene.selected_node.ok_or_else(|| {
                    AiError::InvalidArguments("duplicate produced no node".into())
                })?;
                Ok(json!({ "ok": true, "node_id": new_id.0 }))
            }
        }
        "scene_instance_node" => {
            let node_id =
                match resolve_optional_single_node_id(args, "node_id", "node_name", scene)? {
                    Some(id) => id,
                    None => scene
                        .active_lowpoly_node()
                        .ok_or_else(|| AiError::InvalidArguments("no lowpoly node found".into()))?,
                };
            if !scene.lowpoly_meshes.contains_key(&node_id) {
                return Err(AiError::InvalidArguments(format!(
                    "node {} is not a LowPolyMesh; scene_instance_node requires a LowPolyMesh node",
                    node_id.0
                )));
            }
            let source_node = scene
                .nodes
                .get(&node_id)
                .ok_or_else(|| AiError::InvalidArguments(format!("node {} not found", node_id.0)))?
                .clone();
            let mode = parse_opt_str(args, "mode")?.unwrap_or("instance");
            match mode {
                "linked_node" => {
                    let name = parse_opt_str(args, "name")?.map(str::to_string);
                    let pos_override = parse_opt_vec3(args, "position")?;
                    let rot_override = if args.get("rotation_deg").is_some() {
                        Some(parse_rotation_deg(args)?)
                    } else {
                        None
                    };
                    let scale_override = parse_opt_vec3(args, "scale")?;
                    let mut transform = source_node.transform;
                    if let Some(p) = pos_override {
                        transform.translation = p;
                    } else {
                        transform.translation += glam::Vec3::new(0.5, 0.0, 0.0);
                    }
                    if let Some(r) = rot_override {
                        transform.rotation = r;
                    }
                    if let Some(s) = scale_override {
                        transform.scale = s;
                    }
                    let predicted = NodeId(scene.next_node_id());
                    history.execute(
                        scene,
                        Command::Transaction(vec![
                            Command::DuplicateNode { node_id, name },
                            Command::SetNodeTransform {
                                node_id: predicted,
                                transform,
                            },
                        ]),
                    )?;
                    let new_id = scene.selected_node.unwrap_or(predicted);
                    Ok(json!({
                        "ok": true,
                        "mode": "linked_node",
                        "source_node_id": node_id.0,
                        "node_id": new_id.0,
                        "shared_mesh": true
                    }))
                }
                "instance" => {
                    let clear = parse_opt_bool_default(args, "clear", false)?;
                    if clear {
                        history.execute(
                            scene,
                            Command::SetMeshInstances {
                                node_id,
                                transforms: Vec::new(),
                            },
                        )?;
                        return Ok(json!({
                            "ok": true,
                            "mode": "instance",
                            "node_id": node_id.0,
                            "extra_instances": 0,
                            "total_instances": 1
                        }));
                    }
                    let space = parse_opt_str(args, "space")?.unwrap_or("parent");
                    if !matches!(space, "parent" | "local") {
                        return Err(AiError::InvalidArguments(format!(
                            "unsupported 'space' '{space}'; expected 'parent' or 'local'"
                        )));
                    }
                    let replace = parse_opt_bool_default(args, "replace", false)?;
                    let mut requested: Vec<tessel_core::Transform> = Vec::new();
                    if let Some(arr_val) = args.get("transforms") {
                        let arr = arr_val.as_array().ok_or_else(|| {
                            AiError::InvalidArguments("'transforms' must be an array".into())
                        })?;
                        if arr.is_empty() || arr.len() > 512 {
                            return Err(AiError::InvalidArguments(
                                "'transforms' must contain 1..=512 entries".into(),
                            ));
                        }
                        for (idx, item) in arr.iter().enumerate() {
                            if !item.is_object() {
                                return Err(AiError::InvalidArguments(format!(
                                    "'transforms[{idx}]' must be an object"
                                )));
                            }
                            let pos = parse_opt_vec3(item, "position")?;
                            let rot = if item.get("rotation_deg").is_some() {
                                Some(parse_rotation_deg(item)?)
                            } else {
                                None
                            };
                            let sc = parse_opt_vec3(item, "scale")?;
                            let tr = if space == "local" {
                                tessel_core::Transform {
                                    translation: pos.unwrap_or(glam::Vec3::ZERO),
                                    rotation: rot.unwrap_or(glam::Quat::IDENTITY),
                                    scale: sc.unwrap_or(glam::Vec3::ONE),
                                }
                            } else {
                                tessel_core::Transform {
                                    translation: pos.unwrap_or(source_node.transform.translation),
                                    rotation: rot.unwrap_or(source_node.transform.rotation),
                                    scale: sc.unwrap_or(source_node.transform.scale),
                                }
                            };
                            requested.push(tr);
                        }
                    } else {
                        let pos = parse_opt_vec3(args, "position")?;
                        let rot = if args.get("rotation_deg").is_some() {
                            Some(parse_rotation_deg(args)?)
                        } else {
                            None
                        };
                        let sc = parse_opt_vec3(args, "scale")?;
                        let tr = if space == "local" {
                            tessel_core::Transform {
                                translation: pos.unwrap_or(glam::Vec3::new(0.5, 0.0, 0.0)),
                                rotation: rot.unwrap_or(glam::Quat::IDENTITY),
                                scale: sc.unwrap_or(glam::Vec3::ONE),
                            }
                        } else {
                            tessel_core::Transform {
                                translation: pos.unwrap_or(
                                    source_node.transform.translation
                                        + glam::Vec3::new(0.5, 0.0, 0.0),
                                ),
                                rotation: rot.unwrap_or(source_node.transform.rotation),
                                scale: sc.unwrap_or(source_node.transform.scale),
                            }
                        };
                        requested.push(tr);
                    }

                    let new_rel: Vec<tessel_core::Transform> = if space == "local" {
                        requested
                    } else {
                        let base_mat = glam::Mat4::from_scale_rotation_translation(
                            source_node.transform.scale,
                            tessel_core::safe_quat_normalize(source_node.transform.rotation),
                            source_node.transform.translation,
                        );
                        tessel_core::compute_relative_instance_transforms(base_mat, &requested)?
                    };

                    let mut combined = if replace {
                        Vec::with_capacity(new_rel.len())
                    } else {
                        scene
                            .mesh_instances
                            .get(&node_id)
                            .cloned()
                            .unwrap_or_default()
                    };
                    if combined.len().saturating_add(new_rel.len()) > 4096 {
                        return Err(AiError::InvalidArguments(
                            "total extra mesh_instances per node cannot exceed 4096".into(),
                        ));
                    }
                    let added = new_rel.len();
                    combined.extend(new_rel);
                    let extra_count = combined.len();
                    history.execute(
                        scene,
                        Command::SetMeshInstances {
                            node_id,
                            transforms: combined,
                        },
                    )?;
                    Ok(json!({
                        "ok": true,
                        "mode": "instance",
                        "node_id": node_id.0,
                        "added_instances": added,
                        "extra_instances": extra_count,
                        "total_instances": extra_count + 1
                    }))
                }
                other => Err(AiError::InvalidArguments(format!(
                    "unsupported 'mode' '{other}'; expected 'instance' or 'linked_node'"
                ))),
            }
        }
        "scene_set_node_visibility" => {
            let target_ids = resolve_multi_node_ids(args, scene, false)?;
            let visible = args
                .get("visible")
                .and_then(Value::as_bool)
                .ok_or_else(|| AiError::InvalidArguments("missing boolean 'visible'".into()))?;
            if target_ids.len() == 1 {
                let node_id = target_ids[0];
                history.execute(scene, Command::SetNodeVisibility { node_id, visible })?;
                Ok(json!({ "ok": true, "node_id": node_id.0, "visible": visible }))
            } else {
                let cmds: Vec<Command> = target_ids
                    .iter()
                    .copied()
                    .map(|node_id| Command::SetNodeVisibility { node_id, visible })
                    .collect();
                history.execute(scene, Command::Transaction(cmds))?;
                let ids: Vec<u64> = target_ids.iter().map(|id| id.0).collect();
                Ok(json!({
                    "ok": true,
                    "node_ids": ids,
                    "updated_count": ids.len(),
                    "visible": visible
                }))
            }
        }
        "scene_diff" => {
            let current = tessel_core::SceneDiffSnapshot::capture(scene);
            let since_cp = parse_opt_str(args, "since_checkpoint")?;
            let since_rev_raw = args.get("since_revision").filter(|v| !v.is_null());
            if since_cp.is_some() && since_rev_raw.is_some() {
                return Err(AiError::InvalidArguments(
                    "pass either 'since_checkpoint' or 'since_revision', not both".into(),
                ));
            }
            let mut requested_revision: Option<u64> = None;
            let mut exact_match = true;
            let baseline = if let Some(cp_name) = since_cp {
                let cp = history.get_checkpoint(cp_name).ok_or_else(|| {
                    AiError::InvalidArguments(format!("checkpoint '{}' not found", cp_name.trim()))
                })?;
                requested_revision = Some(cp.revision);
                tessel_core::SceneDiffSnapshot::capture(&cp.snapshot)
            } else if let Some(since_val) = since_rev_raw {
                let rev = since_val.as_u64().ok_or_else(|| {
                    AiError::InvalidArguments(
                        "'since_revision' must be a non-negative integer".into(),
                    )
                })?;
                if rev > scene.revision {
                    return Err(AiError::InvalidArguments(format!(
                        "'since_revision' ({rev}) exceeds current scene revision ({})",
                        scene.revision
                    )));
                }
                requested_revision = Some(rev);
                if rev == scene.revision {
                    current.clone()
                } else {
                    let snap = history
                        .diff_snapshot_at_or_before(rev)
                        .cloned()
                        .ok_or_else(|| {
                            AiError::InvalidArguments(format!(
                                "no recorded revision snapshot at or before {rev}; available revisions: {:?}",
                                history.recorded_revisions()
                            ))
                        })?;
                    exact_match = snap.revision == rev;
                    snap
                }
            } else {
                history
                    .earliest_diff_snapshot()
                    .cloned()
                    .unwrap_or_else(|| current.clone())
            };
            let diff = tessel_core::compute_scene_diff(&baseline, &current);
            Ok(json!({
                "ok": true,
                "requested_revision": requested_revision,
                "exact_match": exact_match,
                "diff": diff,
                "available_revisions": history.recorded_revisions()
            }))
        }
        "camera_list_bookmarks" => {
            let bookmarks: Vec<Value> = scene
                .camera_bookmarks
                .iter()
                .enumerate()
                .map(|(i, b)| {
                    json!({
                        "index": i,
                        "name": b.name,
                        "target": b.target,
                        "yaw": b.yaw,
                        "yaw_deg": b.yaw.to_degrees(),
                        "pitch": b.pitch,
                        "pitch_deg": b.pitch.to_degrees(),
                        "distance": b.distance
                    })
                })
                .collect();
            Ok(json!({
                "ok": true,
                "count": bookmarks.len(),
                "bookmarks": bookmarks
            }))
        }
        "history_undo" => {
            history.undo(scene)?;
            Ok(json!({ "ok": true, "undo_remaining": history.undo_len() }))
        }
        "history_redo" => {
            history.redo(scene)?;
            Ok(json!({ "ok": true, "redo_remaining": history.redo_len() }))
        }
        "scene_set_node_metadata" => {
            let raw_id = args
                .get("node_id")
                .and_then(Value::as_u64)
                .ok_or_else(|| AiError::InvalidArguments("missing 'node_id'".into()))?;
            let node_id = NodeId(raw_id);
            if !scene.nodes.contains_key(&node_id) {
                return Err(AiError::InvalidArguments(format!(
                    "node {} not found",
                    node_id.0
                )));
            }
            let mut cmds = Vec::new();
            match args.get("extras") {
                None | Some(Value::Null) => {}
                Some(Value::Object(obj)) => {
                    if obj.len() > 64 {
                        return Err(AiError::InvalidArguments(
                            "'extras' must contain at most 64 keys".into(),
                        ));
                    }
                    let mut map = std::collections::BTreeMap::new();
                    for (k, v) in obj {
                        let s = v.as_str().ok_or_else(|| {
                            AiError::InvalidArguments(format!("extras['{k}'] must be a string"))
                        })?;
                        map.insert(k.clone(), s.to_string());
                    }
                    cmds.push(Command::SetNodeExtras {
                        node_id,
                        extras: map,
                    });
                }
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'extras' must be a JSON object of string values".into(),
                    ));
                }
            }
            match args.get("collision_shape") {
                None | Some(Value::Null) => {}
                Some(Value::String(shape)) => {
                    let hull = match shape.as_str() {
                        "none" => None,
                        "box" => {
                            let he = parse_opt_vec3(args, "half_extents")?
                                .unwrap_or(glam::Vec3::splat(0.5));
                            if !he.is_finite() || he.x <= 0.0 || he.y <= 0.0 || he.z <= 0.0 {
                                return Err(AiError::InvalidArguments(
                                    "'half_extents' must have finite components > 0".into(),
                                ));
                            }
                            Some(tessel_core::CollisionHull::Box {
                                half_extents: he.to_array(),
                                offset: [0.0, 0.0, 0.0],
                            })
                        }
                        "capsule" => {
                            let radius = parse_opt_f32_finite(args, "radius", 0.35)?;
                            let height = parse_opt_f32_finite(args, "height", 1.8)?;
                            if radius <= 0.0 || height <= 0.0 {
                                return Err(AiError::InvalidArguments(
                                    "'radius' and 'height' must be > 0".into(),
                                ));
                            }
                            Some(tessel_core::CollisionHull::Capsule {
                                radius,
                                height,
                                offset: [0.0, 0.0, 0.0],
                            })
                        }
                        other => {
                            return Err(AiError::InvalidArguments(format!(
                                "unsupported collision_shape '{other}'"
                            )))
                        }
                    };
                    cmds.push(Command::SetCollisionHull { node_id, hull });
                }
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'collision_shape' must be a string".into(),
                    ));
                }
            }
            execute_commands(history, scene, cmds)?;
            Ok(json!({ "ok": true, "node_id": node_id.0 }))
        }
        "scene_set_lookdev" => {
            let mut cmds = Vec::new();
            match args.get("preset") {
                None | Some(Value::Null) => {}
                Some(Value::String(p)) => {
                    let preset = match p.as_str() {
                        "daylight" => tessel_core::LookDevPreset::Daylight,
                        "night" => tessel_core::LookDevPreset::Night,
                        "indoor" => tessel_core::LookDevPreset::Indoor,
                        "sunset" => tessel_core::LookDevPreset::Sunset,
                        other => {
                            return Err(AiError::InvalidArguments(format!(
                                "unsupported lookdev preset '{other}'"
                            )))
                        }
                    };
                    cmds.push(Command::SetLookDevPreset { preset });
                }
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'preset' must be a string".into(),
                    ));
                }
            }
            match args.get("bookmark_name") {
                None | Some(Value::Null) => {}
                Some(Value::String(raw_name)) => {
                    let bname = raw_name.trim();
                    if bname.is_empty() {
                        return Err(AiError::InvalidArguments(
                            "'bookmark_name' must not be empty".into(),
                        ));
                    }
                    let target = parse_opt_vec3(args, "target")?.unwrap_or(glam::Vec3::ZERO);
                    let yaw = parse_opt_f32_finite(args, "yaw", 0.6)?;
                    let pitch = parse_opt_f32_finite(args, "pitch", 0.35)?;
                    let distance = parse_opt_f32_finite(args, "distance", 3.5)?.max(0.25);
                    cmds.push(Command::SaveCameraBookmark {
                        bookmark: tessel_core::CameraBookmark {
                            name: bname.to_string(),
                            target: target.to_array(),
                            yaw,
                            pitch,
                            distance,
                        },
                    });
                }
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'bookmark_name' must be a string".into(),
                    ));
                }
            }
            if args.get("hatching_strength").is_some()
                || args.get("bloom_strength").is_some()
                || args.get("msaa_samples").is_some()
            {
                let mut params = scene.npr_look;
                if args.get("hatching_strength").is_some() {
                    params.hatching_strength =
                        parse_opt_f32_finite(args, "hatching_strength", params.hatching_strength)?
                            .clamp(0.0, 1.0);
                }
                if args.get("bloom_strength").is_some() {
                    params.bloom_strength =
                        parse_opt_f32_finite(args, "bloom_strength", params.bloom_strength)?
                            .clamp(0.0, 2.0);
                }
                if args.get("msaa_samples").is_some() {
                    let s = parse_opt_u32(args, "msaa_samples", params.msaa_samples)?;
                    if s != 1 && s != 4 {
                        return Err(AiError::InvalidArguments(
                            "'msaa_samples' must be 1 or 4".into(),
                        ));
                    }
                    params.msaa_samples = s;
                }
                cmds.push(Command::SetNprLookParams { params });
            }
            let mut env = scene.environment;
            let mut env_changed = apply_sky_preset_and_colors(args, &mut env)?;
            env_changed |= apply_environment_ibl_and_hemisphere_args(args, &mut env)?;
            if env_changed {
                cmds.push(Command::SetEnvironmentSettings(env));
            }
            execute_commands(history, scene, cmds)?;
            Ok(json!({
                "ok": true,
                "lookdev_preset": scene.lookdev_preset,
                "bookmarks": scene.camera_bookmarks.len(),
                "environment": scene.environment
            }))
        }
        "scene_set_post_process" => {
            let mut settings = scene.post_process;
            if let Some(v) = parse_opt_bool_opt(args, "ssao_enabled")? {
                settings.ssao_enabled = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "ssao_radius", 0.05, 5.0)? {
                settings.ssao_radius = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "ssao_intensity", 0.0, 4.0)? {
                settings.ssao_intensity = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "ssao_bias", 0.0, 0.5)? {
                settings.ssao_bias = v;
            }
            if let Some(v) = parse_opt_bool_opt(args, "bloom_enabled")? {
                settings.bloom_enabled = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "bloom_threshold", 0.0, 10.0)? {
                settings.bloom_threshold = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "bloom_intensity", 0.0, 4.0)? {
                settings.bloom_intensity = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "bloom_radius", 0.25, 4.0)? {
                settings.bloom_radius = v;
            }
            if let Some(v) = parse_opt_bool_opt(args, "allow_post_process_in_npr")? {
                settings.allow_post_process_in_npr = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "exposure", 0.05, 8.0)? {
                settings.exposure = v;
            }
            if let Some(v) = parse_opt_bool_opt(args, "aces_enabled")? {
                settings.aces_enabled = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "contrast", 0.5, 2.0)? {
                settings.contrast = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "saturation", 0.0, 2.0)? {
                settings.saturation = v;
            }
            if let Some(col) = read_opt_rgb(args, "shadow_tint", 0.0, 1.0)? {
                settings.shadow_tint = col;
            }
            if let Some(col) = read_opt_rgb(args, "highlight_tint", 0.0, 1.0)? {
                settings.highlight_tint = col;
            }
            if let Some(v) = read_opt_bounded_f32(args, "vignette_strength", 0.0, 1.0)? {
                settings.vignette_strength = v;
            }
            if let Some(v) = parse_opt_bool_opt(args, "dof_enabled")? {
                settings.dof_enabled = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "dof_focus_distance", 0.1, 500.0)? {
                settings.dof_focus_distance = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "dof_aperture", 0.0, 1.0)? {
                settings.dof_aperture = v;
            }
            if let Some(v) = parse_opt_bool_opt(args, "fog_enabled")? {
                settings.fog_enabled = v;
            }
            if let Some(col) = read_opt_rgb(args, "fog_color", 0.0, 1.0)? {
                settings.fog_color = col;
            }
            if let Some(v) = read_opt_bounded_f32(args, "fog_density", 0.0, 1.0)? {
                settings.fog_density = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "fog_start", 0.0, 5000.0)? {
                settings.fog_start = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "fog_height_falloff", 0.0, 5.0)? {
                settings.fog_height_falloff = v;
            }
            history.execute(scene, Command::SetPostProcess(settings))?;
            Ok(json!({
                "ok": true,
                "post_process": scene.post_process
            }))
        }
        "scene_set_sumie_settings" => {
            let reset = parse_opt_bool_opt(args, "reset")?.unwrap_or(false);
            let mut settings = if reset {
                tessel_core::SumieSettings::default()
            } else {
                scene.sumie
            };
            if let Some(v) = read_opt_bounded_f32(args, "outline_width", 0.0, 0.06)? {
                settings.outline_width = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "paper_grain", 0.0, 0.25)? {
                settings.paper_grain = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "paper_grain_scale", 2.0, 120.0)? {
                settings.paper_grain_scale = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "ink_rim_strength", 0.0, 1.0)? {
                settings.ink_rim_strength = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "ink_rim_power", 0.5, 8.0)? {
                settings.ink_rim_power = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "specular_strength", 0.0, 0.6)? {
                settings.specular_strength = v;
            }
            if let Some(v) = read_opt_bounded_f32(args, "outline_distance_scale", 0.0, 0.5)? {
                settings.outline_distance_scale = v;
            }
            if let Some(val) = args.get("band_thresholds").filter(|v| !v.is_null()) {
                let arr = val.as_array().ok_or_else(|| {
                    AiError::InvalidArguments(
                        "'band_thresholds' must be [low, high] in 0.0..=1.0".into(),
                    )
                })?;
                if arr.len() != 2 {
                    return Err(AiError::InvalidArguments(
                        "'band_thresholds' must have 2 numbers [low, high]".into(),
                    ));
                }
                let lo = arr[0].as_f64().ok_or_else(|| {
                    AiError::InvalidArguments("'band_thresholds[0]' must be a finite number".into())
                })? as f32;
                let hi = arr[1].as_f64().ok_or_else(|| {
                    AiError::InvalidArguments("'band_thresholds[1]' must be a finite number".into())
                })? as f32;
                if !lo.is_finite()
                    || !hi.is_finite()
                    || !(0.0..=1.0).contains(&lo)
                    || !(0.0..=1.0).contains(&hi)
                    || lo > hi
                {
                    return Err(AiError::InvalidArguments(
                        "'band_thresholds' must be ascending finite numbers [low, high] in 0.0..=1.0"
                            .into(),
                    ));
                }
                settings.band_thresholds = [lo, hi];
            }
            if let Some(col) = read_opt_rgb(args, "ink_color", 0.0, 1.0)? {
                settings.ink_color = col;
            }
            history.execute(scene, Command::SetSumieSettings(settings))?;
            Ok(json!({
                "ok": true,
                "sumie": scene.sumie
            }))
        }
        "scene_scatter" => {
            let node_id = match args.get("node_id") {
                None | Some(Value::Null) => scene
                    .active_lowpoly_node()
                    .or(scene.selected_node)
                    .ok_or_else(|| AiError::InvalidArguments("no source node found".into()))?,
                Some(v) => NodeId(v.as_u64().ok_or_else(|| {
                    AiError::InvalidArguments("'node_id' must be a non-negative integer".into())
                })?),
            };
            let source_node = scene
                .nodes
                .get(&node_id)
                .ok_or_else(|| AiError::InvalidArguments(format!("node {} not found", node_id.0)))?
                .clone();

            let count = args
                .get("count")
                .and_then(Value::as_u64)
                .ok_or_else(|| AiError::InvalidArguments("missing integer 'count'".into()))?
                as usize;
            if !(1..=tessel_core::MAX_SCATTER_COUNT).contains(&count) {
                return Err(AiError::InvalidArguments(format!(
                    "'count' must be in 1..={}",
                    tessel_core::MAX_SCATTER_COUNT
                )));
            }

            let has_curve = args.get("curve_points").is_some_and(|v| !v.is_null());
            let has_area = args.get("area_min").is_some_and(|v| !v.is_null())
                || args.get("area_max").is_some_and(|v| !v.is_null());
            let has_radius = args.get("radius").is_some_and(|v| !v.is_null());
            if usize::from(has_curve) + usize::from(has_area) + usize::from(has_radius) > 1 {
                return Err(AiError::InvalidArguments(
                    "specify only one scatter region: 'radius', 'area_min'+'area_max', or 'curve_points'"
                        .into(),
                ));
            }

            let region = if has_curve {
                let arr = args
                    .get("curve_points")
                    .and_then(Value::as_array)
                    .ok_or_else(|| {
                        AiError::InvalidArguments(
                            "'curve_points' must be an array of [x, y, z]".into(),
                        )
                    })?;
                if arr.len() < 2 || arr.len() > 256 {
                    return Err(AiError::InvalidArguments(
                        "'curve_points' must contain 2..=256 points".into(),
                    ));
                }
                let mut points = Vec::with_capacity(arr.len());
                for (i, item) in arr.iter().enumerate() {
                    let pt = item.as_array().ok_or_else(|| {
                        AiError::InvalidArguments(format!("'curve_points[{i}]' must be [x, y, z]"))
                    })?;
                    if pt.len() != 3 {
                        return Err(AiError::InvalidArguments(format!(
                            "'curve_points[{i}]' must have 3 numbers"
                        )));
                    }
                    let x = pt[0].as_f64().ok_or_else(|| {
                        AiError::InvalidArguments(format!(
                            "'curve_points[{i}][0]' must be a number"
                        ))
                    })? as f32;
                    let y = pt[1].as_f64().ok_or_else(|| {
                        AiError::InvalidArguments(format!(
                            "'curve_points[{i}][1]' must be a number"
                        ))
                    })? as f32;
                    let z = pt[2].as_f64().ok_or_else(|| {
                        AiError::InvalidArguments(format!(
                            "'curve_points[{i}][2]' must be a number"
                        ))
                    })? as f32;
                    let v = glam::Vec3::new(x, y, z);
                    if !v.is_finite() {
                        return Err(AiError::InvalidArguments(format!(
                            "'curve_points[{i}]' must be finite"
                        )));
                    }
                    points.push(v);
                }
                let width = parse_opt_f32_finite(args, "curve_width", 0.0)?;
                if width < 0.0 {
                    return Err(AiError::InvalidArguments(
                        "'curve_width' must be >= 0.0".into(),
                    ));
                }
                tessel_core::ScatterRegion::Curve { points, width }
            } else if has_area {
                let min = parse_opt_vec3(args, "area_min")?.ok_or_else(|| {
                    AiError::InvalidArguments(
                        "both 'area_min' and 'area_max' are required for box area scatter".into(),
                    )
                })?;
                let max = parse_opt_vec3(args, "area_max")?.ok_or_else(|| {
                    AiError::InvalidArguments(
                        "both 'area_min' and 'area_max' are required for box area scatter".into(),
                    )
                })?;
                if min.x > max.x || min.y > max.y || min.z > max.z {
                    return Err(AiError::InvalidArguments(
                        "'area_min' components must be <= 'area_max'".into(),
                    ));
                }
                tessel_core::ScatterRegion::BoxArea { min, max }
            } else {
                let radius = args.get("radius").and_then(Value::as_f64).ok_or_else(|| {
                    AiError::InvalidArguments(
                        "missing 'radius' (or provide 'area_min'+'area_max' or 'curve_points')"
                            .into(),
                    )
                })? as f32;
                if !radius.is_finite() || radius <= 1e-5 {
                    return Err(AiError::InvalidArguments(
                        "'radius' must be finite and > 0".into(),
                    ));
                }
                let center = parse_opt_vec3(args, "center")?.unwrap_or(glam::Vec3::ZERO);
                tessel_core::ScatterRegion::Disc { center, radius }
            };

            let min_spacing = parse_opt_f32_finite(args, "min_spacing", 0.0)?;
            if min_spacing < 0.0 {
                return Err(AiError::InvalidArguments(
                    "'min_spacing' must be >= 0.0".into(),
                ));
            }
            let random_rotation = parse_opt_bool_default(args, "random_rotation", true)?;
            let rotation_jitter_deg =
                parse_opt_vec3(args, "rotation_jitter_deg")?.unwrap_or(glam::Vec3::ZERO);
            if rotation_jitter_deg.x < 0.0
                || rotation_jitter_deg.y < 0.0
                || rotation_jitter_deg.z < 0.0
            {
                return Err(AiError::InvalidArguments(
                    "'rotation_jitter_deg' components must be >= 0.0".into(),
                ));
            }
            let scale_jitter = parse_opt_f32_finite(args, "scale_jitter", 0.0)?;
            if !(0.0..=0.95).contains(&scale_jitter) {
                return Err(AiError::InvalidArguments(
                    "'scale_jitter' must be in 0.0..=0.95".into(),
                ));
            }
            let seed = match args.get("seed") {
                None | Some(Value::Null) => 42u64,
                Some(v) => v.as_u64().ok_or_else(|| {
                    AiError::InvalidArguments("'seed' must be a non-negative integer".into())
                })?,
            };
            let snap_to_surface = parse_opt_bool_default(args, "snap_to_surface", false)?;
            let surface_node_id = match args.get("surface_node_id") {
                None | Some(Value::Null) => None,
                Some(v) => Some(NodeId(v.as_u64().ok_or_else(|| {
                    AiError::InvalidArguments("'surface_node_id' must be an integer".into())
                })?)),
            };
            let align_to_normal = parse_opt_bool_default(args, "align_to_normal", false)?;

            let default_mode = if scene.lowpoly_meshes.contains_key(&node_id) {
                "instances"
            } else {
                "nodes"
            };
            let mode = args
                .get("mode")
                .and_then(Value::as_str)
                .unwrap_or(default_mode);
            if !matches!(mode, "instances" | "nodes") {
                return Err(AiError::InvalidArguments(format!(
                    "unsupported 'mode' '{mode}'; expected 'instances' or 'nodes'"
                )));
            }
            if mode == "instances" && !scene.lowpoly_meshes.contains_key(&node_id) {
                return Err(AiError::InvalidArguments(
                    "'instances' mode requires a LowPolyMesh source node; use mode='nodes' for other node kinds"
                        .into(),
                ));
            }

            let color_tint_jitter =
                read_opt_bounded_f32(args, "color_tint_jitter", 0.0, 1.0)?.unwrap_or(0.0);
            let params = tessel_core::ScatterParams {
                region,
                count,
                min_spacing,
                random_rotation,
                rotation_jitter_deg,
                scale_jitter,
                seed,
                snap_to_surface,
                surface_node_id,
                align_to_normal,
                color_tint_jitter,
            };
            let scatter = tessel_core::generate_scatter_transforms(scene, node_id, &params)?;
            if scatter.transforms.is_empty() {
                return Err(AiError::InvalidArguments(
                    "scatter placed 0 copies (check min_spacing, region size, or snap_to_surface)"
                        .into(),
                ));
            }

            // Convert world-space scatter transforms to the source node's parent space.
            let parent_inv = match source_node.parent {
                Some(pid) => {
                    let wt = scene.cached_world_matrices();
                    if let Some(pmat) = wt.get(pid).filter(|m| m.determinant().abs() > 1e-8) {
                        pmat.inverse()
                    } else {
                        glam::Mat4::IDENTITY
                    }
                }
                None => glam::Mat4::IDENTITY,
            };
            let local_transforms: Vec<tessel_core::Transform> = scatter
                .transforms
                .iter()
                .map(|tr| {
                    if source_node.parent.is_none() {
                        *tr
                    } else {
                        let wmat = glam::Mat4::from_scale_rotation_translation(
                            tr.scale,
                            tessel_core::safe_quat_normalize(tr.rotation),
                            tr.translation,
                        );
                        let (scale, rot, translation) =
                            tessel_core::safe_decompose_trs(parent_inv * wmat);
                        tessel_core::Transform {
                            translation,
                            rotation: tessel_core::safe_quat_normalize(rot),
                            scale,
                        }
                    }
                })
                .collect();

            let placed_count = local_transforms.len();
            if mode == "instances" {
                let base_tr = local_transforms[0];
                let base_mat = glam::Mat4::from_scale_rotation_translation(
                    base_tr.scale,
                    tessel_core::safe_quat_normalize(base_tr.rotation),
                    base_tr.translation,
                );
                let rel_instances = tessel_core::compute_relative_instance_transforms(
                    base_mat,
                    &local_transforms[1..],
                )?;
                let extra = rel_instances.len();
                let mut tx_cmds = vec![
                    Command::SetNodeTransform {
                        node_id,
                        transform: base_tr,
                    },
                    Command::SetMeshInstances {
                        node_id,
                        transforms: rel_instances,
                    },
                ];
                if color_tint_jitter > 1e-4 && scatter.color_tints.len() > 1 {
                    tx_cmds.push(Command::SetMeshInstanceTints {
                        node_id,
                        tints: scatter.color_tints[1..].to_vec(),
                    });
                }
                history.execute(scene, Command::Transaction(tx_cmds))?;
                Ok(json!({
                    "ok": true,
                    "node_id": node_id.0,
                    "mode": "instances",
                    "requested_count": scatter.requested_count,
                    "placed_count": placed_count,
                    "extra_instances": extra,
                    "attempts": scatter.attempts,
                    "seed": seed
                }))
            } else {
                let prefix = args
                    .get("name_prefix")
                    .and_then(Value::as_str)
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(&source_node.name);
                let start_id = scene.next_node_id();
                let mut cmds = Vec::with_capacity(placed_count * 2);
                let mut created_ids = Vec::with_capacity(placed_count);
                for (i, tr) in local_transforms.into_iter().enumerate() {
                    let predicted = NodeId(start_id + i as u64);
                    cmds.push(Command::DuplicateNode {
                        node_id,
                        name: Some(format!("{prefix}_{}", i + 1)),
                    });
                    cmds.push(Command::SetNodeTransform {
                        node_id: predicted,
                        transform: tr,
                    });
                    created_ids.push(predicted.0);
                }
                history.execute(scene, Command::Transaction(cmds))?;
                Ok(json!({
                    "ok": true,
                    "source_node_id": node_id.0,
                    "mode": "nodes",
                    "requested_count": scatter.requested_count,
                    "placed_count": placed_count,
                    "created_node_ids": created_ids,
                    "attempts": scatter.attempts,
                    "seed": seed
                }))
            }
        }
        "scene_create_studio_group" => {
            if !scene.is_studio_workspace() {
                return Err(tessel_core::CoreError::StudioHierarchyViolation(
                    "scene_create_studio_group is only allowed in a TesselStudio workspace; initialize with project_new(workspace_kind='tesselstudio') first".into(),
                )
                .into());
            }
            let main_group_name = parse_opt_str(args, "main_group_name")?
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    AiError::InvalidArguments("missing non-empty 'main_group_name'".into())
                })?;
            let child_group_name = parse_opt_str(args, "child_group_name")?
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or_else(|| {
                    AiError::InvalidArguments("missing non-empty 'child_group_name'".into())
                })?;
            let raw_tf = parse_opt_str(args, "type_file")?
                .ok_or_else(|| AiError::InvalidArguments("missing 'type_file'".into()))?;
            let type_file = tessel_core::GroupTypeFile::parse(raw_tf)?;

            let zone_id = parse_opt_str(args, "zone_id")?.map(|s| s.trim().to_string());
            let occluder_role = match parse_opt_str(args, "occluder_role")? {
                None => None,
                Some(raw) => Some(match raw.trim().to_ascii_lowercase().as_str() {
                    "occluder" => tessel_core::OccluderRole::Occluder,
                    "transparent_divider" => tessel_core::OccluderRole::TransparentDivider,
                    "occludee" => tessel_core::OccluderRole::Occludee,
                    "ignore_occlusion" => tessel_core::OccluderRole::IgnoreOcclusion,
                    other => {
                        return Err(AiError::InvalidArguments(format!(
                            "unknown occluder_role '{other}'; expected occluder|transparent_divider|occludee|ignore_occlusion"
                        )));
                    }
                }),
            };
            let collision_profile = match parse_opt_str(args, "collision_profile")? {
                None => None,
                Some(raw) => Some(match raw.trim().to_ascii_lowercase().as_str() {
                    "none" => tessel_core::CollisionProfile::None,
                    "static_trimesh" => tessel_core::CollisionProfile::StaticTrimesh,
                    "convex_or_box" => tessel_core::CollisionProfile::ConvexOrBox,
                    other => {
                        return Err(AiError::InvalidArguments(format!(
                            "unknown collision_profile '{other}'; expected none|static_trimesh|convex_or_box"
                        )));
                    }
                }),
            };

            let main_gp = tessel_core::GroupPath::studio_group(main_group_name)?;
            let child_gp = main_gp.join(child_group_name)?;
            if scene.render_refs.contains_key(&child_gp) {
                return Err(tessel_core::CoreError::StudioHierarchyViolation(format!(
                    "studio child group '{}' already exists",
                    child_gp.as_str()
                ))
                .into());
            }

            let created_main_group = !scene.render_refs.contains_key(&main_gp);
            let expected_child_node_id = NodeId(if created_main_group {
                scene.next_node_id().saturating_add(1)
            } else {
                scene.next_node_id()
            });
            let mut cmds = if created_main_group {
                tessel_core::build_studio_group_init_commands(
                    main_group_name,
                    Some(child_group_name),
                    type_file,
                )?
            } else {
                vec![Command::CreateStudioGroup {
                    group_path: child_gp.clone(),
                    name: child_group_name.to_string(),
                    type_file,
                    transform: tessel_core::Transform::default(),
                }]
            };

            if zone_id.is_some() || occluder_role.is_some() || collision_profile.is_some() {
                let mut entry = tessel_core::RenderRefEntry::new(child_gp.clone(), type_file);
                entry.root_node_id = Some(expected_child_node_id);
                entry.member_node_ids.insert(expected_child_node_id);
                if let Some(z) = zone_id {
                    entry.zone_id = z;
                }
                if let Some(r) = occluder_role {
                    entry.occluder_role = r;
                }
                if let Some(c) = collision_profile {
                    entry.collision_profile = c;
                }
                entry.dirty = true;
                cmds.push(Command::UpsertRenderRef(entry));
            }
            history.execute(scene, Command::Transaction(cmds))?;

            let main_root_id = scene
                .render_refs
                .get(&main_gp)
                .and_then(|e| e.root_node_id)
                .map(|id| id.0);
            let child_root_id = scene
                .render_refs
                .get(&child_gp)
                .and_then(|e| e.root_node_id)
                .map(|id| id.0);
            Ok(json!({
                "ok": true,
                "created_main_group": created_main_group,
                "main_group_path": main_gp.as_str(),
                "child_group_path": child_gp.as_str(),
                "main_group_node_id": main_root_id,
                "child_group_node_id": child_root_id,
                "type_file": type_file.as_str(),
                "max_triangles_per_mesh": type_file.max_triangles_per_mesh()
            }))
        }
        "scene_set_group_type_file" => {
            let raw_tf = parse_opt_str(args, "type_file")?
                .ok_or_else(|| AiError::InvalidArguments("missing 'type_file'".into()))?;
            let target_type_file = tessel_core::GroupTypeFile::parse(raw_tf)?;

            let group_path = match parse_opt_str(args, "group_path")? {
                Some(raw) => tessel_core::GroupPath::new(raw.trim())?,
                None if scene.is_studio_workspace() => scene
                    .selected_node
                    .and_then(|nid| {
                        tessel_core::resolve_studio_child_group_for_node(scene, nid)
                            .or_else(|| scene.group_path_for_node(nid).cloned())
                    })
                    .ok_or_else(|| {
                        AiError::InvalidArguments(
                            "'group_path' is required in TesselStudio when no studio group or member node is selected".into(),
                        )
                    })?,
                None => tessel_core::GroupPath::single_asset_root(),
            };

            if !scene.is_studio_workspace()
                && group_path == tessel_core::GroupPath::single_asset_root()
            {
                tessel_core::validate_type_file_for_mode(scene.active_mode, target_type_file)?;
            }
            tessel_core::validate_group_type_file_transition(scene, &group_path, target_type_file)?;

            let mut entry =
                scene.render_refs.get(&group_path).cloned().ok_or_else(|| {
                    tessel_core::CoreError::RenderRefNotFound(group_path.to_string())
                })?;
            let previous_type_file = entry.type_file;
            entry.type_file = target_type_file;
            entry.dirty = true;
            history.execute(scene, Command::UpsertRenderRef(entry))?;

            Ok(json!({
                "ok": true,
                "group_path": group_path.as_str(),
                "previous_type_file": previous_type_file.as_str(),
                "type_file": target_type_file.as_str(),
                "max_triangles_per_mesh": target_type_file.max_triangles_per_mesh()
            }))
        }
        "scene_add_reference_plane" => execute_scene_add_reference_plane(
            args,
            scene,
            history,
            allowed_export_dir,
            active_workspace,
        ),
        other => Err(AiError::UnknownTool(other.to_string())),
    }
}

fn execute_scene_add_reference_plane(
    args: &Value,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    allowed_export_dir: &Path,
    active_workspace: Option<&tessel_io::WorkspaceEntry>,
) -> Result<Value, AiError> {
    let raw_name = parse_opt_str(args, "name")?
        .ok_or_else(|| AiError::InvalidArguments("missing string 'name'".into()))?;
    let name = raw_name.trim().to_string();
    if name.is_empty() {
        return Err(AiError::InvalidArguments("'name' cannot be empty".into()));
    }

    let raw_path = parse_opt_str(args, "path")?
        .ok_or_else(|| AiError::InvalidArguments("missing string 'path'".into()))?;
    if raw_path.trim().is_empty() {
        return Err(AiError::InvalidArguments("'path' cannot be empty".into()));
    }

    let is_ws = active_workspace.is_some();
    let resolved = tessel_io::resolve_sandbox_file_path(allowed_export_dir, raw_path, is_ws)?;
    let ext = resolved
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)
        .unwrap_or_default();
    if !matches!(
        ext.as_str(),
        "png" | "jpg" | "jpeg" | "webp" | "tga" | "tif" | "tiff" | "exr"
    ) {
        return Err(AiError::InvalidArguments(
            "'path' must have a supported image extension (.png, .jpg, .jpeg, .webp, .tga, .tif, .tiff, .exr)".into(),
        ));
    }

    let meta = std::fs::symlink_metadata(&resolved).map_err(|_| {
        AiError::InvalidArguments(format!("reference image file not found: '{raw_path}'"))
    })?;
    if meta.file_type().is_symlink() {
        return Err(if is_ws {
            tessel_io::IoError::WorkspaceAccessDenied(
                "reference image path must not be a symlink".into(),
            )
            .into()
        } else {
            tessel_io::IoError::ExportPathDenied(
                "reference image path must not be a symlink".into(),
            )
            .into()
        });
    }
    if !meta.file_type().is_file() {
        return Err(AiError::InvalidArguments(
            "reference image 'path' must be a regular file".into(),
        ));
    }

    let canon_root = std::fs::canonicalize(allowed_export_dir).map_err(|_| {
        if is_ws {
            AiError::Io(tessel_io::IoError::WorkspaceAccessDenied(
                "workspace root directory cannot be canonicalized".into(),
            ))
        } else {
            AiError::Io(tessel_io::IoError::ExportPathDenied(
                "export root directory cannot be canonicalized".into(),
            ))
        }
    })?;
    let canon_file = std::fs::canonicalize(&resolved).map_err(|_| {
        AiError::InvalidArguments(format!(
            "reference image file cannot be canonicalized: '{raw_path}'"
        ))
    })?;
    if !canon_file.starts_with(&canon_root) {
        return Err(if is_ws {
            tessel_io::IoError::WorkspaceAccessDenied(
                "reference image path escapes workspace directory".into(),
            )
            .into()
        } else {
            tessel_io::IoError::ExportPathDenied(
                "reference image path escapes export directory".into(),
            )
            .into()
        });
    }

    let position = parse_opt_vec3(args, "position")?.map_or([0.0, 0.0, 0.0], |v| v.to_array());

    let size_arr = args.get("size").and_then(Value::as_array).ok_or_else(|| {
        AiError::InvalidArguments("missing array 'size' ([width, height])".into())
    })?;
    if size_arr.len() != 2 {
        return Err(AiError::InvalidArguments(
            "'size' must have exactly 2 positive finite numbers [width, height]".into(),
        ));
    }
    let mut size = [0.0f32; 2];
    for (i, item) in size_arr.iter().enumerate() {
        let v = item
            .as_f64()
            .ok_or_else(|| AiError::InvalidArguments(format!("'size[{i}]' must be a number")))?
            as f32;
        if !v.is_finite() || v <= 0.0 {
            return Err(AiError::InvalidArguments(format!(
                "'size[{i}]' must be finite and > 0.0"
            )));
        }
        size[i] = v;
    }

    let opacity = read_opt_bounded_f32(args, "opacity", 0.0, 1.0)?.unwrap_or(0.5);

    let rel_path = canon_file.strip_prefix(&canon_root).map_err(|_| {
        AiError::InvalidArguments("reference image path escapes sandbox root".into())
    })?;
    let mut rel_parts = Vec::new();
    for comp in rel_path.components() {
        match comp {
            std::path::Component::Normal(seg) => {
                rel_parts.push(seg.to_string_lossy().into_owned());
            }
            _ => {
                return Err(AiError::InvalidArguments(
                    "reference image path must be a normalized relative path".into(),
                ));
            }
        }
    }
    if rel_parts.is_empty() {
        return Err(AiError::InvalidArguments(
            "reference image path must point to a file".into(),
        ));
    }
    let normalized_rel = rel_parts.join("/");

    let plane = tessel_core::ReferenceImagePlane {
        name: name.clone(),
        path: normalized_rel.clone(),
        position,
        size,
        opacity,
    };
    history.execute(scene, Command::AddReferenceImagePlane { plane })?;

    Ok(json!({
        "ok": true,
        "index": scene.reference_planes.len().saturating_sub(1),
        "reference_plane_count": scene.reference_planes.len(),
        "name": name,
        "path": normalized_rel,
        "position": position,
        "size": size,
        "opacity": opacity
    }))
}

pub(super) fn read_opt_bounded_f32(
    args: &Value,
    key: &str,
    min: f32,
    max: f32,
) -> Result<Option<f32>, AiError> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(None),
        Some(v) => {
            let n = v.as_f64().ok_or_else(|| {
                AiError::InvalidArguments(format!("'{key}' must be a finite number"))
            })? as f32;
            if !n.is_finite() || !(min..=max).contains(&n) {
                return Err(AiError::InvalidArguments(format!(
                    "'{key}' must be a finite number in {min}..={max}"
                )));
            }
            Ok(Some(n))
        }
    }
}

pub(super) fn read_opt_rgb(
    args: &Value,
    key: &str,
    min: f32,
    max: f32,
) -> Result<Option<[f32; 3]>, AiError> {
    let Some(val) = args.get(key).filter(|v| !v.is_null()) else {
        return Ok(None);
    };
    let arr = val.as_array().ok_or_else(|| {
        AiError::InvalidArguments(format!("'{key}' must be [r, g, b] in {min}..={max}"))
    })?;
    if arr.len() != 3 {
        return Err(AiError::InvalidArguments(format!(
            "'{key}' must have 3 numbers [r, g, b]"
        )));
    }
    let mut col = [0.0f32; 3];
    for (i, item) in arr.iter().enumerate() {
        let c = item.as_f64().ok_or_else(|| {
            AiError::InvalidArguments(format!("'{key}' entries must be finite numbers"))
        })? as f32;
        if !c.is_finite() || !(min..=max).contains(&c) {
            return Err(AiError::InvalidArguments(format!(
                "'{key}' entries must be in {min}..={max}"
            )));
        }
        col[i] = c;
    }
    Ok(Some(col))
}

fn total_scene_triangles(scene: &SceneState) -> usize {
    scene
        .lowpoly_meshes
        .values()
        .map(|m| m.triangle_count())
        .sum()
}

const MAX_BATCH_WARNINGS: usize = 32;
const SCENE_WARN_EXTENT_METERS: f32 = 500.0;
const MAX_ZFIGHT_NODES: usize = 256;
const COPLANAR_EPS: f32 = 1e-3;
const OVERLAP_EPS: f32 = 1e-3;

/// Scans only `touched_nodes` (plus pairwise overlap within touched nodes) for lightweight
/// geometric hazards after a paginated `tessel_change`, avoiding O(N^2) full-scene scans (`F1`).
pub(super) fn collect_scoped_batch_warnings(
    scene: &SceneState,
    touched_nodes: &std::collections::BTreeSet<NodeId>,
) -> Vec<Value> {
    if touched_nodes.is_empty() {
        return Vec::new();
    }
    const MAX_WARNINGS: usize = MAX_BATCH_WARNINGS;

    let table = scene.cached_world_matrices();
    let mut warnings = Vec::new();
    let mut visible_bounds: Vec<(NodeId, &str, glam::Vec3, glam::Vec3)> = Vec::new();

    for &id in touched_nodes {
        if warnings.len() >= MAX_WARNINGS {
            return warnings;
        }
        let Some(node) = scene.nodes.get(&id) else {
            continue;
        };
        let s = node.transform.scale;
        if s.x < 0.0 || s.y < 0.0 || s.z < 0.0 {
            warnings.push(json!({
                "code": "negative_scale",
                "node_id": id.0,
                "name": node.name,
                "scale": s.to_array(),
                "message": "node has negative scale which can invert face normals or winding"
            }));
            if warnings.len() >= MAX_WARNINGS {
                return warnings;
            }
        }

        let wb = scene.node_world_bounds_with_table(id, table);
        let max_abs = if let Some((wmin, wmax)) = wb {
            wmin.abs().max(wmax.abs()).max_element()
        } else {
            table
                .matrix_or_identity(id)
                .transform_point3(glam::Vec3::ZERO)
                .abs()
                .max_element()
        };
        if !max_abs.is_finite() || max_abs > SCENE_WARN_EXTENT_METERS {
            let mut w = json!({
                "code": "out_of_bounds",
                "node_id": id.0,
                "name": node.name,
                "max_extent": if max_abs.is_finite() { json!(max_abs) } else { Value::Null },
                "message": format!("node extends beyond recommended ±{SCENE_WARN_EXTENT_METERS}m scene bounds")
            });
            if let Some((wmin, wmax)) = wb {
                w["world_bounds"] = json!({ "min": wmin.to_array(), "max": wmax.to_array() });
            }
            warnings.push(w);
            if warnings.len() >= MAX_WARNINGS {
                return warnings;
            }
        }

        if tessel_core::is_node_effectively_visible(scene, id)
            && matches!(
                node.kind,
                tessel_core::NodeKind::LowPolyMesh | tessel_core::NodeKind::VoxelVolume
            )
            && visible_bounds.len() < MAX_ZFIGHT_NODES
        {
            if let Some((wmin, wmax)) = wb {
                visible_bounds.push((id, node.name.as_str(), wmin, wmax));
            }
        }
    }

    for i in 0..visible_bounds.len() {
        let (id_a, name_a, a_min, a_max) = visible_bounds[i];
        for &(id_b, name_b, b_min, b_max) in &visible_bounds[(i + 1)..] {
            if warnings.len() >= MAX_WARNINGS {
                return warnings;
            }
            if has_coplanar_z_fighting(a_min, a_max, b_min, b_max, COPLANAR_EPS, OVERLAP_EPS) {
                warnings.push(json!({
                    "code": "z_fighting",
                    "node_ids": [id_a.0, id_b.0],
                    "names": [name_a, name_b],
                    "message": "nodes share coplanar overlapping bounds that may cause z-fighting"
                }));
            }
        }
    }

    warnings
}

/// Scans the scene for lightweight geometric hazards after a `scene_batch`:
/// - `negative_scale`: any node with negative scale component
/// - `out_of_bounds`: any node extending beyond `±500m` recommended scene extent
/// - `z_fighting`: pairs of visible 3D nodes sharing a coplanar overlapping boundary plane
fn collect_scene_batch_warnings(scene: &SceneState) -> Vec<Value> {
    const MAX_WARNINGS: usize = MAX_BATCH_WARNINGS;

    let mut warnings = Vec::new();
    let mut visible_bounds: Vec<(NodeId, &str, glam::Vec3, glam::Vec3)> = Vec::new();

    for (&id, node) in &scene.nodes {
        if warnings.len() >= MAX_WARNINGS {
            return warnings;
        }
        let s = node.transform.scale;
        if s.x < 0.0 || s.y < 0.0 || s.z < 0.0 {
            warnings.push(json!({
                "code": "negative_scale",
                "node_id": id.0,
                "name": node.name,
                "scale": s.to_array(),
                "message": "node has negative scale which can invert face normals or winding"
            }));
            if warnings.len() >= MAX_WARNINGS {
                return warnings;
            }
        }

        let wb = scene.node_world_bounds(id);
        let max_abs = if let Some((wmin, wmax)) = wb {
            wmin.abs().max(wmax.abs()).max_element()
        } else {
            scene
                .node_world_matrix(id)
                .transform_point3(glam::Vec3::ZERO)
                .abs()
                .max_element()
        };
        if !max_abs.is_finite() || max_abs > SCENE_WARN_EXTENT_METERS {
            let mut w = json!({
                "code": "out_of_bounds",
                "node_id": id.0,
                "name": node.name,
                "max_extent": if max_abs.is_finite() { json!(max_abs) } else { Value::Null },
                "message": format!("node extends beyond recommended ±{SCENE_WARN_EXTENT_METERS}m scene bounds")
            });
            if let Some((wmin, wmax)) = wb {
                w["world_bounds"] = json!({ "min": wmin.to_array(), "max": wmax.to_array() });
            }
            warnings.push(w);
            if warnings.len() >= MAX_WARNINGS {
                return warnings;
            }
        }

        if tessel_core::is_node_effectively_visible(scene, id)
            && matches!(
                node.kind,
                tessel_core::NodeKind::LowPolyMesh | tessel_core::NodeKind::VoxelVolume
            )
            && visible_bounds.len() < MAX_ZFIGHT_NODES
        {
            if let Some((wmin, wmax)) = wb {
                visible_bounds.push((id, node.name.as_str(), wmin, wmax));
            }
        }
    }

    for i in 0..visible_bounds.len() {
        let (id_a, name_a, a_min, a_max) = visible_bounds[i];
        for &(id_b, name_b, b_min, b_max) in &visible_bounds[(i + 1)..] {
            if warnings.len() >= MAX_WARNINGS {
                return warnings;
            }
            if has_coplanar_z_fighting(a_min, a_max, b_min, b_max, COPLANAR_EPS, OVERLAP_EPS) {
                warnings.push(json!({
                    "code": "z_fighting",
                    "node_ids": [id_a.0, id_b.0],
                    "names": [name_a, name_b],
                    "message": "nodes share coplanar overlapping bounds that may cause z-fighting"
                }));
            }
        }
    }

    warnings
}

fn has_coplanar_z_fighting(
    a_min: glam::Vec3,
    a_max: glam::Vec3,
    b_min: glam::Vec3,
    b_max: glam::Vec3,
    coplanar_eps: f32,
    overlap_eps: f32,
) -> bool {
    let a_min_arr = a_min.to_array();
    let a_max_arr = a_max.to_array();
    let b_min_arr = b_min.to_array();
    let b_max_arr = b_max.to_array();

    for axis in 0..3 {
        let same_min = (a_min_arr[axis] - b_min_arr[axis]).abs() <= coplanar_eps;
        let same_max = (a_max_arr[axis] - b_max_arr[axis]).abs() <= coplanar_eps;
        if !same_min && !same_max {
            continue;
        }
        // Require positive overlap on the other two axes so adjacent non-overlapping objects
        // (e.g. floor tiles side-by-side at y=0) do not trigger false positives.
        let mut other_overlap = true;
        for other in 0..3 {
            if other == axis {
                continue;
            }
            let overlap =
                a_max_arr[other].min(b_max_arr[other]) - a_min_arr[other].max(b_min_arr[other]);
            if overlap <= overlap_eps {
                other_overlap = false;
                break;
            }
        }
        if other_overlap {
            return true;
        }
    }
    false
}

/// Applies shared viewport background & sky arguments for both `scene_set_environment`
/// and `viewport_set_background` (`B2`).
fn apply_environment_background_args(
    args: &Value,
    env: &mut tessel_core::EnvironmentSettings,
    mode_key: &str,
    color_key: &str,
    secondary_color_key: &str,
    update_studio_grid_and_shadow: bool,
) -> Result<(), AiError> {
    if let Some(val) = args.get("preset").filter(|v| !v.is_null()) {
        let p = val
            .as_str()
            .ok_or_else(|| AiError::InvalidArguments("'preset' must be a string".into()))?;
        let preset_env = match p {
            "dark_studio" => tessel_core::EnvironmentSettings::dark_studio(),
            "slate" => {
                let mut slate = tessel_core::EnvironmentSettings::dark_studio();
                slate.background_color = [0.11, 0.13, 0.17];
                slate.background_secondary_color = [0.18, 0.21, 0.27];
                slate
            }
            "neutral_gray" => tessel_core::EnvironmentSettings::neutral_gray(),
            "washi_paper" => tessel_core::EnvironmentSettings::washi_paper(),
            other => {
                return Err(AiError::InvalidArguments(format!(
                    "unsupported environment preset '{other}'; use dark_studio|slate|neutral_gray|washi_paper"
                )));
            }
        };
        env.background_color = preset_env.background_color;
        env.background_secondary_color = preset_env.background_secondary_color;
        env.sky_preset = preset_env.sky_preset;
        env.sky_horizon_color = preset_env.sky_horizon_color;
        env.sky_zenith_color = preset_env.sky_zenith_color;
        env.sky_sun_glow = preset_env.sky_sun_glow;
        env.ibl_intensity = preset_env.ibl_intensity;
        env.hemisphere_sky_color = preset_env.hemisphere_sky_color;
        env.hemisphere_ground_color = preset_env.hemisphere_ground_color;
        env.hemisphere_intensity = preset_env.hemisphere_intensity;
        if env.background_mode == tessel_core::ViewportBackgroundMode::Sky {
            env.background_mode = tessel_core::ViewportBackgroundMode::Solid;
        }
        if update_studio_grid_and_shadow {
            env.grid_color = preset_env.grid_color;
            env.grid_opacity = preset_env.grid_opacity;
            env.ground_shadow_opacity = preset_env.ground_shadow_opacity;
            env.pedestal_color = preset_env.pedestal_color;
        }
    }

    let explicit_sky_preset = if let Some(val) = args.get("sky_preset").filter(|v| !v.is_null()) {
        let preset = parse_sky_preset_value(val)?;
        env.apply_sky_preset(preset);
        Some(preset)
    } else {
        None
    };

    if let Some(val) = args.get(mode_key).filter(|v| !v.is_null()) {
        let raw = val
            .as_str()
            .ok_or_else(|| AiError::InvalidArguments(format!("'{mode_key}' must be a string")))?;
        let mode = match raw {
            "solid" => tessel_core::ViewportBackgroundMode::Solid,
            "gradient" => tessel_core::ViewportBackgroundMode::Gradient,
            "checkerboard" => tessel_core::ViewportBackgroundMode::Checkerboard,
            "sky" => tessel_core::ViewportBackgroundMode::Sky,
            other => {
                return Err(AiError::InvalidArguments(format!(
                    "unsupported {mode_key} '{other}'; use solid|gradient|checkerboard|sky"
                )));
            }
        };
        env.background_mode = mode;
        if mode == tessel_core::ViewportBackgroundMode::Sky
            && explicit_sky_preset.is_none()
            && env.sky_preset != tessel_core::SkyPreset::Custom
        {
            env.apply_sky_preset(env.sky_preset);
        }
    }

    if let Some(rgb) = read_opt_rgb(args, color_key, 0.0, 1.0)? {
        env.background_color = rgb;
    }
    if let Some(rgb) = read_opt_rgb(args, secondary_color_key, 0.0, 1.0)? {
        env.background_secondary_color = rgb;
    }
    let _ = apply_sky_color_and_glow_overrides(args, env)?;
    Ok(())
}

fn parse_sky_preset_value(val: &Value) -> Result<tessel_core::SkyPreset, AiError> {
    let raw = val
        .as_str()
        .ok_or_else(|| AiError::InvalidArguments("'sky_preset' must be a string".into()))?;
    match raw {
        "morning" => Ok(tessel_core::SkyPreset::Morning),
        "daylight" => Ok(tessel_core::SkyPreset::Daylight),
        "afternoon" => Ok(tessel_core::SkyPreset::Afternoon),
        "sunset" => Ok(tessel_core::SkyPreset::Sunset),
        "night" => Ok(tessel_core::SkyPreset::Night),
        "custom" => Ok(tessel_core::SkyPreset::Custom),
        other => Err(AiError::InvalidArguments(format!(
            "unsupported sky_preset '{other}'; use morning|daylight|afternoon|sunset|night|custom"
        ))),
    }
}

fn apply_sky_color_and_glow_overrides(
    args: &Value,
    env: &mut tessel_core::EnvironmentSettings,
) -> Result<bool, AiError> {
    let mut changed = false;
    let mut custom_sky_color = false;
    if let Some(rgb) = read_opt_rgb(args, "sky_horizon_color", 0.0, 1.0)? {
        env.sky_horizon_color = rgb;
        custom_sky_color = true;
        changed = true;
    }
    if let Some(rgb) = read_opt_rgb(args, "sky_zenith_color", 0.0, 1.0)? {
        env.sky_zenith_color = rgb;
        custom_sky_color = true;
        changed = true;
    }
    if custom_sky_color {
        env.sky_preset = tessel_core::SkyPreset::Custom;
    }
    if let Some(glow) = read_opt_bounded_f32(args, "sky_sun_glow", 0.0, 2.0)? {
        env.sky_sun_glow = glow;
        changed = true;
    }
    Ok(changed)
}

fn apply_sky_preset_and_colors(
    args: &Value,
    env: &mut tessel_core::EnvironmentSettings,
) -> Result<bool, AiError> {
    let mut changed = false;
    if let Some(val) = args.get("sky_preset").filter(|v| !v.is_null()) {
        let preset = parse_sky_preset_value(val)?;
        env.apply_sky_preset(preset);
        changed = true;
    }
    changed |= apply_sky_color_and_glow_overrides(args, env)?;
    Ok(changed)
}

/// Applies shared Sky/HDRI IBL & Hemisphere Light arguments for both `scene_set_environment`
/// and `scene_set_lookdev` (`C1a`).
fn apply_environment_ibl_and_hemisphere_args(
    args: &Value,
    env: &mut tessel_core::EnvironmentSettings,
) -> Result<bool, AiError> {
    let mut changed = false;
    if let Some(enabled) = parse_opt_bool_opt(args, "ibl_enabled")? {
        env.ibl_enabled = enabled;
        changed = true;
    }
    if let Some(intensity) = read_opt_bounded_f32(args, "ibl_intensity", 0.0, 3.0)? {
        env.ibl_intensity = intensity;
        changed = true;
    }
    if let Some(rot) = read_opt_bounded_f32(args, "ibl_rotation_deg", -360.0, 360.0)? {
        env.ibl_rotation_deg = rot;
        changed = true;
    }
    if let Some(rgb) = read_opt_rgb(args, "hemisphere_sky_color", 0.0, 1.0)? {
        env.hemisphere_sky_color = rgb;
        changed = true;
    }
    if let Some(rgb) = read_opt_rgb(args, "hemisphere_ground_color", 0.0, 1.0)? {
        env.hemisphere_ground_color = rgb;
        changed = true;
    }
    if let Some(intensity) = read_opt_bounded_f32(args, "hemisphere_intensity", 0.0, 3.0)? {
        env.hemisphere_intensity = intensity;
        changed = true;
    }
    Ok(changed)
}

fn parse_scene_light_kind_value(val: &Value) -> Result<tessel_core::SceneLightKind, AiError> {
    let raw = val.as_str().ok_or_else(|| {
        AiError::InvalidArguments("'kind' must be 'point', 'spot', or 'rim'".into())
    })?;
    match raw.trim().to_ascii_lowercase().as_str() {
        "point" => Ok(tessel_core::SceneLightKind::Point),
        "spot" => Ok(tessel_core::SceneLightKind::Spot),
        "rim" => Ok(tessel_core::SceneLightKind::Rim),
        _ => Err(AiError::InvalidArguments(format!(
            "unsupported light kind '{raw}'; expected 'point', 'spot', or 'rim'"
        ))),
    }
}

fn parse_hex_srgb_rgb(raw: &str) -> Result<[f32; 3], AiError> {
    if raw.contains(|c: char| {
        (c.is_control() && c != '\t')
            || matches!(
                c,
                '\u{00A0}' | '\u{FEFF}' | '\u{200B}' | '\u{200C}' | '\u{200D}'
            )
    }) {
        return Err(AiError::InvalidArguments(
            "'hex' contains forbidden control or invisible characters".into(),
        ));
    }
    let trimmed = raw.trim_matches([' ', '\t']);
    let hex = trimmed.strip_prefix('#').unwrap_or(trimmed);
    if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(AiError::InvalidArguments(
            "'hex' must be 6 ASCII hex digits '#RRGGBB'".into(),
        ));
    }
    let r = u8::from_str_radix(&hex[0..2], 16)
        .map_err(|_| AiError::InvalidArguments("invalid hex red component".into()))?;
    let g = u8::from_str_radix(&hex[2..4], 16)
        .map_err(|_| AiError::InvalidArguments("invalid hex green component".into()))?;
    let b = u8::from_str_radix(&hex[4..6], 16)
        .map_err(|_| AiError::InvalidArguments("invalid hex blue component".into()))?;
    Ok([
        f32::from(r) / 255.0,
        f32::from(g) / 255.0,
        f32::from(b) / 255.0,
    ])
}

fn apply_scene_light_args(
    args: &Value,
    light: &mut tessel_core::SceneLight,
) -> Result<bool, AiError> {
    let mut changed = false;
    let has_color = args.get("color").is_some_and(|v| !v.is_null());
    let has_hex = args.get("hex").is_some_and(|v| !v.is_null());
    if has_color && has_hex {
        return Err(AiError::InvalidArguments(
            "specify either 'color' or 'hex', not both".into(),
        ));
    }
    if let Some(rgb) = read_opt_rgb(args, "color", 0.0, 1.0)? {
        light.color = rgb;
        changed = true;
    } else if has_hex {
        let hex_str = args
            .get("hex")
            .and_then(Value::as_str)
            .ok_or_else(|| AiError::InvalidArguments("'hex' must be a string '#RRGGBB'".into()))?;
        light.color = parse_hex_srgb_rgb(hex_str)?;
        changed = true;
    }
    if let Some(v) = read_opt_bounded_f32(args, "intensity", 0.0, 50.0)? {
        light.intensity = v;
        changed = true;
    }
    if let Some(v) = read_opt_bounded_f32(args, "range", 0.05, 500.0)? {
        light.range = v;
        changed = true;
    }
    let explicit_outer = read_opt_bounded_f32(args, "outer_cone_deg", 1.0, 89.5)?;
    let explicit_inner = read_opt_bounded_f32(args, "inner_cone_deg", 0.0, 89.0)?;
    if let Some(outer) = explicit_outer {
        light.outer_cone_deg = outer;
        changed = true;
    }
    if let Some(inner) = explicit_inner {
        if inner > light.outer_cone_deg {
            return Err(AiError::InvalidArguments(
                "'inner_cone_deg' must be <= 'outer_cone_deg'".into(),
            ));
        }
        light.inner_cone_deg = inner;
        changed = true;
    } else if explicit_outer.is_some() && light.inner_cone_deg > light.outer_cone_deg {
        light.inner_cone_deg = light.outer_cone_deg.min(89.0);
    }
    if let Some(enabled) = parse_opt_bool_opt(args, "enabled")? {
        light.enabled = enabled;
        changed = true;
    }
    Ok(changed)
}

fn parse_opt_light_local_rotation(
    args: &Value,
    local_pos: glam::Vec3,
    parent_mat: glam::Mat4,
) -> Result<Option<glam::Quat>, AiError> {
    let has_rot = args.get("rotation_deg").is_some_and(|v| !v.is_null());
    let has_dir = args.get("direction").is_some_and(|v| !v.is_null());
    let has_target = args.get("target").is_some_and(|v| !v.is_null());
    let mode_count = usize::from(has_rot) + usize::from(has_dir) + usize::from(has_target);
    if mode_count > 1 {
        return Err(AiError::InvalidArguments(
            "specify at most one of 'rotation_deg', 'direction', or 'target'".into(),
        ));
    }
    if has_rot {
        return Ok(Some(parse_rotation_deg(args)?));
    }
    if has_dir {
        let world_dir = parse_opt_vec3(args, "direction")?
            .ok_or_else(|| AiError::InvalidArguments("'direction' must be [dx, dy, dz]".into()))?;
        if world_dir.length_squared() <= 1e-8 {
            return Err(AiError::InvalidArguments(
                "'direction' must be a non-zero finite vector".into(),
            ));
        }
        let parent_rot = tessel_core::safe_matrix_rotation(parent_mat);
        let local_dir = parent_rot.inverse() * world_dir;
        let q = tessel_core::quat_from_light_direction(local_dir).map_err(|_| {
            AiError::InvalidArguments("'direction' must be a non-zero finite vector".into())
        })?;
        return Ok(Some(q));
    }
    if has_target {
        let target = parse_opt_vec3(args, "target")?
            .ok_or_else(|| AiError::InvalidArguments("'target' must be [tx, ty, tz]".into()))?;
        let world_pos = parent_mat.transform_point3(local_pos);
        let world_dir = target - world_pos;
        if world_dir.length_squared() <= 1e-8 {
            return Err(AiError::InvalidArguments(
                "'target' must be distinct from the light's world position".into(),
            ));
        }
        let parent_rot = tessel_core::safe_matrix_rotation(parent_mat);
        let local_dir = parent_rot.inverse() * world_dir;
        let q = tessel_core::quat_from_light_direction(local_dir).map_err(|_| {
            AiError::InvalidArguments("'target' must produce a valid aiming direction".into())
        })?;
        return Ok(Some(q));
    }
    Ok(None)
}

fn scene_light_entry_json(
    scene: &SceneState,
    node_id: NodeId,
    precomputed_active_in_shader: Option<bool>,
) -> Value {
    let node = scene.nodes.get(&node_id);
    let light = scene
        .scene_lights
        .get(&node_id)
        .copied()
        .unwrap_or_default();
    let world_mat = tessel_core::light_node_world_matrix(scene, node_id);
    let world_pos = world_mat.transform_point3(glam::Vec3::ZERO);
    let world_dir = tessel_core::light_direction_from_world_matrix(world_mat);
    let (pos, rot_deg, name, visible, parent) = match node {
        Some(n) => {
            let (rx, ry, rz) = n.transform.rotation.to_euler(glam::EulerRot::XYZ);
            (
                n.transform.translation.to_array(),
                [rx.to_degrees(), ry.to_degrees(), rz.to_degrees()],
                n.name.as_str(),
                n.visible,
                n.parent.map(|p| p.0),
            )
        }
        None => ([0.0, 0.0, 0.0], [0.0, 0.0, 0.0], "", false, None),
    };
    let effectively_visible = tessel_core::is_light_node_effectively_visible(scene, node_id);
    let active_in_shader = precomputed_active_in_shader.unwrap_or_else(|| {
        let (slots, count) = tessel_core::select_active_scene_lights(scene);
        slots
            .iter()
            .take(count)
            .flatten()
            .any(|e| e.node_id == node_id)
    });
    json!({
        "node_id": node_id.0,
        "name": name,
        "kind": light.kind.as_str(),
        "enabled": light.enabled,
        "visible": visible,
        "effectively_visible": effectively_visible,
        "active_in_shader": active_in_shader,
        "parent": parent,
        "position": pos,
        "rotation_deg": rot_deg,
        "world_position": world_pos.to_array(),
        "world_direction": world_dir.to_array(),
        "color": light.color,
        "intensity": light.intensity,
        "range": light.range,
        "inner_cone_deg": light.inner_cone_deg,
        "outer_cone_deg": light.outer_cone_deg
    })
}
