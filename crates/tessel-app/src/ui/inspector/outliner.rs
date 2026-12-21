use std::collections::{BTreeMap, BTreeSet};

use egui::{CornerRadius, Frame, Margin, RichText, Stroke};
use tessel_core::{AppMode, Command, HistoryStack, NodeId, SceneState};

use crate::ui::icons::ToolIcon;
use crate::ui::theme::tokens;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct PendingOutlinerDelete {
    title: String,
    message: String,
    node_ids: Vec<NodeId>,
    clear_checked_groups: bool,
}

/// Per-project inline rename, tree collapse, and delete-confirmation state for the Scene Outliner
/// (owned by `StudioState` so it clears cleanly on project switch/load).
#[derive(Debug, Default)]
pub struct OutlinerRenameState {
    pub active: Option<(NodeId, String)>,
    pub request_focus: bool,
    pub collapsed_nodes: BTreeSet<NodeId>,
    pub checked_groups: BTreeSet<NodeId>,
    pub last_checked_group: Option<NodeId>,
    pub group_move_delta: [f32; 3],
    pub(super) pending_delete: Option<PendingOutlinerDelete>,
    pub(super) row_cache: OutlinerRowCache,
}

impl OutlinerRenameState {
    pub fn clear(&mut self) {
        self.clear_rename();
        self.collapsed_nodes.clear();
        self.checked_groups.clear();
        self.last_checked_group = None;
        self.group_move_delta = [0.0, 0.0, 0.0];
        self.pending_delete = None;
        self.row_cache.clear();
    }

    fn clear_rename(&mut self) {
        self.active = None;
        self.request_focus = false;
    }
}

#[derive(Debug, Default)]
pub(super) struct OutlinerRowCache {
    pub(super) key: Option<(u64, u64, u64)>,
    pub(super) rows: std::sync::Arc<Vec<OutlinerRow>>,
}

impl OutlinerRowCache {
    fn clear(&mut self) {
        self.key = None;
        self.rows = std::sync::Arc::default();
    }

    pub(super) fn get_or_build(
        &mut self,
        scene: &SceneState,
        collapsed: &BTreeSet<NodeId>,
    ) -> std::sync::Arc<Vec<OutlinerRow>> {
        let collapsed_hash = hash_collapsed_nodes(collapsed);
        let key = (scene.scene_uid(), scene.revision, collapsed_hash);
        if self.key != Some(key) {
            self.rows = std::sync::Arc::new(build_outliner_tree_rows(scene, collapsed));
            self.key = Some(key);
        }
        std::sync::Arc::clone(&self.rows)
    }
}

fn hash_collapsed_nodes(collapsed: &BTreeSet<NodeId>) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for id in collapsed {
        for byte in id.0.to_le_bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    hash
}

pub(super) fn rename_node_if_changed(
    scene: &mut SceneState,
    history: &mut HistoryStack,
    node_id: NodeId,
    draft: &str,
) -> bool {
    let trimmed = draft.trim();
    if trimmed.is_empty() {
        return false;
    }
    if scene.nodes.get(&node_id).is_some_and(|n| n.name == trimmed) {
        return false;
    }
    history
        .execute(
            scene,
            Command::RenameNode {
                node_id,
                name: trimmed.to_string(),
            },
        )
        .is_ok()
}

pub(super) const MAX_OUTLINER_DEPTH: usize = 16;
pub(super) const OUTLINER_SLOT_PX: f32 = 20.0;
pub(super) const MAX_OUTLINER_INDENT_PX: f32 = 120.0;
pub(super) const OUTLINER_SCROLL_RIGHT_PAD_PX: f32 = 14.0;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct OutlinerRow {
    pub(super) id: NodeId,
    pub(super) name: String,
    kind: tessel_core::NodeKind,
    visible: bool,
    pub(super) depth: usize,
    pub(super) has_children: bool,
    pub(super) collapsed: bool,
}

struct OutlinerTreeBuilder<'a> {
    scene: &'a SceneState,
    children_by_parent: BTreeMap<NodeId, Vec<NodeId>>,
    collapsed: &'a BTreeSet<NodeId>,
    visited: BTreeSet<NodeId>,
    rows: Vec<OutlinerRow>,
}

impl OutlinerTreeBuilder<'_> {
    fn visit(&mut self, node_id: NodeId, depth: usize, emit: bool) {
        if !self.visited.insert(node_id) {
            return;
        }
        let Some(node) = self.scene.nodes.get(&node_id) else {
            return;
        };
        let children = self
            .children_by_parent
            .get(&node_id)
            .cloned()
            .unwrap_or_default();
        let has_children = children.iter().any(|cid| !self.visited.contains(cid));
        let collapsed = has_children && self.collapsed.contains(&node_id);

        if emit {
            self.rows.push(OutlinerRow {
                id: node.id,
                name: node.name.clone(),
                kind: node.kind,
                visible: node.visible,
                depth,
                has_children,
                collapsed,
            });
        }

        if depth >= MAX_OUTLINER_DEPTH {
            return;
        }

        let emit_children = emit && !collapsed;
        for child_id in children {
            self.visit(child_id, depth + 1, emit_children);
        }
    }
}

pub(super) fn build_outliner_tree_rows(
    scene: &SceneState,
    collapsed: &BTreeSet<NodeId>,
) -> Vec<OutlinerRow> {
    let mut children_by_parent: BTreeMap<NodeId, Vec<NodeId>> = BTreeMap::new();
    let mut roots: Vec<NodeId> = Vec::new();

    for (&id, node) in &scene.nodes {
        match node.parent {
            Some(pid) if pid != id && scene.nodes.contains_key(&pid) => {
                children_by_parent.entry(pid).or_default().push(id);
            }
            _ => roots.push(id),
        }
    }

    let mut builder = OutlinerTreeBuilder {
        scene,
        children_by_parent,
        collapsed,
        visited: BTreeSet::new(),
        rows: Vec::with_capacity(scene.nodes.len()),
    };

    for root_id in roots {
        builder.visit(root_id, 0, true);
    }

    // Fallback pass: surface any remaining unvisited nodes (closed parent cycles or chains beyond
    // MAX_OUTLINER_DEPTH) safely at root depth without dropping any node.
    for &id in scene.nodes.keys() {
        if !builder.visited.contains(&id) {
            builder.visit(id, 0, true);
        }
    }

    builder.rows
}

