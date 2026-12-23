use std::collections::BTreeSet;

use egui::RichText;
use glam::{EulerRot, Quat, Vec3};
use tessel_core::{
    bake_spring_bones, BoneColliderMeta, BoneConstraint, BoneGridSpec, BoneId, CharacterRig,
    ClothWindParams, Command, HistoryStack, Keyframe, KeyframeInterpolation, NodeId, NodeKind,
    PropertyPatch, RigSocket, SceneState, Transform,
};

use super::theme::tokens;
use super::{bone_label_or, drag_vec3_row, drag_vec3_row_range};

#[derive(Clone, Copy, PartialEq, Eq)]
enum ConstraintKindChoice {
    IkFkBlend,
    LookAt,
    CopyTransform,
}

impl ConstraintKindChoice {
    const ALL: [Self; 3] = [Self::IkFkBlend, Self::LookAt, Self::CopyTransform];

    const fn label(self) -> &'static str {
        match self {
            Self::IkFkBlend => "IK/FK Blend",
            Self::LookAt => "Look At",
            Self::CopyTransform => "Copy Transform",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ColliderKindChoice {
    None,
    Capsule,
    Box,
}

impl ColliderKindChoice {
    const ALL: [Self; 3] = [Self::None, Self::Capsule, Self::Box];

    const fn label(self) -> &'static str {
        match self {
            Self::None => "None",
            Self::Capsule => "Capsule",
            Self::Box => "Box",
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum InterpChoice {
    Linear,
    Step,
    EaseIn,
    EaseOut,
    EaseInOut,
    CubicBezier,
}

impl InterpChoice {
    pub(crate) const ALL: [Self; 6] = [
        Self::Linear,
        Self::Step,
        Self::EaseIn,
        Self::EaseOut,
        Self::EaseInOut,
        Self::CubicBezier,
    ];

    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Linear => "Linear",
            Self::Step => "Step",
            Self::EaseIn => "Ease In",
            Self::EaseOut => "Ease Out",
            Self::EaseInOut => "Ease In-Out",
            Self::CubicBezier => "Cubic Bezier",
        }
    }

    pub(crate) fn to_core(self, bezier: [f32; 4]) -> KeyframeInterpolation {
        let f = |v: f32, fallback: f32| if v.is_finite() { v } else { fallback };
        match self {
            Self::Linear => KeyframeInterpolation::Linear,
            Self::Step => KeyframeInterpolation::Step,
            Self::EaseIn => KeyframeInterpolation::EaseIn,
            Self::EaseOut => KeyframeInterpolation::EaseOut,
            Self::EaseInOut => KeyframeInterpolation::EaseInOut,
            Self::CubicBezier => KeyframeInterpolation::CubicBezier {
                p1x: f(bezier[0], 0.25).clamp(0.0, 1.0),
                p1y: f(bezier[1], 0.1).clamp(-1.0, 2.0),
                p2x: f(bezier[2], 0.25).clamp(0.0, 1.0),
                p2y: f(bezier[3], 1.0).clamp(-1.0, 2.0),
            },
        }
    }
}

#[derive(Clone)]
struct RiggingSolversUiState {
    // 2-Bone IK
    ik2_root: Option<BoneId>,
    ik2_mid: Option<BoneId>,
    ik2_end: Option<BoneId>,
    ik2_target: [f32; 3],
    ik2_pole: [f32; 3],
    ik2_pole_synced_end: Option<BoneId>,
    ik2_pole_synced_val: Option<[f32; 3]>,
    // Chain IK (CCD)
    chain_end: Option<BoneId>,
    chain_len: usize,
    chain_target: [f32; 3],
    chain_max_iter: u32,
    chain_tol: f32,
    chain_use_pole: bool,
    chain_pole: [f32; 3],
    // Bone collider draft
    collider_bone: Option<BoneId>,
    collider_synced_meta: Option<BoneColliderMeta>,
    collider_kind: ColliderKindChoice,
    collider_radius: f32,
    collider_height: f32,
    collider_half_extents: [f32; 3],
    // Constraints
    con_name: String,
    con_kind: ConstraintKindChoice,
    con_bone: Option<BoneId>,
    con_source_bone: Option<BoneId>,
    con_root: Option<BoneId>,
    con_mid: Option<BoneId>,
    con_end: Option<BoneId>,
    con_target: [f32; 3],
    con_up: [f32; 3],
    con_use_pole: bool,
    con_pole: [f32; 3],
    con_weight: f32,
    // Sockets
    sock_name: String,
    sock_bone: Option<BoneId>,
    sock_pos: [f32; 3],
    sock_rot_deg: [f32; 3],
    sock_scale: [f32; 3],
    // Pose presets
    pose_name: String,
    // Foot roll
    foot_heel: Option<BoneId>,
    foot_ball: Option<BoneId>,
    foot_toe: Option<BoneId>,
    foot_roll_deg: f32,
}

impl Default for RiggingSolversUiState {
    fn default() -> Self {
        Self {
            ik2_root: None,
            ik2_mid: None,
            ik2_end: None,
            ik2_target: [0.11, 0.25, 0.25],
            ik2_pole: [0.0, 0.0, 1.0],
            ik2_pole_synced_end: None,
            ik2_pole_synced_val: None,
            chain_end: None,
            chain_len: 4,
            chain_target: [0.0, 1.4, 0.35],
            chain_max_iter: 24,
            chain_tol: 0.001,
            chain_use_pole: false,
            chain_pole: [0.0, 0.0, 1.0],
            collider_bone: None,
            collider_synced_meta: None,
            collider_kind: ColliderKindChoice::None,
            collider_radius: 0.12,
            collider_height: 0.30,
            collider_half_extents: [0.12, 0.18, 0.12],
            con_name: "Constraint1".into(),
            con_kind: ConstraintKindChoice::LookAt,
            con_bone: None,
            con_source_bone: None,
            con_root: None,
            con_mid: None,
            con_end: None,
            con_target: [0.0, 1.5, 2.0],
            con_up: [0.0, 1.0, 0.0],
            con_use_pole: false,
            con_pole: [0.0, 0.0, 1.0],
            con_weight: 1.0,
            sock_name: "WeaponSocket".into(),
            sock_bone: None,
            sock_pos: [0.0, 0.0, 0.0],
            sock_rot_deg: [0.0, 0.0, 0.0],
            sock_scale: [1.0, 1.0, 1.0],
            pose_name: "Pose1".into(),
            foot_heel: None,
            foot_ball: None,
            foot_toe: None,
            foot_roll_deg: 0.0,
        }
    }
}

#[derive(Clone)]
struct ClothSecondaryUiState {
    // Cloth bone grid
    grid_prefix: String,
    grid_cols: usize,
    grid_rows: usize,
    grid_origin: [f32; 3],
    grid_width: f32,
    grid_height: f32,
    grid_axis_u: [f32; 3],
    grid_axis_v: [f32; 3],
    grid_parent_bone: Option<BoneId>,
    grid_pin_top: bool,
    grid_bind_node: Option<NodeId>,
    // Cloth wind bake
    wind_prefix: String,
    wind_clip_name: String,
    wind_dir: [f32; 3],
    wind_strength: f32,
    wind_gravity: f32,
    wind_turbulence: f32,
    wind_phase: f32,
    wind_stiffness: f32,
    wind_wave_freq: f32,
    wind_flutter: f32,
    wind_ik_iter: u32,
    wind_ik_tol: f32,
    wind_interp: InterpChoice,
    wind_bezier: [f32; 4],
    wind_duration: f32,
    wind_fps: f32,
    // Spring bake
    spring_clip_idx: usize,
    spring_fps: f32,
    last_status: Option<(u64, String)>,
}

impl Default for ClothSecondaryUiState {
    fn default() -> Self {
        let g = BoneGridSpec::default();
        let w = ClothWindParams::default();
        Self {
            grid_prefix: g.prefix,
            grid_cols: g.cols,
            grid_rows: g.rows,
            grid_origin: g.origin.to_array(),
            grid_width: g.width,
            grid_height: g.height,
            grid_axis_u: g.axis_u.to_array(),
            grid_axis_v: g.axis_v.to_array(),
            grid_parent_bone: g.parent_bone,
            grid_pin_top: g.pin_top_row,
            grid_bind_node: None,
            wind_prefix: "Cloth".into(),
            wind_clip_name: w.clip_name,
            wind_dir: w.wind_dir.to_array(),
            wind_strength: w.wind_strength,
            wind_gravity: w.gravity,
            wind_turbulence: w.turbulence,
            wind_phase: w.phase_offset,
            wind_stiffness: w.stiffness,
            wind_wave_freq: w.wave_freq,
            wind_flutter: w.flutter,
            wind_ik_iter: w.ik_iterations,
            wind_ik_tol: w.ik_tolerance,
            wind_interp: InterpChoice::Linear,
            wind_bezier: [0.25, 0.1, 0.25, 1.0],
            wind_duration: w.duration_secs,
            wind_fps: w.fps,
            spring_clip_idx: 0,
            spring_fps: 24.0,
            last_status: None,
        }
    }
}

fn safe_vec3(v: [f32; 3], fallback: Vec3) -> Vec3 {
    if v.iter().all(|x| x.is_finite()) {
        Vec3::from_array(v)
    } else {
        fallback
    }
}

fn safe_f32(v: f32, fallback: f32) -> f32 {
    if v.is_finite() {
        v
    } else {
        fallback
    }
}

fn bone_combo(
    ui: &mut egui::Ui,
    id_salt: impl std::hash::Hash,
    label: &str,
    bones: &[(BoneId, String)],
    selected: &mut Option<BoneId>,
    allow_none: bool,
) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(label)
                .size(10.5)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        let sel_text = bone_label_or(bones, *selected, "None");
        egui::ComboBox::from_id_salt(id_salt)
            .width(ui.available_width().max(80.0))
            .selected_text(sel_text)
            .show_ui(ui, |ui| {
                if allow_none && ui.selectable_label(selected.is_none(), "None").clicked() {
                    *selected = None;
                }
                for (bid, bname) in bones {
                    ui.push_id(*bid, |ui| {
                        if ui
                            .selectable_label(
                                *selected == Some(*bid),
                                format!("{bname} (#{})", bid.0),
                            )
                            .clicked()
                        {
                            *selected = Some(*bid);
                        }
                    });
                }
            });
    });
}

