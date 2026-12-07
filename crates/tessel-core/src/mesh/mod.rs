pub mod bake;
pub mod bake_gi;
pub mod bvh;
pub mod cage;
mod face;
pub mod layer;
mod lowpoly;
mod nano;
pub mod npr;
pub mod ops;
pub mod paint;
pub mod pattern;
pub mod pipeline;
pub mod polyguard;
pub mod preset;
pub mod ribbon;
pub mod sculpt;
pub mod smart_material;
pub mod texture;
pub mod uv_seam;
pub mod vat;

pub use bake::{bake_mesh_maps, bake_mesh_maps_in_scene, BakeMapKind, BakeParams, BakedMaps};
pub use bake_gi::{GiBakeParams, MAX_GI_SCENE_BVH_TRIANGLES};
pub use bvh::{MeshBvh, MeshBvhTriangle};
pub use cage::ProxyCage;
pub use face::Face;
pub use layer::{composite_paint_layers, MeshPaintLayer};
pub use lowpoly::{
    LowPolyMesh, MeshMaterial, MorphTarget, NprTextureSlot, TriVertex, TriangulatedMesh,
};
pub use nano::{FaceId, PrimitiveAnchor, PrimitiveKind, VertexId};
pub use npr::{
    compute_smooth_outline_normals, dilate_rgba_texture, validate_mesh_topology, AlphaMode,
    TopologyReport,
};
pub use ops::{
    apply_primitive_anchor, array_linear_mesh, array_radial_mesh, audit_mesh_uvs, auto_unwrap_mesh,
    bake_mesh_array_copies, boolean_meshes, boolean_meshes_local, bridge_meshes,
    compute_linear_array_transforms, compute_radial_array_transforms,
    compute_relative_instance_transforms, create_billboard_mesh, displace_mesh_noise,
    expand_faces_mirror_x, extrude_faces_with_mirror_x, find_mirror_x_face, find_mirror_x_vertex,
    inset_faces_with_mirror_x, loop_cut_mesh, mirror_x_vec, move_mesh_vertices_proportional,
    move_mesh_vertices_symmetric, normalize_imported_mesh, parse_facing_direction, perlin_noise_3d,
    select_faces_by_filter, select_vertices_by_filter, simplex_noise_3d, symmetry_tolerance,
    voxel_to_lowpoly_with_params, AutoUnwrapParams, AutoUnwrapReport, BillboardMode,
    BillboardParams, BillboardStyle, BillboardTexturePreset, CsgBooleanResult, CsgOperation,
    DisplaceDirection, DisplaceNoiseKind, DisplaceNoiseParams, LinearArrayParams, LoopCutParams,
    LoopCutResult, LoopCutTarget, MeshBridgeMode, MeshBridgeParams, MeshBridgeResult,
    MeshImportNormalizeOptions, MeshNormalizeReport, MeshSpatialFilter, ProportionalFalloff,
    RadialArrayParams, TerrainParams, VoxelRemeshMode, VoxelRemeshParams,
    DEFAULT_AUTO_UNWRAP_ANGLE_DEG, DEFAULT_AUTO_UNWRAP_MARGIN, DEFAULT_BILLBOARD_TEX_SIZE,
    DEFAULT_SPATIAL_NORMAL_MIN_DOT, MAX_ARRAY_COUNT, MAX_AUTO_UNWRAP_ANGLE_DEG,
    MAX_AUTO_UNWRAP_MARGIN, MAX_BILLBOARD_TEX_SIZE, MAX_BRIDGE_REMESH_RESOLUTION,
    MAX_BRIDGE_SEGMENTS, MAX_BRIDGE_SMOOTH_ITERATIONS, MAX_CSG_INPUT_TRIANGLES,
    MAX_CSG_OUTPUT_TRIANGLES, MAX_LOOP_CUTS, MAX_ORGANIC_REMESH_GRID_CELLS,
    MAX_VOXEL_REMESH_SMOOTH_ITERATIONS, MIN_AUTO_UNWRAP_ANGLE_DEG, MIN_BILLBOARD_TEX_SIZE,
    MIN_BRIDGE_REMESH_RESOLUTION,
};
pub use paint::{
    blend_rgba_over, evaluate_paint_falloff, paint_mesh_gradient, paint_mesh_spot_3d,
    GradientBlendMode, PaintGradientParams, PaintSpot3DParams,
};
pub use pattern::{
    generate_pattern_texture, PatternFillOutput, PatternFillParams, ProceduralPatternKind,
};
pub use pipeline::{
    cleanup_mesh, evaluate_modifier_stack, extract_rgba_silhouette_and_palette, pack_orm_texture,
    preflight_check_scene, CollisionHull, ImageSilhouettePalette, MeshModifier, PreflightIssue,
    PreflightReport, PreflightSeverity,
};
pub use polyguard::{
    check_generated_triangle_limit, estimate_smooth_subdivide_counts, estimate_voxel_remesh_counts,
    evaluate_bridge_remesh_guard, evaluate_smooth_subdivide_guard, evaluate_texture_bake_guard,
    evaluate_voxel_remesh_guard, resolve_polyguard_hard_limit, PolyGuardReport, PolyGuardSeverity,
    PolyGuardWarning, ABSOLUTE_POLYGUARD_MAX_TRIANGLES, DEFAULT_POLYGUARD_HARD_MAX_TRIANGLES,
    DEFAULT_POLYGUARD_WARN_TRIANGLES, MAX_BAKE_RAY_BVH_BUDGET, WARN_BAKE_RAY_BVH_BUDGET,
    WARN_BAKE_TEXTURE_RESOLUTION, WARN_BRIDGE_REMESH_RESOLUTION, WARN_ORGANIC_REMESH_GRID_CELLS,
};
pub use preset::PbrMaterialPreset;
pub use ribbon::{
    build_ribbon_visibility_track, generate_ribbon_mesh, sample_trajectory_points, RibbonParams,
};
pub use sculpt::{apply_sculpt_stroke, SculptBrushKind, SculptFalloff, SculptStrokeParams};
pub use smart_material::{
    generate_smart_material_texture, SmartMaterialNoiseKind, SmartMaterialOutput,
    SmartMaterialParams,
};
pub use texture::{
    box_atlas_uv, with_mesh_tex_decode_budget, MeshTexture, UvProjection, DEFAULT_MESH_TEX_SIZE,
    MAX_MESH_TEX_SIZE,
};
pub use uv_seam::{
    canonical_edge, normalize_texel_density, unwrap_with_uv_seams, TexelDensityReport,
};
pub use vat::{
    bake_vertex_animation_texture, sample_vat_position, VatBakeParams, VatBakeResult, VatMetadata,
};
