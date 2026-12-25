use std::collections::{BTreeMap, BTreeSet};
use std::sync::OnceLock;

use serde_json::{json, Map, Value};
use tessel_core::GroupTypeFile;

use super::legacy_tool_definitions;
use crate::error::AiError;
use crate::translator::dispatch::{
    grouped_key_for_legacy_param, is_grouped_tool_name, GroupedActionEntry, GROUPED_PARAM_ALIASES,
    GROUPED_TOOL_DISPATCH, GROUPED_TOOL_NAMES,
};

#[derive(Debug, Clone)]
struct ActionSchemaRecord {
    group: &'static str,
    action: &'static str,
    legacy_name: &'static str,
    inner_action_key: Option<&'static str>,
    description: String,
    input_schema: Value,
    aliases: BTreeMap<String, String>,
}

struct SchemaRegistry {
    by_group_action: BTreeMap<(&'static str, &'static str), usize>,
    by_group: BTreeMap<&'static str, Vec<usize>>,
    group_has_node_id: BTreeSet<&'static str>,
    records: Vec<ActionSchemaRecord>,
}

fn build_normalized_action_schema(entry: &GroupedActionEntry, legacy_def: &Value) -> Value {
    let mut schema = legacy_def
        .get("inputSchema")
        .cloned()
        .unwrap_or_else(|| json!({ "type": "object", "properties": {} }));

    if let Some(inner_key) = entry.inner_action_key {
        if let Some(obj) = schema.as_object_mut() {
            if let Some(props) = obj.get_mut("properties").and_then(Value::as_object_mut) {
                if let Some(action_prop) = props.remove("action") {
                    props.insert(inner_key.to_string(), action_prop);
                }
            }
            if let Some(req) = obj.get_mut("required").and_then(Value::as_array_mut) {
                for item in req.iter_mut() {
                    if item.as_str() == Some("action") {
                        *item = Value::String(inner_key.to_string());
                    }
                }
            }
        }
    }

    schema
}

fn registry() -> &'static SchemaRegistry {
    static REG: OnceLock<SchemaRegistry> = OnceLock::new();
    REG.get_or_init(|| {
        let legacy_defs = legacy_tool_definitions();
        let mut legacy_by_name: BTreeMap<String, Value> = BTreeMap::new();
        for def in legacy_defs {
            if let Some(name) = def.get("name").and_then(Value::as_str) {
                legacy_by_name.insert(name.to_string(), def);
            }
        }

        let mut records = Vec::with_capacity(GROUPED_TOOL_DISPATCH.len());
        let mut by_group_action = BTreeMap::new();
        let mut by_group: BTreeMap<&'static str, Vec<usize>> = BTreeMap::new();
        let mut group_has_node_id = BTreeSet::new();

        for entry in GROUPED_TOOL_DISPATCH {
            let Some(legacy_def) = legacy_by_name.get(entry.legacy_name) else {
                tracing::warn!(
                    group = entry.group,
                    action = entry.action,
                    legacy_name = entry.legacy_name,
                    "GROUPED_TOOL_DISPATCH entry missing from legacy_tool_definitions"
                );
                continue;
            };
            let description = legacy_def
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let input_schema = build_normalized_action_schema(entry, legacy_def);

            if input_schema
                .get("properties")
                .and_then(Value::as_object)
                .is_some_and(|p| p.contains_key("node_id"))
            {
                group_has_node_id.insert(entry.group);
            }

            let mut aliases = BTreeMap::new();
            for alias in GROUPED_PARAM_ALIASES {
                if alias.legacy_name == entry.legacy_name {
                    aliases.insert(alias.grouped_key.to_string(), alias.legacy_key.to_string());
                }
            }

            let idx = records.len();
            records.push(ActionSchemaRecord {
                group: entry.group,
                action: entry.action,
                legacy_name: entry.legacy_name,
                inner_action_key: entry.inner_action_key,
                description,
                input_schema,
                aliases,
            });
            by_group_action.insert((entry.group, entry.action), idx);
            by_group.entry(entry.group).or_default().push(idx);
        }

        SchemaRegistry {
            by_group_action,
            by_group,
            group_has_node_id,
            records,
        }
    })
}

/// Returns the authoritative JSON document for `tessel://tiers` and `project(action="describe_tiers")` (`DT1`, `#21`).
pub fn describe_tiers_json(
    active_tier: Option<GroupTypeFile>,
    workspace_kind: Option<&str>,
    filter_tier: Option<GroupTypeFile>,
) -> Value {
    let matrix = GroupTypeFile::capability_matrix();
    let tiers_all: Vec<Value> = matrix
        .tiers
        .iter()
        .filter_map(|spec| serde_json::to_value(spec).ok())
        .collect();
    let mut by_type_file = Map::new();
    for spec in &matrix.tiers {
        if let Ok(val) = serde_json::to_value(spec) {
            by_type_file.insert(spec.type_file.as_str().to_string(), val);
        }
    }

    let mut out = if let Some(tf) = filter_tier {
        let spec_val = serde_json::to_value(tf.capability_spec()).unwrap_or_else(|_| json!({}));
        json!({
            "ok": true,
            "uri": "tessel://tiers",
            "schema_version": matrix.schema_version,
            "type_file": tf.as_str(),
            "spec": spec_val,
            "rejected_type_files": matrix.rejected_type_files,
        })
    } else {
        json!({
            "ok": true,
            "uri": "tessel://tiers",
            "schema_version": matrix.schema_version,
            "tier_count": matrix.tiers.len(),
            "poly_entry_tiers": matrix.poly_entry_tiers,
            "rejected_type_files": matrix.rejected_type_files,
            "tiers": tiers_all,
            "by_type_file": Value::Object(by_type_file),
        })
    };
    if let Some(active) = active_tier {
        out["active_type_file"] = json!(active.as_str());
    }
    if let Some(wk) = workspace_kind {
        out["workspace_kind"] = json!(wk);
    }
    crate::translator::sanitize_f32_json_value(&mut out);
    out
}

/// Canonical domain label (`pixel | voxel | poly | rig | scene`) for a grouped tool `(group, action)` (`DT1`, `#21`).
pub fn action_domain(group: &str, _action: &str) -> &'static str {
    match group {
        "pixel" => "pixel",
        "voxel" => "voxel",
        "mesh_create" | "mesh_edit" | "mesh_material" => "poly",
        "character_rig" | "character_anim" => "rig",
        _ => "scene",
    }
}

