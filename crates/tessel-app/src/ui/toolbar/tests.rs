use super::actions::fire_toolbar_action;
use super::*;
use crate::tabs::{create_project_scene, NewProjectKind};
use crate::ui::icons::ToolbarAction;

#[test]
fn dp2_lowpoly_tier_blocks_smooth_subdivide_and_toggle_shade() {
    let ctx = egui::Context::default();
    let (mut scene, mut history) = create_project_scene(NewProjectKind::LowPoly).unwrap();
    let mesh = tessel_core::mesh::ops::create_primitive_with_options(
        tessel_core::PrimitiveKind::Cube,
        1.0,
        tessel_core::PaletteIndex::new(1).unwrap(),
        active_poly_tier(&scene),
        tessel_core::mesh::ops::PrimitiveOptions::default(),
    );
    let init_tris = mesh.triangle_count();
    history
        .execute(
            &mut scene,
            Command::ImportLowPolyMesh {
                name: "Cube".into(),
                mesh: Box::new(mesh),
            },
        )
        .unwrap();
    let node_id = scene.active_lowpoly_node().unwrap();
    assert!(!active_poly_allows_dense(&scene));

    let mut tool = ViewportInteractionTool::Select;
    let mut free_view = false;
    fire_toolbar_action(
        &ctx,
        ToolbarAction::Smooth,
        &mut scene,
        &mut history,
        &mut tool,
        &mut free_view,
    );
    assert_eq!(
        scene.lowpoly_meshes.get(&node_id).unwrap().triangle_count(),
        init_tris,
        "Smooth must be blocked on Low-Poly tier"
    );

    fire_toolbar_action(
        &ctx,
        ToolbarAction::ToggleShade,
        &mut scene,
        &mut history,
        &mut tool,
        &mut free_view,
    );
    assert!(
        !scene.lowpoly_meshes.get(&node_id).unwrap().smooth_shading,
        "Smooth Shading must remain disabled on Low-Poly tier"
    );
}

#[test]
fn dp2_decimate_ratio_is_clamped_and_persisted() {
    let ctx = egui::Context::default();
    assert!((get_decimate_ratio(&ctx) - 0.5).abs() < 1e-6);
    set_decimate_ratio(&ctx, 0.25);
    assert!((get_decimate_ratio(&ctx) - 0.25).abs() < 1e-6);
    set_decimate_ratio(&ctx, 0.01);
    assert!((get_decimate_ratio(&ctx) - 0.1).abs() < 1e-6);
    set_decimate_ratio(&ctx, 1.5);
    assert!((get_decimate_ratio(&ctx) - 0.95).abs() < 1e-6);
}

#[test]
fn te3_primitive_toolbar_options_honor_tier_defaults_and_overrides() {
    let ctx = egui::Context::default();
    let (low_scene, _) = create_project_scene(NewProjectKind::LowPoly).unwrap();
    let (mid_scene, _) = create_project_scene(NewProjectKind::MidPoly).unwrap();

    // Default segments = 0 respects each tier's default profile.
    assert_eq!(
        get_primitive_toolbar_options(&ctx),
        PrimitiveToolbarOptions::default()
    );
    let low_cyl =
        build_toolbar_primitive_mesh(&ctx, &low_scene, tessel_core::PrimitiveKind::Cylinder, 1.0);
    let mid_cyl =
        build_toolbar_primitive_mesh(&ctx, &mid_scene, tessel_core::PrimitiveKind::Cylinder, 1.0);
    assert!(
        mid_cyl.triangle_count() > low_cyl.triangle_count(),
        "Mid-Poly default cylinder should have more triangles than Low-Poly default"
    );

    // Explicit segments override and auto-smooth angle.
    set_primitive_toolbar_options(
        &ctx,
        PrimitiveToolbarOptions {
            segments: 24,
            auto_smooth_angle_deg: 42.0,
        },
    );
    let custom_low =
        build_toolbar_primitive_mesh(&ctx, &low_scene, tessel_core::PrimitiveKind::Cylinder, 1.0);
    let custom_mid =
        build_toolbar_primitive_mesh(&ctx, &mid_scene, tessel_core::PrimitiveKind::Cylinder, 1.0);
    assert_eq!(custom_low.triangle_count(), custom_mid.triangle_count());
    assert!(custom_low.triangle_count() > low_cyl.triangle_count());
    assert!(!custom_low.smooth_shading);
    assert!(custom_mid.smooth_shading);
    assert_eq!(custom_mid.auto_smooth_angle_deg, Some(42.0));
}