fn is_node_or_descendant(scene: &SceneState, candidate_id: NodeId, node_id: NodeId) -> bool {
    let mut curr = Some(candidate_id);
    let mut visited = BTreeSet::new();
    for _ in 0..MAX_OUTLINER_DEPTH {
        let Some(id) = curr else {
            return false;
        };
        if id == node_id || !visited.insert(id) {
            return true;
        }
        curr = scene.nodes.get(&id).and_then(|n| n.parent);
    }
    curr.is_some()
}

pub(super) fn valid_parent_candidates(
    scene: &SceneState,
    node_id: NodeId,
) -> Vec<(NodeId, String)> {
    scene
        .nodes
        .iter()
        .filter(|(&cand_id, _)| !is_node_or_descendant(scene, cand_id, node_id))
        .map(|(&cand_id, node)| (cand_id, node.name.clone()))
        .collect()
}

fn outliner_text_button(ui: &mut egui::Ui, label: &str, tooltip: &str) -> bool {
    let btn = egui::Button::new(
        RichText::new(label)
            .size(11.0)
            .color(tokens::ON_SURFACE_VARIANT),
    )
    .min_size(egui::vec2(48.0, 20.0))
    .fill(egui::Color32::TRANSPARENT)
    .corner_radius(CornerRadius::same(3));
    ui.add(btn).on_hover_text(tooltip).clicked()
}

pub(super) fn create_outliner_group_command(scene: &SceneState) -> Command {
    let parent = scene.selected_node.filter(|id| {
        scene
            .nodes
            .get(id)
            .is_some_and(|n| n.kind == tessel_core::NodeKind::Group)
    });
    Command::CreateGroupNode {
        name: next_outliner_node_name(scene, "Group"),
        transform: tessel_core::Transform::default(),
        parent,
    }
}

pub(super) fn create_outliner_light_command(
    scene: &SceneState,
    kind: tessel_core::SceneLightKind,
) -> Command {
    let parent = scene.selected_node.filter(|id| {
        scene
            .nodes
            .get(id)
            .is_some_and(|n| n.kind == tessel_core::NodeKind::Group)
    });
    let (base_name, pos, aim_target) = match kind {
        tessel_core::SceneLightKind::Point => ("Point Light", glam::Vec3::new(1.5, 2.5, 1.5), None),
        tessel_core::SceneLightKind::Spot => (
            "Spot Light",
            glam::Vec3::new(0.0, 3.5, 2.5),
            Some(glam::Vec3::new(0.0, 0.5, 0.0)),
        ),
        tessel_core::SceneLightKind::Rim => (
            "Rim Light",
            glam::Vec3::new(-2.5, 2.0, -2.5),
            Some(glam::Vec3::new(0.0, 0.8, 0.0)),
        ),
    };
    let rotation = aim_target
        .and_then(|target| tessel_core::quat_from_light_direction(target - pos).ok())
        .unwrap_or(glam::Quat::IDENTITY);
    Command::AddLightNode {
        name: next_outliner_node_name(scene, base_name),
        light: tessel_core::SceneLight::default_for_kind(kind),
        transform: tessel_core::Transform {
            translation: pos,
            rotation,
            scale: glam::Vec3::ONE,
        },
        parent,
    }
}

pub(super) fn outliner_icon_button(
    ui: &mut egui::Ui,
    icon: ToolIcon,
    tooltip: &str,
    active: bool,
    danger: bool,
) -> bool {
    let ink = if danger {
        tokens::ERROR
    } else if active {
        tokens::PRIMARY
    } else {
        tokens::ON_SURFACE_VARIANT
    };
    let fill = if active {
        tokens::SURFACE_HIGHEST
    } else {
        egui::Color32::TRANSPARENT
    };
    let btn = egui::Button::new(RichText::new(icon.glyph()).size(13.0).color(ink))
        .min_size(egui::vec2(22.0, 20.0))
        .fill(fill)
        .corner_radius(CornerRadius::same(3));
    ui.add(btn).on_hover_text(tooltip).clicked()
}

fn next_outliner_node_name(scene: &SceneState, base: &str) -> String {
    if !scene.nodes.values().any(|n| n.name == base) {
        return base.to_string();
    }
    let mut idx = 2usize;
    loop {
        let candidate = format!("{base} {idx}");
        if !scene.nodes.values().any(|n| n.name == candidate) {
            return candidate;
        }
        idx = idx.saturating_add(1);
    }
}

fn next_rig_bone_name(rig: &tessel_core::CharacterRig, base: &str) -> String {
    let mut idx = rig.bones.len().saturating_add(1);
    loop {
        let candidate = format!("{base}_{idx}");
        if !rig.bones.iter().any(|b| b.name == candidate) {
            return candidate;
        }
        idx = idx.saturating_add(1);
    }
}

fn next_rig_socket_name(rig: &tessel_core::CharacterRig, base: &str) -> String {
    let mut idx = rig.sockets.len().saturating_add(1);
    loop {
        let candidate = format!("{base}_{idx}");
        if !rig.sockets.iter().any(|s| s.name == candidate) {
            return candidate;
        }
        idx = idx.saturating_add(1);
    }
}

