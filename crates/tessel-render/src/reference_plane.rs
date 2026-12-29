//! Editor-only 3D reference image plane pass (`E7`).
//!
//! Loads user-specified reference images safely from disk (rejecting symlinks, non-regular files,
//! payloads above `MAX_REF_PLANE_BYTES`, and decoded dimensions above `MAX_REF_PLANE_DIM`),
//! caches GPU textures keyed by `(path, file_len, modified_ns)`, and renders double-sided,
//! alpha-blended vertical quads depth-tested against 3D scene geometry (`LessEqual`, no depth write).

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::io::Read as _;
use std::path::{Component, Path, PathBuf};
use std::time::UNIX_EPOCH;

use bytemuck::{Pod, Zeroable};
use glam::Vec3;
use tessel_core::ReferenceImagePlane;
use thiserror::Error;
use wgpu::util::DeviceExt;

use crate::shaders;
use crate::vertex::CameraUniform;

/// Maximum compressed file size read for a single reference image plane (32 MiB).
pub const MAX_REF_PLANE_BYTES: u64 = 32 * 1024 * 1024;
/// Maximum decoded width or height in pixels for a reference image plane.
pub const MAX_REF_PLANE_DIM: u32 = 4096;
/// Maximum decoded pixel allocation permitted by `image::Limits` (256 MiB).
pub const MAX_REF_PLANE_DECODE_ALLOC_BYTES: u64 = 256 * 1024 * 1024;
/// Maximum number of reference image planes cached and rendered simultaneously.
pub const MAX_REF_PLANES: usize = 16;