/// Returns the ordered list of [`GroupTypeFile`]s on which `(group, action)` is permitted (`DT1`, `#21`).
pub fn allowed_type_files_for_action(group: &str, action: &str) -> Vec<GroupTypeFile> {
    match group {
        "pixel" => vec![GroupTypeFile::Pixel],
        "voxel" => vec![GroupTypeFile::Voxel],
        "mesh_create" | "mesh_edit" | "mesh_material" => {
            if group == "mesh_material" && action == "preflight" {
                GroupTypeFile::ALL.to_vec()
            } else {
                GroupTypeFile::ALL
                    .into_iter()
                    .filter(|tf| tf.is_poly() && is_action_allowed_for_tier(group, action, *tf))
                    .collect()
            }
        }
        "character_rig" | "character_anim" => {
            if group == "character_rig" && action == "simulate_rope_whip" {
                GroupTypeFile::ALL
                    .into_iter()
                    .filter(|tf| tf.is_poly())
                    .collect()
            } else if group == "character_rig" && action == "create_bone_grid" {
                GroupTypeFile::ALL
                    .into_iter()
                    .filter(|tf| tf.allows_cloth_bone_grid())
                    .collect()
            } else if group == "character_anim" && action == "set_morph_weight" {
                GroupTypeFile::ALL
                    .into_iter()
                    .filter(|tf| tf.allows_morph_targets())
                    .collect()
            } else {
                GroupTypeFile::ALL
                    .into_iter()
                    .filter(|tf| tf.allows_node_kind(tessel_core::NodeKind::RigRoot))
                    .collect()
            }
        }
        "scene_lighting"
            if matches!(
                action,
                "add_light"
                    | "update_light"
                    | "delete_light"
                    | "list_lights"
                    | "apply_three_point_lighting"
                    | "add_decal"
                    | "update_decal"
                    | "delete_decal"
            ) =>
        {
            GroupTypeFile::ALL
                .into_iter()
                .filter(|tf| tf.allows_node_kind(tessel_core::NodeKind::Light))
                .collect()
        }
        _ => GroupTypeFile::ALL.to_vec(),
    }
}

/// Builds a concise per-tier limit summary for `describe_action` (`DT1`, `#21`).
fn tier_limits_summary_for_action(
    group: &str,
    action: &str,
    allowed: &[GroupTypeFile],
    active_tier: Option<GroupTypeFile>,
) -> Value {
    let scope: Vec<GroupTypeFile> = match active_tier {
        Some(t) if allowed.contains(&t) => vec![t],
        _ => allowed.to_vec(),
    };
    let domain = action_domain(group, action);
    let mut map = Map::new();
    match domain {
        "pixel" => {
            map.insert(
                "pixel".to_string(),
                json!({
                    "max_canvas_dim": tessel_core::MAX_PIXEL_CANVAS_DIM
                }),
            );
        }
        "voxel" => {
            map.insert(
                "voxel".to_string(),
                json!({
                    "max_voxel_coord_abs": tessel_core::MAX_VOXEL_COORD_ABS,
                    "max_vox_export_dim": tessel_core::VOX_MAX_DIM,
                    "max_greedy_mesh_span": tessel_core::GREEDY_MESH_MAX_SPAN,
                    "max_skin_influences": GroupTypeFile::Voxel.max_skin_influences()
                }),
            );
        }
        "poly" => {
            for tf in scope {
                if !tf.is_poly() {
                    map.insert(
                        tf.as_str().to_string(),
                        json!({
                            "preflight_default_max_triangles": tf.preflight_default_max_triangles()
                        }),
                    );
                    continue;
                }
                let mut entry = json!({
                    "max_triangles_per_mesh": tf.max_triangles_per_mesh()
                });
                if group == "mesh_edit" && action == "smooth_subdivide" {
                    entry["max_smooth_subdivide_levels"] = json!(tf.max_smooth_subdivide_levels());
                } else if group == "mesh_edit" && action == "bridge" {
                    entry["allows_volumetric_sdf_remesh"] =
                        json!(tf.allows_volumetric_sdf_remesh());
                } else if group == "mesh_edit" && action == "set_vertex_weights" {
                    entry["max_skin_influences"] = json!(tf.max_skin_influences());
                    entry["allows_advanced_weight_paint"] =
                        json!(tf.allows_advanced_weight_paint());
                } else if group == "mesh_edit" && action == "sculpt_stroke" {
                    entry["allows_dense_sculpt_or_smooth_subdivide"] =
                        json!(tf.allows_dense_sculpt_or_smooth_subdivide());
                } else if group == "mesh_edit" && action.starts_with("morph_") {
                    entry["allows_morph_targets"] = json!(tf.allows_morph_targets());
                } else {
                    entry["allows_dense_sculpt_or_smooth_subdivide"] =
                        json!(tf.allows_dense_sculpt_or_smooth_subdivide());
                    entry["max_smooth_subdivide_levels"] = json!(tf.max_smooth_subdivide_levels());
                    entry["allows_volumetric_sdf_remesh"] =
                        json!(tf.allows_volumetric_sdf_remesh());
                    entry["allows_morph_targets"] = json!(tf.allows_morph_targets());
                }
                map.insert(tf.as_str().to_string(), entry);
            }
        }
        "rig" => {
            for tf in scope {
                map.insert(
                    tf.as_str().to_string(),
                    json!({
                        "max_skin_influences": tf.max_skin_influences(),
                        "allows_advanced_weight_paint": tf.allows_advanced_weight_paint(),
                        "allows_cloth_bone_grid": tf.allows_cloth_bone_grid(),
                        "allows_morph_targets": tf.allows_morph_targets()
                    }),
                );
            }
        }
        _ => {
            for tf in scope {
                if tf.is_poly() {
                    map.insert(
                        tf.as_str().to_string(),
                        json!({
                            "max_triangles_per_mesh": tf.max_triangles_per_mesh()
                        }),
                    );
                } else if tf == GroupTypeFile::Pixel {
                    map.insert(
                        tf.as_str().to_string(),
                        json!({
                            "max_canvas_dim": tessel_core::MAX_PIXEL_CANVAS_DIM
                        }),
                    );
                } else {
                    map.insert(
                        tf.as_str().to_string(),
                        json!({
                            "max_voxel_coord_abs": tessel_core::MAX_VOXEL_COORD_ABS
                        }),
                    );
                }
            }
        }
    }
    Value::Object(map)
}

/// Returns `true` if any action in `group` accepts a `node_id` parameter.
pub fn group_has_node_id(group: &str) -> bool {
    registry().group_has_node_id.contains(group)
}

