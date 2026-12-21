//! DP5 Character GUI Parity Panels (`CH-03`, `CH-04`, `CH-06`):
//! - Procedural Gait & Dynamic Action Clip Generators (`bake_rational_gait_clip`, `bake_dynamic_action_clip`)
//! - Anatomical Joint Limits & Center-of-Mass Balance Evaluator (`apply_anatomical_limits_to_rig`, `evaluate_center_of_mass_balance`)
//! - Mixamo Retargeting UI (`retarget_clip_from_mixamo`, `MIXAMO_TO_TESSEL_MAP`)
//! - Multi-Character Rig Manager (`append` + `prefix` + `offset` + `yaw_deg` + prefix list)

use std::collections::BTreeMap;

use egui::RichText;
use glam::{Quat, Vec2, Vec3};
use tessel_core::math::{
    anatomical_joint_profiles, apply_anatomical_limits_to_rig, apply_soft_joint_limit,
    bake_dynamic_action_clip, bake_rational_gait_clip, evaluate_center_of_mass_balance,
    match_anatomical_profile, AnatomySpecies, DynamicActionBakeKind, JumpBallisticsParams,
    KineticChainParams, MassPoint, PowerSlideParams, SideHopParams, SurfaceFrictionPreset,
};
use tessel_core::{
    BoneId, CharacterRig, Command, SceneState, DEFAULT_GRAVITY_MPS2, MIXAMO_TO_TESSEL_MAP,
};

use super::drag_vec3_row;
use super::theme::tokens;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ActionKindChoice {
    Jump,
    SideHop,
    PowerSlide,
    KineticStrike,
    LandingRoll,
    VaultMantle,
}

impl ActionKindChoice {
    const ALL: [Self; 6] = [
        Self::Jump,
        Self::SideHop,
        Self::PowerSlide,
        Self::KineticStrike,
        Self::LandingRoll,
        Self::VaultMantle,
    ];

    const fn label(self) -> &'static str {
        match self {
            Self::Jump => "Jump",
            Self::SideHop => "Side Hop",
            Self::PowerSlide => "Power Slide",
            Self::KineticStrike => "Kinetic Strike",
            Self::LandingRoll => "Landing Roll",
            Self::VaultMantle => "Vault / Mantle",
        }
    }

    const fn default_clip_name(self) -> &'static str {
        match self {
            Self::Jump => "Jump",
            Self::SideHop => "SideHop",
            Self::PowerSlide => "PowerSlide",
            Self::KineticStrike => "KineticStrike",
            Self::LandingRoll => "LandingRoll",
            Self::VaultMantle => "VaultMantle",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MultiRigPresetChoice {
    Humanoid,
    Starter,
}

#[derive(Clone)]
struct BalanceReportUi {
    com: [f32; 3],
    support_verts: usize,
    is_balanced: bool,
    signed_margin_m: f32,
    warnings: Vec<(BoneId, String, bool)>,
}

#[derive(Clone)]
struct CharacterDp5UiState {
    // Procedural Gait
    gait_species: AnatomySpecies,
    gait_speed_mps: f32,
    gait_leg_length_m: f32,
    gait_duration_secs: f32,
    gait_fps: u32,
    gait_clip_name: String,
    gait_activate: bool,
    gait_telemetry: Option<String>,
    // Procedural Dynamic Action
    action_kind: ActionKindChoice,
    action_clip_name: String,
    action_fps: u32,
    action_activate: bool,
    action_apex_m: f32,
    action_duration_secs: f32,
    action_horiz_mps: f32,
    action_side_left: bool,
    action_lateral_m: f32,
    action_slope_deg: f32,
    action_fall_m: f32,
    action_obstacle_m: f32,
    action_char_height_m: f32,
    // Anatomy & Balance
    anatomy_species: AnatomySpecies,
    anatomy_clamp_pose: bool,
    anatomy_status: Option<String>,
    balance_report: Option<BalanceReportUi>,
    // Mixamo Retarget
    mixamo_clip_name: String,
    mixamo_source_clip_idx: usize,
    mixamo_file_path: String,
    mixamo_height_scale: f32,
    mixamo_activate: bool,
    mixamo_status: Option<String>,
    // Multi-Rig Append
    multi_preset: MultiRigPresetChoice,
    multi_prefix: String,
    multi_offset: [f32; 3],
    multi_yaw_deg: f32,
    multi_include_clips: bool,
    multi_status: Option<String>,
}

impl Default for CharacterDp5UiState {
    fn default() -> Self {
        Self {
            gait_species: AnatomySpecies::Humanoid,
            gait_speed_mps: 1.45,
            gait_leg_length_m: 0.90,
            gait_duration_secs: 1.2,
            gait_fps: 24,
            gait_clip_name: "HumanoidGait".into(),
            gait_activate: true,
            gait_telemetry: None,
            action_kind: ActionKindChoice::Jump,
            action_clip_name: "Jump".into(),
            action_fps: 24,
            action_activate: true,
            action_apex_m: 0.55,
            action_duration_secs: 0.75,
            action_horiz_mps: 3.5,
            action_side_left: false,
            action_lateral_m: 1.4,
            action_slope_deg: 0.0,
            action_fall_m: 2.6,
            action_obstacle_m: 1.1,
            action_char_height_m: 1.75,
            anatomy_species: AnatomySpecies::Humanoid,
            anatomy_clamp_pose: true,
            anatomy_status: None,
            balance_report: None,
            mixamo_clip_name: "MixamoRetargeted".into(),
            mixamo_source_clip_idx: 0,
            mixamo_file_path: String::new(),
            mixamo_height_scale: 1.0,
            mixamo_activate: true,
            mixamo_status: None,
            multi_preset: MultiRigPresetChoice::Humanoid,
            multi_prefix: "P2_".into(),
            multi_offset: [1.5, 0.0, 0.0],
            multi_yaw_deg: 0.0,
            multi_include_clips: true,
            multi_status: None,
        }
    }
}

fn species_combo(ui: &mut egui::Ui, id_salt: impl std::hash::Hash, species: &mut AnatomySpecies) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Species")
                .size(10.5)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        egui::ComboBox::from_id_salt(id_salt)
            .width(105.0)
            .selected_text(species.as_str())
            .show_ui(ui, |ui| {
                for sp in [
                    AnatomySpecies::Humanoid,
                    AnatomySpecies::Quadruped,
                    AnatomySpecies::Avian,
                ] {
                    ui.selectable_value(species, sp, sp.as_str());
                }
            });
    });
}

