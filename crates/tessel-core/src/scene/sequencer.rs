//! Group-scoped Multi-Rig isolation & Master Sequencer synchronization (`TS5`).
//!
//! Allows `.tesselstudio` scenes to host multiple independent [`CharacterRig`] instances
//! strictly isolated per [`GroupPath`] (`rig_id` -> `group_path`) without cross-group
//! skinning bleed, while keeping standalone `SceneState::character_rig` 100% backward compatible.
//! [`MasterSequencerState`] synchronizes playback time across multiple scoped rigs, the
//! optional legacy global rig, and standalone [`super::animation::SceneClip`] tracks.

use serde::{Deserialize, Serialize};

use crate::character::CharacterRig;
use crate::error::CoreError;

use super::studio::GroupPath;

/// Maximum number of simultaneous group-scoped rigs in a single `.tesselstudio` scene.
pub const MAX_SCOPED_RIGS: usize = 64;

/// Maximum number of tracks allowed in [`MasterSequencerState`].
pub const MAX_SEQUENCER_TRACKS: usize = 128;

fn default_time_scale() -> f32 {
    1.0
}

fn default_seq_duration() -> f32 {
    2.0
}

fn default_true() -> bool {
    true
}

/// Validates and normalizes a `ScopedRig` identifier (`1..=64` ASCII `[A-Za-z0-9_-]`).
pub fn validate_rig_id(raw: &str) -> Result<String, CoreError> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 64
        || !trimmed
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return Err(CoreError::InvalidGroupPath(format!(
            "invalid rig_id '{}': must be 1..=64 ASCII alphanumeric, '_' or '-' characters",
            raw.trim()
        )));
    }
    Ok(trimmed.to_string())
}

/// Validates and normalizes a `MasterSequencerTrack` identifier (`1..=64` printable non-control chars).
pub fn validate_sequencer_track_id(raw: &str) -> Result<String, CoreError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.chars().count() > 64 || trimmed.chars().any(char::is_control) {
        return Err(CoreError::InvalidGroupPath(format!(
            "invalid sequencer track id '{}'",
            raw.trim()
        )));
    }
    Ok(trimmed.to_string())
}

/// Sub-Unit: A [`CharacterRig`] strictly isolated to a single `.tesselstudio` [`GroupPath`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScopedRig {
    pub rig_id: String,
    pub group_path: GroupPath,
    pub rig: CharacterRig,
}

impl ScopedRig {
    /// Creates a new [`ScopedRig`] after validating `rig_id` and scoping `rig.skin_scope` to `group_path`.
    pub fn new(
        rig_id: impl Into<String>,
        group_path: GroupPath,
        mut rig: CharacterRig,
    ) -> Result<Self, CoreError> {
        let rig_id = validate_rig_id(&rig_id.into())?;
        let scope = rig
            .skin_scope
            .get_or_insert_with(|| Box::new(crate::character::RigSkinScope::default()));
        scope.target_group_paths.clear();
        scope.target_group_paths.insert(group_path.clone());
        rig.validate_and_sanitize()?;
        Ok(Self {
            rig_id,
            group_path,
            rig,
        })
    }

    /// Validates and sanitizes this [`ScopedRig`], enforcing `skin_scope` isolation on `group_path`.
    pub fn validated(mut self) -> Result<Self, CoreError> {
        self.rig_id = validate_rig_id(&self.rig_id)?;
        let scope = self
            .rig
            .skin_scope
            .get_or_insert_with(|| Box::new(crate::character::RigSkinScope::default()));
        scope.target_group_paths.clear();
        scope.target_group_paths.insert(self.group_path.clone());
        self.rig.validate_and_sanitize()?;
        Ok(self)
    }

    /// Returns `true` when `candidate` is governed by this scoped rig (either exact group match
    /// or any `ChildGroup` descending from this rig's `MainGroup`).
    pub fn owns_group(&self, candidate: &GroupPath) -> bool {
        if candidate == &self.group_path {
            return true;
        }
        self.group_path.is_studio_main_group()
            && candidate.studio_main_group().as_ref() == Some(&self.group_path)
    }
}

/// Nano-Unit: Target animation source driven by a [`MasterSequencerTrack`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum MasterSequencerTarget {
    ScopedRig { rig_id: String, clip_index: usize },
    GlobalRig { clip_index: usize },
    SceneClip { clip_index: usize },
}