/// Returns `true` when `(group, action)` is permitted under `tier` (`PL-08`, `SP-05`, `#17`).
pub fn is_action_allowed_for_tier(group: &str, action: &str, tier: GroupTypeFile) -> bool {
    if !tier.is_poly() {
        return true;
    }
    if !tier.allows_cloth_bone_grid() && group == "character_rig" && action == "create_bone_grid" {
        return false;
    }
    if group == "mesh_edit" {
        if !tier.allows_dense_sculpt_or_smooth_subdivide()
            && matches!(action, "sculpt_stroke" | "smooth_subdivide")
        {
            return false;
        }
        if !tier.allows_morph_targets()
            && matches!(
                action,
                "morph_delta" | "morph_clear" | "morph_set_deltas" | "morph_set_weight"
            )
        {
            return false;
        }
    }
    true
}

fn apply_action_tier_constraints(
    group: &str,
    action: &str,
    schema: &mut Value,
    tier: GroupTypeFile,
) {
    if !tier.is_poly() {
        return;
    }
    if !matches!(group, "mesh_create" | "mesh_edit" | "mesh_material") {
        return;
    }
    let Some(props) = schema.get_mut("properties").and_then(Value::as_object_mut) else {
        return;
    };

    let max_tris = tier.max_triangles_per_mesh();
    if let Some(max_tri_prop) = props
        .get_mut("max_triangles")
        .and_then(Value::as_object_mut)
    {
        max_tri_prop.insert("maximum".to_string(), json!(max_tris));
    }

    if group == "mesh_edit" {
        if action == "bridge" && !tier.allows_volumetric_sdf_remesh() {
            if let Some(mode_obj) = props.get_mut("mode").and_then(Value::as_object_mut) {
                if let Some(mode_enum) = mode_obj.get_mut("enum").and_then(Value::as_array_mut) {
                    mode_enum.retain(|v| v.as_str() != Some("voxel_remesh"));
                }
                if let Some(desc) = mode_obj.get("description").and_then(Value::as_str) {
                    mode_obj.insert(
                        "description".to_string(),
                        Value::String(format!(
                            "{desc} (voxel_remesh disabled on {})",
                            tier.as_str()
                        )),
                    );
                }
            }
        }
        if action == "smooth_subdivide" && tier.max_smooth_subdivide_levels() > 0 {
            for key in ["iterations", "levels"] {
                if let Some(prop) = props.get_mut(key).and_then(Value::as_object_mut) {
                    prop.insert(
                        "maximum".to_string(),
                        json!(tier.max_smooth_subdivide_levels()),
                    );
                }
            }
        }
    }
}

fn lookup_record(group: &str, action: &str) -> Result<&'static ActionSchemaRecord, AiError> {
    if !is_grouped_tool_name(group) {
        return Err(AiError::InvalidArguments(format!(
            "unknown tool group '{group}'; valid groups: [{}]",
            GROUPED_TOOL_NAMES.join(", ")
        )));
    }
    let reg = registry();
    let canonical = match (group, action) {
        ("voxel", "sdf_cutout") | ("mesh_create", "sdf_cutout") => ("mesh_edit", "sdf_cutout"),
        ("mesh_create", "simulate_rope_whip") => ("character_rig", "simulate_rope_whip"),
        ("character_anim", "scene_create_clip") => ("scene_anim", "create_clip"),
        ("character_anim", "set_node_keyframe") => ("scene_anim", "set_node_keyframe"),
        ("character_anim", "remove_node_keyframe") => ("scene_anim", "remove_node_keyframe"),
        _ => (group, action),
    };
    if let Some(&idx) = reg.by_group_action.get(&canonical) {
        if let Some(rec) = reg.records.get(idx) {
            return Ok(rec);
        }
    }
    let valid: Vec<&str> = reg
        .by_group
        .get(group)
        .map(|idxs| {
            idxs.iter()
                .filter_map(|&i| reg.records.get(i).map(|r| r.action))
                .collect()
        })
        .unwrap_or_default();
    Err(AiError::InvalidArguments(format!(
        "unknown action '{action}' for group '{group}'; valid actions: [{}]",
        valid.join(", ")
    )))
}

/// Returns the exact, lossless JSON Schema for a single `(group, action)` pair directly from
/// `legacy_tool_definitions()`, respecting active [`GroupTypeFile`] constraints (`GS2`).
pub fn describe_action(
    group: &str,
    action: &str,
    tier: Option<GroupTypeFile>,
) -> Result<Value, AiError> {
    describe_action_with_options(group, action, tier, false)
}