/// Finds the first valid 3-bone parent chain `(root, mid, end)` in `rig`.
fn discover_two_bone_chain(rig: &CharacterRig) -> Option<(BoneId, BoneId, BoneId)> {
    for b in &rig.bones {
        if let Some(mid_id) = b.parent {
            if let Some(mid_bone) = rig.bone(mid_id) {
                if let Some(root_id) = mid_bone.parent {
                    if rig.bone(root_id).is_some() {
                        return Some((root_id, mid_id, b.id));
                    }
                }
            }
        }
    }
    None
}

/// Checks whether `(root, mid, end)` forms a valid `root -> mid -> end` parent chain in `rig`.
fn is_valid_two_bone_chain(
    rig: &CharacterRig,
    root: Option<BoneId>,
    mid: Option<BoneId>,
    end: Option<BoneId>,
) -> bool {
    let (Some(r), Some(m), Some(e)) = (root, mid, end) else {
        return false;
    };
    if r == m || m == e || r == e {
        return false;
    }
    rig.bone(r).is_some()
        && rig.bone(m).is_some_and(|mb| mb.parent == Some(r))
        && rig.bone(e).is_some_and(|eb| eb.parent == Some(m))
}

/// Walks ancestors from `end_id` up to `max_len` bones and returns `[root, ..., end]`.
fn resolve_ancestor_chain(rig: &CharacterRig, end_id: BoneId, max_len: usize) -> Vec<BoneId> {
    let cap = max_len.clamp(2, 32);
    let mut rev = Vec::with_capacity(cap);
    let mut visited = BTreeSet::new();
    let mut cur = Some(end_id);
    while let Some(bid) = cur {
        if rev.len() >= cap || !visited.insert(bid) {
            break;
        }
        let Some(bone) = rig.bone(bid) else {
            break;
        };
        rev.push(bid);
        cur = bone.parent;
    }
    rev.reverse();
    rev
}

/// Scans `rig.bones` for existing cloth bone grid prefixes (`<prefix>_c0_r0`).
fn detect_cloth_grid_prefixes(rig: &CharacterRig) -> Vec<String> {
    let mut prefixes = BTreeSet::new();
    for b in &rig.bones {
        if let Some(pfx) = b.name.strip_suffix("_c0_r0") {
            if !pfx.is_empty() {
                prefixes.insert(pfx.to_string());
            }
        }
    }
    prefixes.into_iter().collect()
}

fn pick_foot_roll_defaults(rig: &CharacterRig) -> (Option<BoneId>, Option<BoneId>, Option<BoneId>) {
    let find_matching = |keywords: &[&str], exclude: &[Option<BoneId>]| -> Option<BoneId> {
        rig.bones
            .iter()
            .find(|b| {
                !exclude.contains(&Some(b.id)) && {
                    let lower = b.name.to_ascii_lowercase();
                    keywords.iter().any(|kw| lower.contains(kw))
                }
            })
            .map(|b| b.id)
    };
    let heel = find_matching(&["heel", "ankle", "foot"], &[]);
    let ball = find_matching(&["ball", "foot", "shin", "calf"], &[heel]);
    let toe = find_matching(&["toe", "foot"], &[heel, ball]);
    let fallback_unused = |exclude: &[Option<BoneId>]| -> Option<BoneId> {
        rig.bones
            .iter()
            .find(|b| !exclude.contains(&Some(b.id)))
            .map(|b| b.id)
    };
    let h = heel.or_else(|| fallback_unused(&[]));
    let b = ball.or_else(|| fallback_unused(&[h]));
    let t = toe.or_else(|| fallback_unused(&[h, b]));
    (h, b, t)
}

fn sanitize_solver_state(
    st: &mut RiggingSolversUiState,
    rig: &CharacterRig,
    selected_bone: Option<BoneId>,
) {
    let valid_bone = |opt: Option<BoneId>| opt.filter(|id| rig.bone(*id).is_some());
    st.ik2_root = valid_bone(st.ik2_root);
    st.ik2_mid = valid_bone(st.ik2_mid);
    st.ik2_end = valid_bone(st.ik2_end);
    st.chain_end = valid_bone(st.chain_end);
    st.con_bone = valid_bone(st.con_bone);
    st.con_source_bone = valid_bone(st.con_source_bone);
    st.con_root = valid_bone(st.con_root);
    st.con_mid = valid_bone(st.con_mid);
    st.con_end = valid_bone(st.con_end);
    st.sock_bone = valid_bone(st.sock_bone);
    st.foot_heel = valid_bone(st.foot_heel);
    st.foot_ball = valid_bone(st.foot_ball);
    st.foot_toe = valid_bone(st.foot_toe);

    if st.ik2_root.is_none() || st.ik2_mid.is_none() || st.ik2_end.is_none() {
        if let Some((r, m, e)) = discover_two_bone_chain(rig) {
            st.ik2_root = Some(r);
            st.ik2_mid = Some(m);
            st.ik2_end = Some(e);
        }
    }
    let stored_pole = st
        .ik2_end
        .and_then(|e| rig.chain_poles.get(&e).map(|p| p.to_array()));
    if st.ik2_pole_synced_end != st.ik2_end || st.ik2_pole_synced_val != stored_pole {
        st.ik2_pole_synced_end = st.ik2_end;
        st.ik2_pole_synced_val = stored_pole;
        if let Some(p) = stored_pole {
            st.ik2_pole = p;
        }
    }

    if st.chain_end.is_none() {
        st.chain_end = rig.bones.last().map(|b| b.id);
    }
    if st.con_bone.is_none() {
        st.con_bone = selected_bone
            .filter(|id| rig.bone(*id).is_some())
            .or_else(|| rig.bones.first().map(|b| b.id));
    }
    if st.con_source_bone.is_none() {
        st.con_source_bone = rig
            .bones
            .iter()
            .find(|b| Some(b.id) != st.con_bone)
            .or_else(|| rig.bones.first())
            .map(|b| b.id);
    }
    if st.con_root.is_none() || st.con_mid.is_none() || st.con_end.is_none() {
        if let Some((r, m, e)) = discover_two_bone_chain(rig) {
            st.con_root = Some(r);
            st.con_mid = Some(m);
            st.con_end = Some(e);
        }
    }
    if st.sock_bone.is_none() {
        st.sock_bone = selected_bone
            .filter(|id| rig.bone(*id).is_some())
            .or_else(|| {
                rig.bones
                    .iter()
                    .find(|b| b.name.contains("Hand"))
                    .map(|b| b.id)
            })
            .or_else(|| rig.bones.first().map(|b| b.id));
    }
    if st.foot_heel.is_none() || st.foot_ball.is_none() || st.foot_toe.is_none() {
        let (h, b, t) = pick_foot_roll_defaults(rig);
        st.foot_heel = st.foot_heel.or(h);
        st.foot_ball = st.foot_ball.or(b);
        st.foot_toe = st.foot_toe.or(t);
    }
}

fn show_two_bone_ik_sub(
    ui: &mut egui::Ui,
    rig: &CharacterRig,
    st: &mut RiggingSolversUiState,
    pending_cmds: &mut Vec<Command>,
) {
    egui::CollapsingHeader::new(
        RichText::new("2-Bone IK Solver")
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    )
    .id_salt("s5_sub_2bone_ik")
    .default_open(false)
    .show(ui, |ui| {
        if rig.bones.len() < 3 {
            ui.label(
                RichText::new("Requires at least a 3-bone chain (root → mid → end).")
                    .size(10.5)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            return;
        }
        let bones: Vec<(BoneId, String)> =
            rig.bones.iter().map(|b| (b.id, b.name.clone())).collect();
        bone_combo(ui, "s5_ik2_root", "Root", &bones, &mut st.ik2_root, false);
        bone_combo(ui, "s5_ik2_mid", "Mid ", &bones, &mut st.ik2_mid, false);
        bone_combo(ui, "s5_ik2_end", "End ", &bones, &mut st.ik2_end, false);
        drag_vec3_row(ui, "Target", &mut st.ik2_target, 0.02);
        drag_vec3_row(ui, "Pole  ", &mut st.ik2_pole, 0.05);
        let chain_valid = is_valid_two_bone_chain(rig, st.ik2_root, st.ik2_mid, st.ik2_end);
        if !chain_valid {
            ui.label(
                RichText::new("Select a direct parent chain: Root → Mid → End.")
                    .size(10.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
        }
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(chain_valid, egui::Button::new("Solve 2-Bone IK").small())
                .clicked()
            {
                if let (Some(root_bone), Some(mid_bone), Some(end_bone)) =
                    (st.ik2_root, st.ik2_mid, st.ik2_end)
                {
                    pending_cmds.push(Command::SolveTwoBoneIk {
                        root_bone,
                        mid_bone,
                        end_bone,
                        target: safe_vec3(st.ik2_target, Vec3::ZERO),
                        pole: safe_vec3(st.ik2_pole, Vec3::Z),
                    });
                }
            }
            if let Some(end_bone_id) = st.ik2_end {
                if ui
                    .small_button("Save Pole")
                    .on_hover_text("Store persistent pole vector on the end bone")
                    .clicked()
                {
                    pending_cmds.push(Command::SetChainPole {
                        end_bone_id,
                        pole: Some(safe_vec3(st.ik2_pole, Vec3::Z)),
                    });
                }
                if ui.small_button("Clear Pole").clicked() {
                    pending_cmds.push(Command::SetChainPole {
                        end_bone_id,
                        pole: None,
                    });
                }
            }
        });
    });
}

fn show_chain_ik_sub(
    ui: &mut egui::Ui,
    rig: &CharacterRig,
    st: &mut RiggingSolversUiState,
    pending_cmds: &mut Vec<Command>,
) {
    egui::CollapsingHeader::new(
        RichText::new("Chain IK Solver (CCD)")
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    )
    .id_salt("s5_sub_chain_ik")
    .default_open(false)
    .show(ui, |ui| {
        if rig.bones.len() < 2 {
            ui.label(
                RichText::new("Requires at least 2 connected bones.")
                    .size(10.5)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            return;
        }
        let bones: Vec<(BoneId, String)> =
            rig.bones.iter().map(|b| (b.id, b.name.clone())).collect();
        bone_combo(
            ui,
            "s5_chain_end",
            "End Bone",
            &bones,
            &mut st.chain_end,
            false,
        );
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Chain Len")
                    .size(10.5)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            ui.add(egui::DragValue::new(&mut st.chain_len).range(2..=32));
        });
        let resolved_chain = st
            .chain_end
            .map(|end_id| resolve_ancestor_chain(rig, end_id, st.chain_len))
            .unwrap_or_default();
        let chain_preview: String = resolved_chain
            .iter()
            .map(|id| bone_label_or(&bones, Some(*id), "None"))
            .collect::<Vec<_>>()
            .join(" → ");
        ui.label(
            RichText::new(if resolved_chain.len() >= 2 {
                format!("Chain ({}): {chain_preview}", resolved_chain.len())
            } else {
                "Selected end bone has no parent chain.".to_string()
            })
            .size(10.0)
            .color(tokens::ON_SURFACE_VARIANT),
        );
        drag_vec3_row(ui, "Target", &mut st.chain_target, 0.02);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Max Iter")
                    .size(10.5)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            ui.add(egui::DragValue::new(&mut st.chain_max_iter).range(1..=64));
            ui.label(
                RichText::new("Tol")
                    .size(10.5)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            ui.add(
                egui::DragValue::new(&mut st.chain_tol)
                    .speed(0.0005)
                    .range(0.0001..=1.0)
                    .fixed_decimals(4),
            );
        });
        ui.checkbox(&mut st.chain_use_pole, "Use Pole Vector");
        if st.chain_use_pole {
            drag_vec3_row(ui, "Pole  ", &mut st.chain_pole, 0.05);
        }
        if ui
            .add_enabled(
                resolved_chain.len() >= 2,
                egui::Button::new("Solve Chain IK").small(),
            )
            .clicked()
        {
            pending_cmds.push(Command::SolveChainIk {
                bone_ids: resolved_chain,
                target: safe_vec3(st.chain_target, Vec3::ZERO),
                max_iterations: st.chain_max_iter.clamp(1, 64),
                tolerance: safe_f32(st.chain_tol, 1e-3).clamp(1e-4, 1.0),
                pole: st.chain_use_pole.then(|| safe_vec3(st.chain_pole, Vec3::Z)),
            });
        }
    });
}

