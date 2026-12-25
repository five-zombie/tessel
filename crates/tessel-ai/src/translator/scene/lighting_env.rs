#![allow(unused_imports, unused_variables)]

use std::path::Path;

use serde_json::{json, Value};
use tessel_core::{
    AppMode, Command, HistoryStack, NodeId, PaletteEntry, PaletteIndex, Rgba8, SceneState,
};

use super::{read_opt_bounded_f32, read_opt_rgb, SceneTranslateCtx};
use crate::error::AiError;
use crate::tools::ToolMode;
use crate::translator::helpers::*;
use crate::translator::{
    palette_summary_json, scene_summary_json_with_options, SceneInspectOptions,
};

pub(super) fn execute(
    name: &str,
    args: &Value,
    ctx: &mut SceneTranslateCtx<'_>,
) -> Result<Value, AiError> {
    let SceneTranslateCtx {
        scene,
        history,
        allowed_export_dir,
        tool_modes,
        active_workspace,
        target_group,
        ..
    } = ctx;
    let scene = &mut **scene;
    let history = &mut **history;
    let allowed_export_dir: &Path = allowed_export_dir;
    let tool_modes: &[ToolMode] = tool_modes;
    let active_workspace = *active_workspace;
    let target_group = *target_group;
    match name {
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

            crate::translator::guards::execute_node_creation(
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
                        crate::translator::glob_match(pat, &node.name)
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

            crate::translator::guards::execute_node_creation(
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
            let clay_opt = parse_opt_bool_opt(args, "structural_clay_only")?;
            if mode_opt.is_none() && draft_opt.is_none() && clay_opt.is_none() {
                return Err(AiError::InvalidArguments(
                    "provide 'mode', 'draft_mode', and/or 'structural_clay_only'".into(),
                ));
            }
            let mut cmds = Vec::with_capacity(3);
            if let Some(m) = mode_opt {
                cmds.push(Command::SetShadingMode(m));
            }
            if let Some(d) = draft_opt {
                cmds.push(Command::SetDraftMode(d));
            }
            if let Some(clay) = clay_opt {
                let mut cfg = scene.studio_render_config;
                cfg.structural_clay_only = clay;
                cmds.push(Command::SetStudioRenderConfig(cfg));
            }
            execute_commands(history, scene, cmds)?;
            Ok(json!({
                "ok": true,
                "shading_mode": scene.shading_mode,
                "draft_mode": scene.draft_mode,
                "structural_clay_only": scene.studio_render_config.structural_clay_only
            }))
        }
        "viewport_set_view_renderer" => {
            let active_opt = parse_opt_bool_opt(args, "active")?;
            let clay_opt = parse_opt_bool_opt(args, "structural_clay_only")?;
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
            if active_opt.is_none() && helper_opt.is_none() && clay_opt.is_none() {
                return Err(AiError::InvalidArguments(
                    "provide 'active' (boolean), 'helper' ('camera_walk_noclip' | 'spawn_character_helper'), and/or 'structural_clay_only' (boolean)".into(),
                ));
            }
            let next_active = active_opt.unwrap_or(scene.view_renderer.active);
            let mut cmds = Vec::with_capacity(3);
            if let Some(clay) = clay_opt {
                let mut cfg = scene.studio_render_config;
                cfg.structural_clay_only = clay;
                if scene.view_renderer.active {
                    cmds.push(Command::SetViewRenderer {
                        active: false,
                        helper: None,
                    });
                    cmds.push(Command::SetStudioRenderConfig(cfg));
                    if next_active || helper_opt.is_some() {
                        cmds.push(Command::SetViewRenderer {
                            active: next_active,
                            helper: helper_opt,
                        });
                    }
                } else {
                    cmds.push(Command::SetStudioRenderConfig(cfg));
                    if active_opt.is_some() || helper_opt.is_some() {
                        cmds.push(Command::SetViewRenderer {
                            active: next_active,
                            helper: helper_opt,
                        });
                    }
                }
            } else {
                cmds.push(Command::SetViewRenderer {
                    active: next_active,
                    helper: helper_opt,
                });
            }
            execute_commands(history, scene, cmds)?;
            Ok(json!({
                "ok": true,
                "active": scene.view_renderer.active,
                "read_only": scene.view_renderer.is_read_only(),
                "active_helper": scene.view_renderer.active_helper,
                "structural_clay_only": scene.studio_render_config.structural_clay_only,
                "effective_structural_clay": scene.studio_render_config.structural_clay_only
                    && !scene.view_renderer.active
            }))
        }
        "viewport_solo_group" => {
            let group_opt = match parse_opt_str(args, "group_path")?
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                None => None,
                Some(raw) => Some(tessel_core::GroupPath::new(raw)?),
            };
            history.execute(scene, Command::SetSoloGroup(group_opt))?;
            Ok(json!({
                "ok": true,
                "solo_group": scene.solo_group.as_ref().map(|g| g.as_str()),
            }))
        }
        "viewport_set_section_plane" => {
            let axis_opt = parse_opt_str(args, "axis")?
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let origin_opt = parse_opt_vec3(args, "origin")?;
            let normal_opt = parse_opt_vec3(args, "normal")?;
            let enabled_opt = parse_opt_bool_opt(args, "enabled")?;
            let has_geom_args = axis_opt.is_some() || origin_opt.is_some() || normal_opt.is_some();
            if enabled_opt.is_none() && !has_geom_args {
                return Err(AiError::InvalidArguments(
                    "provide 'enabled' (boolean), 'axis' (+ optional 'offset'), and/or 'origin'/'normal'".into(),
                ));
            }
            let enabled = enabled_opt.unwrap_or(has_geom_args);
            let next_plane = if let Some(axis) = axis_opt {
                let offset = parse_opt_f32_finite(args, "offset", 0.0)?;
                tessel_core::SectionPlaneState::from_axis(axis, offset, enabled).map_err(|_| {
                    AiError::InvalidArguments(format!(
                        "unsupported section plane axis '{axis}'; expected x|-x|y|-y|z|-z"
                    ))
                })?
            } else {
                let mut plane = scene.section_plane;
                plane.enabled = enabled;
                if let Some(o) = origin_opt {
                    plane.origin = o.to_array();
                }
                if let Some(n) = normal_opt {
                    plane.normal = n.to_array();
                }
                plane.validated().map_err(|_| {
                    AiError::InvalidArguments(
                        "section plane 'origin' and non-zero 'normal' must be finite".into(),
                    )
                })?
            };
            history.execute(scene, Command::SetSectionPlane(next_plane))?;
            Ok(json!({
                "ok": true,
                "section_plane": scene.section_plane,
                "plane_equation": scene.section_plane.plane_equation(),
            }))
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
        "scene_scenario" => {
            let sub = parse_opt_str(args, "action")?
                .or(parse_opt_str(args, "scenario_action")?)
                .unwrap_or("list");
            match sub {
                "list" => {
                    let list: Vec<Value> = scene
                        .studio_scenarios
                        .scenarios
                        .values()
                        .map(|sc| {
                            json!({
                                "name": sc.name,
                                "active": scene.studio_scenarios.active_scenario.as_deref() == Some(sc.name.as_str()),
                                "has_lighting": sc.lighting.is_some(),
                                "has_environment": sc.environment.is_some(),
                                "has_post_process": sc.post_process.is_some(),
                                "group_visibility_count": sc.group_visibility.len(),
                                "group_material_override_count": sc.group_material_overrides.len(),
                            })
                        })
                        .collect();
                    Ok(json!({
                        "ok": true,
                        "action": "list",
                        "active_scenario": scene.studio_scenarios.active_scenario,
                        "count": list.len(),
                        "scenarios": list
                    }))
                }
                "apply" => {
                    let raw_name = parse_opt_str(args, "name")?.ok_or_else(|| {
                        AiError::InvalidArguments("missing 'name' for scene_scenario apply".into())
                    })?;
                    let name = raw_name.trim().to_string();
                    history.execute(scene, Command::SetActiveStudioScenario(Some(name.clone())))?;
                    Ok(json!({
                        "ok": true,
                        "action": "apply",
                        "active_scenario": scene.studio_scenarios.active_scenario
                    }))
                }
                "reset" => {
                    history.execute(scene, Command::SetActiveStudioScenario(None))?;
                    Ok(json!({
                        "ok": true,
                        "action": "reset",
                        "active_scenario": Value::Null
                    }))
                }
                "delete" => {
                    let raw_name = parse_opt_str(args, "name")?.ok_or_else(|| {
                        AiError::InvalidArguments("missing 'name' for scene_scenario delete".into())
                    })?;
                    let name = raw_name.trim().to_string();
                    history.execute(
                        scene,
                        Command::RemoveStudioScenario { name: name.clone() },
                    )?;
                    Ok(json!({
                        "ok": true,
                        "action": "delete",
                        "deleted": name,
                        "active_scenario": scene.studio_scenarios.active_scenario
                    }))
                }
                "save" => {
                    let preset_name = parse_opt_str(args, "preset")?;
                    let capture_current = parse_opt_bool_default(args, "capture_current", false)?;
                    let apply_now = parse_opt_bool_default(args, "apply", false)?;
                    let raw_name = parse_opt_str(args, "name")?
                        .or(preset_name)
                        .ok_or_else(|| {
                            AiError::InvalidArguments(
                                "missing 'name' (or 'preset') for scene_scenario save".into(),
                            )
                        })?;
                    let name = raw_name.trim().to_string();
                    if name.is_empty() {
                        return Err(AiError::InvalidArguments("'name' cannot be empty".into()));
                    }
                    let mut scenario = if let Some(p) = preset_name {
                        let mut base = tessel_core::StudioScenario::preset(p).ok_or_else(|| {
                            AiError::InvalidArguments(format!(
                                "unknown scenario preset '{p}'; expected day|sunset|night|rain"
                            ))
                        })?;
                        base.name = name.clone();
                        base
                    } else if let Some(existing) = scene.studio_scenarios.scenarios.get(&name) {
                        existing.clone()
                    } else {
                        tessel_core::StudioScenario::new(name.clone())
                    };
                    if capture_current {
                        scenario.light_azimuth = Some(scene.light_azimuth);
                        scenario.light_elevation = Some(scene.light_elevation);
                        scenario.lighting = Some(scene.lighting);
                        scenario.environment = Some(scene.environment);
                        scenario.post_process = Some(scene.post_process);
                    }
                    if let Some(az) = args.get("azimuth_deg").and_then(Value::as_f64) {
                        scenario.light_azimuth = Some((az as f32).to_radians());
                    }
                    if let Some(el) = args.get("elevation_deg").and_then(Value::as_f64) {
                        scenario.light_elevation = Some((el as f32).to_radians());
                    }
                    if let Some(ki) = read_opt_bounded_f32(args, "key_intensity", 0.0, 3.0)? {
                        let mut l = scenario.lighting.unwrap_or(scene.lighting);
                        l.key_intensity = ki;
                        scenario.lighting = Some(l);
                    }
                    if let Some(ai) = read_opt_bounded_f32(args, "ambient_intensity", 0.0, 2.0)? {
                        let mut l = scenario.lighting.unwrap_or(scene.lighting);
                        l.ambient_intensity = ai;
                        scenario.lighting = Some(l);
                    }
                    if let Some(exp) = read_opt_bounded_f32(args, "exposure", 0.1, 4.0)? {
                        let mut pp = scenario.post_process.unwrap_or(scene.post_process);
                        pp.exposure = exp;
                        scenario.post_process = Some(pp);
                    }
                    if let Some(fog) = parse_opt_bool_opt(args, "fog_enabled")? {
                        let mut pp = scenario.post_process.unwrap_or(scene.post_process);
                        pp.fog_enabled = fog;
                        scenario.post_process = Some(pp);
                    }
                    if let Some(vis_obj) = args.get("group_visibility").and_then(Value::as_object) {
                        for (raw_gp, v) in vis_obj {
                            let gp = tessel_core::GroupPath::new(raw_gp.trim())?;
                            let vis = v.as_bool().ok_or_else(|| {
                                AiError::InvalidArguments(format!(
                                    "group_visibility['{raw_gp}'] must be a boolean"
                                ))
                            })?;
                            scenario.group_visibility.insert(gp, vis);
                        }
                    }
                    if let Some(mat_obj) = args
                        .get("group_material_overrides")
                        .and_then(Value::as_object)
                    {
                        for (raw_gp, v) in mat_obj {
                            let gp = tessel_core::GroupPath::new(raw_gp.trim())?;
                            let mut ov = tessel_core::NodeMaterialOverride::default();
                            if let Some(rgb) = read_opt_rgb(v, "color_tint", 0.0, 2.0)? {
                                ov.color_tint = rgb;
                            }
                            if let Some(ro) = read_opt_bounded_f32(v, "roughness_offset", -1.0, 1.0)?
                            {
                                ov.roughness_offset = ro;
                            }
                            if let Some(sss) =
                                read_opt_bounded_f32(v, "wrap_sss_strength", 0.0, 1.0)?
                            {
                                ov.wrap_sss_strength = sss;
                            }
                            if let Some(dt) =
                                read_opt_bounded_f32(v, "dissolve_threshold", 0.0, 1.0)?
                            {
                                ov.dissolve_threshold = dt;
                            }
                            scenario.group_material_overrides.insert(gp, ov.validated()?);
                        }
                    }

                    let saved_name = scenario.name.clone();
                    if apply_now {
                        history.execute(
                            scene,
                            Command::Transaction(vec![
                                Command::UpsertStudioScenario(Box::new(scenario)),
                                Command::SetActiveStudioScenario(Some(saved_name.clone())),
                            ]),
                        )?;
                    } else {
                        history.execute(scene, Command::UpsertStudioScenario(Box::new(scenario)))?;
                    }
                    Ok(json!({
                        "ok": true,
                        "action": "save",
                        "name": saved_name,
                        "active_scenario": scene.studio_scenarios.active_scenario,
                        "scenario_count": scene.studio_scenarios.scenarios.len()
                    }))
                }
                other => Err(AiError::InvalidArguments(format!(
                    "unsupported scene_scenario action '{other}'; expected save|apply|list|delete|reset"
                ))),
            }
        }
        other => Err(AiError::UnknownTool(other.to_string())),
    }
}

/// Applies shared viewport background & sky arguments for both `scene_set_environment`
/// and `viewport_set_background` (`B2`).
pub(super) fn apply_environment_background_args(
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

pub(super) fn parse_sky_preset_value(val: &Value) -> Result<tessel_core::SkyPreset, AiError> {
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

pub(super) fn apply_sky_color_and_glow_overrides(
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

pub(super) fn apply_sky_preset_and_colors(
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
pub(super) fn apply_environment_ibl_and_hemisphere_args(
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

pub(super) fn parse_scene_light_kind_value(
    val: &Value,
) -> Result<tessel_core::SceneLightKind, AiError> {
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

pub(super) fn parse_hex_srgb_rgb(raw: &str) -> Result<[f32; 3], AiError> {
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

pub(super) fn apply_scene_light_args(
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

pub(super) fn parse_opt_light_local_rotation(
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

pub(super) fn scene_light_entry_json(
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
