use std::collections::BTreeMap;
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use tessel_ai::AiProviderKind;
use tessel_core::{EnvironmentSettings, SceneState, SkyPreset, ViewportBackgroundMode};
use tessel_io::{WorkspaceEntry, MAX_ACTIVE_WORKSPACES};
use thiserror::Error;

const MAX_RECENT_PROJECTS: usize = 6;

#[derive(Debug, Error)]
pub enum SettingsError {
    #[error("Failed to create config directory {path}: {source}")]
    CreateDir {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("Failed to serialize settings: {0}")]
    Serialize(#[from] serde_json::Error),
    #[error("Failed to write settings file {path}: {source}")]
    Write {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
}

/// Returns the OS-native default export directory: `<home_dir>/tessel-project`
/// (Linux: `/home/<user>/tessel-project`, macOS: `/Users/<user>/tessel-project`,
/// Windows: `C:\Users\<user>\tessel-project`).
pub fn default_export_dir() -> PathBuf {
    if let Some(user_dirs) = directories::UserDirs::new() {
        return user_dirs.home_dir().join("tessel-project");
    }
    std::env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join("tessel-project")
}

#[derive(Debug, Clone)]
pub struct AppPaths {
    pub config_dir: PathBuf,
    pub settings_file: PathBuf,
    pub recovery_file: PathBuf,
    pub log_file: PathBuf,
}

impl AppPaths {
    pub fn resolve() -> Self {
        let (config_dir, cache_dir) =
            match directories::ProjectDirs::from("org", "fivezombie", "tessel") {
                Some(dirs) => (
                    dirs.config_dir().to_path_buf(),
                    dirs.cache_dir().to_path_buf(),
                ),
                None => {
                    let base = std::env::temp_dir().join("tessel");
                    tracing::warn!(
                        fallback_dir = %base.display(),
                        "OS config/cache directories unavailable; falling back to temp_dir"
                    );
                    (base.join("config"), base.join("cache"))
                }
            };
        let settings_file = config_dir.join("settings.json");
        let recovery_file = cache_dir.join("recovery").join("autosave.tessel");
        let log_file = cache_dir.join("logs").join("tessel.log");
        Self {
            config_dir,
            settings_file,
            recovery_file,
            log_file,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProviderProfile {
    pub model: String,
    pub base_url: String,
}

impl ProviderProfile {
    pub fn default_for(provider: AiProviderKind) -> Self {
        Self {
            model: provider.default_model().into(),
            base_url: provider.default_base_url().into(),
        }
    }
}

/// Studio color palette preset for default `Solid`/`Gradient`/`Checkerboard` backgrounds (`B3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DefaultStudioBgPreset {
    #[default]
    DarkStudio,
    Slate,
    NeutralGray,
    WashiPaper,
}

impl DefaultStudioBgPreset {
    pub const ALL: [Self; 4] = [
        Self::DarkStudio,
        Self::Slate,
        Self::NeutralGray,
        Self::WashiPaper,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::DarkStudio => "Dark Studio",
            Self::Slate => "Slate",
            Self::NeutralGray => "Neutral Gray",
            Self::WashiPaper => "Washi Paper",
        }
    }

    pub fn to_environment_settings(self) -> EnvironmentSettings {
        match self {
            Self::DarkStudio => EnvironmentSettings::dark_studio(),
            Self::Slate => {
                let mut env = EnvironmentSettings::dark_studio();
                env.background_color = [0.11, 0.13, 0.17];
                env.background_secondary_color = [0.18, 0.21, 0.27];
                env
            }
            Self::NeutralGray => EnvironmentSettings::neutral_gray(),
            Self::WashiPaper => EnvironmentSettings::washi_paper(),
        }
    }
}

/// Default viewport background preference applied when creating a new scene (`B3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct DefaultViewportBackground {
    #[serde(default)]
    pub mode: ViewportBackgroundMode,
    #[serde(default)]
    pub studio_preset: DefaultStudioBgPreset,
    #[serde(default)]
    pub sky_preset: SkyPreset,
}

impl DefaultViewportBackground {
    pub fn to_environment_settings(self) -> EnvironmentSettings {
        let mut env = self.studio_preset.to_environment_settings();
        env.background_mode = self.mode;
        if self.mode == ViewportBackgroundMode::Sky {
            let sky = if self.sky_preset == SkyPreset::Custom {
                SkyPreset::Daylight
            } else {
                self.sky_preset
            };
            env.apply_sky_preset(sky);
        }
        env
    }
}

/// Active tab in the right-hand Inspector sidebar (`UL3`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum InspectorTab {
    #[default]
    Scene,
    Properties,
    World,
    Ai,
}

impl InspectorTab {
    pub const ALL: [Self; 4] = [Self::Scene, Self::Properties, Self::World, Self::Ai];

    pub fn label(self) -> &'static str {
        match self {
            Self::Scene => "Scene",
            Self::Properties => "Properties",
            Self::World => "World",
            Self::Ai => "AI",
        }
    }
}