fn show_bone_properties_sub(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    bid: BoneId,
    st: &mut RiggingSolversUiState,
    pending_cmds: &mut Vec<Command>,
) {
    let Some(bone_name) = scene
        .character_rig
        .as_ref()
        .and_then(|r| r.bone(bid))
        .map(|b| b.name.clone())
    else {
        return;
    };

    egui::CollapsingHeader::new(
        RichText::new(format!("Bone Scale & Properties ({bone_name})"))
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    )
    .id_salt("s5_sub_bone_props")
    .default_open(false)
    .show(ui, |ui| {
        let Some(bone_snap) = scene
            .character_rig
            .as_ref()
            .and_then(|r| r.bone(bid))
            .cloned()
        else {
            return;
        };

        if st.collider_bone != Some(bid) || st.collider_synced_meta != bone_snap.physics_collider {
            st.collider_bone = Some(bid);
            st.collider_synced_meta = bone_snap.physics_collider.clone();
            match &bone_snap.physics_collider {
                None => st.collider_kind = ColliderKindChoice::None,
                Some(BoneColliderMeta::Capsule { radius, height }) => {
                    st.collider_kind = ColliderKindChoice::Capsule;
                    st.collider_radius = *radius;
                    st.collider_height = *height;
                }
                Some(BoneColliderMeta::Box { half_extents }) => {
                    st.collider_kind = ColliderKindChoice::Box;
                    st.collider_half_extents = *half_extents;
                }
            }
        }

        // Bone Scale (Squash & Stretch)
        let mut scale = bone_snap.pose_local.scale.to_array();
        let mut sc_changed = false;
        let mut sc_dragging = false;
        let mut sc_stopped = false;
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Scale")
                    .size(10.5)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            for (pfx, v) in ["X ", "Y ", "Z "].into_iter().zip(scale.iter_mut()) {
                let r = ui.add(
                    egui::DragValue::new(v)
                        .speed(0.02)
                        .range(0.005..=100.0)
                        .prefix(pfx)
                        .fixed_decimals(2),
                );
                sc_changed |= r.changed();
                sc_dragging |= r.dragged();
                sc_stopped |= r.drag_stopped();
            }
            if ui
                .small_button("1x")
                .on_hover_text("Reset bone scale to [1,1,1]")
                .clicked()
            {
                pending_cmds.push(Command::SetBoneScale {
                    bone_id: bid,
                    scale: Vec3::ONE,
                });
            }
        });
        if sc_changed || sc_stopped {
            let safe_sc = safe_vec3(scale, Vec3::ONE).clamp(Vec3::splat(0.005), Vec3::splat(100.0));
            super::commit_debounced_command(
                ui.ctx(),
                egui::Id::new(("s5_bone_scale_debounce", bid)),
                history,
                scene,
                sc_changed,
                sc_dragging,
                sc_stopped,
                |s| {
                    s.character_rig.as_ref().and_then(|r| r.bone(bid)).map(|b| {
                        Command::SetBoneScale {
                            bone_id: bid,
                            scale: b.pose_local.scale,
                        }
                    })
                },
                Command::SetBoneScale {
                    bone_id: bid,
                    scale: safe_sc,
                },
            );
        }

        ui.add_space(4.0);
        // Bone Flags & debounced LOD Tier
        let mut deform = bone_snap.deform;
        let mut inherit_rot = bone_snap.inherit_rotation;
        let mut inherit_scale = bone_snap.inherit_scale;
        let mut connected = bone_snap.connected;
        let mut flags_changed = false;
        ui.horizontal_wrapped(|ui| {
            flags_changed |= ui.checkbox(&mut deform, "Deform").changed();
            flags_changed |= ui.checkbox(&mut inherit_rot, "Inherit Rot").changed();
            flags_changed |= ui.checkbox(&mut inherit_scale, "Inherit Scale").changed();
            flags_changed |= ui.checkbox(&mut connected, "Connected").changed();
        });
        if flags_changed {
            pending_cmds.push(Command::SetBoneProperties {
                bone_id: bid,
                rotation_limits_deg: PropertyPatch::Unchanged,
                inherit_rotation: Some(inherit_rot),
                inherit_scale: Some(inherit_scale),
                connected: Some(connected),
                deform: Some(deform),
                spring_stiffness: None,
                spring_damping: None,
                lod_level: None,
                physics_collider: PropertyPatch::Unchanged,
            });
        }

        let mut lod = bone_snap.lod_level;
        let lod_resp = ui
            .horizontal(|ui| {
                ui.label(
                    RichText::new("LOD Tier")
                        .size(10.5)
                        .color(tokens::ON_SURFACE_VARIANT),
                );
                ui.add(egui::DragValue::new(&mut lod).range(0..=8))
            })
            .inner;
        if lod_resp.changed() || lod_resp.drag_stopped() {
            super::commit_debounced_command(
                ui.ctx(),
                egui::Id::new(("s5_bone_lod_debounce", bid)),
                history,
                scene,
                lod_resp.changed(),
                lod_resp.dragged(),
                lod_resp.drag_stopped(),
                |s| {
                    s.character_rig.as_ref().and_then(|r| r.bone(bid)).map(|b| {
                        Command::SetBoneProperties {
                            bone_id: bid,
                            rotation_limits_deg: PropertyPatch::Unchanged,
                            inherit_rotation: None,
                            inherit_scale: None,
                            connected: None,
                            deform: None,
                            spring_stiffness: None,
                            spring_damping: None,
                            lod_level: Some(b.lod_level),
                            physics_collider: PropertyPatch::Unchanged,
                        }
                    })
                },
                Command::SetBoneProperties {
                    bone_id: bid,
                    rotation_limits_deg: PropertyPatch::Unchanged,
                    inherit_rotation: None,
                    inherit_scale: None,
                    connected: None,
                    deform: None,
                    spring_stiffness: None,
                    spring_damping: None,
                    lod_level: Some(lod.min(8)),
                    physics_collider: PropertyPatch::Unchanged,
                },
            );
        }

        // Rotation Limits (Degrees, debounced on drag)
        ui.add_space(4.0);
        let mut limits_enabled = bone_snap.rotation_limits_deg.is_some();
        let (mut min_d, mut max_d) = bone_snap
            .rotation_limits_deg
            .unwrap_or(([-90.0; 3], [90.0; 3]));
        if ui
            .checkbox(&mut limits_enabled, "Rotation Limits (°)")
            .changed()
        {
            pending_cmds.push(Command::SetBoneProperties {
                bone_id: bid,
                rotation_limits_deg: if limits_enabled {
                    PropertyPatch::Set((min_d, max_d))
                } else {
                    PropertyPatch::Clear
                },
                inherit_rotation: None,
                inherit_scale: None,
                connected: None,
                deform: None,
                spring_stiffness: None,
                spring_damping: None,
                lod_level: None,
                physics_collider: PropertyPatch::Unchanged,
            });
        }
        if limits_enabled {
            let mut lim_changed = false;
            let mut lim_dragging = false;
            let mut lim_stopped = false;
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Min")
                        .size(10.0)
                        .color(tokens::ON_SURFACE_VARIANT),
                );
                for i in 0..3 {
                    let r = ui.add(
                        egui::DragValue::new(&mut min_d[i])
                            .speed(1.0)
                            .range(-180.0..=180.0)
                            .suffix("°"),
                    );
                    if r.changed() && min_d[i] > max_d[i] {
                        max_d[i] = min_d[i];
                    }
                    lim_changed |= r.changed();
                    lim_dragging |= r.dragged();
                    lim_stopped |= r.drag_stopped();
                }
            });
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Max")
                        .size(10.0)
                        .color(tokens::ON_SURFACE_VARIANT),
                );
                for i in 0..3 {
                    let r = ui.add(
                        egui::DragValue::new(&mut max_d[i])
                            .speed(1.0)
                            .range(-180.0..=180.0)
                            .suffix("°"),
                    );
                    if r.changed() && max_d[i] < min_d[i] {
                        min_d[i] = max_d[i];
                    }
                    lim_changed |= r.changed();
                    lim_dragging |= r.dragged();
                    lim_stopped |= r.drag_stopped();
                }
            });
            if lim_changed || lim_stopped {
                super::commit_debounced_command(
                    ui.ctx(),
                    egui::Id::new(("s5_bone_limits_debounce", bid)),
                    history,
                    scene,
                    lim_changed,
                    lim_dragging,
                    lim_stopped,
                    |s| {
                        s.character_rig.as_ref().and_then(|r| r.bone(bid)).map(|b| {
                            Command::SetBoneProperties {
                                bone_id: bid,
                                rotation_limits_deg: match b.rotation_limits_deg {
                                    Some(lim) => PropertyPatch::Set(lim),
                                    None => PropertyPatch::Clear,
                                },
                                inherit_rotation: None,
                                inherit_scale: None,
                                connected: None,
                                deform: None,
                                spring_stiffness: None,
                                spring_damping: None,
                                lod_level: None,
                                physics_collider: PropertyPatch::Unchanged,
                            }
                        })
                    },
                    Command::SetBoneProperties {
                        bone_id: bid,
                        rotation_limits_deg: PropertyPatch::Set((min_d, max_d)),
                        inherit_rotation: None,
                        inherit_scale: None,
                        connected: None,
                        deform: None,
                        spring_stiffness: None,
                        spring_damping: None,
                        lod_level: None,
                        physics_collider: PropertyPatch::Unchanged,
                    },
                );
            }
        }

        // Spring Stiffness / Damping
        ui.add_space(4.0);
        let mut stiff = safe_f32(bone_snap.spring_stiffness, 0.0).clamp(0.0, 200.0);
        let mut damp = safe_f32(bone_snap.spring_damping, 0.5).clamp(0.01, 50.0);
        let r_stiff = ui.add(egui::Slider::new(&mut stiff, 0.0..=200.0).text("Spring Stiffness"));
        let r_damp = ui.add(egui::Slider::new(&mut damp, 0.01..=50.0).text("Spring Damping"));
        let sp_changed = r_stiff.changed() || r_damp.changed();
        let sp_dragging = r_stiff.dragged() || r_damp.dragged();
        let sp_stopped = r_stiff.drag_stopped() || r_damp.drag_stopped();
        if sp_changed || sp_stopped {
            super::commit_debounced_command(
                ui.ctx(),
                egui::Id::new(("s5_bone_spring_debounce", bid)),
                history,
                scene,
                sp_changed,
                sp_dragging,
                sp_stopped,
                |s| {
                    s.character_rig.as_ref().and_then(|r| r.bone(bid)).map(|b| {
                        Command::SetBoneProperties {
                            bone_id: bid,
                            rotation_limits_deg: PropertyPatch::Unchanged,
                            inherit_rotation: None,
                            inherit_scale: None,
                            connected: None,
                            deform: None,
                            spring_stiffness: Some(b.spring_stiffness),
                            spring_damping: Some(b.spring_damping),
                            lod_level: None,
                            physics_collider: PropertyPatch::Unchanged,
                        }
                    })
                },
                Command::SetBoneProperties {
                    bone_id: bid,
                    rotation_limits_deg: PropertyPatch::Unchanged,
                    inherit_rotation: None,
                    inherit_scale: None,
                    connected: None,
                    deform: None,
                    spring_stiffness: Some(stiff),
                    spring_damping: Some(damp),
                    lod_level: None,
                    physics_collider: PropertyPatch::Unchanged,
                },
            );
        }

        // Physics Collider Metadata
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Collider")
                    .size(10.5)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            egui::ComboBox::from_id_salt(("s5_collider_kind", bid))
                .selected_text(st.collider_kind.label())
                .show_ui(ui, |ui| {
                    for k in ColliderKindChoice::ALL {
                        ui.selectable_value(&mut st.collider_kind, k, k.label());
                    }
                });
        });
        match st.collider_kind {
            ColliderKindChoice::None => {}
            ColliderKindChoice::Capsule => {
                ui.horizontal(|ui| {
                    ui.add(
                        egui::DragValue::new(&mut st.collider_radius)
                            .speed(0.01)
                            .range(0.001..=1000.0)
                            .prefix("R "),
                    );
                    ui.add(
                        egui::DragValue::new(&mut st.collider_height)
                            .speed(0.01)
                            .range(0.001..=1000.0)
                            .prefix("H "),
                    );
                });
            }
            ColliderKindChoice::Box => {
                drag_vec3_row_range(
                    ui,
                    "HalfExt",
                    &mut st.collider_half_extents,
                    0.01,
                    Some(0.001..=1000.0),
                );
            }
        }
        if ui.small_button("Apply Collider").clicked() {
            let patch = match st.collider_kind {
                ColliderKindChoice::None => PropertyPatch::Clear,
                ColliderKindChoice::Capsule => PropertyPatch::Set(BoneColliderMeta::Capsule {
                    radius: safe_f32(st.collider_radius, 0.12).clamp(0.001, 1000.0),
                    height: safe_f32(st.collider_height, 0.30).clamp(0.001, 1000.0),
                }),
                ColliderKindChoice::Box => PropertyPatch::Set(BoneColliderMeta::Box {
                    half_extents: [
                        safe_f32(st.collider_half_extents[0], 0.12).clamp(0.001, 1000.0),
                        safe_f32(st.collider_half_extents[1], 0.18).clamp(0.001, 1000.0),
                        safe_f32(st.collider_half_extents[2], 0.12).clamp(0.001, 1000.0),
                    ],
                }),
            };
            pending_cmds.push(Command::SetBoneProperties {
                bone_id: bid,
                rotation_limits_deg: PropertyPatch::Unchanged,
                inherit_rotation: None,
                inherit_scale: None,
                connected: None,
                deform: None,
                spring_stiffness: None,
                spring_damping: None,
                lod_level: None,
                physics_collider: patch,
            });
        }
    });
}

