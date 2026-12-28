//! Raster images on the plane of a drawing: one texture per image and one bind group per item.

use std::collections::HashMap;
use std::sync::Arc;

use arc_base::bitmap::Bitmap;

use crate::adapter::Gpu;
use crate::scene::{MeshItem, finite};

/// A mesh item painted with the pixels of an image instead of its color.
#[derive(Debug, Clone, PartialEq)]
pub struct ImageItem {
    /// The flat mesh the image is cut to, with instances that are not transformed.
    pub mesh: MeshItem,
    /// The pixels. Items with the same allocation share one texture.
    pub pixels: Arc<Bitmap>,
    /// The map from the position `(x, y, 1)` in the geometry to the image: 0 to 1 from its left to
    /// its right edge, and 0 to 1 from its top to its bottom edge.
    pub place: [[f32; 3]; 2],
}

/// An uploaded image. It keeps the pixels, so their address stays the key of the texture.
#[derive(Debug)]
struct Uploaded {
    _pixels: Arc<Bitmap>,
    view: wgpu::TextureView,
}

/// What an image item draws with.
#[derive(Debug)]
pub(crate) struct Painted {
    pub(crate) group: wgpu::BindGroup,
    _texture: Arc<Uploaded>,
}

/// The textures of a scene, by the address of their pixels.
#[derive(Debug, Default)]
pub(crate) struct Textures {
    by_pixels: HashMap<usize, Arc<Uploaded>>,
}

/// The layout of the bind group of an image item: its place, the texture and the sampler.
pub(crate) fn layout(device: &wgpu::Device) -> wgpu::BindGroupLayout {
    let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
        binding,
        visibility: wgpu::ShaderStages::FRAGMENT,
        ty,
        count: None,
    };
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some("arc-gpu image"),
        entries: &[
            entry(
                0,
                wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
            ),
            entry(
                1,
                wgpu::BindingType::Texture {
                    sample_type: wgpu::TextureSampleType::Float { filterable: true },
                    view_dimension: wgpu::TextureViewDimension::D2,
                    multisampled: false,
                },
            ),
            entry(
                2,
                wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
            ),
        ],
    })
}

/// The image with its halvings as mip levels; an image larger than the device takes is halved until
/// it fits.
fn upload(gpu: &Gpu, pixels: &Bitmap) -> wgpu::TextureView {
    let device = gpu.device();
    let side = device.limits().max_texture_dimension_2d;
    let mut levels = vec![pixels.clone()];
    while let Some(next) = levels.last().and_then(Bitmap::half) {
        levels.push(next);
    }
    let too_large = levels
        .iter()
        .take_while(|l| l.width() > side || l.height() > side)
        .count();
    let levels = levels.get(too_large..).unwrap_or_default();
    let size = |l: &Bitmap| wgpu::Extent3d {
        width: l.width(),
        height: l.height(),
        depth_or_array_layers: 1,
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("arc-gpu image"),
        size: levels.first().map(size).unwrap_or_default(),
        mip_level_count: u32::try_from(levels.len()).unwrap_or(1),
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    for (level, mip_level) in levels.iter().zip(0..) {
        gpu.queue().write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &texture,
                mip_level,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            level.rgba(),
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(level.width() * 4),
                rows_per_image: None,
            },
            size(level),
        );
    }
    texture.create_view(&wgpu::TextureViewDescriptor::default())
}

impl Textures {
    /// The texture and bind group of `item`, uploaded when no item has its pixels yet. With
    /// `covers` the image repeats over the faces of the item.
    pub(crate) fn paint(&mut self, gpu: &Gpu, item: &ImageItem, covers: bool) -> Painted {
        let texture = Arc::clone(
            self.by_pixels
                .entry(Arc::as_ptr(&item.pixels) as usize)
                .or_insert_with(|| {
                    Arc::new(Uploaded {
                        _pixels: Arc::clone(&item.pixels),
                        view: upload(gpu, &item.pixels),
                    })
                }),
        );
        Painted {
            group: bind(gpu.device(), gpu.queue(), &texture.view, item.place, covers),
            _texture: texture,
        }
    }

    /// Drops the textures that no item draws with.
    pub(crate) fn sweep(&mut self) {
        self.by_pixels.retain(|_, t| Arc::strong_count(t) > 1);
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.by_pixels.is_empty()
    }
}

/// The bind group of an image at `place`; with `covers` it repeats over faces.
pub(crate) fn bind(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    view: &wgpu::TextureView,
    place: [[f32; 3]; 2],
    covers: bool,
) -> wgpu::BindGroup {
    let mut bytes = Vec::with_capacity(32);
    for [x, y, one] in place {
        for v in [x, y, one, f32::from(u8::from(covers))] {
            bytes.extend_from_slice(&v.to_le_bytes());
        }
    }
    let place = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("arc-gpu image place"),
        size: bytes.len() as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&place, 0, &bytes);
    let address = if covers {
        wgpu::AddressMode::Repeat
    } else {
        wgpu::AddressMode::ClampToEdge
    };
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("arc-gpu image"),
        // Close up, the pixels of a placed image are shown as they are.
        mag_filter: if covers {
            wgpu::FilterMode::Linear
        } else {
            wgpu::FilterMode::Nearest
        },
        address_mode_u: address,
        address_mode_v: address,
        // Faces are seen at a slant, where one mip level is too coarse along them.
        anisotropy_clamp: if covers { 8 } else { 1 },
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Linear,
        ..wgpu::SamplerDescriptor::default()
    });
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("arc-gpu image"),
        layout: &layout(device),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: place.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::Sampler(&sampler),
            },
        ],
    })
}

/// Whether the place of `item` is a number everywhere.
pub(crate) fn validate(item: &ImageItem) -> arc_base::Result<()> {
    finite(item.place.as_flattened())
}
