# Post-v5.9 Viewport Background Options (GUI & MCP) Plan

**Status:** `DONE` (`B1–B4: DONE` — audited in [`roasted/phases-x4-b2-audit_v1.md`](../roasted/phases-x4-b2-audit_v1.md), [`roasted/phase-b3-viewport-bg-audit_v1.md`](../roasted/phase-b3-viewport-bg-audit_v1.md), dan [`roasted/phase-b4-viewport-bg-audit_v1.md`](../roasted/phase-b4-viewport-bg-audit_v1.md))

> **Boundary dengan Look-Dev IBL**: Plan ini memiliki implementasi pass latar belakang `Sky` (`SkyPreset` Pagi–Malam–Custom & sun glow di viewport). Refleksi ambient HDRI/IBL serta Hemisphere/Point/Spot Lights ditangani terpisah di [`post-v5-9-ibl-hemisphere-and-multi-light-plan.md`](./post-v5-9-ibl-hemisphere-and-multi-light-plan.md).

## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 4
contract_change: true
complexity: medium
risk: low
required_model: neon
```

> **Routing per Fase**:
> - **`B1`, `B2`, `B4`**: Wajib **`neon`** (`crates_touched >= 2` atau `contract_change: true` — memperluas `EnvironmentSettings` + shader/background pass `Solid`/`Gradient`/`Checkerboard`/`Sky` di `tessel-render`, menambah kontrak MCP `viewport_set_background` di `tessel-ai`, dan uji regresi lintas crate).
> - **`B3`**: Cukup **`hydrogen`** (`crates_touched: 1` di `tessel-app`, `contract_change: false` — UI quick-switcher di `ui/viewport.rs`, sinkronisasi `ui/inspector.rs`, dan default preference di `settings.rs` / `ui/settings_dialog.rs`).

---

## 1. Konteks & Gap Saat Ini

Hasil inspeksi codebase menunjukkan fondasi warna background sebenarnya sudah tersedia sebagian, namun terasa "hitam & tidak bisa diganti" karena beberapa gap berikut:

1. **Default Sangat Gelap (`#0B0E14`)**: `EnvironmentSettings::default()` (`crates/tessel-core/src/scene/state.rs`) memakai `Dark Studio` (`[0.043, 0.055, 0.078]` sRGB) yang tampak hampir hitam, dan belum ada opsi preferensi default di `AppSettings` (`settings.rs`) untuk scene baru.
2. **Hanya Solid Clear Color & Sky Belum Dirender ke Background**: `ViewportRenderer::render_with_light` (`crates/tessel-render/src/viewport.rs`) baru memakai `wgpu::LoadOp::Clear(clear_color)`. Field `sky_horizon_color` dan `sky_zenith_color` sudah ada di `EnvironmentSettings`, tetapi saat ini **hanya dipakai untuk refleksi kaca (*glass sky reflection*)**—belum dirender sebagai background langit prosedural maupun gradient/checkerboard di belakang scene.
3. **Kontrol GUI Tersembunyi**: Kontrol `Background` dan preset (`Dark Studio`, `Neutral Gray`, `Washi Paper`) saat ini hanya ada di dalam `crates/tessel-app/src/ui/inspector.rs`, belum ada quick-switcher di overlay viewport (`crates/tessel-app/src/ui/viewport.rs`) maupun di dialog Settings (`crates/tessel-app/src/ui/settings_dialog.rs`).
4. **Ergonomi MCP**: `tessel-ai` (`crates/tessel-ai/src/tools/scene.rs`) baru memiliki `scene_set_environment` (gabungan sky/shadow/background) dengan 3 preset solid; belum ada dukungan mode `gradient`/`checkerboard`/`sky` beserta preset waktu (`morning`, `daylight`, `afternoon`, `sunset`, `night`, `custom`) maupun tool khusus `viewport_set_background`.

---

## 2. Matriks Roadmap, Model & Effort

| Fase | Ruang Lingkup Utama | Crates | Contract Change | `required_model` | `effort` | Status |
| :--- | :--- | :---: | :---: | :---: | :---: | :---: |
| **B1** | Model `ViewportBackgroundMode` (`Solid`/`Gradient`/`Checkerboard`/`Sky` + `SkyPreset`) & Background Pass `tessel-render` | 2 (`core`, `render`) | `true` | **`neon`** | **`medium`** | `DONE` |
| **B2** | MCP Tool `viewport_set_background` + Perluasan `scene_set_environment` (termasuk Sky Presets & Custom Colors) — audit: [`phases-x4-b2-audit_v1.md`](../roasted/phases-x4-b2-audit_v1.md) | 1 (`ai`) | `true` | **`neon`** | **`low`** | `DONE` |
| **B3** | GUI Viewport Quick-Switcher Pill (Solid/Gradient/Checker/Sky + Pagi–Malam–Custom), Inspector Sync & Default Settings — audit: [`phase-b3-viewport-bg-audit_v1.md`](../roasted/phase-b3-viewport-bg-audit_v1.md) | 1 (`app`) | `false` | **`hydrogen`** | **`medium`** | `DONE` |
| **B4** | Parity & Regression Tests (Undo/Redo, Serde Backward-Compat, Render 3D/Pixel & MCP) — audit: [`phase-b4-viewport-bg-audit_v1.md`](../roasted/phase-b4-viewport-bg-audit_v1.md) | 4 (`core`, `render`, `ai`, `app`) | `false` | **`neon`** | **`low`** | `DONE` |

