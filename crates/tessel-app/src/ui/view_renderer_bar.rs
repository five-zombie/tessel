use egui::{CornerRadius, Frame, Margin, RichText, Stroke};
use glam::Vec3;
use tessel_core::{
    GroupPath, SectionPlaneState, ViewRendererHelper, ViewRendererState,
    WalkthroughCharacterConfig, WalkthroughCharacterState,
};
use tessel_render::{OrbitCamera, WalkthroughHelperVisual, MIN_CAMERA_DISTANCE};

use super::theme::tokens;

/// Camera perspective mode while inspecting with `Spawn Character Helper` (`UX1`, `au-012`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WalkthroughCameraView {
    /// Orbits around the character capsule torso/head so the creator sees the capsule silhouette.
    #[default]
    ThirdPerson,
    /// Places the camera directly at the character's eye position (`height * eye_height_ratio`).
    FirstPersonEye,
}

impl WalkthroughCameraView {
    pub fn label(self) -> &'static str {
        match self {
            Self::ThirdPerson => "3rd Person",
            Self::FirstPersonEye => "1st Person (Eye)",
        }
    }

    pub fn toggled(self) -> Self {
        match self {
            Self::ThirdPerson => Self::FirstPersonEye,
            Self::FirstPersonEye => Self::ThirdPerson,
        }
    }
}

/// Built-in physical character height / step-up presets for `Spawn Character Helper` (`UX1`, `au-012`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum WalkthroughCharacterPreset {
    #[default]
    HumanStandard,
    HumanEye165,
    ShortScout,
    TallHero,
    Custom,
}

impl WalkthroughCharacterPreset {
    pub const BUILTIN: [Self; 4] = [
        Self::HumanStandard,
        Self::HumanEye165,
        Self::ShortScout,
        Self::TallHero,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::HumanStandard => "Human (1.75m / 0.35m)",
            Self::HumanEye165 => "Human Eye (1.65m)",
            Self::ShortScout => "Short (1.20m / 0.25m)",
            Self::TallHero => "Tall (2.10m / 0.45m)",
            Self::Custom => "Custom",
        }
    }

    /// Applies preset dimensions `(height, radius, step_up_height, eye_height_ratio)` to `base` and sanitizes.
    pub fn apply_to(self, base: WalkthroughCharacterConfig) -> WalkthroughCharacterConfig {
        let mut cfg = base;
        match self {
            Self::HumanStandard => {
                cfg.height = 1.75;
                cfg.radius = 0.30;
                cfg.step_up_height = 0.35;
                cfg.eye_height_ratio = 0.90;
            }
            Self::HumanEye165 => {
                return WalkthroughCharacterConfig::human_eye();
            }
            Self::ShortScout => {
                cfg.height = 1.20;
                cfg.radius = 0.24;
                cfg.step_up_height = 0.25;
                cfg.eye_height_ratio = 0.90;
            }
            Self::TallHero => {
                cfg.height = 2.10;
                cfg.radius = 0.35;
                cfg.step_up_height = 0.45;
                cfg.eye_height_ratio = 0.90;
            }
            Self::Custom => {}
        }
        cfg.sanitized()
    }
}

/// Positions `camera` for the active `Spawn Character Helper` perspective (`ThirdPerson` vs `FirstPersonEye`).
/// In `FirstPersonEye`, aligns `camera.position()` directly to the character's eye level while looking
/// forward along `(camera.yaw, camera.pitch)`.
pub fn apply_walkthrough_camera_pose(
    camera: &mut OrbitCamera,
    ch: &WalkthroughCharacterState,
    view: WalkthroughCameraView,
) {
    match view {
        WalkthroughCameraView::ThirdPerson => {
            camera.target = ch.feet_position + Vec3::Y * (ch.config.height * 0.78);
        }
        WalkthroughCameraView::FirstPersonEye => {
            let eye_pos =
                ch.feet_position + Vec3::Y * (ch.config.height * ch.config.eye_height_ratio);
            camera.distance = MIN_CAMERA_DISTANCE;
            let cos_p = camera.pitch.cos();
            let offset = Vec3::new(
                MIN_CAMERA_DISTANCE * cos_p * camera.yaw.sin(),
                MIN_CAMERA_DISTANCE * camera.pitch.sin(),
                MIN_CAMERA_DISTANCE * cos_p * camera.yaw.cos(),
            );
            let next_target = eye_pos - offset;
            if next_target.is_finite() {
                camera.target = next_target;
            }
        }
    }
}

