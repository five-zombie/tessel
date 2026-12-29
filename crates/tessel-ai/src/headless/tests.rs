use std::path::Path;

use serde_json::{json, Value};
use tessel_core::SceneState;

use crate::chunk_store::ScreenshotChunkStore;
use crate::error::AiError;
use crate::mcp::McpServer;

use super::*;

struct StubOffscreenRenderer {
    calls: Vec<String>,
}

impl StubOffscreenRenderer {
    fn new() -> Self {
        Self { calls: Vec::new() }
    }
}

impl OffscreenRenderer for StubOffscreenRenderer {
    fn render_screenshot_content(
        &mut self,
        _scene: &SceneState,
        _args: &Value,
        _chunk_store: Option<&mut ScreenshotChunkStore>,
        _owner_workspace_id: Option<&str>,
    ) -> Result<Value, AiError> {
        self.calls.push("screenshot".into());
        Ok(json!([{ "type": "text", "text": "stub-screenshot-ok" }]))
    }

    fn render_screenshot_grid_content(
        &mut self,
        _scene: &SceneState,
        _args: &Value,
        _chunk_store: Option<&mut ScreenshotChunkStore>,
        _owner_workspace_id: Option<&str>,
    ) -> Result<Value, AiError> {
        self.calls.push("grid".into());
        Ok(json!([{ "type": "text", "text": "stub-grid-ok" }]))
    }

    fn render_bookmarks_content(
        &mut self,
        _scene: &SceneState,
        _allowed_export_dir: &Path,
        _args: &Value,
        _active_workspace: Option<&tessel_io::WorkspaceEntry>,
    ) -> Result<Value, AiError> {
        self.calls.push("bookmarks".into());
        Ok(json!([{ "type": "text", "text": "stub-bookmarks-ok" }]))
    }

    fn render_turntable_gif(
        &mut self,
        _scene: &SceneState,
        _allowed_export_dir: &Path,
        _args: &Value,
        _active_workspace: Option<&tessel_io::WorkspaceEntry>,
    ) -> Result<Value, AiError> {
        self.calls.push("turntable".into());
        Ok(json!({ "ok": true, "stub": true }))
    }

    fn render_queue_content(
        &mut self,
        _scene: &SceneState,
        _allowed_export_dir: &Path,
        _args: &Value,
        _active_workspace: Option<&tessel_io::WorkspaceEntry>,
    ) -> Result<Value, AiError> {
        self.calls.push("render_queue".into());
        Ok(json!([{ "type": "text", "text": "stub-render-queue-ok" }]))
    }
}

