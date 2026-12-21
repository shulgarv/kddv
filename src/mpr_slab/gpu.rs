//! One bounded, lazily uploaded texture per single-MPR worker. The worker
//! owns all GPU waits; the UI continues showing the last accepted plane.
use super::*;
use crate::hu_store::FrameValues;
use eframe::wgpu::{self as w, util::DeviceExt};
use std::sync::{Arc, Weak};
use std::time::Duration;

mod display;
mod oblique;
mod shader;
pub use display::GpuPlane;

fn map(d: &w::Device, staging: &w::Buffer, id: w::SubmissionIndex) -> ResultGpu<w::BufferView> {
    let (tx, rx) = std::sync::mpsc::channel();
    staging.map_async(w::MapMode::Read, .., move |r| {
        let _ = tx.send(r);
    });
    wait(d, id)?;
    rx.recv_timeout(Duration::from_secs(1))
        .map_err(|_| "map")?
        .map_err(|_| "map")?;
    staging.get_mapped_range(..).map_err(|_| "map")
}

fn decode(bytes: &[u8]) -> ResultGpu<Option<f64>> {
    let v = f64::from_le_bytes(bytes.try_into().map_err(|_| "map")?);
    if v == -1e100 {
        Ok(None)
    } else if v.is_finite() && v.abs() <= f32::MAX as f64 {
        Ok(Some(v))
    } else {
        Err("result")
    }
}

type ResultGpu<T> = Result<T, &'static str>;
const MAX_TEXTURE: usize = 768 << 20;
const MAX_PLANE: usize = 32 << 20;

pub struct GpuSlab {
    device: w::Device,
    queue: w::Queue,
    cached: Option<Resident>,
    oblique_disabled: Option<&'static str>,
    disabled: Option<&'static str>,
}

struct Resident {
    owner: Weak<MprVolume>,
    texture: w::Texture,
    pipeline: w::ComputePipeline,
    oblique: Option<w::ComputePipeline>,
    window: w::ComputePipeline,
    uploaded: usize,
}

// Error scopes are thread-local. Never use an invalid resource in a later stage.
fn checked<T>(
    device: &w::Device,
    label: &'static str,
    f: impl FnOnce() -> ResultGpu<T>,
) -> ResultGpu<T> {
    let oom = device.push_error_scope(w::ErrorFilter::OutOfMemory);
    let internal = device.push_error_scope(w::ErrorFilter::Internal);
    let validation = device.push_error_scope(w::ErrorFilter::Validation);
    let result = f();
    let invalid = pollster::block_on(validation.pop()).is_some();
    let failed = pollster::block_on(internal.pop()).is_some();
    let exhausted = pollster::block_on(oom.pop()).is_some();
    if exhausted {
        Err("memory")
    } else if invalid || failed {
        Err(label)
    } else {
        result
    }
}

fn wait(device: &w::Device, id: w::SubmissionIndex) -> ResultGpu<()> {
    device
        .poll(w::PollType::Wait {
            submission_index: Some(id),
            timeout: Some(Duration::from_secs(5)),
        })
        .map_err(|_| "poll")?;
    Ok(())
}

impl GpuSlab {
    pub fn new(device: w::Device, queue: w::Queue) -> Self {
        Self {
            device,
            queue,
            cached: None,
            disabled: None,
            oblique_disabled: None,
        }
    }