fn load_constraint_into_draft(st: &mut RiggingSolversUiState, c: &BoneConstraint) {
    match c {
        BoneConstraint::IkFkBlend {
            name,
            root,
            mid,
            end,
            target,
            pole,
            weight,
        } => {
            st.con_name = name.clone();
            st.con_kind = ConstraintKindChoice::IkFkBlend;
            st.con_root = Some(*root);
            st.con_mid = Some(*mid);
            st.con_end = Some(*end);
            st.con_target = target.to_array();
            st.con_use_pole = pole.is_some();
            if let Some(p) = pole {
                st.con_pole = p.to_array();
            }
            st.con_weight = *weight;
        }
        BoneConstraint::LookAt {
            name,
            bone_id,
            target,
            up,
            influence,
        } => {
            st.con_name = name.clone();
            st.con_kind = ConstraintKindChoice::LookAt;
            st.con_bone = Some(*bone_id);
            st.con_target = target.to_array();
            st.con_up = up.to_array();
            st.con_weight = *influence;
        }
        BoneConstraint::CopyTransform {
            name,
            bone_id,
            source_bone_id,
            influence,
            ..
        } => {
            st.con_name = name.clone();
            st.con_kind = ConstraintKindChoice::CopyTransform;
            st.con_bone = Some(*bone_id);
            st.con_source_bone = Some(*source_bone_id);
            st.con_weight = *influence;
        }
    }
}