#[test]
fn sr7_headless_validation_and_custom_offscreen_renderer_work_without_gpu() {
    let dir = std::env::temp_dir().join("tessel_sr7_headless_trait_test");
    let _ = std::fs::remove_dir_all(&dir);
    let mut server =
        McpServer::new(dir.clone()).with_renderer(Box::new(StubOffscreenRenderer::new()));

    // Bad args are rejected before reaching the renderer trait.
    let bad = server
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/call",
            "params": {
                "name": "viewport_screenshot",
                "arguments": { "format": "bmp" }
            }
        }))
        .unwrap();
    assert_eq!(bad["result"]["isError"], true);

    // Valid screenshot dispatches through the injected OffscreenRenderer without GPU.
    let ok = server
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "tools/call",
            "params": {
                "name": "viewport_screenshot",
                "arguments": { "width": 64, "height": 64 }
            }
        }))
        .unwrap();
    assert_eq!(ok["result"]["isError"], false);
    assert_eq!(ok["result"]["content"][0]["text"], "stub-screenshot-ok");

    // Valid grid dispatches through the injected OffscreenRenderer without GPU.
    let grid = server
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 3,
            "method": "tools/call",
            "params": {
                "name": "viewport_screenshot_grid",
                "arguments": { "cell_width": 128, "cell_height": 128 }
            }
        }))
        .unwrap();
    assert_eq!(grid["result"]["isError"], false);
    assert_eq!(grid["result"]["content"][0]["text"], "stub-grid-ok");

    // Valid turntable dispatches through the injected OffscreenRenderer without GPU.
    let gif = server
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 4,
            "method": "tools/call",
            "params": {
                "name": "viewport_render_turntable_gif",
                "arguments": { "filename": "spin.gif", "frames": 8 }
            }
        }))
        .unwrap();
    assert_eq!(gif["result"]["isError"], false);
    assert!(gif["result"]["content"][0]["text"]
        .as_str()
        .unwrap()
        .contains("\"stub\":true"));

    // Path traversal is still blocked headlessly before invoking the renderer.
    let bad_gif = server
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 5,
            "method": "tools/call",
            "params": {
                "name": "viewport_render_turntable_gif",
                "arguments": { "filename": "../escape.gif" }
            }
        }))
        .unwrap();
    assert_eq!(bad_gif["result"]["isError"], true);

    // Issue #19: viewport_render_turntable_gif inside tessel_change(action="batch") and
    // tessel_change(action="apply") must route cleanly through McpServer's OffscreenRenderer.
    let batch_gif = server
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 6,
            "method": "tools/call",
            "params": {
                "name": "tessel_change",
                "arguments": {
                    "action": "batch",
                    "calls": [
                        {
                            "name": "mesh_create_primitive",
                            "arguments": { "kind": "cube", "name": "BatchSpinCube", "size": 1.0 }
                        },
                        {
                            "name": "viewport_render_turntable_gif",
                            "arguments": { "filename": "batch_spin.gif", "frames": 6 }
                        }
                    ]
                }
            }
        }))
        .unwrap();
    assert_eq!(
        batch_gif["result"]["isError"], false,
        "batch turntable failed: {batch_gif}"
    );
    let batch_payload: Value =
        serde_json::from_str(batch_gif["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(batch_payload["ok"], true);
    assert_eq!(batch_payload["count"], 2);
    assert_eq!(batch_payload["results"][1]["stub"], true);

    let apply_gif = server
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 7,
            "method": "tools/call",
            "params": {
                "name": "tessel_change",
                "arguments": {
                    "action": "apply",
                    "targets": [
                        {
                            "name": "viewport",
                            "arguments": {
                                "action": "render_turntable_gif",
                                "filename": "apply_spin.gif",
                                "frames": 6
                            }
                        }
                    ]
                }
            }
        }))
        .unwrap();
    assert_eq!(
        apply_gif["result"]["isError"], false,
        "apply turntable failed: {apply_gif}"
    );
    let apply_payload: Value =
        serde_json::from_str(apply_gif["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(apply_payload["ok"], true);
    assert_eq!(apply_payload["succeeded"], 1);
    assert_eq!(apply_payload["results"][0]["stub"], true);
}

#[cfg(not(feature = "gpu-render"))]
#[test]
fn sr7_without_gpu_feature_mcp_fails_closed_with_renderer_unavailable() {
    let dir = std::env::temp_dir().join("tessel_sr7_no_gpu_test");
    let _ = std::fs::remove_dir_all(&dir);
    let mut server = McpServer::new(dir);

    let resp = server
        .handle_message(&json!({
            "jsonrpc": "2.0",
            "id": 10,
            "method": "tools/call",
            "params": {
                "name": "viewport_screenshot",
                "arguments": { "width": 64, "height": 64 }
            }
        }))
        .unwrap();
    assert_eq!(resp["result"]["isError"], true);
    let err: Value =
        serde_json::from_str(resp["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(err["code"], "RENDERER_UNAVAILABLE");
}

#[test]
fn er3_issue11_session_mode_in_inspect_and_scene_summary() {
    use crate::mcp::{dispatch_mcp_message_with_options, McpDispatchOptions, McpSessionMode};

    let dir = std::env::temp_dir().join("tessel_er3_session_mode_test");
    let _ = std::fs::create_dir_all(&dir);
    let mut scene = SceneState::new();
    let mut history = tessel_core::HistoryStack::new();

    for (mode, expected) in [
        (McpSessionMode::Headless, "headless"),
        (McpSessionMode::LiveGui, "live_gui"),
    ] {
        // 1. scene_node(action="inspect") exposes session_mode at top-level and inside scene.
        let inspect_resp = dispatch_mcp_message_with_options(
            &json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "tools/call",
                "params": {
                    "name": "scene_node",
                    "arguments": { "action": "inspect", "include_palette": false }
                }
            }),
            &mut scene,
            &mut history,
            &dir,
            McpDispatchOptions {
                session_mode: mode,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(inspect_resp["result"]["isError"], false);
        let inspect_body: Value = serde_json::from_str(
            inspect_resp["result"]["content"][0]["text"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(inspect_body["session_mode"], expected);
        assert_eq!(inspect_body["scene"]["session_mode"], expected);

        // 2. summary_only=true also preserves session_mode.
        let compact_resp = dispatch_mcp_message_with_options(
            &json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": "scene_node",
                    "arguments": { "action": "inspect", "summary_only": true, "include_palette": false }
                }
            }),
            &mut scene,
            &mut history,
            &dir,
            McpDispatchOptions {
                session_mode: mode,
                ..Default::default()
            },
        )
        .unwrap();
        let compact_body: Value = serde_json::from_str(
            compact_resp["result"]["content"][0]["text"]
                .as_str()
                .unwrap(),
        )
        .unwrap();
        assert_eq!(compact_body["session_mode"], expected);
        assert_eq!(compact_body["scene"]["session_mode"], expected);

        // 3. tessel://scene/summary resource includes session_mode.
        let res_resp = dispatch_mcp_message_with_options(
            &json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "resources/read",
                "params": { "uri": "tessel://scene/summary" }
            }),
            &mut scene,
            &mut history,
            &dir,
            McpDispatchOptions {
                session_mode: mode,
                ..Default::default()
            },
        )
        .unwrap();
        let summary_body: Value =
            serde_json::from_str(res_resp["result"]["contents"][0]["text"].as_str().unwrap())
                .unwrap();
        assert_eq!(summary_body["session_mode"], expected);
    }

    // 4. Headless validator accepts draw_labels=true and rejects non-boolean draw_labels.
    assert!(
        validate_screenshot_grid_args_headless(&scene, &json!({ "draw_labels": true })).is_ok()
    );
    assert!(
        validate_screenshot_grid_args_headless(&scene, &json!({ "draw_labels": "yes" })).is_err()
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(feature = "gpu-render")]
mod gpu_tests {
    use base64::Engine as _;
    use tessel_render::ImageOutputFormat;

    use super::*;

    #[test]
    fn screenshot_camera_defaults_frame_small_subjects() {
        let cam = screenshot_camera(&serde_json::json!({})).unwrap();
        assert!((cam.distance - 3.0).abs() < 1e-6);
        assert_eq!(cam.target, glam::Vec3::new(0.0, 0.5, 0.0));
    }

    #[test]
    fn screenshot_camera_honors_and_clamps_args() {
        let cam = screenshot_camera(&serde_json::json!({
            "target": [1.0, 2.0, 3.0],
            "yaw": 1.0,
            "pitch": 99.0,
            "distance": 0.1,
        }))
        .unwrap();
        assert_eq!(cam.target, glam::Vec3::new(1.0, 2.0, 3.0));
        assert!((cam.yaw - 1.0).abs() < 1e-6);
        assert!((cam.pitch - 1.52).abs() < 1e-4, "pitch clamps");
        assert!((cam.distance - 0.25).abs() < 1e-6, "distance clamps to min");

        let cam_deg = screenshot_camera(&serde_json::json!({
            "yaw_deg": 45.0,
            "pitch_deg": 30.0,
            "telephoto": true,
        }))
        .unwrap();
        assert!((cam_deg.yaw - 45.0_f32.to_radians()).abs() < 1e-5);
        assert!((cam_deg.pitch - 30.0_f32.to_radians()).abs() < 1e-5);
        assert!(!cam_deg.orthographic);
        assert!((cam_deg.fov_y_radians.to_degrees() - 22.0).abs() < 1e-4);

        let cam_ortho = screenshot_camera(&serde_json::json!({
            "orthographic": true,
        }))
        .unwrap();
        assert!(cam_ortho.orthographic);
    }

    #[test]
    fn screenshot_camera_rejects_bad_input() {
        for bad in [
            serde_json::json!({ "target": [0.0, 0.0] }),
            serde_json::json!({ "target": ["x", 0.0, 0.0] }),
            serde_json::json!({ "target": [0.0, 0.0, f64::NAN] }),
            serde_json::json!({ "distance": -2.0 }),
            serde_json::json!({ "distance": 0.0 }),
            serde_json::json!({ "fov_deg": 5.0 }),
            serde_json::json!({ "fov_deg": 140.0 }),
        ] {
            assert!(screenshot_camera(&bad).is_err(), "should reject {bad}");
        }
        let wide = screenshot_camera(&serde_json::json!({ "fov_deg": 75.0 })).unwrap();
        assert!((wide.fov_y_radians.to_degrees() - 75.0).abs() < 1e-3);
    }

    #[test]
    fn parse_turntable_args_clamps_and_blocks_traversal() {
        let dir = std::env::temp_dir();
        assert!(parse_turntable_args(&dir, &json!({ "filename": "../escape.gif" })).is_err());
        assert!(parse_turntable_args(&dir, &json!({})).is_err());

        let ok = parse_turntable_args(
            &dir,
            &json!({
                "filename": "spin.gif",
                "width": 9999,
                "height": 10,
                "frames": 100,
                "fps": 1,
                "clip_name": "Walk"
            }),
        )
        .unwrap();
        assert_eq!(ok.width, 512);
        assert_eq!(ok.height, 64);
        assert_eq!(ok.frames, 36);
        assert_eq!(ok.fps, 2);
        assert_eq!(ok.clip_name.as_deref(), Some("Walk"));
    }

    #[test]
    fn live_framebuffer_preserves_aspect_and_grid_honors_telephoto_and_bookmarks_prevalidate() {
        let src = [40u8, 80, 120, 255].repeat(160 * 90);
        let parsed = parse_screenshot_args(&json!({ "width": 80 })).unwrap();
        let content = encode_live_framebuffer_mcp_content(160, 90, &src, &parsed, None).unwrap();
        let text = content[0]["text"].as_str().unwrap();
        assert!(
            text.contains("80x45"),
            "omitted height must preserve 16:9 aspect ratio, got: {text}"
        );

        assert!(parse_screenshot_args(&json!({ "width": 9999 })).is_err());
        assert!(parse_screenshot_args(&json!({ "chunk_size_bytes": 0 })).is_err());
        assert!(parse_screenshot_args(&json!({ "chunk_size_bytes": 100 })).is_err());

        let scene = SceneState::new();
        let grid = parse_screenshot_grid_args(
            &scene,
            &json!({
                "views": [
                    { "label": "tele", "telephoto": true, "yaw_deg": 15.0 }
                ]
            }),
        )
        .unwrap();
        assert!((grid.views[0].camera.fov_y_radians.to_degrees() - 22.0).abs() < 1e-3);

        let mut bm_scene = SceneState::new();
        bm_scene.camera_bookmarks.push(tessel_core::CameraBookmark {
            name: "Hero:Front".into(),
            target: [1.0, 2.0, 3.0],
            yaw: 0.5,
            pitch: 0.2,
            distance: 5.0,
        });
        bm_scene.camera_bookmarks.push(tessel_core::CameraBookmark {
            name: "Hero/Front".into(),
            target: [0.0, 1.0, 0.0],
            yaw: 1.0,
            pitch: 0.3,
            distance: 4.0,
        });
        let args = json!({ "bookmark_name": "Hero:Front", "distance": 9.0, "fov_deg": 35.0 });
        let parsed_bm = parse_screenshot_args(&args).unwrap();
        let cam = resolve_screenshot_camera(&bm_scene, &args, &parsed_bm, None).unwrap();
        assert_eq!(cam.target, glam::Vec3::new(1.0, 2.0, 3.0));
        assert!((cam.distance - 9.0).abs() < 1e-4);
        assert!((cam.fov_y_radians.to_degrees() - 35.0).abs() < 1e-3);

        let dir = std::env::temp_dir();
        assert!(parse_render_bookmarks_args(&bm_scene, &dir, &json!({ "prefix": "   " })).is_err());
        assert!(
            parse_render_bookmarks_args(&bm_scene, &dir, &json!({ "include_images": false }))
                .is_err()
        );
        let ok_bm =
            parse_render_bookmarks_args(&bm_scene, &dir, &json!({ "prefix": "shot" })).unwrap();
        assert_eq!(ok_bm.items.len(), 2);
        assert_ne!(ok_bm.items[0].output_path, ok_bm.items[1].output_path);
    }

    #[test]
    fn b3b_screenshot_format_quality_scale_draft_and_chunked_roundtrip() {
        let parsed = parse_screenshot_args(&json!({
            "width": 640,
            "height": 480,
            "format": "jpeg",
            "quality": 70,
            "render_scale": 0.5,
            "draft_mode": true,
            "chunked": true,
            "chunk_size_bytes": 4096
        }))
        .unwrap();
        assert_eq!(parsed.format, ImageOutputFormat::Jpeg);
        assert_eq!(parsed.quality, 70);
        assert!((parsed.render_scale - 0.5).abs() < 1e-6);
        assert!(parsed.draft_mode);
        assert_eq!(parsed.scaled_dimensions(), (320, 240));
        assert!(parsed.chunked);
        assert_eq!(parsed.chunk_size_bytes, 4096);

        let webp = parse_screenshot_args(&json!({ "format": "webp" })).unwrap();
        assert_eq!(webp.format, ImageOutputFormat::Webp);
        for bad in [
            json!({ "format": "bmp" }),
            json!({ "quality": 0 }),
            json!({ "quality": 101 }),
            json!({ "render_scale": 0.1 }),
            json!({ "render_scale": 1.5 }),
        ] {
            assert!(
                parse_screenshot_args(&bad).is_err(),
                "expected invalid B3b args to fail: {bad}"
            );
        }

        let src = [120u8, 60, 200, 255].repeat(64 * 48);
        let mut store = ScreenshotChunkStore::new();
        let chunked_args = parse_screenshot_args(&json!({
            "width": 64,
            "height": 48,
            "format": "webp",
            "chunked": true,
            "chunk_size_bytes": 4096
        }))
        .unwrap();
        let content =
            encode_live_framebuffer_mcp_content(64, 48, &src, &chunked_args, Some(&mut store))
                .unwrap();
        let desc: Value = serde_json::from_str(content[0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(desc["chunked"], true);
        assert_eq!(desc["format"], "webp");
        let job_id = desc["job_id"].as_str().unwrap();
        let total = desc["total_chunks"].as_u64().unwrap() as usize;
        let mut b64 = String::new();
        for idx in 0..total {
            let chunk = store
                .execute_read_chunk(&json!({ "job_id": job_id, "chunk_index": idx }))
                .unwrap();
            b64.push_str(chunk["data_base64_chunk"].as_str().unwrap());
        }
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(&b64)
            .unwrap();
        assert!(decoded.starts_with(b"RIFF") && &decoded[8..12] == b"WEBP");
    }

    #[test]
    fn er3_issue11_screenshot_grid_draw_labels_and_resolved_pose_metadata() {
        let mut scene = SceneState::new();
        let mut history = tessel_core::HistoryStack::new();
        history
            .execute(
                &mut scene,
                tessel_core::Command::CreatePrimitiveMesh {
                    name: "PoseBox".into(),
                    kind: tessel_core::PrimitiveKind::Cube,
                    size: 2.0,
                    material: tessel_core::PaletteIndex::DEFAULT_ACTIVE,
                },
            )
            .unwrap();
        let node_id = scene.selected_node.unwrap();
        history
            .execute(
                &mut scene,
                tessel_core::Command::SetNodeTransform {
                    node_id,
                    transform: tessel_core::Transform {
                        translation: glam::Vec3::new(3.0, 1.0, -2.0),
                        ..Default::default()
                    },
                },
            )
            .unwrap();

        let parsed = parse_screenshot_grid_args(
            &scene,
            &json!({
                "cell_width": 160,
                "cell_height": 120,
                "draw_labels": true
            }),
        )
        .unwrap();
        assert!(parsed.draw_labels);
        assert_eq!(parsed.base_target, [3.0, 2.0, -2.0]);
        assert!(parsed.base_distance > 1.0);
        let (bmin, bmax) = parsed
            .world_aabb
            .expect("visible scene must resolve world_aabb");
        assert_eq!(bmin, [2.0, 1.0, -3.0]);
        assert_eq!(bmax, [4.0, 3.0, -1.0]);

        let labels: Vec<String> = parsed.views.iter().map(|v| v.label.clone()).collect();
        let summary = super::gpu_render::build_screenshot_grid_summary_json(
            &parsed, 320, 240, 160, 120, false, false, &labels,
        );
        assert_eq!(summary["ok"], true);
        assert_eq!(summary["draw_labels"], true);
        assert_eq!(summary["target"], json!([3.0, 2.0, -2.0]));
        assert!(summary["distance"].as_f64().unwrap() > 1.0);
        assert_eq!(summary["world_aabb"]["min"], json!([2.0, 1.0, -3.0]));
        assert_eq!(summary["world_aabb"]["max"], json!([4.0, 3.0, -1.0]));
        let poses = summary["view_poses"].as_array().unwrap();
        assert_eq!(poses.len(), 4);
        assert_eq!(poses[0]["label"], "front");
        assert_eq!(poses[0]["target"], json!([3.0, 2.0, -2.0]));
        assert!(poses[0]["distance"].as_f64().unwrap() > 1.0);
    }
}