    pub fn sample(
        &mut self,
        volume: &Arc<MprVolume>,
        spec: &PlaneSampleSpec,
        slab: SlabSpec,
        budget: usize,
        cancel: &CancelFlag,
    ) -> ResultGpu<GpuPlane> {
        if let Some(reason) = self.disabled {
            return Err(reason);
        }
        if !self.device.features().contains(w::Features::SHADER_F64) {
            return Err("no-f64");
        }
        if cancel.is_cancelled() {
            return Err("cancel");
        }
        spec.validate().map_err(|_| "spec")?;
        let pixels = spec.columns.checked_mul(spec.rows).ok_or("size")?;
        let bytes = slab_plane_bytes(spec.columns, spec.rows).ok_or("size")?;
        if pixels == 0
            || spec.columns.max(spec.rows).div_ceil(8)
                > self.device.limits().max_compute_workgroups_per_dimension as usize
            || pixels > MPR_MAX_PLANE_PIXELS
            || bytes > budget
            || pixels > MAX_PLANE / 8
            || (pixels * 8) as u64 > self.device.limits().max_storage_buffer_binding_size
        {
            return Err("size");
        }
        let stack = volume.slab_stack().ok_or("stack")?;
        validate_stack_for_slab(&stack, volume.hu_store()).map_err(|_| "stack")?;
        let (params, oblique) = parameters(&stack, spec, slab)?;
        if oblique {
            if let Some(reason) = self.oblique_disabled {
                return Err(reason);
            }
        }
        let result = self
            .execute(volume, spec, &params, oblique, cancel)
            .and_then(|(plane, checks)| {
                // Catch invalid readbacks and driver errors before publishing. These
                // sentinels do not replace full-plane parity on the synthetic volume.
                let sampler = StackSampler::new(&stack, volume.hu_store()).map_err(|_| "stack")?;
                let n = normalized(cross(spec.column_dir, spec.row_dir)).ok_or("axis")?;
                for k in 1..=3 {
                    if cancel.is_cancelled() {
                        return Err("cancel");
                    }
                    let x = k * spec.columns / 4;
                    let y = k * spec.rows / 4;
                    let point = std::array::from_fn(|i| {
                        spec.origin[i]
                            + spec.column_dir[i] * x as f64 * spec.column_step_mm
                            + spec.row_dir[i] * y as f64 * spec.row_step_mm
                    });
                    let cpu = evaluate_pixel(
                        &sampler,
                        &stack,
                        slab.projection,
                        slab.thickness_mm * 0.5,
                        point,
                        n,
                    );
                    match (cpu, checks[k - 1]) {
                        (None, None) => (),
                        // Generic rays admit the N11h tolerance band at the outer knot.
                        (Some(a), Some(b)) if (a - b).abs() <= 1e-4 => (),
                        _ => return Err("mismatch"),
                    }
                }
                Ok(plane)
            });
        if let Err(reason) = &result {
            if *reason != "cancel" {
                if oblique {
                    self.oblique_disabled = Some(*reason);
                } else {
                    self.disabled = Some(*reason);
                    self.cached = None;
                }
            }
        }
        result
    }

    fn execute(
        &mut self,
        volume: &Arc<MprVolume>,
        spec: &PlaneSampleSpec,
        params: &[u8],
        oblique: bool,
        cancel: &CancelFlag,
    ) -> ResultGpu<(GpuPlane, [Option<f64>; 3])> {
        let d = &self.device;
        let q = &self.queue;
        if !self
            .cached
            .as_ref()
            .is_some_and(|r| r.owner.ptr_eq(&Arc::downgrade(volume)))
        {
            self.cached = None;
            self.cached = Some(Resident::new(d, volume)?);
        }
        let resident = self.cached.as_mut().ok_or("resident")?;
        resident.upload(d, q, volume.hu_store(), cancel)?;
        if cancel.is_cancelled() {
            return Err("cancel");
        }
        let pipeline = if oblique {
            if resident.oblique.is_none() {
                resident.oblique = Some(slab_pipeline(d, oblique::SOURCE)?);
            }
            resident.oblique.as_ref().ok_or("pipeline")?
        } else {
            &resident.pipeline
        };
        let pixels = spec.columns * spec.rows;
        let size = (pixels * 8) as u64;
        let (output, staging, id) = checked(d, "dispatch", || {
            let args = d.create_buffer_init(&w::util::BufferInitDescriptor {
                label: None,
                contents: params,
                usage: w::BufferUsages::STORAGE,
            });
            let buffer = |size, usage| {
                d.create_buffer(&w::BufferDescriptor {
                    label: None,
                    size,
                    usage,
                    mapped_at_creation: false,
                })
            };
            let out = buffer(size, w::BufferUsages::STORAGE | w::BufferUsages::COPY_SRC);
            let staging = buffer(24, w::BufferUsages::COPY_DST | w::BufferUsages::MAP_READ);
            let view = resident.texture.create_view(&Default::default());
            let group = d.create_bind_group(&w::BindGroupDescriptor {
                label: None,
                layout: &pipeline.get_bind_group_layout(0),
                entries: &[
                    w::BindGroupEntry {
                        binding: 0,
                        resource: w::BindingResource::TextureView(&view),
                    },
                    w::BindGroupEntry {
                        binding: 1,
                        resource: args.as_entire_binding(),
                    },
                    w::BindGroupEntry {
                        binding: 2,
                        resource: out.as_entire_binding(),
                    },
                ],
            });
            let mut encoder = d.create_command_encoder(&Default::default());
            {
                let mut pass = encoder.begin_compute_pass(&Default::default());
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, &group, &[]);
                pass.dispatch_workgroups(
                    (spec.columns as u32).div_ceil(8),
                    (spec.rows as u32).div_ceil(8),
                    1,
                );
            }
            for k in 1..=3 {
                let x = k * spec.columns / 4;
                let y = k * spec.rows / 4;
                encoder.copy_buffer_to_buffer(
                    &out,
                    ((y * spec.columns + x) * 8) as u64,
                    &staging,
                    ((k - 1) * 8) as u64,
                    8,
                );
            }
            Ok((out, staging, q.submit([encoder.finish()])))
        })?;
        let data = map(d, &staging, id)?;
        let mut checks = [None; 3];
        for (dst, bytes) in checks.iter_mut().zip(data.chunks_exact(8)) {
            *dst = decode(bytes)?;
        }
        let plane = GpuPlane {
            spec: *spec,
            device: d.clone(),
            queue: q.clone(),
            output,
            window: resident.window.clone(),
            resolved: std::sync::OnceLock::new(),
        };
        Ok((plane, checks))
    }
}