/// Extended variant of [`describe_action`] supporting `compact: true` to return a concise
/// signature and flat parameter type map instead of the full verbose JSON Schema (`ER2`, `#11`).
pub fn describe_action_with_options(
    group: &str,
    action: &str,
    tier: Option<GroupTypeFile>,
    compact: bool,
) -> Result<Value, AiError> {
    let rec = lookup_record(group, action)?;
    if let Some(t) = tier {
        if !is_action_allowed_for_tier(rec.group, rec.action, t) {
            return Err(AiError::InvalidArguments(format!(
                "action '{}' on '{}' is disabled for active tier '{}'",
                rec.action,
                rec.group,
                t.as_str()
            )));
        }
    }

    let mut parameters = rec.input_schema.clone();
    if let Some(t) = tier {
        apply_action_tier_constraints(rec.group, rec.action, &mut parameters, t);
    }

    let required = parameters
        .get("required")
        .cloned()
        .unwrap_or_else(|| json!([]));

    let domain = if group == "mesh_create" && rec.legacy_name == "mesh_simulate_rope_whip" {
        "poly"
    } else {
        action_domain(rec.group, rec.action)
    };
    let allowed_tfs = allowed_type_files_for_action(rec.group, rec.action);
    let allowed_type_files: Vec<&'static str> = allowed_tfs.iter().map(|t| t.as_str()).collect();

    let mut out = if compact {
        let req_set: BTreeSet<&str> = required
            .as_array()
            .map(|arr| arr.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let mut params_map = Map::new();
        if let Some(props) = parameters.get("properties").and_then(Value::as_object) {
            for (k, spec) in props {
                let mut tag = format_compact_type(spec);
                if tag.is_empty() {
                    tag = "any".to_string();
                }
                if req_set.contains(k.as_str()) {
                    tag.push_str(" (required)");
                }
                params_map.insert(k.clone(), Value::String(tag));
            }
        }
        let signature = compact_action_signature(rec.group, rec.action, tier)
            .unwrap_or_else(|| format!("{}(action=\"{}\")", rec.group, rec.action));
        json!({
            "ok": true,
            "compact": true,
            "group": rec.group,
            "action": rec.action,
            "domain": domain,
            "allowed_type_files": allowed_type_files,
            "summary": first_sentence(&rec.description, 140),
            "signature": signature,
            "required": required,
            "params": Value::Object(params_map),
        })
    } else {
        let tier_limits = tier_limits_summary_for_action(rec.group, rec.action, &allowed_tfs, tier);
        json!({
            "ok": true,
            "group": rec.group,
            "action": rec.action,
            "legacy_name": rec.legacy_name,
            "domain": domain,
            "allowed_type_files": allowed_type_files,
            "tier_limits": tier_limits,
            "description": rec.description,
            "required": required,
            "parameters": parameters
        })
    };
    if group == "voxel" && action == "sdf_cutout" {
        out["deprecated_alias"] = json!(true);
        out["canonical_router"] = json!("mesh_edit(action=\"sdf_cutout\")");
        out["also_accepted_on"] = json!("mesh_create(action=\"sdf_cutout\")");
    }
    if rec.legacy_name == "mesh_simulate_rope_whip" {
        out["routing_note"] = json!(
            "Generates a PolyMesh swept tube (poly tiers only). Use mesh_create(action=\"simulate_rope_whip\") for static ropes (bake_to_rig=false, default) or character_rig(action=\"simulate_rope_whip\", bake_to_rig=true) to also bake bones and an animation clip into CharacterRig."
        );
    }
    if let Some(inner_key) = rec.inner_action_key {
        out["inner_action_key"] = json!(inner_key);
    }
    if !rec.aliases.is_empty() {
        out["aliases"] = json!(rec.aliases);
    }
    if let Some(t) = tier {
        out["tier"] = json!(t.as_str());
    }
    Ok(out)
}

/// Batch lookup returning exact schemas for multiple actions within `group` in one roundtrip (`GS3`).
pub fn describe_actions_batch(
    group: &str,
    actions: &[String],
    tier: Option<GroupTypeFile>,
) -> Result<Value, AiError> {
    describe_actions_batch_with_options(group, actions, tier, false)
}

/// Extended variant of [`describe_actions_batch`] supporting `compact: true` (`ER2`, `#11`).
pub fn describe_actions_batch_with_options(
    group: &str,
    actions: &[String],
    tier: Option<GroupTypeFile>,
    compact: bool,
) -> Result<Value, AiError> {
    if !is_grouped_tool_name(group) {
        return Err(AiError::InvalidArguments(format!(
            "unknown tool group '{group}'; valid groups: [{}]",
            GROUPED_TOOL_NAMES.join(", ")
        )));
    }
    if actions.is_empty() {
        return Err(AiError::InvalidArguments(
            "'actions' must be a non-empty array of action names".into(),
        ));
    }
    const MAX_DESCRIBE_BATCH_ACTIONS: usize = 64;
    if actions.len() > MAX_DESCRIBE_BATCH_ACTIONS {
        return Err(AiError::InvalidArguments(format!(
            "'actions' batch exceeds maximum of {MAX_DESCRIBE_BATCH_ACTIONS} entries"
        )));
    }
    let mut seen = BTreeSet::new();
    let mut schemas = Map::new();
    for raw in actions {
        let act = raw.trim();
        if !seen.insert(act.to_string()) {
            continue;
        }
        let entry = describe_action_with_options(group, act, tier, compact)?;
        schemas.insert(act.to_string(), entry);
    }
    let mut out = json!({
        "ok": true,
        "group": group,
        "count": schemas.len(),
        "schemas": Value::Object(schemas)
    });
    if compact {
        out["compact"] = json!(true);
    }
    if let Some(t) = tier {
        out["tier"] = json!(t.as_str());
    }
    Ok(out)
}

/// Returns a concise summary of all allowed actions in `group` (`GS2`).
pub fn describe_group(group: &str, tier: Option<GroupTypeFile>) -> Result<Value, AiError> {
    describe_group_with_options(group, tier, false)
}

/// Extended variant of [`describe_group`] supporting `compact: true` (`ER2`, `#11`).
pub fn describe_group_with_options(
    group: &str,
    tier: Option<GroupTypeFile>,
    compact: bool,
) -> Result<Value, AiError> {
    if !is_grouped_tool_name(group) {
        return Err(AiError::InvalidArguments(format!(
            "unknown tool group '{group}'; valid groups: [{}]",
            GROUPED_TOOL_NAMES.join(", ")
        )));
    }
    let reg = registry();
    let mut list = Vec::new();
    if let Some(idxs) = reg.by_group.get(group) {
        for &idx in idxs {
            let Some(rec) = reg.records.get(idx) else {
                continue;
            };
            if let Some(t) = tier {
                if !is_action_allowed_for_tier(rec.group, rec.action, t) {
                    continue;
                }
            }
            let required = rec
                .input_schema
                .get("required")
                .cloned()
                .unwrap_or_else(|| json!([]));
            if compact {
                let signature = compact_action_signature(rec.group, rec.action, tier)
                    .unwrap_or_else(|| format!("{}(action=\"{}\")", rec.group, rec.action));
                list.push(json!({
                    "action": rec.action,
                    "required": required,
                    "signature": signature
                }));
            } else {
                let summary = first_sentence(&rec.description, 120);
                let prop_count = rec
                    .input_schema
                    .get("properties")
                    .and_then(Value::as_object)
                    .map_or(0, Map::len);
                let allowed_type_files: Vec<&'static str> =
                    allowed_type_files_for_action(rec.group, rec.action)
                        .into_iter()
                        .map(|t| t.as_str())
                        .collect();
                list.push(json!({
                    "action": rec.action,
                    "legacy_name": rec.legacy_name,
                    "domain": action_domain(rec.group, rec.action),
                    "allowed_type_files": allowed_type_files,
                    "required": required,
                    "param_count": prop_count,
                    "summary": summary
                }));
            }
        }
    }
    let mut out = if compact {
        json!({
            "ok": true,
            "compact": true,
            "group": group,
            "domain": action_domain(group, ""),
            "action_count": list.len(),
            "actions": list
        })
    } else {
        json!({
            "ok": true,
            "group": group,
            "domain": action_domain(group, ""),
            "action_count": list.len(),
            "actions": list,
            "hint": format!(
                "Call {group}(action=\"describe\", target_action=\"<action>\") or read tessel://tools/{group}/<action> for full parameter schema."
            )
        })
    };
    if let Some(t) = tier {
        out["tier"] = json!(t.as_str());
    }
    Ok(out)
}

/// Returns a catalog of all registered grouped tools (optionally filtered by active [`super::ToolMode`]s).
pub fn describe_catalog(modes: &[super::ToolMode], tier: Option<GroupTypeFile>) -> Value {
    let reg = registry();
    let mut groups = Vec::new();
    for &group in &GROUPED_TOOL_NAMES {
        if !modes.is_empty() {
            let mode = super::tool_mode_for_name(group);
            if !modes.contains(&mode) {
                continue;
            }
        }
        let actions: Vec<&str> = reg
            .by_group
            .get(group)
            .map(|idxs| {
                idxs.iter()
                    .filter_map(|&i| reg.records.get(i))
                    .filter(|r| {
                        tier.is_none_or(|t| is_action_allowed_for_tier(r.group, r.action, t))
                    })
                    .map(|r| r.action)
                    .collect()
            })
            .unwrap_or_default();
        groups.push(json!({
            "group": group,
            "uri": format!("tessel://tools/{group}"),
            "action_count": actions.len(),
            "actions": actions
        }));
    }
    let mut out = json!({
        "ok": true,
        "group_count": groups.len(),
        "groups": groups,
        "usage": "Read tessel://tools/{group}/{action} or call <group>(action=\"describe\", target_action=\"<action>\") for exact parameter schemas."
    });
    if let Some(t) = tier {
        out["tier"] = json!(t.as_str());
    }
    out
}

/// Builds a compact single-line parameter signature for self-healing validation errors (`GS2`, `GS4`).
pub fn compact_action_signature(
    group: &str,
    action: &str,
    tier: Option<GroupTypeFile>,
) -> Option<String> {
    let rec = lookup_record(group, action).ok()?;
    if let Some(t) = tier {
        if !is_action_allowed_for_tier(rec.group, rec.action, t) {
            return None;
        }
    }
    let mut schema = rec.input_schema.clone();
    if let Some(t) = tier {
        apply_action_tier_constraints(rec.group, rec.action, &mut schema, t);
    }

    let required: BTreeSet<&str> = schema
        .get("required")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();

    let props = schema.get("properties").and_then(Value::as_object)?;
    let mut req_parts = Vec::new();
    let mut opt_parts = Vec::new();

    for (key, spec) in props {
        if key == "workspace_id" {
            continue;
        }
        let is_req = required.contains(key.as_str());
        let star = if is_req { "*" } else { "" };
        let type_tag = format_compact_type(spec);
        let entry = if type_tag.is_empty() {
            format!("{key}{star}")
        } else {
            format!("{key}{star}({type_tag})")
        };
        if is_req {
            req_parts.push(entry);
        } else {
            opt_parts.push(entry);
        }
    }

    const MAX_OPTIONAL_LISTED: usize = 12;
    let total_opt = opt_parts.len();
    let mut all_parts = req_parts;
    if total_opt > MAX_OPTIONAL_LISTED {
        all_parts.extend(opt_parts.into_iter().take(MAX_OPTIONAL_LISTED));
        all_parts.push(format!("+{} more", total_opt - MAX_OPTIONAL_LISTED));
    } else {
        all_parts.extend(opt_parts);
    }

    Some(format!(
        "{}(action=\"{}\"): {}",
        rec.group,
        rec.action,
        all_parts.join(", ")
    ))
}

fn format_compact_type(spec: &Value) -> String {
    if let Some(en) = spec.get("enum").and_then(Value::as_array) {
        let vals: Vec<String> = en
            .iter()
            .take(6)
            .filter_map(|v| {
                v.as_str()
                    .map(str::to_string)
                    .or_else(|| Some(v.to_string()))
            })
            .collect();
        if !vals.is_empty() {
            let suffix = if en.len() > 6 { "|..." } else { "" };
            return format!("enum:{}{suffix}", vals.join("|"));
        }
    }
    if let Some(branches) = spec.get("oneOf").and_then(Value::as_array) {
        let mut tags = Vec::new();
        for branch in branches {
            let tag = format_compact_type(branch);
            if !tag.is_empty() && !tags.contains(&tag) {
                tags.push(tag);
            }
        }
        if !tags.is_empty() {
            return tags.join("|");
        }
    }
    match spec.get("type") {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(arr)) => arr
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join("|"),
        _ => String::new(),
    }
}