/// Applies raw relative mouse motion `(dx, dy)` in `FirstPersonEye` pointer-lock mode (`ARP3`, `au-031`),
/// guarding against non-finite values and large OS warp spikes, then re-aligning the eye pose.
pub fn apply_first_person_relative_mouse_look(
    camera: &mut OrbitCamera,
    ch: Option<&WalkthroughCharacterState>,
    dx: f64,
    dy: f64,
) -> bool {
    if !dx.is_finite() || !dy.is_finite() {
        return false;
    }
    const MAX_REL_DELTA: f64 = 500.0;
    const SENSITIVITY_SCALE: f32 = 0.45;
    let clamped_dx = (dx.clamp(-MAX_REL_DELTA, MAX_REL_DELTA) as f32) * SENSITIVITY_SCALE;
    let clamped_dy = (dy.clamp(-MAX_REL_DELTA, MAX_REL_DELTA) as f32) * SENSITIVITY_SCALE;
    if clamped_dx.abs() < 1e-6 && clamped_dy.abs() < 1e-6 {
        return false;
    }
    camera.orbit(clamped_dx, clamped_dy);
    if let Some(character) = ch {
        apply_walkthrough_camera_pose(camera, character, WalkthroughCameraView::FirstPersonEye);
    }
    true
}

/// Active workspace context for `View Renderer` (`PV3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ViewRendererWorkspaceKind {
    /// Unified `TesselStudio` workspace: supports `Human Clay`, `Voxel Char`, and `Capsule Wire`.
    Studio,
    /// Standalone `AppMode::Voxel`: Voxel-native look-dev + `Voxel Char` / `Capsule Wire` (no `Human Clay`).
    VoxelStandalone,
    /// Standalone `LowPoly` / `Character` (or other 3D): `Human Clay` / `Capsule Wire`.
    #[default]
    Standard3D,
}

impl ViewRendererWorkspaceKind {
    /// Returns the default solid character proxy visual when entering `View Renderer` in this workspace.
    pub const fn default_helper_visual(self) -> WalkthroughHelperVisual {
        match self {
            Self::VoxelStandalone => WalkthroughHelperVisual::VoxelCharacter,
            Self::Studio | Self::Standard3D => WalkthroughHelperVisual::HumanClay,
        }
    }

    /// Toggles `current` to the next allowed helper visual for this workspace.
    pub const fn toggled_helper_visual(
        self,
        current: WalkthroughHelperVisual,
    ) -> WalkthroughHelperVisual {
        match self {
            Self::VoxelStandalone => match current {
                WalkthroughHelperVisual::VoxelCharacter => {
                    WalkthroughHelperVisual::WireframeCapsule
                }
                WalkthroughHelperVisual::WireframeCapsule | WalkthroughHelperVisual::HumanClay => {
                    WalkthroughHelperVisual::VoxelCharacter
                }
            },
            Self::Standard3D => match current {
                WalkthroughHelperVisual::HumanClay => WalkthroughHelperVisual::WireframeCapsule,
                WalkthroughHelperVisual::WireframeCapsule
                | WalkthroughHelperVisual::VoxelCharacter => WalkthroughHelperVisual::HumanClay,
            },
            Self::Studio => match current {
                WalkthroughHelperVisual::HumanClay => WalkthroughHelperVisual::VoxelCharacter,
                WalkthroughHelperVisual::VoxelCharacter => {
                    WalkthroughHelperVisual::WireframeCapsule
                }
                WalkthroughHelperVisual::WireframeCapsule => WalkthroughHelperVisual::HumanClay,
            },
        }
    }
}

/// Read-only look-dev / lighting preview overrides used in Voxel View Renderer (`PV3`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ViewRendererLookDev {
    pub sun_azimuth: f32,
    pub sun_elevation: f32,
    pub shadow_preview: bool,
}

impl Default for ViewRendererLookDev {
    fn default() -> Self {
        Self {
            sun_azimuth: 0.65,
            sun_elevation: 0.78,
            shadow_preview: true,
        }
    }
}

/// Non-destructive studio review controls displayed on the `View Renderer` bar (`TS7`).
#[derive(Debug, Clone, Copy, Default)]
pub struct ViewRendererReviewUi<'a> {
    pub solo_group: Option<&'a GroupPath>,
    pub available_groups: &'a [GroupPath],
    pub section_plane: SectionPlaneState,
}

