# Crash Export glTF: `morphed_order` Assert + Segfault `tessel-app`

Severity: P0
Class: BUG

Tanggal: 2026-11-25.
Laporan mentah dari user:
`thread 'main' (25250) panicked at crates/tessel-io/src/gltf.rs:1656:5:`
`assertion failed: morphed.iter().map(|(id, _, _)| *id).eq(morphed_order.iter().copied())`
diikuti `Segmentation fault (core dumped)` saat `cargo run -p tessel-app`.
Lokasi kode: `export_glb_bytes` di [gltf.rs](/home/natadana/rahman-project/tessel/crates/tessel-io/src/gltf.rs:1656) (`debug_assert!` urutan node morphed vs `morphed_order`).

---

## 1. Ringkasan

`export_glb_bytes` menghitung daftar node morphed **dua kali dengan dua predikat berbeda**: sekali di awal untuk memetakan indeks node glTF (`morphed_order`), sekali lagi di akhir saat emit primitif (`morphed`). Ketika sebuah scene mengandung node bertekstur/bermaterial kustom **tanpa** morph, atau node tak-terlihat yang dianimasikan visibility-nya, kedua daftar menyimpang dan `debug_assert!` meledak di build debug. Di build release `debug_assert!` nonaktif sehingga mismatch lolos diam-diam — indeks node morph/visibility/TRS channel yang dihitung dari `morphed_order` menunjuk node yang salah, kandidat kuat penyebab segfault berikutnya. Hipotesis segfault masih perlu `RUST_BACKTRACE=1` + crash log untuk konfirmasi.

---

## 2. Bukti Kode

**Predikat A — `morphed_order`** ([gltf.rs:480-494](/home/natadana/rahman-project/tessel/crates/tessel-io/src/gltf.rs:480)): node masuk jika `(visible || vis_animated) && !faces.is_empty() && (!morphs.is_empty() || vis_animated || trs_animated || group_ancestor) && triangulasi tak-kosong`. Syarat material/tekstur **tidak** diperiksa.

**Predikat B — loop emit `morphed`** ([gltf.rs:1286-1308](/home/natadana/rahman-project/tessel/crates/tessel-io/src/gltf.rs:1286)): node masuk jika `visible && has_custom`, dengan `has_custom` mencakup `texture/normal_map/ao_map/vertex_colors/material non-default || morph || vis_animated || trs/group`. Lalu `debug_assert!` kesetaraan urutan di [gltf.rs:1656-1659](/home/natadana/rahman-project/tessel/crates/tessel-io/src/gltf.rs:1656).

**Satu divergensi pemicu assert (terverifikasi via repro):**

- **Node `visible == false` tapi ada di `vis_animated_nodes`** → masuk A (`visible || vis_animated`), dibuang B (`if !visible { continue }` tanpa pengecualian). `morphed` lebih pendek / urutan bergeser → `debug_assert!` gagal.
- **Bukan pemicu (sudah diklarifikasi):** node bertekstur/bermaterial tanpa morph memang hanya masuk B, tetapi ia dirutekan ke `primitives` (dedicated primitive), bukan ke `morphed` — jadi tidak memengaruhi assert. Awalnya sempat dicatat sebagai divergensi kedua, dikoreksi setelah verifikasi kode + repro.

Iterasi keduanya di atas `scene.lowpoly_meshes: BTreeMap<NodeId, LowPolyMesh>` (`crates/tessel-core/src/scene/state.rs:62`) sehingga urutan iterasi deterministik — divergensi murni soal filter, bukan soal ordering map.

**Konsumen `morphed_order` yang ikut korup saat assert lolos (release):** pemetaan `scene_node_to_gltf` ([gltf.rs:508-510](/home/natadana/rahman-project/tessel/crates/tessel-io/src/gltf.rs:508)), channel morph-weight ([gltf.rs:783](/home/natadana/rahman-project/tessel/crates/tessel-io/src/gltf.rs:783)), visibility ([gltf.rs:856](/home/natadana/rahman-project/tessel/crates/tessel-io/src/gltf.rs:856)), parent-switch ([gltf.rs:929](/home/natadana/rahman-project/tessel/crates/tessel-io/src/gltf.rs:929)), dan parenting group ([gltf.rs:1225](/home/natadana/rahman-project/tessel/crates/tessel-io/src/gltf.rs:1225)) — semuanya mengindeks via `morphed_order`, bukan via `morphed` aktual.

---

## 3. Dampak

- **Debug (`cargo run`):** panic deterministik setiap scene memuat salah satu dari dua kondisi di §2 — export `.glb` tidak pernah selesai.
- **Release:** indeks node glTF salah untuk channel morph/visibility/TRS; file `.glb` korup secara diam-diam dan berisiko crash native lanjutan (segfault yang dilaporkan).
- **Aturan proyek yang dilanggar:** zero-`unwrap`/panic di production path — `debug_assert!` untuk invarian yang bisa dipicu data user pada dasarnya adalah panic yang tertunda.

---

## 4. Reproduksi & Diagnosis yang Diminta

1. `RUST_BACKTRACE=1 cargo run -p tessel-app` untuk memastikan frame panic berasal dari `export_glb_bytes` dan mengambil scene pemicu (node mana yang tak-terlihat/bertekstur).
2. Ambil `crash-<timestamp>.log` di `<app_cache>/logs/` (panic hook `tessel-app`) bila dialog crash muncul.
3. Uji minimal: satu node Low-Poly bertekstur tanpa morph + satu node morph dalam satu scene → export `.glb` → assert harus gagal sebelum fix, lolos sesudah fix.

---

## 5. Perbaikan (SUDAH DIKERJAKAN — 2026-11-25)

1. **Predikat disatukan** via helper `is_morphed_export_node` (`crates/tessel-io/src/gltf.rs`): dipakai baik saat membangun `morphed_order` maupun gate loop emit. Node tak-terlihat + `vis_animated` ikut di-export (perilaku A yang benar, karena channel visibility-nya sudah diindeks dari `morphed_order`).
2. **`debug_assert!` dipertahankan** sebagai penjaga invarian (sekarang berlaku by-construction); tidak diganti error karena mismatch tidak lagi mungkin terjadi dari data user.
3. **Regression test** `glb_export_hidden_visibility_animated_node_matches_morphed_order`: node hidden + visibility keyframe + satu node morph visible. Pre-fix panic persis seperti laporan (`gltf.rs:1656:5`); post-fix export sukses, `.glb` valid, channel STEP scale tetap ada.
4. Gate proyek hijau: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace` (184 test, semua lolos).
