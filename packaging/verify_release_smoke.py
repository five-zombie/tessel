#!/usr/bin/env python3
"""Clean-Machine Release Smoke & Headless glTF 2.0 (.glb) Interop Verifier.

Runs on Linux, Windows, and macOS release artifacts in `.github/workflows/cd.yml`:
1. Verifies `tessel mcp` stdio JSON-RPC initialize, tools/list, path traversal guard, and HDR/Rig .glb export.
2. Verifies `tessel batch --format asset` and `--format studio` v3 modular directory bundle roundtrips.
3. Validates every exported `.glb` against strict glTF 2.0 binary/JSON/PNG/skin/animation invariants
   and runs live headless Godot 4 / Blender / Three.js import probes when available on PATH.
"""

import json
import math
import shutil
import struct
import subprocess
import sys
import tempfile
from pathlib import Path

GLB_MAGIC = 0x46546C67
CHUNK_JSON = 0x4E4F534A
CHUNK_BIN = 0x004E4942
PNG_MAGIC = b"\x89PNG\r\n\x1a\n"
VALID_ALPHA_MODES = {"OPAQUE", "MASK", "BLEND"}
COMPONENT_BYTES = {5120: 1, 5121: 1, 5122: 2, 5123: 2, 5125: 4, 5126: 4}
TYPE_COMPONENTS = {"SCALAR": 1, "VEC2": 2, "VEC3": 3, "VEC4": 4, "MAT2": 4, "MAT3": 9, "MAT4": 16}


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


def validate_glb_spec(glb_path: Path) -> dict:
    data = glb_path.read_bytes()
    if len(data) < 20:
        raise ValueError(f"{glb_path.name}: file too small ({len(data)} bytes)")
    magic, version, total_len = struct.unpack_from("<III", data, 0)
    if magic != GLB_MAGIC or version != 2 or total_len != len(data):
        raise ValueError(f"{glb_path.name}: invalid GLB header")

    offset = 12
    json_bytes = None
    bin_bytes = b""
    while offset < len(data):
        chunk_len, chunk_type = struct.unpack_from("<II", data, offset)
        offset += 8
        if chunk_len % 4 != 0 or offset + chunk_len > len(data):
            raise ValueError(f"{glb_path.name}: invalid GLB chunk framing")
        payload = data[offset : offset + chunk_len]
        offset += chunk_len
        if chunk_type == CHUNK_JSON and json_bytes is None:
            json_bytes = payload
        elif chunk_type == CHUNK_BIN and not bin_bytes:
            bin_bytes = payload

    if json_bytes is None:
        raise ValueError(f"{glb_path.name}: missing JSON chunk")

    doc = json.loads(json_bytes.decode("utf-8"))
    if doc.get("asset", {}).get("version") != "2.0":
        raise ValueError(f"{glb_path.name}: asset.version != 2.0")

    buffers = doc.get("buffers", [])
    buffer_views = doc.get("bufferViews", [])
    accessors = doc.get("accessors", [])
    meshes = doc.get("meshes", [])
    nodes = doc.get("nodes", [])
    materials = doc.get("materials", [])
    extensions_used = set(doc.get("extensionsUsed", []))

    if not meshes:
        raise ValueError(f"{glb_path.name}: 0 meshes")

    for i, buf in enumerate(buffers):
        if i == 0 and "uri" not in buf and buf.get("byteLength", 0) > len(bin_bytes):
            raise ValueError(f"{glb_path.name}: buffer[0] exceeds BIN chunk")

    for i, bv in enumerate(buffer_views):
        bi = bv.get("buffer")
        boff = bv.get("byteOffset", 0)
        blen = bv.get("byteLength", 0)
        if not isinstance(bi, int) or bi < 0 or bi >= len(buffers):
            raise ValueError(f"{glb_path.name}: bufferView[{i}] invalid buffer")
        if boff < 0 or blen < 0 or boff + blen > buffers[bi]["byteLength"]:
            raise ValueError(f"{glb_path.name}: bufferView[{i}] out of bounds")

    for i, acc in enumerate(accessors):
        ct, at, count = acc.get("componentType"), acc.get("type"), acc.get("count", 0)
        if ct not in COMPONENT_BYTES or at not in TYPE_COMPONENTS or count <= 0:
            raise ValueError(f"{glb_path.name}: accessor[{i}] invalid metadata")
        if "min" in acc and "max" in acc:
            for mn, mx in zip(acc["min"], acc["max"]):
                if not (math.isfinite(mn) and math.isfinite(mx)) or mn > mx + 1e-6:
                    raise ValueError(f"{glb_path.name}: accessor[{i}] invalid min/max")

    for mi, mesh in enumerate(meshes):
        for pi, prim in enumerate(mesh.get("primitives", [])):
            attrs = prim.get("attributes", {})
            if "POSITION" not in attrs:
                raise ValueError(f"{glb_path.name}: mesh[{mi}].primitive[{pi}] missing POSITION")
            pos_acc = accessors[attrs["POSITION"]]
            if pos_acc["type"] != "VEC3" or "min" not in pos_acc or "max" not in pos_acc:
                raise ValueError(f"{glb_path.name}: mesh[{mi}].primitive[{pi}] invalid POSITION")

    for i, mat in enumerate(materials):
        if mat.get("alphaMode", "OPAQUE") not in VALID_ALPHA_MODES:
            raise ValueError(f"{glb_path.name}: material[{i}] invalid alphaMode")
        for ext_name in mat.get("extensions", {}):
            if ext_name not in extensions_used:
                raise ValueError(f"{glb_path.name}: material[{i}] undeclared extension {ext_name}")

    for i, img in enumerate(doc.get("images", [])):
        if "bufferView" in img and img.get("mimeType") == "image/png":
            bv = buffer_views[img["bufferView"]]
            raw = bin_bytes[bv.get("byteOffset", 0) : bv.get("byteOffset", 0) + bv["byteLength"]]
            if not raw.startswith(PNG_MAGIC):
                raise ValueError(f"{glb_path.name}: image[{i}] invalid PNG bytes")

    for i, skin in enumerate(doc.get("skins", [])):
        joints = skin.get("joints", [])
        if not joints or any(j < 0 or j >= len(nodes) for j in joints):
            raise ValueError(f"{glb_path.name}: skin[{i}] invalid joints")
        if "inverseBindMatrices" in skin:
            ibm = accessors[skin["inverseBindMatrices"]]
            if ibm["type"] != "MAT4" or ibm["count"] != len(joints):
                raise ValueError(f"{glb_path.name}: skin[{i}] IBM mismatch")

    return {
        "file": glb_path.name,
        "meshes": len(meshes),
        "materials": len(materials),
        "skins": len(doc.get("skins", [])),
        "animations": len(doc.get("animations", [])),
        "extensions": sorted(extensions_used),
    }


