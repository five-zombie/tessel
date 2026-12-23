use glam::{EulerRot, Mat4, Quat, Vec3};

use crate::error::CoreError;

use super::constraints::{safe_decompose_trs, safe_matrix_rotation, safe_quat_normalize};
use super::nano::BoneId;
use super::rig::CharacterRig;

/// Analytic two-bone IK: rotates `root` and `mid` so the chain end reaches
/// `target`. Returns world-space rotation deltas `(root_delta, mid_delta)`
/// applied as `new_world = delta * old_world`.
///
/// `pole` steers the elbow/knee bend plane; when it is parallel to the aim
/// direction (or zero) a stable perpendicular fallback is picked, so the
/// solver never returns NaN. Out-of-reach targets clamp to max extension;
/// targets inside the inner radius clamp to max folding.
pub fn solve_two_bone_ik(
    root_pos: Vec3,
    mid_pos: Vec3,
    end_pos: Vec3,
    target: Vec3,
    pole: Vec3,
) -> Option<(Quat, Quat)> {
    if !root_pos.is_finite()
        || !mid_pos.is_finite()
        || !end_pos.is_finite()
        || !target.is_finite()
        || !pole.is_finite()
    {
        return None;
    }
    let l1 = (mid_pos - root_pos).length();
    let l2 = (end_pos - mid_pos).length();
    if l1 < 1e-6 || l2 < 1e-6 {
        return None;
    }
    let mut to_target = target - root_pos;
    let mut dist = to_target.length();
    if dist < 1e-6 {
        return None;
    }
    to_target /= dist;
    // Clamp reach: [|l1-l2|, l1+l2] with an epsilon scaled to the shorter segment so even
    // extreme segment ratios stay strictly ordered (lo < hi) and never panic in f32::clamp.
    let reach_eps = l1.min(l2) * 1e-3;
    let max_reach = l1 + l2 - reach_eps;
    let min_reach = (l1 - l2).abs() + reach_eps;
    let lo = min_reach.max(1e-6);
    let hi = max_reach.max(1e-6);
    if lo >= hi {
        return None;
    }
    dist = dist.clamp(lo, hi);

    // Bend direction: pole component perpendicular to the aim axis.
    let mut bend = pole - to_target * pole.dot(to_target);
    if bend.length_squared() < 1e-10 {
        bend = perpendicular_fallback(to_target);
    }
    bend = bend.normalize_or_zero();
    if bend.length_squared() < 1e-10 {
        return None;
    }

    // Law of cosines: distance from root along the aim axis to the new elbow.
    let a1 = (l1 * l1 - l2 * l2 + dist * dist) / (2.0 * dist);
    let h_sq = (l1 * l1 - a1 * a1).max(0.0);
    let new_mid = root_pos + to_target * a1 + bend * h_sq.sqrt();

    let old_mid_dir = (mid_pos - root_pos).normalize_or_zero();
    let new_mid_dir = (new_mid - root_pos).normalize_or_zero();
    if old_mid_dir.length_squared() < 1e-10 || new_mid_dir.length_squared() < 1e-10 {
        return None;
    }
    let root_delta = Quat::from_rotation_arc(old_mid_dir, new_mid_dir);

    // End effector rides on the mid joint: rotate its offset, then aim it.
    let old_end_offset = end_pos - mid_pos;
    let rotated_offset = root_delta * old_end_offset;
    if rotated_offset.length_squared() < 1e-12 {
        return None;
    }
    let clamped_target = root_pos + to_target * dist;
    let want_dir = (clamped_target - new_mid).normalize_or_zero();
    let have_dir = rotated_offset.normalize_or_zero();
    if want_dir.length_squared() < 1e-10 || have_dir.length_squared() < 1e-10 {
        return None;
    }
    let mid_delta = Quat::from_rotation_arc(have_dir, want_dir);
    if !mid_delta.is_finite() || !root_delta.is_finite() {
        return None;
    }
    Some((root_delta, mid_delta))
}

/// Any unit vector perpendicular to `axis` (stable fallback chain).
fn perpendicular_fallback(axis: Vec3) -> Vec3 {
    let candidate = if axis.y.abs() < 0.9 { Vec3::Y } else { Vec3::X };
    (candidate - axis * axis.dot(candidate)).normalize_or_zero()
}