pub(super) fn outliner_add_tooltip(scene: &SceneState) -> &'static str {
    match scene.active_mode {
        AppMode::Pixel => "Add Pixel Canvas",
        AppMode::Voxel => "Add Voxel Volume",
        AppMode::LowPoly => "Add Low-Poly Mesh",
        AppMode::Character => {
            if scene.character_rig.is_some() {
                "Add Child Bone to Active Rig"
            } else {
                "Apply Humanoid Rig (19 Bones)"
            }
        }
    }
}

pub(super) fn create_studio_outliner_node_command(
    scene: &SceneState,
    child_group_path: &tessel_core::GroupPath,
) -> Option<Command> {
    let tf = scene.render_refs.get(child_group_path)?.type_file;
    let inner = match tf {
        tessel_core::GroupTypeFile::Pixel => Command::CreatePixelCanvas {
            name: next_outliner_node_name(scene, "Sprite 32x32"),
            width: 32,
            height: 32,
        },
        tessel_core::GroupTypeFile::Voxel => Command::CreateVoxelVolume {
            name: next_outliner_node_name(scene, "Voxel Volume"),
        },
        tessel_core::GroupTypeFile::LowPoly
        | tessel_core::GroupTypeFile::LowMidPoly
        | tessel_core::GroupTypeFile::MidPoly
        | tessel_core::GroupTypeFile::MidHighPoly => Command::CreatePrimitiveMesh {
            name: next_outliner_node_name(scene, "Mesh"),
            kind: tessel_core::PrimitiveKind::Cube,
            size: 0.8,
            material: scene.active_color,
        },
    };
    Some(Command::CreateInStudioChildGroup {
        child_group_path: child_group_path.clone(),
        parent_node: None,
        command: Box::new(inner),
    })
}

pub(super) fn create_studio_outliner_light_command(
    scene: &SceneState,
    child_group_path: &tessel_core::GroupPath,
    kind: tessel_core::SceneLightKind,
) -> Option<Command> {
    let tf = scene.render_refs.get(child_group_path)?.type_file;
    if !tf.allows_node_kind(tessel_core::NodeKind::Light) {
        return None;
    }
    let inner = create_outliner_light_command(scene, kind);
    Some(Command::CreateInStudioChildGroup {
        child_group_path: child_group_path.clone(),
        parent_node: None,
        command: Box::new(inner),
    })
}

pub(super) fn create_outliner_node_command(scene: &SceneState) -> Command {
    match scene.active_mode {
        AppMode::Pixel => Command::CreatePixelCanvas {
            name: next_outliner_node_name(scene, "Sprite 32x32"),
            width: 32,
            height: 32,
        },
        AppMode::Voxel => Command::CreateVoxelVolume {
            name: next_outliner_node_name(scene, "Voxel Volume"),
        },
        AppMode::LowPoly => Command::CreatePrimitiveMesh {
            name: next_outliner_node_name(scene, "Mesh"),
            kind: tessel_core::PrimitiveKind::Cube,
            size: 0.8,
            material: scene.active_color,
        },
        AppMode::Character => {
            if let Some(rig) = scene.character_rig.as_ref() {
                let parent = scene
                    .selected_bone
                    .filter(|bid| rig.bone(*bid).is_some())
                    .or_else(|| rig.bones.first().map(|b| b.id));
                Command::AddBone {
                    name: next_rig_bone_name(rig, "Bone"),
                    parent,
                    position: glam::Vec3::new(0.0, 0.25, 0.0),
                }
            } else {
                Command::ApplyHumanoidRig
            }
        }
    }
}

pub(super) fn collect_group_subtree_ids(scene: &SceneState, roots: &[NodeId]) -> Vec<NodeId> {
    let mut children_by_parent: BTreeMap<NodeId, Vec<NodeId>> = BTreeMap::new();
    for (&id, node) in &scene.nodes {
        if let Some(pid) = node.parent {
            if pid != id && scene.nodes.contains_key(&pid) {
                children_by_parent.entry(pid).or_default().push(id);
            }
        }
    }
    let mut ordered = Vec::new();
    let mut visited = BTreeSet::new();
    let mut stack: Vec<(NodeId, usize)> = roots.iter().rev().map(|&id| (id, 0)).collect();
    while let Some((id, depth)) = stack.pop() {
        if !visited.insert(id) || !scene.nodes.contains_key(&id) {
            continue;
        }
        ordered.push(id);
        if depth < MAX_OUTLINER_DEPTH {
            if let Some(children) = children_by_parent.get(&id) {
                for &cid in children.iter().rev() {
                    if !visited.contains(&cid) {
                        stack.push((cid, depth + 1));
                    }
                }
            }
        }
    }
    ordered
}

pub(super) fn apply_group_checkbox_toggle(
    rows: &[OutlinerRow],
    outliner_rename: &mut OutlinerRenameState,
    clicked_id: NodeId,
    new_checked: bool,
    shift_held: bool,
) {
    if shift_held {
        if let Some(anchor_id) = outliner_rename.last_checked_group {
            if let (Some(a_idx), Some(b_idx)) = (
                rows.iter().position(|r| r.id == anchor_id),
                rows.iter().position(|r| r.id == clicked_id),
            ) {
                let (lo, hi) = if a_idx <= b_idx {
                    (a_idx, b_idx)
                } else {
                    (b_idx, a_idx)
                };
                for row in &rows[lo..=hi] {
                    if row.kind == tessel_core::NodeKind::Group {
                        if new_checked {
                            outliner_rename.checked_groups.insert(row.id);
                        } else {
                            outliner_rename.checked_groups.remove(&row.id);
                        }
                    }
                }
                outliner_rename.last_checked_group = Some(clicked_id);
                return;
            }
        }
    }
    if new_checked {
        outliner_rename.checked_groups.insert(clicked_id);
    } else {
        outliner_rename.checked_groups.remove(&clicked_id);
    }
    outliner_rename.last_checked_group = Some(clicked_id);
}