fn show_constraints_sub(
    ui: &mut egui::Ui,
    rig: &CharacterRig,
    st: &mut RiggingSolversUiState,
    pending_cmds: &mut Vec<Command>,
) {
    egui::CollapsingHeader::new(
        RichText::new(format!("Constraints ({})", rig.constraints.len()))
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    )
    .id_salt("s5_sub_constraints")
    .default_open(false)
    .show(ui, |ui| {
        let bones: Vec<(BoneId, String)> =
            rig.bones.iter().map(|b| (b.id, b.name.clone())).collect();
        for (idx, c) in rig.constraints.iter().enumerate() {
            let (cname, summary) = match c {
                BoneConstraint::IkFkBlend {
                    name, end, weight, ..
                } => (
                    name.clone(),
                    format!("IK/FK #{} ({:.0}%)", end.0, weight * 100.0),
                ),
                BoneConstraint::LookAt {
                    name,
                    bone_id,
                    influence,
                    ..
                } => (
                    name.clone(),
                    format!("LookAt #{} ({:.0}%)", bone_id.0, influence * 100.0),
                ),
                BoneConstraint::CopyTransform {
                    name,
                    bone_id,
                    source_bone_id,
                    influence,
                    ..
                } => (
                    name.clone(),
                    format!(
                        "Copy #{}←#{} ({:.0}%)",
                        bone_id.0,
                        source_bone_id.0,
                        influence * 100.0
                    ),
                ),
            };
            ui.push_id(("s5_con_row", idx, &cname), |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{cname}: {summary}")).size(10.5));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("Del").clicked() {
                            pending_cmds.push(Command::RemoveRigConstraint {
                                name: cname.clone(),
                            });
                        }
                        if ui.small_button("Edit").clicked() {
                            load_constraint_into_draft(st, c);
                        }
                    });
                });
            });
        }
        ui.separator();
        ui.push_id("s5_con_form", |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Name")
                        .size(10.5)
                        .color(tokens::ON_SURFACE_VARIANT),
                );
                ui.add(egui::TextEdit::singleline(&mut st.con_name).desired_width(110.0));
            });
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Kind")
                        .size(10.5)
                        .color(tokens::ON_SURFACE_VARIANT),
                );
                egui::ComboBox::from_id_salt("s5_con_kind")
                    .selected_text(st.con_kind.label())
                    .show_ui(ui, |ui| {
                        for k in ConstraintKindChoice::ALL {
                            ui.selectable_value(&mut st.con_kind, k, k.label());
                        }
                    });
            });
            ui.add(egui::Slider::new(&mut st.con_weight, 0.0..=1.0).text("Weight"));
            let mut valid_payload = !st.con_name.trim().is_empty() && !bones.is_empty();
            match st.con_kind {
                ConstraintKindChoice::IkFkBlend => {
                    bone_combo(ui, "s5_con_root", "Root", &bones, &mut st.con_root, false);
                    bone_combo(ui, "s5_con_mid", "Mid ", &bones, &mut st.con_mid, false);
                    bone_combo(ui, "s5_con_end", "End ", &bones, &mut st.con_end, false);
                    drag_vec3_row(ui, "Target", &mut st.con_target, 0.02);
                    ui.checkbox(&mut st.con_use_pole, "Explicit Pole");
                    if st.con_use_pole {
                        drag_vec3_row(ui, "Pole  ", &mut st.con_pole, 0.05);
                    }
                    let chain_ok =
                        is_valid_two_bone_chain(rig, st.con_root, st.con_mid, st.con_end);
                    if !chain_ok {
                        ui.label(
                            RichText::new("IK/FK Blend requires Root → Mid → End parent chain.")
                                .size(10.0)
                                .color(tokens::ON_SURFACE_VARIANT),
                        );
                    }
                    valid_payload &= chain_ok;
                }
                ConstraintKindChoice::LookAt => {
                    bone_combo(ui, "s5_con_bone", "Bone", &bones, &mut st.con_bone, false);
                    drag_vec3_row(ui, "Target", &mut st.con_target, 0.02);
                    drag_vec3_row(ui, "Up    ", &mut st.con_up, 0.05);
                    valid_payload &= st.con_bone.is_some();
                }
                ConstraintKindChoice::CopyTransform => {
                    bone_combo(ui, "s5_con_dst", "Target", &bones, &mut st.con_bone, false);
                    bone_combo(
                        ui,
                        "s5_con_src",
                        "Source",
                        &bones,
                        &mut st.con_source_bone,
                        false,
                    );
                    let distinct = st.con_bone.is_some()
                        && st.con_source_bone.is_some()
                        && st.con_bone != st.con_source_bone;
                    if !distinct {
                        ui.label(
                            RichText::new("Target and Source must be different bones.")
                                .size(10.0)
                                .color(tokens::ON_SURFACE_VARIANT),
                        );
                    }
                    valid_payload &= distinct;
                }
            }
            if ui
                .add_enabled(
                    valid_payload,
                    egui::Button::new("Upsert Constraint").small(),
                )
                .clicked()
            {
                let name = st.con_name.trim().to_string();
                let weight = safe_f32(st.con_weight, 1.0).clamp(0.0, 1.0);
                let constraint = match st.con_kind {
                    ConstraintKindChoice::IkFkBlend => {
                        if let (Some(root), Some(mid), Some(end)) =
                            (st.con_root, st.con_mid, st.con_end)
                        {
                            Some(BoneConstraint::IkFkBlend {
                                name,
                                root,
                                mid,
                                end,
                                target: safe_vec3(st.con_target, Vec3::ZERO),
                                pole: st.con_use_pole.then(|| safe_vec3(st.con_pole, Vec3::Z)),
                                weight,
                            })
                        } else {
                            None
                        }
                    }
                    ConstraintKindChoice::LookAt => st.con_bone.map(|bone_id| {
                        let up_raw = safe_vec3(st.con_up, Vec3::Y);
                        let up = if up_raw.length_squared() > 1e-6 {
                            up_raw
                        } else {
                            Vec3::Y
                        };
                        BoneConstraint::LookAt {
                            name,
                            bone_id,
                            target: safe_vec3(st.con_target, Vec3::ZERO),
                            up,
                            influence: weight,
                        }
                    }),
                    ConstraintKindChoice::CopyTransform => {
                        if let (Some(bone_id), Some(source_bone_id)) =
                            (st.con_bone, st.con_source_bone)
                        {
                            Some(BoneConstraint::CopyTransform {
                                name,
                                bone_id,
                                source_bone_id,
                                influence: weight,
                                copy_rotation: true,
                                copy_position: true,
                                copy_scale: true,
                                world_space: false,
                            })
                        } else {
                            None
                        }
                    }
                };
                if let Some(c) = constraint {
                    pending_cmds.push(Command::UpsertRigConstraint { constraint: c });
                }
            }
        });
    });
}

fn show_sockets_sub(
    ui: &mut egui::Ui,
    rig: &CharacterRig,
    st: &mut RiggingSolversUiState,
    pending_cmds: &mut Vec<Command>,
) {
    egui::CollapsingHeader::new(
        RichText::new(format!("Sockets ({})", rig.sockets.len()))
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    )
    .id_salt("s5_sub_sockets")
    .default_open(false)
    .show(ui, |ui| {
        let bones: Vec<(BoneId, String)> =
            rig.bones.iter().map(|b| (b.id, b.name.clone())).collect();
        for (idx, sock) in rig.sockets.iter().enumerate() {
            let bname = bone_label_or(&bones, Some(sock.bone_id), "None");
            ui.push_id(("s5_sock_row", idx, &sock.name), |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("{} @ {bname}", sock.name)).size(10.5));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("Del").clicked() {
                            pending_cmds.push(Command::RemoveRigSocket {
                                name: sock.name.clone(),
                            });
                        }
                        if ui.small_button("Edit").clicked() {
                            st.sock_name = sock.name.clone();
                            st.sock_bone = Some(sock.bone_id);
                            st.sock_pos = sock.local_offset.translation.to_array();
                            let (rx, ry, rz) = sock.local_offset.rotation.to_euler(EulerRot::XYZ);
                            st.sock_rot_deg = [rx.to_degrees(), ry.to_degrees(), rz.to_degrees()];
                            st.sock_scale = sock.local_offset.scale.to_array();
                        }
                    });
                });
            });
        }
        ui.separator();
        ui.push_id("s5_sock_form", |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Name")
                        .size(10.5)
                        .color(tokens::ON_SURFACE_VARIANT),
                );
                ui.add(egui::TextEdit::singleline(&mut st.sock_name).desired_width(110.0));
            });
            bone_combo(ui, "s5_sock_bone", "Bone", &bones, &mut st.sock_bone, false);
            drag_vec3_row(ui, "Pos ", &mut st.sock_pos, 0.02);
            drag_vec3_row(ui, "Rot°", &mut st.sock_rot_deg, 1.0);
            drag_vec3_row_range(ui, "Scl ", &mut st.sock_scale, 0.02, Some(0.01..=100.0));
            if ui
                .add_enabled(
                    !st.sock_name.trim().is_empty() && st.sock_bone.is_some(),
                    egui::Button::new("Upsert Socket").small(),
                )
                .clicked()
            {
                if let Some(bone_id) = st.sock_bone {
                    let rdeg = safe_vec3(st.sock_rot_deg, Vec3::ZERO);
                    let rot = Quat::from_euler(
                        EulerRot::XYZ,
                        rdeg.x.to_radians(),
                        rdeg.y.to_radians(),
                        rdeg.z.to_radians(),
                    );
                    let scl = safe_vec3(st.sock_scale, Vec3::ONE)
                        .clamp(Vec3::splat(0.01), Vec3::splat(100.0));
                    pending_cmds.push(Command::UpsertRigSocket {
                        socket: RigSocket {
                            name: st.sock_name.trim().to_string(),
                            bone_id,
                            local_offset: Transform {
                                translation: safe_vec3(st.sock_pos, Vec3::ZERO),
                                rotation: rot,
                                scale: scl,
                            },
                        },
                    });
                }
            }
        });
    });
}

fn show_pose_presets_sub(
    ui: &mut egui::Ui,
    rig: &CharacterRig,
    st: &mut RiggingSolversUiState,
    pending_cmds: &mut Vec<Command>,
) {
    let has_bones = !rig.bones.is_empty();
    egui::CollapsingHeader::new(
        RichText::new(format!("Pose Presets ({})", rig.pose_library.len()))
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    )
    .id_salt("s5_sub_pose_presets")
    .default_open(false)
    .show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut st.pose_name)
                    .desired_width(110.0)
                    .hint_text("Preset name"),
            );
            if ui
                .add_enabled(
                    !st.pose_name.trim().is_empty() && has_bones,
                    egui::Button::new("Save Pose").small(),
                )
                .clicked()
            {
                pending_cmds.push(Command::SavePosePreset {
                    name: st.pose_name.trim().to_string(),
                });
            }
        });
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(has_bones, egui::Button::new("Mirror L→R").small())
                .clicked()
            {
                pending_cmds.push(Command::MirrorRigPose {
                    left_to_right: true,
                });
            }
            if ui
                .add_enabled(has_bones, egui::Button::new("Mirror R→L").small())
                .clicked()
            {
                pending_cmds.push(Command::MirrorRigPose {
                    left_to_right: false,
                });
            }
        });
        for pname in rig.pose_library.keys() {
            ui.push_id(("s5_pose_row", pname), |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new(pname).size(10.5));
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.small_button("Del").clicked() {
                            pending_cmds.push(Command::DeletePosePreset {
                                name: pname.clone(),
                            });
                        }
                        if ui.small_button("Flip").clicked() {
                            pending_cmds.push(Command::ApplyPosePreset {
                                name: pname.clone(),
                                flipped: true,
                            });
                        }
                        if ui.small_button("Apply").clicked() {
                            pending_cmds.push(Command::ApplyPosePreset {
                                name: pname.clone(),
                                flipped: false,
                            });
                        }
                    });
                });
            });
        }
    });
}