/// Solves IK against a live rig and returns the LOCAL pose rotations to set
/// on `root` and `mid`. Validates the parent chain `root <- mid <- end`,
/// respects `inherit_rotation`, and compensates `mid` when `root` hits `rotation_limits_deg`.
/// `pole` defaults to world +Z (knees/elbows bend forward) when `None`.
pub fn solve_for_rig(
    rig: &CharacterRig,
    root: BoneId,
    mid: BoneId,
    end: BoneId,
    target: Vec3,
    pole: Option<Vec3>,
) -> Result<(Quat, Quat), CoreError> {
    if !target.is_finite() {
        return Err(CoreError::OutOfBounds);
    }
    let pole = pole.unwrap_or(Vec3::Z);
    if !pole.is_finite() {
        return Err(CoreError::OutOfBounds);
    }
    let root_bone = rig.bone(root).ok_or(CoreError::OutOfBounds)?;
    let mid_bone = rig.bone(mid).ok_or(CoreError::OutOfBounds)?;
    if mid_bone.parent != Some(root) {
        return Err(CoreError::OutOfBounds);
    }
    let end_bone = rig.bone(end).ok_or(CoreError::OutOfBounds)?;
    if end_bone.parent != Some(mid) {
        return Err(CoreError::OutOfBounds);
    }

    let world = rig.world_pose_matrices();
    let joint_pos = |id: BoneId| -> Option<Vec3> {
        world
            .get(&id)
            .map(|m| m.transform_point3(Vec3::ZERO))
            .filter(|p| p.is_finite())
    };
    let root_pos = joint_pos(root).ok_or(CoreError::OutOfBounds)?;
    let mid_pos = joint_pos(mid).ok_or(CoreError::OutOfBounds)?;
    let end_pos = joint_pos(end).ok_or(CoreError::OutOfBounds)?;

    let (root_delta, mid_delta) = solve_two_bone_ik(root_pos, mid_pos, end_pos, target, pole)
        .ok_or(CoreError::OutOfBounds)?;

    let root_parent_rot = if root_bone.inherit_rotation {
        root_bone
            .parent
            .and_then(|pid| world.get(&pid))
            .map(|&m| safe_matrix_rotation(m))
            .unwrap_or(Quat::IDENTITY)
    } else {
        Quat::IDENTITY
    };
    let root_world_old = world
        .get(&root)
        .map(|&m| safe_matrix_rotation(m))
        .ok_or(CoreError::OutOfBounds)?;
    let mid_world_old = world
        .get(&mid)
        .map(|&m| safe_matrix_rotation(m))
        .ok_or(CoreError::OutOfBounds)?;

    let mut root_world_desired = safe_quat_normalize(root_delta * root_world_old);
    // When `mid_bone` inherits rotation and has a Z-locked hinge limit (e.g. anatomical elbow/knee),
    // twist `root_world_desired` strictly around the new upper-limb axis so `mid_bone`'s local X
    // hinge axis aligns with the IK bend axis without moving `mid_pos` (#32).
    if mid_bone.inherit_rotation {
        if let Some((min_d, max_d)) = mid_bone.rotation_limits_deg {
            let z_span = (max_d[2] - min_d[2]).abs();
            let x_span = (max_d[0] - min_d[0]).abs();
            if z_span < 10.0 && x_span > 15.0 {
                let (bend_axis_w, bend_angle) = mid_delta.to_axis_angle();
                let upper_dir_new = (root_delta * (mid_pos - root_pos)).normalize_or_zero();
                if bend_angle > 1e-4
                    && bend_axis_w.is_finite()
                    && upper_dir_new.length_squared() > 1e-8
                {
                    let prefer_neg_x = min_d[0].abs() > max_d[0].abs();
                    let want_x = if prefer_neg_x {
                        -bend_axis_w
                    } else {
                        bend_axis_w
                    };
                    let cur_x = root_world_desired * Vec3::X;
                    let p_cur =
                        (cur_x - upper_dir_new * cur_x.dot(upper_dir_new)).normalize_or_zero();
                    let p_want =
                        (want_x - upper_dir_new * want_x.dot(upper_dir_new)).normalize_or_zero();
                    if p_cur.length_squared() > 1e-6 && p_want.length_squared() > 1e-6 {
                        let twist_rad = upper_dir_new
                            .dot(p_cur.cross(p_want))
                            .atan2(p_cur.dot(p_want));
                        if twist_rad.is_finite() {
                            root_world_desired = safe_quat_normalize(
                                Quat::from_axis_angle(upper_dir_new, twist_rad)
                                    * root_world_desired,
                            );
                        }
                    }
                }
            }
        }
    }
    let root_local_raw = safe_quat_normalize(root_parent_rot.conjugate() * root_world_desired);
    let root_local = root_bone.clamp_rotation_quat(root_local_raw);
    let root_world_actual = safe_quat_normalize(root_parent_rot * root_local);
    let actual_root_delta = safe_quat_normalize(root_world_actual * root_world_old.conjugate());

    let root_was_clamped = actual_root_delta.angle_between(root_delta) > 1e-4;
    let mid_local = if mid_bone.inherit_rotation {
        let eff_mid_delta = if root_was_clamped {
            let new_mid_pos = root_pos + actual_root_delta * (mid_pos - root_pos);
            let have_dir = (actual_root_delta * (end_pos - mid_pos)).normalize_or_zero();
            let want_dir = (target - new_mid_pos).normalize_or_zero();
            if have_dir.length_squared() > 1e-10 && want_dir.length_squared() > 1e-10 {
                let d = Quat::from_rotation_arc(have_dir, want_dir);
                if d.is_finite() {
                    d
                } else {
                    mid_delta
                }
            } else {
                mid_delta
            }
        } else {
            mid_delta
        };
        let mid_world_new = safe_quat_normalize(eff_mid_delta * actual_root_delta * mid_world_old);
        safe_quat_normalize(root_world_actual.conjugate() * mid_world_new)
    } else {
        // When mid does not inherit root's rotation, only mid's position moves with root.
        let new_mid_pos = root_pos + actual_root_delta * (mid_pos - root_pos);
        let have_dir = (end_pos - mid_pos).normalize_or_zero();
        let want_dir = (target - new_mid_pos).normalize_or_zero();
        let eff_mid_delta =
            if have_dir.length_squared() > 1e-10 && want_dir.length_squared() > 1e-10 {
                let d = Quat::from_rotation_arc(have_dir, want_dir);
                if d.is_finite() {
                    d
                } else {
                    Quat::IDENTITY
                }
            } else {
                Quat::IDENTITY
            };
        safe_quat_normalize(eff_mid_delta * mid_world_old)
    };
    let mid_local_raw = mid_local;
    let mid_local = mid_bone.clamp_rotation_quat(mid_local_raw);

    // If `mid_bone` clamping (e.g. Z=0 hinge limit on an A-pose arm with non-zero carrying angle)
    // shifted the end-effector direction slightly, absorb the residual angular error into the
    // 3-DOF `root_bone` while keeping both `root_local` and `mid_local` strictly within limits (#32).
    let mut final_root_local = root_local;
    if mid_bone.inherit_rotation && mid_local.angle_between(mid_local_raw) > 1e-4 {
        let mid_off = mid_bone.pose_local.translation;
        let end_off = end_bone.pose_local.translation;
        let local_end = mid_off + mid_local * end_off;
        let actual_vec = root_world_actual * local_end;
        let want_vec = target - root_pos;
        let actual_dir = actual_vec.normalize_or_zero();
        let want_dir = want_vec.normalize_or_zero();
        if actual_dir.length_squared() > 1e-8 && want_dir.length_squared() > 1e-8 {
            let corr = Quat::from_rotation_arc(actual_dir, want_dir);
            if corr.is_finite() {
                let candidate_world = safe_quat_normalize(corr * root_world_actual);
                let candidate_local = root_bone.clamp_rotation_quat(safe_quat_normalize(
                    root_parent_rot.conjugate() * candidate_world,
                ));
                let cand_end = root_pos + (root_parent_rot * candidate_local) * local_end;
                let prev_end = root_pos + actual_vec;
                if (cand_end - target).length_squared() < (prev_end - target).length_squared() {
                    final_root_local = candidate_local;
                }
            }
        }
    }

    if !final_root_local.is_finite() || !mid_local.is_finite() {
        return Err(CoreError::OutOfBounds);
    }
    Ok((final_root_local, mid_local))
}

