#![allow(unused_imports, unused_variables)]
use std::collections::BTreeMap;

use glam::{Mat4, Vec3};
use serde_json::{json, Value};
use tessel_core::{AutoSkinSolver, SceneState};

use crate::error::IoError;
use crate::gltf::helpers::*;
use crate::ExportOptions;

pub(super) struct RigAnimCtx<'a> {
    pub export_rig: &'a Option<tessel_core::CharacterRig>,
    pub scene: &'a SceneState,
    pub opts: &'a ExportOptions,
    pub scale: f32,
    pub up_rot: glam::Quat,
    pub pivot_shift: Vec3,
    pub node_is_skinned: &'a dyn Fn(tessel_core::NodeId) -> bool,
    pub group_to_gltf: &'a BTreeMap<tessel_core::NodeId, usize>,
    pub scene_node_to_gltf: &'a BTreeMap<tessel_core::NodeId, usize>,
    pub morphed_order: &'a [tessel_core::NodeId],
    pub morph_base_node: usize,
    pub nodes: &'a mut Vec<Value>,
    pub root_nodes: &'a mut Vec<usize>,
    pub bone_to_node: &'a mut BTreeMap<tessel_core::BoneId, usize>,
    pub animations: &'a mut Vec<Value>,
    pub bin: &'a mut Vec<u8>,
    pub buffer_views: &'a mut Vec<Value>,
    pub accessors: &'a mut Vec<Value>,
    pub push_view: &'a super::PushViewFn<'a>,
}

