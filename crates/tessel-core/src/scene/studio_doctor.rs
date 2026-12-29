//! Pure domain diagnostics and auto-repair for `.tesselstudio` scenes (`TS2`, Issue #23).
//!
//! Single Responsibility:
//! - `diagnose_studio_scene`: non-destructive, exhaustive audit of studio hierarchy, `render_refs`,
//!   `type_file` compatibility, sibling uniqueness, `locked_nodes` hygiene, and external links.
//! - `repair_studio_scene`: deterministic, data-preserving recovery that salvages orphaned,
//!   misplaced, or `type_file`-mismatched nodes into `group-scenes/_recovered/orphans*`, reconciles
//!   dangling `RenderRefEntry` pointers, and deduplicates colliding sibling names so the resulting
//!   scene strictly passes [`validate_studio_hierarchy`] and [`validate_studio_unique_sibling_names`].

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::error::CoreError;
use crate::scene::{
    allocate_unique_sibling_name, collect_node_subtree_ids, is_ancestor_or_self,
    next_unique_studio_group_path, validate_studio_hierarchy, validate_studio_unique_sibling_names,
    GroupPath, GroupTypeFile, NodeId, NodeKind, RenderRefEntry, SceneNode, SceneState, Transform,
    MAX_NODE_HIERARCHY_DEPTH,
};

/// Severity classification for a [`StudioDoctorIssue`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StudioDoctorSeverity {
    Error,
    Warning,
}

/// Machine-readable issue category emitted by `studio_doctor` (`TS2`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StudioDoctorIssueKind {
    OrphanedRootNode,
    NodeDirectlyUnderMainGroup,
    UngroupedNode,
    DanglingRenderRefRoot,
    DanglingRenderRefMember,
    RenderRefKeyMismatch,
    InvalidGroupDepth,
    MissingParentMainGroup,
    GroupTypeMismatch,
    DuplicateSiblingName,
    MissingExternalLink,
    CorruptBundleFile,
    ManifestDrift,
}

/// Single diagnostic finding produced by `studio_doctor`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StudioDoctorIssue {
    pub severity: StudioDoctorSeverity,
    pub kind: StudioDoctorIssueKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node_id: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    pub message: String,
    pub repairable: bool,
}

/// Audit record describing one concrete deterministic repair applied by `studio_doctor(repair=true)`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StudioDoctorRepair {
    pub kind: StudioDoctorIssueKind,
    pub target: String,
    pub detail: String,
}

/// Structured report returned by `diagnose_studio_scene`, `repair_studio_scene`, and on-disk bundle doctor.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct StudioDoctorReport {
    pub healthy: bool,
    pub studio_workspace: bool,
    pub issue_count: usize,
    pub error_count: usize,
    pub warning_count: usize,
    pub repaired_count: usize,
    #[serde(default)]
    pub issues: Vec<StudioDoctorIssue>,
    #[serde(default)]
    pub repairs: Vec<StudioDoctorRepair>,
}

impl StudioDoctorReport {
    pub fn new(studio_workspace: bool) -> Self {
        Self {
            healthy: true,
            studio_workspace,
            issue_count: 0,
            error_count: 0,
            warning_count: 0,
            repaired_count: 0,
            issues: Vec::new(),
            repairs: Vec::new(),
        }
    }

    pub fn push_issue(&mut self, issue: StudioDoctorIssue) {
        self.issues.push(issue);
        self.recompute_counts();
    }

    pub fn push_repair(&mut self, repair: StudioDoctorRepair) {
        self.repairs.push(repair);
        self.recompute_counts();
    }

    pub fn recompute_counts(&mut self) {
        self.issue_count = self.issues.len();
        self.error_count = self
            .issues
            .iter()
            .filter(|i| i.severity == StudioDoctorSeverity::Error)
            .count();
        self.warning_count = self
            .issues
            .iter()
            .filter(|i| i.severity == StudioDoctorSeverity::Warning)
            .count();
        self.repaired_count = self.repairs.len();
        self.healthy = self.error_count == 0;
    }
}

fn is_safe_relative_external_path(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() || raw.contains('\0') {
        return false;
    }
    if trimmed.starts_with('/') || trimmed.starts_with('\\') {
        return false;
    }
    let bytes = trimmed.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return false;
    }
    !trimmed.split(['/', '\\']).any(|seg| seg == "..")
}