/// Applies world-space deltas to a FK chain and returns the end position.
/// Test/debug helper mirroring the solver math.
pub fn apply_deltas_end_pos(
    root_pos: Vec3,
    mid_pos: Vec3,
    end_pos: Vec3,
    root_delta: Quat,
    mid_delta: Quat,
) -> Vec3 {
    let new_mid = root_pos + root_delta * (mid_pos - root_pos);
    new_mid + mid_delta * root_delta * (end_pos - mid_pos)
}

#[derive(Clone, Copy)]
struct ChainJoint {
    id: BoneId,
    translation: Vec3,
    rotation: Quat,
    scale: Vec3,
    inherit_rotation: bool,
    inherit_scale: bool,
    limits: Option<([f32; 3], [f32; 3])>,
}

impl ChainJoint {
    fn clamp_rot(&self, q: Quat) -> Quat {
        let q = safe_quat_normalize(q);
        let Some((min_d, max_d)) = self.limits else {
            return q;
        };
        if !min_d.iter().all(|v| v.is_finite()) || !max_d.iter().all(|v| v.is_finite()) {
            return q;
        }
        let (rx, ry, rz) = q.to_euler(EulerRot::XYZ);
        let cx = rx
            .to_degrees()
            .clamp(min_d[0].min(max_d[0]), min_d[0].max(max_d[0]))
            .to_radians();
        let cy = ry
            .to_degrees()
            .clamp(min_d[1].min(max_d[1]), min_d[1].max(max_d[1]))
            .to_radians();
        let cz = rz
            .to_degrees()
            .clamp(min_d[2].min(max_d[2]), min_d[2].max(max_d[2]))
            .to_radians();
        safe_quat_normalize(Quat::from_euler(EulerRot::XYZ, cx, cy, cz))
    }
}

