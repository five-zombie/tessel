# Executable Rule: Plan Model Routing (Neon vs Hydrogen)

- **Rule ID:** `plan-model-routing-v1`
- **Scope:** Seluruh dokumen plan (`*-plan.md`, `detail-plan.md`) di `.knowledges/roadmap/`, `.knowledges/futures/`, dan `.knowledges/features/`.
- **Trigger:** Sebelum agent mengeksekusi implementasi dari sebuah dokumen plan.
- **Enforcement:** Jika `required_model` bernilai `neon` dan model aktif saat ini adalah `hydrogen`, hentikan eksekusi dan minta eskalasi ke `neon`.

---

## 1. Schema Input (`## Model Routing`)

Setiap plan menempelkan blok metadata `## Model Routing` di bagian atas dokumen (tepat di bawah baris `**Status:**`):

| Field | Tipe | Nilai Valid | Keterangan |
| :--- | :--- | :--- | :--- |
| `rule_ref` | `string` | `docs/plan-model-routing-rule.md#plan-model-routing-v1` | Referensi ke executable-rule ini |
| `crates_touched` | `integer` | `>= 0` | Jumlah crate workspace yang dimodifikasi (`tessel-core`, `tessel-render`, `tessel-io`, `tessel-ai`, `tessel-app`) |
| `contract_change` | `boolean` | `true \| false` | Mengubah `Command` bus, format `.tessel`, skema MCP tool, atau mapping ekspor glTF 2.0 |
| `complexity` | `enum` | `low \| medium \| high` | Kompleksitas algoritma, geometri/shader, concurrency, atau state machine |
| `risk` | `enum` | `low \| high` | Tingkat ambiguitas arsitektural, risiko regresi lintas modul, atau dampak keamanan/performa |
| `required_model` | `enum` | `neon \| hydrogen` | Hasil evaluasi deterministik dari aturan keputusan di bawah |

---

## 2. Decision Logic (Deterministik)

Evaluasi dilakukan secara berurutan:

```text
IF crates_touched >= 2
   OR contract_change == true
   OR complexity == "high"
   OR risk == "high"
THEN
   required_model = "neon"
ELSE
   required_model = "hydrogen"
```

### Panduan Klasifikasi Singkat

- **Cukup `hydrogen`**:
  - Cakupan lokal pada `<= 1` crate atau hanya dokumentasi/konfigurasi.
  - Tidak mengubah kontrak publik (`Command`, `.tessel`, MCP schema, glTF 2.0).
  - Pola implementasi sudah mapan di codebase (`low`/`medium`), spesifikasi 1-to-1, dan risiko regresi rendah.
- **Wajib `neon`**:
  - Perubahan lintas batas (`>= 2` crate).
  - Ada perubahan kontrak `Command` bus, format file, MCP tool, atau pipeline glTF 2.0.
  - Membutuhkan desain algoritma baru (geometri, kinematik, shader, concurrency) atau memiliki ambiguitas/risiko regresi tinggi.

---

## 3. Template Attachment untuk `*-plan.md`

Tempelkan blok berikut di bagian atas dokumen plan:

```markdown
## Model Routing

```yaml
rule_ref: docs/plan-model-routing-rule.md#plan-model-routing-v1
crates_touched: 1
contract_change: false
complexity: low
risk: low
required_model: hydrogen
```
```