pub(super) fn top_most_checked_groups(
    scene: &SceneState,
    checked: &BTreeSet<NodeId>,
) -> Vec<NodeId> {
    checked
        .iter()
        .copied()
        .filter(|&id| {
            let mut curr = scene.nodes.get(&id).and_then(|n| n.parent);
            let mut visited = BTreeSet::new();
            for _ in 0..MAX_OUTLINER_DEPTH {
                let Some(pid) = curr else {
                    return true;
                };
                if !visited.insert(pid) {
                    return true;
                }
                if checked.contains(&pid) {
                    return false;
                }
                curr = scene.nodes.get(&pid).and_then(|n| n.parent);
            }
            true
        })
        .collect()
}

pub(super) fn outliner_row_label_and_tooltip(
    scene: &SceneState,
    row: &OutlinerRow,
    is_studio: bool,
) -> (String, String) {
    let group_path = scene.group_path_for_node(row.id);
    if is_studio {
        if row.kind == tessel_core::NodeKind::Group {
            if let Some(gp) = group_path {
                if gp.is_studio_main_group() {
                    return (
                        format!("{} [Main Group]", row.name),
                        format!("{} — Main Group ({})", row.name, gp.as_str()),
                    );
                }
                if gp.is_studio_direct_child_group() {
                    return (
                        format!("{} [Child Group]", row.name),
                        format!("{} — Child Group ({})", row.name, gp.as_str()),
                    );
                }
                return (
                    format!("{} [Group]", row.name),
                    format!("{} — Group ({})", row.name, gp.as_str()),
                );
            }
            return (
                format!("{} [Group]", row.name),
                format!("{} — Group", row.name),
            );
        }
        let label = if row.kind == tessel_core::NodeKind::Light {
            let kind_label = scene
                .scene_lights
                .get(&row.id)
                .map(|l| l.kind.label())
                .unwrap_or("Point");
            format!("{} ({kind_label} Light)", row.name)
        } else {
            format!("{} ({:?})", row.name, row.kind)
        };
        let tooltip = match group_path {
            Some(gp) => format!("{label} — {}", gp.as_str()),
            None => label.clone(),
        };
        return (label, tooltip);
    }

    let label = if row.kind == tessel_core::NodeKind::Light {
        let kind_label = scene
            .scene_lights
            .get(&row.id)
            .map(|l| l.kind.label())
            .unwrap_or("Point");
        format!("{} ({kind_label} Light)", row.name)
    } else {
        format!("{} ({:?})", row.name, row.kind)
    };
    (label.clone(), label)
}

fn show_checked_groups_bulk_bar(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    outliner_rename: &mut OutlinerRenameState,
) {
    let checked_ids: Vec<NodeId> = outliner_rename.checked_groups.iter().copied().collect();
    if checked_ids.is_empty() {
        return;
    }
    let top_groups = top_most_checked_groups(scene, &outliner_rename.checked_groups);
    let subtree_ids = collect_group_subtree_ids(scene, &top_groups);
    let any_visible = subtree_ids
        .iter()
        .any(|id| scene.nodes.get(id).is_some_and(|n| n.visible));

    Frame::NONE
        .fill(tokens::SURFACE_HIGH)
        .stroke(Stroke::new(1.0_f32, tokens::OUTLINE_VARIANT))
        .corner_radius(CornerRadius::same(4))
        .inner_margin(Margin::symmetric(6, 5))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new(format!("Checked Groups ({})", checked_ids.len()))
                        .strong()
                        .size(10.5)
                        .color(tokens::PRIMARY),
                );
                if outliner_text_button(ui, "Select", "Select first checked group") {
                    if let Some(&first_id) = top_groups.first().or_else(|| checked_ids.first()) {
                        crate::ui::exec_history(
                            ui.ctx(),
                            history,
                            scene,
                            Command::SelectNode(Some(first_id)),
                        );
                    }
                }
                let (vis_label, vis_tip) = if any_visible {
                    ("Hide", "Hide all checked groups and their objects")
                } else {
                    ("Show", "Show all checked groups and their objects")
                };
                if outliner_text_button(ui, vis_label, vis_tip) {
                    let cmds: Vec<Command> = subtree_ids
                        .iter()
                        .map(|&node_id| Command::SetNodeVisibility {
                            node_id,
                            visible: !any_visible,
                        })
                        .collect();
                    if !cmds.is_empty() {
                        crate::ui::exec_history(ui.ctx(), history, scene, Command::Transaction(cmds));
                    }
                }
                if outliner_text_button(
                    ui,
                    "Delete",
                    "Delete checked groups and all their children",
                ) && !subtree_ids.is_empty()
                {
                    outliner_rename.pending_delete = Some(PendingOutlinerDelete {
                        title: "Confirm Delete".to_string(),
                        message: format!(
                            "Are you sure you want to delete {} checked group(s) ({} total item(s))?",
                            checked_ids.len(),
                            subtree_ids.len()
                        ),
                        node_ids: subtree_ids.clone(),
                        clear_checked_groups: true,
                    });
                }
                if outliner_text_button(ui, "Clear", "Clear group checkboxes") {
                    outliner_rename.checked_groups.clear();
                    outliner_rename.last_checked_group = None;
                }
            });
            ui.add_space(3.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("Move Δ")
                        .size(10.0)
                        .color(tokens::ON_SURFACE_VARIANT),
                );
                for (idx, prefix) in [(0, "X "), (1, "Y "), (2, "Z ")] {
                    ui.add(
                        egui::DragValue::new(&mut outliner_rename.group_move_delta[idx])
                            .speed(0.1)
                            .fixed_decimals(2)
                            .prefix(prefix),
                    );
                }
                if outliner_text_button(
                    ui,
                    "Move",
                    "Translate checked groups atomically via Command::Transaction",
                ) {
                    let delta = glam::Vec3::from_array(outliner_rename.group_move_delta);
                    if delta.length_squared() > 0.0 {
                        let cmds: Vec<Command> = top_groups
                            .iter()
                            .filter_map(|&node_id| {
                                scene.nodes.get(&node_id).map(|n| {
                                    let mut tx = n.transform;
                                    tx.translation += delta;
                                    Command::SetNodeTransform {
                                        node_id,
                                        transform: tx,
                                    }
                                })
                            })
                            .collect();
                        if !cmds.is_empty() {
                            crate::ui::exec_history(
                                ui.ctx(),
                                history,
                                scene,
                                Command::Transaction(cmds),
                            );
                        }
                    }
                }
            });
        });
    ui.add_space(4.0);
}