---

## 3. Rincian Eksekusi per Fase

### Fase B1 — Core Model & Background Render Pass (`DONE`)
- **Model & Effort**: `required_model: neon` | `effort: medium`
- **Deliverables**:
  1. **`tessel-core/src/scene/state.rs`**:
     - Tambah `ViewportBackgroundMode` (`Solid`, `Gradient`, `Checkerboard`, `Sky`) dan `SkyPreset` (`Morning` / Pagi, `Daylight` / Siang, `Afternoon` / Sore, `Sunset` / Senja, `Night` / Malam, `Custom`).
     - Tambah field `background_mode`, `background_secondary_color`, `sky_preset`, dan `sky_sun_glow` pada `EnvironmentSettings` dengan `#[serde(default)]` agar 100% backward-compatible dengan file `.tessel` lama.
     - Sediakan helper preset `EnvironmentSettings::from_sky_preset(SkyPreset)` yang mengisi `sky_horizon_color` dan `sky_zenith_color` sesuai waktu (Pagi, Siang, Sore, Senja, Malam), sambil tetap membiarkan mode `Custom` mengubah warna secara bebas.
  2. **`tessel-render`**:
     - Tambah background pass (fullscreen triangle shader) pada `ViewportRenderer` untuk:
       - `Solid`: tetap menggunakan `wgpu::LoadOp::Clear` sebagai jalur cepat.
       - `Gradient`: interpolasi vertikal sRGB-to-linear antara `background_color` dan `background_secondary_color`.
       - `Checkerboard`: pola checkerboard screen-space (berguna untuk Pixel mode / transparansi).
       - `Sky`: procedural sky pada viewport 3D yang memanfaatkan `sky_horizon_color`, `sky_zenith_color`, dan arah matahari (`light_azimuth`, `light_elevation`) + `sky_sun_glow` (di `AppMode::Pixel`, fallback otomatis ke `Solid`/`Checkerboard`).

### Fase B2 — MCP Contract (`DONE`)
- **Model & Effort**: `required_model: neon` | `effort: low`
- **Deliverables**:
  1. **`tessel-ai/src/tools/scene.rs` & `translator/scene.rs`**:
     - Tambah tool `viewport_set_background` (parameter: `mode`, `preset`, `sky_preset`: `morning`/`daylight`/`afternoon`/`sunset`/`night`/`custom`, `color`, `secondary_color`, `sky_horizon_color`, `sky_zenith_color`, `sky_sun_glow`) yang memetakan ke `Command::SetEnvironmentSettings` (undoable).
     - Perbarui `scene_set_environment` agar mendukung `background_mode`, `background_secondary_color`, `sky_preset`, dan `sky_sun_glow` secara opsional tanpa memutus kompatibilitas pemanggil lama.

### Fase B3 — GUI Quick-Switcher & Default Settings (`DONE`)
- **Model & Effort**: `required_model: hydrogen` | `effort: medium`
- **Deliverables**:
  1. **`crates/tessel-app/src/ui/viewport.rs`**: Tambah tombol/popover **Background** pada kontrol cepat viewport:
     - Pilihan mode: `Solid`, `Gradient`, `Checkerboard`, `Sky`.
     - Pada mode `Sky`: pill preset waktu **Pagi**, **Siang**, **Sore**, **Senja**, **Malam**, **Custom**, ditambah color picker `Sky Horizon`, `Sky Zenith`, dan slider `Sun Glow`.
     - Pada mode `Solid`/`Gradient`/`Checkerboard`: preset cepat (`Dark Studio`, `Slate`, `Neutral Gray`, `Washi Paper`) dan color picker.
  2. **`crates/tessel-app/src/ui/inspector.rs`**: Sinkronkan bagian Environment dengan opsi `background_mode`, `background_secondary_color`, `sky_preset`, dan `sky_sun_glow`.
  3. **`crates/tessel-app/src/settings.rs` & `ui/settings_dialog.rs`**: Tambah preferensi default viewport background (termasuk mode & preset) di `AppSettings` yang diterapkan saat membuat scene baru (`New Scene`).

### Fase B4 — Verification & Regression Suite (`DONE`)
- **Model & Effort**: `required_model: neon` | `effort: low`
- **Deliverables**:
  1. Unit test serde backward-compatibility di `tessel-core` (file `.tessel` lama tanpa field baru tetap ter-load sebagai `Solid` + `Dark Studio`).
  2. Test undo/redo mutasi background & sky preset via `Command::SetEnvironmentSettings`.
  3. Test translator & schema MCP `viewport_set_background` (termasuk semua `sky_preset` & `custom`) + `scene_set_environment` di `tessel-ai`.
  4. Render smoke test mode `Solid`, `Gradient`, `Checkerboard`, dan `Sky` (3D & Pixel fallback) di `tessel-render`.

---

## 4. Verification Gates (Wajib Lulus di Akhir Fase B4)

1. `cargo fmt --check`
2. `cargo clippy --workspace --all-targets -- -D warnings`
3. `cargo test --workspace`
4. `cargo tree -p tessel-core` (verifikasi *headless invariant*)
5. `knl-view sources sync`