/// Exhaustively diagnoses a `SceneState` without mutating it (`TS2`).
pub fn diagnose_studio_scene(scene: &SceneState) -> StudioDoctorReport {
    let is_studio =
        scene.studio_workspace || scene.render_refs.keys().any(GroupPath::is_studio_group);
    let mut report = StudioDoctorReport::new(is_studio);

    // Dangling `locked_nodes` referencing deleted nodes.
    for &lid in &scene.locked_nodes {
        if !scene.nodes.contains_key(&lid) {
            report.push_issue(StudioDoctorIssue {
                severity: StudioDoctorSeverity::Warning,
                kind: StudioDoctorIssueKind::DanglingRenderRefMember,
                group_path: None,
                node_id: Some(lid.0),
                path: None,
                message: format!("locked_nodes contains missing node id {}", lid.0),
                repairable: true,
            });
        }
    }

    // Reference image plane path sanity check.
    for plane in &scene.reference_planes {
        if !is_safe_relative_external_path(&plane.path) {
            report.push_issue(StudioDoctorIssue {
                severity: StudioDoctorSeverity::Warning,
                kind: StudioDoctorIssueKind::MissingExternalLink,
                group_path: None,
                node_id: None,
                path: Some(plane.path.clone()),
                message: format!(
                    "reference plane '{}' has an empty or unsafe path '{}'",
                    plane.name, plane.path
                ),
                repairable: false,
            });
        }
    }

    if !is_studio {
        // Standalone `.tessel` hygiene checks (dangling members, duplicate sibling names).
        for (gp, entry) in &scene.render_refs {
            if &entry.group_path != gp {
                report.push_issue(StudioDoctorIssue {
                    severity: StudioDoctorSeverity::Error,
                    kind: StudioDoctorIssueKind::RenderRefKeyMismatch,
                    group_path: Some(gp.to_string()),
                    node_id: None,
                    path: None,
                    message: format!(
                        "render_ref key '{}' disagrees with entry.group_path '{}'",
                        gp.as_str(),
                        entry.group_path.as_str()
                    ),
                    repairable: true,
                });
            }
            for &mid in &entry.member_node_ids {
                if !scene.nodes.contains_key(&mid) {
                    report.push_issue(StudioDoctorIssue {
                        severity: StudioDoctorSeverity::Warning,
                        kind: StudioDoctorIssueKind::DanglingRenderRefMember,
                        group_path: Some(gp.to_string()),
                        node_id: Some(mid.0),
                        path: None,
                        message: format!(
                            "group '{}' member_node_ids references missing node {}",
                            gp.as_str(),
                            mid.0
                        ),
                        repairable: true,
                    });
                }
            }
        }
        diagnose_duplicate_sibling_names(scene, StudioDoctorSeverity::Warning, &mut report);
        return report;
    }

    // Strict `.tesselstudio` diagnostics.
    let mut main_roots: BTreeMap<GroupPath, NodeId> = BTreeMap::new();
    let mut child_roots: BTreeMap<GroupPath, (NodeId, GroupPath, GroupTypeFile)> = BTreeMap::new();
    let mut seen_root_ids: BTreeMap<NodeId, GroupPath> = BTreeMap::new();
    let mut seen_member_owners: BTreeMap<NodeId, GroupPath> = BTreeMap::new();

    for (gp, entry) in &scene.render_refs {
        if &entry.group_path != gp {
            report.push_issue(StudioDoctorIssue {
                severity: StudioDoctorSeverity::Error,
                kind: StudioDoctorIssueKind::RenderRefKeyMismatch,
                group_path: Some(gp.to_string()),
                node_id: None,
                path: None,
                message: format!(
                    "render_ref key '{}' does not match entry.group_path '{}'",
                    gp.as_str(),
                    entry.group_path.as_str()
                ),
                repairable: true,
            });
        }

        if !gp.is_studio_main_group() && !gp.is_studio_direct_child_group() {
            report.push_issue(StudioDoctorIssue {
                severity: StudioDoctorSeverity::Error,
                kind: StudioDoctorIssueKind::InvalidGroupDepth,
                group_path: Some(gp.to_string()),
                node_id: entry.root_node_id.map(|id| id.0),
                path: None,
                message: format!(
                    "group path '{}' violates 3-level TesselStudio hierarchy (expected 'group-scenes/<main>' or 'group-scenes/<main>/<child>')",
                    gp.as_str()
                ),
                repairable: true,
            });
            continue;
        }

        let Some(root_id) = entry.root_node_id else {
            report.push_issue(StudioDoctorIssue {
                severity: StudioDoctorSeverity::Error,
                kind: StudioDoctorIssueKind::DanglingRenderRefRoot,
                group_path: Some(gp.to_string()),
                node_id: None,
                path: None,
                message: format!("studio group '{}' is missing its root_node_id", gp.as_str()),
                repairable: true,
            });
            continue;
        };
        let Some(root_node) = scene.nodes.get(&root_id) else {
            report.push_issue(StudioDoctorIssue {
                severity: StudioDoctorSeverity::Error,
                kind: StudioDoctorIssueKind::DanglingRenderRefRoot,
                group_path: Some(gp.to_string()),
                node_id: Some(root_id.0),
                path: None,
                message: format!(
                    "studio group '{}' references missing root_node_id {}",
                    gp.as_str(),
                    root_id.0
                ),
                repairable: true,
            });
            continue;
        };
        if root_node.kind != NodeKind::Group {
            report.push_issue(StudioDoctorIssue {
                severity: StudioDoctorSeverity::Error,
                kind: StudioDoctorIssueKind::DanglingRenderRefRoot,
                group_path: Some(gp.to_string()),
                node_id: Some(root_id.0),
                path: None,
                message: format!(
                    "studio group '{}' root node {} ('{}') must be NodeKind::Group, got {:?}",
                    gp.as_str(),
                    root_id.0,
                    root_node.name,
                    root_node.kind
                ),
                repairable: true,
            });
            continue;
        }
        if let Some(prev_gp) = seen_root_ids.insert(root_id, gp.clone()) {
            report.push_issue(StudioDoctorIssue {
                severity: StudioDoctorSeverity::Error,
                kind: StudioDoctorIssueKind::DanglingRenderRefRoot,
                group_path: Some(gp.to_string()),
                node_id: Some(root_id.0),
                path: None,
                message: format!(
                    "node {} is claimed as root_node_id by both '{}' and '{}'",
                    root_id.0,
                    prev_gp.as_str(),
                    gp.as_str()
                ),
                repairable: true,
            });
            continue;
        }

        if gp.is_studio_main_group() {
            if root_node.parent.is_some() {
                report.push_issue(StudioDoctorIssue {
                    severity: StudioDoctorSeverity::Error,
                    kind: StudioDoctorIssueKind::DanglingRenderRefRoot,
                    group_path: Some(gp.to_string()),
                    node_id: Some(root_id.0),
                    path: None,
                    message: format!(
                        "Main Group '{}' root node {} must have parent None",
                        gp.as_str(),
                        root_id.0
                    ),
                    repairable: true,
                });
            }
            for &mid in &entry.member_node_ids {
                if mid != root_id {
                    let kind = if scene.nodes.contains_key(&mid) {
                        StudioDoctorIssueKind::NodeDirectlyUnderMainGroup
                    } else {
                        StudioDoctorIssueKind::DanglingRenderRefMember
                    };
                    report.push_issue(StudioDoctorIssue {
                        severity: StudioDoctorSeverity::Error,
                        kind,
                        group_path: Some(gp.to_string()),
                        node_id: Some(mid.0),
                        path: None,
                        message: format!(
                            "Main Group '{}' directly lists member node {}; objects must reside inside a Child Group",
                            gp.as_str(),
                            mid.0
                        ),
                        repairable: true,
                    });
                }
            }
            main_roots.insert(gp.clone(), root_id);
        } else if let Some(main_gp) = gp.parent() {
            child_roots.insert(gp.clone(), (root_id, main_gp, entry.type_file));
        }
    }

    for (child_gp, (child_root_id, main_gp, type_file)) in &child_roots {
        match main_roots.get(main_gp) {
            None => {
                report.push_issue(StudioDoctorIssue {
                    severity: StudioDoctorSeverity::Error,
                    kind: StudioDoctorIssueKind::MissingParentMainGroup,
                    group_path: Some(child_gp.to_string()),
                    node_id: Some(child_root_id.0),
                    path: None,
                    message: format!(
                        "Child Group '{}' references missing parent Main Group '{}'",
                        child_gp.as_str(),
                        main_gp.as_str()
                    ),
                    repairable: true,
                });
            }
            Some(&main_root_id) => {
                if scene.nodes[child_root_id].parent != Some(main_root_id) {
                    report.push_issue(StudioDoctorIssue {
                        severity: StudioDoctorSeverity::Error,
                        kind: StudioDoctorIssueKind::DanglingRenderRefRoot,
                        group_path: Some(child_gp.to_string()),
                        node_id: Some(child_root_id.0),
                        path: None,
                        message: format!(
                            "Child Group '{}' root node {} is not parented under Main Group '{}' root node {}",
                            child_gp.as_str(),
                            child_root_id.0,
                            main_gp.as_str(),
                            main_root_id.0
                        ),
                        repairable: true,
                    });
                }
            }
        }

        let entry = &scene.render_refs[child_gp];
        for &mid in &entry.member_node_ids {
            let Some(member) = scene.nodes.get(&mid) else {
                report.push_issue(StudioDoctorIssue {
                    severity: StudioDoctorSeverity::Error,
                    kind: StudioDoctorIssueKind::DanglingRenderRefMember,
                    group_path: Some(child_gp.to_string()),
                    node_id: Some(mid.0),
                    path: None,
                    message: format!(
                        "Child Group '{}' member_node_ids references missing node {}",
                        child_gp.as_str(),
                        mid.0
                    ),
                    repairable: true,
                });
                continue;
            };
            if !type_file.allows_node_kind(member.kind) {
                report.push_issue(StudioDoctorIssue {
                    severity: StudioDoctorSeverity::Error,
                    kind: StudioDoctorIssueKind::GroupTypeMismatch,
                    group_path: Some(child_gp.to_string()),
                    node_id: Some(mid.0),
                    path: None,
                    message: format!(
                        "node {} ('{}', {:?}) in Child Group '{}' violates type_file '{}'",
                        mid.0,
                        member.name,
                        member.kind,
                        child_gp.as_str(),
                        type_file.as_str()
                    ),
                    repairable: true,
                });
            }
            if !is_ancestor_or_self(scene, *child_root_id, mid) {
                report.push_issue(StudioDoctorIssue {
                    severity: StudioDoctorSeverity::Error,
                    kind: StudioDoctorIssueKind::DanglingRenderRefMember,
                    group_path: Some(child_gp.to_string()),
                    node_id: Some(mid.0),
                    path: None,
                    message: format!(
                        "node {} ('{}') is listed in Child Group '{}' but not parented under its root node {}",
                        mid.0,
                        member.name,
                        child_gp.as_str(),
                        child_root_id.0
                    ),
                    repairable: true,
                });
            }
            if let Some(prev_gp) = seen_member_owners.insert(mid, child_gp.clone()) {
                report.push_issue(StudioDoctorIssue {
                    severity: StudioDoctorSeverity::Error,
                    kind: StudioDoctorIssueKind::DanglingRenderRefMember,
                    group_path: Some(child_gp.to_string()),
                    node_id: Some(mid.0),
                    path: None,
                    message: format!(
                        "node {} is listed in multiple groups ('{}' and '{}')",
                        mid.0,
                        prev_gp.as_str(),
                        child_gp.as_str()
                    ),
                    repairable: true,
                });
            }
        }
    }

    let main_root_set: BTreeSet<NodeId> = main_roots.values().copied().collect();
    let child_root_to_gp: BTreeMap<NodeId, GroupPath> = child_roots
        .iter()
        .map(|(gp, (rid, _, _))| (*rid, gp.clone()))
        .collect();

    for (&nid, node) in &scene.nodes {
        if main_root_set.contains(&nid) || child_root_to_gp.contains_key(&nid) {
            continue;
        }
        if node.parent.is_none() {
            report.push_issue(StudioDoctorIssue {
                severity: StudioDoctorSeverity::Error,
                kind: StudioDoctorIssueKind::OrphanedRootNode,
                group_path: None,
                node_id: Some(nid.0),
                path: None,
                message: format!(
                    "orphaned root node {} ('{}', {:?}) sits at scene root outside MainGroup -> ChildGroup",
                    nid.0, node.name, node.kind
                ),
                repairable: true,
            });
            continue;
        }

        let mut curr = node.parent;
        let mut hops = 0usize;
        let mut owning_child: Option<&GroupPath> = None;
        let mut direct_main_root: Option<NodeId> = None;
        let mut broken_chain = false;
        while let Some(pid) = curr {
            if hops >= MAX_NODE_HIERARCHY_DEPTH {
                broken_chain = true;
                break;
            }
            if let Some(cgp) = child_root_to_gp.get(&pid) {
                owning_child = Some(cgp);
                break;
            }
            if main_root_set.contains(&pid) {
                direct_main_root = Some(pid);
                break;
            }
            let Some(pnode) = scene.nodes.get(&pid) else {
                broken_chain = true;
                break;
            };
            curr = pnode.parent;
            hops += 1;
        }

        if let Some(main_pid) = direct_main_root {
            report.push_issue(StudioDoctorIssue {
                severity: StudioDoctorSeverity::Error,
                kind: StudioDoctorIssueKind::NodeDirectlyUnderMainGroup,
                group_path: main_roots
                    .iter()
                    .find_map(|(gp, &rid)| (rid == main_pid).then(|| gp.to_string())),
                node_id: Some(nid.0),
                path: None,
                message: format!(
                    "node {} ('{}', {:?}) is placed directly under Main Group node {} without a Child Group",
                    nid.0, node.name, node.kind, main_pid.0
                ),
                repairable: true,
            });
            continue;
        }

        let Some(child_gp) = owning_child else {
            let reason = if broken_chain {
                "has a missing parent or parent cycle"
            } else {
                "is not inside any registered Child Group"
            };
            report.push_issue(StudioDoctorIssue {
                severity: StudioDoctorSeverity::Error,
                kind: StudioDoctorIssueKind::UngroupedNode,
                group_path: None,
                node_id: Some(nid.0),
                path: None,
                message: format!("node {} ('{}', {:?}) {reason}", nid.0, node.name, node.kind),
                repairable: true,
            });
            continue;
        };

        let entry = &scene.render_refs[child_gp];
        if !entry.type_file.allows_node_kind(node.kind) {
            report.push_issue(StudioDoctorIssue {
                severity: StudioDoctorSeverity::Error,
                kind: StudioDoctorIssueKind::GroupTypeMismatch,
                group_path: Some(child_gp.to_string()),
                node_id: Some(nid.0),
                path: None,
                message: format!(
                    "node {} ('{}', {:?}) inside Child Group '{}' violates type_file '{}'",
                    nid.0,
                    node.name,
                    node.kind,
                    child_gp.as_str(),
                    entry.type_file.as_str()
                ),
                repairable: true,
            });
        } else if !entry.member_node_ids.contains(&nid) {
            report.push_issue(StudioDoctorIssue {
                severity: StudioDoctorSeverity::Warning,
                kind: StudioDoctorIssueKind::DanglingRenderRefMember,
                group_path: Some(child_gp.to_string()),
                node_id: Some(nid.0),
                path: None,
                message: format!(
                    "node {} ('{}') is parented under Child Group '{}' but missing from member_node_ids",
                    nid.0,
                    node.name,
                    child_gp.as_str()
                ),
                repairable: true,
            });
        }
    }

    diagnose_duplicate_sibling_names(scene, StudioDoctorSeverity::Error, &mut report);
    report
}