pub(super) fn show_outliner_section(
    ui: &mut egui::Ui,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    outliner_rename: &mut OutlinerRenameState,
) {
    let is_studio_workspace =
        crate::ui::active_tab_is_studio_workspace(ui.ctx()) || scene.is_studio_workspace();
    outliner_rename
        .collapsed_nodes
        .retain(|id| scene.nodes.contains_key(id));
    outliner_rename.checked_groups.retain(|id| {
        scene
            .nodes
            .get(id)
            .is_some_and(|n| n.kind == tessel_core::NodeKind::Group)
    });
    if outliner_rename.last_checked_group.is_some_and(|id| {
        !scene
            .nodes
            .get(&id)
            .is_some_and(|n| n.kind == tessel_core::NodeKind::Group)
    }) {
        outliner_rename.last_checked_group = None;
    }

    // Drop stale rename or delete-confirmation state if target nodes were deleted externally.
    if outliner_rename
        .active
        .as_ref()
        .is_some_and(|(rid, _)| !scene.nodes.contains_key(rid))
    {
        outliner_rename.clear_rename();
    }
    if outliner_rename
        .pending_delete
        .as_ref()
        .is_some_and(|pd| !pd.node_ids.iter().any(|nid| scene.nodes.contains_key(nid)))
    {
        outliner_rename.pending_delete = None;
    }

    let header_width = ui.available_width().max(96.0);
    let add_tooltip = outliner_add_tooltip(scene);
    let active_studio_child = is_studio_workspace
        .then(|| {
            scene
                .selected_node
                .and_then(|nid| tessel_core::resolve_studio_child_group_for_node(scene, nid))
        })
        .flatten();
    let active_studio_main = is_studio_workspace
        .then(|| crate::ui::studio_panel::resolve_active_studio_main_group(ui.ctx(), scene))
        .flatten();

    ui.allocate_ui_with_layout(
        egui::vec2(header_width, 22.0),
        egui::Layout::right_to_left(egui::Align::Center),
        |ui| {
            if is_studio_workspace {
                let can_add_obj = active_studio_child.is_some();
                let obj_tip = match &active_studio_child {
                    Some(cgp) => format!("Add object inside Child Group '{}'", cgp.as_str()),
                    None => "Select a Child Group first (Main Group -> Child Group -> Object)"
                        .to_string(),
                };
                ui.add_enabled_ui(can_add_obj, |ui| {
                    if outliner_icon_button(ui, ToolIcon::Add, &obj_tip, false, false) {
                        if let Some(ref cgp) = active_studio_child {
                            if let Some(add_cmd) = create_studio_outliner_node_command(scene, cgp) {
                                crate::ui::exec_history(ui.ctx(), history, scene, add_cmd);
                            }
                        }
                    }
                });
                let at_light_cap = scene.scene_lights.len() >= tessel_core::MAX_SCENE_LIGHT_NODES;
                let light_allowed = active_studio_child.as_ref().is_some_and(|cgp| {
                    scene
                        .render_refs
                        .get(cgp)
                        .is_some_and(|e| e.type_file.allows_node_kind(tessel_core::NodeKind::Light))
                });
                let light_tip = if at_light_cap {
                    "Light limit (64) reached"
                } else if light_allowed {
                    "Add Point Light inside selected Child Group"
                } else {
                    "Select a non-Pixel Child Group to add a Point Light"
                };
                ui.add_enabled_ui(!at_light_cap && light_allowed, |ui| {
                    if outliner_text_button(ui, "+ Light", light_tip) {
                        if let Some(ref cgp) = active_studio_child {
                            if let Some(light_cmd) = create_studio_outliner_light_command(
                                scene,
                                cgp,
                                tessel_core::SceneLightKind::Point,
                            ) {
                                crate::ui::exec_history(ui.ctx(), history, scene, light_cmd);
                            }
                        }
                    }
                });
                let child_tip = if active_studio_main.is_some() {
                    "Add Child Group under selected Main Group"
                } else {
                    "Create or select a Main Group first"
                };
                ui.add_enabled_ui(active_studio_main.is_some(), |ui| {
                    if outliner_text_button(ui, "+ Child", child_tip) {
                        if let Some(ref mgp) = active_studio_main {
                            crate::ui::studio_panel::create_studio_group(
                                ui.ctx(),
                                scene,
                                history,
                                Some(mgp),
                            );
                        }
                    }
                });
                if outliner_text_button(ui, "+ Main", "Add Main Group (group-scenes/<name>)") {
                    crate::ui::studio_panel::create_studio_group(ui.ctx(), scene, history, None);
                }
            } else {
                if outliner_icon_button(ui, ToolIcon::Add, add_tooltip, false, false) {
                    let add_cmd = create_outliner_node_command(scene);
                    crate::ui::exec_history(ui.ctx(), history, scene, add_cmd);
                }
                if scene.active_mode == AppMode::Character {
                    if let Some(rig) = scene.character_rig.as_ref() {
                        if let Some(bone_id) = scene
                            .selected_bone
                            .filter(|bid| rig.bone(*bid).is_some())
                            .or_else(|| rig.bones.first().map(|b| b.id))
                        {
                            if outliner_text_button(
                                ui,
                                "+ Socket",
                                "Add Rig Socket on selected bone",
                            ) {
                                let sock_name = next_rig_socket_name(rig, "Socket");
                                crate::ui::exec_history(
                                    ui.ctx(),
                                    history,
                                    scene,
                                    Command::UpsertRigSocket {
                                        socket: tessel_core::RigSocket {
                                            name: sock_name,
                                            bone_id,
                                            local_offset: tessel_core::Transform::default(),
                                        },
                                    },
                                );
                            }
                        }
                    }
                }
                if scene.active_mode != AppMode::Pixel {
                    let at_light_cap =
                        scene.scene_lights.len() >= tessel_core::MAX_SCENE_LIGHT_NODES;
                    let tip = if at_light_cap {
                        "Light limit (64) reached"
                    } else {
                        "Add Point Light"
                    };
                    ui.add_enabled_ui(!at_light_cap, |ui| {
                        if outliner_text_button(ui, "+ Light", tip) {
                            let light_cmd = create_outliner_light_command(
                                scene,
                                tessel_core::SceneLightKind::Point,
                            );
                            crate::ui::exec_history(ui.ctx(), history, scene, light_cmd);
                        }
                    });
                }
                if scene.active_mode != AppMode::Pixel
                    && outliner_text_button(ui, "+ Group", "Add Group")
                {
                    let group_cmd = create_outliner_group_command(scene);
                    crate::ui::exec_history(ui.ctx(), history, scene, group_cmd);
                }
            }
            let title_width = ui.available_width().max(24.0);
            ui.allocate_ui_with_layout(
                egui::vec2(title_width, 22.0),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.label(
                        RichText::new("Scene Outliner")
                            .strong()
                            .size(13.0)
                            .color(tokens::ON_SURFACE),
                    );
                },
            );
        },
    );
    ui.add_space(4.0);

    ui.label(
        RichText::new(if is_studio_workspace {
            "TesselStudio · Main Group → Child Group → Object"
        } else {
            "Tessel · Group → Item / Ungrouped"
        })
        .size(10.0)
        .color(tokens::ON_SURFACE_VARIANT),
    );
    ui.add_space(3.0);

    show_checked_groups_bulk_bar(ui, scene, history, outliner_rename);

    if !crate::ui::active_tab_is_virtual_studio(ui.ctx()) {
        let sel_node = scene
            .selected_node
            .filter(|id| scene.nodes.contains_key(id));
        let target_label = sel_node
            .and_then(|nid| {
                scene
                    .group_path_for_node(nid)
                    .map(|gp| gp.to_string())
                    .or_else(|| scene.nodes.get(&nid).map(|n| n.name.clone()))
            })
            .unwrap_or_else(|| "Select a node".into());
        ui.horizontal(|ui| {
            let can_isolate = sel_node.is_some() && !scene.is_view_renderer_locked();
            let btn = egui::Button::new(
                RichText::new("Edit in Virtual Studio")
                    .strong()
                    .size(10.5)
                    .color(if can_isolate {
                        tokens::ON_PRIMARY
                    } else {
                        tokens::ON_SURFACE_VARIANT
                    }),
            )
            .fill(if can_isolate {
                tokens::PRIMARY_CONTAINER
            } else {
                tokens::SURFACE_HIGH
            })
            .corner_radius(CornerRadius::same(4));
            if ui
                .add_enabled(can_isolate, btn)
                .on_hover_text(format!(
                    "Isolate '{target_label}' in a 3-stage Virtual Studio tab (Modeling -> Color -> Texturing)"
                ))
                .clicked()
            {
                if let Some(nid) = sel_node {
                    crate::ui::request_open_virtual_studio(ui.ctx(), nid);
                }
            }
        });
        ui.add_space(4.0);
    }

    if scene.nodes.is_empty() {
        outliner_rename.clear();
        ui.label(
            RichText::new("Scene is empty.")
                .size(11.5)
                .color(tokens::ON_SURFACE_VARIANT),
        );
        return;
    }

    let rows = outliner_rename
        .row_cache
        .get_or_build(scene, &outliner_rename.collapsed_nodes);
    let has_any_expandable = rows.iter().any(|r| r.has_children);
    egui::ScrollArea::vertical()
        .id_salt("outliner_tree_scroll")
        .max_height(280.0)
        .auto_shrink([false, true])
        .show_rows(ui, 28.0, rows.len(), |ui, row_range| {
            for row in &rows[row_range] {
                let id = row.id;
                let selected = scene.selected_node == Some(id);
                let is_renaming = outliner_rename
                    .active
                    .as_ref()
                    .is_some_and(|(rid, _)| *rid == id);
                // Reserve right clearance so the vertical scrollbar never overlaps action icons or Save.
                let row_width = (ui.available_width() - OUTLINER_SCROLL_RIGHT_PAD_PX).max(96.0);
                ui.push_id(id, |ui| {
                    if is_renaming {
                        ui.allocate_ui_with_layout(
                            egui::vec2(row_width, 28.0),
                            egui::Layout::left_to_right(egui::Align::Center),
                            |ui| {
                                Frame::NONE
                                    .fill(tokens::SURFACE)
                                    .stroke(Stroke::new(1.0_f32, tokens::PRIMARY))
                                    .corner_radius(CornerRadius::same(4))
                                    .inner_margin(Margin {
                                        left: 6,
                                        right: 4,
                                        top: 3,
                                        bottom: 3,
                                    })
                                    .show(ui, |ui| {
                                        let inner_w = (row_width - 12.0).max(48.0);
                                        ui.allocate_ui_with_layout(
                                            egui::vec2(inner_w, 18.0),
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                ui.spacing_mut().item_spacing.x = 4.0;
                                                ui.spacing_mut().button_padding =
                                                    egui::vec2(3.0, 1.0);
                                                let mut commit_rename = false;
                                                let save_btn = egui::Button::new(
                                                    RichText::new(ToolIcon::Save.glyph())
                                                        .size(11.5)
                                                        .color(tokens::ON_PRIMARY),
                                                )
                                                .min_size(egui::vec2(18.0, 16.0))
                                                .fill(tokens::PRIMARY_CONTAINER)
                                                .corner_radius(CornerRadius::same(3));
                                                if ui
                                                    .add(save_btn)
                                                    .on_hover_text(
                                                        "Save node name (Enter) · Esc to cancel",
                                                    )
                                                    .clicked()
                                                {
                                                    commit_rename = true;
                                                }
                                                if let Some((_, ref mut draft)) =
                                                    outliner_rename.active
                                                {
                                                    let edit_width = ui.available_width().max(24.0);
                                                    let resp = ui.add(
                                                        egui::TextEdit::singleline(draft)
                                                            .frame(false)
                                                            .desired_width(edit_width)
                                                            .hint_text("Node name"),
                                                    );
                                                    if outliner_rename.request_focus {
                                                        resp.request_focus();
                                                        outliner_rename.request_focus = false;
                                                    }
                                                    let enter = ui.input(|i| {
                                                        i.key_pressed(egui::Key::Enter)
                                                    }) && (resp.has_focus()
                                                        || resp.lost_focus());
                                                    let escape = ui.input(|i| {
                                                        i.key_pressed(egui::Key::Escape)
                                                    });
                                                    if escape {
                                                        outliner_rename.clear_rename();
                                                    } else if commit_rename || enter {
                                                        let committed = draft.clone();
                                                        rename_node_if_changed(
                                                            scene, history, id, &committed,
                                                        );
                                                        outliner_rename.clear_rename();
                                                    }
                                                }
                                            },
                                        );
                                    });
                            },
                        );
                        return;
                    }
                    ui.allocate_ui_with_layout(
                        egui::vec2(row_width, 28.0),
                        egui::Layout::right_to_left(egui::Align::Center),
                        |ui| {
                            ui.spacing_mut().item_spacing.x = 2.0;
                            // Allocate compact right-aligned action buttons first inside a fixed 28px row
                            // so long node names never overlap icons and vertical padding stays tight.
                            let is_studio_group_anchor = is_studio_workspace
                                && (tessel_core::is_node_studio_main_group_root(scene, id)
                                    .is_some()
                                    || tessel_core::is_node_studio_child_group_root(scene, id)
                                        .is_some());
                            if outliner_icon_button(ui, ToolIcon::Close, "Delete node", false, true)
                            {
                                let subtree = if is_studio_group_anchor {
                                    collect_group_subtree_ids(scene, &[id])
                                } else {
                                    vec![id]
                                };
                                let child_count = subtree.len().saturating_sub(1);
                                let message = if child_count > 0 {
                                    format!(
                                        "Are you sure you want to delete '{}' and its {} child item(s)?",
                                        row.name, child_count
                                    )
                                } else {
                                    format!("Are you sure you want to delete '{}'?", row.name)
                                };
                                outliner_rename.pending_delete = Some(PendingOutlinerDelete {
                                    title: "Confirm Delete".to_string(),
                                    message,
                                    node_ids: subtree,
                                    clear_checked_groups: false,
                                });
                            }
                            let (vis_icon, vis_tip) = if row.visible {
                                (ToolIcon::EyeOpen, "Hide node")
                            } else {
                                (ToolIcon::EyeClosed, "Show node")
                            };
                            if outliner_icon_button(ui, vis_icon, vis_tip, !row.visible, false) {
                                crate::ui::exec_history(
                                    ui.ctx(),
                                    history,
                                    scene,
                                    Command::SetNodeVisibility {
                                        node_id: id,
                                        visible: !row.visible,
                                    },
                                );
                            }

                            ui.add_space(4.0);
                            let text_width = ui.available_width().max(24.0);
                            ui.allocate_ui_with_layout(
                                egui::vec2(text_width, 22.0),
                                egui::Layout::left_to_right(egui::Align::Center),
                                |ui| {
                                    ui.set_max_width(text_width);
                                    // Zero inter-slot spacing + compact label padding keeps every
                                    // toggle, checkbox, and text column snapped to an exact 20px grid:
                                    // MainGroup:  [-] [ ] Text
                                    // ChildGroup:     [-] [ ] Text
                                    // Object:             |   Text
                                    ui.spacing_mut().item_spacing.x = 0.0;
                                    ui.spacing_mut().button_padding = egui::vec2(4.0, 2.0);
                                    let strip_rect = ui.max_rect();
                                    let guide_steps = (row.depth)
                                        .min((MAX_OUTLINER_INDENT_PX / OUTLINER_SLOT_PX) as usize);
                                    let indent = guide_steps as f32 * OUTLINER_SLOT_PX;
                                    if indent > 0.0 {
                                        let _ = ui.allocate_exact_size(
                                            egui::vec2(indent, 20.0),
                                            egui::Sense::hover(),
                                        );
                                        if has_any_expandable {
                                            let guide_color =
                                                tokens::OUTLINE_VARIANT.gamma_multiply(0.55);
                                            for d in 0..guide_steps {
                                                let gx = strip_rect.min.x
                                                    + d as f32 * OUTLINER_SLOT_PX
                                                    + OUTLINER_SLOT_PX * 0.5;
                                                ui.painter().line_segment(
                                                    [
                                                        egui::pos2(gx, strip_rect.min.y - 1.0),
                                                        egui::pos2(gx, strip_rect.max.y + 1.0),
                                                    ],
                                                    egui::Stroke::new(1.0_f32, guide_color),
                                                );
                                            }
                                        }
                                    }
                                    if has_any_expandable {
                                        let (toggle_rect, _) = ui.allocate_exact_size(
                                            egui::vec2(OUTLINER_SLOT_PX, 20.0),
                                            egui::Sense::hover(),
                                        );
                                        if row.has_children {
                                            let (icon, tip) = if row.collapsed {
                                                (ToolIcon::Add, "Expand children")
                                            } else {
                                                (ToolIcon::Remove, "Collapse children")
                                            };
                                            let toggle_btn = egui::Button::new(
                                                RichText::new(icon.glyph())
                                                    .size(11.0)
                                                    .color(tokens::ON_SURFACE_VARIANT),
                                            )
                                            .frame(false)
                                            .min_size(egui::vec2(OUTLINER_SLOT_PX, 18.0));
                                            if ui
                                                .put(toggle_rect, toggle_btn)
                                                .on_hover_text(tip)
                                                .clicked()
                                            {
                                                if row.collapsed {
                                                    outliner_rename.collapsed_nodes.remove(&id);
                                                } else {
                                                    outliner_rename.collapsed_nodes.insert(id);
                                                }
                                            }
                                        }
                                    }
                                    if row.kind == tessel_core::NodeKind::Group {
                                        let (cb_rect, _) = ui.allocate_exact_size(
                                            egui::vec2(OUTLINER_SLOT_PX, 20.0),
                                            egui::Sense::hover(),
                                        );
                                        let mut is_checked =
                                            outliner_rename.checked_groups.contains(&id);
                                        let cb_resp = ui
                                            .put(
                                                cb_rect,
                                                egui::Checkbox::without_text(&mut is_checked),
                                            )
                                            .on_hover_text(
                                                "Check group for bulk Select / Move / Hide / Delete (Shift+Click for range)",
                                            );
                                        if cb_resp.changed() {
                                            let shift_held = ui.ctx().input(|i| i.modifiers.shift);
                                            apply_group_checkbox_toggle(
                                                &rows,
                                                outliner_rename,
                                                id,
                                                is_checked,
                                                shift_held,
                                            );
                                        }
                                    }
                                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Truncate);
                                    let (label_text, tooltip_text) = outliner_row_label_and_tooltip(
                                        scene,
                                        row,
                                        is_studio_workspace,
                                    );
                                    let text = if row.visible {
                                        RichText::new(&label_text)
                                    } else {
                                        RichText::new(&label_text)
                                            .color(tokens::ON_SURFACE_VARIANT)
                                    };
                                    let resp = ui
                                        .selectable_label(selected, text)
                                        .on_hover_text(format!(
                                            "{tooltip_text}
Double-click to rename"
                                        ));
                                    if resp.double_clicked() {
                                        if let Some((prev_id, prev_draft)) =
                                            outliner_rename.active.take()
                                        {
                                            rename_node_if_changed(
                                                scene,
                                                history,
                                                prev_id,
                                                &prev_draft,
                                            );
                                        }
                                        outliner_rename.active = Some((id, row.name.clone()));
                                        outliner_rename.request_focus = true;
                                    } else if resp.clicked() && !selected {
                                        crate::ui::exec_history(
                                            ui.ctx(),
                                            history,
                                            scene,
                                            Command::SelectNode(Some(id)),
                                        );
                                    }
                                },
                            );
                        },
                    );
                });
            }
        });

    show_outliner_delete_confirm_modal(ui.ctx(), scene, history, outliner_rename);
}