fn evaluate_rig_balance(rig: &CharacterRig, species: AnatomySpecies) -> Option<BalanceReportUi> {
    if rig.bones.is_empty() {
        return None;
    }
    let world = rig.world_pose_matrices();
    let profiles = anatomical_joint_profiles(species);
    let mut masses = Vec::with_capacity(rig.bones.len());
    let mut foot_contacts = Vec::new();
    let mut lowest_y = f32::INFINITY;
    let mut warnings = Vec::new();

    for bone in &rig.bones {
        let pos = world
            .get(&bone.id)
            .map(|m| m.transform_point3(Vec3::ZERO))
            .unwrap_or(bone.pose_local.translation);
        let lower = bone.name.to_ascii_lowercase();
        let mass = if lower.contains("hips")
            || lower.contains("pelvis")
            || lower.contains("torso")
            || lower.contains("chest")
            || lower.contains("spine")
        {
            14.0
        } else if lower.contains("head") {
            5.0
        } else if lower.contains("thigh") || lower.contains("femur") || lower.contains("upperleg") {
            7.0
        } else if lower.contains("shin") || lower.contains("tibia") || lower.contains("lowerleg") {
            3.5
        } else {
            1.5
        };
        masses.push(MassPoint {
            position: pos,
            mass,
        });
        lowest_y = lowest_y.min(pos.y);

        if lower.contains("foot")
            || lower.contains("toe")
            || lower.contains("ankle")
            || lower.contains("paw")
            || lower.contains("claw")
        {
            foot_contacts.push(Vec2::new(pos.x, pos.z));
        }

        if let Some(prof) = match_anatomical_profile(&bone.name, &profiles) {
            if let Ok(res) =
                apply_soft_joint_limit(bone.pose_local.rotation, prof.twist_axis, &prof.limit)
            {
                if res.was_clamped || res.in_soft_zone {
                    warnings.push((bone.id, bone.name.clone(), res.was_clamped));
                }
            }
        }
    }
    if foot_contacts.is_empty() {
        for mp in &masses {
            if (mp.position.y - lowest_y).abs() <= 0.15 {
                foot_contacts.push(Vec2::new(mp.position.x, mp.position.z));
            }
        }
    }
    let balance = evaluate_center_of_mass_balance(&masses, &foot_contacts).ok()?;
    Some(BalanceReportUi {
        com: balance.center_of_mass.to_array(),
        support_verts: balance.support_polygon_xz.len(),
        is_balanced: balance.is_balanced,
        signed_margin_m: balance.signed_margin_m,
        warnings,
    })
}