fn diagnose_duplicate_sibling_names(
    scene: &SceneState,
    severity: StudioDoctorSeverity,
    report: &mut StudioDoctorReport,
) {
    let mut seen: BTreeMap<(Option<NodeId>, &str), NodeId> = BTreeMap::new();
    for (&nid, node) in &scene.nodes {
        let key = (node.parent, node.name.as_str());
        if let Some(prev_id) = seen.insert(key, nid) {
            report.push_issue(StudioDoctorIssue {
                severity,
                kind: StudioDoctorIssueKind::DuplicateSiblingName,
                group_path: scene.group_path_for_node(nid).map(|gp| gp.to_string()),
                node_id: Some(nid.0),
                path: None,
                message: format!(
                    "duplicate sibling node name '{}' under parent {:?} (nodes {} and {})",
                    node.name, node.parent, prev_id.0, nid.0
                ),
                repairable: true,
            });
        }
    }
}

fn recovery_type_file_for_node(scene: &SceneState, node_id: NodeId) -> GroupTypeFile {
    let Some(node) = scene.nodes.get(&node_id) else {
        return GroupTypeFile::LowPoly;
    };
    match node.kind {
        NodeKind::PixelCanvas => GroupTypeFile::Pixel,
        NodeKind::VoxelVolume => GroupTypeFile::Voxel,
        NodeKind::PolyMesh => {
            let tris = scene
                .lowpoly_meshes
                .get(&node_id)
                .map_or(0, |m| m.triangle_count());
            if tris <= GroupTypeFile::LowPoly.max_triangles_per_mesh() {
                GroupTypeFile::LowPoly
            } else if tris <= GroupTypeFile::LowMidPoly.max_triangles_per_mesh() {
                GroupTypeFile::LowMidPoly
            } else if tris <= GroupTypeFile::MidPoly.max_triangles_per_mesh() {
                GroupTypeFile::MidPoly
            } else {
                GroupTypeFile::MidHighPoly
            }
        }
        NodeKind::Light | NodeKind::Decal | NodeKind::RigRoot | NodeKind::Group => {
            GroupTypeFile::LowPoly
        }
    }
}