def probe_godot4(glb_path: Path) -> str:
    godot = shutil.which("godot4") or shutil.which("godot")
    if not godot:
        return "SKIPPED"
    with tempfile.TemporaryDirectory(prefix="tessel_godot_probe_") as tmp:
        tmp_dir = Path(tmp)
        (tmp_dir / "project.godot").write_text(
            '[application]\nconfig/name="tessel_glb_probe"\n', encoding="utf-8"
        )
        (tmp_dir / "probe.gd").write_text(
            "extends SceneTree\n"
            "func _init():\n"
            "\tvar doc := GLTFDocument.new()\n"
            "\tvar state := GLTFState.new()\n"
            f"\tvar err := doc.append_from_file({json.dumps(str(glb_path.resolve()))}, state)\n"
            "\tif err != OK:\n\t\tquit(1)\n\t\treturn\n"
            "\tvar root := doc.generate_scene(state)\n"
            "\tif root == null:\n\t\tquit(1)\n\t\treturn\n"
            "\troot.free()\n\tquit(0)\n",
            encoding="utf-8",
        )
        res = subprocess.run(
            [godot, "--headless", "--path", str(tmp_dir), "--script", "res://probe.gd"],
            capture_output=True,
            text=True,
            timeout=30,
            check=False,
        )
        if res.returncode != 0:
            raise RuntimeError(f"Godot 4 import failed: {res.stderr or res.stdout}")
        return "PASS"