/// Builds the atomic command transaction to append a prefixed multi-character rig preset (`CH-06`).
pub(crate) fn build_append_multi_rig_commands(
    rig: &CharacterRig,
    humanoid: bool,
    prefix: &str,
    offset: Vec3,
    yaw_deg: f32,
    include_default_clips: bool,
) -> Option<Command> {
    let template = if humanoid {
        CharacterRig::humanoid_template()
    } else {
        CharacterRig::biped_template()
    };
    let base_id = rig
        .bones
        .iter()
        .map(|b| b.id.0)
        .max()
        .and_then(|m| m.checked_add(1))
        .unwrap_or(0);
    let base_rig_clips: Vec<String> = rig.animations.iter().map(|c| c.name.clone()).collect();
    let yaw_q = Quat::from_rotation_y(yaw_deg.to_radians());

    let mut cmds = Vec::with_capacity(template.bones.len() + 4);
    let mut id_map = BTreeMap::new();
    let mut appended_root: Option<BoneId> = None;

    for (i, b) in template.bones.iter().enumerate() {
        let offset_u32 = u32::try_from(i).ok()?;
        let new_id = BoneId(base_id.checked_add(offset_u32)?);
        id_map.insert(b.id, new_id);
        let new_parent = b.parent.and_then(|p| id_map.get(&p).copied());
        let pos = if new_parent.is_none() {
            appended_root = Some(new_id);
            offset + b.rest_local.translation
        } else {
            b.rest_local.translation
        };
        cmds.push(Command::AddBone {
            name: format!("{prefix}{}", b.name),
            parent: new_parent,
            position: pos,
        });
    }
    if let Some(root_id) = appended_root {
        if yaw_deg.abs() > 1e-4 {
            cmds.push(Command::SetBoneRestRotation {
                bone_id: root_id,
                rotation: yaw_q,
            });
        }
    }
    if include_default_clips {
        for tmpl_clip in &template.animations {
            if let Some(clip_idx) = base_rig_clips.iter().position(|n| n == &tmpl_clip.name) {
                for ch in &tmpl_clip.channels {
                    if let Some(&mapped_bone) = id_map.get(&ch.bone_id) {
                        for kf in &ch.keyframes {
                            cmds.push(Command::SetAnimationKeyframe {
                                clip_index: clip_idx,
                                bone_id: mapped_bone,
                                keyframe: *kf,
                            });
                        }
                    }
                }
            }
        }
    }
    (!cmds.is_empty()).then_some(Command::Transaction(cmds))
}

fn detect_rig_prefixes(rig: &CharacterRig) -> Vec<(String, usize, BoneId)> {
    let mut groups: BTreeMap<String, (usize, BoneId)> = BTreeMap::new();
    for b in &rig.bones {
        let prefix = match b.name.find('_') {
            Some(pos) if pos > 0 && pos <= 12 => b.name[..=pos].to_string(),
            _ => "(Root)".to_string(),
        };
        groups
            .entry(prefix)
            .and_modify(|(cnt, _)| *cnt += 1)
            .or_insert((1, b.id));
    }
    groups
        .into_iter()
        .map(|(pfx, (cnt, root_id))| (pfx, cnt, root_id))
        .collect()
}