fn ensure_recovery_child_group(
    scene: &mut SceneState,
    type_file: GroupTypeFile,
    recovery_buckets: &mut BTreeMap<GroupTypeFile, (NodeId, GroupPath, NodeId)>,
    repairs: &mut Vec<StudioDoctorRepair>,
) -> Result<(NodeId, GroupPath, NodeId), CoreError> {
    if let Some(existing) = recovery_buckets.get(&type_file) {
        return Ok(existing.clone());
    }

    let main_gp = GroupPath::studio_group("_recovered")?;
    let main_root_id = if let Some(rid) = scene
        .render_refs
        .get(&main_gp)
        .and_then(|e| e.root_node_id)
        .filter(|rid| {
            scene
                .nodes
                .get(rid)
                .is_some_and(|n| n.kind == NodeKind::Group && n.parent.is_none())
        }) {
        rid
    } else {
        let name = allocate_unique_sibling_name(scene, None, "_recovered", None)?;
        let rid = scene.allocate_node_id();
        scene.nodes.insert(
            rid,
            SceneNode {
                id: rid,
                name,
                kind: NodeKind::Group,
                visible: true,
                parent: None,
                transform: Transform::default(),
            },
        );
        let mut entry = RenderRefEntry::new(main_gp.clone(), type_file);
        entry.root_node_id = Some(rid);
        entry.member_node_ids.insert(rid);
        entry.dirty = true;
        scene.render_refs.insert(main_gp.clone(), entry);
        repairs.push(StudioDoctorRepair {
            kind: StudioDoctorIssueKind::OrphanedRootNode,
            target: main_gp.to_string(),
            detail: format!("created recovery Main Group '{}'", main_gp.as_str()),
        });
        rid
    };

    // Reuse an existing `_recovered/orphans*` ChildGroup if one already matches `type_file`.
    if let Some((existing_gp, existing_rid)) = scene.render_refs.iter().find_map(|(gp, e)| {
        if gp.is_studio_direct_child_group()
            && gp.parent().as_ref() == Some(&main_gp)
            && e.type_file == type_file
        {
            e.root_node_id
                .filter(|rid| {
                    scene.nodes.get(rid).is_some_and(|n| {
                        n.kind == NodeKind::Group && n.parent == Some(main_root_id)
                    })
                })
                .map(|rid| (gp.clone(), rid))
        } else {
            None
        }
    }) {
        recovery_buckets.insert(type_file, (main_root_id, existing_gp.clone(), existing_rid));
        return Ok((main_root_id, existing_gp, existing_rid));
    }

    let preferred_child = main_gp.join("orphans")?;
    let child_gp = if !scene.render_refs.contains_key(&preferred_child) {
        preferred_child
    } else {
        let seg = match type_file {
            GroupTypeFile::Pixel => "orphans_pixel",
            GroupTypeFile::Voxel => "orphans_voxel",
            _ => "orphans_poly",
        };
        next_unique_studio_group_path(scene, Some(&main_gp), seg)?
    };
    let child_name =
        allocate_unique_sibling_name(scene, Some(main_root_id), child_gp.leaf(), None)?;
    let child_root_id = scene.allocate_node_id();
    scene.nodes.insert(
        child_root_id,
        SceneNode {
            id: child_root_id,
            name: child_name,
            kind: NodeKind::Group,
            visible: true,
            parent: Some(main_root_id),
            transform: Transform::default(),
        },
    );
    let mut child_entry = RenderRefEntry::new(child_gp.clone(), type_file);
    child_entry.root_node_id = Some(child_root_id);
    child_entry.member_node_ids.insert(child_root_id);
    child_entry.dirty = true;
    scene.render_refs.insert(child_gp.clone(), child_entry);
    repairs.push(StudioDoctorRepair {
        kind: StudioDoctorIssueKind::OrphanedRootNode,
        target: child_gp.to_string(),
        detail: format!(
            "created recovery Child Group '{}' (type_file='{}')",
            child_gp.as_str(),
            type_file.as_str()
        ),
    });

    recovery_buckets.insert(type_file, (main_root_id, child_gp.clone(), child_root_id));
    Ok((main_root_id, child_gp, child_root_id))
}