fn first_sentence(text: &str, max_chars: usize) -> String {
    let trimmed = text.trim();
    let cut = trimmed
        .find(". ")
        .map(|i| &trimmed[..=i])
        .unwrap_or(trimmed);
    if cut.chars().count() <= max_chars {
        cut.to_string()
    } else {
        let prefix: String = cut.chars().take(max_chars.saturating_sub(3)).collect();
        format!("{prefix}...")
    }
}

fn collect_type_names(spec: &Value, out: &mut Vec<String>) {
    match spec.get("type") {
        Some(Value::String(s)) => {
            if !out.contains(s) {
                out.push(s.clone());
            }
        }
        Some(Value::Array(arr)) => {
            for item in arr {
                if let Some(s) = item.as_str() {
                    let owned = s.to_string();
                    if !out.contains(&owned) {
                        out.push(owned);
                    }
                }
            }
        }
        _ => {}
    }
}

fn merge_numeric_bound(
    ex_obj: &mut Map<String, Value>,
    in_obj: &Map<String, Value>,
    key: &str,
    keep_min: bool,
) {
    match (
        ex_obj.get(key).and_then(Value::as_f64),
        in_obj.get(key).and_then(Value::as_f64),
    ) {
        (Some(a), Some(b)) => {
            let merged = if keep_min { a.min(b) } else { a.max(b) };
            let val = if ex_obj.get(key).is_some_and(Value::is_i64)
                && in_obj.get(key).is_some_and(Value::is_i64)
            {
                json!(merged as i64)
            } else if ex_obj.get(key).is_some_and(Value::is_u64)
                && in_obj.get(key).is_some_and(Value::is_u64)
            {
                json!(merged as u64)
            } else {
                json!(merged)
            };
            ex_obj.insert(key.to_string(), val);
        }
        (Some(_), None) => {
            ex_obj.remove(key);
        }
        _ => {}
    }
}

