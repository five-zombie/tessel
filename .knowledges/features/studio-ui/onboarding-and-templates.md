# Onboarding 60 Detik Pertama & Starter Templates

Dokumen ini memastikan pengalaman awal pengguna di **Tessel** terasa langsung **keren, ramah pemula, dan produktif** dalam 60 detik pertama setelah membuka aplikasi.

---

## 1. Quick Start Overlay (First Launch & New Project)
Saat aplikasi dibuka tanpa argumen file, tampilkan modal *Quick Start* yang bersih di atas viewport studio:

- **4 Kartu Aksi Utama**:
  1. **New Character** — Membuka base karakter siap edit (Voxel/Low-Poly + skeleton standar).
  2. **New Voxel** — Kanvas 3D `32×32×32` siap bangun balok.
  3. **New Pixel** — Kanvas 2D `32×32` dengan palet terkurasi.
  4. **Create with AI** — Langsung membuka prompt bar untuk men-generate base objek/karakter lewat Direct AI.
- **Recent Projects**: Daftar 6 project `.tessel` terakhir lengkap dengan `thumbnail.png` dan waktu terakhir diubah.
- **Recovery Banner**: Muncul otomatis di bagian atas hanya jika ada sesi tak tersimpan dari crash sebelumnya.

---

## 2. Built-in Starter Kit (Bundled di Binary / `assets/`)
Semua template ringan (< 50 KB total) dan langsung bisa dimodifikasi:

- **Starter Templates**:
  - `biped_voxel.tessel`: Karakter humanoid modular bergaya voxel (tinggi 20 blok, sudah ter-rig + animasi *Idle* & *Walk*).
  - `chibi_lowpoly.tessel`: Base karakter chibi low-poly (~450 triangle, flat-shaded, simetri aktif).
  - `hero_sprite_32.tessel`: Base sprite karakter 32×32 dengan 4 frame animasi *Idle*.
- **5 Palet Warna Terkurasi**:
  - *Studio Neutral* (default), *Fantasy RPG*, *Cyber Neon*, *Pastel Cozy*, dan *Retro 16*.

---

## 3. Contextual Micro-Hints (Tanpa Popup Mengganggu)
- Baris status tipis (24px) di paling bawah viewport menampilkan 3–4 shortcut aktif sesuai tool yang dipilih saat ini (contoh saat Voxel Place aktif: `LMB: Place · RMB: Orbit · Alt+LMB: Eyedropper · X: Mirror`).
- Tidak ada tutorial modal paksa berlapis; pengguna bisa langsung berkarya dan memanggil *Command Palette* (`Ctrl/Cmd + K`) kapan saja untuk mencari fitur.
