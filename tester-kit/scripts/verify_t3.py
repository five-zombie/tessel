#!/usr/bin/env python3
"""External MCP (stdio), Headless CLI (`tessel batch`), and Boundary Probe Verifier (Phase T3)."""

import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
DEFAULT_BIN = ROOT / "target" / "release" / "tessel"


def send_rpc(proc, req_id, method, params=None):
    msg = {"jsonrpc": "2.0", "id": req_id, "method": method}
    if params is not None:
        msg["params"] = params
    proc.stdin.write(json.dumps(msg) + "\n")
    proc.stdin.flush()
    line = proc.stdout.readline()
    if not line:
        raise RuntimeError(f"EOF from tessel mcp on {method}")
    return json.loads(line)


def main():
    bin_path = Path(sys.argv[1]) if len(sys.argv) > 1 else DEFAULT_BIN
    if not bin_path.exists():
        print(f"ERROR: binary not found at {bin_path}", file=sys.stderr)
        sys.exit(2)

    with tempfile.TemporaryDirectory(prefix="tessel_t3_") as tmp:
        tmp_path = Path(tmp)
        export_dir = tmp_path / "exports"
        export_dir.mkdir(parents=True, exist_ok=True)

        proc = subprocess.Popen(
            [str(bin_path), "mcp", "--export-dir", str(export_dir)],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )

        try:
            # 1. initialize
            r = send_rpc(proc, 1, "initialize", {"protocolVersion": "2024-11-05"})
            assert "result" in r, f"initialize failed: {r}"
            server_info = r["result"]["serverInfo"]
            print(f"[PASS] initialize: {server_info}")

            # 2. tools/list
            r = send_rpc(proc, 2, "tools/list", {})
            tools = r["result"]["tools"]
            print(f"[PASS] tools/list: {len(tools)} tools")
            assert len(tools) >= 170, f"expected >= 170 tools, got {len(tools)}"

            # 3. resources/list
            r = send_rpc(proc, 3, "resources/list", {})
            resources = r["result"]["resources"]
            print(f"[PASS] resources/list: {len(resources)} resources ({[x['uri'] for x in resources]})")
            assert len(resources) >= 3

            # 4. prompts/list
            r = send_rpc(proc, 4, "prompts/list", {})
            prompts = r["result"]["prompts"]
            print(f"[PASS] prompts/list: {len(prompts)} prompts")
            assert len(prompts) >= 6

            # 5. Security probe: path traversal -> EXPORT_PATH_DENIED
            r = send_rpc(
                proc,
                5,
                "tools/call",
                {
                    "name": "project_export",
                    "arguments": {"filename": "../../etc/passwd", "format": "glb"},
                },
            )
            res = r.get("result", {})
            assert res.get("isError") is True, f"expected error on path traversal: {r}"
            err_text = res["content"][0]["text"]
            assert "EXPORT_PATH_DENIED" in err_text, f"expected EXPORT_PATH_DENIED, got: {err_text}"
            print("[PASS] Security probe: path traversal -> EXPORT_PATH_DENIED")

            # 6. Boundary probe: voxel out of bounds (±256) -> OUT_OF_BOUNDS
            r = send_rpc(
                proc,
                6,
                "tools/call",
                {"name": "voxel_create_volume", "arguments": {"name": "ProbeVol"}},
            )
            assert not r["result"].get("isError"), f"voxel_create_volume failed: {r}"
            node_id = json.loads(r["result"]["content"][0]["text"])["node_id"]

            r = send_rpc(
                proc,
                7,
                "tools/call",
                {
                    "name": "voxel_set_voxels",
                    "arguments": {
                        "node_id": node_id,
                        "voxels": [{"x": 300, "y": 0, "z": 0, "palette_index": 1}],
                    },
                },
            )
            res = r["result"]
            assert res.get("isError") is True, f"expected OUT_OF_BOUNDS: {r}"
            err_text = res["content"][0]["text"]
            assert "OUT_OF_BOUNDS" in err_text, f"expected OUT_OF_BOUNDS, got: {err_text}"
            print("[PASS] Boundary probe: voxel x=300 -> OUT_OF_BOUNDS")

            # 7. Boundary probe: voxel_fill_box > 50_000 -> BATCH_LIMIT_EXCEEDED
            r = send_rpc(
                proc,
                8,
                "tools/call",
                {
                    "name": "voxel_fill_box",
                    "arguments": {
                        "node_id": node_id,
                        "min": [0, 0, 0],
                        "max": [40, 40, 40],
                        "palette_index": 1,
                    },
                },
            )
            res = r["result"]
            assert res.get("isError") is True, f"expected BATCH_LIMIT_EXCEEDED: {r}"
            err_text = res["content"][0]["text"]
            assert "BATCH_LIMIT_EXCEEDED" in err_text, f"expected BATCH_LIMIT_EXCEEDED, got: {err_text}"
            print("[PASS] Boundary probe: 41^3=68921 voxels -> BATCH_LIMIT_EXCEEDED")

            # 8. End-to-end HDR + PBR + Sumi-e + Animation .glb export via MCP
            batch_ops = [
                {"name": "scene_clear", "arguments": {}},
                {
                    "name": "palette_set_color",
                    "arguments": {
                        "palette_index": 1,
                        "hex": "#FF6622",
                        "roughness": 0.3,
                        "metallic": 0.1,
                        "emissive": 3.5,
                    },
                },
                {
                    "name": "palette_set_color",
                    "arguments": {
                        "palette_index": 2,
                        "hex": "#88CCFF",
                        "roughness": 0.05,
                        "metallic": 0.0,
                        "alpha": 102,
                        "transmission": 0.85,
                        "ior": 1.5,
                    },
                },
                {
                    "name": "mesh_create_primitive",
                    "arguments": {"name": "HdrCube", "primitive": "cube", "size": 1.0, "palette_index": 1},
                },
                {
                    "name": "mesh_create_primitive",
                    "arguments": {"name": "GlassSphere", "primitive": "sphere", "size": 0.8, "palette_index": 2},
                },
                {
                    "name": "mesh_set_material",
                    "arguments": {"node_id": "$4.node_id", "alpha_mode": "blend"},
                },
                {
                    "name": "character_apply_biped_rig",
                    "arguments": {"preset": "humanoid", "include_default_clips": True},
                },
                {
                    "name": "project_export",
                    "arguments": {"filename": "t3_interop_test.glb", "format": "glb", "preset": "godot4"},
                },
            ]
            r = send_rpc(
                proc,
                9,
                "tools/call",
                {"name": "scene_batch", "arguments": {"calls": batch_ops}},
            )
            res = r["result"]
            assert not res.get("isError"), f"scene_batch failed: {res}"
            glb_path = export_dir / "t3_interop_test.glb"
            assert glb_path.exists() and glb_path.stat().st_size > 100, "t3_interop_test.glb not created"
            print(f"[PASS] MCP scene_batch HDR/Glass/Rig -> {glb_path.name} ({glb_path.stat().st_size} bytes)")

        finally:
            proc.stdin.close()
            proc.wait(timeout=5)

        # 9. Headless CLI: tessel batch
        script_path = tmp_path / "batch_ops.json"
        script_path.write_text(
            json.dumps(
                [
                    {"tool": "mesh_create_primitive", "args": {"name": "CliBox", "primitive": "cube", "size": 1.0, "palette_index": 1}},
                ]
            )
        )
        out_tessel = tmp_path / "cli_out.tessel"
        cli_res = subprocess.run(
            [
                str(bin_path),
                "batch",
                "--script",
                str(script_path),
                "--export-dir",
                str(export_dir),
                "--save",
                str(out_tessel),
                "--export",
                "cli_box.glb",
                "--preset",
                "godot4",
            ],
            capture_output=True,
            text=True,
            check=False,
        )
        assert cli_res.returncode == 0, f"tessel batch failed: {cli_res.stderr}\n{cli_res.stdout}"
        assert out_tessel.exists() and (export_dir / "cli_box.glb").exists()
        print("[PASS] Headless CLI `tessel batch` saved .tessel and exported cli_box.glb")


if __name__ == "__main__":
    main()