fn merge_property_specs(existing: &mut Value, incoming: &Value) {
    let (Some(ex_obj), Some(in_obj)) = (existing.as_object_mut(), incoming.as_object()) else {
        return;
    };

    let mut types = Vec::new();
    collect_type_names(&Value::Object(ex_obj.clone()), &mut types);
    collect_type_names(incoming, &mut types);
    if types.len() == 1 {
        ex_obj.insert("type".to_string(), Value::String(types[0].clone()));
    } else if types.len() > 1 {
        ex_obj.insert(
            "type".to_string(),
            Value::Array(types.into_iter().map(Value::String).collect()),
        );
    }

    match (ex_obj.get("enum").cloned(), in_obj.get("enum")) {
        (Some(Value::Array(mut ex_en)), Some(Value::Array(in_en))) => {
            for val in in_en {
                if !ex_en.contains(val) {
                    ex_en.push(val.clone());
                }
            }
            ex_obj.insert("enum".to_string(), Value::Array(ex_en));
        }
        (Some(_), None) => {
            ex_obj.remove("enum");
        }
        _ => {}
    }

    for key in ["minimum", "exclusiveMinimum", "minItems", "minLength"] {
        merge_numeric_bound(ex_obj, in_obj, key, true);
    }
    for key in ["maximum", "exclusiveMaximum", "maxItems", "maxLength"] {
        merge_numeric_bound(ex_obj, in_obj, key, false);
    }

    match (ex_obj.get_mut("items"), in_obj.get("items")) {
        (Some(ex_items), Some(in_items)) => {
            if ex_items != in_items {
                merge_property_specs(ex_items, in_items);
            }
        }
        (None, Some(in_items)) => {
            ex_obj.insert("items".to_string(), in_items.clone());
        }
        _ => {}
    }
}