fn compose_child_world(
    parent_mat: Option<Mat4>,
    translation: Vec3,
    rotation: Quat,
    scale: Vec3,
    inherit_rotation: bool,
    inherit_scale: bool,
) -> Mat4 {
    let local = Mat4::from_scale_rotation_translation(scale, rotation, translation);
    match parent_mat {
        Some(pm) => {
            if inherit_rotation && inherit_scale {
                pm * local
            } else {
                let (ps, pr, pt) = safe_decompose_trs(pm);
                let eff_s = if inherit_scale { ps } else { Vec3::ONE };
                let eff_r = if inherit_rotation { pr } else { Quat::IDENTITY };
                let world_pos = pt + pr * (ps * translation);
                Mat4::from_scale_rotation_translation(
                    eff_s * scale,
                    safe_quat_normalize(eff_r * rotation),
                    world_pos,
                )
            }
        }
        None => local,
    }
}

/// Computes the world pose matrix of `bone_id` by walking ONLY its ancestor chain (no full-rig BTreeMap).
fn compute_bone_world_matrix(rig: &CharacterRig, bone_id: BoneId) -> Option<Mat4> {
    let mut ancestors = Vec::new();
    let mut curr = Some(bone_id);
    let max_hops = rig.bones.len().max(1);
    while let Some(bid) = curr {
        if ancestors.len() > max_hops {
            return None;
        }
        let b = rig.bone(bid)?;
        ancestors.push(b);
        curr = b.parent;
    }
    let mut mat: Option<Mat4> = None;
    for b in ancestors.into_iter().rev() {
        mat = Some(compose_child_world(
            mat,
            b.pose_local.translation,
            b.pose_local.rotation,
            b.pose_local.scale,
            b.inherit_rotation,
            b.inherit_scale,
        ));
    }
    mat
}

fn compute_chain_fk(root_parent: Option<Mat4>, joints: &[ChainJoint], out_mats: &mut [Mat4]) {
    let mut parent = root_parent;
    for (i, j) in joints.iter().enumerate() {
        let m = compose_child_world(
            parent,
            j.translation,
            j.rotation,
            j.scale,
            j.inherit_rotation,
            j.inherit_scale,
        );
        out_mats[i] = m;
        parent = Some(m);
    }
}

/// Solves multi-bone chain IK (Cyclic Coordinate Descent) for any valid parent-child chain
/// `chain[0] <- chain[1] <- ... <- chain[N-1]` (`N >= 2`) so the end bone `chain[N-1]` reaches `target`.
/// Returns the updated LOCAL pose rotations for `chain[0..N-1]`.
pub fn solve_chain_ik(
    rig: &CharacterRig,
    chain: &[BoneId],
    target: Vec3,
    max_iterations: u32,
    tolerance: f32,
) -> Result<Vec<(BoneId, Quat)>, CoreError> {
    solve_chain_ik_with_pole(rig, chain, target, max_iterations, tolerance, None)
}