/// Validation and decoding failures when loading a `ReferenceImagePlane` image from disk.
#[derive(Debug, Error)]
pub enum RefPlaneLoadError {
    #[error("invalid reference image path: {0}")]
    InvalidPath(&'static str),
    #[error("reference image sandbox root is not configured")]
    SandboxRootUnset,
    #[error("reference image path escapes sandbox root")]
    SandboxEscape,
    #[error("reference image path must not be a symlink")]
    SymlinkRejected,
    #[error("reference image path is not a regular file")]
    NotRegularFile,
    #[error("reference image file size ({size} bytes) exceeds limit ({limit} bytes)")]
    FileTooLarge { size: u64, limit: u64 },
    #[error("reference image dimensions ({width}x{height}) exceed limit ({limit}x{limit})")]
    DimensionsExceeded { width: u32, height: u32, limit: u32 },
    #[error("reference image I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("reference image decode error: {0}")]
    Decode(#[from] image::ImageError),
}

/// Decoded RGBA8 sRGB pixel payload ready for `Rgba8UnormSrgb` GPU upload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedReferenceImage {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Vertex layout for textured 3D reference image quads (24 bytes, tightly packed).
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub struct ReferencePlaneVertex {
    pub position: [f32; 3],
    pub uv: [f32; 2],
    pub opacity: f32,
}

const _: () = assert!(std::mem::size_of::<ReferencePlaneVertex>() == 24);

/// Builds the 6 vertices (2 CCW triangles facing `+Z`) for a vertical reference image quad
/// centered at `plane.position` with dimensions `plane.size = [width, height]` and clamped opacity.
///
/// Returns `None` when position, size, or opacity is non-finite or non-positive.
pub fn build_reference_plane_quad(
    plane: &ReferenceImagePlane,
) -> Option<[ReferencePlaneVertex; 6]> {
    if !plane.position.iter().all(|v| v.is_finite()) {
        return None;
    }
    let width = plane.size[0];
    let height = plane.size[1];
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
        return None;
    }
    if !plane.opacity.is_finite() || plane.opacity <= 0.0 {
        return None;
    }
    let opacity = plane.opacity.clamp(0.0, 1.0);
    let [cx, cy, cz] = plane.position;
    let half_w = width * 0.5;
    let half_h = height * 0.5;
    let x0 = cx - half_w;
    let x1 = cx + half_w;
    let y0 = cy - half_h;
    let y1 = cy + half_h;
    if ![x0, x1, y0, y1].iter().all(|v| v.is_finite()) {
        return None;
    }

    let bl = ReferencePlaneVertex {
        position: [x0, y0, cz],
        uv: [0.0, 1.0],
        opacity,
    };
    let br = ReferencePlaneVertex {
        position: [x1, y0, cz],
        uv: [1.0, 1.0],
        opacity,
    };
    let tr = ReferencePlaneVertex {
        position: [x1, y1, cz],
        uv: [1.0, 0.0],
        opacity,
    };
    let tl = ReferencePlaneVertex {
        position: [x0, y1, cz],
        uv: [0.0, 0.0],
        opacity,
    };
    Some([bl, br, tr, bl, tr, tl])
}

fn linear_to_srgb_u8(linear: f32) -> u8 {
    let srgb = tessel_core::math::linear_to_srgb_channel(linear);
    (srgb * 255.0).round().clamp(0.0, 255.0) as u8
}

fn linear_alpha_u8(alpha: f32) -> u8 {
    let clamped = if alpha.is_finite() {
        alpha.clamp(0.0, 1.0)
    } else {
        0.0
    };
    (clamped * 255.0).round().clamp(0.0, 255.0) as u8
}

fn normalize_reference_plane_cache_key(raw: &str) -> String {
    let trimmed = raw.trim();
    let slashed = trimmed.replace('\\', "/");
    let mut rest = slashed.as_str();
    while let Some(stripped) = rest.strip_prefix("./") {
        rest = stripped;
    }
    if rest.starts_with('/') {
        return rest.to_string();
    }
    let mut segments = Vec::new();
    for seg in rest.split('/') {
        if seg.is_empty() || seg == "." {
            continue;
        }
        segments.push(seg);
    }
    if segments.is_empty() {
        rest.to_string()
    } else {
        segments.join("/")
    }
}

fn has_windows_drive_prefix(raw: &str) -> bool {
    let bytes = raw.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

#[cfg(unix)]
const fn unix_o_nofollow() -> i32 {
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        any(target_arch = "arm", target_arch = "aarch64")
    ))]
    {
        0o100_000
    }
    #[cfg(all(
        any(target_os = "linux", target_os = "android"),
        any(target_arch = "powerpc", target_arch = "powerpc64")
    ))]
    {
        0o200_000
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

fn resolve_and_validate_reference_path(
    raw: &str,
    sandbox_root: &Path,
) -> Result<PathBuf, RefPlaneLoadError> {
    if raw.is_empty() || raw.trim().is_empty() || raw.contains('\0') {
        return Err(RefPlaneLoadError::InvalidPath(
            "path must be non-empty and must not contain NUL bytes",
        ));
    }
    if raw != raw.trim() {
        return Err(RefPlaneLoadError::InvalidPath(
            "path must not have leading or trailing whitespace",
        ));
    }
    if raw.starts_with('/') || raw.starts_with('\\') {
        return Err(RefPlaneLoadError::InvalidPath(
            "absolute reference image paths are not allowed",
        ));
    }
    if has_windows_drive_prefix(raw) {
        return Err(RefPlaneLoadError::InvalidPath(
            "drive-prefixed reference image paths are not allowed",
        ));
    }
    if raw.ends_with('/') || raw.ends_with('\\') {
        return Err(RefPlaneLoadError::InvalidPath(
            "reference image path must refer to a file",
        ));
    }

    let mut rel_path = PathBuf::new();
    for seg in raw.split(['/', '\\']) {
        if seg.is_empty() || seg == "." {
            continue;
        }
        if seg == ".." {
            return Err(RefPlaneLoadError::InvalidPath(
                "parent directory traversal ('..') is not allowed",
            ));
        }
        if has_windows_drive_prefix(seg) {
            return Err(RefPlaneLoadError::InvalidPath(
                "drive-prefixed reference image paths are not allowed",
            ));
        }
        rel_path.push(seg);
    }

    if rel_path.as_os_str().is_empty() {
        return Err(RefPlaneLoadError::InvalidPath(
            "path must reference a file inside the sandbox root",
        ));
    }

    let canon_root = std::fs::canonicalize(sandbox_root)?;
    if !canon_root.is_dir() {
        return Err(RefPlaneLoadError::InvalidPath(
            "sandbox root must be an existing directory",
        ));
    }

    // Verify every ancestor component and the leaf between `canon_root` and target is not a symlink.
    let mut cursor = canon_root.clone();
    let mut leaf_is_file = false;
    for comp in rel_path.components() {
        match comp {
            Component::Normal(seg) => {
                cursor.push(seg);
                let meta = std::fs::symlink_metadata(&cursor)?;
                if meta.file_type().is_symlink() {
                    return Err(RefPlaneLoadError::SymlinkRejected);
                }
                leaf_is_file = meta.is_file();
            }
            _ => {
                return Err(RefPlaneLoadError::InvalidPath(
                    "path contains disallowed component",
                ));
            }
        }
    }

    if !leaf_is_file {
        return Err(RefPlaneLoadError::NotRegularFile);
    }

    let canon_file = std::fs::canonicalize(&cursor)?;
    if !canon_file.starts_with(&canon_root) {
        return Err(RefPlaneLoadError::SandboxEscape);
    }
    let canon_meta = std::fs::symlink_metadata(&canon_file)?;
    if canon_meta.file_type().is_symlink() {
        return Err(RefPlaneLoadError::SymlinkRejected);
    }
    if !canon_meta.is_file() {
        return Err(RefPlaneLoadError::NotRegularFile);
    }

    Ok(canon_file)
}

/// Safely loads and decodes a reference image file (PNG/JPEG/WebP/TGA/TIFF/EXR) into RGBA8 pixels.
///
/// Enforces strict sandbox containment within `sandbox_root` (failing closed when `None`),
/// rejecting empty/NUL/absolute/traversal/drive-prefixed paths, leaf or ancestor symlinks,
/// non-regular files, files larger than `MAX_REF_PLANE_BYTES`, and images whose dimensions
/// exceed `MAX_REF_PLANE_DIM × MAX_REF_PLANE_DIM`.
pub fn load_reference_image_rgba(
    path: &Path,
    sandbox_root: Option<&Path>,
) -> Result<DecodedReferenceImage, RefPlaneLoadError> {
    let Some(root) = sandbox_root else {
        return Err(RefPlaneLoadError::SandboxRootUnset);
    };
    let Some(raw) = path.to_str() else {
        return Err(RefPlaneLoadError::InvalidPath("path must be valid UTF-8"));
    };
    let resolved = resolve_and_validate_reference_path(raw, root)?;

    let pre_meta = std::fs::symlink_metadata(&resolved)?;
    if pre_meta.file_type().is_symlink() {
        return Err(RefPlaneLoadError::SymlinkRejected);
    }
    if !pre_meta.is_file() {
        return Err(RefPlaneLoadError::NotRegularFile);
    }
    if pre_meta.len() == 0 {
        return Err(RefPlaneLoadError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "reference image file is empty",
        )));
    }
    if pre_meta.len() > MAX_REF_PLANE_BYTES {
        return Err(RefPlaneLoadError::FileTooLarge {
            size: pre_meta.len(),
            limit: MAX_REF_PLANE_BYTES,
        });
    }

    #[cfg(unix)]
    let file = {
        use std::os::unix::fs::OpenOptionsExt as _;
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(unix_o_nofollow())
            .open(&resolved)?
    };
    #[cfg(not(unix))]
    let file = std::fs::File::open(&resolved)?;

    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(RefPlaneLoadError::NotRegularFile);
    }
    if meta.len() > MAX_REF_PLANE_BYTES {
        return Err(RefPlaneLoadError::FileTooLarge {
            size: meta.len(),
            limit: MAX_REF_PLANE_BYTES,
        });
    }

    let mut bytes = Vec::with_capacity(meta.len().min(MAX_REF_PLANE_BYTES) as usize);
    file.take(MAX_REF_PLANE_BYTES.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.is_empty() {
        return Err(RefPlaneLoadError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "reference image file is empty",
        )));
    }
    if bytes.len() as u64 > MAX_REF_PLANE_BYTES {
        return Err(RefPlaneLoadError::FileTooLarge {
            size: bytes.len() as u64,
            limit: MAX_REF_PLANE_BYTES,
        });
    }

    let mut reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format()?;
    if reader.format().is_none() {
        if let Ok(fmt) = image::ImageFormat::from_path(&resolved) {
            reader.set_format(fmt);
        }
    }
    let is_open_exr = reader.format() == Some(image::ImageFormat::OpenExr);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_REF_PLANE_DIM);
    limits.max_image_height = Some(MAX_REF_PLANE_DIM);
    limits.max_alloc = Some(MAX_REF_PLANE_DECODE_ALLOC_BYTES);
    reader.limits(limits);

    let img = reader.decode()?;
    let (width, height, raw) = if is_open_exr {
        let rgba32f = img.to_rgba32f();
        let (width, height) = rgba32f.dimensions();
        if width == 0 || height == 0 || width > MAX_REF_PLANE_DIM || height > MAX_REF_PLANE_DIM {
            return Err(RefPlaneLoadError::DimensionsExceeded {
                width,
                height,
                limit: MAX_REF_PLANE_DIM,
            });
        }
        let mut out = Vec::with_capacity((width as usize) * (height as usize) * 4);
        for px in rgba32f.pixels() {
            out.push(linear_to_srgb_u8(px.0[0]));
            out.push(linear_to_srgb_u8(px.0[1]));
            out.push(linear_to_srgb_u8(px.0[2]));
            out.push(linear_alpha_u8(px.0[3]));
        }
        (width, height, out)
    } else {
        let rgba = img.to_rgba8();
        let (width, height) = rgba.dimensions();
        if width == 0 || height == 0 || width > MAX_REF_PLANE_DIM || height > MAX_REF_PLANE_DIM {
            return Err(RefPlaneLoadError::DimensionsExceeded {
                width,
                height,
                limit: MAX_REF_PLANE_DIM,
            });
        }
        (width, height, rgba.into_raw())
    };
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|px| px.checked_mul(4));
    if expected != Some(raw.len()) {
        return Err(RefPlaneLoadError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "decoded RGBA buffer size mismatch",
        )));
    }

    Ok(DecodedReferenceImage {
        width,
        height,
        rgba: raw,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileProbeStamp {
    len: u64,
    modified_ns: u128,
}

fn probe_file_stamp(raw_path: &str, sandbox_root: Option<&Path>) -> Option<FileProbeStamp> {
    let root = sandbox_root?;
    let resolved = resolve_and_validate_reference_path(raw_path, root).ok()?;
    let meta = std::fs::symlink_metadata(&resolved).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() {
        return None;
    }
    let modified_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    Some(FileProbeStamp {
        len: meta.len(),
        modified_ns,
    })
}

enum CachedRefTexture {
    Loaded {
        stamp: Option<FileProbeStamp>,
        _texture: wgpu::Texture,
        bind_group: wgpu::BindGroup,
    },
    Failed {
        stamp: Option<FileProbeStamp>,
    },
}

impl CachedRefTexture {
    fn stamp(&self) -> Option<FileProbeStamp> {
        match self {
            Self::Loaded { stamp, .. } | Self::Failed { stamp } => *stamp,
        }
    }

    fn is_loaded(&self) -> bool {
        matches!(self, Self::Loaded { .. })
    }
}

#[derive(Debug, Clone, PartialEq)]
struct PreparedPlaneDraw {
    path: String,
    center: [f32; 3],
    vertex_start: u32,
    vertex_count: u32,
}

fn build_reference_plane_pipeline(
    device: &wgpu::Device,
    shader: &wgpu::ShaderModule,
    layout: &wgpu::PipelineLayout,
    color_format: wgpu::TextureFormat,
    depth_format: wgpu::TextureFormat,
    sample_count: u32,
) -> wgpu::RenderPipeline {
    let vertex_layout = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<ReferencePlaneVertex>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &[
            wgpu::VertexAttribute {
                offset: 0,
                shader_location: 0,
                format: wgpu::VertexFormat::Float32x3,
            },
            wgpu::VertexAttribute {
                offset: 12,
                shader_location: 1,
                format: wgpu::VertexFormat::Float32x2,
            },
            wgpu::VertexAttribute {
                offset: 20,
                shader_location: 2,
                format: wgpu::VertexFormat::Float32,
            },
        ],
    };

    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("tessel-reference-plane-pipeline"),
        layout: Some(layout),
        vertex: wgpu::VertexState {
            module: shader,
            entry_point: Some("vs_main"),
            buffers: &[vertex_layout],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        },
        fragment: Some(wgpu::FragmentState {
            module: shader,
            entry_point: Some("fs_main"),
            targets: &[Some(wgpu::ColorTargetState {
                format: color_format,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
            compilation_options: wgpu::PipelineCompilationOptions::default(),
        }),
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            front_face: wgpu::FrontFace::Ccw,
            cull_mode: None,
            ..Default::default()
        },
        depth_stencil: Some(wgpu::DepthStencilState {
            format: depth_format,
            depth_write_enabled: false,
            depth_compare: wgpu::CompareFunction::LessEqual,
            stencil: wgpu::StencilState::default(),
            bias: wgpu::DepthBiasState::default(),
        }),
        multisample: wgpu::MultisampleState {
            count: sample_count.max(1),
            mask: !0,
            alpha_to_coverage_enabled: false,
        },
        multiview: None,
        cache: None,
    })
}

fn upload_reference_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    tex_bgl: &wgpu::BindGroupLayout,
    sampler: &wgpu::Sampler,
    decoded: &DecodedReferenceImage,
) -> (wgpu::Texture, wgpu::BindGroup) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("tessel-reference-plane-tex"),
        size: wgpu::Extent3d {
            width: decoded.width,
            height: decoded.height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &decoded.rgba,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(decoded.width.saturating_mul(4)),
            rows_per_image: Some(decoded.height),
        },
        wgpu::Extent3d {
            width: decoded.width,
            height: decoded.height,
            depth_or_array_layers: 1,
        },
    );
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("tessel-reference-plane-tex-bg"),
        layout: tex_bgl,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: wgpu::BindingResource::TextureView(&view),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::Sampler(sampler),
            },
        ],
    });
    (texture, bind_group)
}