fn show_foot_roll_sub(
    ui: &mut egui::Ui,
    rig: &CharacterRig,
    st: &mut RiggingSolversUiState,
    pending_cmds: &mut Vec<Command>,
) {
    egui::CollapsingHeader::new(
        RichText::new("Foot Roll")
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    )
    .id_salt("s5_sub_foot_roll")
    .default_open(false)
    .show(ui, |ui| {
        let bones: Vec<(BoneId, String)> =
            rig.bones.iter().map(|b| (b.id, b.name.clone())).collect();
        bone_combo(ui, "s5_fr_heel", "Heel", &bones, &mut st.foot_heel, false);
        bone_combo(ui, "s5_fr_ball", "Ball", &bones, &mut st.foot_ball, false);
        bone_combo(ui, "s5_fr_toe", "Toe ", &bones, &mut st.foot_toe, false);
        ui.add(egui::Slider::new(&mut st.foot_roll_deg, -60.0..=90.0).text("Roll (°)"));
        let distinct = matches!(
            (st.foot_heel, st.foot_ball, st.foot_toe),
            (Some(h), Some(b), Some(t)) if h != b && b != t && h != t
        );
        if !distinct {
            ui.label(
                RichText::new("Select 3 distinct bones (Heel, Ball, Toe).")
                    .size(10.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
        }
        if ui
            .add_enabled(distinct, egui::Button::new("Apply Foot Roll").small())
            .clicked()
        {
            if let (Some(heel_id), Some(ball_id), Some(toe_id)) =
                (st.foot_heel, st.foot_ball, st.foot_toe)
            {
                pending_cmds.push(Command::ApplyFootRoll {
                    heel_id,
                    ball_id,
                    toe_id,
                    roll_deg: safe_f32(st.foot_roll_deg, 0.0).clamp(-60.0, 90.0),
                });
            }
        }
    });
}

/// Panel 1 (`S5`): 2-Bone & Chain IK, Bone Scale, Bone Properties (spring/limits/collider),
/// Constraints, Sockets, Pose Presets, and Reverse Foot Roll.
pub fn show_rigging_and_solvers_section(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) {
    let Some(rig_check) = scene.character_rig.as_ref() else {
        ui.label(
            RichText::new("Apply a character rig to access solvers and properties.")
                .size(10.5)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        return;
    };

    let state_id = egui::Id::new(("s5_rig_solvers_ui", scene.scene_uid()));
    let mut st = ui
        .ctx()
        .data(|d| d.get_temp::<RiggingSolversUiState>(state_id))
        .unwrap_or_default();

    // Sync any live viewport IK handle drags back into the Inspector solver fields (`CH-06`).
    let mut char_prefs = super::character_viewport_gizmo_prefs(ui.ctx(), scene.scene_uid());
    if char_prefs.ik_handles_enabled && char_prefs.ik_root.is_some() {
        st.ik2_target = char_prefs.ik_target;
        st.ik2_pole = char_prefs.ik_pole;
    }

    sanitize_solver_state(&mut st, rig_check, scene.selected_bone);
    let active_bone_id = scene
        .selected_bone
        .filter(|id| rig_check.bone(*id).is_some())
        .or_else(|| rig_check.bones.first().map(|b| b.id));

    let mut pending_cmds: Vec<Command> = Vec::new();

    if let Some(rig) = scene.character_rig.as_ref() {
        show_two_bone_ik_sub(ui, rig, &mut st, &mut pending_cmds);
        show_chain_ik_sub(ui, rig, &mut st, &mut pending_cmds);
    }

    if let Some(bid) = active_bone_id {
        show_bone_properties_sub(ui, scene, history, bid, &mut st, &mut pending_cmds);
    }

    if let Some(rig) = scene.character_rig.as_ref() {
        show_constraints_sub(ui, rig, &mut st, &mut pending_cmds);
        show_sockets_sub(ui, rig, &mut st, &mut pending_cmds);
        show_pose_presets_sub(ui, rig, &mut st, &mut pending_cmds);
        show_foot_roll_sub(ui, rig, &mut st, &mut pending_cmds);
    }

    super::inspector_rig_parity::show_dp5_character_parity_sections(ui, scene, &mut pending_cmds);

    // Push resolved 2-Bone IK chain + target/pole into shared viewport gizmo prefs (`CH-06`).
    char_prefs.ik_root = st.ik2_root;
    char_prefs.ik_mid = st.ik2_mid;
    char_prefs.ik_end = st.ik2_end;
    char_prefs.ik_target = st.ik2_target;
    char_prefs.ik_pole = st.ik2_pole;
    super::set_character_viewport_gizmo_prefs(ui.ctx(), scene.scene_uid(), char_prefs);

    ui.ctx().data_mut(|d| d.insert_temp(state_id, st));

    for cmd in pending_cmds {
        super::exec_history(ui.ctx(), history, scene, cmd);
    }
}

enum ClothPendingAction {
    CreateGrid {
        cmd: Command,
        prefix: String,
        ok_msg: String,
    },
    Generic {
        cmd: Command,
        ok_msg: String,
    },
}

fn show_cloth_grid_sub(
    ui: &mut egui::Ui,
    scene: &SceneState,
    st: &mut ClothSecondaryUiState,
    pending_actions: &mut Vec<ClothPendingAction>,
) {
    egui::CollapsingHeader::new(
        RichText::new("Cloth Bone Grid")
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    )
    .id_salt("s5_sub_cloth_grid")
    .default_open(false)
    .show(ui, |ui| {
        let bones: Vec<(BoneId, String)> = scene
            .character_rig
            .as_ref()
            .map(|r| r.bones.iter().map(|b| (b.id, b.name.clone())).collect())
            .unwrap_or_default();
        let mesh_nodes: Vec<(NodeId, String)> = scene
            .nodes
            .values()
            .filter(|n| n.kind == NodeKind::PolyMesh)
            .map(|n| (n.id, n.name.clone()))
            .collect();
        let explicit_tier = scene
            .active_lowpoly_node()
            .and_then(|nid| scene.render_ref_for_node(nid))
            .map(|r| r.type_file)
            .or_else(|| {
                scene
                    .render_refs
                    .get(&tessel_core::GroupPath::single_asset_root())
                    .map(|r| r.type_file)
            });
        let allows_cloth = match explicit_tier {
            Some(tier) => tier.allows_cloth_bone_grid(),
            None => !(scene.lowpoly_meshes.is_empty() && !scene.voxel_volumes.is_empty()),
        };
        if !allows_cloth {
            ui.label(
                RichText::new(
                    "Cloth Bone Grid requires Low-Mid-Poly..Mid-High-Poly tier (Low-Poly & Voxel use rigid/hard-weight bones).",
                )
                .size(10.0)
                .color(tokens::ON_SURFACE_VARIANT),
            );
        }
        st.grid_parent_bone = st
            .grid_parent_bone
            .filter(|bid| bones.iter().any(|(i, _)| i == bid));
        st.grid_bind_node = st
            .grid_bind_node
            .filter(|nid| mesh_nodes.iter().any(|(i, _)| i == nid));

        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Prefix")
                    .size(10.5)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            ui.add(egui::TextEdit::singleline(&mut st.grid_prefix).desired_width(100.0));
        });
        ui.horizontal(|ui| {
            ui.add(
                egui::DragValue::new(&mut st.grid_cols)
                    .range(2..=16)
                    .prefix("Cols "),
            );
            ui.add(
                egui::DragValue::new(&mut st.grid_rows)
                    .range(2..=16)
                    .prefix("Rows "),
            );
        });
        drag_vec3_row(ui, "Origin", &mut st.grid_origin, 0.02);
        ui.horizontal(|ui| {
            ui.add(
                egui::DragValue::new(&mut st.grid_width)
                    .speed(0.02)
                    .range(0.01..=20.0)
                    .prefix("W "),
            );
            ui.add(
                egui::DragValue::new(&mut st.grid_height)
                    .speed(0.02)
                    .range(0.01..=20.0)
                    .prefix("H "),
            );
        });
        drag_vec3_row(ui, "Axis U", &mut st.grid_axis_u, 0.05);
        drag_vec3_row(ui, "Axis V", &mut st.grid_axis_v, 0.05);
        ui.checkbox(&mut st.grid_pin_top, "Pin Top Row to Parent");
        ui.add_enabled_ui(st.grid_pin_top, |ui| {
            bone_combo(
                ui,
                "s5_grid_parent",
                "Parent",
                &bones,
                &mut st.grid_parent_bone,
                true,
            );
        });
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Bind  ")
                    .size(10.5)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            let bind_lbl = st
                .grid_bind_node
                .and_then(|nid| scene.nodes.get(&nid).map(|n| n.name.clone()))
                .unwrap_or_else(|| "None".to_string());
            egui::ComboBox::from_id_salt("s5_grid_bind_node")
                .width(ui.available_width().max(80.0))
                .selected_text(bind_lbl)
                .show_ui(ui, |ui| {
                    if ui
                        .selectable_label(st.grid_bind_node.is_none(), "None")
                        .clicked()
                    {
                        st.grid_bind_node = None;
                    }
                    for (nid, nname) in &mesh_nodes {
                        ui.push_id(*nid, |ui| {
                            if ui
                                .selectable_label(st.grid_bind_node == Some(*nid), nname)
                                .clicked()
                            {
                                st.grid_bind_node = Some(*nid);
                            }
                        });
                    }
                });
        });
        if ui
            .add_enabled(allows_cloth, egui::Button::new("Create Cloth Grid").small())
            .on_hover_text(if allows_cloth {
                "Generate cloth bone grid on active rig"
            } else {
                "Cloth Bone Grid is restricted to Low-Mid-Poly or higher Poly tiers"
            })
            .clicked()
        {
            let prefix = if st.grid_prefix.trim().is_empty() {
                "Cloth".to_string()
            } else {
                st.grid_prefix.trim().to_string()
            };
            let cols = st.grid_cols.clamp(2, 16);
            let rows = st.grid_rows.clamp(2, 16);
            pending_actions.push(ClothPendingAction::CreateGrid {
                cmd: Command::CreateBoneGrid {
                    spec: BoneGridSpec {
                        prefix: prefix.clone(),
                        cols,
                        rows,
                        origin: safe_vec3(st.grid_origin, Vec3::ZERO),
                        width: safe_f32(st.grid_width, 1.0).clamp(0.01, 20.0),
                        height: safe_f32(st.grid_height, 1.0).clamp(0.01, 20.0),
                        axis_u: safe_vec3(st.grid_axis_u, Vec3::X),
                        axis_v: safe_vec3(st.grid_axis_v, Vec3::NEG_Y),
                        parent_bone: st.grid_pin_top.then_some(st.grid_parent_bone).flatten(),
                        pin_top_row: st.grid_pin_top,
                    },
                    bind_node: st.grid_bind_node,
                },
                ok_msg: format!("Created {cols}x{rows} cloth grid '{prefix}'"),
                prefix,
            });
        }
    });
}