/// Sub-Unit: Single synchronized playback lane inside [`MasterSequencerState`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MasterSequencerTrack {
    pub id: String,
    pub target: MasterSequencerTarget,
    #[serde(default)]
    pub start_offset_secs: f32,
    #[serde(default = "default_time_scale")]
    pub time_scale: f32,
    #[serde(default = "default_true")]
    pub looping: bool,
    #[serde(default)]
    pub muted: bool,
}

impl MasterSequencerTrack {
    pub fn new(id: impl Into<String>, target: MasterSequencerTarget) -> Self {
        Self {
            id: id.into(),
            target,
            start_offset_secs: 0.0,
            time_scale: 1.0,
            looping: true,
            muted: false,
        }
    }

    /// Validates finite bounds on track id, `start_offset_secs`, `time_scale`, and target `rig_id`.
    pub fn validated(mut self) -> Result<Self, CoreError> {
        self.id = validate_sequencer_track_id(&self.id)?;
        if !self.start_offset_secs.is_finite() || !(0.0..=600.0).contains(&self.start_offset_secs) {
            return Err(CoreError::OutOfBounds);
        }
        if !self.time_scale.is_finite() || !(0.05..=10.0).contains(&self.time_scale) {
            return Err(CoreError::OutOfBounds);
        }
        if let MasterSequencerTarget::ScopedRig { rig_id, .. } = &mut self.target {
            *rig_id = validate_rig_id(rig_id)?;
        }
        Ok(self)
    }
}

/// Unit Anchor: Synchronized multi-rig & `SceneClip` Master Sequencer state (`TS5`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MasterSequencerState {
    #[serde(default)]
    pub tracks: Vec<MasterSequencerTrack>,
    #[serde(default)]
    pub playback_time: f32,
    #[serde(default)]
    pub playing: bool,
    #[serde(default = "default_seq_duration")]
    pub duration_secs: f32,
    #[serde(default = "default_true")]
    pub looping: bool,
}

impl Default for MasterSequencerState {
    fn default() -> Self {
        Self {
            tracks: Vec::new(),
            playback_time: 0.0,
            playing: false,
            duration_secs: default_seq_duration(),
            looping: true,
        }
    }
}

impl MasterSequencerState {
    pub fn is_empty(&self) -> bool {
        self.tracks.is_empty()
            && self.playback_time == 0.0
            && !self.playing
            && (self.duration_secs - default_seq_duration()).abs() < 1e-6
            && self.looping
    }

    pub fn validated(&self) -> Result<(), CoreError> {
        if self.tracks.len() > MAX_SEQUENCER_TRACKS {
            return Err(CoreError::OutOfBounds);
        }
        if !self.playback_time.is_finite() || self.playback_time < 0.0 {
            return Err(CoreError::OutOfBounds);
        }
        if !self.duration_secs.is_finite() || !(0.05..=600.0).contains(&self.duration_secs) {
            return Err(CoreError::OutOfBounds);
        }
        let mut seen = std::collections::BTreeSet::new();
        for track in &self.tracks {
            let valid = track.clone().validated()?;
            if !seen.insert(valid.id) {
                return Err(CoreError::InvalidGroupPath(format!(
                    "duplicate sequencer track id '{}'",
                    track.id
                )));
            }
        }
        Ok(())
    }

    /// Inserts or replaces a validated track by `track.id` in deterministic order.
    pub fn upsert_track(&mut self, track: MasterSequencerTrack) -> Result<(), CoreError> {
        let valid = track.validated()?;
        if let Some(existing) = self.tracks.iter_mut().find(|t| t.id == valid.id) {
            *existing = valid;
        } else {
            if self.tracks.len() >= MAX_SEQUENCER_TRACKS {
                return Err(CoreError::OutOfBounds);
            }
            self.tracks.push(valid);
            self.tracks.sort_by(|a, b| a.id.cmp(&b.id));
        }
        Ok(())
    }

    /// Removes a track by `track_id`, returning `true` when found and removed.
    pub fn remove_track(&mut self, track_id: &str) -> bool {
        let key = track_id.trim();
        let before = self.tracks.len();
        self.tracks.retain(|t| t.id != key);
        self.tracks.len() != before
    }
}

#[cfg(test)]
mod tests {
    use glam::{Quat, Vec3};