fn slab_pipeline(d: &w::Device, projection: &str) -> ResultGpu<w::ComputePipeline> {
    let module = checked(d, "shader", || {
        Ok(d.create_shader_module(w::ShaderModuleDescriptor {
            label: Some("slab"),
            source: w::ShaderSource::Wgsl([shader::COMMON, projection].concat().into()),
        }))
    })?;
    checked(d, "pipeline", || {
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

impl Resident {
    fn new(d: &w::Device, volume: &Arc<MprVolume>) -> ResultGpu<Self> {
        let store = volume.hu_store();
        let [x, y, z] = store.dimensions();
        if x.max(y).max(z) > d.limits().max_texture_dimension_3d as usize
            || store.voxel_count().ok_or("size")? > MAX_TEXTURE / 4
        {
            return Err("volume");
        }
        if (0..z).any(|i| store.frame_format(i) == Some(crate::hu_store::HuFormat::F64)) {
            return Err("hu64");
        }
        let pipeline = slab_pipeline(d, shader::ALIGNED)?;
        let texture = checked(d, "texture", || {
            Ok(d.create_texture(&w::TextureDescriptor {
                label: None,
                size: w::Extent3d {
                    width: x as u32,
                    height: y as u32,
                    depth_or_array_layers: z as u32,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: w::TextureDimension::D3,
                format: w::TextureFormat::R32Uint,
                usage: w::TextureUsages::COPY_DST | w::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            }))
        })?;
        Ok(Self {
            owner: Arc::downgrade(volume),
            texture,
            pipeline,
            oblique: None,
            window: display::pipeline(d)?,
            uploaded: 0,
        })
    }

    fn upload(
        &mut self,
        d: &w::Device,
        q: &w::Queue,
        store: &HuStore,
        cancel: &CancelFlag,
    ) -> ResultGpu<()> {
        let [x, y, z] = store.dimensions();
        if self.uploaded == z {
            return Ok(());
        }
        let mut data = Vec::new();
        data.try_reserve_exact(x * y * 4).map_err(|_| "memory")?;
        // Bound the queue's temporary upload allocations, including on cancellation.
        let batch = ((16 << 20) / (x * y * 4)).max(1);
        while self.uploaded < z {
            if cancel.is_cancelled() {
                return Err("cancel");
            }
            let end = (self.uploaded + batch).min(z);
            checked(d, "upload", || {
                for i in self.uploaded..end {
                    data.clear();
                    match store.frame_values(i).ok_or("stack")? {
                        FrameValues::I16(v) => {
                            for &a in v {
                                data.extend_from_slice(&f32::from(a).to_le_bytes());
                            }
                        }
                        FrameValues::F32(v) => {
                            for &a in v {
                                if !a.is_finite() || a.is_subnormal() {
                                    return Err("hu");
                                }
                                data.extend_from_slice(&a.to_le_bytes());
                            }
                        }
                        FrameValues::F64(_) => return Err("hu64"),
                    }
                    q.write_texture(
                        w::TexelCopyTextureInfo {
                            texture: &self.texture,
                            mip_level: 0,
                            origin: w::Origin3d {
                                x: 0,
                                y: 0,
                                z: i as u32,
                            },
                            aspect: w::TextureAspect::All,
                        },
                        &data,
                        w::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(x as u32 * 4),
                            rows_per_image: None,
                        },
                        w::Extent3d {
                            width: x as u32,
                            height: y as u32,
                            depth_or_array_layers: 1,
                        },
                    );
                }
                wait(d, q.submit([]))
            })?;
            self.uploaded = end;
        }
        Ok(())
    }
}

// Coordinate system: (continuous column, continuous row, physical depth).
// Axis 3 selects the separate common-grid oblique MIP pipeline.
fn parameters(
    stack: &SliceStack,
    s: &PlaneSampleSpec,
    slab: SlabSpec,
) -> ResultGpu<(Vec<u8>, bool)> {
    let f = &stack.frames[0];
    let axes = [f.column_dir, f.row_dir, stack.normal];
    let pitch = [f.column_spacing_mm(), f.row_spacing_mm(), 1.0];
    let normal = normalized(cross(s.column_dir, s.row_dir)).ok_or("axis")?;
    let axis = axes
        .iter()
        .position(|&a| {
            (0..3).all(|i| (normal[i] - a[i]).abs() < 1e-12)
                || (0..3).all(|i| (normal[i] + a[i]).abs() < 1e-12)
        })
        .unwrap_or(3);
    for (i, &a) in axes.iter().enumerate() {
        if (dot(a, a) - 1.0).abs() > 1e-12 || axes[..i].iter().any(|&b| dot(a, b).abs() > 1e-12) {
            return Err("basis");
        }
    }
    if !(slab.thickness_mm > 0.0 && slab.thickness_mm <= MAX_SLAB_THICKNESS_MM) {
        return Err("thickness");
    }
    let project = |v, scale: f64| {
        [
            dot(v, axes[0]) * scale / pitch[0],
            dot(v, axes[1]) * scale / pitch[1],
            dot(v, axes[2]) * scale,
        ]
    };
    let tol = |step: f64| (SAMPLE_EXACT_TOLERANCE_MM / step).min(1e-3);
    let mut args = vec![
        s.columns as f64,
        s.rows as f64,
        stack.frames.len() as f64,
        slab.thickness_mm * 0.5 / pitch[axis.min(2)],
        (f.columns - 1) as f64,
        (f.rows - 1) as f64,
        tol(pitch[0]),
        tol(pitch[1]),
        axis as f64,
        if slab.projection == SlabProjection::Mip {
            1.0
        } else {
            0.0
        },
    ];
    args.extend(project(sub(s.origin, stack.origin), 1.0));
    args.extend(project(s.column_dir, s.column_step_mm));
    args.extend(project(s.row_dir, s.row_step_mm));
    args.push(SAMPLE_EXACT_TOLERANCE_MM);
    for frame in &stack.frames {
        if frame.column_dir != axes[0]
            || frame.row_dir != axes[1]
            || frame.pixel_spacing != f.pixel_spacing
        {
            return Err("grid");
        }
        let [x, y, _] = project(sub(frame.position, stack.origin), 1.0);
        args.extend([frame.depth_mm, x, y]);
    }
    let common = args[20..]
        .chunks_exact(3)
        .all(|f| f[1] == args[21] && f[2] == args[22]);
    args.push(if common { 1.0 } else { 0.0 });
    if axis == 3 {
        if !common || slab.projection != SlabProjection::Mip {
            return Err("axis");
        }
        args.extend(project(normal, 1.0));
    }
    if args.iter().any(|a| !a.is_finite()) {
        return Err("grid");
    }
    Ok((
        args.into_iter().flat_map(f64::to_le_bytes).collect(),
        axis == 3,
    ))
}