/// One-click workspace layout presets in `View → Workspace Presets` (`UL1`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UiWorkspacePreset {
    Default,
    Modeling,
    StudioAssembly,
    CleanViewport,
}

impl UiWorkspacePreset {
    pub const ALL: [Self; 4] = [
        Self::Default,
        Self::Modeling,
        Self::StudioAssembly,
        Self::CleanViewport,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Default => "Default",
            Self::Modeling => "Modeling",
            Self::StudioAssembly => "Studio Assembly",
            Self::CleanViewport => "Clean Viewport",
        }
    }
}

use tessel_core::math::default_true;

/// Persistent panel, sidebar, and viewport overlay visibility settings (`UL1`–`UL4`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct UiVisibilitySettings {
    #[serde(default = "default_true")]
    pub left_toolbar: bool,
    #[serde(default = "default_true")]
    pub left_toolbar_compact: bool,
    #[serde(default = "default_true")]
    pub right_sidebar: bool,
    #[serde(default)]
    pub active_inspector_tab: InspectorTab,
    #[serde(default = "default_true")]
    pub panel_outliner: bool,
    #[serde(default = "default_true")]
    pub panel_transform_material: bool,
    #[serde(default = "default_true")]
    pub panel_palette: bool,
    #[serde(default = "default_true")]
    pub panel_camera: bool,
    #[serde(default = "default_true")]
    pub panel_lighting: bool,
    #[serde(default = "default_true")]
    pub panel_environment_grid: bool,
    #[serde(default = "default_true")]
    pub panel_direct_ai: bool,
    #[serde(default = "default_true")]
    pub animation_timeline: bool,
    #[serde(default = "default_true")]
    pub status_bar: bool,
    #[serde(default = "default_true")]
    pub viewport_hud: bool,
    #[serde(default = "default_true")]
    pub camera_helper_dock: bool,
    #[serde(default = "default_true")]
    pub transform_gizmo: bool,
    #[serde(default = "default_true")]
    pub grid_and_axis: bool,
    #[serde(default = "default_true")]
    pub sun_camera_gadgets: bool,
    #[serde(default = "default_true")]
    pub light_gizmos: bool,
}

impl Default for UiVisibilitySettings {
    fn default() -> Self {
        Self {
            left_toolbar: true,
            left_toolbar_compact: true,
            right_sidebar: true,
            active_inspector_tab: InspectorTab::Scene,
            panel_outliner: true,
            panel_transform_material: true,
            panel_palette: true,
            panel_camera: true,
            panel_lighting: true,
            panel_environment_grid: true,
            panel_direct_ai: true,
            animation_timeline: true,
            status_bar: true,
            viewport_hud: true,
            camera_helper_dock: true,
            transform_gizmo: true,
            grid_and_axis: true,
            sun_camera_gadgets: true,
            light_gizmos: true,
        }
    }
}

impl UiVisibilitySettings {
    /// Applies a one-click workspace layout preset (`UL1`).
    pub fn apply_preset(&mut self, preset: UiWorkspacePreset) {
        match preset {
            UiWorkspacePreset::Default => {
                *self = Self::default();
            }
            UiWorkspacePreset::Modeling => {
                self.left_toolbar = true;
                self.left_toolbar_compact = true;
                self.right_sidebar = true;
                self.active_inspector_tab = InspectorTab::Properties;
                self.panel_outliner = true;
                self.panel_transform_material = true;
                self.panel_palette = true;
                self.panel_camera = false;
                self.panel_lighting = false;
                self.panel_environment_grid = false;
                self.panel_direct_ai = false;
                self.animation_timeline = false;
                self.status_bar = true;
                self.viewport_hud = true;
                self.camera_helper_dock = false;
                self.transform_gizmo = true;
                self.grid_and_axis = true;
                self.sun_camera_gadgets = false;
                self.light_gizmos = false;
            }
            UiWorkspacePreset::StudioAssembly => {
                self.left_toolbar = true;
                self.left_toolbar_compact = false;
                self.right_sidebar = true;
                self.active_inspector_tab = InspectorTab::Scene;
                self.panel_outliner = true;
                self.panel_transform_material = true;
                self.panel_palette = false;
                self.panel_camera = true;
                self.panel_lighting = true;
                self.panel_environment_grid = true;
                self.panel_direct_ai = true;
                self.animation_timeline = false;
                self.status_bar = true;
                self.viewport_hud = true;
                self.camera_helper_dock = true;
                self.transform_gizmo = true;
                self.grid_and_axis = true;
                self.sun_camera_gadgets = true;
                self.light_gizmos = true;
            }
            UiWorkspacePreset::CleanViewport => {
                self.left_toolbar = false;
                self.right_sidebar = false;
                self.animation_timeline = false;
                self.status_bar = false;
                self.viewport_hud = false;
                self.camera_helper_dock = false;
                self.transform_gizmo = true;
                self.grid_and_axis = true;
                self.sun_camera_gadgets = false;
                self.light_gizmos = false;
            }
        }
    }
}

