//! Editor-only 3D reference image plane pass (`E7`).
//!
//! Loads user-specified reference images safely from disk (rejecting symlinks, non-regular files,
//! payloads above `MAX_REF_PLANE_BYTES`, and decoded dimensions above `MAX_REF_PLANE_DIM`),
//! caches GPU textures keyed by `(path, file_len, modified_ns)`, and renders double-sided,
//! alpha-blended vertical quads depth-tested against 3D scene geometry (`LessEqual`, no depth write).

use std::cell::Cell;
use std::collections::{HashMap, HashSet};
use std::io::Read as _;
use std::path::Path;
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

/// Safely loads and decodes a reference image file (PNG/JPEG/WebP/TGA/TIFF/EXR) into RGBA8 pixels.
///
/// Rejects empty/NUL paths, symlinks, non-regular files, files larger than `MAX_REF_PLANE_BYTES`,
/// and images whose dimensions exceed `MAX_REF_PLANE_DIM × MAX_REF_PLANE_DIM`.
pub fn load_reference_image_rgba(path: &Path) -> Result<DecodedReferenceImage, RefPlaneLoadError> {
    if path.as_os_str().is_empty()
        || path.to_str().is_some_and(|s| s.trim().is_empty())
        || path.as_os_str().as_encoded_bytes().contains(&0)
    {
        return Err(RefPlaneLoadError::InvalidPath(
            "path must be non-empty and must not contain NUL bytes",
        ));
    }

    let pre_meta = std::fs::symlink_metadata(path)?;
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

    let file = std::fs::File::open(path)?;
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
        if let Ok(fmt) = image::ImageFormat::from_path(path) {
            reader.set_format(fmt);
        }
    }
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_REF_PLANE_DIM);
    limits.max_image_height = Some(MAX_REF_PLANE_DIM);
    limits.max_alloc = Some(MAX_REF_PLANE_DECODE_ALLOC_BYTES);
    reader.limits(limits);

    let img = reader.decode()?;
    let rgba = img.to_rgba8();
    let (width, height) = rgba.dimensions();
    if width == 0 || height == 0 || width > MAX_REF_PLANE_DIM || height > MAX_REF_PLANE_DIM {
        return Err(RefPlaneLoadError::DimensionsExceeded {
            width,
            height,
            limit: MAX_REF_PLANE_DIM,
        });
    }
    let raw = rgba.into_raw();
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
    is_symlink: bool,
    is_file: bool,
}

