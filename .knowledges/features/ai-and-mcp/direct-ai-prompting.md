# Direct AI System Prompt, Context Budget & Loop Guardrails

Dokumen ini mengatur bagaimana panel **Direct AI** di `tessel-ai` berkomunikasi dengan LLM (Gemini, Claude, OpenAI, Ollama) agar hasil pembuatan aset konsisten, hemat token, dan dapat dibatalkan kapan saja.

---

## 1. Kontrak System Prompt Inti
System prompt bawaan Tessel bersifat ringkas dan deterministik:
- Menjelaskan sistem koordinat Tessel (**Right-Handed, `+Y` Up, `+Z` Front, `1 voxel = 0.1m`**) agar karakter selalu menghadap ke depan dan proporsional.
- Mengarahkan LLM untuk memprioritaskan primitif tingkat tinggi (`voxel_fill_box`, `voxel_fill_ellipsoid`, `voxel_place_symmetric`, `character_build_part`) daripada menaruh ribuan titik voxel satu per satu.
- Menginstruksikan LLM untuk membaca kode error terstruktur (`OUT_OF_BOUNDS`, `INVALID_PALETTE_INDEX`) dan melakukan koreksi otomatis tanpa berhalusinasi.

---

## 2. Context Budget (Hemat Token)
Setiap kali pengguna mengirim prompt di panel Direct AI, Tessel **tidak** mengirim raw dump seluruh voxel/vertex:
1. Hanya menyisipkan **Compact Scene Summary** (~300–600 token): mode aktif, daftar node (`id`, `kind`, `bounds`, `voxel_or_tri_count`), dan daftar warna aktif di palet (`index: #HEX`).
2. Riwayat chat yang dikirim dibatasi *sliding window* (maks 10 giliran terakhir); hasil tool call lama diringkas menjadi 1 baris status (`voxel_fill_box -> ok, 315 voxels`).
3. Snapshot visual (`512×512` PNG) hanya dilampirkan jika model mendukung multimodal dan pengguna mengaktifkan opsi **Include Viewport Vision**.

---

## 3. Loop Guardrails, Transaksi & Cancellation
- **Max Tool Turns**: Maksimal **8 iterasi tool-call** per 1 prompt pengguna. Jika batas tercapai, loop berhenti bersih dengan `AiError::ToolLoopLimitReached` dan menampilkan hasil parsial yang sudah terbentuk.
- **Single Undoable Transaction**: Seluruh mutasi dalam 1 prompt digabung ke dalam 1 `Command::Transaction`, sehingga tombol **Undo AI Step** di panel Direct AI langsung mengembalikan scene ke kondisi sebelum prompt dikirim.
- **Instant Cancel**: Setiap request memegang `tokio_util::sync::CancellationToken`. Menekan tombol **Stop / Cancel** di UI langsung membatalkan HTTP stream dan menghentikan eksekusi tool berikutnya.