/// Non-secret user settings persisted to `<config_dir>/settings.json`.
/// API keys are stored separately in the OS Keyring.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSettings {
    pub ai_provider: AiProviderKind,
    pub ai_model: String,
    pub ai_base_url: String,
    #[serde(default)]
    pub provider_profiles: BTreeMap<AiProviderKind, ProviderProfile>,
    pub allowed_export_dir: PathBuf,
    pub recent_projects: Vec<PathBuf>,
    #[serde(default)]
    pub workspaces: Vec<WorkspaceEntry>,
    #[serde(default)]
    pub default_viewport_background: DefaultViewportBackground,
    #[serde(default)]
    pub ui_visibility: UiVisibilitySettings,
}

impl Default for AppSettings {
    fn default() -> Self {
        let allowed_export_dir = default_export_dir();
        let mut provider_profiles = BTreeMap::new();
        for kind in AiProviderKind::ALL {
            provider_profiles.insert(kind, ProviderProfile::default_for(kind));
        }
        Self {
            ai_provider: AiProviderKind::OpenAi,
            ai_model: AiProviderKind::OpenAi.default_model().into(),
            ai_base_url: AiProviderKind::OpenAi.default_base_url().into(),
            provider_profiles,
            allowed_export_dir,
            recent_projects: Vec::new(),
            workspaces: Vec::new(),
            default_viewport_background: DefaultViewportBackground::default(),
            ui_visibility: UiVisibilitySettings::default(),
        }
    }
}

const MAX_SETTINGS_JSON_BYTES: u64 = 1024 * 1024;
const MAX_MCP_TOKEN_BYTES: u64 = 4096;

fn read_bounded_regular_text_file(
    path: &std::path::Path,
    max_bytes: u64,
    label: &str,
) -> Option<String> {
    use std::io::Read;
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        tracing::warn!(
            path = %path.display(),
            "Refusing to read non-regular or symlinked {label}"
        );
        return None;
    }
    if meta.len() > max_bytes {
        tracing::warn!(
            path = %path.display(),
            bytes = meta.len(),
            max_bytes,
            "Refusing to read oversized {label}"
        );
        return None;
    }
    #[cfg(unix)]
    let file = {
        use std::os::unix::fs::OpenOptionsExt;
        fs::OpenOptions::new()
            .read(true)
            .custom_flags(unix_o_nofollow())
            .open(path)
            .ok()?
    };
    #[cfg(not(unix))]
    let file = fs::File::open(path).ok()?;
    let fd_meta = file.metadata().ok()?;
    if !fd_meta.is_file() {
        tracing::warn!(
            path = %path.display(),
            "Refusing to read non-regular {label} descriptor"
        );
        return None;
    }
    let mut raw = String::new();
    let n = file
        .take(max_bytes.saturating_add(1))
        .read_to_string(&mut raw)
        .ok()?;
    if n as u64 > max_bytes {
        tracing::warn!(
            path = %path.display(),
            max_bytes,
            "Refusing to read oversized {label}"
        );
        return None;
    }
    Some(raw)
}

impl AppSettings {
    pub fn load(paths: &AppPaths) -> Self {
        let Some(raw) = read_bounded_regular_text_file(
            &paths.settings_file,
            MAX_SETTINGS_JSON_BYTES,
            "settings.json",
        ) else {
            return Self::default();
        };
        let parsed_val = serde_json::from_str::<serde_json::Value>(&raw).map(|mut val| {
            if let Some(obj) = val.as_object_mut() {
                if obj.get("ai_provider").and_then(serde_json::Value::as_str) == Some("Ollama") {
                    tracing::warn!("Migrating legacy Ollama provider in settings.json to OpenAi");
                    obj.insert("ai_provider".into(), serde_json::json!("OpenAi"));
                    obj.insert(
                        "ai_model".into(),
                        serde_json::json!(AiProviderKind::OpenAi.default_model()),
                    );
                    obj.insert(
                        "ai_base_url".into(),
                        serde_json::json!(AiProviderKind::OpenAi.default_base_url()),
                    );
                }
                if let Some(profiles) = obj
                    .get_mut("provider_profiles")
                    .and_then(serde_json::Value::as_object_mut)
                {
                    profiles.remove("Ollama");
                }
            }
            val
        });
        match parsed_val.and_then(serde_json::from_value::<Self>) {
            Ok(mut loaded) => {
                let trimmed = loaded.ai_base_url.trim();
                if !trimmed.is_empty()
                    && !trimmed.starts_with("http://")
                    && !trimmed.starts_with("https://")
                {
                    tracing::warn!(
                        base_url = trimmed,
                        "Invalid ai_base_url scheme in settings.json; resetting to provider default"
                    );
                    loaded.ai_base_url = loaded.ai_provider.default_base_url().into();
                }
                for (&provider, profile) in &mut loaded.provider_profiles {
                    let pt = profile.base_url.trim();
                    if !pt.is_empty() && !pt.starts_with("http://") && !pt.starts_with("https://") {
                        profile.base_url = provider.default_base_url().into();
                    }
                }
                loaded.workspaces = sanitize_loaded_workspaces(loaded.workspaces);
                loaded
            }
            Err(err) => {
                tracing::error!(
                    path = %paths.settings_file.display(),
                    "Corrupt settings.json ({err}); backing up to settings.json.corrupt and using defaults"
                );
                let backup = paths.settings_file.with_extension("json.corrupt");
                backup_corrupt_settings(&backup, &raw);
                Self::default()
            }
        }
    }