/// Builds a lossless flat-merged JSON Schema for `group` directly from `legacy_tool_definitions()`
/// (merging colliding types into JSON Schema type unions and unifying enums) as a fallback for
/// clients that require flat schemas without `describe` introspection (`GS2`).
pub fn auto_merged_group_schema(
    group: &str,
    tier: Option<GroupTypeFile>,
) -> Result<Value, AiError> {
    if !is_grouped_tool_name(group) {
        return Err(AiError::InvalidArguments(format!(
            "unknown tool group '{group}'; valid groups: [{}]",
            GROUPED_TOOL_NAMES.join(", ")
        )));
    }
    let reg = registry();
    let mut actions = Vec::new();
    let mut merged_props: Map<String, Value> = Map::new();

    if let Some(idxs) = reg.by_group.get(group) {
        for &idx in idxs {
            let Some(rec) = reg.records.get(idx) else {
                continue;
            };
            if let Some(t) = tier {
                if !is_action_allowed_for_tier(rec.group, rec.action, t) {
                    continue;
                }
            }
            actions.push(Value::String(rec.action.to_string()));

            let mut schema = rec.input_schema.clone();
            if let Some(t) = tier {
                apply_action_tier_constraints(rec.group, rec.action, &mut schema, t);
            }
            if let Some(props) = schema.get("properties").and_then(Value::as_object) {
                for (raw_key, spec) in props {
                    let key = grouped_key_for_legacy_param(rec.legacy_name, raw_key)
                        .unwrap_or(raw_key.as_str())
                        .to_string();
                    if let Some(existing) = merged_props.get_mut(&key) {
                        merge_property_specs(existing, spec);
                    } else {
                        merged_props.insert(key, spec.clone());
                    }
                }
            }
        }
    }

    actions.push(Value::String("describe".to_string()));
    let mut final_props = Map::new();
    final_props.insert(
        "action".to_string(),
        json!({
            "type": "string",
            "enum": actions,
            "description": format!("Action to execute on '{group}' (or 'describe' for exact per-action schema).")
        }),
    );
    for (k, v) in merged_props {
        final_props.insert(k, v);
    }

    let mut schema = json!({
        "type": "object",
        "properties": Value::Object(final_props)
    });
    if group != "tessel_change" {
        schema["required"] = json!(["action"]);
    }
    Ok(schema)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gs2_schema_registry_covers_all_299_dispatch_entries_and_tier_filtering() {
        let reg = registry();
        assert_eq!(reg.records.len(), GROUPED_TOOL_DISPATCH.len());
        assert_eq!(reg.records.len(), 317);
        assert_eq!(reg.by_group.len(), 17);

        for entry in GROUPED_TOOL_DISPATCH {
            let desc = describe_action(entry.group, entry.action, None).unwrap_or_else(|e| {
                panic!(
                    "describe_action({}, {}) failed: {e}",
                    entry.group, entry.action
                )
            });
            assert_eq!(desc["legacy_name"], entry.legacy_name);
            assert!(desc["parameters"]["properties"].is_object());
        }

        assert!(
            describe_action("mesh_edit", "sculpt_stroke", Some(GroupTypeFile::LowPoly)).is_err()
        );
        assert!(describe_action(
            "mesh_edit",
            "smooth_subdivide",
            Some(GroupTypeFile::LowPoly)
        )
        .is_err());
        assert!(describe_action("mesh_edit", "morph_delta", Some(GroupTypeFile::LowPoly)).is_err());
        let lp_sdf = describe_action("mesh_edit", "sdf_cutout", Some(GroupTypeFile::LowPoly))
            .expect("sdf_cutout allowed on LowPoly under 10k ceiling");
        assert_eq!(
            lp_sdf["parameters"]["properties"]["max_triangles"]["maximum"],
            json!(10_000)
        );

        let lp_bridge = describe_action("mesh_edit", "bridge", Some(GroupTypeFile::LowPoly))
            .expect("bridge allowed on LowPoly");
        let modes: Vec<&str> = lp_bridge["parameters"]["properties"]["mode"]["enum"]
            .as_array()
            .expect("bridge mode enum")
            .iter()
            .filter_map(Value::as_str)
            .collect();
        assert!(!modes.contains(&"voxel_remesh"));
        assert!(modes.contains(&"edge_loop"));

        let lmp_sub = describe_action(
            "mesh_edit",
            "smooth_subdivide",
            Some(GroupTypeFile::LowMidPoly),
        )
        .expect("smooth_subdivide allowed on LowMidPoly");
        assert_eq!(
            lmp_sub["parameters"]["properties"]["iterations"]["maximum"],
            json!(1)
        );
        assert_eq!(
            lmp_sub["parameters"]["properties"]["max_triangles"]["maximum"],
            json!(30_000)
        );

        let sig = compact_action_signature("project", "export", None).expect("export signature");
        assert!(sig.starts_with("project(action=\"export\"):"));
        assert!(sig.contains("filename*"));

        let merged = auto_merged_group_schema("character_anim", None).expect("merged schema");
        let target_type = &merged["properties"]["target"]["type"];
        assert!(
            target_type.is_array(),
            "expected union type for target, got {target_type}"
        );
    }

    #[test]
    fn d19_audit_regressions_merged_bounds_alias_tier_batch_cap_oneof_and_describe_args() {
        use crate::translator::dispatch::{
            extract_grouped_action, grouped_key_for_legacy_param, is_describe_action_call,
        };

        // D19-01: auto_merged_group_schema must never tighten any numeric/array/string bound
        // relative to any constituent action across all 17 groups and 299 legacy tools.
        let legacy_defs = legacy_tool_definitions();
        let mut legacy_by_name = BTreeMap::new();
        for def in legacy_defs {
            if let Some(n) = def.get("name").and_then(Value::as_str) {
                legacy_by_name.insert(n.to_string(), def);
            }
        }
        for &group in &GROUPED_TOOL_NAMES {
            let merged = auto_merged_group_schema(group, None).expect("merged schema");
            let m_props = merged["properties"].as_object().expect("merged properties");
            for entry in GROUPED_TOOL_DISPATCH.iter().filter(|e| e.group == group) {
                let raw = &legacy_by_name[entry.legacy_name];
                let norm = build_normalized_action_schema(entry, raw);
                let l_props = norm["properties"].as_object().expect("legacy properties");
                for (raw_key, l_spec) in l_props {
                    let key = grouped_key_for_legacy_param(entry.legacy_name, raw_key)
                        .unwrap_or(raw_key.as_str());
                    let m_spec = &m_props[key];
                    for min_key in ["minimum", "exclusiveMinimum", "minItems", "minLength"] {
                        if let Some(mv) = m_spec.get(min_key).and_then(Value::as_f64) {
                            let lv = l_spec.get(min_key).and_then(Value::as_f64).unwrap_or_else(|| {
                                panic!(
                                    "merged {group}.{key} kept {min_key}={mv} even though {}.{} has none",
                                    group, entry.action
                                )
                            });
                            assert!(
                                mv <= lv,
                                "merged {group}.{key} tightened {min_key}={mv} > {lv} ({}.{})",
                                group,
                                entry.action
                            );
                        }
                    }
                    for max_key in ["maximum", "exclusiveMaximum", "maxItems", "maxLength"] {
                        if let Some(mv) = m_spec.get(max_key).and_then(Value::as_f64) {
                            let lv = l_spec.get(max_key).and_then(Value::as_f64).unwrap_or_else(|| {
                                panic!(
                                    "merged {group}.{key} kept {max_key}={mv} even though {}.{} has none",
                                    group, entry.action
                                )
                            });
                            assert!(
                                mv >= lv,
                                "merged {group}.{key} tightened {max_key}={mv} < {lv} ({}.{})",
                                group,
                                entry.action
                            );
                        }
                    }
                }
            }
        }
        // Specific D19-01 counterexamples: mesh_create.points widens 2D/3D items cleanly.
        let mc = auto_merged_group_schema("mesh_create", None).expect("mesh_create merged");
        assert_eq!(mc["properties"]["points"]["minItems"], json!(2));
        assert!(mc["properties"]["points"].get("maxItems").is_none());
        assert_eq!(mc["properties"]["points"]["items"]["minItems"], json!(2));
        assert_eq!(mc["properties"]["points"]["items"]["maxItems"], json!(3));

        // D19-02 / #17: sdf_cutout is allowed on LowPoly (capped at 10,000 triangles) and LowMidPoly.
        assert!(is_action_allowed_for_tier(
            "mesh_edit",
            "sdf_cutout",
            GroupTypeFile::LowPoly
        ));
        assert!(is_action_allowed_for_tier(
            "mesh_edit",
            "sdf_cutout",
            GroupTypeFile::LowMidPoly
        ));

        // D19-03: spot-check fixed bounds and types.
        let cyl = describe_action("voxel", "fill_cylinder", None).expect("voxel fill_cylinder");
        assert_eq!(
            cyl["parameters"]["properties"]["radius"]["maximum"],
            json!(128.0)
        );
        let turn = describe_action("viewport", "render_turntable_gif", None)
            .expect("viewport render_turntable_gif");
        assert_eq!(
            turn["parameters"]["properties"]["gif_loop_count"]["type"],
            json!(["integer", "null"])
        );
        let shot = describe_action("viewport", "screenshot", None).expect("viewport screenshot");
        assert!(!shot["description"]
            .as_str()
            .unwrap_or("")
            .contains("lossless WebP"));
        assert!(shot["parameters"]["properties"]["quality"]["description"]
            .as_str()
            .unwrap_or("")
            .contains("WebP"));

        // D19-05: oneOf type hint in compact_action_signature.
        let prim_sig = compact_action_signature("mesh_create", "primitive", None)
            .expect("mesh_create primitive signature");
        assert!(
            prim_sig.contains("size(number|array)"),
            "expected oneOf hint in '{prim_sig}'"
        );

        // D19-06: describe_actions_batch deduplicates and rejects oversized batches.
        let dedup = describe_actions_batch(
            "project",
            &["export".into(), "export".into(), "new".into()],
            None,
        )
        .expect("dedup batch");
        assert_eq!(dedup["count"], json!(2));
        let too_many: Vec<String> = (0..65).map(|_| "new".to_string()).collect();
        assert!(describe_actions_batch("project", &too_many, None).is_err());

        // D19-06: describe and action extraction work inside args / args_json carriers.
        assert!(is_describe_action_call(
            "project",
            &json!({ "args": { "action": "describe" } })
        ));
        assert!(is_describe_action_call(
            "project",
            &json!({ "args_json": "{\"action\":\"describe\"}" })
        ));
        assert!(!is_describe_action_call(
            "project",
            &json!({ "args_json": "{not-json" })
        ));
        assert_eq!(
            extract_grouped_action(&json!({ "args_json": "{\"action\":\"export\"}" })),
            Some("export".to_string())
        );
    }

    #[test]
    fn wave2_mg10_and_dp12_rehomed_aliases_and_cloth_bone_grid_tier_filter() {
        // MG-10 / #17: all rehomed aliases resolve in describe_action while enforcing tier rules.
        let alias_cases = [
            ("voxel", "sdf_cutout", "mesh_edit", "sdf_cutout"),
            ("mesh_create", "sdf_cutout", "mesh_edit", "sdf_cutout"),
            (
                "mesh_create",
                "simulate_rope_whip",
                "character_rig",
                "simulate_rope_whip",
            ),
            (
                "character_anim",
                "scene_create_clip",
                "scene_anim",
                "create_clip",
            ),
            (
                "character_anim",
                "set_node_keyframe",
                "scene_anim",
                "set_node_keyframe",
            ),
            (
                "character_anim",
                "remove_node_keyframe",
                "scene_anim",
                "remove_node_keyframe",
            ),
        ];
        for (alias_group, alias_action, canon_group, canon_action) in alias_cases {
            let desc = describe_action(alias_group, alias_action, None)
                .expect("rehomed alias must resolve in describe_action");
            assert_eq!(desc["group"], json!(canon_group));
            assert_eq!(desc["action"], json!(canon_action));
        }
        let lp_sdf_desc = describe_action("mesh_edit", "sdf_cutout", Some(GroupTypeFile::LowPoly))
            .expect("sdf_cutout allowed on low-poly with 10k triangle ceiling");
        assert_eq!(
            lp_sdf_desc["parameters"]["properties"]["max_triangles"]["maximum"],
            json!(10_000)
        );
        assert!(
            describe_action("mesh_edit", "sdf_cutout", Some(GroupTypeFile::LowMidPoly)).is_ok(),
            "sdf_cutout must be allowed on low-mid-poly"
        );

        // DP-12: character_rig(create_bone_grid) filtered on low-poly in both Layer-1 and Layer-2.
        assert!(!is_action_allowed_for_tier(
            "character_rig",
            "create_bone_grid",
            GroupTypeFile::LowPoly
        ));
        assert!(is_action_allowed_for_tier(
            "character_rig",
            "create_bone_grid",
            GroupTypeFile::LowMidPoly
        ));
        assert!(describe_action(
            "character_rig",
            "create_bone_grid",
            Some(GroupTypeFile::LowPoly)
        )
        .is_err());
        assert!(describe_action(
            "character_rig",
            "create_bone_grid",
            Some(GroupTypeFile::LowMidPoly)
        )
        .is_ok());

        let low_tools =
            crate::tools::tool_definitions_for_modes_and_tier(&[], Some(GroupTypeFile::LowPoly));
        let rig_low = low_tools
            .iter()
            .find(|t| t["name"] == "character_rig")
            .expect("character_rig tool");
        let low_enum = rig_low["inputSchema"]["properties"]["action"]["enum"]
            .as_array()
            .expect("action enum");
        assert!(
            !low_enum.contains(&json!("create_bone_grid")),
            "create_bone_grid must be filtered out on low-poly"
        );

        let mid_tools =
            crate::tools::tool_definitions_for_modes_and_tier(&[], Some(GroupTypeFile::LowMidPoly));
        let rig_mid = mid_tools
            .iter()
            .find(|t| t["name"] == "character_rig")
            .expect("character_rig tool");
        let mid_enum = rig_mid["inputSchema"]["properties"]["action"]["enum"]
            .as_array()
            .expect("action enum");
        assert!(
            mid_enum.contains(&json!("create_bone_grid")),
            "create_bone_grid must remain enabled on low-mid-poly"
        );
    }

    #[test]
    fn dt1_describe_metadata_and_tiers_matrix_cover_all_domains_and_tiers() {
        let matrix = describe_tiers_json(Some(GroupTypeFile::MidPoly), Some("tessel"), None);
        assert_eq!(matrix["ok"], json!(true));
        assert_eq!(matrix["uri"], json!("tessel://tiers"));
        assert_eq!(matrix["tier_count"], json!(6));
        assert_eq!(matrix["active_type_file"], json!("mid-poly"));
        assert_eq!(matrix["workspace_kind"], json!("tessel"));
        assert_eq!(matrix["rejected_type_files"], json!(["high-poly"]));
        assert_eq!(
            matrix["by_type_file"]["low-poly"]["max_triangles_per_mesh"],
            json!(10_000)
        );
        assert_eq!(
            matrix["by_type_file"]["low-mid-poly"]["max_triangles_per_mesh"],
            json!(30_000)
        );
        assert_eq!(
            matrix["by_type_file"]["mid-poly"]["max_triangles_per_mesh"],
            json!(100_000)
        );
        assert_eq!(
            matrix["by_type_file"]["mid-high-poly"]["max_triangles_per_mesh"],
            json!(250_000)
        );
        assert_eq!(matrix["by_type_file"]["pixel"]["domain"], json!("pixel"));
        assert_eq!(matrix["by_type_file"]["voxel"]["domain"], json!("voxel"));

        let single = describe_tiers_json(None, None, Some(GroupTypeFile::Voxel));
        assert_eq!(single["type_file"], json!("voxel"));
        assert_eq!(
            single["spec"]["max_voxel_coord_abs"],
            json!(tessel_core::MAX_VOXEL_COORD_ABS)
        );

        // Verify describe_action emits domain, allowed_type_files, and tier_limits across all domains.
        let px = describe_action("pixel", "create_canvas", None).expect("pixel.create_canvas");
        assert_eq!(px["domain"], json!("pixel"));
        assert_eq!(px["allowed_type_files"], json!(["pixel"]));
        assert_eq!(
            px["tier_limits"]["pixel"]["max_canvas_dim"],
            json!(tessel_core::MAX_PIXEL_CANVAS_DIM)
        );

        let vx = describe_action("voxel", "fill_box", None).expect("voxel.fill_box");
        assert_eq!(vx["domain"], json!("voxel"));
        assert_eq!(vx["allowed_type_files"], json!(["voxel"]));
        assert_eq!(
            vx["tier_limits"]["voxel"]["max_voxel_coord_abs"],
            json!(tessel_core::MAX_VOXEL_COORD_ABS)
        );

        let sculpt = describe_action("mesh_edit", "sculpt_stroke", None).expect("sculpt_stroke");
        assert_eq!(sculpt["domain"], json!("poly"));
        assert_eq!(
            sculpt["allowed_type_files"],
            json!(["low-mid-poly", "mid-poly", "mid-high-poly"])
        );
        assert!(sculpt["tier_limits"].get("low-poly").is_none());
        assert_eq!(
            sculpt["tier_limits"]["mid-poly"]["max_triangles_per_mesh"],
            json!(100_000)
        );

        let grid = describe_action("character_rig", "create_bone_grid", None)
            .expect("character_rig.create_bone_grid");
        assert_eq!(grid["domain"], json!("rig"));
        assert_eq!(
            grid["allowed_type_files"],
            json!(["low-mid-poly", "mid-poly", "mid-high-poly"])
        );

        let biped = describe_action("character_rig", "apply_biped_rig", None)
            .expect("character_rig.apply_biped_rig");
        assert_eq!(biped["domain"], json!("rig"));
        assert_eq!(
            biped["allowed_type_files"],
            json!([
                "voxel",
                "low-poly",
                "low-mid-poly",
                "mid-poly",
                "mid-high-poly"
            ])
        );

        let proj =
            describe_action("project", "describe_tiers", None).expect("project.describe_tiers");
        assert_eq!(proj["domain"], json!("scene"));
        assert_eq!(proj["allowed_type_files"].as_array().map(Vec::len), Some(6));

        let grp = describe_group("mesh_edit", None).expect("describe_group mesh_edit");
        assert_eq!(grp["domain"], json!("poly"));
        let first_act = &grp["actions"][0];
        assert_eq!(first_act["domain"], json!("poly"));
        assert!(first_act["allowed_type_files"].is_array());
    }
}