fn show_cloth_wind_sub(
    ui: &mut egui::Ui,
    scene: &SceneState,
    st: &mut ClothSecondaryUiState,
    pending_actions: &mut Vec<ClothPendingAction>,
) {
    egui::CollapsingHeader::new(
        RichText::new("Cloth Wind Bake")
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    )
    .id_salt("s5_sub_cloth_wind")
    .default_open(false)
    .show(ui, |ui| {
        let detected_prefixes = scene
            .character_rig
            .as_ref()
            .map(detect_cloth_grid_prefixes)
            .unwrap_or_default();
        if !detected_prefixes.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("Grids:")
                        .size(10.0)
                        .color(tokens::ON_SURFACE_VARIANT),
                );
                for pfx in &detected_prefixes {
                    ui.push_id(pfx, |ui| {
                        if ui.selectable_label(st.wind_prefix == *pfx, pfx).clicked() {
                            st.wind_prefix = pfx.clone();
                        }
                    });
                }
            });
        }
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Prefix")
                    .size(10.5)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            ui.add(egui::TextEdit::singleline(&mut st.wind_prefix).desired_width(100.0));
        });
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Clip  ")
                    .size(10.5)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            ui.add(egui::TextEdit::singleline(&mut st.wind_clip_name).desired_width(100.0));
        });
        drag_vec3_row(ui, "Wind  ", &mut st.wind_dir, 0.05);
        ui.add(egui::Slider::new(&mut st.wind_strength, 0.0..=3.0).text("Strength"));
        ui.add(egui::Slider::new(&mut st.wind_gravity, 0.0..=3.0).text("Gravity"));
        ui.add(egui::Slider::new(&mut st.wind_turbulence, 0.0..=2.0).text("Turbulence"));
        ui.add(egui::Slider::new(&mut st.wind_stiffness, 0.0..=1.0).text("Stiffness"));
        ui.add(egui::Slider::new(&mut st.wind_wave_freq, 0.1..=10.0).text("Wave Freq"));
        ui.add(egui::Slider::new(&mut st.wind_flutter, 0.0..=4.0).text("Flutter"));
        ui.add(egui::Slider::new(&mut st.wind_phase, 0.0..=std::f32::consts::TAU).text("Phase"));
        ui.horizontal(|ui| {
            ui.add(
                egui::DragValue::new(&mut st.wind_ik_iter)
                    .range(1..=64)
                    .prefix("IK Iter "),
            );
            ui.add(
                egui::DragValue::new(&mut st.wind_ik_tol)
                    .speed(0.0005)
                    .range(0.0001..=1.0)
                    .fixed_decimals(4)
                    .prefix("Tol "),
            );
        });
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Interp")
                    .size(10.5)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            egui::ComboBox::from_id_salt("s5_cloth_interp")
                .selected_text(st.wind_interp.label())
                .show_ui(ui, |ui| {
                    for ch in InterpChoice::ALL {
                        ui.selectable_value(&mut st.wind_interp, ch, ch.label());
                    }
                });
        });
        if st.wind_interp == InterpChoice::CubicBezier {
            ui.horizontal(|ui| {
                ui.add(
                    egui::DragValue::new(&mut st.wind_bezier[0])
                        .speed(0.02)
                        .range(0.0..=1.0)
                        .prefix("x1 "),
                );
                ui.add(
                    egui::DragValue::new(&mut st.wind_bezier[1])
                        .speed(0.02)
                        .range(-1.0..=2.0)
                        .prefix("y1 "),
                );
                ui.add(
                    egui::DragValue::new(&mut st.wind_bezier[2])
                        .speed(0.02)
                        .range(0.0..=1.0)
                        .prefix("x2 "),
                );
                ui.add(
                    egui::DragValue::new(&mut st.wind_bezier[3])
                        .speed(0.02)
                        .range(-1.0..=2.0)
                        .prefix("y2 "),
                );
            });
        }
        ui.horizontal(|ui| {
            ui.add(
                egui::DragValue::new(&mut st.wind_duration)
                    .speed(0.05)
                    .range(0.1..=120.0)
                    .prefix("Dur ")
                    .suffix("s"),
            );
            ui.add(
                egui::DragValue::new(&mut st.wind_fps)
                    .speed(0.5)
                    .range(1.0..=60.0)
                    .prefix("FPS "),
            );
        });
        if ui
            .add_enabled(
                scene.character_rig.is_some() && !st.wind_prefix.trim().is_empty(),
                egui::Button::new("Bake Cloth Wind").small(),
            )
            .clicked()
        {
            let clip_name = if st.wind_clip_name.trim().is_empty() {
                "ClothWind".to_string()
            } else {
                st.wind_clip_name.trim().to_string()
            };
            pending_actions.push(ClothPendingAction::Generic {
                cmd: Command::BakeClothGridAnimation {
                    bone_prefix: st.wind_prefix.trim().to_string(),
                    params: ClothWindParams {
                        clip_name: clip_name.clone(),
                        wind_dir: safe_vec3(st.wind_dir, Vec3::NEG_Z),
                        wind_strength: safe_f32(st.wind_strength, 0.4).clamp(-50.0, 50.0),
                        gravity: safe_f32(st.wind_gravity, 0.1).clamp(-50.0, 50.0),
                        turbulence: safe_f32(st.wind_turbulence, 0.2).clamp(0.0, 50.0),
                        phase_offset: safe_f32(st.wind_phase, 0.0),
                        duration_secs: safe_f32(st.wind_duration, 2.0).clamp(0.1, 120.0),
                        fps: safe_f32(st.wind_fps, 12.0).clamp(1.0, 60.0),
                        stiffness: safe_f32(st.wind_stiffness, 0.0).clamp(0.0, 1.0),
                        wave_freq: safe_f32(st.wind_wave_freq, 1.0).clamp(0.1, 10.0),
                        flutter: safe_f32(st.wind_flutter, 1.0).clamp(0.0, 4.0),
                        ik_iterations: st.wind_ik_iter.clamp(1, 64),
                        ik_tolerance: safe_f32(st.wind_ik_tol, 1e-3).clamp(1e-4, 1.0),
                        interpolation: st.wind_interp.to_core(st.wind_bezier),
                    },
                },
                ok_msg: format!("Baked cloth clip '{clip_name}'"),
            });
        }
    });
}

fn show_spring_bake_sub(
    ui: &mut egui::Ui,
    scene: &SceneState,
    st: &mut ClothSecondaryUiState,
    pending_actions: &mut Vec<ClothPendingAction>,
) {
    let spring_bone_count = scene
        .character_rig
        .as_ref()
        .map(|r| {
            r.bones
                .iter()
                .filter(|b| b.spring_stiffness > 0.0 && b.spring_stiffness.is_finite())
                .count()
        })
        .unwrap_or(0);

    egui::CollapsingHeader::new(
        RichText::new(format!("Bake Spring Bones ({spring_bone_count} active)"))
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    )
    .id_salt("s5_sub_spring_bake")
    .default_open(false)
    .show(ui, |ui| {
        let clip_count = scene
            .character_rig
            .as_ref()
            .map_or(0, |r| r.animations.len());
        if clip_count > 0 && st.spring_clip_idx >= clip_count {
            st.spring_clip_idx = 0;
        }
        if spring_bone_count == 0 {
            ui.label(
                RichText::new(
                    "Set Spring Stiffness > 0 on one or more bones in Bone Properties first.",
                )
                .size(10.0)
                .color(tokens::ON_SURFACE_VARIANT),
            );
        }
        if let Some(rig) = scene
            .character_rig
            .as_ref()
            .filter(|r| !r.animations.is_empty())
        {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Clip")
                        .size(10.5)
                        .color(tokens::ON_SURFACE_VARIANT),
                );
                let cur_name = rig
                    .animations
                    .get(st.spring_clip_idx)
                    .map(|c| c.name.clone())
                    .unwrap_or_default();
                egui::ComboBox::from_id_salt("s5_spring_clip")
                    .selected_text(cur_name)
                    .show_ui(ui, |ui| {
                        for (idx, clip) in rig.animations.iter().enumerate() {
                            ui.push_id(idx, |ui| {
                                ui.selectable_value(&mut st.spring_clip_idx, idx, &clip.name);
                            });
                        }
                    });
            });
        }
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("FPS ")
                    .size(10.5)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            ui.add(egui::DragValue::new(&mut st.spring_fps).range(1.0..=120.0));
        });
        if ui
            .add_enabled(
                spring_bone_count > 0 && clip_count > 0,
                egui::Button::new("Bake Spring Bones").small(),
            )
            .clicked()
        {
            if let Some(rig) = scene.character_rig.as_ref() {
                let target_idx = st
                    .spring_clip_idx
                    .min(rig.animations.len().saturating_sub(1));
                let fps = safe_f32(st.spring_fps, 24.0).clamp(1.0, 120.0);
                match bake_spring_bones(rig, target_idx, fps) {
                    Some(baked) => {
                        let bname = baked.name.clone();
                        pending_actions.push(ClothPendingAction::Generic {
                            cmd: Command::ReplaceAnimationClip {
                                clip_index: target_idx,
                                clip: baked,
                                activate: true,
                            },
                            ok_msg: format!("Baked spring motion into '{bname}'"),
                        });
                    }
                    None => {
                        super::push_ui_error(
                            ui.ctx(),
                            "Unable to bake spring bones (check spring stiffness and active clip).",
                        );
                    }
                }
            }
        }
    });
}

