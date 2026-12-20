//! Retain only the projected HU buffer, never the source texture. Windowing
//! and measurements share this immutable result, even after navigation.
use super::*;
use crate::frame::{Image, WindowValues};
use std::sync::OnceLock;

const WINDOW: &str = r#"
@group(0) @binding(0) var<storage, read> hu: array<f64>;
@group(0) @binding(1) var<storage, read> wc: array<f64>;
@group(0) @binding(2) var rgba: texture_storage_2d<rgba8unorm,write>;

@compute @workgroup_size(8,8)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let dims = textureDimensions(rgba);
    if any(id.xy >= dims) { return; }
    let h = hu[id.y*dims.x+id.x];
    var rgb = vec3<f32>(f32(wc[2]),f32(wc[3]),f32(wc[4]));
    if h != -1.0e100lf {
        let midpoint = wc[1]-0.5lf;
        var gray = select(0.0lf,255.0lf,h>midpoint);
        if wc[0]>1.0lf {
            let value = (h-midpoint)/(wc[0]-1.0lf)+0.5lf;
            gray = floor(clamp(value,0.0lf,1.0lf)*255.0lf+0.5lf);
        }
        rgb = vec3<f32>(f32(gray));
    }
    textureStore(rgba,id.xy,vec4<f32>(rgb/255.0,1.0));
}
"#;

pub(super) fn pipeline(d: &w::Device) -> ResultGpu<w::ComputePipeline> {
    let module = checked(d, "window-shader", || {
        Ok(d.create_shader_module(w::ShaderModuleDescriptor {
            label: Some("slab-window"),
            source: w::ShaderSource::Wgsl(WINDOW.into()),
        }))
    })?;
    checked(d, "window-pipeline", || {
        Ok(d.create_compute_pipeline(&w::ComputePipelineDescriptor {
            label: None,
            layout: None,
            module: &module,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        }))
    })
}

pub struct GpuPlane {
    pub(super) spec: PlaneSampleSpec,
    pub(super) device: w::Device,
    pub(super) queue: w::Queue,
    pub(super) output: w::Buffer,
    pub(super) window: w::ComputePipeline,
    pub(super) resolved: OnceLock<Image>,
}

impl std::fmt::Debug for GpuPlane {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("GpuPlane")
    }
}
impl PartialEq for GpuPlane {
    fn eq(&self, other: &Self) -> bool {
        self.output == other.output
    }
}

impl GpuPlane {
    pub fn into_image(self) -> Image {
        Image::from_gpu(self.spec, std::sync::Arc::new(self))
    }

    pub fn has_readback(&self) -> bool {
        self.resolved.get().is_some()
    }

    pub fn render(&self, values: WindowValues, background: [u8; 3]) -> ResultGpu<w::Texture> {
        let d = &self.device;
        let width = self.spec.columns as u32;
        let height = self.spec.rows as u32;
        let params = [
            values.width() as f64,
            values.center() as f64,
            background[0] as f64,
            background[1] as f64,
            background[2] as f64,
        ];
        let bytes: Vec<_> = params.into_iter().flat_map(f64::to_le_bytes).collect();
        let texture = checked(d, "window-texture", || {
            Ok(d.create_texture(&w::TextureDescriptor {
                label: None,
                size: w::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: w::TextureDimension::D2,
                format: w::TextureFormat::Rgba8Unorm,
                usage: w::TextureUsages::STORAGE_BINDING
                    | w::TextureUsages::TEXTURE_BINDING
                    | w::TextureUsages::COPY_SRC,
                view_formats: &[],
            }))
        })?;
        checked(d, "window", || {
            let args = d.create_buffer_init(&w::util::BufferInitDescriptor {
                label: None,
                contents: &bytes,
                usage: w::BufferUsages::STORAGE,
            });
            let view = texture.create_view(&Default::default());
            let group = d.create_bind_group(&w::BindGroupDescriptor {
                label: None,
                layout: &self.window.get_bind_group_layout(0),
                entries: &[
                    w::BindGroupEntry {
                        binding: 0,
                        resource: self.output.as_entire_binding(),
                    },
                    w::BindGroupEntry {
                        binding: 1,
                        resource: args.as_entire_binding(),
                    },
                    w::BindGroupEntry {
                        binding: 2,
                        resource: w::BindingResource::TextureView(&view),
                    },
                ],
            });
            let mut encoder = d.create_command_encoder(&Default::default());
            {
                let mut pass = encoder.begin_compute_pass(&Default::default());
                pass.set_pipeline(&self.window);
                pass.set_bind_group(0, &group, &[]);
                pass.dispatch_workgroups(width.div_ceil(8), height.div_ceil(8), 1);
            }
            // Same queue as egui: the subsequent draw observes these writes.
            self.queue.submit([encoder.finish()]);
            Ok(texture)
        })
    }

    pub(crate) fn cpu_image(&self) -> &Image {
        self.resolved.get_or_init(|| {
            let pixels = self.spec.columns * self.spec.rows;
            // A failed measurement read must never masquerade as covered HU.
            self.readback()
                .ok()
                .and_then(SampledPlane::into_image)
                .unwrap_or_else(|| {
                    SampledPlane {
                        spec: self.spec,
                        values: vec![f64::NAN; pixels],
                        mask: PlaneMask::empty(pixels).expect("validated plane size"),
                    }
                    .into_image()
                    .expect("validated geometry")
                })
        })
    }

    fn readback(&self) -> ResultGpu<SampledPlane> {
        let d = &self.device;
        let size = self.output.size();
        let pixels = (size / 8) as usize;
        let (staging, id) = checked(d, "readback", || {
            let staging = d.create_buffer(&w::BufferDescriptor {
                label: None,
                size,
                usage: w::BufferUsages::COPY_DST | w::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            });
            let mut encoder = d.create_command_encoder(&Default::default());
            encoder.copy_buffer_to_buffer(&self.output, 0, &staging, 0, size);
            Ok((staging, self.queue.submit([encoder.finish()])))
        })?;
        let data = map(d, &staging, id)?;
        let mut values = Vec::new();
        values.try_reserve_exact(pixels).map_err(|_| "memory")?;
        let mut mask = PlaneMask::empty(pixels).map_err(|_| "memory")?;
        for (i, b) in data.chunks_exact(8).enumerate() {
            match decode(b)? {
                Some(v) => {
                    mask.mark_valid(i);
                    values.push(v);
                }
                None => values.push(f64::NAN),
            }
        }
        Ok(SampledPlane {
            spec: self.spec,
            values,
            mask,
        })
    }
}