    pub fn save(&self, paths: &AppPaths) -> Result<(), SettingsError> {
        use std::io::Write;
        fs::create_dir_all(&paths.config_dir).map_err(|source| SettingsError::CreateDir {
            path: paths.config_dir.clone(),
            source,
        })?;
        let json = serde_json::to_string_pretty(self)?;
        static SAVE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let seq = SAVE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let tmp_path = paths
            .config_dir
            .join(format!(".settings.json.tmp.{}.{seq}", std::process::id()));
        let write_res: std::io::Result<()> = (|| {
            let mut opts = fs::OpenOptions::new();
            opts.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            let mut file = opts.open(&tmp_path)?;
            file.write_all(json.as_bytes())?;
            file.sync_all()?;
            drop(file);
            fs::rename(&tmp_path, &paths.settings_file)?;
            Ok(())
        })();
        if let Err(source) = write_res {
            let _ = fs::remove_file(&tmp_path);
            return Err(SettingsError::Write {
                path: paths.settings_file.clone(),
                source,
            });
        }
        Ok(())
    }

    pub fn profile_for(&self, provider: AiProviderKind) -> ProviderProfile {
        self.provider_profiles
            .get(&provider)
            .cloned()
            .unwrap_or_else(|| ProviderProfile::default_for(provider))
    }

    pub fn set_profile(&mut self, provider: AiProviderKind, profile: ProviderProfile) {
        self.provider_profiles.insert(provider, profile);
    }

    pub fn apply_default_environment(&self, scene: &mut SceneState) {
        scene.environment = self.default_viewport_background.to_environment_settings();
    }

    pub fn record_recent_project(&mut self, path: PathBuf) {
        let path = fs::canonicalize(&path).unwrap_or(path);
        self.recent_projects.retain(|p| p != &path);
        self.recent_projects.insert(0, path);
        self.recent_projects.truncate(MAX_RECENT_PROJECTS);
    }

    pub fn add_workspace(&mut self, root_dir: PathBuf) -> Result<WorkspaceEntry, String> {
        let canon_dir = fs::canonicalize(&root_dir)
            .map_err(|e| format!("Workspace folder is not accessible: {e}"))?;
        if !canon_dir.is_dir() {
            return Err("Workspace path must be an existing directory.".into());
        }
        if self.workspaces.iter().any(|w| w.root_dir == canon_dir) {
            return Err("Workspace folder is already registered.".into());
        }
        if self.workspaces.len() >= MAX_ACTIVE_WORKSPACES {
            return Err(format!(
                "Maximum of {MAX_ACTIVE_WORKSPACES} active workspaces reached."
            ));
        }
        let name = canon_dir
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("workspace")
            .to_string();
        let raw_token = tessel_ai::mcp::http::generate_local_token();
        let id = format!("ws_{}", raw_token.trim_start_matches("tsl_"));
        let entry = WorkspaceEntry {
            id,
            name,
            root_dir: canon_dir,
        };
        self.workspaces.push(entry.clone());
        tracing::info!(
            action = "workspace_add",
            workspace_name = %entry.name,
            "Authorized MCP workspace"
        );
        Ok(entry)
    }

    pub fn remove_workspace(&mut self, id: &str) -> bool {
        let removed_name = self
            .workspaces
            .iter()
            .find(|w| w.id == id)
            .map(|w| w.name.clone());
        let before = self.workspaces.len();
        self.workspaces.retain(|w| w.id != id);
        let removed = self.workspaces.len() != before;
        if let Some(name) = removed_name {
            tracing::info!(
                action = "workspace_remove",
                workspace_name = %name,
                "Revoked MCP workspace"
            );
        }
        removed
    }
}

fn sanitize_loaded_workspaces(raw: Vec<WorkspaceEntry>) -> Vec<WorkspaceEntry> {
    let mut seen_ids = std::collections::BTreeSet::new();
    let mut seen_dirs = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    let mut dropped = 0usize;
    for ws in raw {
        let id = ws.id.trim().to_string();
        if id.is_empty() || id.len() > 128 || id.chars().any(char::is_control) {
            dropped += 1;
            continue;
        }
        let Ok(canon_dir) = fs::canonicalize(&ws.root_dir) else {
            dropped += 1;
            continue;
        };
        if !canon_dir.is_dir() {
            dropped += 1;
            continue;
        }
        if !seen_ids.insert(id.clone()) || !seen_dirs.insert(canon_dir.clone()) {
            dropped += 1;
            continue;
        }
        if out.len() >= MAX_ACTIVE_WORKSPACES {
            dropped += 1;
            continue;
        }
        let clean_name = ws.name.trim();
        let name = if clean_name.is_empty() || clean_name.chars().any(char::is_control) {
            canon_dir
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("workspace")
                .to_string()
        } else {
            clean_name.to_string()
        };
        out.push(WorkspaceEntry {
            id,
            name,
            root_dir: canon_dir,
        });
    }
    if dropped > 0 {
        tracing::warn!(
            dropped,
            kept = out.len(),
            "Filtered invalid, duplicate, or excess workspaces from settings.json"
        );
    }
    out
}