/// Deterministically repairs structural `.tesselstudio` issues in `scene` without deleting valid
/// user geometry (`TS2`).
pub fn repair_studio_scene(scene: &mut SceneState) -> Result<StudioDoctorReport, CoreError> {
    let is_studio =
        scene.studio_workspace || scene.render_refs.keys().any(GroupPath::is_studio_group);
    let mut repairs: Vec<StudioDoctorRepair> = Vec::new();

    // 0. Prune dangling `locked_nodes`.
    let dangling_locks: Vec<NodeId> = scene
        .locked_nodes
        .iter()
        .copied()
        .filter(|id| !scene.nodes.contains_key(id))
        .collect();
    for lid in dangling_locks {
        scene.locked_nodes.remove(&lid);
        repairs.push(StudioDoctorRepair {
            kind: StudioDoctorIssueKind::DanglingRenderRefMember,
            target: format!("node:{}", lid.0),
            detail: format!("removed missing node {} from locked_nodes", lid.0),
        });
    }

    if !is_studio {
        // Standalone `.tessel` minimal hygiene repair.
        let keys: Vec<GroupPath> = scene.render_refs.keys().cloned().collect();
        for gp in keys {
            if let Some(entry) = scene.render_refs.get_mut(&gp) {
                if entry.group_path != gp {
                    entry.group_path = gp.clone();
                    entry.dirty = true;
                    repairs.push(StudioDoctorRepair {
                        kind: StudioDoctorIssueKind::RenderRefKeyMismatch,
                        target: gp.to_string(),
                        detail: "reconciled entry.group_path to match render_refs key".into(),
                    });
                }
                let missing: Vec<NodeId> = entry
                    .member_node_ids
                    .iter()
                    .copied()
                    .filter(|id| !scene.nodes.contains_key(id))
                    .collect();
                for mid in missing {
                    entry.member_node_ids.remove(&mid);
                    entry.dirty = true;
                    repairs.push(StudioDoctorRepair {
                        kind: StudioDoctorIssueKind::DanglingRenderRefMember,
                        target: gp.to_string(),
                        detail: format!("pruned missing node {} from member_node_ids", mid.0),
                    });
                }
            }
        }
        repair_duplicate_sibling_names(scene, &mut repairs)?;
        if !repairs.is_empty() {
            scene.mark_modified();
        }
        let mut final_report = diagnose_studio_scene(scene);
        final_report.repairs = repairs;
        final_report.recompute_counts();
        return Ok(final_report);
    }

    scene.studio_workspace = true;

    // 1. Fix `entry.group_path` key mismatches and drop invalid-depth / non-studio `render_refs`
    //    (keeping their nodes intact so step 4 rescues them safely).
    let all_keys: Vec<GroupPath> = scene.render_refs.keys().cloned().collect();
    for gp in all_keys {
        if !gp.is_studio_main_group() && !gp.is_studio_direct_child_group() {
            scene.render_refs.remove(&gp);
            repairs.push(StudioDoctorRepair {
                kind: StudioDoctorIssueKind::InvalidGroupDepth,
                target: gp.to_string(),
                detail: format!(
                    "removed invalid-depth render_ref '{}' (nodes preserved for recovery)",
                    gp.as_str()
                ),
            });
            continue;
        }
        if let Some(entry) = scene.render_refs.get_mut(&gp) {
            if entry.group_path != gp {
                entry.group_path = gp.clone();
                entry.dirty = true;
                repairs.push(StudioDoctorRepair {
                    kind: StudioDoctorIssueKind::RenderRefKeyMismatch,
                    target: gp.to_string(),
                    detail: "reconciled entry.group_path with map key".into(),
                });
            }
        }
    }

    // 2. Ensure every ChildGroup has a registered parent MainGroup.
    let child_gps: Vec<(GroupPath, GroupTypeFile)> = scene
        .render_refs
        .iter()
        .filter(|(gp, _)| gp.is_studio_direct_child_group())
        .map(|(gp, e)| (gp.clone(), e.type_file))
        .collect();
    for (child_gp, tf) in child_gps {
        if let Some(main_gp) = child_gp.parent() {
            if !scene.render_refs.contains_key(&main_gp) {
                let mut main_entry = RenderRefEntry::new(main_gp.clone(), tf);
                main_entry.dirty = true;
                scene.render_refs.insert(main_gp.clone(), main_entry);
                repairs.push(StudioDoctorRepair {
                    kind: StudioDoctorIssueKind::MissingParentMainGroup,
                    target: child_gp.to_string(),
                    detail: format!(
                        "created missing parent Main Group '{}' for Child Group '{}'",
                        main_gp.as_str(),
                        child_gp.as_str()
                    ),
                });
            }
        }
    }

    // 3. Repair MainGroup and ChildGroup anchor `Group` nodes (`root_node_id` and parent links).
    let mut claimed_roots: BTreeSet<NodeId> = BTreeSet::new();
    let main_gps: Vec<GroupPath> = scene
        .render_refs
        .keys()
        .filter(|gp| gp.is_studio_main_group())
        .cloned()
        .collect();
    let mut main_root_map: BTreeMap<GroupPath, NodeId> = BTreeMap::new();

    for main_gp in main_gps {
        let cur_rid = scene.render_refs.get(&main_gp).and_then(|e| e.root_node_id);
        let valid_rid = cur_rid.filter(|rid| {
            !claimed_roots.contains(rid)
                && scene
                    .nodes
                    .get(rid)
                    .is_some_and(|n| n.kind == NodeKind::Group)
        });
        let main_root_id = if let Some(rid) = valid_rid {
            if scene.nodes[&rid].parent.is_some() {
                if let Some(node) = scene.nodes.get_mut(&rid) {
                    node.parent = None;
                }
                repairs.push(StudioDoctorRepair {
                    kind: StudioDoctorIssueKind::DanglingRenderRefRoot,
                    target: main_gp.to_string(),
                    detail: format!(
                        "reset Main Group '{}' anchor node {} parent to None",
                        main_gp.as_str(),
                        rid.0
                    ),
                });
            }
            rid
        } else {
            let name = allocate_unique_sibling_name(scene, None, main_gp.leaf(), None)?;
            let rid = scene.allocate_node_id();
            scene.nodes.insert(
                rid,
                SceneNode {
                    id: rid,
                    name,
                    kind: NodeKind::Group,
                    visible: true,
                    parent: None,
                    transform: Transform::default(),
                },
            );
            repairs.push(StudioDoctorRepair {
                kind: StudioDoctorIssueKind::DanglingRenderRefRoot,
                target: main_gp.to_string(),
                detail: format!(
                    "created replacement anchor Group node {} for Main Group '{}'",
                    rid.0,
                    main_gp.as_str()
                ),
            });
            rid
        };
        claimed_roots.insert(main_root_id);
        main_root_map.insert(main_gp.clone(), main_root_id);
        if let Some(entry) = scene.render_refs.get_mut(&main_gp) {
            let expected: BTreeSet<NodeId> = [main_root_id].into_iter().collect();
            if entry.root_node_id != Some(main_root_id) || entry.member_node_ids != expected {
                if entry.member_node_ids.iter().any(|&m| m != main_root_id) {
                    repairs.push(StudioDoctorRepair {
                        kind: StudioDoctorIssueKind::NodeDirectlyUnderMainGroup,
                        target: main_gp.to_string(),
                        detail: format!(
                            "cleaned non-root members from Main Group '{}' member_node_ids",
                            main_gp.as_str()
                        ),
                    });
                }
                entry.root_node_id = Some(main_root_id);
                entry.member_node_ids = expected;
                entry.dirty = true;
            }
        }
    }

    let child_gps_sorted: Vec<GroupPath> = scene
        .render_refs
        .keys()
        .filter(|gp| gp.is_studio_direct_child_group())
        .cloned()
        .collect();
    let mut child_root_map: BTreeMap<GroupPath, NodeId> = BTreeMap::new();

    for child_gp in child_gps_sorted {
        let Some(main_gp) = child_gp.parent() else {
            continue;
        };
        let Some(&main_root_id) = main_root_map.get(&main_gp) else {
            continue;
        };
        let cur_rid = scene
            .render_refs
            .get(&child_gp)
            .and_then(|e| e.root_node_id);
        let valid_rid = cur_rid.filter(|rid| {
            !claimed_roots.contains(rid)
                && scene
                    .nodes
                    .get(rid)
                    .is_some_and(|n| n.kind == NodeKind::Group)
        });
        let child_root_id = if let Some(rid) = valid_rid {
            if scene.nodes[&rid].parent != Some(main_root_id) {
                if let Some(node) = scene.nodes.get_mut(&rid) {
                    node.parent = Some(main_root_id);
                }
                repairs.push(StudioDoctorRepair {
                    kind: StudioDoctorIssueKind::DanglingRenderRefRoot,
                    target: child_gp.to_string(),
                    detail: format!(
                        "reparented Child Group '{}' anchor node {} under Main Group '{}' root {}",
                        child_gp.as_str(),
                        rid.0,
                        main_gp.as_str(),
                        main_root_id.0
                    ),
                });
            }
            rid
        } else {
            let name =
                allocate_unique_sibling_name(scene, Some(main_root_id), child_gp.leaf(), None)?;
            let rid = scene.allocate_node_id();
            scene.nodes.insert(
                rid,
                SceneNode {
                    id: rid,
                    name,
                    kind: NodeKind::Group,
                    visible: true,
                    parent: Some(main_root_id),
                    transform: Transform::default(),
                },
            );
            repairs.push(StudioDoctorRepair {
                kind: StudioDoctorIssueKind::DanglingRenderRefRoot,
                target: child_gp.to_string(),
                detail: format!(
                    "created replacement anchor Group node {} for Child Group '{}'",
                    rid.0,
                    child_gp.as_str()
                ),
            });
            rid
        };
        claimed_roots.insert(child_root_id);
        child_root_map.insert(child_gp.clone(), child_root_id);
        if let Some(entry) = scene.render_refs.get_mut(&child_gp) {
            if entry.root_node_id != Some(child_root_id) {
                entry.root_node_id = Some(child_root_id);
                entry.dirty = true;
            }
        }
    }

    // 4. Rescue orphaned, direct-under-MainGroup, cyclic/dangling-parent, and type_file-mismatched nodes.
    let mut recovery_buckets: BTreeMap<GroupTypeFile, (NodeId, GroupPath, NodeId)> =
        BTreeMap::new();
    let mut main_root_set: BTreeSet<NodeId> = main_root_map.values().copied().collect();
    let mut child_root_to_gp: BTreeMap<NodeId, GroupPath> = child_root_map
        .iter()
        .map(|(gp, &rid)| (rid, gp.clone()))
        .collect();

    // Pass 4a: Relocate top-level ungrouped / direct-MainGroup / broken-parent nodes first so
    // valid internal parent-child relationships stay intact whenever possible.
    let all_node_ids: Vec<NodeId> = scene.nodes.keys().copied().collect();
    let mut ungrouped_nodes: Vec<(NodeId, StudioDoctorIssueKind)> = Vec::new();
    for &nid in &all_node_ids {
        if main_root_set.contains(&nid) || child_root_to_gp.contains_key(&nid) {
            continue;
        }
        let Some(node) = scene.nodes.get(&nid) else {
            continue;
        };
        if node.parent.is_none() {
            ungrouped_nodes.push((nid, StudioDoctorIssueKind::OrphanedRootNode));
            continue;
        }
        let mut curr = node.parent;
        let mut hops = 0usize;
        let mut inside_child = false;
        let mut under_main = false;
        while let Some(pid) = curr {
            if hops >= MAX_NODE_HIERARCHY_DEPTH {
                break;
            }
            if child_root_to_gp.contains_key(&pid) {
                inside_child = true;
                break;
            }
            if main_root_set.contains(&pid) {
                under_main = true;
                break;
            }
            curr = scene.nodes.get(&pid).and_then(|p| p.parent);
            hops += 1;
        }
        if !inside_child {
            let kind = if under_main {
                StudioDoctorIssueKind::NodeDirectlyUnderMainGroup
            } else {
                StudioDoctorIssueKind::UngroupedNode
            };
            ungrouped_nodes.push((nid, kind));
        }
    }

    let ungrouped_set: BTreeSet<NodeId> = ungrouped_nodes.iter().map(|(id, _)| *id).collect();
    for (nid, issue_kind) in ungrouped_nodes {
        // Keep internal children attached if their parent is also being rescued and not part of a cycle.
        let parent_also_rescued = scene
            .nodes
            .get(&nid)
            .and_then(|n| n.parent)
            .is_some_and(|pid| {
                pid != nid && ungrouped_set.contains(&pid) && !is_ancestor_or_self(scene, nid, pid)
            });
        if parent_also_rescued {
            continue;
        }
        let tf = recovery_type_file_for_node(scene, nid);
        let (rec_main_root_id, rec_gp, rec_root_id) =
            ensure_recovery_child_group(scene, tf, &mut recovery_buckets, &mut repairs)?;
        main_root_set.insert(rec_main_root_id);
        child_root_to_gp.insert(rec_root_id, rec_gp.clone());
        child_root_map.insert(rec_gp.clone(), rec_root_id);
        if let Some(node) = scene.nodes.get_mut(&nid) {
            node.parent = Some(rec_root_id);
        }
        repairs.push(StudioDoctorRepair {
            kind: issue_kind,
            target: format!("node:{}", nid.0),
            detail: format!(
                "relocated node {} into recovery Child Group '{}'",
                nid.0,
                rec_gp.as_str()
            ),
        });
    }

    // Pass 4b: Relocate any node that is still cyclic/broken OR violates its enclosing ChildGroup's `type_file`.
    let current_node_ids: Vec<NodeId> = scene.nodes.keys().copied().collect();
    for nid in current_node_ids {
        if main_root_set.contains(&nid) || child_root_to_gp.contains_key(&nid) {
            continue;
        }
        let Some(node_kind) = scene.nodes.get(&nid).map(|n| n.kind) else {
            continue;
        };
        let mut curr = scene.nodes.get(&nid).and_then(|n| n.parent);
        let mut hops = 0usize;
        let mut owning_child: Option<GroupPath> = None;
        while let Some(pid) = curr {
            if hops >= MAX_NODE_HIERARCHY_DEPTH {
                break;
            }
            if let Some(cgp) = child_root_to_gp.get(&pid) {
                owning_child = Some(cgp.clone());
                break;
            }
            if main_root_set.contains(&pid) {
                break;
            }
            curr = scene.nodes.get(&pid).and_then(|p| p.parent);
            hops += 1;
        }

        let needs_relocate = match &owning_child {
            None => Some(StudioDoctorIssueKind::UngroupedNode),
            Some(cgp) => {
                let allowed = scene
                    .render_refs
                    .get(cgp)
                    .is_some_and(|e| e.type_file.allows_node_kind(node_kind));
                (!allowed).then_some(StudioDoctorIssueKind::GroupTypeMismatch)
            }
        };
        if let Some(issue_kind) = needs_relocate {
            let tf = recovery_type_file_for_node(scene, nid);
            let (rec_main_root_id, rec_gp, rec_root_id) =
                ensure_recovery_child_group(scene, tf, &mut recovery_buckets, &mut repairs)?;
            main_root_set.insert(rec_main_root_id);
            child_root_to_gp.insert(rec_root_id, rec_gp.clone());
            child_root_map.insert(rec_gp.clone(), rec_root_id);
            if let Some(node) = scene.nodes.get_mut(&nid) {
                node.parent = Some(rec_root_id);
            }
            repairs.push(StudioDoctorRepair {
                kind: issue_kind,
                target: format!("node:{}", nid.0),
                detail: format!(
                    "relocated incompatible/unattached node {} ({:?}) into '{}'",
                    nid.0,
                    node_kind,
                    rec_gp.as_str()
                ),
            });
        }
    }

    // 5. Reconcile `member_node_ids` for every ChildGroup deterministically from the true tree.
    let final_child_gps: Vec<GroupPath> = scene
        .render_refs
        .keys()
        .filter(|gp| gp.is_studio_direct_child_group())
        .cloned()
        .collect();
    for child_gp in final_child_gps {
        let Some(child_root_id) = scene
            .render_refs
            .get(&child_gp)
            .and_then(|e| e.root_node_id)
        else {
            continue;
        };
        let expected_members: BTreeSet<NodeId> = collect_node_subtree_ids(scene, child_root_id)
            .into_iter()
            .collect();
        if let Some(entry) = scene.render_refs.get_mut(&child_gp) {
            if entry.member_node_ids != expected_members {
                let added = expected_members.difference(&entry.member_node_ids).count();
                let removed = entry.member_node_ids.difference(&expected_members).count();
                entry.member_node_ids = expected_members;
                entry.dirty = true;
                repairs.push(StudioDoctorRepair {
                    kind: StudioDoctorIssueKind::DanglingRenderRefMember,
                    target: child_gp.to_string(),
                    detail: format!(
                        "reconciled member_node_ids (+{added} added, -{removed} removed)"
                    ),
                });
            }
        }
    }

    // 6. Deduplicate colliding sibling node names across every parent.
    repair_duplicate_sibling_names(scene, &mut repairs)?;

    // 7. Recompute bounds & invalidate world matrix cache.
    scene.invalidate_world_matrix_cache();
    let all_ref_gps: Vec<GroupPath> = scene.render_refs.keys().cloned().collect();
    for gp in all_ref_gps {
        let _ = scene.recompute_render_ref_bounds(&gp);
    }
    if !repairs.is_empty() {
        scene.mark_modified();
    }

    // Guarantee post-repair studio invariants hold.
    validate_studio_hierarchy(scene)?;
    validate_studio_unique_sibling_names(scene)?;

    let mut final_report = diagnose_studio_scene(scene);
    final_report.repairs = repairs;
    final_report.recompute_counts();
    Ok(final_report)
}

