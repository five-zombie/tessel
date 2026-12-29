use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use tessel_core::{
    build_standalone_project_init_command, build_studio_project_init_command, Command, GroupPath,
    GroupTypeFile, HistoryStack, SceneState, VirtualStudioExtraction, VirtualStudioOrigin,
    VirtualStudioStage,
};
use tessel_io::{BundleKind, WorkspaceEntry};
use tessel_render::{OrbitCamera, PixelCamera2D};

use crate::project_files::ProjectFileManager;

/// Maximum number of simultaneously open GUI editor tabs (`W3b`).
pub const MAX_OPEN_TABS: usize = 16;

/// Opaque identifier for an editor tab session in `TabManager`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TabId(pub u64);

/// Explicit MCP ownership scope of a [`TabSession`] (`SEC-06`).
///
/// Revoking a workspace transitions its tabs to [`TabMcpScope::DetachedLocal`] so they keep
/// their unsaved edits in the GUI while remaining strictly unreachable by unauthenticated/default
/// (`workspace_id = None`) MCP clients.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TabMcpScope {
    /// Default un-scoped tab reachable when MCP omits `workspace_id`.
    Default,
    /// Tab strictly bound to an authorized workspace ID.
    Workspace(String),
    /// Local GUI-only tab detached from a revoked workspace; never targetable by MCP.
    DetachedLocal,
}

impl TabMcpScope {
    pub fn from_workspace_opt(ws: Option<String>) -> Self {
        match ws {
            Some(id) => Self::Workspace(id),
            None => Self::Default,
        }
    }

    pub fn workspace_id(&self) -> Option<&str> {
        match self {
            Self::Workspace(id) => Some(id.as_str()),
            Self::Default | Self::DetachedLocal => None,
        }
    }

    pub fn matches_mcp_target(&self, workspace_id: Option<&str>) -> bool {
        match (self, workspace_id) {
            (Self::Default, None) => true,
            (Self::Workspace(id), Some(req)) => {
                tessel_ai::mcp::workspace::constant_time_eq(id.as_bytes(), req.as_bytes())
            }
            _ => false,
        }
    }
}

