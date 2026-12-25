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
            match args.get("thin_walled") {
                None | Some(Value::Null) => {}
                Some(Value::Bool(tw)) => entry.thin_walled = *tw,
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'thin_walled' must be a boolean".into(),
                    ));
                }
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
            if let Some(raw_gp) = parse_opt_str(args, "group_path")? {
                let gp = tessel_core::GroupPath::new(raw_gp.trim())?;
                let main_gp = gp.studio_main_group().ok_or_else(|| {
                    AiError::InvalidArguments(format!(
                        "'group_path' for group palette must be under 'group-scenes/<main>', got '{}'",
                        gp.as_str()
                    ))
                })?;
                history.execute(
                    scene,
                    Command::SetGroupPaletteEntry {
                        group_path: main_gp.clone(),
                        index,
                        entry: Some(entry),
                    },
                )?;
                return Ok(json!({
                    "ok": true,
                    "group_path": main_gp.as_str(),
                    "palette_index": index.get(),
                    "name": name,
                    "alpha": color.a,
                    "hex": format!("#{:02X}{:02X}{:02X}", color.r, color.g, color.b),
                    "roughness": out_entry.roughness,
                    "metallic": out_entry.metallic,
                    "emissive": out_entry.emissive,
                    "transmission": out_entry.transmission,
                    "ior": out_entry.ior,
                    "thin_walled": out_entry.thin_walled,
                    "wrap_sss_strength": out_entry.wrap_sss_strength,
                    "sss_tint": out_entry.sss_tint,
                    "fresnel_fade_power": out_entry.fresnel_fade_power,
                    "dissolve_noise_scale": out_entry.dissolve_noise_scale,
                    "dissolve_threshold": out_entry.dissolve_threshold
                }));
            }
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
                "thin_walled": out_entry.thin_walled,
                "wrap_sss_strength": out_entry.wrap_sss_strength,
                "sss_tint": out_entry.sss_tint,
                "fresnel_fade_power": out_entry.fresnel_fade_power,
                "dissolve_noise_scale": out_entry.dissolve_noise_scale,
                "dissolve_threshold": out_entry.dissolve_threshold
            }))
        }
        "palette_set_material" => {
            let index = parse_palette_index(args, 0)?;
            let target_main_gp = match parse_opt_str(args, "group_path")? {
                None => None,
                Some(raw_gp) => {
                    let gp = tessel_core::GroupPath::new(raw_gp.trim())?;
                    let main_gp = gp.studio_main_group().ok_or_else(|| {
                        AiError::InvalidArguments(format!(
                            "'group_path' for group palette must be under 'group-scenes/<main>', got '{}'",
                            gp.as_str()
                        ))
                    })?;
                    Some(main_gp)
                }
            };
            let source_pal = target_main_gp
                .as_ref()
                .and_then(|mg| scene.group_palettes.get(mg))
                .unwrap_or(&scene.palette);
            let mut entry = source_pal.get(index).cloned().ok_or_else(|| {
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
            match args.get("thin_walled") {
                None | Some(Value::Null) => {}
                Some(Value::Bool(tw)) => entry.thin_walled = *tw,
                Some(_) => {
                    return Err(AiError::InvalidArguments(
                        "'thin_walled' must be a boolean".into(),
                    ));
                }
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
            if let Some(main_gp) = target_main_gp {
                history.execute(
                    scene,
                    Command::SetGroupPaletteEntry {
                        group_path: main_gp.clone(),
                        index,
                        entry: Some(entry),
                    },
                )?;
                return Ok(json!({
                    "ok": true,
                    "group_path": main_gp.as_str(),
                    "palette_index": index.get(),
                    "name": out_entry.name,
                    "roughness": out_entry.roughness,
                    "metallic": out_entry.metallic,
                    "emissive": out_entry.emissive,
                    "transmission": out_entry.transmission,
                    "ior": out_entry.ior,
                    "thin_walled": out_entry.thin_walled,
                    "wrap_sss_strength": out_entry.wrap_sss_strength,
                    "sss_tint": out_entry.sss_tint,
                    "fresnel_fade_power": out_entry.fresnel_fade_power,
                    "dissolve_noise_scale": out_entry.dissolve_noise_scale,
                    "dissolve_threshold": out_entry.dissolve_threshold
                }));
            }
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
                "thin_walled": out_entry.thin_walled,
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
        other => Err(AiError::UnknownTool(other.to_string())),
    }
}
