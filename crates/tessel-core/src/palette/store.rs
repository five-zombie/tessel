use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use super::{PaletteEntry, PaletteIndex, Rgba8};

/// Unit Anchor: Deterministic color & material palette.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Palette {
    entries: BTreeMap<PaletteIndex, PaletteEntry>,
}

impl Palette {
    pub fn new() -> Self {
        Self {
            entries: BTreeMap::new(),
        }
    }

    /// Curated default palette ("Studio Neutral") with deterministic ordering.
    pub fn studio_default() -> Self {
        let mut palette = Self::new();
        let presets = [
            (1, "Obsidian", Rgba8::rgb(26, 29, 36)),
            (2, "Slate", Rgba8::rgb(82, 90, 106)),
            (3, "Chalk", Rgba8::rgb(225, 226, 235)),
            (4, "Amber", Rgba8::rgb(229, 138, 60)),
            (5, "Terracotta", Rgba8::rgb(198, 92, 74)),
            (6, "Sage", Rgba8::rgb(112, 168, 128)),
            (7, "Cobalt", Rgba8::rgb(78, 134, 214)),
            (8, "Ochre", Rgba8::rgb(222, 184, 92)),
        ];
        for (raw, name, color) in presets {
            if let Ok(idx) = PaletteIndex::new(raw) {
                palette.set(idx, PaletteEntry::matte(name, color));
            }
        }
        palette
    }

    pub fn get(&self, index: PaletteIndex) -> Option<&PaletteEntry> {
        self.entries.get(&index)
    }

    pub fn set(&mut self, index: PaletteIndex, entry: PaletteEntry) -> Option<PaletteEntry> {
        self.entries.insert(index, entry)
    }

    pub fn remove(&mut self, index: PaletteIndex) -> Option<PaletteEntry> {
        self.entries.remove(&index)
    }

    pub fn iter(&self) -> impl Iterator<Item = (&PaletteIndex, &PaletteEntry)> {
        self.entries.iter()
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Finds the lowest-index existing entry matching `entry`'s RGBA color and PBR optical parameters.
    pub fn find_matching_entry(&self, entry: &PaletteEntry) -> Option<PaletteIndex> {
        self.entries.iter().find_map(|(&idx, existing)| {
            let color_eq = existing.color == entry.color;
            let pbr_eq = (existing.roughness - entry.roughness).abs() <= 1e-4
                && (existing.metallic - entry.metallic).abs() <= 1e-4
                && (existing.emissive - entry.emissive).abs() <= 1e-4
                && (existing.transmission - entry.transmission).abs() <= 1e-4
                && (existing.ior - entry.ior).abs() <= 1e-4;
            (color_eq && pbr_eq).then_some(idx)
        })
    }

    /// Finds the lowest free `PaletteIndex` (`1..=255`) not currently occupied in this palette.
    pub fn first_free_index(&self) -> Option<PaletteIndex> {
        for raw in 1u8..=255 {
            if let Ok(idx) = PaletteIndex::new(raw) {
                if !self.entries.contains_key(&idx) {
                    return Some(idx);
                }
            }
        }
        None
    }

    /// Finds the closest existing palette slot by Euclidean RGBA distance (deterministic lowest-index tie break).
    pub fn find_nearest_entry(&self, color: Rgba8) -> Option<PaletteIndex> {
        self.entries
            .iter()
            .min_by_key(|(&idx, existing)| {
                let dr = i32::from(existing.color.r) - i32::from(color.r);
                let dg = i32::from(existing.color.g) - i32::from(color.g);
                let db = i32::from(existing.color.b) - i32::from(color.b);
                let da = i32::from(existing.color.a) - i32::from(color.a);
                let dist_sq = dr * dr + dg * dg + db * db + da * da;
                (dist_sq, idx.get())
            })
            .map(|(&idx, _)| idx)
    }

    /// Computes a deterministic non-destructive palette merge plan from `incoming` into `self`
    /// without mutating `self`.
    ///
    /// Returns `(remap, new_entries)` where:
    /// - `remap` maps each index in `used_indices` to an equivalent or newly allocated slot in `self`.
    /// - `new_entries` contains only the newly allocated `(slot, entry)` pairs to insert into `self`.
    pub fn plan_merge_from(
        &self,
        incoming: &Palette,
        used_indices: &BTreeSet<PaletteIndex>,
    ) -> (
        BTreeMap<PaletteIndex, PaletteIndex>,
        Vec<(PaletteIndex, PaletteEntry)>,
    ) {
        let mut simulated = self.clone();
        let mut remap = BTreeMap::new();
        let mut new_entries = Vec::new();
        let defaults = Palette::studio_default();

        for &src_idx in used_indices {
            let entry = incoming
                .get(src_idx)
                .cloned()
                .or_else(|| defaults.get(src_idx).cloned())
                .unwrap_or_else(|| {
                    PaletteEntry::matte(
                        format!("Imported #{}", src_idx.get()),
                        Rgba8::rgb(200, 200, 200),
                    )
                });

            if let Some(existing_idx) = simulated.find_matching_entry(&entry) {
                remap.insert(src_idx, existing_idx);
            } else if let Some(free_idx) = simulated.first_free_index() {
                simulated.set(free_idx, entry.clone());
                remap.insert(src_idx, free_idx);
                new_entries.push((free_idx, entry));
            } else if let Some(nearest_idx) = simulated.find_nearest_entry(entry.color) {
                remap.insert(src_idx, nearest_idx);
            } else {
                remap.insert(src_idx, PaletteIndex::DEFAULT_ACTIVE);
            }
        }

        (remap, new_entries)
    }
}

impl Default for Palette {
    fn default() -> Self {
        Self::studio_default()
    }
}