fn probe_file_stamp(raw_path: &str) -> Option<FileProbeStamp> {
    if raw_path.trim().is_empty() || raw_path.contains('\0') {
        return None;
    }
    let meta = std::fs::symlink_metadata(raw_path).ok()?;
    let modified_ns = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    Some(FileProbeStamp {
        len: meta.len(),
        modified_ns,
        is_symlink: meta.file_type().is_symlink(),
        is_file: meta.is_file(),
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
            cache: HashMap::new(),
            vertex_buffer: None,
            vertex_capacity: 0,
            prepared_vertices: Vec::new(),
            prepared_draws: Vec::new(),
            generation: 0,
            draw_call_count: Cell::new(0),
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
            active_paths.insert(plane.path.clone());

            let stamp = probe_file_stamp(&plane.path);
            let cache_hit = self
                .cache
                .get(&plane.path)
                .is_some_and(|entry| entry.stamp() == stamp);

            if !cache_hit {
                let was_loaded = self
                    .cache
                    .get(&plane.path)
                    .is_some_and(CachedRefTexture::is_loaded);
                match load_reference_image_rgba(Path::new(&plane.path)) {
                    Ok(decoded) => {
                        let (texture, bind_group) = upload_reference_texture(
                            device,
                            queue,
                            &self.tex_bgl,
                            &self.sampler,
                            &decoded,
                        );
                        self.cache.insert(
                            plane.path.clone(),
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
                            .insert(plane.path.clone(), CachedRefTexture::Failed { stamp });
                        if was_loaded {
                            texture_changed = true;
                        }
                    }
                }
            }

            if self
                .cache
                .get(&plane.path)
                .is_some_and(CachedRefTexture::is_loaded)
            {
                let vertex_start = next_vertices.len() as u32;
                next_vertices.extend_from_slice(&quad);
                next_draws.push(PreparedPlaneDraw {
                    path: plane.path.clone(),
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
    use std::path::PathBuf;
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

        // 1. Empty, whitespace-only, and NUL-containing paths are rejected.
        for bad in ["", "   \t ", "ref\0evil.png"] {
            let err = load_reference_image_rgba(Path::new(bad)).unwrap_err();
            assert!(
                matches!(err, RefPlaneLoadError::InvalidPath(_)),
                "expected InvalidPath for {bad:?}, got {err:?}"
            );
        }

        // 2. Non-existent path and directory path are rejected.
        assert!(matches!(
            load_reference_image_rgba(&dir.path.join("missing.png")),
            Err(RefPlaneLoadError::Io(_))
        ));
        assert!(matches!(
            load_reference_image_rgba(&dir.path),
            Err(RefPlaneLoadError::NotRegularFile)
        ));

        // 3. Empty file and corrupt non-image file are rejected cleanly without panic.
        let empty_path = dir.path.join("empty.png");
        std::fs::write(&empty_path, b"").unwrap();
        assert!(load_reference_image_rgba(&empty_path).is_err());

        let corrupt_path = dir.path.join("corrupt.png");
        std::fs::write(&corrupt_path, b"not-a-valid-image-payload").unwrap();
        assert!(matches!(
            load_reference_image_rgba(&corrupt_path),
            Err(RefPlaneLoadError::Decode(_))
        ));

        // 4. Oversize file (> MAX_REF_PLANE_BYTES) is rejected before full allocation.
        let huge_path = dir.path.join("oversize_bytes.png");
        let huge_file = std::fs::File::create(&huge_path).unwrap();
        huge_file.set_len(MAX_REF_PLANE_BYTES + 1).unwrap();
        drop(huge_file);
        assert!(matches!(
            load_reference_image_rgba(&huge_path),
            Err(RefPlaneLoadError::FileTooLarge { .. })
        ));

        // 5. Image with dimension > MAX_REF_PLANE_DIM (4097x1) is rejected by reader limits.
        let wide_path = dir.path.join("oversize_dim.png");
        write_test_png(&wide_path, MAX_REF_PLANE_DIM + 1, 1, [200, 100, 50, 255]);
        let wide_err = load_reference_image_rgba(&wide_path).unwrap_err();
        assert!(
            matches!(
                wide_err,
                RefPlaneLoadError::Decode(_) | RefPlaneLoadError::DimensionsExceeded { .. }
            ),
            "expected dimension/limit error for 4097x1 PNG, got {wide_err:?}"
        );

        // 6. Valid regular PNG decodes cleanly to exact RGBA bytes.
        let valid_path = dir.path.join("valid.png");
        write_test_png(&valid_path, 2, 2, [12, 34, 56, 200]);
        let decoded = load_reference_image_rgba(&valid_path).unwrap();
        assert_eq!((decoded.width, decoded.height), (2, 2));
        assert_eq!(decoded.rgba.len(), 2 * 2 * 4);
        assert_eq!(&decoded.rgba[0..4], &[12, 34, 56, 200]);

        // 7. Probe stamp tracks missing vs present files and file-size updates.
        assert!(probe_file_stamp("").is_none());
        assert!(probe_file_stamp("bad\0path").is_none());
        let valid_str = valid_path.to_str().unwrap();
        let stamp_a = probe_file_stamp(valid_str).expect("existing regular file must yield stamp");
        assert!(stamp_a.is_file && !stamp_a.is_symlink);
        write_test_png(&valid_path, 4, 4, [90, 80, 70, 255]);
        let stamp_b = probe_file_stamp(valid_str).expect("updated file must yield stamp");
        assert_ne!(stamp_a.len, stamp_b.len);
    }

    #[cfg(unix)]
    #[test]
    fn load_reference_image_rejects_symlinks() {
        let dir = TempDirGuard::new("symlink");
        let target_path = dir.path.join("real.png");
        write_test_png(&target_path, 2, 2, [255, 0, 128, 255]);

        let link_path = dir.path.join("link.png");
        std::os::unix::fs::symlink(&target_path, &link_path).unwrap();

        assert!(load_reference_image_rgba(&target_path).is_ok());
        let err = load_reference_image_rgba(&link_path).unwrap_err();
        assert!(
            matches!(err, RefPlaneLoadError::SymlinkRejected),
            "expected SymlinkRejected for symlink target, got {err:?}"
        );

        let link_stamp = probe_file_stamp(link_path.to_str().unwrap()).unwrap();
        assert!(link_stamp.is_symlink);
    }
}