/// Renders editor-only 3D textured reference image planes with bounded GPU texture caching.
pub struct ReferencePlanePass {
    color_format: wgpu::TextureFormat,
    depth_format: wgpu::TextureFormat,
    shader: wgpu::ShaderModule,
    pipeline_layout: wgpu::PipelineLayout,
    pipeline: wgpu::RenderPipeline,
    camera_buffer: wgpu::Buffer,
    camera_bg: wgpu::BindGroup,
    tex_bgl: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    sandbox_root: Option<PathBuf>,
    cache: HashMap<String, CachedRefTexture>,
    vertex_buffer: Option<wgpu::Buffer>,
    vertex_capacity: usize,
    prepared_vertices: Vec<ReferencePlaneVertex>,
    prepared_draws: Vec<PreparedPlaneDraw>,
    generation: u64,
    draw_call_count: Cell<u64>,
}

impl ReferencePlanePass {
    pub fn new(
        device: &wgpu::Device,
        color_format: wgpu::TextureFormat,
        depth_format: wgpu::TextureFormat,
        sample_count: u32,
    ) -> Self {
        let shader_src = shaders::reference_plane_wgsl();
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("tessel-reference-plane-shader"),
            source: wgpu::ShaderSource::Wgsl(shader_src.into()),
        });

        let initial_cam = CameraUniform {
            view_proj: glam::Mat4::IDENTITY.to_cols_array_2d(),
            inv_view_proj: glam::Mat4::IDENTITY.to_cols_array_2d(),
            camera_pos: [0.0, 5.0, 5.0, 1.0],
            light_dir: [0.55, 0.82, 0.45, 0.0],
            section_plane: [0.0, 0.0, 0.0, 0.0],
        };
        let camera_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("tessel-reference-plane-camera-uniform"),
            contents: bytemuck::bytes_of(&initial_cam),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        let camera_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tessel-reference-plane-camera-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });

        let camera_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("tessel-reference-plane-camera-bg"),
            layout: &camera_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: camera_buffer.as_entire_binding(),
            }],
        });

        let tex_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("tessel-reference-plane-tex-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });

        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("tessel-reference-plane-pipeline-layout"),
            bind_group_layouts: &[&camera_bgl, &tex_bgl],
            push_constant_ranges: &[],
        });

        let pipeline = build_reference_plane_pipeline(
            device,
            &shader,
            &pipeline_layout,
            color_format,
            depth_format,
            sample_count,
        );

        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("tessel-reference-plane-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::FilterMode::Nearest,
            ..Default::default()
        });

        Self {
            color_format,
            depth_format,
            shader,
            pipeline_layout,
            pipeline,
            camera_buffer,
            camera_bg,
            tex_bgl,
            sampler,
            sandbox_root: None,
            cache: HashMap::new(),
            vertex_buffer: None,
            vertex_capacity: 0,
            prepared_vertices: Vec::new(),
            prepared_draws: Vec::new(),
            generation: 0,
            draw_call_count: Cell::new(0),
        }
    }

    /// Sets the sandbox root directory for resolving and loading reference image planes.
    ///
    /// Canonicalizes `root` safely (failing closed to `None` if it cannot be canonicalized or is
    /// not an existing directory) and invalidates cached textures and prepared draws whenever the
    /// effective root changes.
    pub fn set_reference_plane_root(&mut self, root: Option<PathBuf>) {
        let next_root = root.and_then(|dir| match std::fs::canonicalize(&dir) {
            Ok(canon) if canon.is_dir() => Some(canon),
            Ok(canon) => {
                tracing::warn!(
                    path = %canon.display(),
                    "Reference plane sandbox root is not a directory; failing closed"
                );
                None
            }
            Err(err) => {
                tracing::warn!(
                    path = %dir.display(),
                    error = %err,
                    "Failed to canonicalize reference plane sandbox root; failing closed"
                );
                None
            }
        });
        if self.sandbox_root != next_root {
            self.sandbox_root = next_root;
            self.cache.clear();
            self.prepared_draws.clear();
            self.prepared_vertices.clear();
            self.generation = self.generation.saturating_add(1);
        }
    }

    /// Rebuilds the render pipeline when the 3D viewport MSAA sample count switches (`1` <-> `4`).
    pub fn set_sample_count(&mut self, device: &wgpu::Device, sample_count: u32) {
        self.pipeline = build_reference_plane_pipeline(
            device,
            &self.shader,
            &self.pipeline_layout,
            self.color_format,
            self.depth_format,
            sample_count,
        );
    }

    pub fn update_camera(&self, queue: &wgpu::Queue, uniform: &CameraUniform) {
        queue.write_buffer(&self.camera_buffer, 0, bytemuck::bytes_of(uniform));
    }

    pub fn has_draws(&self) -> bool {
        !self.prepared_draws.is_empty() && self.vertex_buffer.is_some()
    }

    pub const fn generation(&self) -> u64 {
        self.generation
    }

    pub fn draw_call_count(&self) -> u64 {
        self.draw_call_count.get()
    }

    pub fn cached_texture_count(&self) -> usize {
        self.cache
            .values()
            .filter(|entry| entry.is_loaded())
            .count()
    }

    /// Synchronizes reference image plane quad geometry and GPU texture cache with `planes`.
    ///
    /// Evicts cached textures no longer referenced by `planes` and bounds both cache and draw
    /// count to `MAX_REF_PLANES`. Returns `true` when any GPU texture or quad geometry changed.
    pub fn sync_planes(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        planes: &[ReferenceImagePlane],
    ) -> bool {
        if planes.is_empty() {
            let had_state = !self.cache.is_empty() || !self.prepared_draws.is_empty();
            self.cache.clear();
            self.prepared_draws.clear();
            self.prepared_vertices.clear();
            if had_state {
                self.generation = self.generation.saturating_add(1);
            }
            return had_state;
        }

        let cap = planes.len().min(MAX_REF_PLANES);
        let mut active_paths: HashSet<String> = HashSet::with_capacity(cap);
        let mut next_vertices: Vec<ReferencePlaneVertex> = Vec::with_capacity(cap * 6);
        let mut next_draws: Vec<PreparedPlaneDraw> = Vec::with_capacity(cap);
        let mut texture_changed = false;
        let mut accepted = 0usize;

        for plane in planes {
            if accepted >= MAX_REF_PLANES {
                break;
            }
            let Some(quad) = build_reference_plane_quad(plane) else {
                continue;
            };
            accepted += 1;
            if plane.path != plane.path.trim() {
                tracing::warn!(
                    plane_name = %plane.name,
                    path = %plane.path,
                    "Skipping reference image plane with leading or trailing whitespace"
                );
                continue;
            }
            let cache_key = normalize_reference_plane_cache_key(&plane.path);
            active_paths.insert(cache_key.clone());

            let stamp = probe_file_stamp(&plane.path, self.sandbox_root.as_deref());
            let cache_hit = self
                .cache
                .get(&cache_key)
                .is_some_and(|entry| entry.stamp() == stamp);

            if !cache_hit {
                let was_loaded = self
                    .cache
                    .get(&cache_key)
                    .is_some_and(CachedRefTexture::is_loaded);
                match load_reference_image_rgba(
                    Path::new(&plane.path),
                    self.sandbox_root.as_deref(),
                ) {
                    Ok(decoded) => {
                        let (texture, bind_group) = upload_reference_texture(
                            device,
                            queue,
                            &self.tex_bgl,
                            &self.sampler,
                            &decoded,
                        );
                        self.cache.insert(
                            cache_key.clone(),
                            CachedRefTexture::Loaded {
                                stamp,
                                _texture: texture,
                                bind_group,
                            },
                        );
                        texture_changed = true;
                    }
                    Err(err) => {
                        tracing::warn!(
                            plane_name = %plane.name,
                            path = %plane.path,
                            error = %err,
                            "Skipping reference image plane due to load failure"
                        );
                        self.cache
                            .insert(cache_key.clone(), CachedRefTexture::Failed { stamp });
                        if was_loaded {
                            texture_changed = true;
                        }
                    }
                }
            }

            if self
                .cache
                .get(&cache_key)
                .is_some_and(CachedRefTexture::is_loaded)
            {
                let vertex_start = next_vertices.len() as u32;
                next_vertices.extend_from_slice(&quad);
                next_draws.push(PreparedPlaneDraw {
                    path: cache_key,
                    center: plane.position,
                    vertex_start,
                    vertex_count: 6,
                });
            }
        }

        let prev_cache_len = self.cache.len();
        self.cache.retain(|path, _| active_paths.contains(path));
        let evicted = self.cache.len() != prev_cache_len;

        let geometry_changed =
            self.prepared_vertices != next_vertices || self.prepared_draws != next_draws;
        if geometry_changed {
            if !next_vertices.is_empty() {
                if next_vertices.len() > self.vertex_capacity || self.vertex_buffer.is_none() {
                    let new_cap = next_vertices.len().next_power_of_two().max(24);
                    let byte_size = (new_cap * std::mem::size_of::<ReferencePlaneVertex>())
                        as wgpu::BufferAddress;
                    self.vertex_buffer = Some(device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some("tessel-reference-plane-vb"),
                        size: byte_size,
                        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                        mapped_at_creation: false,
                    }));
                    self.vertex_capacity = new_cap;
                }
                if let Some(vb) = &self.vertex_buffer {
                    queue.write_buffer(vb, 0, bytemuck::cast_slice(&next_vertices));
                }
            }
            self.prepared_vertices = next_vertices;
            self.prepared_draws = next_draws;
        }

        let changed = texture_changed || geometry_changed || evicted;
        if changed {
            self.generation = self.generation.saturating_add(1);
        }
        changed
    }

    /// Draws all loaded reference planes back-to-front relative to `cam_pos`.
    pub fn draw<'a>(&'a self, pass: &mut wgpu::RenderPass<'a>, cam_pos: Vec3) {
        let Some(vb) = &self.vertex_buffer else {
            return;
        };
        let count = self.prepared_draws.len().min(MAX_REF_PLANES);
        if count == 0 {
            return;
        }

        let mut order = [0usize; MAX_REF_PLANES];
        for (slot, idx) in order.iter_mut().take(count).enumerate() {
            *idx = slot;
        }
        if count > 1 {
            order[..count].sort_by(|&a, &b| {
                let da = Vec3::from_array(self.prepared_draws[a].center).distance_squared(cam_pos);
                let db = Vec3::from_array(self.prepared_draws[b].center).distance_squared(cam_pos);
                db.total_cmp(&da)
            });
        }

        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &self.camera_bg, &[]);
        pass.set_vertex_buffer(0, vb.slice(..));

        let mut issued = 0u64;
        for &idx in &order[..count] {
            let draw = &self.prepared_draws[idx];
            if let Some(CachedRefTexture::Loaded { bind_group, .. }) = self.cache.get(&draw.path) {
                pass.set_bind_group(1, bind_group, &[]);
                let end = draw.vertex_start.saturating_add(draw.vertex_count);
                pass.draw(draw.vertex_start..end, 0..1);
                issued += 1;
            }
        }
        if issued > 0 {
            self.draw_call_count
                .set(self.draw_call_count.get().saturating_add(issued));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    struct TempDirGuard {
        path: PathBuf,
    }

    impl TempDirGuard {
        fn new(tag: &str) -> Self {
            static SEQ: AtomicU64 = AtomicU64::new(0);
            let n = SEQ.fetch_add(1, Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "tessel_ref_plane_test_{}_{}_{}",
                tag,
                std::process::id(),
                n
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Self { path: dir }
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.path);
        }
    }

    fn write_test_png(path: &Path, width: u32, height: u32, pixel: [u8; 4]) {
        let rgba = pixel.repeat((width as usize) * (height as usize));
        let img = image::RgbaImage::from_raw(width, height, rgba).unwrap();
        let mut out = std::io::Cursor::new(Vec::new());
        img.write_to(&mut out, image::ImageFormat::Png).unwrap();
        std::fs::write(path, out.into_inner()).unwrap();
    }

    #[test]
    fn quad_vertex_generation_centers_at_position_with_expected_uvs_and_winding() {
        let plane = ReferenceImagePlane {
            name: "FrontBlueprint".into(),
            path: "ref.png".into(),
            position: [1.0, 2.0, -3.0],
            size: [4.0, 2.0],
            opacity: 0.75,
        };
        let verts =
            build_reference_plane_quad(&plane).expect("valid plane must produce 6 vertices");
        assert_eq!(verts.len(), 6);

        // Centered at (1, 2, -3) with size (4, 2) => x in [-1, 3], y in [1, 3], z == -3.
        assert_eq!(verts[0].position, [-1.0, 1.0, -3.0]);
        assert_eq!(verts[0].uv, [0.0, 1.0]);
        assert_eq!(verts[1].position, [3.0, 1.0, -3.0]);
        assert_eq!(verts[1].uv, [1.0, 1.0]);
        assert_eq!(verts[2].position, [3.0, 3.0, -3.0]);
        assert_eq!(verts[2].uv, [1.0, 0.0]);
        assert_eq!(verts[5].position, [-1.0, 3.0, -3.0]);
        assert_eq!(verts[5].uv, [0.0, 0.0]);
        assert!(verts.iter().all(|v| (v.opacity - 0.75).abs() < 1e-6));

        // Verify both triangles have +Z CCW normals.
        for tri in verts.as_chunks::<3>().0 {
            let a = Vec3::from_array(tri[0].position);
            let b = Vec3::from_array(tri[1].position);
            let c = Vec3::from_array(tri[2].position);
            let normal = (b - a).cross(c - a);
            assert!(
                normal.z > 0.0,
                "expected +Z facing CCW triangle, got {normal:?}"
            );
        }

        // Opacity above 1.0 clamps cleanly to 1.0.
        let mut loud = plane.clone();
        loud.opacity = 1.8;
        let loud_verts = build_reference_plane_quad(&loud).unwrap();
        assert!(loud_verts.iter().all(|v| (v.opacity - 1.0).abs() < 1e-6));

        // Invalid opacity, non-positive size, or non-finite values are skipped cleanly.
        for invalid in [
            ReferenceImagePlane {
                opacity: 0.0,
                ..plane.clone()
            },
            ReferenceImagePlane {
                opacity: -0.25,
                ..plane.clone()
            },
            ReferenceImagePlane {
                opacity: f32::NAN,
                ..plane.clone()
            },
            ReferenceImagePlane {
                size: [0.0, 2.0],
                ..plane.clone()
            },
            ReferenceImagePlane {
                size: [2.0, -1.0],
                ..plane.clone()
            },
            ReferenceImagePlane {
                size: [f32::INFINITY, 2.0],
                ..plane.clone()
            },
            ReferenceImagePlane {
                position: [0.0, f32::NAN, 0.0],
                ..plane
            },
        ] {
            assert!(
                build_reference_plane_quad(&invalid).is_none(),
                "invalid plane must be skipped: {invalid:?}"
            );
        }
    }

    #[test]
    fn load_reference_image_rejects_invalid_paths_corrupt_files_and_oversize_inputs() {
        let dir = TempDirGuard::new("security");
        let root = Some(dir.path.as_path());

        // 1. Empty, whitespace-only, leading/trailing whitespace, and NUL-containing paths are rejected.
        for bad in ["", "   \t ", " valid.png", "valid.png ", "ref\0evil.png"] {
            let err = load_reference_image_rgba(Path::new(bad), root).unwrap_err();
            assert!(
                matches!(err, RefPlaneLoadError::InvalidPath(_)),
                "expected InvalidPath for {bad:?}, got {err:?}"
            );
        }

        // 2. Non-existent path and directory path inside sandbox are rejected.
        assert!(matches!(
            load_reference_image_rgba(Path::new("missing.png"), root),
            Err(RefPlaneLoadError::Io(_))
        ));
        let sub_dir = dir.path.join("subdir");
        std::fs::create_dir_all(&sub_dir).unwrap();
        assert!(matches!(
            load_reference_image_rgba(Path::new("subdir"), root),
            Err(RefPlaneLoadError::NotRegularFile)
        ));

        // 3. Empty file and corrupt non-image file are rejected cleanly without panic.
        let empty_path = dir.path.join("empty.png");
        std::fs::write(&empty_path, b"").unwrap();
        assert!(load_reference_image_rgba(Path::new("empty.png"), root).is_err());

        let corrupt_path = dir.path.join("corrupt.png");
        std::fs::write(&corrupt_path, b"not-a-valid-image-payload").unwrap();
        assert!(matches!(
            load_reference_image_rgba(Path::new("corrupt.png"), root),
            Err(RefPlaneLoadError::Decode(_))
        ));

        // 4. Oversize file (> MAX_REF_PLANE_BYTES) is rejected before full allocation.
        let huge_path = dir.path.join("oversize_bytes.png");
        let huge_file = std::fs::File::create(&huge_path).unwrap();
        huge_file.set_len(MAX_REF_PLANE_BYTES + 1).unwrap();
        drop(huge_file);
        assert!(matches!(
            load_reference_image_rgba(Path::new("oversize_bytes.png"), root),
            Err(RefPlaneLoadError::FileTooLarge { .. })
        ));

        // 5. Image with dimension > MAX_REF_PLANE_DIM (4097x1) is rejected by reader limits.
        let wide_path = dir.path.join("oversize_dim.png");
        write_test_png(&wide_path, MAX_REF_PLANE_DIM + 1, 1, [200, 100, 50, 255]);
        let wide_err = load_reference_image_rgba(Path::new("oversize_dim.png"), root).unwrap_err();
        assert!(
            matches!(
                wide_err,
                RefPlaneLoadError::Decode(_) | RefPlaneLoadError::DimensionsExceeded { .. }
            ),
            "expected dimension/limit error for 4097x1 PNG, got {wide_err:?}"
        );

        // 6. Valid regular PNG decodes cleanly to exact RGBA bytes (including nested relative path).
        let valid_path = dir.path.join("valid.png");
        write_test_png(&valid_path, 2, 2, [12, 34, 56, 200]);
        let decoded = load_reference_image_rgba(Path::new("valid.png"), root).unwrap();
        assert_eq!((decoded.width, decoded.height), (2, 2));
        assert_eq!(decoded.rgba.len(), 2 * 2 * 4);
        assert_eq!(&decoded.rgba[0..4], &[12, 34, 56, 200]);

        let nested_path = sub_dir.join("nested.png");
        write_test_png(&nested_path, 2, 2, [45, 67, 89, 255]);
        let nested_decoded =
            load_reference_image_rgba(Path::new("subdir/nested.png"), root).unwrap();
        assert_eq!(&nested_decoded.rgba[0..4], &[45, 67, 89, 255]);

        // 7. Probe stamp is sandbox-aware and tracks missing vs present files and file-size updates.
        assert!(probe_file_stamp("valid.png", None).is_none());
        assert!(probe_file_stamp("", root).is_none());
        assert!(probe_file_stamp("bad\0path", root).is_none());
        assert!(probe_file_stamp("/etc/passwd", root).is_none());
        assert!(probe_file_stamp("../escape.png", root).is_none());
        let stamp_a =
            probe_file_stamp("valid.png", root).expect("existing regular file must yield stamp");
        write_test_png(&valid_path, 4, 4, [90, 80, 70, 255]);
        let stamp_b = probe_file_stamp("valid.png", root).expect("updated file must yield stamp");
        assert_ne!(stamp_a.len, stamp_b.len);
    }

    #[test]
    fn load_reference_image_enforces_sandbox_containment_and_fails_closed() {
        let sandbox = TempDirGuard::new("sandbox");
        let outside = TempDirGuard::new("outside");
        let inside_path = sandbox.path.join("inside.png");
        let outside_path = outside.path.join("escape.png");
        write_test_png(&inside_path, 2, 2, [10, 20, 30, 255]);
        write_test_png(&outside_path, 2, 2, [99, 88, 77, 255]);

        // 1. `sandbox_root = None` fails closed and never opens disk files.
        assert!(matches!(
            load_reference_image_rgba(Path::new("inside.png"), None),
            Err(RefPlaneLoadError::SandboxRootUnset)
        ));
        assert!(matches!(
            load_reference_image_rgba(&inside_path, None),
            Err(RefPlaneLoadError::SandboxRootUnset)
        ));
        assert!(probe_file_stamp("inside.png", None).is_none());

        let root = Some(sandbox.path.as_path());

        // 2. Absolute paths (`/etc/passwd` and even absolute paths inside sandbox) are rejected.
        for abs in [
            "/etc/passwd",
            inside_path.to_str().unwrap(),
            outside_path.to_str().unwrap(),
        ] {
            let err = load_reference_image_rgba(Path::new(abs), root).unwrap_err();
            assert!(
                matches!(err, RefPlaneLoadError::InvalidPath(_)),
                "expected InvalidPath for absolute path {abs:?}, got {err:?}"
            );
            assert!(probe_file_stamp(abs, root).is_none());
        }

        // 3. Parent directory traversal (`..`) with forward or backslashes is rejected.
        for traversal in [
            "../escape.png",
            "sub/../../escape.png",
            r"..\escape.png",
            r"sub\..\..\escape.png",
        ] {
            let err = load_reference_image_rgba(Path::new(traversal), root).unwrap_err();
            assert!(
                matches!(err, RefPlaneLoadError::InvalidPath(_)),
                "expected InvalidPath for traversal {traversal:?}, got {err:?}"
            );
            assert!(probe_file_stamp(traversal, root).is_none());
        }

        // 4. Windows drive prefixes and UNC paths are rejected on all platforms.
        for win_path in [
            r"C:\secret.png",
            "c:/secret.png",
            "D:secret.png",
            r"\\server\share\secret.png",
        ] {
            let err = load_reference_image_rgba(Path::new(win_path), root).unwrap_err();
            assert!(
                matches!(err, RefPlaneLoadError::InvalidPath(_)),
                "expected InvalidPath for Windows prefix path {win_path:?}, got {err:?}"
            );
            assert!(probe_file_stamp(win_path, root).is_none());
        }

        // 5. Valid relative path inside sandbox succeeds.
        assert!(load_reference_image_rgba(Path::new("inside.png"), root).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn load_reference_image_rejects_symlinks() {
        let dir = TempDirGuard::new("symlink");
        let root = Some(dir.path.as_path());
        let target_path = dir.path.join("real.png");
        write_test_png(&target_path, 2, 2, [255, 0, 128, 255]);

        let link_path = dir.path.join("link.png");
        std::os::unix::fs::symlink(&target_path, &link_path).unwrap();

        assert!(load_reference_image_rgba(Path::new("real.png"), root).is_ok());
        let err = load_reference_image_rgba(Path::new("link.png"), root).unwrap_err();
        assert!(
            matches!(err, RefPlaneLoadError::SymlinkRejected),
            "expected SymlinkRejected for symlink target, got {err:?}"
        );
        assert!(probe_file_stamp("link.png", root).is_none());
    }

    #[cfg(unix)]
    #[test]
    fn load_reference_image_rejects_symlinked_ancestor_directory() {
        let sandbox = TempDirGuard::new("ancestor_sandbox");
        let outside = TempDirGuard::new("ancestor_outside");
        let secret_path = outside.path.join("secret.png");
        write_test_png(&secret_path, 2, 2, [255, 128, 0, 255]);

        // Direct symlinked ancestor directory inside sandbox pointing outside sandbox.
        let linked_dir = sandbox.path.join("linked_dir");
        std::os::unix::fs::symlink(&outside.path, &linked_dir).unwrap();

        let root = Some(sandbox.path.as_path());
        let err = load_reference_image_rgba(Path::new("linked_dir/secret.png"), root).unwrap_err();
        assert!(
            matches!(err, RefPlaneLoadError::SymlinkRejected),
            "expected SymlinkRejected for symlinked ancestor directory, got {err:?}"
        );
        assert!(probe_file_stamp("linked_dir/secret.png", root).is_none());

        // Deeper nested symlinked ancestor directory pointing outside sandbox.
        let real_parent = sandbox.path.join("nested");
        std::fs::create_dir_all(&real_parent).unwrap();
        let nested_link = real_parent.join("escape_link");
        std::os::unix::fs::symlink(&outside.path, &nested_link).unwrap();

        let nested_err =
            load_reference_image_rgba(Path::new("nested/escape_link/secret.png"), root)
                .unwrap_err();
        assert!(
            matches!(nested_err, RefPlaneLoadError::SymlinkRejected),
            "expected SymlinkRejected for nested symlinked ancestor directory, got {nested_err:?}"
        );
        assert!(probe_file_stamp("nested/escape_link/secret.png", root).is_none());
    }

    #[test]
    fn exr_linear_to_srgb_conversion_avoids_double_gamma_and_preserves_linear_alpha() {
        assert_eq!(linear_to_srgb_u8(0.0), 0);
        assert_eq!(linear_to_srgb_u8(1.0), 255);
        assert_eq!(linear_to_srgb_u8(f32::NAN), 0);
        assert_eq!(linear_to_srgb_u8(-0.25), 0);
        assert_eq!(linear_to_srgb_u8(2.5), 255);

        let mid_srgb = linear_to_srgb_u8(0.5);
        assert!(
            (187..=189).contains(&mid_srgb),
            "0.5 linear must encode to ~188 sRGB u8, got {mid_srgb}"
        );
        let recovered_linear =
            tessel_core::math::srgb_to_linear_channel(f32::from(mid_srgb) / 255.0);
        assert!(
            (recovered_linear - 0.5).abs() < 0.005,
            "hardware sRGB decode of {mid_srgb} must recover ~0.5 linear, got {recovered_linear}"
        );

        let dir = TempDirGuard::new("exr_gamma");
        let root = Some(dir.path.as_path());
        let exr_path = dir.path.join("linear_mid.exr");
        let pixel = [0.5_f32, 0.25_f32, 0.0_f32, 0.5_f32];
        let mut raw_f32 = Vec::with_capacity(2 * 2 * 4);
        for _ in 0..4 {
            raw_f32.extend_from_slice(&pixel);
        }
        let img = image::Rgba32FImage::from_raw(2, 2, raw_f32).unwrap();
        let mut encoded = std::io::Cursor::new(Vec::new());
        image::DynamicImage::ImageRgba32F(img)
            .write_to(&mut encoded, image::ImageFormat::OpenExr)
            .unwrap();
        std::fs::write(&exr_path, encoded.into_inner()).unwrap();

        let decoded = load_reference_image_rgba(Path::new("linear_mid.exr"), root).unwrap();
        assert_eq!((decoded.width, decoded.height), (2, 2));
        let [r, g, b, a] = [
            decoded.rgba[0],
            decoded.rgba[1],
            decoded.rgba[2],
            decoded.rgba[3],
        ];
        assert!(
            (187..=189).contains(&r),
            "EXR R=0.5 linear must encode to ~188 sRGB u8, got {r}"
        );
        let r_linear = tessel_core::math::srgb_to_linear_channel(f32::from(r) / 255.0);
        assert!(
            (r_linear - 0.5).abs() < 0.005,
            "hardware sRGB decode of EXR R={r} must recover ~0.5 linear, got {r_linear}"
        );
        let g_linear = tessel_core::math::srgb_to_linear_channel(f32::from(g) / 255.0);
        assert!(
            (g_linear - 0.25).abs() < 0.005,
            "hardware sRGB decode of EXR G={g} must recover ~0.25 linear, got {g_linear}"
        );
        assert_eq!(b, 0);
        assert!(
            (127..=128).contains(&a),
            "EXR alpha=0.5 must stay linear (~128), got {a}"
        );
    }

    #[test]
    fn cache_key_normalization_deduplicates_equivalent_relative_paths() {
        assert_eq!(
            normalize_reference_plane_cache_key("foo.png"),
            normalize_reference_plane_cache_key("./foo.png")
        );
        assert_eq!(
            normalize_reference_plane_cache_key("foo.png"),
            normalize_reference_plane_cache_key("././foo.png")
        );
        assert_eq!(
            normalize_reference_plane_cache_key("foo.png"),
            normalize_reference_plane_cache_key("  ./foo.png  ")
        );
        assert_eq!(
            normalize_reference_plane_cache_key("dir/sub/foo.png"),
            normalize_reference_plane_cache_key(r".\dir\sub\./foo.png")
        );
        assert_eq!(
            normalize_reference_plane_cache_key("dir/sub/foo.png"),
            normalize_reference_plane_cache_key("dir//sub\\foo.png")
        );
        assert_ne!(
            normalize_reference_plane_cache_key("/etc/passwd"),
            normalize_reference_plane_cache_key("etc/passwd")
        );
        assert_ne!(
            normalize_reference_plane_cache_key("../escape.png"),
            normalize_reference_plane_cache_key("escape.png")
        );
    }
}
