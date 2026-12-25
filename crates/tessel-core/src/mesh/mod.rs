/// Normalizes a Level-1 exact-string enum token, rejecting control characters (other than `\t`),
/// NBSP (`\u{00A0}`), BOM (`\u{FEFF}`), and zero-width characters (`D05-03`, `D06-01`).
pub(crate) fn normalize_strict_enum_token(raw: &str) -> Option<String> {
    if raw.contains(|c: char| {
        (c.is_control() && c != '\t')
            || matches!(
                c,
                '\u{00A0}' | '\u{FEFF}' | '\u{200B}' | '\u{200C}' | '\u{200D}'
            )
    }) {
        return None;
    }
    Some(raw.trim_matches([' ', '\t']).to_ascii_lowercase())
}

pub mod bake;
pub mod bake_gi;
pub mod bvh;
pub mod cage;
mod face;
pub mod layer;
mod nano;
pub mod npr;
pub mod ops;
pub mod paint;
pub mod pattern;
pub mod pipeline;
mod poly;
pub mod polyguard;
pub mod preset;
pub mod ribbon;
pub mod sculpt;
pub mod selection;
pub mod smart_material;
pub mod texture;
pub mod uv_seam;
pub mod vat;

pub use bake::{bake_mesh_maps, bake_mesh_maps_in_scene, BakeMapKind, BakeParams, BakedMaps};
pub use bake_gi::{
    decode_rgbm_hdr, encode_rgbm_hdr, GiBakeParams, DEFAULT_HDR_LIGHTMAP_RANGE,
    MAX_GI_SCENE_BVH_TRIANGLES, PARALLEL_GI_LIGHTMAP_MIN_RES,
};
pub use bvh::{MeshBvh, MeshBvhTriangle};
pub use cage::ProxyCage;
pub use face::Face;
pub use layer::{composite_paint_layers, MeshPaintLayer};
pub use nano::{
    EdgeId, FaceId, MeshEditMode, PrimitiveAnchor, PrimitiveKind, SubElementMode, VertexId,
};
pub use npr::{
    compute_smooth_outline_normals, dilate_rgba_texture, validate_mesh_topology, AlphaMode,
    TopologyReport,
};
pub use ops::{
    apply_primitive_anchor, array_linear_mesh, array_radial_mesh, audit_mesh_uvs, auto_unwrap_mesh,
    bake_mesh_array_copies, boolean_meshes, boolean_meshes_local, bridge_meshes,
    compute_linear_array_transforms, compute_mesh_vertex_updates, compute_moved_vertices_symmetric,
    compute_radial_array_transforms, compute_relative_instance_transforms,
    compute_transformed_vertices_symmetric, count_mesh_boundary_edges, create_billboard_mesh,
    decimate_mesh_for_lod, displace_mesh_noise, evaluate_bridge_voxel_warnings,
    expand_faces_mirror_x, extrude_faces_with_mirror_x, find_mirror_x_face, find_mirror_x_vertex,
    find_mirror_x_vertex_in_slice, generate_mesh_lods, inset_faces_with_mirror_x, loop_cut_mesh,
    mesh_uvs_in_unit_square, mirror_vertex_weights_x, mirror_x_quat, mirror_x_vec,
    move_mesh_vertices_proportional, move_mesh_vertices_symmetric, normalize_imported_mesh,
    normalize_lod_ratios, normalize_vertex_weights, pack_companion_atlas, pack_texture_atlas,
    parse_facing_direction, perlin_noise_3d, rebake_lod_tangent_normal_map, recalculate_normals,
    remap_mesh_uvs_to_atlas, remerge_coplanar_quads, select_faces_by_filter,
    select_vertices_by_filter, simplex_noise_3d, smooth_vertex_weights, symmetry_tolerance,
    symmetry_tolerance_from_vertices, transform_mesh_vertices_symmetric,
    voxel_to_lowpoly_with_params, AtlasOptions, AtlasUvRect, AutoUnwrapParams, AutoUnwrapReport,
    BillboardMode, BillboardParams, BillboardStyle, BillboardTexturePreset, CsgBooleanResult,
    CsgOperation, DisplaceDirection, DisplaceNoiseKind, DisplaceNoiseParams, LinearArrayParams,
    LoopCutParams, LoopCutResult, LoopCutTarget, MeshBridgeMode, MeshBridgeParams,
    MeshBridgeResult, MeshImportNormalizeOptions, MeshNormalizeReport, MeshSpatialFilter,
    MeshWeightOp, PackedAtlas, ProportionalFalloff, RadialArrayParams, RecalculateNormalsReport,
    TerrainParams, VoxelRemeshMode, VoxelRemeshParams, DEFAULT_ATLAS_MAX_SIZE,
    DEFAULT_ATLAS_PADDING_PX, DEFAULT_AUTO_UNWRAP_ANGLE_DEG, DEFAULT_AUTO_UNWRAP_MARGIN,
    DEFAULT_BILLBOARD_TEX_SIZE, DEFAULT_MARGIN_TARGET_TEXTURE_SIZE, DEFAULT_SPATIAL_NORMAL_MIN_DOT,
    MAX_ARRAY_COUNT, MAX_ATLAS_PADDING_PX, MAX_ATLAS_SIZE, MAX_AUTO_UNWRAP_ANGLE_DEG,
    MAX_AUTO_UNWRAP_MARGIN, MAX_BILLBOARD_TEX_SIZE, MAX_BRIDGE_REMESH_RESOLUTION,
    MAX_BRIDGE_SEGMENTS, MAX_BRIDGE_SMOOTH_ITERATIONS, MAX_CSG_INPUT_TRIANGLES,
    MAX_CSG_OUTPUT_TRIANGLES, MAX_LOD_LEVELS, MAX_LOOP_CUTS, MAX_ORGANIC_REMESH_GRID_CELLS,
    MAX_VOXEL_REMESH_SMOOTH_ITERATIONS, MIN_ATLAS_SIZE, MIN_AUTO_UNWRAP_ANGLE_DEG,
    MIN_BILLBOARD_TEX_SIZE, MIN_BRIDGE_REMESH_RESOLUTION, MIN_LOD_RATIO,
    PARALLEL_LSCM_TRIANGLE_THRESHOLD,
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
    preflight_check_scene, preflight_check_scene_with_options, preflight_check_scene_with_top_n,
    CollisionHull, ImageSilhouettePalette, MeshModifier, PreflightGroupBudget, PreflightHeavyNode,
    PreflightIssue, PreflightReport, PreflightSeverity, PreflightTierBudget, PreflightTierBudgets,
    PreflightVramPreset, SceneBudgetReport,
};
pub use poly::{MeshMaterial, MorphTarget, NprTextureSlot, PolyMesh, TriVertex, TriangulatedMesh};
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
pub use selection::{mesh_unique_edges, MeshSelection};
pub use smart_material::{
    generate_smart_material_texture, SmartMaterialNoiseKind, SmartMaterialOutput,
    SmartMaterialParams,
};
pub use texture::{
    box_atlas_uv, with_mesh_tex_decode_budget, MeshTexture, UvProjection, DEFAULT_MESH_TEX_SIZE,
    MAX_MESH_TEX_SIZE,
};
pub use uv_seam::{
    assign_chart_tangent_uvs, canonical_edge, normalize_texel_density, unwrap_with_uv_seams,
    TexelDensityReport,
};
pub use vat::{
    bake_vertex_animation_texture, sample_vat_position, VatBakeParams, VatBakeResult, VatMetadata,
};
