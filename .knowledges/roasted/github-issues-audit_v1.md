# GitHub Issues Audit (`#4`–`#7`) v1 (2026-12-17)

Ringkasan audit dari **4 open GitHub issues** pada repository `five-zombie/tessel` per `2026-12-17`.

---

## Ringkasan Klasifikasi

| ID / Issue | Area | Ringkasan | Severity | Class |
| :--- | :--- | :--- | :---: | :--- |
| `GH-07` (`#7`) | `tessel-core`, `tessel-ai` | `mid-high-poly` menghasilkan geometri low-poly: `primitive` cylinder mengabaikan `segments`, hard-clamp dimensi `< 0.005 m`, `beveled_cube` menghasilkan `degenerate_normals` & `sliver_triangles`, dan `type_file` belum mengatur default segmen/shading | `P1` | `BUG` |
| `GH-06` (`#6`) | Dependencies (`serde_json`) | `RUSTSEC-2026-0659`: Deserialisasi `bool` sebagai map key dapat menghasilkan pesan error non-UTF-8 (`serde_json 1.0.154`, patched `>= 1.0.156`) | `P2` | `VULN` |
| `GH-05` (`#5`) | Dependencies (`serde_json`) | `RUSTSEC-2026-0650`: Parsing `serde_json::Value` dari input tak tepercaya dapat memicu stack overflow melalui `$serde_json::private::RawValue` (`serde_json 1.0.154`, patched `>= 1.0.157`) | `P1` | `VULN` |
| `GH-04` (`#4`) | Dependencies (`serde_json`) | `RUSTSEC-2026-0649`: Deserialisasi `RawValue` dari `Map<String, Value>` melewati validasi JSON (`serde_json 1.0.154`, patched `>= 1.0.157`) | `P2` | `VULN` |

---

## Detail Temuan

### 1. `GH-07` — `mid-high-poly` Menghasilkan Geometri Low-Poly (`#7`)
- **Severity:** `P1`
- **Class:** `BUG`
- **Sumber:** `https://github.com/five-zombie/tessel/issues/7` (dibuka oleh `rachmanzz`)
- **Temuan:**
  1. **`mesh_create(action="primitive", kind="cylinder")` mengabaikan `segments` & menonaktifkan smooth shading**: Pemanggilan dengan `segments: 20` atau `24` tetap menghasilkan silinder 8-sisi flat-shaded (`face_count: 10`, `vertex_count: 16`, `triangles: 28`, `smooth_shading: false`, `auto_smooth_angle_deg: null`).
  2. **`mesh_create(action="primitive")` hard-clamp dimensi di `0.005 m` (5 mm)**: Dimensi di bawah `5 mm` (mis. `size: [0.0038, 0.0022, 0.0038]`) diam-diam diperbesar ke `[0.005, 0.005, 0.005]` (`clamped: true`), merusak proporsi detail mekanis skala milimeter.
  3. **`mesh_create(action="surface_deform", kind="beveled_cube")` gagal `validate_topology`**: Dengan `edge_segments: 3` pada part tipis/memanjang (`half_extents: [0.032, 0.044, 0.0032]` / `[0.0042, 0.0032, 0.058]`), `validate_topology` melaporkan `is_clean: false`, `degenerate_normals: 72`, dan `sliver_triangles: 24`.
  4. **Mismatch tier `mid-high-poly` vs `Low-Poly`**: `type_file: "mid-high-poly"` belum mengarahkan default `segments`, `smooth_shading`, maupun `auto_smooth_angle_deg` (serta `preflight` warning jika primitif kasar dipakai di tier tinggi).
- **Acceptance Criteria (dari Issue `#7`):**
  - `mesh_create(action="primitive")` menghormati `segments` untuk `cylinder` (dan primitif lengkung lain) serta mengekspos `smooth_shading` + `auto_smooth_angle_deg`.
  - Minimum size clamp primitif mendukung skala milimeter nyata (`<= 0.0005 m`).
  - `surface_deform(kind="beveled_cube")` lulus `validate_topology` (`degenerate_normals == 0`, `is_clean == true`) pada rasio aspek tipis/memanjang.
  - Poly-tier menggerakkan default `segments` & threshold auto-smooth serta memunculkan warning `preflight` yang sesuai.

### 2. `GH-06` — `RUSTSEC-2026-0659` (`#6`)
- **Severity:** `P2`
- **Class:** `VULN`
- **Sumber:** `https://github.com/five-zombie/tessel/issues/6` (`serde_json 1.0.154`)
- **Temuan:** Deserialisasi teks JSON langsung ke map Rust dengan key `bool` (mis. `HashMap<bool, ...>`) pada input yang diawali karakter non-ASCII dapat menghasilkan pesan error non-UTF-8 (UB).
- **Resolusi:** Upgrade `serde_json` ke `>= 1.0.156` (sekalian `>= 1.0.157`).

### 3. `GH-05` — `RUSTSEC-2026-0650` (`#5`)
- **Severity:** `P1`
- **Class:** `VULN`
- **Sumber:** `https://github.com/five-zombie/tessel/issues/5` (`serde_json 1.0.154`)
- **Temuan:** Input JSON bertingkat yang memanipulasi `"$serde_json::private::RawValue"` dapat melewati batas kedalaman 128 pada `serde_json::Value` dan memicu stack overflow (DoS), relevan pada endpoint MCP HTTP / parser JSON eksternal.
- **Resolusi:** Upgrade `serde_json` ke `>= 1.0.157`.

### 4. `GH-04` — `RUSTSEC-2026-0649` (`#4`)
- **Severity:** `P2`
- **Class:** `VULN`
- **Sumber:** `https://github.com/five-zombie/tessel/issues/4` (`serde_json 1.0.154`)
- **Temuan:** Deserialisasi `serde_json::value::RawValue` dari `serde_json::Map<String, Value>` tidak memvalidasi bahwa isinya merupakan satu nilai JSON tunggal yang valid.
- **Resolusi:** Upgrade `serde_json` ke `>= 1.0.157`.