fn keyring_account(provider: AiProviderKind) -> &'static str {
    match provider {
        AiProviderKind::OpenAi => "direct_ai_openai",
        AiProviderKind::Gemini => "direct_ai_gemini",
        AiProviderKind::Anthropic => "direct_ai_anthropic",
    }
}

pub fn load_api_key_from_keyring(provider: AiProviderKind) -> String {
    let entry = match keyring::Entry::new("tessel", keyring_account(provider)) {
        Ok(e) => e,
        Err(err) => {
            tracing::warn!(
                provider = ?provider,
                error = %err,
                "Failed to open OS keyring entry for Direct AI provider"
            );
            return String::new();
        }
    };
    match entry.get_password() {
        Ok(key) => key,
        Err(keyring::Error::NoEntry) => String::new(),
        Err(err) => {
            tracing::warn!(
                provider = ?provider,
                error = %err,
                "Failed to read Direct AI API key from OS keyring"
            );
            String::new()
        }
    }
}

pub fn save_api_key_to_keyring(provider: AiProviderKind, key: &str) -> Result<(), String> {
    let entry =
        keyring::Entry::new("tessel", keyring_account(provider)).map_err(|e| e.to_string())?;
    if key.trim().is_empty() {
        let _ = entry.delete_credential();
        Ok(())
    } else {
        entry.set_password(key.trim()).map_err(|e| e.to_string())
    }
}

fn mcp_token_file(paths: &AppPaths) -> PathBuf {
    paths.config_dir.join("mcp_token")
}

fn backup_corrupt_settings(backup: &std::path::Path, raw: &str) {
    use std::io::Write;
    if let Ok(meta) = fs::symlink_metadata(backup) {
        if meta.file_type().is_symlink() || !meta.is_file() {
            tracing::warn!(
                path = %backup.display(),
                "Refusing to overwrite non-regular or symlinked corrupt settings backup"
            );
            return;
        }
    }
    let Some(parent) = backup.parent() else {
        return;
    };
    static BACKUP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = BACKUP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp_path = parent.join(format!(
        ".settings.json.corrupt.tmp.{}.{seq}",
        std::process::id()
    ));
    let write_res: std::io::Result<()> = (|| {
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.custom_flags(unix_o_nofollow()).mode(0o600);
        }
        let mut file = opts.open(&tmp_path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(raw.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp_path, backup)?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        tracing::warn!(
            path = %backup.display(),
            error = %err,
            "Failed to safely back up corrupt settings.json"
        );
    }
}

#[cfg(unix)]
const fn unix_o_nofollow() -> i32 {
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        any(
            target_arch = "arm",
            target_arch = "aarch64",
            target_arch = "powerpc",
            target_arch = "powerpc64"
        )
    ))]
    {
        0o100_000
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        not(any(
            target_arch = "arm",
            target_arch = "aarch64",
            target_arch = "powerpc",
            target_arch = "powerpc64"
        ))
    ))]
    {
        0o400_000
    }
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    {
        0x0100
    }
    #[cfg(not(any(
        target_os = "linux",
        target_os = "android",
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    )))]
    {
        0
    }
}

fn read_mcp_token_file(path: &std::path::Path) -> Option<String> {
    read_bounded_regular_text_file(path, MAX_MCP_TOKEN_BYTES, "MCP token file")
}