/// Actions emitted by the `View Renderer` read-only walkthrough top bar (`MF5c`, `UX1`, `ARP3`, `PV3`, `TS7`).
#[derive(Debug, Clone, PartialEq)]
pub enum ViewRendererBarAction {
    None,
    SetHelper(ViewRendererHelper),
    RespawnCharacter,
    SetCameraView(WalkthroughCameraView),
    SetPointerLock(bool),
    SetHelperVisual(WalkthroughHelperVisual),
    SetCharacterPreset(WalkthroughCharacterPreset),
    UpdateCharacterConfig(WalkthroughCharacterConfig),
    SetLookDev(ViewRendererLookDev),
    SetSoloGroup(Option<GroupPath>),
    SetSectionPlane(SectionPlaneState),
    ExitViewRenderer,
}

/// Top inspection bar shown while `View Renderer` (`Rendered`, Poly + Voxel + Pixel,
/// 100% read-only lock) is active.
#[allow(clippy::too_many_arguments)]
pub fn show_view_renderer_bar(
    ctx: &egui::Context,
    view_state: ViewRendererState,
    workspace_kind: ViewRendererWorkspaceKind,
    look_dev: ViewRendererLookDev,
    character: Option<&WalkthroughCharacterState>,
    camera_view: WalkthroughCameraView,
    pointer_lock: bool,
    helper_visual: WalkthroughHelperVisual,
    char_preset: WalkthroughCharacterPreset,
    char_config: WalkthroughCharacterConfig,
    review: ViewRendererReviewUi<'_>,
) -> ViewRendererBarAction {
    if !view_state.active {
        return ViewRendererBarAction::None;
    }

    let mut action = ViewRendererBarAction::None;
    let frame = Frame::NONE
        .fill(tokens::SURFACE_HIGH)
        .inner_margin(Margin::symmetric(12, 4))
        .stroke(Stroke::new(1.0_f32, tokens::PRIMARY));

    egui::TopBottomPanel::top("tessel_view_renderer_bar")
        .min_height(34.0)
        .frame(frame)
        .show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                Frame::NONE
                    .fill(tokens::PRIMARY_CONTAINER)
                    .corner_radius(CornerRadius::same(4))
                    .inner_margin(Margin::symmetric(6, 2))
                    .show(ui, |ui| {
                        let badge_label =
                            if workspace_kind == ViewRendererWorkspaceKind::VoxelStandalone {
                                "VOXEL VIEW RENDERER · READ-ONLY"
                            } else {
                                "VIEW RENDERER · READ-ONLY"
                            };
                        ui.label(
                            RichText::new(badge_label)
                                .strong()
                                .monospace()
                                .size(10.5)
                                .color(tokens::ON_PRIMARY),
                        );
                    });

                let subtitle = if workspace_kind == ViewRendererWorkspaceKind::VoxelStandalone {
                    "Voxel Look-Dev + Scale"
                } else {
                    "Poly + Voxel + Pixel"
                };
                ui.label(
                    RichText::new(subtitle)
                        .size(11.0)
                        .color(tokens::ON_SURFACE_VARIANT),
                );
                ui.separator();

                if workspace_kind == ViewRendererWorkspaceKind::VoxelStandalone {
                    let mut next_look_dev = look_dev;
                    let mut look_dev_changed = false;
                    let mut az_deg = look_dev.sun_azimuth.to_degrees().rem_euclid(360.0);
                    let mut el_deg = look_dev.sun_elevation.to_degrees().clamp(5.0, 88.0);
                    if ui
                        .add(
                            egui::DragValue::new(&mut az_deg)
                                .speed(1.0)
                                .range(0.0..=360.0)
                                .fixed_decimals(0)
                                .prefix("Az ")
                                .suffix("°"),
                        )
                        .on_hover_text("Voxel Look-Dev sun azimuth angle (read-only preview)")
                        .changed()
                    {
                        next_look_dev.sun_azimuth = az_deg.to_radians();
                        look_dev_changed = true;
                    }
                    if ui
                        .add(
                            egui::DragValue::new(&mut el_deg)
                                .speed(0.5)
                                .range(5.0..=88.0)
                                .fixed_decimals(0)
                                .prefix("El ")
                                .suffix("°"),
                        )
                        .on_hover_text("Voxel Look-Dev sun elevation angle (read-only preview)")
                        .changed()
                    {
                        next_look_dev.sun_elevation = el_deg.to_radians();
                        look_dev_changed = true;
                    }
                    let shadow_btn = egui::Button::new(
                        RichText::new(if look_dev.shadow_preview {
                            "Shadows: ON"
                        } else {
                            "Shadows: OFF"
                        })
                        .strong()
                        .size(10.5)
                        .color(if look_dev.shadow_preview {
                            tokens::ON_PRIMARY
                        } else {
                            tokens::ON_SURFACE
                        }),
                    )
                    .fill(if look_dev.shadow_preview {
                        tokens::PRIMARY_CONTAINER
                    } else {
                        tokens::SURFACE_LOW
                    })
                    .corner_radius(CornerRadius::same(4));
                    if ui
                        .add(shadow_btn)
                        .on_hover_text(
                            "Toggle real-time shadow map & look-dev pass preview (read-only)",
                        )
                        .clicked()
                    {
                        next_look_dev.shadow_preview = !look_dev.shadow_preview;
                        look_dev_changed = true;
                    }
                    if look_dev_changed {
                        action = ViewRendererBarAction::SetLookDev(next_look_dev);
                    }
                    ui.separator();
                }

                for (helper, label, tip) in [
                    (
                        ViewRendererHelper::CameraWalkNoclip,
                        "Camera Walk (Noclip)",
                        "Free-cam 3D noclip flythrough: WASD / Arrows horizontal, Q/E down/up, Shift sprint",
                    ),
                    (
                        ViewRendererHelper::SpawnCharacterHelper,
                        "Spawn Character Helper",
                        "Physical human test capsule (WASD + Space jump, C toggles 1st/3rd person eye-cam)",
                    ),
                ] {
                    let active = view_state.active_helper == helper;
                    let btn = egui::Button::new(
                        RichText::new(label)
                            .strong()
                            .size(11.0)
                            .color(if active {
                                tokens::ON_PRIMARY
                            } else {
                                tokens::ON_SURFACE
                            }),
                    )
                    .fill(if active {
                        tokens::PRIMARY_CONTAINER
                    } else {
                        tokens::SURFACE_LOW
                    })
                    .corner_radius(CornerRadius::same(4));
                    if ui.add(btn).on_hover_text(tip).clicked() && !active {
                        action = ViewRendererBarAction::SetHelper(helper);
                    }
                }

                if view_state.active_helper == ViewRendererHelper::SpawnCharacterHelper {
                    let is_fp = camera_view == WalkthroughCameraView::FirstPersonEye;
                    let cam_btn = egui::Button::new(
                        RichText::new(camera_view.label())
                            .strong()
                            .size(10.5)
                            .color(if is_fp {
                                tokens::ON_PRIMARY
                            } else {
                                tokens::ON_SURFACE
                            }),
                    )
                    .fill(if is_fp {
                        tokens::PRIMARY_CONTAINER
                    } else {
                        tokens::SURFACE_LOW
                    })
                    .corner_radius(CornerRadius::same(4));
                    if ui
                        .add(cam_btn)
                        .on_hover_text(
                            "Toggle Third-Person orbit vs First-Person Eye-Cam (shortcut: C)",
                        )
                        .clicked()
                    {
                        action = ViewRendererBarAction::SetCameraView(camera_view.toggled());
                    }

                    if is_fp {
                        let lock_btn = egui::Button::new(
                            RichText::new(if pointer_lock {
                                "Mouse Lock: ON (L)"
                            } else {
                                "Mouse Lock (L)"
                            })
                            .strong()
                            .size(10.5)
                            .color(if pointer_lock {
                                tokens::ON_PRIMARY
                            } else {
                                tokens::ON_SURFACE
                            }),
                        )
                        .fill(if pointer_lock {
                            tokens::PRIMARY_CONTAINER
                        } else {
                            tokens::SURFACE_LOW
                        })
                        .corner_radius(CornerRadius::same(4));
                        if ui
                            .add(lock_btn)
                            .on_hover_text(
                                "Toggle relative mouse pointer lock for 360° first-person look (shortcut: L · Esc unlocks)",
                            )
                            .clicked()
                        {
                            action = ViewRendererBarAction::SetPointerLock(!pointer_lock);
                        }
                    }

                    if workspace_kind == ViewRendererWorkspaceKind::Studio {
                        let mut selected_visual = helper_visual;
                        egui::ComboBox::from_id_salt("tessel_vr_helper_visual")
                            .width(106.0)
                            .selected_text(selected_visual.label())
                            .show_ui(ui, |ui| {
                                for visual in [
                                    WalkthroughHelperVisual::HumanClay,
                                    WalkthroughHelperVisual::VoxelCharacter,
                                    WalkthroughHelperVisual::WireframeCapsule,
                                ] {
                                    if ui
                                        .selectable_label(selected_visual == visual, visual.label())
                                        .clicked()
                                    {
                                        selected_visual = visual;
                                    }
                                }
                            });
                        if selected_visual != helper_visual {
                            action = ViewRendererBarAction::SetHelperVisual(selected_visual);
                        }
                    } else {
                        let is_solid = helper_visual.is_solid();
                        let vis_btn = egui::Button::new(
                            RichText::new(helper_visual.label())
                                .strong()
                                .size(10.5)
                                .color(if is_solid {
                                    tokens::ON_PRIMARY
                                } else {
                                    tokens::ON_SURFACE
                                }),
                        )
                        .fill(if is_solid {
                            tokens::PRIMARY_CONTAINER
                        } else {
                            tokens::SURFACE_LOW
                        })
                        .corner_radius(CornerRadius::same(4));
                        let vis_tip =
                            if workspace_kind == ViewRendererWorkspaceKind::VoxelStandalone {
                                "Toggle Voxel Char proxy vs Wireframe Collision Capsule"
                            } else {
                                "Toggle Human Clay proxy vs Wireframe Collision Capsule"
                            };
                        if ui.add(vis_btn).on_hover_text(vis_tip).clicked() {
                            action = ViewRendererBarAction::SetHelperVisual(
                                workspace_kind.toggled_helper_visual(helper_visual),
                            );
                        }
                    }

                    let mut selected_preset = char_preset;
                    egui::ComboBox::from_id_salt("tessel_vr_char_preset")
                        .width(138.0)
                        .selected_text(selected_preset.label())
                        .show_ui(ui, |ui| {
                            for preset in WalkthroughCharacterPreset::BUILTIN {
                                if ui
                                    .selectable_label(selected_preset == preset, preset.label())
                                    .clicked()
                                {
                                    selected_preset = preset;
                                }
                            }
                            if selected_preset == WalkthroughCharacterPreset::Custom {
                                let _ = ui.selectable_label(
                                    true,
                                    WalkthroughCharacterPreset::Custom.label(),
                                );
                            }
                        });
                    if selected_preset != char_preset {
                        action = ViewRendererBarAction::SetCharacterPreset(selected_preset);
                    }

                    let mut edited_cfg = char_config;
                    let mut cfg_changed = false;
                    cfg_changed |= ui
                        .add(
                            egui::DragValue::new(&mut edited_cfg.height)
                                .speed(0.02)
                                .range(0.70..=3.50)
                                .fixed_decimals(2)
                                .prefix("H ")
                                .suffix("m"),
                        )
                        .on_hover_text("Character capsule height in meters (switches to Custom preset)")
                        .changed();
                    cfg_changed |= ui
                        .add(
                            egui::DragValue::new(&mut edited_cfg.step_up_height)
                                .speed(0.01)
                                .range(0.05..=0.80)
                                .fixed_decimals(2)
                                .prefix("Step ")
                                .suffix("m"),
                        )
                        .on_hover_text(
                            "Maximum stair riser step-up height in meters (switches to Custom preset)",
                        )
                        .changed();
                    if cfg_changed {
                        action =
                            ViewRendererBarAction::UpdateCharacterConfig(edited_cfg.sanitized());
                    }

                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Respawn")
                                    .size(11.0)
                                    .color(tokens::ON_SURFACE),
                            )
                            .fill(tokens::SURFACE_LOW)
                            .corner_radius(CornerRadius::same(4)),
                        )
                        .on_hover_text("Respawn character capsule at current camera focus XZ")
                        .clicked()
                    {
                        action = ViewRendererBarAction::RespawnCharacter;
                    }
                    if let Some(ch) = character {
                        ui.separator();
                        let state_text = if ch.blocked_by_wall {
                            "WALL BLOCKED"
                        } else if ch.grounded {
                            "GROUNDED"
                        } else {
                            "AIRBORNE"
                        };
                        let state_color = if ch.blocked_by_wall {
                            tokens::ERROR
                        } else {
                            tokens::PRIMARY
                        };
                        ui.label(
                            RichText::new(state_text)
                                .strong()
                                .monospace()
                                .size(10.5)
                                .color(state_color),
                        );
                        ui.label(
                            RichText::new(format!(
                                "pos: ({:.1}, {:.2}, {:.1})",
                                ch.feet_position.x, ch.feet_position.y, ch.feet_position.z,
                            ))
                            .monospace()
                            .size(10.5)
                            .color(tokens::ON_SURFACE_VARIANT),
                        );
                    }
                }

                // TS7: Non-destructive Solo Group & Real-Time Section Cut review controls.
                if !review.available_groups.is_empty() {
                    ui.separator();
                    let solo_label = review
                        .solo_group
                        .map(|g| format!("Solo: {}", g.leaf()))
                        .unwrap_or_else(|| "Solo: All".to_string());
                    egui::ComboBox::from_id_salt("tessel_vr_solo_group")
                        .width(116.0)
                        .selected_text(solo_label)
                        .show_ui(ui, |ui| {
                            if ui
                                .selectable_label(review.solo_group.is_none(), "All Groups")
                                .clicked()
                                && review.solo_group.is_some()
                            {
                                action = ViewRendererBarAction::SetSoloGroup(None);
                            }
                            for gp in review.available_groups {
                                let selected = review.solo_group == Some(gp);
                                if ui.selectable_label(selected, gp.as_str()).clicked() && !selected
                                {
                                    action = ViewRendererBarAction::SetSoloGroup(Some(gp.clone()));
                                }
                            }
                        });
                }

                ui.separator();
                let mut next_plane = review.section_plane;
                let cut_btn = egui::Button::new(
                    RichText::new(if next_plane.enabled {
                        "Cut: ON"
                    } else {
                        "Cut: OFF"
                    })
                    .strong()
                    .size(10.5)
                    .color(if next_plane.enabled {
                        tokens::ON_PRIMARY
                    } else {
                        tokens::ON_SURFACE
                    }),
                )
                .fill(if next_plane.enabled {
                    tokens::PRIMARY_CONTAINER
                } else {
                    tokens::SURFACE_LOW
                })
                .corner_radius(CornerRadius::same(4));
                if ui
                    .add(cut_btn)
                    .on_hover_text("Toggle real-time GPU architectural section cut plane (read-only)")
                    .clicked()
                {
                    next_plane.enabled = !next_plane.enabled;
                    action = ViewRendererBarAction::SetSectionPlane(next_plane);
                }
                if next_plane.enabled {
                    let cur_axis = if next_plane.normal[0] > 0.5 {
                        "x"
                    } else if next_plane.normal[0] < -0.5 {
                        "-x"
                    } else if next_plane.normal[1] > 0.5 {
                        "y"
                    } else if next_plane.normal[1] < -0.5 {
                        "-y"
                    } else if next_plane.normal[2] > 0.5 {
                        "z"
                    } else {
                        "-z"
                    };
                    let mut chosen_axis = cur_axis;
                    egui::ComboBox::from_id_salt("tessel_vr_cut_axis")
                        .width(48.0)
                        .selected_text(chosen_axis)
                        .show_ui(ui, |ui| {
                            for ax in ["-y", "y", "-x", "x", "-z", "z"] {
                                ui.selectable_value(&mut chosen_axis, ax, ax);
                            }
                        });
                    let mut offset = match cur_axis {
                        "x" | "-x" => next_plane.origin[0],
                        "y" | "-y" => next_plane.origin[1],
                        _ => next_plane.origin[2],
                    };
                    let offset_changed = ui
                        .add(
                            egui::DragValue::new(&mut offset)
                                .speed(0.05)
                                .fixed_decimals(2)
                                .prefix("d ")
                                .suffix("m"),
                        )
                        .on_hover_text("Section cut plane offset in meters")
                        .changed();
                    if chosen_axis != cur_axis || offset_changed {
                        if let Ok(updated) =
                            SectionPlaneState::from_axis(chosen_axis, offset, true)
                        {
                            action = ViewRendererBarAction::SetSectionPlane(updated);
                        }
                    }
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("Exit View Renderer (Esc)")
                                    .strong()
                                    .size(11.0)
                                    .color(tokens::ON_SURFACE),
                            )
                            .fill(tokens::SURFACE_LOW)
                            .corner_radius(CornerRadius::same(4)),
                        )
                        .clicked()
                    {
                        action = ViewRendererBarAction::ExitViewRenderer;
                    }
                });
            });
        });

    action
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn view_renderer_bar_renders_noclip_and_character_helper_telemetry() {
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 720.0),
            )),
            ..Default::default()
        };
        let state = ViewRendererState {
            active: true,
            active_helper: ViewRendererHelper::SpawnCharacterHelper,
        };
        let cfg = WalkthroughCharacterConfig::default();
        let ch = WalkthroughCharacterState::new(Vec3::new(1.0, 0.0, -2.0), 0.0, cfg);
        for visual in [
            WalkthroughHelperVisual::HumanClay,
            WalkthroughHelperVisual::VoxelCharacter,
            WalkthroughHelperVisual::WireframeCapsule,
        ] {
            let mut act = ViewRendererBarAction::None;
            let out = ctx.run(raw.clone(), |ctx| {
                act = show_view_renderer_bar(
                    ctx,
                    state,
                    ViewRendererWorkspaceKind::Studio,
                    ViewRendererLookDev::default(),
                    Some(&ch),
                    WalkthroughCameraView::FirstPersonEye,
                    true,
                    visual,
                    WalkthroughCharacterPreset::HumanStandard,
                    cfg,
                    ViewRendererReviewUi::default(),
                );
            });
            assert_eq!(act, ViewRendererBarAction::None);
            assert!(!out.shapes.is_empty());
        }
    }

    #[test]
    fn ux1_walkthrough_eye_cam_and_character_presets_align_accurately() {
        let human_eye =
            WalkthroughCharacterPreset::HumanEye165.apply_to(WalkthroughCharacterConfig::default());
        assert!((human_eye.eye_height_m() - 1.65).abs() < 1e-4);

        let short_cfg =
            WalkthroughCharacterPreset::ShortScout.apply_to(WalkthroughCharacterConfig::default());
        assert!((short_cfg.height - 1.20).abs() < 1e-4);
        assert!((short_cfg.step_up_height - 0.25).abs() < 1e-4);

        let tall_cfg =
            WalkthroughCharacterPreset::TallHero.apply_to(WalkthroughCharacterConfig::default());
        assert!((tall_cfg.height - 2.10).abs() < 1e-4);
        assert!((tall_cfg.step_up_height - 0.45).abs() < 1e-4);

        let ch = WalkthroughCharacterState::new(Vec3::new(3.0, 1.0, -4.0), 0.0, tall_cfg);
        let expected_eye =
            ch.feet_position + Vec3::Y * (ch.config.height * ch.config.eye_height_ratio);

        let mut cam = OrbitCamera::new();
        cam.yaw = 0.45;
        cam.pitch = -0.15;
        cam.distance = 6.0;
        apply_walkthrough_camera_pose(&mut cam, &ch, WalkthroughCameraView::FirstPersonEye);
        assert!(
            (cam.position() - expected_eye).length() < 1e-4,
            "1st-person eye-cam position {:?} must match character eye {:?}",
            cam.position(),
            expected_eye
        );
        assert!((cam.distance - MIN_CAMERA_DISTANCE).abs() < 1e-5);
        // Gaze vector (target - position) must align horizontally with (-sin(yaw), -cos(yaw)).
        let gaze = (cam.target - cam.position()).normalize();
        let expected_fwd = Vec3::new(-cam.yaw.sin(), 0.0, -cam.yaw.cos());
        assert!(gaze.x * expected_fwd.x + gaze.z * expected_fwd.z > 0.9);

        // Switching to ThirdPerson restores torso/head target focus.
        apply_walkthrough_camera_pose(&mut cam, &ch, WalkthroughCameraView::ThirdPerson);
        let expected_tp = ch.feet_position + Vec3::Y * (ch.config.height * 0.78);
        assert!((cam.target - expected_tp).length() < 1e-4);
    }

    #[test]
    fn arp3_first_person_relative_mouse_look_updates_yaw_pitch_and_guards_non_finite() {
        let cfg = WalkthroughCharacterConfig::default();
        let ch = WalkthroughCharacterState::new(Vec3::new(1.0, 0.0, 2.0), 0.0, cfg);
        let expected_eye =
            ch.feet_position + Vec3::Y * (ch.config.height * ch.config.eye_height_ratio);

        let mut cam = OrbitCamera::new();
        cam.yaw = 0.0;
        cam.pitch = 0.0;
        apply_walkthrough_camera_pose(&mut cam, &ch, WalkthroughCameraView::FirstPersonEye);

        // Non-finite deltas must be ignored cleanly.
        assert!(!apply_first_person_relative_mouse_look(
            &mut cam,
            Some(&ch),
            f64::NAN,
            10.0
        ));
        assert!(!apply_first_person_relative_mouse_look(
            &mut cam,
            Some(&ch),
            10.0,
            f64::INFINITY
        ));
        assert!((cam.yaw - 0.0).abs() < 1e-6);

        // Moving mouse right (+dx) and up (-dy) turns right (-yaw) and pitches up (-pitch),
        // keeping camera eye position pinned to the character eye.
        assert!(apply_first_person_relative_mouse_look(
            &mut cam,
            Some(&ch),
            40.0,
            -25.0
        ));
        assert!(cam.yaw < 0.0, "positive dx must turn right (decrease yaw)");
        assert!(cam.pitch < 0.0, "negative dy must look up (decrease pitch)");
        assert!((cam.position() - expected_eye).length() < 1e-4);
    }

    #[test]
    fn pv4_voxel_standalone_bar_visual_toggle_and_look_dev_controls() {
        assert_eq!(
            ViewRendererWorkspaceKind::VoxelStandalone.default_helper_visual(),
            WalkthroughHelperVisual::VoxelCharacter
        );
        assert_eq!(
            ViewRendererWorkspaceKind::Standard3D.default_helper_visual(),
            WalkthroughHelperVisual::HumanClay
        );
        assert_eq!(
            ViewRendererWorkspaceKind::Studio.default_helper_visual(),
            WalkthroughHelperVisual::HumanClay
        );

        // VoxelStandalone toggles strictly between VoxelCharacter and WireframeCapsule (never HumanClay).
        assert_eq!(
            ViewRendererWorkspaceKind::VoxelStandalone
                .toggled_helper_visual(WalkthroughHelperVisual::VoxelCharacter),
            WalkthroughHelperVisual::WireframeCapsule
        );
        assert_eq!(
            ViewRendererWorkspaceKind::VoxelStandalone
                .toggled_helper_visual(WalkthroughHelperVisual::WireframeCapsule),
            WalkthroughHelperVisual::VoxelCharacter
        );
        assert_eq!(
            ViewRendererWorkspaceKind::VoxelStandalone
                .toggled_helper_visual(WalkthroughHelperVisual::HumanClay),
            WalkthroughHelperVisual::VoxelCharacter
        );

        // Studio cycles all 3 helper visuals.
        assert_eq!(
            ViewRendererWorkspaceKind::Studio
                .toggled_helper_visual(WalkthroughHelperVisual::HumanClay),
            WalkthroughHelperVisual::VoxelCharacter
        );
        assert_eq!(
            ViewRendererWorkspaceKind::Studio
                .toggled_helper_visual(WalkthroughHelperVisual::VoxelCharacter),
            WalkthroughHelperVisual::WireframeCapsule
        );
        assert_eq!(
            ViewRendererWorkspaceKind::Studio
                .toggled_helper_visual(WalkthroughHelperVisual::WireframeCapsule),
            WalkthroughHelperVisual::HumanClay
        );

        // Headless render of VoxelStandalone bar with look-dev controls produces valid shapes.
        let ctx = egui::Context::default();
        let raw = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1280.0, 720.0),
            )),
            ..Default::default()
        };
        let state = ViewRendererState {
            active: true,
            active_helper: ViewRendererHelper::SpawnCharacterHelper,
        };
        let cfg = WalkthroughCharacterConfig::default();
        let ch = WalkthroughCharacterState::new(Vec3::ZERO, 0.0, cfg);
        let out = ctx.run(raw, |ctx| {
            let act = show_view_renderer_bar(
                ctx,
                state,
                ViewRendererWorkspaceKind::VoxelStandalone,
                ViewRendererLookDev {
                    sun_azimuth: 1.1,
                    sun_elevation: 0.9,
                    shadow_preview: true,
                },
                Some(&ch),
                WalkthroughCameraView::ThirdPerson,
                false,
                WalkthroughHelperVisual::VoxelCharacter,
                WalkthroughCharacterPreset::HumanStandard,
                cfg,
                ViewRendererReviewUi::default(),
            );
            assert_eq!(act, ViewRendererBarAction::None);
        });
        assert!(!out.shapes.is_empty());
    }
}