/// Solves multi-bone chain IK (CCD) with an optional world-space `pole` direction steering the
/// intermediate joints' bend plane around the `root -> end` chord.
/// Uses a lightweight chain-local FK buffer (zero `CharacterRig` clones, zero `BTreeMap` allocations).
pub fn solve_chain_ik_with_pole(
    rig: &CharacterRig,
    chain: &[BoneId],
    target: Vec3,
    max_iterations: u32,
    tolerance: f32,
    pole: Option<Vec3>,
) -> Result<Vec<(BoneId, Quat)>, CoreError> {
    if chain.len() < 2
        || chain.len() > 32
        || !target.is_finite()
        || !tolerance.is_finite()
        || tolerance <= 0.0
    {
        return Err(CoreError::OutOfBounds);
    }
    if let Some(p) = pole {
        if !p.is_finite() {
            return Err(CoreError::OutOfBounds);
        }
    }
    let root_bone = rig.bone(chain[0]).ok_or(CoreError::OutOfBounds)?;
    let mut joints = Vec::with_capacity(chain.len());
    joints.push(ChainJoint {
        id: root_bone.id,
        translation: root_bone.pose_local.translation,
        rotation: safe_quat_normalize(root_bone.pose_local.rotation),
        scale: root_bone.pose_local.scale,
        inherit_rotation: root_bone.inherit_rotation,
        inherit_scale: root_bone.inherit_scale,
        limits: root_bone.rotation_limits_deg,
    });
    for pair in chain.windows(2) {
        let child = rig.bone(pair[1]).ok_or(CoreError::OutOfBounds)?;
        if child.parent != Some(pair[0]) {
            return Err(CoreError::OutOfBounds);
        }
        joints.push(ChainJoint {
            id: child.id,
            translation: child.pose_local.translation,
            rotation: safe_quat_normalize(child.pose_local.rotation),
            scale: child.pose_local.scale,
            inherit_rotation: child.inherit_rotation,
            inherit_scale: child.inherit_scale,
            limits: child.rotation_limits_deg,
        });
    }

    let root_parent_mat = match root_bone.parent {
        Some(pid) => Some(compute_bone_world_matrix(rig, pid).ok_or(CoreError::OutOfBounds)?),
        None => None,
    };

    let iters = max_iterations.clamp(1, 64);
    let tol = tolerance.clamp(1e-4, 1.0);
    let n = joints.len();
    let end_idx = n - 1;
    let mut mats = vec![Mat4::IDENTITY; n];
    compute_chain_fk(root_parent_mat, &joints, &mut mats);

    let active_pole = pole.filter(|p| p.length_squared() > 1e-8);

    // Compute total chain length for scale-aware collinearity detection.
    let mut chain_len = 0.0_f32;
    for i in 0..end_idx {
        chain_len += (mats[i + 1].w_axis.truncate() - mats[i].w_axis.truncate()).length();
    }
    let col_eps_sq = (chain_len * 1e-2).max(1e-4).powi(2);

    // Symmetry-breaking pre-bend for nearly collinear chains (`N >= 3`):
    // - Always break collinearity toward `pole` when a pole vector is supplied.
    // - Even when `pole` is `None` or parallel to the aim axis, break collinearity with a
    //   deterministic perpendicular axis whenever `target` lies inside the chain's full reach
    //   (otherwise CCD stalls with `to_end == to_tgt`).
    if n >= 3 && chain_len > 1e-6 {
        let root_pos = mats[0].w_axis.truncate();
        let end_pos = mats[end_idx].w_axis.truncate();
        let to_target = target - root_pos;
        let dist_to_target = to_target.length();
        let aim = to_target.normalize_or_zero();
        let chord = (end_pos - root_pos).normalize_or_zero();
        let bend_axis_ref = if aim.length_squared() > 1e-8 {
            aim
        } else {
            chord
        };
        if bend_axis_ref.length_squared() > 1e-8 {
            let mut max_off_sq = 0.0_f32;
            for mat in &mats[1..end_idx] {
                let p = mat.w_axis.truncate() - root_pos;
                let perp = p - bend_axis_ref * p.dot(bend_axis_ref);
                max_off_sq = max_off_sq.max(perp.length_squared());
            }
            let target_inside_reach = dist_to_target < chain_len * (1.0 - 1e-3);
            if max_off_sq < col_eps_sq && (active_pole.is_some() || target_inside_reach) {
                let want = active_pole
                    .map(|pv| (pv - bend_axis_ref * pv.dot(bend_axis_ref)).normalize_or_zero())
                    .filter(|w| w.length_squared() > 1e-8)
                    .unwrap_or_else(|| perpendicular_fallback(bend_axis_ref));
                let rot_axis = bend_axis_ref.cross(want).normalize_or_zero();
                if rot_axis.length_squared() > 1e-8 {
                    let pre_world = Quat::from_axis_angle(rot_axis, 0.08);
                    let r_world_rot = safe_matrix_rotation(mats[0]);
                    let parent_world_rot = if joints[0].inherit_rotation {
                        root_parent_mat
                            .map(safe_matrix_rotation)
                            .unwrap_or(Quat::IDENTITY)
                    } else {
                        Quat::IDENTITY
                    };
                    let new_local =
                        safe_quat_normalize(parent_world_rot.conjugate() * pre_world * r_world_rot);
                    joints[0].rotation = joints[0].clamp_rot(new_local);
                    compute_chain_fk(root_parent_mat, &joints, &mut mats);
                }
            }
        }
    }

    for _ in 0..iters {
        let end_pos = mats[end_idx].w_axis.truncate();
        if !end_pos.is_finite() {
            return Err(CoreError::OutOfBounds);
        }
        if (end_pos - target).length() <= tol {
            break;
        }
        for idx in (0..end_idx).rev() {
            let j_pos = mats[idx].w_axis.truncate();
            let e_pos = mats[end_idx].w_axis.truncate();
            let to_end = (e_pos - j_pos).normalize_or_zero();
            let to_tgt = (target - j_pos).normalize_or_zero();
            if to_end.length_squared() < 1e-8 || to_tgt.length_squared() < 1e-8 {
                continue;
            }
            let delta_world = Quat::from_rotation_arc(to_end, to_tgt);
            if !delta_world.is_finite() {
                continue;
            }
            let j_world_rot = safe_matrix_rotation(mats[idx]);
            let parent_world_rot = if joints[idx].inherit_rotation {
                if idx == 0 {
                    root_parent_mat
                        .map(safe_matrix_rotation)
                        .unwrap_or(Quat::IDENTITY)
                } else {
                    safe_matrix_rotation(mats[idx - 1])
                }
            } else {
                Quat::IDENTITY
            };
            let new_world_rot = safe_quat_normalize(delta_world * j_world_rot);
            let new_local_rot = safe_quat_normalize(parent_world_rot.conjugate() * new_world_rot);
            joints[idx].rotation = joints[idx].clamp_rot(new_local_rot);
            // Recompute FK only from `idx` onward (O(chain_len), zero allocations).
            let mut parent = if idx == 0 {
                root_parent_mat
            } else {
                Some(mats[idx - 1])
            };
            for k in idx..n {
                let m = compose_child_world(
                    parent,
                    joints[k].translation,
                    joints[k].rotation,
                    joints[k].scale,
                    joints[k].inherit_rotation,
                    joints[k].inherit_scale,
                );
                mats[k] = m;
                parent = Some(m);
            }
        }
    }

    // Post-CCD chord-twist alignment: rotate `chain[0]` around the exact `root -> end` axis so the
    // intermediate joints bend toward `pole` without moving `end_pos`.
    if let (Some(pole_vec), true) = (active_pole, n >= 3) {
        let root_pos = mats[0].w_axis.truncate();
        let end_pos = mats[end_idx].w_axis.truncate();
        let chord = end_pos - root_pos;
        if chord.length_squared() > 1e-8 {
            let axis = chord.normalize();
            let mut avg_bend = Vec3::ZERO;
            let mut max_bend = Vec3::ZERO;
            let mut max_bend_sq = 0.0_f32;
            for mat in &mats[1..end_idx] {
                let rel = mat.w_axis.truncate() - root_pos;
                let perp = rel - axis * rel.dot(axis);
                avg_bend += perp;
                let psq = perp.length_squared();
                if psq > max_bend_sq {
                    max_bend_sq = psq;
                    max_bend = perp;
                }
            }
            // Fallback to peak single-joint bend if symmetric S-curve cancels `avg_bend`.
            let ref_bend = if avg_bend.length_squared() > 1e-8 {
                avg_bend
            } else {
                max_bend
            };
            let want_bend = (pole_vec - axis * pole_vec.dot(axis)).normalize_or_zero();
            if ref_bend.length_squared() > 1e-8 && want_bend.length_squared() > 1e-8 {
                let cur_bend = ref_bend.normalize();
                let cos_a = cur_bend.dot(want_bend).clamp(-1.0, 1.0);
                let sin_a = cur_bend.cross(want_bend).dot(axis);
                let angle = sin_a.atan2(cos_a);
                if angle.is_finite() && angle.abs() > 1e-5 {
                    let twist_world = Quat::from_axis_angle(axis, angle);
                    let r_world_rot = safe_matrix_rotation(mats[0]);
                    let parent_world_rot = if joints[0].inherit_rotation {
                        root_parent_mat
                            .map(safe_matrix_rotation)
                            .unwrap_or(Quat::IDENTITY)
                    } else {
                        Quat::IDENTITY
                    };
                    let new_local = safe_quat_normalize(
                        parent_world_rot.conjugate() * twist_world * r_world_rot,
                    );
                    let prev_rot = joints[0].rotation;
                    let err_before = (end_pos - target).length();
                    joints[0].rotation = joints[0].clamp_rot(new_local);
                    compute_chain_fk(root_parent_mat, &joints, &mut mats);
                    let err_after = (mats[end_idx].w_axis.truncate() - target).length();
                    // Revert if rotation limits or non-inherited child rotation caused reach regression.
                    if !err_after.is_finite() || err_after > err_before + tol.max(1e-3) {
                        joints[0].rotation = prev_rot;
                    }
                }
            }
        }
    }

    let mut out = Vec::with_capacity(end_idx);
    for j in &joints[..end_idx] {
        out.push((j.id, j.rotation));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solve_chain_ik_converges_on_four_bone_chain() {
        let mut rig = CharacterRig::default();
        for i in 0..4u32 {
            rig.bones.push(crate::character::Bone::new(
                BoneId(i),
                format!("Seg{i}"),
                if i == 0 { None } else { Some(BoneId(i - 1)) },
                crate::scene::Transform {
                    translation: if i == 0 {
                        Vec3::ZERO
                    } else {
                        Vec3::new(0.0, 0.5, 0.0)
                    },
                    ..Default::default()
                },
            ));
        }
        let target = Vec3::new(1.0, 0.8, 0.2);
        let chain = [BoneId(0), BoneId(1), BoneId(2), BoneId(3)];
        let rots = solve_chain_ik(&rig, &chain, target, 32, 1e-3).unwrap();
        assert_eq!(rots.len(), 3);
        for (bid, rot) in rots {
            rig.bone_mut(bid).unwrap().pose_local.rotation = rot;
        }
        let mats = rig.world_pose_matrices();
        let end_pos = mats[&BoneId(3)].transform_point3(Vec3::ZERO);
        assert!(
            (end_pos - target).length() < 0.05,
            "4-bone CCD IK did not converge: end={end_pos:?}, target={target:?}"
        );
    }

    fn straight_leg() -> (Vec3, Vec3, Vec3) {
        (
            Vec3::new(0.0, 1.0, 0.0),
            Vec3::new(0.0, 0.5, 0.0),
            Vec3::new(0.0, 0.0, 0.0),
        )
    }

    #[test]
    fn ik_reaches_forward_target() {
        let (r, m, e) = straight_leg();
        let target = Vec3::new(0.0, 0.5, 0.5);
        let (dr, dm) = solve_two_bone_ik(r, m, e, target, Vec3::Z).unwrap();
        let got = apply_deltas_end_pos(r, m, e, dr, dm);
        assert!((got - target).length() < 1e-4, "got {got:?}");
    }

    #[test]
    fn ik_clamps_beyond_max_reach() {
        let (r, m, e) = straight_leg();
        let target = Vec3::new(0.0, 0.5, 5.0); // far beyond l1+l2 = 1.0
        let (dr, dm) = solve_two_bone_ik(r, m, e, target, Vec3::Z).unwrap();
        let got = apply_deltas_end_pos(r, m, e, dr, dm);
        let want = r + (target - r).normalize_or_zero() * 1.0;
        assert!((got - want).length() < 1e-3, "got {got:?} want {want:?}");
    }

    #[test]
    fn ik_survives_degenerate_pole_and_inputs() {
        let (r, m, e) = straight_leg();
        // Pole parallel to aim: fallback must still solve without NaN.
        let target = Vec3::new(0.0, 1.0, 1.0);
        let (dr, dm) = solve_two_bone_ik(r, m, e, target, Vec3::new(0.0, 0.0, 2.0)).unwrap();
        assert!(dr.is_finite() && dm.is_finite());
        // Zero pole: same fallback path.
        let (dr, dm) = solve_two_bone_ik(r, m, e, target, Vec3::ZERO).unwrap();
        assert!(dr.is_finite() && dm.is_finite());
        // Garbage in: clean None out.
        assert!(solve_two_bone_ik(r, m, e, Vec3::new(f32::NAN, 0.0, 0.0), Vec3::Z).is_none());
        assert!(solve_two_bone_ik(r, r, e, target, Vec3::Z).is_none()); // zero-length l1
        assert!(solve_two_bone_ik(r, m, e, r, Vec3::Z).is_none()); // target on root
    }

    #[test]
    fn ik_validates_rig_chain() {
        let rig = CharacterRig::biped_template();
        // Biped legs are single bones: no mid joint -> chain error, not panic.
        assert!(solve_for_rig(&rig, BoneId(0), BoneId(5), BoneId(6), Vec3::ZERO, None).is_err());
        // Unknown bones error cleanly.
        assert!(solve_for_rig(&rig, BoneId(90), BoneId(91), BoneId(92), Vec3::ZERO, None).is_err());
    }

    #[test]
    fn solve_chain_ik_with_pole_steers_bend_plane_and_rejects_nan() {
        let make_chain = || {
            let mut rig = CharacterRig::default();
            for i in 0..4u32 {
                rig.bones.push(crate::character::Bone::new(
                    BoneId(i),
                    format!("Seg{i}"),
                    if i == 0 { None } else { Some(BoneId(i - 1)) },
                    crate::scene::Transform {
                        translation: if i == 0 {
                            Vec3::ZERO
                        } else {
                            Vec3::new(0.0, 0.5, 0.0)
                        },
                        ..Default::default()
                    },
                ));
            }
            rig
        };
        let chain = [BoneId(0), BoneId(1), BoneId(2), BoneId(3)];
        let target = Vec3::new(0.0, 1.0, 0.0);

        // NaN pole is rejected cleanly
        let rig_nan = make_chain();
        assert!(solve_chain_ik_with_pole(
            &rig_nan,
            &chain,
            target,
            24,
            1e-3,
            Some(Vec3::new(f32::NAN, 0.0, 1.0)),
        )
        .is_err());

        // +Z pole bends intermediate joints toward +Z
        let mut rig_pos = make_chain();
        let rots_pos =
            solve_chain_ik_with_pole(&rig_pos, &chain, target, 32, 1e-3, Some(Vec3::Z)).unwrap();
        for (bid, rot) in rots_pos {
            rig_pos.bone_mut(bid).unwrap().pose_local.rotation = rot;
        }
        let mats_pos = rig_pos.world_pose_matrices();
        let end_pos = mats_pos[&BoneId(3)].transform_point3(Vec3::ZERO);
        let mid_z_pos = mats_pos[&BoneId(1)].transform_point3(Vec3::ZERO).z
            + mats_pos[&BoneId(2)].transform_point3(Vec3::ZERO).z;
        assert!((end_pos - target).length() < 0.05, "end={end_pos:?}");
        assert!(
            mid_z_pos > 0.1,
            "expected +Z bend with +Z pole, got mid_z={mid_z_pos}"
        );

        // -Z pole bends intermediate joints toward -Z
        let mut rig_neg = make_chain();
        let rots_neg =
            solve_chain_ik_with_pole(&rig_neg, &chain, target, 32, 1e-3, Some(Vec3::NEG_Z))
                .unwrap();
        for (bid, rot) in rots_neg {
            rig_neg.bone_mut(bid).unwrap().pose_local.rotation = rot;
        }
        let mats_neg = rig_neg.world_pose_matrices();
        let mid_z_neg = mats_neg[&BoneId(1)].transform_point3(Vec3::ZERO).z
            + mats_neg[&BoneId(2)].transform_point3(Vec3::ZERO).z;
        assert!(
            mid_z_neg < -0.1,
            "expected -Z bend with -Z pole, got mid_z={mid_z_neg}"
        );
    }

    #[test]
    fn ik_audit_regressions_extreme_ratios_collinear_and_inherit_rotation() {
        // Extreme length ratio (l1 >> l2) must never panic in f32::clamp(lo, hi)
        let r = Vec3::ZERO;
        let m = Vec3::new(0.0, 100.0, 0.0);
        let e = Vec3::new(0.0, 100.0005, 0.0);
        let res = solve_two_bone_ik(r, m, e, Vec3::new(0.0, 100.0002, 0.01), Vec3::Z);
        assert!(res.is_some());
        // NaN pole must return None cleanly
        assert!(solve_two_bone_ik(
            Vec3::ZERO,
            Vec3::Y,
            Vec3::new(0.0, 2.0, 0.0),
            Vec3::new(0.0, 1.0, 0.5),
            Vec3::new(f32::NAN, 0.0, 1.0)
        )
        .is_none());

        // Chain IK: non-positive/NaN tolerance rejected; collinear target inside reach solves without pole
        let mut rig = CharacterRig::default();
        for i in 0..4u32 {
            rig.bones.push(crate::character::Bone::new(
                BoneId(i),
                format!("Link{i}"),
                if i == 0 { None } else { Some(BoneId(i - 1)) },
                crate::scene::Transform {
                    translation: if i == 0 {
                        Vec3::ZERO
                    } else {
                        Vec3::new(0.0, 0.5, 0.0)
                    },
                    ..Default::default()
                },
            ));
        }
        let chain = [BoneId(0), BoneId(1), BoneId(2), BoneId(3)];
        assert!(solve_chain_ik_with_pole(&rig, &chain, Vec3::Y, 16, 0.0, None).is_err());
        assert!(solve_chain_ik_with_pole(&rig, &chain, Vec3::Y, 16, f32::NAN, None).is_err());

        // Collinear target inside full reach (0, 0.9, 0) with pole = None must still fold and converge
        let rots = solve_chain_ik_with_pole(&rig, &chain, Vec3::new(0.0, 0.9, 0.0), 32, 1e-3, None)
            .unwrap();
        for (bid, rot) in rots {
            rig.bone_mut(bid).unwrap().pose_local.rotation = rot;
        }
        let end_pos = rig.world_pose_matrices()[&BoneId(3)].transform_point3(Vec3::ZERO);
        assert!(
            (end_pos - Vec3::new(0.0, 0.9, 0.0)).length() < 0.05,
            "collinear target inside reach without pole should fold cleanly, got {end_pos:?}"
        );

        // Two-bone solve_for_rig respects inherit_rotation == false on root
        let mut rig2 = CharacterRig::default();
        rig2.bones.push(crate::character::Bone::new(
            BoneId(0),
            "Parent",
            None,
            crate::scene::Transform {
                rotation: Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
                ..Default::default()
            },
        ));
        let mut root_b = crate::character::Bone::new(
            BoneId(1),
            "Root",
            Some(BoneId(0)),
            crate::scene::Transform::default(),
        );
        root_b.inherit_rotation = false;
        rig2.bones.push(root_b);
        rig2.bones.push(crate::character::Bone::new(
            BoneId(2),
            "Mid",
            Some(BoneId(1)),
            crate::scene::Transform {
                translation: Vec3::new(0.0, 0.5, 0.0),
                ..Default::default()
            },
        ));
        rig2.bones.push(crate::character::Bone::new(
            BoneId(3),
            "End",
            Some(BoneId(2)),
            crate::scene::Transform {
                translation: Vec3::new(0.0, 0.5, 0.0),
                ..Default::default()
            },
        ));
        let target2 = Vec3::new(0.0, 0.6, 0.4);
        let (r_rot, m_rot) = solve_for_rig(
            &rig2,
            BoneId(1),
            BoneId(2),
            BoneId(3),
            target2,
            Some(Vec3::Z),
        )
        .unwrap();
        rig2.bone_mut(BoneId(1)).unwrap().pose_local.rotation = r_rot;
        rig2.bone_mut(BoneId(2)).unwrap().pose_local.rotation = m_rot;
        let got2 = rig2.world_pose_matrices()[&BoneId(3)].transform_point3(Vec3::ZERO);
        assert!(
            (got2 - target2).length() < 0.02,
            "inherit_rotation=false 2-bone IK mismatch: got={got2:?} target={target2:?}"
        );
    }
}