    use super::*;
    use crate::character::{BoneId, CharacterRig, Keyframe, KeyframeInterpolation};
    use crate::command::{Command, HistoryStack};
    use crate::mesh::PrimitiveKind;
    use crate::palette::PaletteIndex;
    use crate::scene::{GroupTypeFile, SceneState, Transform};

    #[test]
    fn ts5_scoped_multi_rig_isolation_and_master_sequencer_roundtrip() {
        let mut scene = SceneState::new();
        let mut history = HistoryStack::new();
        history
            .execute(&mut scene, Command::SetStudioWorkspace(true))
            .unwrap();

        let main_a = GroupPath::studio_group("hero_a").unwrap();
        let child_a = main_a.join("body").unwrap();
        let main_b = GroupPath::studio_group("hero_b").unwrap();
        let child_b = main_b.join("body").unwrap();
        let main_env = GroupPath::studio_group("env_stage").unwrap();
        let child_env = main_env.join("floor").unwrap();

        for (gp, name) in [
            (&main_a, "HeroA"),
            (&child_a, "BodyA"),
            (&main_b, "HeroB"),
            (&child_b, "BodyB"),
            (&main_env, "EnvStage"),
            (&child_env, "Floor"),
        ] {
            history
                .execute(
                    &mut scene,
                    Command::CreateStudioGroup {
                        group_path: gp.clone(),
                        name: name.into(),
                        type_file: GroupTypeFile::LowPoly,
                        transform: Transform::default(),
                    },
                )
                .unwrap();
        }

        let spawn_cube =
            |scene: &mut SceneState, history: &mut HistoryStack, child: &GroupPath, name: &str| {
                history
                    .execute(
                        scene,
                        Command::CreateInStudioChildGroup {
                            child_group_path: child.clone(),
                            parent_node: None,
                            command: Box::new(Command::CreatePrimitiveMesh {
                                name: name.into(),
                                kind: PrimitiveKind::Cube,
                                size: 1.0,
                                material: PaletteIndex::DEFAULT_ACTIVE,
                            }),
                        },
                    )
                    .unwrap();
                scene.selected_node.unwrap()
            };

        let mesh_a = spawn_cube(&mut scene, &mut history, &child_a, "HeroAMesh");
        let mesh_b = spawn_cube(&mut scene, &mut history, &child_b, "HeroBMesh");
        let mesh_env = spawn_cube(&mut scene, &mut history, &child_env, "FloorMesh");

        // Attach 2 completely independent scoped biped rigs to `hero_a` and `hero_b`.
        let rig_a = CharacterRig::biped_template();
        let rig_b = CharacterRig::biped_template();
        history
            .execute(
                &mut scene,
                Command::UpsertScopedRig {
                    rig_id: "rig_a".into(),
                    group_path: main_a.clone(),
                    rig: Box::new(rig_a),
                },
            )
            .unwrap();
        history
            .execute(
                &mut scene,
                Command::UpsertScopedRig {
                    rig_id: "rig_b".into(),
                    group_path: main_b.clone(),
                    rig: Box::new(rig_b),
                },
            )
            .unwrap();

        // Strict isolation: hero_a -> rig_a, hero_b -> rig_b, env -> None (zero bleed!).
        assert_eq!(
            scene.rig_for_node(mesh_a).and_then(|(id, _)| id),
            Some("rig_a")
        );
        assert_eq!(
            scene.rig_for_node(mesh_b).and_then(|(id, _)| id),
            Some("rig_b")
        );
        assert!(scene.rig_for_node(mesh_env).is_none());
        assert!(scene.should_skin_node_with_active_rig(mesh_a).is_some());
        assert!(scene.should_skin_node_with_active_rig(mesh_b).is_some());
        assert!(scene.should_skin_node_with_active_rig(mesh_env).is_none());

        // Create a standalone SceneClip targeting `mesh_env` so Master Sequencer drives all 3!
        history
            .execute(
                &mut scene,
                Command::AddSceneClip {
                    name: "StagePulse".into(),
                    duration_secs: 2.0,
                    activate: true,
                },
            )
            .unwrap();
        history
            .execute(
                &mut scene,
                Command::SetSceneNodeTransformKeyframe {
                    clip_index: 0,
                    node_id: mesh_env,
                    keyframe: Keyframe {
                        time_secs: 0.0,
                        translation: Vec3::ZERO,
                        rotation: Quat::IDENTITY,
                        scale: Vec3::ONE,
                        interpolation: KeyframeInterpolation::Linear,
                    },
                },
            )
            .unwrap();
        history
            .execute(
                &mut scene,
                Command::SetSceneNodeTransformKeyframe {
                    clip_index: 0,
                    node_id: mesh_env,
                    keyframe: Keyframe {
                        time_secs: 2.0,
                        translation: Vec3::new(0.0, 2.0, 0.0),
                        rotation: Quat::IDENTITY,
                        scale: Vec3::ONE,
                        interpolation: KeyframeInterpolation::Linear,
                    },
                },
            )
            .unwrap();

        // Wire Master Sequencer tracks across rig_a, rig_b (offset + 2x speed), and SceneClip 0.
        history
            .execute(
                &mut scene,
                Command::UpsertMasterSequencerTrack(MasterSequencerTrack::new(
                    "t_hero_a",
                    MasterSequencerTarget::ScopedRig {
                        rig_id: "rig_a".into(),
                        clip_index: 1, // Walk
                    },
                )),
            )
            .unwrap();
        history
            .execute(
                &mut scene,
                Command::UpsertMasterSequencerTrack(MasterSequencerTrack {
                    id: "t_hero_b".into(),
                    target: MasterSequencerTarget::ScopedRig {
                        rig_id: "rig_b".into(),
                        clip_index: 1,
                    },
                    start_offset_secs: 0.25,
                    time_scale: 2.0,
                    looping: true,
                    muted: false,
                }),
            )
            .unwrap();
        history
            .execute(
                &mut scene,
                Command::UpsertMasterSequencerTrack(MasterSequencerTrack::new(
                    "t_stage",
                    MasterSequencerTarget::SceneClip { clip_index: 0 },
                )),
            )
            .unwrap();

        let before_eval = scene.clone();
        history
            .execute(
                &mut scene,
                Command::SetMasterSequencerPlayback {
                    time_secs: Some(0.5),
                    playing: Some(true),
                    duration_secs: Some(4.0),
                    looping: Some(true),
                },
            )
            .unwrap();

        assert!((scene.master_sequencer.playback_time - 0.5).abs() < 1e-5);
        assert!((scene.scoped_rigs["rig_a"].rig.playback_time - 0.5).abs() < 1e-4);
        // rig_b: (0.5 - 0.25) * 2.0 = 0.5
        assert!((scene.scoped_rigs["rig_b"].rig.playback_time - 0.5).abs() < 1e-4);
        assert!((scene.scene_animation.playback_time - 0.5).abs() < 1e-4);
        let stage_tr = scene
            .effective_node_transform_override(mesh_env)
            .expect("SceneClip evaluated via Master Sequencer");
        assert!((stage_tr.translation.y - 0.5).abs() < 1e-4);

        // Live advance_animation_playback steps Master Sequencer & all bound tracks together.
        assert!(scene.advance_animation_playback(0.5));
        assert!((scene.master_sequencer.playback_time - 1.0).abs() < 1e-4);
        assert!((scene.scene_animation.playback_time - 1.0).abs() < 1e-4);

        // Undo SetMasterSequencerPlayback restores exact pre-evaluation domain state.
        history.undo(&mut scene).unwrap();
        assert_eq!(scene.master_sequencer, before_eval.master_sequencer);
        assert_eq!(scene.scoped_rigs, before_eval.scoped_rigs);
        assert_eq!(scene.scene_animation, before_eval.scene_animation);
        assert_eq!(scene.nodes, before_eval.nodes);

        // Locking `hero_a` MainGroup blocks direct bone edits on `rig_a` while `rig_b` remains editable!
        history
            .execute(
                &mut scene,
                Command::SetGroupLocked {
                    group_path: main_a.clone(),
                    locked: true,
                },
            )
            .unwrap();
        let err = history
            .execute(
                &mut scene,
                Command::SetScopedRigBoneRotation {
                    rig_id: "rig_a".into(),
                    bone_id: BoneId(0),
                    rotation: Quat::from_rotation_y(0.5),
                },
            )
            .expect_err("locked hero_a MainGroup must block rig_a mutation");
        assert!(matches!(err, CoreError::LockedNodeOrGroup(_)));

        history
            .execute(
                &mut scene,
                Command::SetScopedRigBoneRotation {
                    rig_id: "rig_b".into(),
                    bone_id: BoneId(0),
                    rotation: Quat::from_rotation_y(0.5),
                },
            )
            .expect("unlocked hero_b rig_b must remain editable");
    }
}