/// Resolves which authorized workspace (if any) contains `path` by canonical path containment (`F-01`, `SEC-06`).
pub fn workspace_for_path(path: &Path, workspaces: &[WorkspaceEntry]) -> Option<String> {
    let canon = std::fs::canonicalize(path).ok().or_else(|| {
        let parent = path.parent().and_then(|p| std::fs::canonicalize(p).ok())?;
        Some(parent.join(path.file_name()?))
    })?;
    for ws in workspaces {
        let root = std::fs::canonicalize(&ws.root_dir).unwrap_or_else(|_| ws.root_dir.clone());
        if canon.starts_with(&root) {
            return Some(ws.id.clone());
        }
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum NewProjectKind {
    Pixel,
    #[default]
    Voxel,
    LowPoly,
    LowMidPoly,
    MidPoly,
    MidHighPoly,
    TesselStudio,
}

impl NewProjectKind {
    /// Standalone `.tessel` asset creation kinds (`MF5d` / `PT4`).
    pub const TESSEL_ASSET_KINDS: [Self; 6] = [
        Self::Pixel,
        Self::Voxel,
        Self::LowPoly,
        Self::LowMidPoly,
        Self::MidPoly,
        Self::MidHighPoly,
    ];

    pub fn from_app_mode(mode: tessel_core::AppMode) -> Option<Self> {
        match mode {
            tessel_core::AppMode::Pixel => Some(Self::Pixel),
            tessel_core::AppMode::Voxel => Some(Self::Voxel),
            tessel_core::AppMode::Poly => Some(Self::LowPoly),
            tessel_core::AppMode::Character => None,
        }
    }

    pub fn from_poly_entry_tier(tier: GroupTypeFile) -> Self {
        match tier {
            GroupTypeFile::LowMidPoly => Self::LowMidPoly,
            GroupTypeFile::MidPoly => Self::MidPoly,
            GroupTypeFile::MidHighPoly => Self::MidHighPoly,
            _ => Self::LowPoly,
        }
    }

    pub fn is_poly(self) -> bool {
        matches!(
            self,
            Self::LowPoly | Self::LowMidPoly | Self::MidPoly | Self::MidHighPoly
        )
    }

    pub fn matches_poly_entry_tier(self, entry: GroupTypeFile) -> bool {
        match entry {
            GroupTypeFile::LowPoly => matches!(self, Self::LowPoly | Self::LowMidPoly),
            GroupTypeFile::MidPoly => matches!(self, Self::MidPoly | Self::MidHighPoly),
            _ => false,
        }
    }

    pub fn is_studio(self) -> bool {
        matches!(self, Self::TesselStudio)
    }

    pub fn bundle_kind(self) -> BundleKind {
        if self.is_studio() {
            BundleKind::Studio
        } else {
            BundleKind::Asset
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Pixel => "Pixel",
            Self::Voxel => "Voxel",
            Self::LowPoly => "Low-Poly",
            Self::LowMidPoly => "Low-Mid-Poly",
            Self::MidPoly => "Mid-Poly",
            Self::MidHighPoly => "Mid-High-Poly",
            Self::TesselStudio => "Tessel Studio",
        }
    }
}

pub fn infer_canvas_origin(scene: &SceneState) -> NewProjectKind {
    if scene.active_mode == tessel_core::AppMode::Poly {
        return NewProjectKind::from_poly_entry_tier(scene.single_asset_type_file());
    }
    if let Some(kind) = NewProjectKind::from_app_mode(scene.active_mode) {
        return kind;
    }
    if !scene.lowpoly_meshes.is_empty() {
        NewProjectKind::from_poly_entry_tier(scene.single_asset_type_file())
    } else if scene.active_voxel_node().is_some() {
        NewProjectKind::Voxel
    } else if scene.active_pixel_node().is_some() {
        NewProjectKind::Pixel
    } else {
        NewProjectKind::LowPoly
    }
}

pub fn create_project_scene(kind: NewProjectKind) -> Result<(SceneState, HistoryStack), String> {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    let cmd = match kind {
        NewProjectKind::Pixel => Command::Transaction(vec![
            Command::CreatePixelCanvas {
                name: "Sprite 32x32".into(),
                width: 32,
                height: 32,
            },
            build_standalone_project_init_command(
                tessel_core::AppMode::Pixel,
                Some(GroupTypeFile::Pixel),
            )
            .map_err(|e| format!("Failed to initialize {} project: {e}", kind.label()))?,
        ]),
        NewProjectKind::Voxel => Command::Transaction(vec![
            Command::CreateVoxelVolume {
                name: "Voxel Volume".into(),
            },
            build_standalone_project_init_command(
                tessel_core::AppMode::Voxel,
                Some(GroupTypeFile::Voxel),
            )
            .map_err(|e| format!("Failed to initialize {} project: {e}", kind.label()))?,
        ]),
        NewProjectKind::LowPoly => build_standalone_project_init_command(
            tessel_core::AppMode::Poly,
            Some(GroupTypeFile::LowPoly),
        )
        .map_err(|e| format!("Failed to initialize {} project: {e}", kind.label()))?,
        NewProjectKind::LowMidPoly => build_standalone_project_init_command(
            tessel_core::AppMode::Poly,
            Some(GroupTypeFile::LowMidPoly),
        )
        .map_err(|e| format!("Failed to initialize {} project: {e}", kind.label()))?,
        NewProjectKind::MidPoly => build_standalone_project_init_command(
            tessel_core::AppMode::Poly,
            Some(GroupTypeFile::MidPoly),
        )
        .map_err(|e| format!("Failed to initialize {} project: {e}", kind.label()))?,
        NewProjectKind::MidHighPoly => build_standalone_project_init_command(
            tessel_core::AppMode::Poly,
            Some(GroupTypeFile::MidHighPoly),
        )
        .map_err(|e| format!("Failed to initialize {} project: {e}", kind.label()))?,
        NewProjectKind::TesselStudio => {
            build_studio_project_init_command(tessel_core::AppMode::Poly)
        }
    };
    history
        .execute(&mut scene, cmd)
        .map_err(|e| format!("Failed to initialize {} project: {e}", kind.label()))?;
    Ok((scene, HistoryStack::new()))
}

pub fn create_character_project_scene() -> Result<(SceneState, HistoryStack), String> {
    let mut scene = SceneState::new();
    let mut history = HistoryStack::new();
    history
        .execute(
            &mut scene,
            Command::Transaction(vec![
                Command::ApplyBipedRig,
                Command::SetMode(tessel_core::AppMode::Character),
            ]),
        )
        .map_err(|e| format!("Failed to initialize Character project: {e}"))?;
    Ok((scene, HistoryStack::new()))
}

/// Virtual Studio isolated editing metadata attached to a child [`TabSession`] (`MF5c`).
#[derive(Debug, Clone)]
pub struct VirtualStudioSession {
    pub parent_tab_id: TabId,
    pub origin: VirtualStudioOrigin,
    pub stage: VirtualStudioStage,
}

/// Infers whether a scene / path corresponds to a standalone `.tessel` asset bundle
/// or a modular `.tesselstudio` assembly.
pub fn infer_bundle_kind(scene: &SceneState, path: Option<&Path>) -> BundleKind {
    if let Some(ext) = path.and_then(|p| p.extension()).and_then(|e| e.to_str()) {
        if ext.eq_ignore_ascii_case("tesselstudio") {
            return BundleKind::Studio;
        }
    }
    if scene.studio_workspace
        || scene
            .render_refs
            .keys()
            .any(|gp| !gp.is_single_asset_root())
    {
        return BundleKind::Studio;
    }
    if scene.studio_render_config.structural_clay_only
        && !scene
            .render_refs
            .contains_key(&GroupPath::single_asset_root())
    {
        return BundleKind::Studio;
    }
    BundleKind::Asset
}

/// Isolated per-tab editor document session (`W3b` multi-tab refactor).
///
/// Each tab owns its own `SceneState`, `HistoryStack`, file path & dirty tracking (via
/// `ProjectFileManager`), MCP ownership scope (`mcp_scope`), chunked screenshot store, and cameras.
pub struct TabSession {
    pub tab_id: TabId,
    pub mcp_scope: TabMcpScope,
    pub bundle_kind: BundleKind,
    pub virtual_studio: Option<VirtualStudioSession>,
    pub scene: SceneState,
    pub history: HistoryStack,
    pub project_files: ProjectFileManager,
    pub mcp_chunk_store: Arc<Mutex<tessel_ai::ScreenshotChunkStore>>,
    pub mcp_change_sessions: Arc<Mutex<tessel_ai::TesselChangeSessionStore>>,
    pub mcp_walkthrough_sessions: Arc<Mutex<tessel_ai::WalkthroughSessionStore>>,
    pub camera_3d: OrbitCamera,
    pub camera_3d_target: Option<OrbitCamera>,
    pub showcase_camera: OrbitCamera,
    pub showcase_camera_target: Option<OrbitCamera>,
    pub display_light_azimuth: f32,
    pub display_light_elevation: f32,
    pub camera_2d: PixelCamera2D,
    pub last_fitted_pixel_canvas: Option<(tessel_core::NodeId, u32, u32)>,
    pub render_preview: bool,
    pub character_origin: NewProjectKind,
    pub scene_generation: u64,
}

impl TabSession {
    pub fn new(
        tab_id: TabId,
        workspace_id: Option<String>,
        scene: SceneState,
        history: HistoryStack,
        file_path: Option<PathBuf>,
        recovery_path: PathBuf,
    ) -> Self {
        let bundle_kind = infer_bundle_kind(&scene, file_path.as_deref());
        let mut project_files = ProjectFileManager::with_recovery_path(recovery_path);
        project_files.current_path = file_path;
        project_files.mark_baseline_revision(scene.revision);
        let display_light_azimuth = scene.light_azimuth;
        let display_light_elevation = scene.light_elevation;
        let character_origin = infer_canvas_origin(&scene);
        Self {
            tab_id,
            mcp_scope: TabMcpScope::from_workspace_opt(workspace_id),
            bundle_kind,
            virtual_studio: None,
            scene,
            history,
            project_files,
            mcp_chunk_store: Arc::new(Mutex::new(tessel_ai::ScreenshotChunkStore::new())),
            mcp_change_sessions: Arc::new(Mutex::new(tessel_ai::TesselChangeSessionStore::new())),
            mcp_walkthrough_sessions: Arc::new(Mutex::new(
                tessel_ai::WalkthroughSessionStore::new(),
            )),
            camera_3d: OrbitCamera::new(),
            camera_3d_target: None,
            showcase_camera: OrbitCamera::default_showcase(),
            showcase_camera_target: None,
            display_light_azimuth,
            display_light_elevation,
            camera_2d: PixelCamera2D::new(),
            last_fitted_pixel_canvas: None,
            render_preview: false,
            character_origin,
            scene_generation: 0,
        }
    }

    pub fn is_virtual_studio(&self) -> bool {
        self.virtual_studio.is_some()
    }

    /// Returns `true` when this tab is an assembly workspace for `.tesselstudio` (`MF5d`).
    pub fn is_studio_workspace(&self) -> bool {
        self.bundle_kind == BundleKind::Studio && !self.is_virtual_studio()
    }

    /// Infers the [`NewProjectKind`] matching this tab's workspace/poly tier (`PT-02`).
    pub fn inferred_project_kind(&self) -> NewProjectKind {
        if self.is_studio_workspace() {
            NewProjectKind::TesselStudio
        } else {
            infer_canvas_origin(&self.scene)
        }
    }

    pub fn workspace_id(&self) -> Option<&str> {
        self.mcp_scope.workspace_id()
    }

    pub fn file_path(&self) -> Option<&Path> {
        self.project_files.current_path.as_deref()
    }

    pub fn is_dirty(&self) -> bool {
        self.project_files.has_unsaved_changes(self.scene.revision)
    }

    pub fn set_file_path(&mut self, path: Option<PathBuf>) {
        self.project_files.current_path = path;
    }

    pub fn finish_open(&mut self, path: PathBuf, loaded_revision: u64) {
        let kind = infer_bundle_kind(&self.scene, Some(&path));
        self.finish_open_bundle(path, kind, loaded_revision);
    }

    pub fn finish_open_bundle(&mut self, path: PathBuf, kind: BundleKind, loaded_revision: u64) {
        self.bundle_kind = kind;
        self.project_files.finish_open(path, loaded_revision);
    }

    pub fn finish_save(&mut self, path: PathBuf, saved_revision: u64) {
        let kind = infer_bundle_kind(&self.scene, Some(&path));
        self.finish_save_bundle(path, kind, saved_revision);
    }

    pub fn finish_save_bundle(&mut self, path: PathBuf, kind: BundleKind, saved_revision: u64) {
        self.bundle_kind = kind;
        self.project_files.finish_save(path, saved_revision);
    }

    pub fn title(&self) -> String {
        if let Some(vs) = &self.virtual_studio {
            return format!("VS: {} [{}]", vs.origin.group_label, vs.stage.short_label());
        }
        self.project_files
            .current_path
            .as_deref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .unwrap_or("Untitled")
            .to_string()
    }

    pub fn reset_view_state(&mut self) {
        self.camera_3d.reset();
        self.camera_3d_target = None;
        self.showcase_camera = OrbitCamera::default_showcase();
        self.showcase_camera_target = None;
        self.display_light_azimuth = self.scene.light_azimuth;
        self.display_light_elevation = self.scene.light_elevation;
        self.camera_2d.reset();
        self.last_fitted_pixel_canvas = None;
        self.render_preview = false;
        self.scene.dirty_viewport = true;
    }

    /// Swaps in a fresh chunk store, change session store, and walkthrough session store atomically
    /// (used on workspace revocation to enforce cross-workspace isolation `SEC-01`).
    pub fn clear_mcp_chunk_store(&mut self) {
        self.mcp_chunk_store = Arc::new(Mutex::new(tessel_ai::ScreenshotChunkStore::new()));
        self.mcp_change_sessions = Arc::new(Mutex::new(tessel_ai::TesselChangeSessionStore::new()));
        self.mcp_walkthrough_sessions =
            Arc::new(Mutex::new(tessel_ai::WalkthroughSessionStore::new()));
    }

    /// Clears pending paginated `tessel_change` sessions and cached walkthrough capsule/BVH state
    /// targeting the replaced scene while preserving already-captured immutable screenshot chunks
    /// for their full 300s TTL (`#18`, `WT3`).
    pub fn clear_mcp_change_sessions(&mut self) {
        self.mcp_change_sessions = Arc::new(Mutex::new(tessel_ai::TesselChangeSessionStore::new()));
        self.mcp_walkthrough_sessions =
            Arc::new(Mutex::new(tessel_ai::WalkthroughSessionStore::new()));
    }

    pub fn replace_scene(
        &mut self,
        scene: SceneState,
        history: HistoryStack,
        clear_recovery: bool,
    ) {
        self.scene = scene;
        self.history = history;
        if !self.is_virtual_studio() {
            self.bundle_kind = infer_bundle_kind(&self.scene, self.file_path());
        }
        self.scene_generation = self.scene_generation.wrapping_add(1);
        self.clear_mcp_change_sessions();
        self.reset_view_state();
        self.character_origin = infer_canvas_origin(&self.scene);
        if clear_recovery {
            self.project_files.clear_recovery_snapshot();
        }
    }

    pub fn sync_after_external_scene_replace(&mut self) {
        self.set_file_path(None);
        if !self.is_virtual_studio() {
            self.bundle_kind = infer_bundle_kind(&self.scene, self.file_path());
        }
        self.project_files
            .mark_baseline_revision(self.scene.revision);
        self.scene_generation = self.scene_generation.wrapping_add(1);
        self.clear_mcp_change_sessions();
        self.reset_view_state();
        self.character_origin = infer_canvas_origin(&self.scene);
        self.project_files.clear_recovery_snapshot();
    }
}

/// Manages open [`TabSession`] instances, enforcing non-empty invariant, tab caps,
/// and strict workspace ownership isolation across GUI and MCP operations.
pub struct TabManager {
    tabs: Vec<TabSession>,
    active_index: usize,
    next_tab_id: u64,
    recovery_path: PathBuf,
}

impl TabManager {
    pub fn new(initial: TabSession, recovery_path: PathBuf) -> Self {
        let next_tab_id = initial.tab_id.0.saturating_add(1).max(2);
        Self {
            tabs: vec![initial],
            active_index: 0,
            next_tab_id,
            recovery_path,
        }
    }

    fn alloc_id(&mut self) -> TabId {
        let id = TabId(self.next_tab_id);
        self.next_tab_id = self.next_tab_id.saturating_add(1);
        id
    }

    fn tab_recovery_path(&self, tab_id: TabId) -> PathBuf {
        let dir = self
            .recovery_path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        dir.join(format!("tab_{}.tessel", tab_id.0))
    }

    pub fn tabs(&self) -> &[TabSession] {
        &self.tabs
    }

    pub fn tabs_mut(&mut self) -> &mut [TabSession] {
        &mut self.tabs
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.tabs.len()
    }

    pub fn active(&self) -> &TabSession {
        &self.tabs[self.active_index]
    }

    pub fn active_mut(&mut self) -> &mut TabSession {
        &mut self.tabs[self.active_index]
    }

    pub fn active_id(&self) -> TabId {
        self.tabs[self.active_index].tab_id
    }

    pub fn by_id(&self, id: TabId) -> Option<&TabSession> {
        self.tabs.iter().find(|t| t.tab_id == id)
    }

    pub fn by_id_mut(&mut self, id: TabId) -> Option<&mut TabSession> {
        self.tabs.iter_mut().find(|t| t.tab_id == id)
    }

    pub fn any_dirty(&self) -> bool {
        self.tabs.iter().any(TabSession::is_dirty)
    }

    pub fn first_dirty_id(&self) -> Option<TabId> {
        self.tabs.iter().find(|t| t.is_dirty()).map(|t| t.tab_id)
    }

    pub fn dirty_titles(&self) -> Vec<String> {
        self.tabs
            .iter()
            .filter(|t| t.is_dirty())
            .map(TabSession::title)
            .collect()
    }

    /// Switches active tab by `id` and forces `dirty_viewport = true` so `ViewportRenderer`
    /// synchronizes cleanly to the newly selected scene.
    pub fn select_tab(&mut self, id: TabId) -> bool {
        let Some(idx) = self.tabs.iter().position(|t| t.tab_id == id) else {
            return false;
        };
        if idx == self.active_index {
            return false;
        }
        self.active_index = idx;
        self.tabs[idx].scene.dirty_viewport = true;
        true
    }

    /// Opens a fresh tab (bounded by `MAX_OPEN_TABS`) and activates it.
    pub fn open_new_tab(
        &mut self,
        workspace_id: Option<String>,
        scene: SceneState,
        history: HistoryStack,
        file_path: Option<PathBuf>,
    ) -> Result<TabId, String> {
        if self.tabs.len() >= MAX_OPEN_TABS {
            return Err(format!(
                "Maximum of {MAX_OPEN_TABS} open tabs reached. Close an existing tab first."
            ));
        }
        let tab_id = self.alloc_id();
        let rec_path = self.tab_recovery_path(tab_id);
        let mut session =
            TabSession::new(tab_id, workspace_id, scene, history, file_path, rec_path);
        session.scene.dirty_viewport = true;
        self.tabs.push(session);
        self.active_index = self.tabs.len() - 1;
        Ok(tab_id)
    }

    /// Opens an isolated Virtual Studio tab linked to `parent_tab_id`.
    /// If a Virtual Studio tab for the same parent & group/nodes is already open, focuses it.
    pub fn open_virtual_studio_tab(
        &mut self,
        parent_tab_id: TabId,
        extraction: VirtualStudioExtraction,
    ) -> Result<TabId, String> {
        if let Some(idx) = self.tabs.iter().position(|t| {
            t.virtual_studio.as_ref().is_some_and(|vs| {
                vs.parent_tab_id == parent_tab_id
                    && vs.origin.group_path == extraction.origin.group_path
                    && vs.origin.source_node_ids == extraction.origin.source_node_ids
            })
        }) {
            self.active_index = idx;
            self.tabs[idx].scene.dirty_viewport = true;
            return Ok(self.tabs[idx].tab_id);
        }

        if self.tabs.len() >= MAX_OPEN_TABS {
            return Err(format!(
                "Maximum of {MAX_OPEN_TABS} open tabs reached. Close an existing tab first."
            ));
        }
        let tab_id = self.alloc_id();
        let rec_path = self.tab_recovery_path(tab_id);
        let mut session = TabSession::new(
            tab_id,
            None,
            extraction.isolated_scene,
            HistoryStack::new(),
            None,
            rec_path,
        );
        session.mcp_scope = TabMcpScope::DetachedLocal;
        session.bundle_kind = BundleKind::Asset;
        session.virtual_studio = Some(VirtualStudioSession {
            parent_tab_id,
            origin: extraction.origin,
            stage: VirtualStudioStage::Modeling,
        });
        session.scene.dirty_viewport = true;
        self.tabs.push(session);
        self.active_index = self.tabs.len() - 1;
        Ok(tab_id)
    }

    /// Opens a modular v3 `.tessel` / `.tesselstudio` bundle (or project) in the GUI:
    /// - If already open (matching canonical path and scope): focuses it; reloads from disk ONLY if
    ///   it has no unsaved edits (`F-01`) so unsaved work is never clobbered.
    /// - Reuses the active tab if it is a clean, empty untitled non-Virtual-Studio tab with matching scope.
    /// - Otherwise opens the bundle in a brand-new tab (VS Code style).
    pub fn open_bundle_in_tab(
        &mut self,
        workspace_id: Option<String>,
        path: PathBuf,
        kind: BundleKind,
        scene: SceneState,
    ) -> Result<TabId, String> {
        let canon_path = std::fs::canonicalize(&path).unwrap_or(path);
        let desired_scope = TabMcpScope::from_workspace_opt(workspace_id.clone());
        if let Some(idx) = self.tabs.iter().position(|t| {
            !t.is_virtual_studio()
                && t.mcp_scope == desired_scope
                && t.file_path()
                    .map(|p| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()))
                    .as_deref()
                    == Some(canon_path.as_path())
        }) {
            if !self.tabs[idx].is_dirty() {
                let rev = scene.revision;
                self.tabs[idx].replace_scene(scene, HistoryStack::new(), false);
                self.tabs[idx].finish_open_bundle(canon_path, kind, rev);
            } else {
                self.tabs[idx].scene.dirty_viewport = true;
            }
            self.active_index = idx;
            return Ok(self.tabs[idx].tab_id);
        }

        let reuse_active = {
            let active = self.active();
            !active.is_virtual_studio()
                && active.mcp_scope == desired_scope
                && active.project_files.current_path.is_none()
                && !active.is_dirty()
                && !active.scene.has_authored_content()
        };

        if reuse_active {
            let rev = scene.revision;
            let active = self.active_mut();
            active.replace_scene(scene, HistoryStack::new(), false);
            active.finish_open_bundle(canon_path, kind, rev);
            return Ok(active.tab_id);
        }

        let rev = scene.revision;
        let tab_id = self.open_new_tab(
            workspace_id,
            scene,
            HistoryStack::new(),
            Some(canon_path.clone()),
        )?;
        if let Some(tab) = self.by_id_mut(tab_id) {
            tab.finish_open_bundle(canon_path, kind, rev);
        }
        Ok(tab_id)
    }

    #[cfg(test)]
    pub fn open_file_in_tab(
        &mut self,
        workspace_id: Option<String>,
        path: PathBuf,
        scene: SceneState,
    ) -> Result<TabId, String> {
        let kind = infer_bundle_kind(&scene, Some(&path));
        self.open_bundle_in_tab(workspace_id, path, kind, scene)
    }

    /// Workspace-scoped GUI load (`workspace_load_to_gui`):
    /// Opens/displays `scene` from `path` strictly in a tab belonging to `workspace_id`,
    /// NEVER modifying or hijacking tabs belonging to `None` or any other `workspace_id`.
    pub fn load_workspace_file_to_gui(
        &mut self,
        workspace_id: &str,
        path: PathBuf,
        scene: SceneState,
        force_new_tab: bool,
    ) -> Result<TabId, String> {
        let canon_path = std::fs::canonicalize(&path).unwrap_or(path);
        let rev = scene.revision;
        if !force_new_tab {
            // 1. Reuse existing tab for this exact workspace + canonical file path.
            if let Some(idx) = self.tabs.iter().position(|t| {
                t.mcp_scope.matches_mcp_target(Some(workspace_id))
                    && t.file_path()
                        .map(|p| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()))
                        .as_deref()
                        == Some(canon_path.as_path())
            }) {
                self.tabs[idx].replace_scene(scene, HistoryStack::new(), false);
                self.tabs[idx].finish_open(canon_path, rev);
                self.active_index = idx;
                return Ok(self.tabs[idx].tab_id);
            }
            // 2. Reuse a clean existing tab belonging exclusively to this workspace.
            if let Some(idx) = self
                .tabs
                .iter()
                .position(|t| t.mcp_scope.matches_mcp_target(Some(workspace_id)) && !t.is_dirty())
            {
                self.tabs[idx].replace_scene(scene, HistoryStack::new(), false);
                self.tabs[idx].finish_open(canon_path, rev);
                self.active_index = idx;
                return Ok(self.tabs[idx].tab_id);
            }
        }
        // 3. Open a brand-new tab owned exclusively by `workspace_id` and activate it.
        let tab_id = self.open_new_tab(
            Some(workspace_id.to_string()),
            scene,
            HistoryStack::new(),
            Some(canon_path.clone()),
        )?;
        if let Some(tab) = self.by_id_mut(tab_id) {
            tab.finish_open(canon_path, rev);
        }
        Ok(tab_id)
    }

    /// Finds an existing tab matching `workspace_id` without allocating a new tab or matching
    /// `TabMcpScope::DetachedLocal` (`D23-01`). Used by read-only stateless MCP schema queries
    /// (`tools/list`, `resources/read tessel://tools*`) to reflect the active tab's tier lock.
    pub fn find_mcp_target_tab_mut(
        &mut self,
        workspace_id: Option<&str>,
    ) -> Option<&mut TabSession> {
        if self.tabs[self.active_index]
            .mcp_scope
            .matches_mcp_target(workspace_id)
        {
            return Some(&mut self.tabs[self.active_index]);
        }
        let idx = self
            .tabs
            .iter()
            .position(|t| t.mcp_scope.matches_mcp_target(workspace_id))?;
        Some(&mut self.tabs[idx])
    }

    /// Resolves the isolated target tab for an MCP request scoped to `workspace_id`.
    ///
    /// Returns `(tab, is_active, created_new_tab)`:
    /// - If the currently active tab matches `workspace_id`, returns `(active_tab, true, false)`.
    /// - Otherwise, locates an existing tab matching `workspace_id` and returns `(tab, false, false)`.
    /// - Detached local tabs (`TabMcpScope::DetachedLocal`) are NEVER matched (`SEC-06`).
    /// - If none exists, creates a background tab owned by `workspace_id` WITHOUT stealing
    ///   active GUI focus, and returns `(tab, false, true)`.
    pub fn resolve_mcp_target_tab_mut(
        &mut self,
        workspace_id: Option<&str>,
    ) -> Result<(&mut TabSession, bool, bool), String> {
        if self.tabs[self.active_index]
            .mcp_scope
            .matches_mcp_target(workspace_id)
        {
            return Ok((&mut self.tabs[self.active_index], true, false));
        }
        if let Some(idx) = self
            .tabs
            .iter()
            .position(|t| t.mcp_scope.matches_mcp_target(workspace_id))
        {
            return Ok((&mut self.tabs[idx], false, false));
        }
        if self.tabs.len() >= MAX_OPEN_TABS {
            return Err(format!(
                "Maximum of {MAX_OPEN_TABS} open tabs reached; cannot allocate isolated workspace tab."
            ));
        }
        let tab_id = self.alloc_id();
        let rec_path = self.tab_recovery_path(tab_id);
        let session = TabSession::new(
            tab_id,
            workspace_id.map(str::to_string),
            SceneState::new(),
            HistoryStack::new(),
            None,
            rec_path,
        );
        self.tabs.push(session);
        let idx = self.tabs.len() - 1;
        Ok((&mut self.tabs[idx], false, true))
    }

    /// Closes tab `id`, clearing its per-tab recovery snapshot. If it is the last remaining tab,
    /// replaces it with a fresh untitled tab so `tabs` is never empty.
    pub fn close_tab(&mut self, id: TabId) -> bool {
        let Some(idx) = self.tabs.iter().position(|t| t.tab_id == id) else {
            return false;
        };
        self.tabs[idx].project_files.clear_recovery_snapshot();
        if self.tabs.len() == 1 {
            let (scene, history) = create_project_scene(NewProjectKind::Voxel)
                .unwrap_or_else(|_| (SceneState::new(), HistoryStack::new()));
            let next_id = self.alloc_id();
            let rec_path = self.tab_recovery_path(next_id);
            let mut fresh = TabSession::new(next_id, None, scene, history, None, rec_path);
            fresh.scene.dirty_viewport = true;
            self.tabs[0] = fresh;
            self.active_index = 0;
            return true;
        }
        self.tabs.remove(idx);
        if self.active_index >= self.tabs.len() {
            self.active_index = self.tabs.len() - 1;
        } else if idx < self.active_index {
            self.active_index -= 1;
        }
        self.tabs[self.active_index].scene.dirty_viewport = true;
        true
    }

    /// Detaches any open tabs bound to a revoked workspace ID into [`TabMcpScope::DetachedLocal`]
    /// and purges their chunk stores so they keep unsaved edits without leaking to default MCP (`SEC-01`, `SEC-06`).
    pub fn detach_workspace(&mut self, workspace_id: &str) {
        for tab in &mut self.tabs {
            if tab.mcp_scope.matches_mcp_target(Some(workspace_id)) {
                tab.mcp_scope = TabMcpScope::DetachedLocal;
                tab.clear_mcp_chunk_store();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_manager() -> TabManager {
        let rec = std::env::temp_dir().join("tessel_tab_unit_recovery.tessel");
        let initial = TabSession::new(
            TabId(1),
            None,
            SceneState::new(),
            HistoryStack::new(),
            None,
            rec.clone(),
        );
        TabManager::new(initial, rec)
    }

    #[test]
    fn tab_switching_preserves_independent_scenes_and_marks_dirty_viewport() {
        let mut mgr = make_manager();
        let tab1_id = mgr.active_id();

        let mut scene2 = SceneState::new();
        scene2.mark_modified();
        let tab2_id = mgr
            .open_new_tab(
                Some("ws_a".into()),
                scene2,
                HistoryStack::new(),
                Some(PathBuf::from("/tmp/a.tessel")),
            )
            .unwrap();
        assert_eq!(mgr.active_id(), tab2_id);
        assert_eq!(mgr.len(), 2);

        // Switching back to tab1 marks tab1 dirty_viewport = true so ViewportRenderer resyncs
        mgr.by_id_mut(tab1_id).unwrap().scene.dirty_viewport = false;
        assert!(mgr.select_tab(tab1_id));
        assert_eq!(mgr.active_id(), tab1_id);
        assert!(mgr.active().scene.dirty_viewport);
        assert_eq!(mgr.active().workspace_id(), None);

        // Switching back to tab2 preserves its workspace ownership and file path
        assert!(mgr.select_tab(tab2_id));
        assert_eq!(mgr.active().workspace_id(), Some("ws_a"));
        assert_eq!(mgr.active().title(), "a.tessel");
    }

    #[test]
    fn load_workspace_file_to_gui_never_hijacks_other_workspace_tabs() {
        let mut mgr = make_manager();
        // Create a dirty tab owned by ws_b
        let mut scene_b = SceneState::new();
        scene_b.mark_modified();
        let tab_b = mgr
            .open_new_tab(
                Some("ws_b".into()),
                scene_b,
                HistoryStack::new(),
                Some(PathBuf::from("/tmp/ws_b/hero.tessel")),
            )
            .unwrap();
        mgr.by_id_mut(tab_b).unwrap().scene.mark_modified();
        assert!(mgr.by_id(tab_b).unwrap().is_dirty());
        let uid_b = mgr.by_id(tab_b).unwrap().scene.scene_uid();

        // ws_a loads its own file -> must open a ws_a tab without modifying ws_b's tab!
        let mut scene_a = SceneState::new();
        scene_a.mark_modified();
        let uid_a = scene_a.scene_uid();
        let tab_a = mgr
            .load_workspace_file_to_gui(
                "ws_a",
                PathBuf::from("/tmp/ws_a/crate.tessel"),
                scene_a,
                false,
            )
            .unwrap();
        assert_ne!(tab_a, tab_b);
        assert_eq!(mgr.active_id(), tab_a);
        assert_eq!(mgr.active().workspace_id(), Some("ws_a"));
        assert_eq!(mgr.active().scene.scene_uid(), uid_a);

        // ws_b's tab is 100% untouched (same scene_uid, same file_path, still dirty!)
        let b_after = mgr.by_id(tab_b).unwrap();
        assert_eq!(b_after.workspace_id(), Some("ws_b"));
        assert_eq!(b_after.scene.scene_uid(), uid_b);
        assert!(b_after.is_dirty());

        // Detaching ws_b transitions it to DetachedLocal (never exposed to default None MCP!)
        mgr.detach_workspace("ws_b");
        assert_eq!(
            mgr.by_id(tab_b).unwrap().mcp_scope,
            TabMcpScope::DetachedLocal
        );
        assert_eq!(mgr.by_id(tab_b).unwrap().workspace_id(), None);
        assert!(mgr.by_id(tab_b).unwrap().is_dirty());
    }

    #[test]
    fn close_last_tab_preserves_non_empty_invariant() {
        let mut mgr = make_manager();
        let only_id = mgr.active_id();
        assert!(mgr.close_tab(only_id));
        assert_eq!(mgr.len(), 1);
        assert_ne!(mgr.active_id(), only_id);
    }

    #[test]
    fn detached_local_never_matches_default_mcp_and_dirty_open_does_not_clobber() {
        let mut mgr = make_manager();
        // Close default tab by replacing with a workspace tab after opening it
        let mut ws_scene = SceneState::new();
        ws_scene.mark_modified();
        let ws_tab = mgr
            .open_new_tab(
                Some("ws_secret".into()),
                ws_scene,
                HistoryStack::new(),
                None,
            )
            .unwrap();
        // Close initial default tab so ONLY the workspace tab remains
        let default_id = mgr.tabs()[0].tab_id;
        assert!(mgr.close_tab(default_id));
        assert_eq!(mgr.active_id(), ws_tab);

        // Detach ws_secret -> tab becomes DetachedLocal (SEC-06)
        mgr.detach_workspace("ws_secret");
        assert_eq!(
            mgr.by_id(ws_tab).unwrap().mcp_scope,
            TabMcpScope::DetachedLocal
        );

        // Default (None) MCP request MUST allocate a fresh Default tab instead of reusing DetachedLocal!
        let (target, is_active, created) = mgr.resolve_mcp_target_tab_mut(None).unwrap();
        assert!(!is_active);
        assert!(created);
        assert_ne!(target.tab_id, ws_tab);
        assert_eq!(target.mcp_scope, TabMcpScope::Default);

        // F-01: Re-opening a file that is already open and dirty focuses without overwriting unsaved edits
        let tmp_file =
            std::env::temp_dir().join(format!("tessel_dirty_reopen_{}.tessel", std::process::id()));
        std::fs::write(&tmp_file, b"{}").unwrap();
        let mut edited = SceneState::new();
        edited.mark_modified();
        let opened_id = mgr
            .open_file_in_tab(None, tmp_file.clone(), edited)
            .unwrap();
        mgr.by_id_mut(opened_id).unwrap().scene.mark_modified();
        assert!(mgr.by_id(opened_id).unwrap().is_dirty());
        let uid_before = mgr.by_id(opened_id).unwrap().scene.scene_uid();

        let disk_scene = SceneState::new();
        let reopened_id = mgr
            .open_file_in_tab(None, tmp_file.clone(), disk_scene)
            .unwrap();
        assert_eq!(reopened_id, opened_id);
        assert_eq!(mgr.by_id(opened_id).unwrap().scene.scene_uid(), uid_before);
        assert!(mgr.by_id(opened_id).unwrap().is_dirty());

        let _ = std::fs::remove_file(&tmp_file);
    }

    #[test]
    fn virtual_studio_tab_opens_deduplicates_and_formats_title() {
        let mut mgr = make_manager();
        let parent_id = mgr.active_id();
        let tab = mgr.active_mut();
        let gp_main = tessel_core::GroupPath::studio_group("tower_main").unwrap();
        let gp = gp_main.join("tower").unwrap();
        tab.history
            .execute(
                &mut tab.scene,
                Command::CreateStudioGroup {
                    group_path: gp_main,
                    name: "tower_main".into(),
                    type_file: tessel_core::GroupTypeFile::LowPoly,
                    transform: tessel_core::Transform::default(),
                },
            )
            .unwrap();
        tab.history
            .execute(
                &mut tab.scene,
                Command::CreateStudioGroup {
                    group_path: gp.clone(),
                    name: "tower".into(),
                    type_file: tessel_core::GroupTypeFile::LowPoly,
                    transform: tessel_core::Transform::default(),
                },
            )
            .unwrap();
        tab.history
            .execute(
                &mut tab.scene,
                Command::CreateInStudioChildGroup {
                    child_group_path: gp.clone(),
                    parent_node: None,
                    command: Box::new(Command::CreatePrimitiveMesh {
                        name: "Tower".into(),
                        kind: tessel_core::PrimitiveKind::Cube,
                        size: 1.0,
                        material: tessel_core::PaletteIndex::DEFAULT_ACTIVE,
                    }),
                },
            )
            .unwrap();

        let ext1 = tessel_core::extract_virtual_studio_group(&tab.scene, Some(&gp), None).unwrap();
        let vs_id = mgr.open_virtual_studio_tab(parent_id, ext1).unwrap();
        assert_eq!(mgr.len(), 2);
        assert_eq!(mgr.active_id(), vs_id);
        assert!(mgr.active().is_virtual_studio());
        assert_eq!(mgr.active().mcp_scope, TabMcpScope::DetachedLocal);
        assert_eq!(mgr.active().title(), "VS: tower [Modeling]");

        // Opening the same group again focuses the existing Virtual Studio tab instead of duplicating.
        let parent_scene = mgr.by_id(parent_id).unwrap().scene.clone();
        let ext2 =
            tessel_core::extract_virtual_studio_group(&parent_scene, Some(&gp), None).unwrap();
        let vs_id_2 = mgr.open_virtual_studio_tab(parent_id, ext2).unwrap();
        assert_eq!(vs_id_2, vs_id);
        assert_eq!(mgr.len(), 2);
    }

    #[test]
    fn mf5d_new_project_kinds_separate_tessel_poly_tiers_and_tessel_studio() {
        let (lp_scene, _) = create_project_scene(NewProjectKind::LowPoly).unwrap();
        assert_eq!(lp_scene.single_asset_type_file(), GroupTypeFile::LowPoly);
        assert_eq!(infer_bundle_kind(&lp_scene, None), BundleKind::Asset);
        assert!(!lp_scene.studio_render_config.structural_clay_only);

        let (lmp_scene, _) = create_project_scene(NewProjectKind::LowMidPoly).unwrap();
        assert_eq!(
            lmp_scene.single_asset_type_file(),
            GroupTypeFile::LowMidPoly
        );
        assert_eq!(infer_bundle_kind(&lmp_scene, None), BundleKind::Asset);
        assert_eq!(infer_canvas_origin(&lmp_scene), NewProjectKind::LowMidPoly);

        let (mp_scene, _) = create_project_scene(NewProjectKind::MidPoly).unwrap();
        assert_eq!(mp_scene.single_asset_type_file(), GroupTypeFile::MidPoly);
        assert_eq!(infer_bundle_kind(&mp_scene, None), BundleKind::Asset);
        assert!(!mp_scene.studio_render_config.structural_clay_only);

        let (mhp_scene, _) = create_project_scene(NewProjectKind::MidHighPoly).unwrap();
        assert_eq!(
            mhp_scene.single_asset_type_file(),
            GroupTypeFile::MidHighPoly
        );
        assert_eq!(infer_bundle_kind(&mhp_scene, None), BundleKind::Asset);
        assert_eq!(infer_canvas_origin(&mhp_scene), NewProjectKind::MidHighPoly);

        let (studio_scene, _) = create_project_scene(NewProjectKind::TesselStudio).unwrap();
        assert!(studio_scene.studio_render_config.structural_clay_only);
        assert!(studio_scene.studio_render_config.fog_enabled);
        assert_eq!(infer_bundle_kind(&studio_scene, None), BundleKind::Studio);

        let mut mgr = make_manager();
        let studio_tab_id = mgr
            .open_new_tab(None, studio_scene, HistoryStack::new(), None)
            .unwrap();
        assert_eq!(mgr.active_id(), studio_tab_id);
        assert!(mgr.active().is_studio_workspace());

        let asset_tab_id = mgr
            .open_new_tab(None, mp_scene, HistoryStack::new(), None)
            .unwrap();
        assert_eq!(mgr.active_id(), asset_tab_id);
        assert!(!mgr.active().is_studio_workspace());
    }

    #[test]
    fn pt02_sync_after_external_scene_replace_recomputes_bundle_kind_and_preserves_tier() {
        let mut mgr = make_manager();
        let (studio_scene, _) = create_project_scene(NewProjectKind::TesselStudio).unwrap();
        let tab = mgr.active_mut();
        assert_eq!(tab.bundle_kind, BundleKind::Asset);

        // Replacing an asset tab's scene externally with a Studio scene updates bundle_kind.
        tab.scene = studio_scene;
        tab.sync_after_external_scene_replace();
        assert_eq!(tab.bundle_kind, BundleKind::Studio);
        assert_eq!(tab.inferred_project_kind(), NewProjectKind::TesselStudio);

        // Replacing back externally with a MidHighPoly asset restores BundleKind::Asset and tier.
        let (mhp_scene, _) = create_project_scene(NewProjectKind::MidHighPoly).unwrap();
        tab.scene = mhp_scene;
        tab.sync_after_external_scene_replace();
        assert_eq!(tab.bundle_kind, BundleKind::Asset);
        assert_eq!(tab.character_origin, NewProjectKind::MidHighPoly);
        assert_eq!(tab.inferred_project_kind(), NewProjectKind::MidHighPoly);
    }

    #[test]
    fn issue18_scene_replace_preserves_chunk_store_while_detach_workspace_purges_it() {
        let mut mgr = make_manager();
        mgr.active_mut().mcp_scope = TabMcpScope::Workspace("ws_qa".to_string());
        let job_id = {
            let mut store = mgr.active().mcp_chunk_store.lock().unwrap();
            let desc = store
                .insert_image_for_owner(
                    b"png-bytes",
                    "image/png",
                    "png",
                    16,
                    16,
                    4096,
                    Some("ws_qa"),
                )
                .unwrap();
            desc["job_id"].as_str().unwrap().to_string()
        };

        // Scene replace (e.g. project_new/open) must NOT wipe active screenshot chunks prematurely.
        mgr.active_mut().sync_after_external_scene_replace();
        {
            let mut store = mgr.active().mcp_chunk_store.lock().unwrap();
            assert!(
                store
                    .read_chunk_for_owner(&job_id, 0, Some("ws_qa"))
                    .is_ok(),
                "screenshot chunk job must survive scene replace within its 300s TTL (#18)"
            );
        }

        // Workspace revocation MUST still purge the chunk store (SEC-01).
        mgr.detach_workspace("ws_qa");
        {
            let mut store = mgr.active().mcp_chunk_store.lock().unwrap();
            assert!(store
                .read_chunk_for_owner(&job_id, 0, Some("ws_qa"))
                .is_err());
        }
    }
}