/// Panel 2 (`S5`): Cloth Bone Grid generator, Cloth Wind Bake (stiffness, wave freq, flutter,
/// IK iterations/tolerance, interpolation), and Spring Bones secondary motion baker.
pub fn show_cloth_and_secondary_section(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
) {
    let state_id = egui::Id::new(("s5_cloth_secondary_ui", scene.scene_uid()));
    let mut st = ui
        .ctx()
        .data(|d| d.get_temp::<ClothSecondaryUiState>(state_id))
        .unwrap_or_default();

    let mut pending_actions: Vec<ClothPendingAction> = Vec::new();
    show_cloth_grid_sub(ui, scene, &mut st, &mut pending_actions);
    show_cloth_wind_sub(ui, scene, &mut st, &mut pending_actions);
    show_spring_bake_sub(ui, scene, &mut st, &mut pending_actions);

    for action in pending_actions {
        match action {
            ClothPendingAction::CreateGrid {
                cmd,
                prefix,
                ok_msg,
            } => match history.execute(scene, cmd) {
                Ok(()) => {
                    st.wind_prefix = prefix;
                    st.last_status = Some((scene.revision, ok_msg));
                }
                Err(err) => {
                    st.last_status = None;
                    super::push_ui_error(ui.ctx(), err);
                }
            },
            ClothPendingAction::Generic { cmd, ok_msg } => match history.execute(scene, cmd) {
                Ok(()) => {
                    st.last_status = Some((scene.revision, ok_msg));
                }
                Err(err) => {
                    st.last_status = None;
                    super::push_ui_error(ui.ctx(), err);
                }
            },
        }
    }

    if st
        .last_status
        .as_ref()
        .is_some_and(|(rev, _)| *rev != scene.revision)
    {
        st.last_status = None;
    }

    if let Some((_, status)) = &st.last_status {
        ui.add_space(4.0);
        ui.label(RichText::new(status).size(10.0).color(tokens::PRIMARY));
    }

    ui.ctx().data_mut(|d| d.insert_temp(state_id, st));
}

/// Compact non-rig Node Transform Keyframe trigger displayed inside `Transform & Material`
/// so users in Voxel / LowPoly / Character modes can keyframe any node without a skeleton.
pub fn show_node_transform_quick_key(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    node_id: NodeId,
) {
    let time_secs = scene
        .character_rig
        .as_ref()
        .map_or(0.0, CharacterRig::active_clip_time);
    let clip_index = scene
        .character_rig
        .as_ref()
        .map_or(0, |r| r.active_animation);

    ui.horizontal_wrapped(|ui| {
        if ui
            .small_button("+ Node Transform Key")
            .on_hover_text(
                "Insert a non-rig node transform keyframe at the current timeline playhead (creates 'SceneAnim' clip if none exists)",
            )
            .clicked()
        {
            let kf = scene
                .character_rig
                .as_ref()
                .and_then(|r| r.node_transform_overrides.get(&node_id).copied())
                .map(|mut cur| {
                    cur.time_secs = time_secs;
                    cur
                })
                .unwrap_or_else(|| Keyframe {
                    time_secs,
                    translation: Vec3::ZERO,
                    rotation: Quat::IDENTITY,
                    scale: Vec3::ONE,
                    interpolation: KeyframeInterpolation::Linear,
                });
            super::exec_history(
                ui.ctx(),
                history,
                scene,
                Command::SetNodeTransformKeyframe {
                    clip_index,
                    node_id,
                    keyframe: kf,
                },
            );
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find_text_center(shape: &egui::epaint::Shape, target: &str) -> Option<egui::Pos2> {
        match shape {
            egui::epaint::Shape::Text(t) if t.galley.job.text == target => {
                Some(t.pos + t.galley.size() * 0.5)
            }
            egui::epaint::Shape::Vec(v) => v.iter().find_map(|s| find_text_center(s, target)),
            _ => None,
        }
    }

    fn click_in_panel(
        ctx: &egui::Context,
        pos: egui::Pos2,
        draw: &mut impl FnMut(&egui::Context),
    ) -> egui::FullOutput {
        let rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(420.0, 1200.0),
        ));
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: rect,
                events: vec![
                    egui::Event::PointerMoved(pos),
                    egui::Event::PointerButton {
                        pos,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
            |c| draw(c),
        );
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: rect,
                events: vec![egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: egui::Modifiers::NONE,
                }],
                ..Default::default()
            },
            |c| draw(c),
        );
        // Settle frame so CollapsingHeader animations finish opening before inspecting child widgets.
        ctx.run(
            egui::RawInput {
                screen_rect: rect,
                time: Some(ctx.input(|i| i.time) + 1.0),
                ..Default::default()
            },
            |c| draw(c),
        )
    }

    #[test]
    fn s5_inspector_solvers_cloth_and_collider_undo_resync() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(&mut scene, Command::ApplyHumanoidRig)
            .unwrap();
        scene.selected_bone = Some(BoneId(1));

        let ctx = egui::Context::default();
        let rect = Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(420.0, 1200.0),
        ));

        let render_solvers = |c: &egui::Context, s: &mut SceneState, h: &mut HistoryStack| {
            egui::CentralPanel::default().show(c, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    show_rigging_and_solvers_section(ui, s, h);
                });
            });
        };

        // 1. Open Constraints header, click Upsert Constraint, verify constraint added & undoable
        let out0 = ctx.run(
            egui::RawInput {
                screen_rect: rect,
                ..Default::default()
            },
            |c| render_solvers(c, &mut scene, &mut history),
        );
        let con_hdr = out0
            .shapes
            .iter()
            .find_map(|cs| find_text_center(&cs.shape, "Constraints (0)"))
            .expect("Constraints header must render");
        let out_con = click_in_panel(&ctx, con_hdr, &mut |c| {
            render_solvers(c, &mut scene, &mut history)
        });
        let upsert_btn = out_con
            .shapes
            .iter()
            .find_map(|cs| find_text_center(&cs.shape, "Upsert Constraint"))
            .expect("Upsert Constraint button must render when expanded");
        let _ = click_in_panel(&ctx, upsert_btn, &mut |c| {
            render_solvers(c, &mut scene, &mut history)
        });
        assert_eq!(scene.character_rig.as_ref().unwrap().constraints.len(), 1);
        history.undo(&mut scene).unwrap();
        assert!(scene.character_rig.as_ref().unwrap().constraints.is_empty());

        // 2. Open Cloth Bone Grid & create grid without rig, verify undo restores None
        let mut cloth_scene = SceneState::new();
        let mut cloth_hist = HistoryStack::new();
        let cloth_ctx = egui::Context::default();
        let render_cloth = |c: &egui::Context, s: &mut SceneState, h: &mut HistoryStack| {
            egui::CentralPanel::default().show(c, |ui| {
                show_cloth_and_secondary_section(ui, s, h);
            });
        };
        let out_c0 = cloth_ctx.run(
            egui::RawInput {
                screen_rect: rect,
                ..Default::default()
            },
            |c| render_cloth(c, &mut cloth_scene, &mut cloth_hist),
        );
        let grid_hdr = out_c0
            .shapes
            .iter()
            .find_map(|cs| find_text_center(&cs.shape, "Cloth Bone Grid"))
            .expect("Cloth Bone Grid header must render even without a rig");
        let out_c1 = click_in_panel(&cloth_ctx, grid_hdr, &mut |c| {
            render_cloth(c, &mut cloth_scene, &mut cloth_hist)
        });
        let create_btn = out_c1
            .shapes
            .iter()
            .find_map(|cs| find_text_center(&cs.shape, "Create Cloth Grid"))
            .expect("Create Cloth Grid button must render");
        let _ = click_in_panel(&cloth_ctx, create_btn, &mut |c| {
            render_cloth(c, &mut cloth_scene, &mut cloth_hist)
        });
        assert!(
            cloth_scene
                .character_rig
                .as_ref()
                .is_some_and(|r| !r.bones.is_empty()),
            "Create Cloth Grid should initialize rig and cloth bones"
        );
        cloth_hist.undo(&mut cloth_scene).unwrap();
        assert!(cloth_scene.character_rig.is_none());

        // 3. Collider Undo resync: set collider via Command, render Bone Properties, undo, re-render -> draft resets to None
        history
            .execute(
                &mut scene,
                Command::SetBoneProperties {
                    bone_id: BoneId(1),
                    rotation_limits_deg: PropertyPatch::Unchanged,
                    inherit_rotation: None,
                    inherit_scale: None,
                    connected: None,
                    deform: None,
                    spring_stiffness: None,
                    spring_damping: None,
                    lod_level: None,
                    physics_collider: PropertyPatch::Set(BoneColliderMeta::Capsule {
                        radius: 0.25,
                        height: 0.6,
                    }),
                },
            )
            .unwrap();
        let props_hdr = out0
            .shapes
            .iter()
            .find_map(|cs| find_text_center(&cs.shape, "Bone Scale & Properties (Spine)"))
            .or_else(|| {
                let bname = &scene
                    .character_rig
                    .as_ref()
                    .unwrap()
                    .bone(BoneId(1))
                    .unwrap()
                    .name;
                let lbl = format!("Bone Scale & Properties ({bname})");
                out0.shapes
                    .iter()
                    .find_map(|cs| find_text_center(&cs.shape, &lbl))
            })
            .expect("Bone Scale & Properties header");
        let _ = click_in_panel(&ctx, props_hdr, &mut |c| {
            render_solvers(c, &mut scene, &mut history)
        });
        let state_id = egui::Id::new(("s5_rig_solvers_ui", scene.scene_uid()));
        let st_before = ctx
            .data(|d| d.get_temp::<RiggingSolversUiState>(state_id))
            .unwrap();
        assert!(st_before.collider_kind == ColliderKindChoice::Capsule);
        history.undo(&mut scene).unwrap();
        let _ = ctx.run(
            egui::RawInput {
                screen_rect: rect,
                ..Default::default()
            },
            |c| render_solvers(c, &mut scene, &mut history),
        );
        let st_after = ctx
            .data(|d| d.get_temp::<RiggingSolversUiState>(state_id))
            .unwrap();
        assert!(
            st_after.collider_kind == ColliderKindChoice::None,
            "undoing collider command must resync UI collider draft back to None"
        );
    }
}