fn repair_duplicate_sibling_names(
    scene: &mut SceneState,
    repairs: &mut Vec<StudioDoctorRepair>,
) -> Result<(), CoreError> {
    let mut seen: BTreeSet<(Option<NodeId>, String)> = BTreeSet::new();
    let node_ids: Vec<NodeId> = scene.nodes.keys().copied().collect();
    for nid in node_ids {
        let Some((parent, cur_name)) = scene.nodes.get(&nid).map(|n| (n.parent, n.name.clone()))
        else {
            continue;
        };
        if !seen.insert((parent, cur_name.clone())) {
            let unique = allocate_unique_sibling_name(scene, parent, &cur_name, Some(nid))?;
            if let Some(node) = scene.nodes.get_mut(&nid) {
                node.name = unique.clone();
            }
            if let Some(gp) = scene.group_path_for_node(nid).cloned() {
                if let Some(entry) = scene.render_refs.get_mut(&gp) {
                    entry.dirty = true;
                }
            }
            seen.insert((parent, unique.clone()));
            repairs.push(StudioDoctorRepair {
                kind: StudioDoctorIssueKind::DuplicateSiblingName,
                target: format!("node:{}", nid.0),
                detail: format!("renamed duplicate sibling '{}' -> '{}'", cur_name, unique),
            });
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::{Command, HistoryStack};
    use crate::mesh::{ops::create_primitive, PrimitiveKind};
    use crate::palette::PaletteIndex;
    use crate::voxel::VoxelVolume;

    #[test]
    fn ts2_studio_doctor_diagnoses_and_repairs_corrupt_studio_scene_with_undo_redo() {
        let mut scene = SceneState::new();
        scene.studio_workspace = true;

        // 1. Valid MainGroup + ChildGroup, plus a corrupt sibling duplicate and dangling member.
        let main_gp = GroupPath::studio_group("district").unwrap();
        let child_gp = main_gp.join("props").unwrap();
        let main_id = scene.allocate_node_id();
        let child_id = scene.allocate_node_id();
        let crate_a = scene.allocate_node_id();
        let crate_b = scene.allocate_node_id();
        let direct_main_obj = scene.allocate_node_id();
        let orphan_root_voxel = scene.allocate_node_id();
        let wrong_medium_voxel = scene.allocate_node_id();

        scene.nodes.insert(
            main_id,
            SceneNode {
                id: main_id,
                name: "District".into(),
                kind: NodeKind::Group,
                visible: true,
                parent: None,
                transform: Transform::default(),
            },
        );
        scene.nodes.insert(
            child_id,
            SceneNode {
                id: child_id,
                name: "Props".into(),
                kind: NodeKind::Group,
                visible: true,
                parent: Some(main_id),
                transform: Transform::default(),
            },
        );
        // Two duplicate sibling meshes in `props`.
        for cid in [crate_a, crate_b] {
            scene.nodes.insert(
                cid,
                SceneNode {
                    id: cid,
                    name: "Crate".into(),
                    kind: NodeKind::PolyMesh,
                    visible: true,
                    parent: Some(child_id),
                    transform: Transform::default(),
                },
            );
            scene.lowpoly_meshes.insert(
                cid,
                std::sync::Arc::new(create_primitive(
                    PrimitiveKind::Cube,
                    1.0,
                    PaletteIndex::DEFAULT_ACTIVE,
                )),
            );
        }
        // Misplaced object directly under MainGroup!
        scene.nodes.insert(
            direct_main_obj,
            SceneNode {
                id: direct_main_obj,
                name: "LeakedBench".into(),
                kind: NodeKind::PolyMesh,
                visible: true,
                parent: Some(main_id),
                transform: Transform::default(),
            },
        );
        scene.lowpoly_meshes.insert(
            direct_main_obj,
            std::sync::Arc::new(create_primitive(
                PrimitiveKind::Cube,
                1.0,
                PaletteIndex::DEFAULT_ACTIVE,
            )),
        );
        // Orphaned root voxel node!
        scene.nodes.insert(
            orphan_root_voxel,
            SceneNode {
                id: orphan_root_voxel,
                name: "OrphanVox".into(),
                kind: NodeKind::VoxelVolume,
                visible: true,
                parent: None,
                transform: Transform::default(),
            },
        );
        scene
            .voxel_volumes
            .insert(orphan_root_voxel, VoxelVolume::new());
        // Voxel node erroneously inside LowPoly ChildGroup (`type_file` mismatch)!
        scene.nodes.insert(
            wrong_medium_voxel,
            SceneNode {
                id: wrong_medium_voxel,
                name: "MismatchedVox".into(),
                kind: NodeKind::VoxelVolume,
                visible: true,
                parent: Some(child_id),
                transform: Transform::default(),
            },
        );
        scene
            .voxel_volumes
            .insert(wrong_medium_voxel, VoxelVolume::new());

        let mut main_ref = RenderRefEntry::new(main_gp.clone(), GroupTypeFile::LowPoly);
        main_ref.root_node_id = Some(main_id);
        main_ref.member_node_ids.insert(main_id);
        main_ref.member_node_ids.insert(direct_main_obj);
        scene.render_refs.insert(main_gp.clone(), main_ref);

        let mut child_ref = RenderRefEntry::new(child_gp.clone(), GroupTypeFile::LowPoly);
        child_ref.root_node_id = Some(child_id);
        child_ref.member_node_ids.insert(child_id);
        child_ref.member_node_ids.insert(crate_a);
        child_ref.member_node_ids.insert(crate_b);
        child_ref.member_node_ids.insert(wrong_medium_voxel);
        child_ref.member_node_ids.insert(NodeId(9999)); // dangling!
        scene.render_refs.insert(child_gp.clone(), child_ref);

        // Depth-4 invalid group.
        let depth4 = GroupPath::new("group-scenes/district/props/deep").unwrap();
        scene.render_refs.insert(
            depth4.clone(),
            RenderRefEntry::new(depth4, GroupTypeFile::LowPoly),
        );
        scene.locked_nodes.insert(NodeId(8888)); // dangling lock

        // Diagnose without mutating.
        let diag = diagnose_studio_scene(&scene);
        assert!(!diag.healthy);
        assert!(diag.error_count >= 5);
        assert!(diag
            .issues
            .iter()
            .any(|i| i.kind == StudioDoctorIssueKind::OrphanedRootNode));
        assert!(diag
            .issues
            .iter()
            .any(|i| i.kind == StudioDoctorIssueKind::NodeDirectlyUnderMainGroup));
        assert!(diag
            .issues
            .iter()
            .any(|i| i.kind == StudioDoctorIssueKind::GroupTypeMismatch));
        assert!(diag
            .issues
            .iter()
            .any(|i| i.kind == StudioDoctorIssueKind::DuplicateSiblingName));
        assert!(diag
            .issues
            .iter()
            .any(|i| i.kind == StudioDoctorIssueKind::InvalidGroupDepth));
        assert!(diag
            .issues
            .iter()
            .any(|i| i.kind == StudioDoctorIssueKind::DanglingRenderRefMember));

        // Repair via Command::RepairStudioScene -> passes studio invariants + undo/redo roundtrip!
        let corrupt_snapshot = scene.clone();
        let mut history = HistoryStack::new();
        history
            .execute(&mut scene, Command::RepairStudioScene)
            .unwrap();

        let post_diag = diagnose_studio_scene(&scene);
        assert!(
            post_diag.healthy,
            "expected healthy scene after repair, got issues: {:?}",
            post_diag.issues
        );
        assert!(validate_studio_hierarchy(&scene).is_ok());
        assert!(validate_studio_unique_sibling_names(&scene).is_ok());
        // Zero user geometry deleted!
        for preserved in [
            crate_a,
            crate_b,
            direct_main_obj,
            orphan_root_voxel,
            wrong_medium_voxel,
        ] {
            assert!(scene.nodes.contains_key(&preserved));
        }
        assert!(scene
            .render_refs
            .contains_key(&GroupPath::studio_group("_recovered").unwrap()));
        assert!(!scene.locked_nodes.contains(&NodeId(8888)));
        assert_ne!(scene.nodes[&crate_a].name, scene.nodes[&crate_b].name);

        // Undo restores exact pre-repair state; Redo re-applies repair cleanly.
        let repaired_snapshot = scene.clone();
        history.undo(&mut scene).unwrap();
        assert_eq!(scene.nodes.len(), corrupt_snapshot.nodes.len());
        assert!(!diagnose_studio_scene(&scene).healthy);
        history.redo(&mut scene).unwrap();
        assert_eq!(scene.nodes.len(), repaired_snapshot.nodes.len());
        assert!(diagnose_studio_scene(&scene).healthy);
    }
}