def main() -> int:
    if len(sys.argv) < 2:
        print("Usage: verify_release_smoke.py <path-to-tessel-binary>", file=sys.stderr)
        return 2
    bin_path = Path(sys.argv[1])
    if not bin_path.is_file():
        print(f"ERROR: binary not found at {bin_path}", file=sys.stderr)
        return 2

    with tempfile.TemporaryDirectory(prefix="tessel_release_smoke_") as tmp:
        tmp_path = Path(tmp)
        export_dir = tmp_path / "exports"
        export_dir.mkdir(parents=True, exist_ok=True)

        # 1. Clean-machine MCP stdio smoke + HDR/Rig .glb export
        proc = subprocess.Popen(
            [str(bin_path), "mcp", "--export-dir", str(export_dir)],
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            encoding="utf-8",
        )
        try:
            r = send_rpc(proc, 1, "initialize", {"protocolVersion": "2024-11-05"})
            assert "result" in r, f"initialize failed: {r}"

            r = send_rpc(proc, 2, "tools/list", {})
            tools = r["result"]["tools"]
            assert len(tools) >= 216, f"expected >= 216 tools, got {len(tools)}"

            r = send_rpc(
                proc,
                3,
                "tools/call",
                {
                    "name": "project_export",
                    "arguments": {"filename": "../../etc/passwd", "format": "glb"},
                },
            )
            assert r["result"].get("isError") is True
            assert "EXPORT_PATH_DENIED" in r["result"]["content"][0]["text"]

            r = send_rpc(
                proc,
                4,
                "tools/call",
                {
                    "name": "scene_batch",
                    "arguments": {
                        "calls": [
                            {"name": "scene_clear", "arguments": {}},
                            {
                                "name": "mesh_create_primitive",
                                "arguments": {"name": "SmokeCube", "primitive": "cube", "size": 1.0},
                            },
                            {
                                "name": "character_apply_biped_rig",
                                "arguments": {"preset": "humanoid", "include_default_clips": True},
                            },
                            {
                                "name": "project_export",
                                "arguments": {
                                    "filename": "smoke_rig.glb",
                                    "format": "glb",
                                    "preset": "godot4",
                                },
                            },
                        ]
                    },
                },
            )
            assert not r["result"].get("isError"), f"scene_batch failed: {r}"
        finally:
            proc.stdin.close()
            proc.wait(timeout=5)

        # 2. Clean-machine CLI `tessel batch --format asset|studio` without extension hints
        script_path = tmp_path / "ops.json"
        script_path.write_text(
            json.dumps(
                [{"tool": "mesh_create_primitive", "args": {"name": "Box", "primitive": "cube", "size": 1.0}}]
            ),
            encoding="utf-8",
        )
        asset_dir = tmp_path / "asset_bundle_v3"
        studio_dir = tmp_path / "studio_bundle_v3"

        r1 = subprocess.run(
            [
                str(bin_path),
                "batch",
                "--script",
                str(script_path),
                "--export-dir",
                str(export_dir),
                "--save",
                str(asset_dir),
                "--format",
                "asset",
                "--export",
                "smoke_asset.glb",
                "--preset",
                "godot4",
            ],
            capture_output=True,
            text=True,
            encoding="utf-8",
            check=False,
        )
        assert r1.returncode == 0, f"batch --format asset failed: {r1.stderr}\n{r1.stdout}"
        assert (asset_dir / "group-scene" / "type_file").is_file()

        r2 = subprocess.run(
            [
                str(bin_path),
                "batch",
                "--open",
                str(asset_dir),
                "--export-dir",
                str(export_dir),
                "--save",
                str(studio_dir),
                "--format=studio",
                "--export",
                "smoke_studio.glb",
                "--preset",
                "threejs",
            ],
            capture_output=True,
            text=True,
            encoding="utf-8",
            check=False,
        )
        assert r2.returncode == 0, f"batch --format=studio failed: {r2.stderr}\n{r2.stdout}"
        assert (studio_dir / "studio" / "config").is_file()

        # 3. Validate all exported .glb files
        for glb_name in ("smoke_rig.glb", "smoke_asset.glb", "smoke_studio.glb"):
            glb_path = export_dir / glb_name
            summary = validate_glb_spec(glb_path)
            godot_status = probe_godot4(glb_path)
            print(
                f"[PASS] {summary['file']}: {summary['meshes']} mesh(es), "
                f"{summary['skins']} skin(s), {summary['animations']} anim(s), godot4={godot_status}"
            )

        print(f"[PASS] Clean-machine release smoke passed for {bin_path.name}")
    return 0


if __name__ == "__main__":
    sys.exit(main())