pub(super) fn show_outliner_delete_confirm_modal(
    ctx: &egui::Context,
    scene: &mut SceneState,
    history: &mut HistoryStack,
    outliner_rename: &mut OutlinerRenameState,
) {
    let Some(pending) = outliner_rename.pending_delete.clone() else {
        return;
    };

    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        outliner_rename.pending_delete = None;
        return;
    }

    let mut confirm = false;
    let mut cancel = false;
    let mut open = true;

    egui::Window::new(&pending.title)
        .id(egui::Id::new("outliner_delete_confirm_modal"))
        .open(&mut open)
        .collapsible(false)
        .auto_sized()
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .order(egui::Order::Foreground)
        .show(ctx, |ui| {
            ui.set_width(320.0);
            ui.label(
                RichText::new(&pending.message)
                    .size(12.0)
                    .color(tokens::ON_SURFACE),
            );
            ui.add_space(4.0);
            ui.label(
                RichText::new("This action can be undone with Ctrl+Z.")
                    .size(10.5)
                    .color(tokens::ON_SURFACE_VARIANT),
            );
            ui.add_space(8.0);
            ui.separator();
            ui.add_space(6.0);
            ui.allocate_ui_with_layout(
                egui::vec2(320.0, 26.0),
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    let del_btn = egui::Button::new(
                        RichText::new("Confirm Delete")
                            .strong()
                            .size(11.5)
                            .color(tokens::SURFACE),
                    )
                    .fill(tokens::ERROR)
                    .corner_radius(CornerRadius::same(4));
                    if ui.add(del_btn).clicked() {
                        confirm = true;
                    }
                    let cancel_btn = egui::Button::new(
                        RichText::new("Cancel").size(11.5).color(tokens::ON_SURFACE),
                    )
                    .fill(tokens::SURFACE_HIGH)
                    .corner_radius(CornerRadius::same(4));
                    if ui.add(cancel_btn).clicked() {
                        cancel = true;
                    }
                },
            );
        });

    if confirm {
        let live_ids: Vec<NodeId> = pending
            .node_ids
            .into_iter()
            .filter(|nid| scene.nodes.contains_key(nid))
            .collect();
        if let Some((rid, _)) = &outliner_rename.active {
            if live_ids.contains(rid) {
                outliner_rename.clear_rename();
            }
        }
        if !live_ids.is_empty() {
            let cmd = if live_ids.len() == 1 {
                Command::DeleteNode(live_ids[0])
            } else {
                Command::Transaction(
                    live_ids
                        .into_iter()
                        .rev()
                        .map(Command::DeleteNode)
                        .collect(),
                )
            };
            crate::ui::exec_history(ctx, history, scene, cmd);
        }
        if pending.clear_checked_groups {
            outliner_rename.checked_groups.clear();
            outliner_rename.last_checked_group = None;
        }
        outliner_rename.pending_delete = None;
    } else if cancel || !open {
        outliner_rename.pending_delete = None;
    }
}