/// Renders the DP5 Character GUI parity sub-sections (`CH-03`, `CH-04`, `CH-06`)
/// inside `show_rigging_and_solvers_section`.
pub(crate) fn show_dp5_character_parity_sections(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    pending_cmds: &mut Vec<Command>,
) {
    let Some(rig) = scene.character_rig.as_ref() else {
        return;
    };
    let state_id = egui::Id::new(("dp5_char_parity_ui", scene.scene_uid()));
    let mut st = ui
        .ctx()
        .data(|d| d.get_temp::<CharacterDp5UiState>(state_id))
        .unwrap_or_default();

    let mut select_bone_req: Option<BoneId> = None;

    // 1. Procedural Gait & Action Clips (`CH-03`)
    egui::CollapsingHeader::new(
        RichText::new("Procedural Gait & Actions")
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    )
    .id_salt("dp5_sub_procedural_motion")
    .default_open(false)
    .show(ui, |ui| {
        ui.label(
            RichText::new("Gait Cycle Generator (Froude)")
                .strong()
                .size(10.5)
                .color(tokens::PRIMARY),
        );
        species_combo(ui, "dp5_gait_species", &mut st.gait_species);
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Clip")
                    .size(10.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            ui.add(egui::TextEdit::singleline(&mut st.gait_clip_name).desired_width(110.0));
        });
        ui.add(egui::Slider::new(&mut st.gait_speed_mps, 0.1..=10.0).text("Speed m/s"));
        ui.add(egui::Slider::new(&mut st.gait_leg_length_m, 0.2..=2.5).text("Leg (m)"));
        ui.horizontal(|ui| {
            ui.add(
                egui::DragValue::new(&mut st.gait_duration_secs)
                    .speed(0.05)
                    .range(0.2..=15.0)
                    .prefix("Dur ")
                    .suffix("s"),
            );
            ui.add(
                egui::DragValue::new(&mut st.gait_fps)
                    .range(6..=60)
                    .prefix("FPS "),
            );
            ui.checkbox(&mut st.gait_activate, "Act");
        });
        if ui
            .add_enabled(
                !rig.bones.is_empty(),
                egui::Button::new("Generate Gait Clip").small(),
            )
            .clicked()
        {
            let cname = if st.gait_clip_name.trim().is_empty() {
                format!("{}_gait", st.gait_species.as_str())
            } else {
                st.gait_clip_name.trim().to_string()
            };
            match bake_rational_gait_clip(
                rig,
                st.gait_species,
                st.gait_speed_mps,
                st.gait_leg_length_m,
                st.gait_duration_secs,
                st.gait_fps,
                &cname,
            ) {
                Ok((clip, summary)) => {
                    st.gait_telemetry = Some(format!(
                        "{} (Fr={:.2}, stride={:.2}m, duty={:.2})",
                        summary.mode.as_str(),
                        summary.froude_number,
                        summary.stride_length_m,
                        summary.duty_factor
                    ));
                    pending_cmds.push(Command::UpsertAnimationClip {
                        clip,
                        activate: st.gait_activate,
                    });
                }
                Err(e) => {
                    st.gait_telemetry = Some(format!("Error: {e}"));
                }
            }
        }
        if let Some(tel) = &st.gait_telemetry {
            ui.label(
                RichText::new(tel)
                    .size(9.5)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
        }

        ui.separator();
        ui.label(
            RichText::new("Dynamic Action Clip")
                .strong()
                .size(10.5)
                .color(tokens::PRIMARY),
        );
        ui.horizontal(|ui| {
            let prev_kind = st.action_kind;
            egui::ComboBox::from_id_salt("dp5_action_kind")
                .width(115.0)
                .selected_text(st.action_kind.label())
                .show_ui(ui, |ui| {
                    for ak in ActionKindChoice::ALL {
                        ui.selectable_value(&mut st.action_kind, ak, ak.label());
                    }
                });
            if st.action_kind != prev_kind {
                st.action_clip_name = st.action_kind.default_clip_name().to_string();
            }
            ui.add(egui::TextEdit::singleline(&mut st.action_clip_name).desired_width(86.0));
        });
        match st.action_kind {
            ActionKindChoice::Jump => {
                ui.add(egui::Slider::new(&mut st.action_apex_m, 0.1..=3.0).text("Apex (m)"));
                ui.add(egui::Slider::new(&mut st.action_horiz_mps, 0.0..=12.0).text("Speed m/s"));
            }
            ActionKindChoice::SideHop => {
                ui.checkbox(&mut st.action_side_left, "Direction Left (-X)");
                ui.add(egui::Slider::new(&mut st.action_lateral_m, 0.3..=4.0).text("Dist (m)"));
                ui.add(egui::Slider::new(&mut st.action_apex_m, 0.1..=1.5).text("Height (m)"));
            }
            ActionKindChoice::PowerSlide => {
                ui.add(egui::Slider::new(&mut st.action_horiz_mps, 1.0..=15.0).text("Init m/s"));
                ui.add(egui::Slider::new(&mut st.action_slope_deg, -30.0..=30.0).text("Slope°"));
            }
            ActionKindChoice::KineticStrike => {
                ui.add(egui::Slider::new(&mut st.action_duration_secs, 0.3..=2.5).text("Dur (s)"));
            }
            ActionKindChoice::LandingRoll => {
                ui.add(egui::Slider::new(&mut st.action_fall_m, 0.5..=8.0).text("Fall (m)"));
                ui.add(egui::Slider::new(&mut st.action_horiz_mps, 0.5..=10.0).text("Fwd m/s"));
            }
            ActionKindChoice::VaultMantle => {
                ui.add(egui::Slider::new(&mut st.action_obstacle_m, 0.3..=2.5).text("Wall (m)"));
                ui.add(egui::Slider::new(&mut st.action_char_height_m, 0.8..=2.5).text("Char (m)"));
            }
        }
        ui.horizontal(|ui| {
            ui.add(
                egui::DragValue::new(&mut st.action_fps)
                    .range(6..=60)
                    .prefix("FPS "),
            );
            ui.checkbox(&mut st.action_activate, "Activate");
            if ui
                .add_enabled(
                    !rig.bones.is_empty(),
                    egui::Button::new("Generate Action Clip").small(),
                )
                .clicked()
            {
                let kind = match st.action_kind {
                    ActionKindChoice::Jump => DynamicActionBakeKind::Jump(JumpBallisticsParams {
                        apex_height_m: st.action_apex_m,
                        horizontal_speed_mps: st.action_horiz_mps,
                        start_y: 0.0,
                        landing_y: 0.0,
                        gravity: DEFAULT_GRAVITY_MPS2,
                    }),
                    ActionKindChoice::SideHop => DynamicActionBakeKind::SideHop(SideHopParams {
                        direction_sign: if st.action_side_left { -1.0 } else { 1.0 },
                        lateral_distance_m: st.action_lateral_m,
                        hop_height_m: st.action_apex_m.clamp(0.05, 1.5),
                    }),
                    ActionKindChoice::PowerSlide => {
                        DynamicActionBakeKind::PowerSlide(PowerSlideParams {
                            initial_speed_mps: st.action_horiz_mps.max(0.5),
                            slope_deg: st.action_slope_deg,
                            friction: SurfaceFrictionPreset::Dirt,
                            gravity: DEFAULT_GRAVITY_MPS2,
                        })
                    }
                    ActionKindChoice::KineticStrike => {
                        DynamicActionBakeKind::KineticStrike(KineticChainParams {
                            duration_secs: st.action_duration_secs.clamp(0.25, 3.0),
                            segment_delay_secs: 0.055,
                            peak_omega_rad_s: 14.0,
                            lever_length_m: 1.15,
                        })
                    }
                    ActionKindChoice::LandingRoll => DynamicActionBakeKind::LandingRoll {
                        fall_height_m: st.action_fall_m,
                        forward_speed_mps: st.action_horiz_mps,
                    },
                    ActionKindChoice::VaultMantle => DynamicActionBakeKind::VaultMantle {
                        obstacle_height_m: st.action_obstacle_m,
                        character_height_m: st.action_char_height_m,
                    },
                };
                let cname = if st.action_clip_name.trim().is_empty() {
                    st.action_kind.default_clip_name().to_string()
                } else {
                    st.action_clip_name.trim().to_string()
                };
                if let Ok(clip) = bake_dynamic_action_clip(rig, kind, st.action_fps, &cname) {
                    pending_cmds.push(Command::UpsertAnimationClip {
                        clip,
                        activate: st.action_activate,
                    });
                }
            }
        });
    });

    // 2. Anatomical Limits & CoM Balance (`CH-03`)
    egui::CollapsingHeader::new(
        RichText::new("Anatomy Limits & Balance")
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    )
    .id_salt("dp5_sub_anatomy_balance")
    .default_open(false)
    .show(ui, |ui| {
        species_combo(ui, "dp5_anatomy_species", &mut st.anatomy_species);
        ui.checkbox(&mut st.anatomy_clamp_pose, "Clamp current pose");
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    !rig.bones.is_empty(),
                    egui::Button::new("Apply Anatomical Limits").small(),
                )
                .clicked()
            {
                let mut next_rig = rig.clone();
                match apply_anatomical_limits_to_rig(
                    &mut next_rig,
                    st.anatomy_species,
                    st.anatomy_clamp_pose,
                ) {
                    Ok((matched, clamped)) => {
                        st.anatomy_status = Some(format!(
                            "Applied {} limits ({matched} bones matched, {clamped} clamped).",
                            st.anatomy_species.as_str()
                        ));
                        pending_cmds.push(Command::SetCharacterRig {
                            rig: Some(next_rig),
                        });
                    }
                    Err(e) => {
                        st.anatomy_status = Some(format!("Failed: {e}"));
                    }
                }
            }
            if ui
                .add_enabled(
                    !rig.bones.is_empty(),
                    egui::Button::new("Evaluate Balance (CoM)").small(),
                )
                .clicked()
            {
                st.balance_report = evaluate_rig_balance(rig, st.anatomy_species);
            }
        });
        if let Some(msg) = &st.anatomy_status {
            ui.label(
                RichText::new(msg)
                    .size(9.5)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
        }
        if let Some(rep) = &st.balance_report {
            let (badge, color) = if rep.is_balanced {
                ("BALANCED", egui::Color32::from_rgb(82, 224, 152))
            } else {
                ("UNBALANCED", egui::Color32::from_rgb(245, 98, 98))
            };
            ui.horizontal(|ui| {
                ui.label(RichText::new(badge).strong().size(10.5).color(color));
                ui.label(
                    RichText::new(format!(
                        "margin {:+.3}m | support {} pts",
                        rep.signed_margin_m, rep.support_verts
                    ))
                    .monospace()
                    .size(9.5)
                    .color(tokens::ON_SURFACE_VARIANT),
                );
            });
            ui.label(
                RichText::new(format!(
                    "CoM: [{:.2}, {:.2}, {:.2}]",
                    rep.com[0], rep.com[1], rep.com[2]
                ))
                .monospace()
                .size(9.5)
                .color(tokens::ON_SURFACE_VARIANT),
            );
            if !rep.warnings.is_empty() {
                ui.label(
                    RichText::new(format!("Joint Warnings ({}):", rep.warnings.len()))
                        .size(9.5)
                        .color(egui::Color32::from_rgb(245, 183, 59)),
                );
                for (bid, bname, hard) in rep.warnings.iter().take(6) {
                    ui.horizontal(|ui| {
                        let tag = if *hard { "HARD" } else { "SOFT" };
                        if ui.small_button(format!("{bname} [{tag}]")).clicked() {
                            select_bone_req = Some(*bid);
                        }
                    });
                }
            }
        }
    });

    // 3. Mixamo Retargeting (`CH-04`)
    egui::CollapsingHeader::new(
        RichText::new("Mixamo Retarget")
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    )
    .id_salt("dp5_sub_mixamo_retarget")
    .default_open(false)
    .show(ui, |ui| {
        let mapped_targets = MIXAMO_TO_TESSEL_MAP
            .iter()
            .filter(|(_, tessel_name)| {
                rig.bones
                    .iter()
                    .any(|b| b.name.eq_ignore_ascii_case(tessel_name))
            })
            .count();
        ui.label(
            RichText::new(format!(
                "Rig matches {mapped_targets}/{} Mixamo humanoid bones",
                MIXAMO_TO_TESSEL_MAP.len()
            ))
            .size(10.0)
            .color(tokens::ON_SURFACE_VARIANT),
        );
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Output")
                    .size(10.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            ui.add(egui::TextEdit::singleline(&mut st.mixamo_clip_name).desired_width(110.0));
        });
        ui.add(egui::Slider::new(&mut st.mixamo_height_scale, 0.1..=3.0).text("Hip Scale"));
        ui.checkbox(&mut st.mixamo_activate, "Activate retargeted clip");

        if !rig.animations.is_empty() {
            if st.mixamo_source_clip_idx >= rig.animations.len() {
                st.mixamo_source_clip_idx = 0;
            }
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Source")
                        .size(10.0)
                        .color(tokens::ON_SURFACE_VARIANT),
                );
                let sel_lbl = rig
                    .animations
                    .get(st.mixamo_source_clip_idx)
                    .map(|c| c.name.as_str())
                    .unwrap_or("None");
                egui::ComboBox::from_id_salt("dp5_mixamo_src_clip")
                    .width(105.0)
                    .selected_text(sel_lbl)
                    .show_ui(ui, |ui| {
                        for (ci, c) in rig.animations.iter().enumerate() {
                            ui.selectable_value(&mut st.mixamo_source_clip_idx, ci, &c.name);
                        }
                    });
            });
            if ui.small_button("Retarget From Clip").clicked() {
                if let Some(src_clip) = rig.animations.get(st.mixamo_source_clip_idx) {
                    let tracks: Vec<(String, Vec<tessel_core::Keyframe>)> = src_clip
                        .channels
                        .iter()
                        .filter_map(|ch| {
                            rig.bone(ch.bone_id)
                                .map(|b| (b.name.clone(), ch.keyframes.clone()))
                        })
                        .collect();
                    let cname = if st.mixamo_clip_name.trim().is_empty() {
                        "MixamoRetargeted".to_string()
                    } else {
                        st.mixamo_clip_name.trim().to_string()
                    };
                    if tracks.is_empty() {
                        st.mixamo_status = Some("Selected clip has no bone channels.".into());
                    } else {
                        st.mixamo_status = Some(format!(
                            "Retargeted {} tracks into '{cname}'.",
                            tracks.len()
                        ));
                        pending_cmds.push(Command::RetargetClipFromMixamo {
                            tracks,
                            clip_name: cname,
                            duration_secs: src_clip.duration_secs.max(0.05),
                            height_scale: st.mixamo_height_scale,
                            activate: st.mixamo_activate,
                        });
                    }
                }
            }
        }

        ui.separator();
        ui.horizontal(|ui| {
            ui.add(
                egui::TextEdit::singleline(&mut st.mixamo_file_path)
                    .desired_width(135.0)
                    .hint_text("Mixamo .glb / .tesselrig.json path"),
            );
            if ui
                .add_enabled(
                    !st.mixamo_file_path.trim().is_empty() && !rig.bones.is_empty(),
                    egui::Button::new("Retarget File").small(),
                )
                .clicked()
            {
                let path = std::path::PathBuf::from(st.mixamo_file_path.trim());
                match tessel_io::import_rig_from_path(&path) {
                    Ok(imported) => {
                        if let Some(src_clip) = imported.animations.first() {
                            let tracks: Vec<(String, Vec<tessel_core::Keyframe>)> = src_clip
                                .channels
                                .iter()
                                .filter_map(|ch| {
                                    imported
                                        .bone(ch.bone_id)
                                        .map(|b| (b.name.clone(), ch.keyframes.clone()))
                                })
                                .collect();
                            let cname = if st.mixamo_clip_name.trim().is_empty() {
                                src_clip.name.clone()
                            } else {
                                st.mixamo_clip_name.trim().to_string()
                            };
                            if tracks.is_empty() {
                                st.mixamo_status =
                                    Some("Imported file has 0 bone channels.".into());
                            } else {
                                st.mixamo_status = Some(format!(
                                    "Retargeted {} channels from file into '{cname}'.",
                                    tracks.len()
                                ));
                                pending_cmds.push(Command::RetargetClipFromMixamo {
                                    tracks,
                                    clip_name: cname,
                                    duration_secs: src_clip.duration_secs.max(0.05),
                                    height_scale: st.mixamo_height_scale,
                                    activate: st.mixamo_activate,
                                });
                            }
                        } else {
                            st.mixamo_status = Some("File contains no animation clips.".into());
                        }
                    }
                    Err(e) => {
                        st.mixamo_status = Some(format!("Import error: {e}"));
                    }
                }
            }
        });
        if let Some(msg) = &st.mixamo_status {
            ui.label(
                RichText::new(msg)
                    .size(9.5)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
        }
    });

    // 4. Multi-Character Rig Management (`CH-06`)
    let rig_prefixes = detect_rig_prefixes(rig);
    egui::CollapsingHeader::new(
        RichText::new(format!("Multi-Rig Manager ({})", rig_prefixes.len()))
            .strong()
            .size(11.0)
            .color(tokens::ON_SURFACE),
    )
    .id_salt("dp5_sub_multi_rig")
    .default_open(false)
    .show(ui, |ui| {
        for (pfx, count, root_bid) in &rig_prefixes {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("{pfx} ({count} bones)"))
                        .size(10.0)
                        .color(tokens::ON_SURFACE),
                );
                if ui.small_button("Select Root").clicked() {
                    select_bone_req = Some(*root_bid);
                }
            });
        }
        ui.separator();
        ui.horizontal(|ui| {
            ui.selectable_value(
                &mut st.multi_preset,
                MultiRigPresetChoice::Humanoid,
                "Humanoid (19)",
            );
            ui.selectable_value(
                &mut st.multi_preset,
                MultiRigPresetChoice::Starter,
                "Biped (7)",
            );
        });
        ui.horizontal(|ui| {
            ui.label(
                RichText::new("Prefix")
                    .size(10.0)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            ui.add(egui::TextEdit::singleline(&mut st.multi_prefix).desired_width(84.0));
        });
        drag_vec3_row(ui, "Offset", &mut st.multi_offset, 0.05);
        ui.add(egui::Slider::new(&mut st.multi_yaw_deg, -180.0..=180.0).text("Yaw°"));
        ui.checkbox(&mut st.multi_include_clips, "Include default clips");
        if ui
            .add_enabled(
                !st.multi_prefix.trim().is_empty(),
                egui::Button::new("+ Append Character Rig").small(),
            )
            .clicked()
        {
            let pfx = st.multi_prefix.trim();
            let offset = if st.multi_offset.iter().all(|v| v.is_finite()) {
                Vec3::from_array(st.multi_offset)
            } else {
                Vec3::ZERO
            };
            if let Some(cmd) = build_append_multi_rig_commands(
                rig,
                st.multi_preset == MultiRigPresetChoice::Humanoid,
                pfx,
                offset,
                st.multi_yaw_deg,
                st.multi_include_clips,
            ) {
                st.multi_status = Some(format!("Appended rig with prefix '{pfx}'."));
                // Bump default prefix suggestion (P2_ -> P3_)
                let next_idx = rig_prefixes.len() + 2;
                st.multi_prefix = format!("P{next_idx}_");
                st.multi_offset[0] += 1.5;
                pending_cmds.push(cmd);
            }
        }
        if let Some(msg) = &st.multi_status {
            ui.label(
                RichText::new(msg)
                    .size(9.5)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
        }
    });

    ui.ctx().data_mut(|d| d.insert_temp(state_id, st));
    if let Some(bid) = select_bone_req {
        scene.selected_bone = Some(bid);
        scene.dirty_viewport = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tessel_core::{AppMode, HistoryStack};

    #[test]
    fn dp5_character_gui_parity_sections_balance_and_multi_rig_append() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(&mut scene, Command::SetMode(AppMode::Character))
            .unwrap();
        history
            .execute(&mut scene, Command::ApplyHumanoidRig)
            .unwrap();

        // 1. Evaluate balance on humanoid template
        let rig = scene.character_rig.as_ref().unwrap();
        let rep = evaluate_rig_balance(rig, AnatomySpecies::Humanoid).expect("balance report");
        assert!(rep.support_verts >= 1);
        assert!(rep.com.iter().all(|v| v.is_finite()));

        // 2. Append multi-character rig with prefix "P2_" and offset
        let orig_bones = rig.bones.len();
        let append_cmd =
            build_append_multi_rig_commands(rig, true, "P2_", Vec3::new(1.5, 0.0, 0.0), 90.0, true)
                .expect("append multi-rig command");
        history.execute(&mut scene, append_cmd).unwrap();
        let updated_rig = scene.character_rig.as_ref().unwrap();
        assert_eq!(updated_rig.bones.len(), orig_bones * 2);
        assert!(updated_rig.bones.iter().any(|b| b.name == "P2_Root"));

        let prefixes = detect_rig_prefixes(updated_rig);
        assert!(prefixes.iter().any(|(p, _, _)| p == "P2_"));

        // 3. Render DP5 sections in headless egui without panics
        let ctx = egui::Context::default();
        let mut pending_cmds = Vec::new();
        let _ = ctx.run(egui::RawInput::default(), |c| {
            egui::SidePanel::right("dp5_test_panel").show(c, |ui| {
                show_dp5_character_parity_sections(ui, &mut scene, &mut pending_cmds);
            });
        });
    }
}
