use anyhow::{anyhow, Context, Result};
use serde::Serialize;

#[derive(Clone, Debug, Serialize)]
pub struct GpuInfo {
    pub name: String,
    pub backend: String,
    pub device_type: String,
    pub vendor_id: u32,
    pub device_id: u32,
    /// False for software adapters such as Mesa llvmpipe.
    pub non_cpu_adapter: bool,
}

#[cfg(feature = "gpu-wgpu")]
pub fn list_adapters() -> Vec<GpuInfo> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    pollster::block_on(instance.enumerate_adapters(wgpu::Backends::all()))
        .into_iter()
        .map(|adapter| {
            let info = adapter.get_info();
            GpuInfo {
                name: info.name,
                backend: format!("{:?}", info.backend),
                device_type: format!("{:?}", info.device_type),
                vendor_id: info.vendor,
                device_id: info.device,
                non_cpu_adapter: adapter_priority(&info.device_type).is_some(),
            }
        })
        .collect()
}

#[cfg(not(feature = "gpu-wgpu"))]
pub fn list_adapters() -> Vec<GpuInfo> {
    Vec::new()
}

#[cfg(feature = "gpu-wgpu")]
fn adapter_priority(device_type: &wgpu::DeviceType) -> Option<u8> {
    match device_type {
        wgpu::DeviceType::DiscreteGpu => Some(3),
        wgpu::DeviceType::IntegratedGpu => Some(2),
        wgpu::DeviceType::VirtualGpu | wgpu::DeviceType::Other => Some(1),
        // CPU-backed adapters (e.g. llvmpipe / lavapipe) are not GPU execution.
        wgpu::DeviceType::Cpu => None,
    }
}

#[cfg(feature = "gpu-wgpu")]
pub async fn matmul(n: usize, a: &[f32], b: &[f32]) -> Result<Vec<f32>> {
    use anyhow::Context;
    use std::sync::mpsc;
    use wgpu::util::DeviceExt;

    crate::compute::validate_matrix(n, a, b, crate::compute::MAX_LOCAL_MATRIX_SIZE)?;

    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = instance
        .enumerate_adapters(wgpu::Backends::all())
        .await
        .into_iter()
        .filter_map(|adapter| {
            let priority = adapter_priority(&adapter.get_info().device_type)?;
            Some((priority, adapter))
        })
        .max_by_key(|(priority, _)| *priority)
        .map(|(_, adapter)| adapter)
        .context(
            "no non-CPU WGPU adapter found; software adapters are excluded from GPU execution",
        )?;

    let (device, queue) = adapter
        .request_device(&wgpu::DeviceDescriptor::default())
        .await
        .context("request WGPU device")?;

    let a_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("edge-compute-matrix-a"),
        contents: bytemuck::cast_slice(a),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let b_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("edge-compute-matrix-b"),
        contents: bytemuck::cast_slice(b),
        usage: wgpu::BufferUsages::STORAGE,
    });
    let output_size = (n * n * std::mem::size_of::<f32>()) as u64;
    let output_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("edge-compute-matrix-output"),
        size: output_size,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        mapped_at_creation: false,
    });
    let readback = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("edge-compute-matrix-readback"),
        size: output_size,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let dimensions = [n as u32];
    let dimensions_buffer = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some("edge-compute-matrix-dimensions"),
        contents: bytemuck::cast_slice(&dimensions),
        usage: wgpu::BufferUsages::UNIFORM,
    });

    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("edge-compute-matmul-shader"),
        source: wgpu::ShaderSource::Wgsl(std::borrow::Cow::Borrowed(MATMUL_SHADER)),
    });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
        label: Some("edge-compute-matmul-pipeline"),
        layout: None,
        module: &shader,
        entry_point: Some("main"),
        compilation_options: Default::default(),
        cache: None,
    });
    let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("edge-compute-matmul-bind-group"),
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: a_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: b_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: output_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: dimensions_buffer.as_entire_binding(),
            },
        ],
    });

    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("edge-compute-matmul-encoder"),
    });
    {
        let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("edge-compute-matmul-pass"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&pipeline);
        pass.set_bind_group(0, &bind_group, &[]);
        let groups = n.div_ceil(8) as u32;
        pass.dispatch_workgroups(groups, groups, 1);
    }
    encoder.copy_buffer_to_buffer(&output_buffer, 0, &readback, 0, output_size);
    queue.submit([encoder.finish()]);

    let slice = readback.slice(..);
    let (sender, receiver) = mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |result| {
        let _ = sender.send(result);
    });
    device.poll(wgpu::PollType::wait_indefinitely())?;
    receiver
        .recv()
        .context("GPU readback callback was dropped")?
        .map_err(|error| anyhow!("GPU readback failed: {error:?}"))?;

    let mapped = slice
        .get_mapped_range()
        .map_err(|error| anyhow!("GPU buffer map failed: {error:?}"))?;
    let output = bytemuck::cast_slice::<u8, f32>(&mapped).to_vec();
    drop(mapped);
    readback.unmap();

    Ok(output)
}

#[cfg(not(feature = "gpu-wgpu"))]
pub async fn matmul(_n: usize, _a: &[f32], _b: &[f32]) -> Result<Vec<f32>> {
    Err(anyhow!(
        "GPU support is not compiled in; rebuild with --features gpu-wgpu"
    ))
}

#[cfg(feature = "gpu-wgpu")]
const MATMUL_SHADER: &str = r#"
struct Dimensions {
    n: u32,
};

@group(0) @binding(0) var<storage, read> matrix_a: array<f32>;
@group(0) @binding(1) var<storage, read> matrix_b: array<f32>;
@group(0) @binding(2) var<storage, read_write> matrix_out: array<f32>;
@group(0) @binding(3) var<uniform> dimensions: Dimensions;

@compute @workgroup_size(8, 8, 1)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
    let row = gid.y;
    let column = gid.x;
    let n = dimensions.n;

    if row >= n || column >= n {
        return;
    }

    var sum = 0.0;
    for (var k = 0u; k < n; k = k + 1u) {
        sum = sum + matrix_a[row * n + k] * matrix_b[k * n + column];
    }
    matrix_out[row * n + column] = sum;
}
"#;

#[cfg(all(test, feature = "gpu-wgpu"))]
mod tests {
    use super::adapter_priority;

    #[test]
    fn rejects_cpu_software_adapters_for_gpu_execution() {
        assert_eq!(adapter_priority(&wgpu::DeviceType::Cpu), None);
    }

    #[test]
    fn prefers_discrete_then_integrated_gpu_adapters() {
        assert_eq!(adapter_priority(&wgpu::DeviceType::DiscreteGpu), Some(3));
        assert_eq!(adapter_priority(&wgpu::DeviceType::IntegratedGpu), Some(2));
        assert_eq!(adapter_priority(&wgpu::DeviceType::VirtualGpu), Some(1));
        assert_eq!(adapter_priority(&wgpu::DeviceType::Other), Some(1));
    }
}