/// Loads the persistent Live MCP bearer token (OS Keyring or `<config_dir>/mcp_token`),
/// creating and saving one only on first use so the token stays stable across restarts.
pub fn load_or_create_mcp_token(paths: &AppPaths) -> String {
    #[cfg(not(test))]
    if let Ok(entry) = keyring::Entry::new("tessel", "mcp_live_token") {
        if let Ok(tok) = entry.get_password() {
            let trimmed = tok.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    if let Some(raw) = read_mcp_token_file(&mcp_token_file(paths)) {
        let trimmed = raw.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    let token = tessel_ai::mcp::http::generate_local_token();
    if let Err(err) = save_mcp_token(paths, &token) {
        tracing::warn!(error = %err, "Failed to persist initial MCP token");
    }
    token
}

/// Rotates the persistent Live MCP bearer token on explicit user request (`TE-02`).
///
/// Only returns the new token when persistence succeeds so callers never display or
/// install an unpersisted token on disk failure.
pub fn rotate_mcp_token(paths: &AppPaths) -> Result<String, String> {
    let token = tessel_ai::mcp::http::generate_local_token();
    save_mcp_token(paths, &token)?;
    Ok(token)
}

fn save_mcp_token(paths: &AppPaths, token: &str) -> Result<(), String> {
    #[cfg(not(test))]
    if let Ok(entry) = keyring::Entry::new("tessel", "mcp_live_token") {
        if entry.set_password(token).is_ok() {
            let _ = fs::remove_file(mcp_token_file(paths));
            return Ok(());
        }
    }
    let token_path = mcp_token_file(paths);
    if let Ok(meta) = fs::symlink_metadata(&token_path) {
        if meta.file_type().is_symlink() || !meta.is_file() {
            tracing::warn!(
                path = %token_path.display(),
                "Refusing to overwrite non-regular or symlinked MCP token file"
            );
            return Err(format!(
                "Refusing to overwrite non-regular or symlinked MCP token file: {}",
                token_path.display()
            ));
        }
    }
    if let Some(parent) = token_path.parent() {
        fs::create_dir_all(parent).map_err(|err| {
            tracing::warn!(
                path = %parent.display(),
                error = %err,
                "Failed to create MCP token directory"
            );
            format!("Failed to create MCP token directory: {err}")
        })?;
    }
    use std::io::Write;
    static TOKEN_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let seq = TOKEN_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp_path = paths
        .config_dir
        .join(format!(".mcp-token.tmp.{}.{seq}", std::process::id()));
    let write_res: std::io::Result<()> = (|| {
        let mut opts = fs::OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.custom_flags(unix_o_nofollow()).mode(0o600);
        }
        let mut file = opts.open(&tmp_path)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(token.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&tmp_path, &token_path)?;
        Ok(())
    })();
    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        tracing::warn!(
            path = %token_path.display(),
            error = %err,
            "Failed to atomically write MCP token file"
        );
        return Err(format!("Failed to persist MCP token: {err}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mcp_token_persists_until_explicitly_rotated() {
        let dir = std::env::temp_dir().join("tessel_mcp_token_persist_test");
        let _ = fs::remove_dir_all(&dir);
        let paths = AppPaths {
            config_dir: dir.clone(),
            settings_file: dir.join("settings.json"),
            recovery_file: dir.join("autosave.tessel"),
            log_file: dir.join("tessel.log"),
        };

        let first = load_or_create_mcp_token(&paths);
        assert!(first.starts_with("tsl_"));
        let second = load_or_create_mcp_token(&paths);
        assert_eq!(first, second);

        let rotated = rotate_mcp_token(&paths).unwrap();
        assert_ne!(first, rotated);
        assert_eq!(load_or_create_mcp_token(&paths), rotated);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn te02_rotate_mcp_token_returns_error_on_unwritable_path_and_backup_skips_symlink() {
        let dir = std::env::temp_dir().join(format!("tessel_te02_test_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        // 1. rotate_mcp_token returns Err when config_dir is a regular file (unwritable).
        let blocking_file = dir.join("not_a_dir");
        fs::write(&blocking_file, b"occupied").unwrap();
        let bad_paths = AppPaths {
            config_dir: blocking_file.clone(),
            settings_file: blocking_file.join("settings.json"),
            recovery_file: dir.join("autosave.tessel"),
            log_file: dir.join("tessel.log"),
        };
        assert!(rotate_mcp_token(&bad_paths).is_err());

        // 2. Atomic token write enforces 0o600 permissions on Unix and refuses symlink targets.
        let ok_dir = dir.join("ok_cfg");
        let ok_paths = AppPaths {
            config_dir: ok_dir.clone(),
            settings_file: ok_dir.join("settings.json"),
            recovery_file: dir.join("autosave.tessel"),
            log_file: dir.join("tessel.log"),
        };
        let rotated = rotate_mcp_token(&ok_paths).unwrap();
        assert!(rotated.starts_with("tsl_"));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(mcp_token_file(&ok_paths))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);

            // Corrupt settings backup must not follow or overwrite a symlinked backup target.
            let victim = dir.join("victim.txt");
            fs::write(&victim, "keep-me").unwrap();
            let backup_link = ok_paths.settings_file.with_extension("json.corrupt");
            std::os::unix::fs::symlink(&victim, &backup_link).unwrap();
            fs::write(&ok_paths.settings_file, "{not valid json").unwrap();
            let _ = AppSettings::load(&ok_paths);
            assert_eq!(fs::read_to_string(&victim).unwrap(), "keep-me");
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn save_returns_error_when_config_dir_is_an_existing_file() {
        let dir = std::env::temp_dir().join("tessel_settings_save_err_test");
        let _ = fs::remove_dir_all(&dir);
        let _ = fs::create_dir_all(&dir);
        let blocking_file = dir.join("not_a_dir");
        fs::write(&blocking_file, b"occupied").unwrap();

        let paths = AppPaths {
            config_dir: blocking_file.clone(),
            settings_file: blocking_file.join("settings.json"),
            recovery_file: dir.join("autosave.tessel"),
            log_file: dir.join("tessel.log"),
        };

        let err = AppSettings::default().save(&paths).unwrap_err();
        assert!(matches!(err, SettingsError::CreateDir { .. }));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn workspaces_enforce_max_limit_and_serde_default() {
        let legacy_json = r#"{
            "ai_provider": "OpenAi",
            "ai_model": "gpt-4o-mini",
            "ai_base_url": "https://api.openai.com/v1/chat/completions",
            "allowed_export_dir": "/tmp/exports",
            "recent_projects": []
        }"#;
        let mut settings: AppSettings = serde_json::from_str(legacy_json).unwrap();
        assert!(settings.workspaces.is_empty());

        let base = std::env::temp_dir().join(format!("tessel_ws_limit_{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        for i in 0..4 {
            let dir = base.join(format!("ws_{i}"));
            fs::create_dir_all(&dir).unwrap();
            let res = settings.add_workspace(dir);
            if i < MAX_ACTIVE_WORKSPACES {
                let entry = res.unwrap();
                assert!(entry.id.starts_with("ws_"));
            } else {
                assert!(res.is_err());
            }
        }
        assert_eq!(settings.workspaces.len(), MAX_ACTIVE_WORKSPACES);

        let first_id = settings.workspaces[0].id.clone();
        assert!(settings.remove_workspace(&first_id));
        assert_eq!(settings.workspaces.len(), MAX_ACTIVE_WORKSPACES - 1);

        // F-08 / SEC-11: non-directory file rejected by add_workspace
        let regular_file = base.join("not_a_folder.txt");
        fs::write(&regular_file, b"file").unwrap();
        assert!(settings.add_workspace(regular_file.clone()).is_err());

        // F-08 / SEC-11: AppSettings::load filters invalid, duplicate, non-dir, and excess workspaces
        let cfg_dir = base.join("cfg");
        let paths = AppPaths {
            config_dir: cfg_dir.clone(),
            settings_file: cfg_dir.join("settings.json"),
            recovery_file: base.join("autosave.tessel"),
            log_file: base.join("tessel.log"),
        };
        let ws0 = base.join("ws_0");
        let ws1 = base.join("ws_1");
        let ws2 = base.join("ws_2");
        let ws3 = base.join("ws_3");
        let crafted = serde_json::json!({
            "ai_provider": "OpenAi",
            "ai_model": "gpt-4o-mini",
            "ai_base_url": "https://api.openai.com/v1/chat/completions",
            "allowed_export_dir": "/tmp/exports",
            "recent_projects": [],
            "workspaces": [
                { "id": "", "name": "empty", "root_dir": ws0 },
                { "id": "ws_file", "name": "file", "root_dir": regular_file },
                { "id": "ws_good_0", "name": "g0", "root_dir": ws0 },
                { "id": "ws_good_0", "name": "dup_id", "root_dir": ws1 },
                { "id": "ws_dup_dir", "name": "dup_dir", "root_dir": ws0 },
                { "id": "ws_good_1", "name": "g1", "root_dir": ws1 },
                { "id": "ws_good_2", "name": "g2", "root_dir": ws2 },
                { "id": "ws_excess_3", "name": "g3", "root_dir": ws3 }
            ]
        });
        fs::create_dir_all(&cfg_dir).unwrap();
        fs::write(&paths.settings_file, crafted.to_string()).unwrap();
        let loaded = AppSettings::load(&paths);
        assert_eq!(loaded.workspaces.len(), MAX_ACTIVE_WORKSPACES);
        assert_eq!(loaded.workspaces[0].id, "ws_good_0");
        assert_eq!(loaded.workspaces[1].id, "ws_good_1");
        assert_eq!(loaded.workspaces[2].id, "ws_good_2");

        // SEC-04 / F-08: atomic save succeeds and preserves 0o600 permissions on Unix
        loaded.save(&paths).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&paths.settings_file)
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn default_viewport_background_roundtrip_and_apply() {
        let settings = AppSettings {
            default_viewport_background: DefaultViewportBackground {
                mode: ViewportBackgroundMode::Sky,
                studio_preset: DefaultStudioBgPreset::Slate,
                sky_preset: SkyPreset::Sunset,
            },
            ..Default::default()
        };
        let mut scene = SceneState::new();
        settings.apply_default_environment(&mut scene);
        assert_eq!(
            scene.environment.background_mode,
            ViewportBackgroundMode::Sky
        );
        assert_eq!(scene.environment.sky_preset, SkyPreset::Sunset);

        let json = serde_json::to_string(&settings).unwrap();
        let decoded: AppSettings = serde_json::from_str(&json).unwrap();
        assert_eq!(
            decoded.default_viewport_background,
            settings.default_viewport_background
        );

        // Backward compatibility: older settings.json without default_viewport_background
        let legacy_json = serde_json::json!({
            "ai_provider": "OpenAi",
            "ai_model": "gpt-4o-mini",
            "ai_base_url": "https://api.openai.com/v1/chat/completions",
            "allowed_export_dir": "/tmp/exports",
            "recent_projects": []
        });
        let legacy: AppSettings = serde_json::from_value(legacy_json).unwrap();
        assert_eq!(
            legacy.default_viewport_background,
            DefaultViewportBackground::default()
        );

        // All studio presets produce valid EnvironmentSettings
        for preset in DefaultStudioBgPreset::ALL {
            assert!(preset.to_environment_settings().validated().is_ok());
        }
    }

    #[test]
    fn ul1_ui_visibility_settings_roundtrip_legacy_and_presets() {
        let legacy_json = serde_json::json!({
            "ai_provider": "OpenAi",
            "ai_model": "gpt-4o-mini",
            "ai_base_url": "https://api.openai.com/v1/chat/completions",
            "allowed_export_dir": "/tmp/exports",
            "recent_projects": []
        });
        let legacy: AppSettings = serde_json::from_value(legacy_json).unwrap();
        assert_eq!(legacy.ui_visibility, UiVisibilitySettings::default());
        assert!(legacy.ui_visibility.left_toolbar);
        assert!(legacy.ui_visibility.right_sidebar);
        assert!(legacy.ui_visibility.viewport_hud);

        let mut vis = UiVisibilitySettings::default();
        vis.apply_preset(UiWorkspacePreset::CleanViewport);
        assert!(!vis.left_toolbar);
        assert!(!vis.right_sidebar);
        assert!(!vis.viewport_hud);
        assert!(!vis.status_bar);

        vis.apply_preset(UiWorkspacePreset::Modeling);
        assert!(vis.left_toolbar);
        assert!(vis.right_sidebar);
        assert_eq!(vis.active_inspector_tab, InspectorTab::Properties);
        assert!(!vis.panel_direct_ai);

        vis.apply_preset(UiWorkspacePreset::Default);
        assert_eq!(vis, UiVisibilitySettings::default());
    }

    #[test]
    fn d23_02_settings_and_mcp_token_readers_enforce_size_cap_and_reject_symlinks() {
        let dir = std::env::temp_dir().join(format!("tessel_d23_02_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let paths = AppPaths {
            config_dir: dir.clone(),
            settings_file: dir.join("settings.json"),
            recovery_file: dir.join("recovery.tessel"),
            log_file: dir.join("tessel.log"),
        };

        // Oversized MCP token file is rejected instead of reading unbounded bytes.
        let big_token = "a".repeat((MAX_MCP_TOKEN_BYTES as usize) + 64);
        fs::write(mcp_token_file(&paths), big_token).unwrap();
        assert_eq!(read_mcp_token_file(&mcp_token_file(&paths)), None);

        // Oversized settings.json falls back safely to defaults.
        let big_settings = " ".repeat((MAX_SETTINGS_JSON_BYTES as usize) + 64);
        fs::write(&paths.settings_file, big_settings).unwrap();
        let loaded = AppSettings::load(&paths);
        assert_eq!(loaded.ai_provider, AppSettings::default().ai_provider);

        #[cfg(unix)]
        {
            let target = dir.join("real_settings.json");
            fs::write(&target, "{}").unwrap();
            let _ = fs::remove_file(&paths.settings_file);
            std::os::unix::fs::symlink(&target, &paths.settings_file).unwrap();
            assert_eq!(
                read_bounded_regular_text_file(
                    &paths.settings_file,
                    MAX_SETTINGS_JSON_BYTES,
                    "settings.json"
                ),
                None
            );
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_ollama_settings_migrates_safely_to_openai() {
        let dir = std::env::temp_dir().join(format!("tessel_ollama_mig_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let paths = AppPaths {
            config_dir: dir.clone(),
            settings_file: dir.join("settings.json"),
            recovery_file: dir.join("recovery.tessel"),
            log_file: dir.join("tessel.log"),
        };
        let legacy = serde_json::json!({
            "ai_provider": "Ollama",
            "ai_model": "llama3.2",
            "ai_base_url": "http://127.0.0.1:11434/v1/chat/completions",
            "provider_profiles": {
                "Ollama": { "model": "llama3.2", "base_url": "http://127.0.0.1:11434/v1/chat/completions" },
                "Gemini": { "model": "gemini-2.5-flash", "base_url": "https://generativelanguage.googleapis.com/v1beta" }
            },
            "allowed_export_dir": "/tmp/exports",
            "recent_projects": ["/tmp/demo.tessel"]
        });
        fs::write(&paths.settings_file, legacy.to_string()).unwrap();

        let loaded = AppSettings::load(&paths);
        assert_eq!(loaded.ai_provider, AiProviderKind::OpenAi);
        assert_eq!(loaded.ai_model, AiProviderKind::OpenAi.default_model());
        assert_eq!(
            loaded.ai_base_url,
            AiProviderKind::OpenAi.default_base_url()
        );
        assert_eq!(
            loaded.recent_projects,
            vec![PathBuf::from("/tmp/demo.tessel")]
        );
        assert!(!paths.settings_file.with_extension("json.corrupt").exists());

        let _ = fs::remove_dir_all(&dir);
    }
}