pub(super) fn emit_rig_and_animations(ctx: RigAnimCtx<'_>) -> Result<(), IoError> {
    let RigAnimCtx {
        export_rig,
        scene,
        opts,
        scale,
        up_rot,
        pivot_shift,
        node_is_skinned,
        group_to_gltf,
        scene_node_to_gltf,
        morphed_order,
        morph_base_node,
        nodes,
        root_nodes,
        bone_to_node,
        animations,
        bin,
        buffer_views,
        accessors,
        push_view,
    } = ctx;
    let push_view =
        |bin: &mut Vec<u8>, views: &mut Vec<Value>, bytes: &[u8], target: Option<u32>| {
            push_view(bin, views, bytes, target)
        };
    if let Some(rig) = &export_rig {
        for bone in &rig.bones {
            let node_idx = nodes.len();
            bone_to_node.insert(bone.id, node_idx);
            let t = bone.rest_local.translation * scale;
            let r = tessel_core::safe_quat_normalize(bone.rest_local.rotation).to_array();
            let s = bone.rest_local.scale.to_array();
            let mut bnode = json!({
                "name": bone.name,
                "translation": [t.x, t.y, t.z],
                "rotation": r,
                "scale": s
            });
            let mut extras = serde_json::Map::new();
            if let Some(col) = &bone.physics_collider {
                let col_json = match col {
                    tessel_core::BoneColliderMeta::Capsule { radius, height } => json!({
                        "shape": "capsule",
                        "radius": radius * scale,
                        "height": height * scale
                    }),
                    tessel_core::BoneColliderMeta::Box { half_extents } => json!({
                        "shape": "box",
                        "half_extents": [
                            half_extents[0] * scale,
                            half_extents[1] * scale,
                            half_extents[2] * scale
                        ]
                    }),
                };
                extras.insert("physics_collider".to_string(), col_json);
            }
            let bone_sockets: Vec<Value> = rig
                .sockets
                .iter()
                .filter(|sock| sock.bone_id == bone.id)
                .map(|sock| {
                    json!({
                        "name": sock.name,
                        "translation": (sock.local_offset.translation * scale).to_array(),
                        "rotation": tessel_core::safe_quat_normalize(sock.local_offset.rotation).to_array(),
                        "scale": sock.local_offset.scale.to_array()
                    })
                })
                .collect();
            if !bone_sockets.is_empty() {
                extras.insert("sockets".to_string(), Value::Array(bone_sockets));
            }
            if !extras.is_empty() {
                bnode["extras"] = Value::Object(extras);
            }
            nodes.push(bnode);
        }

        for bone in &rig.bones {
            let child_idx = bone_to_node[&bone.id];
            match bone.parent.and_then(|pid| bone_to_node.get(&pid).copied()) {
                Some(parent_idx) => {
                    let children = nodes[parent_idx].as_object_mut().and_then(|obj| {
                        obj.entry("children")
                            .or_insert_with(|| json!([]))
                            .as_array_mut()
                    });
                    if let Some(arr) = children {
                        arr.push(json!(child_idx));
                    }
                }
                None => root_nodes.push(child_idx),
            }
        }

        for (clip_idx, raw_clip) in rig.animations.iter().enumerate() {
            let baked_clip;
            let clip = if let Some(fps) = raw_clip.stepped_fps {
                baked_clip = raw_clip.bake_stepped(fps);
                &baked_clip
            } else {
                raw_clip
            };
            let mut samplers: Vec<Value> = Vec::new();
            let mut channels: Vec<Value> = Vec::new();

            let non_inheriting_bones: std::collections::BTreeSet<tessel_core::BoneId> = rig
                .bones
                .iter()
                .filter(|b| b.parent.is_some() && (!b.inherit_rotation || !b.inherit_scale))
                .map(|b| b.id)
                .collect();

            for ch in &clip.channels {
                if non_inheriting_bones.contains(&ch.bone_id) {
                    continue;
                }
                let Some(&target_node) = bone_to_node.get(&ch.bone_id) else {
                    continue;
                };
                if ch.keyframes.is_empty() {
                    continue;
                }
                let raw_times: Vec<f32> = ch.keyframes.iter().map(|k| k.time_secs).collect();
                let raw_interps: Vec<tessel_core::KeyframeInterpolation> =
                    ch.keyframes.iter().map(|k| k.interpolation).collect();
                let is_cubic = ch.keyframes.len() >= 2
                    && raw_interps.iter().copied().any(is_cubic_interpolation);
                let has_mixed_step =
                    is_cubic && raw_interps.contains(&tessel_core::KeyframeInterpolation::Step);
                let (times, interps, kf_indices): (
                    Vec<f32>,
                    Vec<tessel_core::KeyframeInterpolation>,
                    Vec<usize>,
                ) = if has_mixed_step {
                    let idx_list: Vec<usize> = (0..ch.keyframes.len()).collect();
                    expand_mixed_step_keyframes(&raw_times, &raw_interps, &idx_list)
                } else {
                    (raw_times, raw_interps, (0..ch.keyframes.len()).collect())
                };
                let min_t = times.iter().copied().fold(f32::INFINITY, f32::min);
                let max_t = times.iter().copied().fold(f32::NEG_INFINITY, f32::max);

                let time_bv = push_view(
                    &mut *bin,
                    &mut *buffer_views,
                    bytemuck::cast_slice(&times),
                    None,
                );
                let time_acc = accessors.len();
                accessors.push(json!({
                    "bufferView": time_bv,
                    "componentType": 5126,
                    "count": times.len(),
                    "type": "SCALAR",
                    "min": [min_t],
                    "max": [max_t]
                }));

                let interp_mode = if is_cubic {
                    "CUBICSPLINE"
                } else if interps
                    .iter()
                    .all(|&i| i == tessel_core::KeyframeInterpolation::Step)
                {
                    "STEP"
                } else {
                    "LINEAR"
                };

                let rest = rig.bones.iter().find(|b| b.id == ch.bone_id);
                let rest_r = rest
                    .map(|b| b.rest_local.rotation)
                    .unwrap_or(glam::Quat::IDENTITY);
                let raw_rots: Vec<[f32; 4]> = kf_indices
                    .iter()
                    .map(|&idx| {
                        tessel_core::safe_quat_normalize(rest_r * ch.keyframes[idx].rotation)
                            .to_array()
                    })
                    .collect();
                let rots: Vec<[f32; 4]> = if is_cubic {
                    let aligned = align_quat_hemispheres(raw_rots);
                    pack_cubicspline(&times, &interps, &aligned)
                } else {
                    raw_rots
                };
                let rot_bv = push_view(
                    &mut *bin,
                    &mut *buffer_views,
                    bytemuck::cast_slice(&rots),
                    None,
                );
                let rot_acc = accessors.len();
                accessors.push(json!({
                    "bufferView": rot_bv,
                    "componentType": 5126,
                    "count": rots.len(),
                    "type": "VEC4"
                }));

                let sampler_idx = samplers.len();
                samplers.push(json!({
                    "input": time_acc,
                    "interpolation": interp_mode,
                    "output": rot_acc
                }));
                channels.push(json!({
                    "sampler": sampler_idx,
                    "target": { "node": target_node, "path": "rotation" }
                }));

                // Keyframe translation is an offset added to the rest pose
                // (rig.rs pose composition); export absolute local values so
                // external players match the viewport. Skipped when all zero
                // to keep rotation-only clips byte-identical.
                let rest = rig.bones.iter().find(|b| b.id == ch.bone_id);
                let rest_t = rest.map(|b| b.rest_local.translation).unwrap_or(Vec3::ZERO);
                if ch.keyframes.iter().any(|k| k.translation != Vec3::ZERO) {
                    let raw_trans: Vec<[f32; 3]> = kf_indices
                        .iter()
                        .map(|&idx| ((rest_t + ch.keyframes[idx].translation) * scale).to_array())
                        .collect();
                    let trans: Vec<[f32; 3]> = if is_cubic {
                        pack_cubicspline(&times, &interps, &raw_trans)
                    } else {
                        raw_trans
                    };
                    let trans_bv = push_view(
                        &mut *bin,
                        &mut *buffer_views,
                        bytemuck::cast_slice(&trans),
                        None,
                    );
                    let trans_acc = accessors.len();
                    accessors.push(json!({
                        "bufferView": trans_bv,
                        "componentType": 5126,
                        "count": trans.len(),
                        "type": "VEC3"
                    }));
                    let sampler_idx = samplers.len();
                    samplers.push(json!({
                        "input": time_acc,
                        "interpolation": interp_mode,
                        "output": trans_acc
                    }));
                    channels.push(json!({
                        "sampler": sampler_idx,
                        "target": { "node": target_node, "path": "translation" }
                    }));
                }

                // Keyframe scale multiplies the rest scale; same skip rule.
                let rest_s = rest.map(|b| b.rest_local.scale).unwrap_or(Vec3::ONE);
                if ch.keyframes.iter().any(|k| k.scale != Vec3::ONE) {
                    let raw_scales: Vec<[f32; 3]> = kf_indices
                        .iter()
                        .map(|&idx| (rest_s * ch.keyframes[idx].scale).to_array())
                        .collect();
                    let scales: Vec<[f32; 3]> = if is_cubic {
                        pack_cubicspline(&times, &interps, &raw_scales)
                    } else {
                        raw_scales
                    };
                    let scale_bv = push_view(
                        &mut *bin,
                        &mut *buffer_views,
                        bytemuck::cast_slice(&scales),
                        None,
                    );
                    let scale_acc = accessors.len();
                    accessors.push(json!({
                        "bufferView": scale_bv,
                        "componentType": 5126,
                        "count": scales.len(),
                        "type": "VEC3"
                    }));
                    let sampler_idx = samplers.len();
                    samplers.push(json!({
                        "input": time_acc,
                        "interpolation": interp_mode,
                        "output": scale_acc
                    }));
                    channels.push(json!({
                        "sampler": sampler_idx,
                        "target": { "node": target_node, "path": "scale" }
                    }));
                }
            }

            // Compensate glTF always-inherit hierarchy for bones with `!inherit_rotation` or
            // `!inherit_scale` by sampling `world_pose_matrices` and backing out parent world TRS.
            if !non_inheriting_bones.is_empty() && !clip.channels.is_empty() {
                let duration = if clip.duration_secs.is_finite() {
                    clip.duration_secs.clamp(0.05, 600.0)
                } else {
                    1.0
                };
                let steps = ((duration * 24.0).round() as usize).clamp(1, 2048);
                let mut sim = rig.clone();
                sim.clip_layers.clear();
                sim.active_animation = clip_idx;
                let mut times = Vec::with_capacity(steps + 1);
                let mut per_bone_t: BTreeMap<tessel_core::BoneId, Vec<[f32; 3]>> = BTreeMap::new();
                let mut per_bone_r: BTreeMap<tessel_core::BoneId, Vec<[f32; 4]>> = BTreeMap::new();
                let mut per_bone_s: BTreeMap<tessel_core::BoneId, Vec<[f32; 3]>> = BTreeMap::new();
                for step in 0..=steps {
                    let t = if step == steps {
                        duration
                    } else {
                        (step as f32 / steps as f32) * duration
                    };
                    times.push(t);
                    sim.playback_time = t;
                    sim.apply_active_animation();
                    let world_mats = sim.world_pose_matrices();
                    for &bid in &non_inheriting_bones {
                        let Some(bone) = sim.bone(bid) else {
                            continue;
                        };
                        let Some(&wmat) = world_mats.get(&bid) else {
                            continue;
                        };
                        let parent_inv = bone
                            .parent
                            .and_then(|pid| world_mats.get(&pid))
                            .filter(|pm| pm.determinant().abs() > 1e-8)
                            .map(|pm| pm.inverse())
                            .unwrap_or(glam::Mat4::IDENTITY);
                        let local_mat = parent_inv * wmat;
                        let (ls, lr, lt) = tessel_core::safe_decompose_trs(local_mat);
                        per_bone_t
                            .entry(bid)
                            .or_default()
                            .push((lt * scale).to_array());
                        per_bone_r
                            .entry(bid)
                            .or_default()
                            .push(tessel_core::safe_quat_normalize(lr).to_array());
                        per_bone_s.entry(bid).or_default().push(ls.to_array());
                    }
                }
                let min_t = times.iter().copied().fold(f32::INFINITY, f32::min);
                let max_t = times.iter().copied().fold(f32::NEG_INFINITY, f32::max);
                let time_bv = push_view(
                    &mut *bin,
                    &mut *buffer_views,
                    bytemuck::cast_slice(&times),
                    None,
                );
                let time_acc = accessors.len();
                accessors.push(json!({
                    "bufferView": time_bv,
                    "componentType": 5126,
                    "count": times.len(),
                    "type": "SCALAR",
                    "min": [min_t],
                    "max": [max_t]
                }));
                for &bid in &non_inheriting_bones {
                    let Some(&target_node) = bone_to_node.get(&bid) else {
                        continue;
                    };
                    if let Some(rots) = per_bone_r.get(&bid) {
                        let bv = push_view(
                            &mut *bin,
                            &mut *buffer_views,
                            bytemuck::cast_slice(rots),
                            None,
                        );
                        let acc = accessors.len();
                        accessors.push(json!({
                            "bufferView": bv, "componentType": 5126,
                            "count": rots.len(), "type": "VEC4"
                        }));
                        let s_idx = samplers.len();
                        samplers.push(json!({
                            "input": time_acc, "interpolation": "LINEAR", "output": acc
                        }));
                        channels.push(json!({
                            "sampler": s_idx,
                            "target": { "node": target_node, "path": "rotation" }
                        }));
                    }
                    if let Some(trans) = per_bone_t.get(&bid) {
                        let bv = push_view(
                            &mut *bin,
                            &mut *buffer_views,
                            bytemuck::cast_slice(trans),
                            None,
                        );
                        let acc = accessors.len();
                        accessors.push(json!({
                            "bufferView": bv, "componentType": 5126,
                            "count": trans.len(), "type": "VEC3"
                        }));
                        let s_idx = samplers.len();
                        samplers.push(json!({
                            "input": time_acc, "interpolation": "LINEAR", "output": acc
                        }));
                        channels.push(json!({
                            "sampler": s_idx,
                            "target": { "node": target_node, "path": "translation" }
                        }));
                    }
                    if let Some(scales) = per_bone_s.get(&bid) {
                        let bv = push_view(
                            &mut *bin,
                            &mut *buffer_views,
                            bytemuck::cast_slice(scales),
                            None,
                        );
                        let acc = accessors.len();
                        accessors.push(json!({
                            "bufferView": bv, "componentType": 5126,
                            "count": scales.len(), "type": "VEC3"
                        }));
                        let s_idx = samplers.len();
                        samplers.push(json!({
                            "input": time_acc, "interpolation": "LINEAR", "output": acc
                        }));
                        channels.push(json!({
                            "sampler": s_idx,
                            "target": { "node": target_node, "path": "scale" }
                        }));
                    }
                }
            }

            // Morph weight tracks: one channel per animated mesh node. The
            // output holds the FULL weight array per keyframe (all targets,
            // missing tracks read as their sampled value or 0.0), matching
            // the glTF "weights" path layout.
            let mut tracks_by_node: BTreeMap<
                tessel_core::NodeId,
                Vec<&tessel_core::MorphWeightTrack>,
            > = BTreeMap::new();
            for track in &clip.morph_tracks {
                if !track.keys.is_empty() {
                    tracks_by_node.entry(track.node).or_default().push(track);
                }
            }
            for (mnode, tracks) in &tracks_by_node {
                let Some(pos) = morphed_order.iter().position(|id| id == mnode) else {
                    continue;
                };
                let Some(mesh) = scene.lowpoly_meshes.get(mnode) else {
                    continue;
                };
                if mesh.morphs.is_empty() {
                    continue;
                }
                let mut times: Vec<f32> = tracks
                    .iter()
                    .flat_map(|t| t.keys.iter().map(|k| k.time_secs))
                    .collect();
                times.sort_by(f32::total_cmp);
                times.dedup_by(|a, b| (*a - *b).abs() <= 1e-3);
                let mut out: Vec<f32> = Vec::with_capacity(times.len() * mesh.morphs.len());
                for t in &times {
                    for morph in &mesh.morphs {
                        let w = tracks
                            .iter()
                            .find(|tr| tr.target == morph.name)
                            .map(|tr| sample_morph_keys(&tr.keys, *t))
                            .unwrap_or(0.0);
                        out.push(if w.is_finite() { w } else { 0.0 });
                    }
                }
                let min_t = times.iter().copied().fold(f32::INFINITY, f32::min);
                let max_t = times.iter().copied().fold(f32::NEG_INFINITY, f32::max);
                let time_bv = push_view(
                    &mut *bin,
                    &mut *buffer_views,
                    bytemuck::cast_slice(&times),
                    None,
                );
                let time_acc = accessors.len();
                accessors.push(json!({
                    "bufferView": time_bv,
                    "componentType": 5126,
                    "count": times.len(),
                    "type": "SCALAR",
                    "min": [min_t],
                    "max": [max_t]
                }));
                let out_bv = push_view(
                    &mut *bin,
                    &mut *buffer_views,
                    bytemuck::cast_slice(&out),
                    None,
                );
                let out_acc = accessors.len();
                accessors.push(json!({
                    "bufferView": out_bv,
                    "componentType": 5126,
                    "count": out.len(),
                    "type": "SCALAR"
                }));
                let sampler_idx = samplers.len();
                samplers.push(json!({
                    "input": time_acc,
                    "interpolation": "LINEAR",
                    "output": out_acc
                }));
                channels.push(json!({
                    "sampler": sampler_idx,
                    "target": { "node": morph_base_node + pos, "path": "weights" }
                }));
            }

            // Determine nodes that combine multiple TRS/visibility track types so we emit at most
            // one glTF 2.0 channel per `(node, path)` (glTF 2.0 §3.7.3.1 forbids duplicates).
            let vis_nodes: std::collections::BTreeSet<tessel_core::NodeId> = clip
                .visibility_tracks
                .iter()
                .filter(|t| !t.keys.is_empty())
                .map(|t| t.node)
                .collect();
            let ps_nodes: std::collections::BTreeSet<tessel_core::NodeId> = clip
                .parent_switch_tracks
                .iter()
                .filter(|t| !t.keys.is_empty())
                .map(|t| t.node)
                .collect();
            let nt_nodes: std::collections::BTreeSet<tessel_core::NodeId> = clip
                .node_transform_tracks
                .iter()
                .filter(|t| !t.keyframes.is_empty())
                .map(|t| t.node)
                .collect();
            let combined_nodes: std::collections::BTreeSet<tessel_core::NodeId> = vis_nodes
                .iter()
                .chain(ps_nodes.iter())
                .chain(nt_nodes.iter())
                .copied()
                .filter(|nid| {
                    let count = usize::from(vis_nodes.contains(nid))
                        + usize::from(ps_nodes.contains(nid))
                        + usize::from(nt_nodes.contains(nid));
                    count >= 2
                })
                .collect();

            // Export standalone per-node visibility tracks as STEP-interpolated scale [0,0,0] / base_scale.
            for vis_track in &clip.visibility_tracks {
                if vis_track.keys.is_empty() || combined_nodes.contains(&vis_track.node) {
                    continue;
                }
                let Some(&target_gltf_node) = scene_node_to_gltf.get(&vis_track.node) else {
                    continue;
                };
                let base_scale = if group_to_gltf.contains_key(&vis_track.node) {
                    scene
                        .nodes
                        .get(&vis_track.node)
                        .map(|n| n.transform.scale)
                        .unwrap_or(Vec3::ONE)
                } else {
                    Vec3::ONE
                };
                let times: Vec<f32> = vis_track.keys.iter().map(|k| k.time_secs).collect();
                let scales: Vec<[f32; 3]> = vis_track
                    .keys
                    .iter()
                    .map(|k| {
                        if k.visible {
                            base_scale.to_array()
                        } else {
                            [0.0, 0.0, 0.0]
                        }
                    })
                    .collect();
                let min_t = times.iter().copied().fold(f32::INFINITY, f32::min);
                let max_t = times.iter().copied().fold(f32::NEG_INFINITY, f32::max);
                let time_bv = push_view(
                    &mut *bin,
                    &mut *buffer_views,
                    bytemuck::cast_slice(&times),
                    None,
                );
                let time_acc = accessors.len();
                accessors.push(json!({
                    "bufferView": time_bv,
                    "componentType": 5126,
                    "count": times.len(),
                    "type": "SCALAR",
                    "min": [min_t],
                    "max": [max_t]
                }));
                let scale_bv = push_view(
                    &mut *bin,
                    &mut *buffer_views,
                    bytemuck::cast_slice(&scales),
                    None,
                );
                let scale_acc = accessors.len();
                accessors.push(json!({
                    "bufferView": scale_bv,
                    "componentType": 5126,
                    "count": scales.len(),
                    "type": "VEC3"
                }));
                let sampler_idx = samplers.len();
                samplers.push(json!({
                    "input": time_acc,
                    "interpolation": "STEP",
                    "output": scale_acc
                }));
                channels.push(json!({
                    "sampler": sampler_idx,
                    "target": { "node": target_gltf_node, "path": "scale" }
                }));
            }

            // Export standalone per-node dynamic parent-switch tracks as standard glTF 2.0 TRS channels.
            if clip
                .parent_switch_tracks
                .iter()
                .any(|t| !t.keys.is_empty() && !combined_nodes.contains(&t.node))
            {
                let rest_mats = rig.world_rest_matrices();
                let duration = if clip.duration_secs.is_finite() {
                    clip.duration_secs.clamp(0.05, 600.0)
                } else {
                    1.0
                };
                let steps = ((duration * 24.0).round() as usize).clamp(1, 2048);
                let mut sim = rig.clone();
                sim.clip_layers.clear();
                sim.active_animation = clip_idx;
                for ps_track in &clip.parent_switch_tracks {
                    if ps_track.keys.is_empty() || combined_nodes.contains(&ps_track.node) {
                        continue;
                    }
                    let Some(&target_gltf_node) = scene_node_to_gltf.get(&ps_track.node) else {
                        continue;
                    };
                    let base_mat = scene.node_rest_world_matrix(ps_track.node);
                    let base_inv = if base_mat.determinant().abs() > 1e-8 {
                        base_mat.inverse()
                    } else {
                        glam::Mat4::IDENTITY
                    };
                    let mut times = Vec::with_capacity(steps + 1);
                    let mut trans_out: Vec<[f32; 3]> = Vec::with_capacity(steps + 1);
                    let mut rot_out: Vec<[f32; 4]> = Vec::with_capacity(steps + 1);
                    for step in 0..=steps {
                        let t = if step == steps {
                            duration
                        } else {
                            (step as f32 / steps as f32) * duration
                        };
                        sim.playback_time = t;
                        sim.apply_active_animation();
                        let world_mats = sim.world_pose_matrices();
                        let sampled = sim
                            .node_parent_overrides
                            .get(&ps_track.node)
                            .copied()
                            .unwrap_or(ps_track.keys[0]);
                        let world_override =
                            tessel_core::CharacterRig::compute_node_override_matrix(
                                sampled,
                                base_mat,
                                &world_mats,
                                &rest_mats,
                            );
                        let delta_mat = world_override * base_inv;
                        let (_, r, tr) = tessel_core::safe_decompose_trs(delta_mat);
                        times.push(t);
                        trans_out.push((tr * scale).to_array());
                        rot_out.push(tessel_core::safe_quat_normalize(r).to_array());
                    }
                    let min_t = times.iter().copied().fold(f32::INFINITY, f32::min);
                    let max_t = times.iter().copied().fold(f32::NEG_INFINITY, f32::max);
                    let time_bv = push_view(
                        &mut *bin,
                        &mut *buffer_views,
                        bytemuck::cast_slice(&times),
                        None,
                    );
                    let time_acc = accessors.len();
                    accessors.push(json!({
                        "bufferView": time_bv,
                        "componentType": 5126,
                        "count": times.len(),
                        "type": "SCALAR",
                        "min": [min_t],
                        "max": [max_t]
                    }));
                    let t_bv = push_view(
                        &mut *bin,
                        &mut *buffer_views,
                        bytemuck::cast_slice(&trans_out),
                        None,
                    );
                    let t_acc = accessors.len();
                    accessors.push(json!({
                        "bufferView": t_bv,
                        "componentType": 5126,
                        "count": trans_out.len(),
                        "type": "VEC3"
                    }));
                    let t_sampler = samplers.len();
                    samplers.push(json!({
                        "input": time_acc,
                        "interpolation": "LINEAR",
                        "output": t_acc
                    }));
                    channels.push(json!({
                        "sampler": t_sampler,
                        "target": { "node": target_gltf_node, "path": "translation" }
                    }));
                    let r_bv = push_view(
                        &mut *bin,
                        &mut *buffer_views,
                        bytemuck::cast_slice(&rot_out),
                        None,
                    );
                    let r_acc = accessors.len();
                    accessors.push(json!({
                        "bufferView": r_bv,
                        "componentType": 5126,
                        "count": rot_out.len(),
                        "type": "VEC4"
                    }));
                    let r_sampler = samplers.len();
                    samplers.push(json!({
                        "input": time_acc,
                        "interpolation": "LINEAR",
                        "output": r_acc
                    }));
                    channels.push(json!({
                        "sampler": r_sampler,
                        "target": { "node": target_gltf_node, "path": "rotation" }
                    }));
                }
            }

            // Export standalone per-node local TRS tracks (`node_transform_tracks`).
            for nt_track in &clip.node_transform_tracks {
                if nt_track.keyframes.is_empty() || combined_nodes.contains(&nt_track.node) {
                    continue;
                }
                let Some(&target_gltf_node) = scene_node_to_gltf.get(&nt_track.node) else {
                    continue;
                };
                let base_tr = scene
                    .nodes
                    .get(&nt_track.node)
                    .map(|n| n.transform)
                    .unwrap_or_default();
                let raw_nt_times: Vec<f32> =
                    nt_track.keyframes.iter().map(|k| k.time_secs).collect();
                let raw_nt_interps: Vec<tessel_core::KeyframeInterpolation> =
                    nt_track.keyframes.iter().map(|k| k.interpolation).collect();
                let is_nt_cubic = nt_track.keyframes.len() >= 2
                    && raw_nt_interps.iter().copied().any(is_cubic_interpolation);
                let has_nt_mixed_step = is_nt_cubic
                    && raw_nt_interps.contains(&tessel_core::KeyframeInterpolation::Step);
                let (times, nt_interps, nt_indices): (
                    Vec<f32>,
                    Vec<tessel_core::KeyframeInterpolation>,
                    Vec<usize>,
                ) = if has_nt_mixed_step {
                    let idx_list: Vec<usize> = (0..nt_track.keyframes.len()).collect();
                    expand_mixed_step_keyframes(&raw_nt_times, &raw_nt_interps, &idx_list)
                } else {
                    (
                        raw_nt_times,
                        raw_nt_interps,
                        (0..nt_track.keyframes.len()).collect(),
                    )
                };
                let min_t = times.iter().copied().fold(f32::INFINITY, f32::min);
                let max_t = times.iter().copied().fold(f32::NEG_INFINITY, f32::max);
                let time_bv = push_view(
                    &mut *bin,
                    &mut *buffer_views,
                    bytemuck::cast_slice(&times),
                    None,
                );
                let time_acc = accessors.len();
                accessors.push(json!({
                    "bufferView": time_bv,
                    "componentType": 5126,
                    "count": times.len(),
                    "type": "SCALAR",
                    "min": [min_t],
                    "max": [max_t]
                }));
                let interp_mode = if is_nt_cubic {
                    "CUBICSPLINE"
                } else if nt_interps
                    .iter()
                    .all(|&i| i == tessel_core::KeyframeInterpolation::Step)
                {
                    "STEP"
                } else {
                    "LINEAR"
                };

                let raw_trans: Vec<[f32; 3]> = nt_indices
                    .iter()
                    .map(|&idx| {
                        ((base_tr.translation + nt_track.keyframes[idx].translation) * scale)
                            .to_array()
                    })
                    .collect();
                let trans_out: Vec<[f32; 3]> = if is_nt_cubic {
                    pack_cubicspline(&times, &nt_interps, &raw_trans)
                } else {
                    raw_trans
                };
                let t_bv = push_view(
                    &mut *bin,
                    &mut *buffer_views,
                    bytemuck::cast_slice(&trans_out),
                    None,
                );
                let t_acc = accessors.len();
                accessors.push(json!({
                    "bufferView": t_bv,
                    "componentType": 5126,
                    "count": trans_out.len(),
                    "type": "VEC3"
                }));
                let t_sampler = samplers.len();
                samplers.push(json!({
                    "input": time_acc,
                    "interpolation": interp_mode,
                    "output": t_acc
                }));
                channels.push(json!({
                    "sampler": t_sampler,
                    "target": { "node": target_gltf_node, "path": "translation" }
                }));

                let raw_rots: Vec<[f32; 4]> = nt_indices
                    .iter()
                    .map(|&idx| {
                        tessel_core::safe_quat_normalize(
                            base_tr.rotation * nt_track.keyframes[idx].rotation,
                        )
                        .to_array()
                    })
                    .collect();
                let rot_out: Vec<[f32; 4]> = if is_nt_cubic {
                    let aligned = align_quat_hemispheres(raw_rots);
                    pack_cubicspline(&times, &nt_interps, &aligned)
                } else {
                    raw_rots
                };
                let r_bv = push_view(
                    &mut *bin,
                    &mut *buffer_views,
                    bytemuck::cast_slice(&rot_out),
                    None,
                );
                let r_acc = accessors.len();
                accessors.push(json!({
                    "bufferView": r_bv,
                    "componentType": 5126,
                    "count": rot_out.len(),
                    "type": "VEC4"
                }));
                let r_sampler = samplers.len();
                samplers.push(json!({
                    "input": time_acc,
                    "interpolation": interp_mode,
                    "output": r_acc
                }));
                channels.push(json!({
                    "sampler": r_sampler,
                    "target": { "node": target_gltf_node, "path": "rotation" }
                }));

                let raw_scales: Vec<[f32; 3]> = nt_indices
                    .iter()
                    .map(|&idx| (base_tr.scale * nt_track.keyframes[idx].scale).to_array())
                    .collect();
                let scale_out: Vec<[f32; 3]> = if is_nt_cubic {
                    pack_cubicspline(&times, &nt_interps, &raw_scales)
                } else {
                    raw_scales
                };
                let s_bv = push_view(
                    &mut *bin,
                    &mut *buffer_views,
                    bytemuck::cast_slice(&scale_out),
                    None,
                );
                let s_acc = accessors.len();
                accessors.push(json!({
                    "bufferView": s_bv,
                    "componentType": 5126,
                    "count": scale_out.len(),
                    "type": "VEC3"
                }));
                let s_sampler = samplers.len();
                samplers.push(json!({
                    "input": time_acc,
                    "interpolation": interp_mode,
                    "output": s_acc
                }));
                channels.push(json!({
                    "sampler": s_sampler,
                    "target": { "node": target_gltf_node, "path": "scale" }
                }));
            }

            // Unified composite channel export for nodes combining >=2 of visibility / parent-switch /
            // node-transform tracks so every `(node, path)` target is strictly unique per animation.
            if !combined_nodes.is_empty() {
                let rest_mats = rig.world_rest_matrices();
                let duration = if clip.duration_secs.is_finite() {
                    clip.duration_secs.clamp(0.05, 600.0)
                } else {
                    1.0
                };
                let steps = ((duration * 24.0).round() as usize).clamp(1, 2048);
                let mut sim = rig.clone();
                sim.clip_layers.clear();
                sim.active_animation = clip_idx;

                for &nid in &combined_nodes {
                    let Some(&target_gltf_node) = scene_node_to_gltf.get(&nid) else {
                        continue;
                    };
                    let has_vis = vis_nodes.contains(&nid);
                    let has_ps = ps_nodes.contains(&nid);
                    let has_nt = nt_nodes.contains(&nid);
                    let base_tr = scene
                        .nodes
                        .get(&nid)
                        .map(|n| n.transform)
                        .unwrap_or_default();
                    let base_mat = scene.node_rest_world_matrix(nid);
                    let base_inv = if base_mat.determinant().abs() > 1e-8 {
                        base_mat.inverse()
                    } else {
                        glam::Mat4::IDENTITY
                    };
                    let mut times: Vec<f32> = (0..=steps)
                        .map(|s| {
                            if s == steps {
                                duration
                            } else {
                                (s as f32 / steps as f32) * duration
                            }
                        })
                        .collect();
                    if let Some(vt) = clip.visibility_tracks.iter().find(|t| t.node == nid) {
                        for k in &vt.keys {
                            if k.time_secs.is_finite() {
                                times.push(k.time_secs.clamp(0.0, duration));
                            }
                        }
                    }
                    if let Some(nt) = clip.node_transform_tracks.iter().find(|t| t.node == nid) {
                        for k in &nt.keyframes {
                            if k.time_secs.is_finite() {
                                times.push(k.time_secs.clamp(0.0, duration));
                            }
                        }
                    }
                    times.sort_by(f32::total_cmp);
                    times.dedup_by(|a, b| (*a - *b).abs() <= 1e-4);

                    let mut trans_out: Vec<[f32; 3]> = Vec::with_capacity(times.len());
                    let mut rot_out: Vec<[f32; 4]> = Vec::with_capacity(times.len());
                    let mut scale_out: Vec<[f32; 3]> = Vec::with_capacity(times.len());

                    for &t in &times {
                        sim.playback_time = t;
                        sim.apply_active_animation();
                        let nt_kf = sim.node_transform_overrides.get(&nid).copied();
                        let (tr_vec, rot_q, mut scl_vec) = if has_ps {
                            let world_mats = sim.world_pose_matrices();
                            let sampled = sim.node_parent_overrides.get(&nid).copied();
                            if let Some(ps_key) = sampled {
                                let world_override =
                                    tessel_core::CharacterRig::compute_node_override_matrix(
                                        ps_key,
                                        base_mat,
                                        &world_mats,
                                        &rest_mats,
                                    );
                                let delta_mat = world_override * base_inv;
                                let (_, r, tr) = tessel_core::safe_decompose_trs(delta_mat);
                                let s = nt_kf
                                    .map(|kf| base_tr.scale * kf.scale)
                                    .unwrap_or(Vec3::ONE);
                                (tr * scale, tessel_core::safe_quat_normalize(r), s)
                            } else {
                                (Vec3::ZERO, glam::Quat::IDENTITY, Vec3::ONE)
                            }
                        } else if let Some(kf) = nt_kf {
                            (
                                (base_tr.translation + kf.translation) * scale,
                                tessel_core::safe_quat_normalize(base_tr.rotation * kf.rotation),
                                base_tr.scale * kf.scale,
                            )
                        } else {
                            (
                                base_tr.translation * scale,
                                tessel_core::safe_quat_normalize(base_tr.rotation),
                                base_tr.scale,
                            )
                        };
                        if has_vis && sim.node_visibility.get(&nid).copied() == Some(false) {
                            scl_vec = Vec3::ZERO;
                        }
                        trans_out.push(tr_vec.to_array());
                        rot_out.push(rot_q.to_array());
                        scale_out.push(scl_vec.to_array());
                    }

                    let min_t = times.iter().copied().fold(f32::INFINITY, f32::min);
                    let max_t = times.iter().copied().fold(f32::NEG_INFINITY, f32::max);
                    let time_bv = push_view(
                        &mut *bin,
                        &mut *buffer_views,
                        bytemuck::cast_slice(&times),
                        None,
                    );
                    let time_acc = accessors.len();
                    accessors.push(json!({
                        "bufferView": time_bv,
                        "componentType": 5126,
                        "count": times.len(),
                        "type": "SCALAR",
                        "min": [min_t],
                        "max": [max_t]
                    }));
                    if has_ps || has_nt {
                        let t_bv = push_view(
                            &mut *bin,
                            &mut *buffer_views,
                            bytemuck::cast_slice(&trans_out),
                            None,
                        );
                        let t_acc = accessors.len();
                        accessors.push(json!({
                            "bufferView": t_bv, "componentType": 5126,
                            "count": trans_out.len(), "type": "VEC3"
                        }));
                        let t_sampler = samplers.len();
                        samplers.push(json!({
                            "input": time_acc, "interpolation": "LINEAR", "output": t_acc
                        }));
                        channels.push(json!({
                            "sampler": t_sampler,
                            "target": { "node": target_gltf_node, "path": "translation" }
                        }));

                        let r_bv = push_view(
                            &mut *bin,
                            &mut *buffer_views,
                            bytemuck::cast_slice(&rot_out),
                            None,
                        );
                        let r_acc = accessors.len();
                        accessors.push(json!({
                            "bufferView": r_bv, "componentType": 5126,
                            "count": rot_out.len(), "type": "VEC4"
                        }));
                        let r_sampler = samplers.len();
                        samplers.push(json!({
                            "input": time_acc, "interpolation": "LINEAR", "output": r_acc
                        }));
                        channels.push(json!({
                            "sampler": r_sampler,
                            "target": { "node": target_gltf_node, "path": "rotation" }
                        }));
                    }
                    if has_vis || has_nt {
                        let s_bv = push_view(
                            &mut *bin,
                            &mut *buffer_views,
                            bytemuck::cast_slice(&scale_out),
                            None,
                        );
                        let s_acc = accessors.len();
                        accessors.push(json!({
                            "bufferView": s_bv, "componentType": 5126,
                            "count": scale_out.len(), "type": "VEC3"
                        }));
                        let s_sampler = samplers.len();
                        samplers.push(json!({
                            "input": time_acc,
                            "interpolation": if has_vis && !has_nt { "STEP" } else { "LINEAR" },
                            "output": s_acc
                        }));
                        channels.push(json!({
                            "sampler": s_sampler,
                            "target": { "node": target_gltf_node, "path": "scale" }
                        }));
                    }
                }
            }

            if !channels.is_empty() {
                let mut anim_json = json!({
                    "name": clip.name,
                    "samplers": samplers,
                    "channels": channels
                });
                if !clip.events.is_empty() {
                    let events_json: Vec<Value> = clip
                        .events
                        .iter()
                        .map(|ev| {
                            json!({
                                "time_secs": ev.time_secs,
                                "name": ev.name,
                                "payload": ev.payload
                            })
                        })
                        .collect();
                    anim_json["extras"] = json!({ "events": events_json });
                }
                animations.push(anim_json);
            }
        }
    }

    Ok(())
}
