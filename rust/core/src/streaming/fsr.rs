//! AMD FidelityFX FSR 1.x (EASU + RCAS) на клиенте через Vulkan compute.
//!
//! Шейдеры собраны из открытого `ffx_a.h`/`ffx_fsr1.h` (MIT, AMD FidelityFX
//! FSR 1.20210629) в SPIR-V и встроены в бинарь; Vulkan (`libvulkan.so.1`)
//! загружается ash в рантайме. Масштабирование идёт без очередей кадров:
//! NV12 → RGBA (compute) → EASU → RCAS в одном командном буфере.
//!
//! Если исходное разрешение совпадает с целевым, EASU пропускается и
//! выполняется только RCAS-резкость. FSR независим от производителя GPU.

use std::ffi::CStr;

use ash::vk;
use serde::{Deserialize, Serialize};

use crate::streaming::decoder::DecodedFrame;
use crate::streaming::diagnostics::{stream_error, stream_log};
use crate::streaming::ffi::monotonic_us;

const NV12_TO_RGBA_SPV: &[u8] = include_bytes!("shaders/nv12_to_rgba.spv");
const FSR_EASU_SPV: &[u8] = include_bytes!("shaders/fsr_easu.spv");
const FSR_RCAS_SPV: &[u8] = include_bytes!("shaders/fsr_rcas.spv");

const DISPATCH_LOCAL: u32 = 16;

/// Настройки FSR, приходящие из UI клиента.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FsrSettings {
    pub enabled: bool,
    /// 0.0 — без повышения резкости, 1.0 — максимальная резкость RCAS.
    pub sharpness: f32,
    pub target: FsrTarget,
}

impl Default for FsrSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            sharpness: 0.5,
            target: FsrTarget::Auto,
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "mode", rename_all = "camelCase")]
pub enum FsrTarget {
    /// Автоматически: собственное разрешение экрана клиента.
    Auto,
    #[serde(rename_all = "camelCase")]
    Custom { width: u32, height: u32 },
}

impl FsrSettings {
    pub fn normalized(mut self) -> Self {
        self.sharpness = self.sharpness.clamp(0.0, 1.0);
        if let FsrTarget::Custom { width, height } = &mut self.target {
            *width = (*width).clamp(64, 8192) & !1;
            *height = (*height).clamp(64, 8192) & !1;
        }
        self
    }

    /// Целевое разрешение с учётом экрана клиента и нативного разрешения игры.
    pub fn resolve_target(&self, input_w: u32, input_h: u32, screen_w: u32, screen_h: u32) -> (u32, u32) {
        let (w, h) = match self.target {
            FsrTarget::Auto => (screen_w.max(2), screen_h.max(2)),
            FsrTarget::Custom { width, height } => (width.max(2), height.max(2)),
        };
        // Не позволяем апскейлить выше 4x и уменьшать ниже входного размера.
        let min_w = input_w.max(2);
        let min_h = input_h.max(2);
        let clamped_w = w.clamp(min_w, min_w.saturating_mul(4).min(8192));
        let clamped_h = h.clamp(min_h, min_h.saturating_mul(4).min(8192));
        ((clamped_w + 1) & !1, (clamped_h + 1) & !1)
    }

    /// Sharpness в UI (0..1) → stops для FsrRcasCon (0 — максимум, 2 — мягко).
    pub fn rcas_stops(&self) -> f32 {
        (1.0 - self.sharpness.clamp(0.0, 1.0)) * 2.0
    }
}

/// Обработанный кадр BGRA8 (для вывода через графический конвейер клиента).
#[derive(Debug, Clone)]
pub struct FsrFrame {
    pub data: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub fsr_us: u64,
    pub upscaled: bool,
}

struct VkContext {
    _entry: ash::Entry,
    instance: ash::Instance,
    device: ash::Device,
    queue: vk::Queue,
    command_pool: vk::CommandPool,
    command_buffer: vk::CommandBuffer,
    mem_props: vk::PhysicalDeviceMemoryProperties,
    sampler_linear: vk::Sampler,
    sampler_nearest: vk::Sampler,
    convert_layout: vk::DescriptorSetLayout,
    easu_layout: vk::DescriptorSetLayout,
    rcas_layout: vk::DescriptorSetLayout,
    convert_pipeline_layout: vk::PipelineLayout,
    easu_pipeline_layout: vk::PipelineLayout,
    rcas_pipeline_layout: vk::PipelineLayout,
    convert_pipeline: vk::Pipeline,
    easu_pipeline: vk::Pipeline,
    rcas_pipeline: vk::Pipeline,
    device_name: String,
}

impl VkContext {
    fn new() -> Result<Self, String> {
        let entry = unsafe { ash::Entry::load() }.map_err(|error| format!("Vulkan: libvulkan.so.1 unavailable ({error})"))?;
        let app_name = CStr::from_bytes_with_nul(b"ProteWine Streaming\0").unwrap();
        let app_info = vk::ApplicationInfo {
            p_application_name: app_name.as_ptr(),
            application_version: 1,
            p_engine_name: app_name.as_ptr(),
            engine_version: 1,
            api_version: vk::API_VERSION_1_1.into(),
            ..Default::default()
        };
        let instance_info = vk::InstanceCreateInfo {
            p_application_info: &app_info,
            ..Default::default()
        };
        let instance = unsafe { entry.create_instance(&instance_info, None) }
            .map_err(|error| format!("Vulkan instance: {error}"))?;
        let devices = unsafe { instance.enumerate_physical_devices() }
            .map_err(|error| format!("Vulkan devices: {error}"))?;
        let mut chosen = None;
        for physical_device in devices {
            let props = unsafe { instance.get_physical_device_properties(physical_device) };
            let queue_families = unsafe { instance.get_physical_device_queue_family_properties(physical_device) };
            let compute_family = queue_families.iter().position(|family| {
                family.queue_flags.contains(vk::QueueFlags::COMPUTE)
                    && family.queue_flags.contains(vk::QueueFlags::TRANSFER)
            });
            let Some(queue_family) = compute_family else {
                continue;
            };
            // Проверяем возможность storage image RGBA8 (RCAS/EASU output).
            let format_props = unsafe {
                instance.get_physical_device_format_properties(physical_device, vk::Format::R8G8B8A8_UNORM)
            };
            let storage_ok = format_props
                .optimal_tiling_features
                .contains(vk::FormatFeatureFlags::STORAGE_IMAGE);
            let sampled_ok = format_props
                .optimal_tiling_features
                .contains(vk::FormatFeatureFlags::SAMPLED_IMAGE);
            if !storage_ok || !sampled_ok {
                continue;
            }
            let name = unsafe { CStr::from_ptr(props.device_name.as_ptr()) }
                .to_string_lossy()
                .into_owned();
            chosen = Some((physical_device, queue_family as u32, name));
            break;
        }
        let Some((physical_device, queue_family, device_name)) = chosen else {
            return Err("Vulkan: no device with compute and storage image support for FSR".to_string());
        };
        let priorities = [1.0f32];
        let queue_info = vk::DeviceQueueCreateInfo {
            queue_family_index: queue_family,
            queue_count: 1,
            p_queue_priorities: priorities.as_ptr(),
            ..Default::default()
        };
        let device_info = vk::DeviceCreateInfo {
            queue_create_info_count: 1,
            p_queue_create_infos: &queue_info,
            ..Default::default()
        };
        let device = unsafe { instance.create_device(physical_device, &device_info, None) }
            .map_err(|error| format!("Vulkan device: {error}"))?;
        let queue = unsafe { device.get_device_queue(queue_family, 0) };
        let pool_info = vk::CommandPoolCreateInfo {
            queue_family_index: queue_family,
            flags: vk::CommandPoolCreateFlags::RESET_COMMAND_BUFFER,
            ..Default::default()
        };
        let command_pool = unsafe { device.create_command_pool(&pool_info, None) }
            .map_err(|error| format!("Vulkan command pool: {error}"))?;
        let alloc_info = vk::CommandBufferAllocateInfo {
            command_pool,
            level: vk::CommandBufferLevel::PRIMARY,
            command_buffer_count: 1,
            ..Default::default()
        };
        let command_buffers = unsafe { device.allocate_command_buffers(&alloc_info) }
            .map_err(|error| format!("Vulkan command buffer: {error}"))?;
        let command_buffer = command_buffers[0];
        let mem_props = unsafe { instance.get_physical_device_memory_properties(physical_device) };

        let sampler_linear = create_sampler(&device, vk::Filter::LINEAR)?;
        let sampler_nearest = create_sampler(&device, vk::Filter::NEAREST)?;

        let convert_layout = create_descriptor_layout(
            &device,
            &[
                (0, vk::DescriptorType::COMBINED_IMAGE_SAMPLER),
                (1, vk::DescriptorType::COMBINED_IMAGE_SAMPLER),
                (2, vk::DescriptorType::STORAGE_IMAGE),
            ],
        )?;
        let easu_layout = create_descriptor_layout(
            &device,
            &[
                (0, vk::DescriptorType::COMBINED_IMAGE_SAMPLER),
                (1, vk::DescriptorType::STORAGE_IMAGE),
            ],
        )?;
        let rcas_layout = create_descriptor_layout(
            &device,
            &[
                (0, vk::DescriptorType::COMBINED_IMAGE_SAMPLER),
                (1, vk::DescriptorType::STORAGE_IMAGE),
            ],
        )?;

        let convert_pipeline_layout = create_pipeline_layout(&device, convert_layout, 0)?;
        let easu_pipeline_layout = create_pipeline_layout(&device, easu_layout, 64)?;
        let rcas_pipeline_layout = create_pipeline_layout(&device, rcas_layout, 16)?;

        let convert_pipeline = create_compute_pipeline(&device, convert_pipeline_layout, NV12_TO_RGBA_SPV, "nv12_to_rgba")?;
        let easu_pipeline = create_compute_pipeline(&device, easu_pipeline_layout, FSR_EASU_SPV, "fsr_easu")?;
        let rcas_pipeline = create_compute_pipeline(&device, rcas_pipeline_layout, FSR_RCAS_SPV, "fsr_rcas")?;

        stream_log("fsr", &format!("Vulkan compute FSR ready: {device_name}"));
        Ok(Self {
            _entry: entry,
            instance,
            device,
            queue,
            command_pool,
            command_buffer,
            mem_props,
            sampler_linear,
            sampler_nearest,
            convert_layout,
            easu_layout,
            rcas_layout,
            convert_pipeline_layout,
            easu_pipeline_layout,
            rcas_pipeline_layout,
            convert_pipeline,
            easu_pipeline,
            rcas_pipeline,
            device_name,
        })
    }

    fn find_memory_type(&self, type_bits: u32, required: vk::MemoryPropertyFlags) -> Result<u32, String> {
        for index in 0..self.mem_props.memory_type_count {
            let memory_type = self.mem_props.memory_types[index as usize];
            if (type_bits & (1 << index)) != 0
                && memory_type.property_flags.contains(required)
            {
                return Ok(index);
            }
        }
        Err("Vulkan: suitable memory type not found".to_string())
    }
}

impl Drop for VkContext {
    fn drop(&mut self) {
        unsafe {
            let _ = self.device.device_wait_idle();
            self.device.destroy_pipeline(self.convert_pipeline, None);
            self.device.destroy_pipeline(self.easu_pipeline, None);
            self.device.destroy_pipeline(self.rcas_pipeline, None);
            self.device.destroy_pipeline_layout(self.convert_pipeline_layout, None);
            self.device.destroy_pipeline_layout(self.easu_pipeline_layout, None);
            self.device.destroy_pipeline_layout(self.rcas_pipeline_layout, None);
            self.device.destroy_descriptor_set_layout(self.convert_layout, None);
            self.device.destroy_descriptor_set_layout(self.easu_layout, None);
            self.device.destroy_descriptor_set_layout(self.rcas_layout, None);
            self.device.destroy_sampler(self.sampler_linear, None);
            self.device.destroy_sampler(self.sampler_nearest, None);
            self.device.destroy_command_pool(self.command_pool, None);
            self.device.destroy_device(None);
            self.instance.destroy_instance(None);
        }
    }
}

fn create_sampler(device: &ash::Device, filter: vk::Filter) -> Result<vk::Sampler, String> {
    let info = vk::SamplerCreateInfo {
        mag_filter: filter,
        min_filter: filter,
        mipmap_mode: vk::SamplerMipmapMode::NEAREST,
        address_mode_u: vk::SamplerAddressMode::CLAMP_TO_EDGE,
        address_mode_v: vk::SamplerAddressMode::CLAMP_TO_EDGE,
        address_mode_w: vk::SamplerAddressMode::CLAMP_TO_EDGE,
        ..Default::default()
    };
    unsafe { device.create_sampler(&info, None) }.map_err(|error| format!("Vulkan sampler: {error}"))
}

fn create_descriptor_layout(
    device: &ash::Device,
    bindings: &[(u32, vk::DescriptorType)],
) -> Result<vk::DescriptorSetLayout, String> {
    let native: Vec<vk::DescriptorSetLayoutBinding> = bindings
        .iter()
        .map(|(binding, descriptor_type)| vk::DescriptorSetLayoutBinding {
            binding: *binding,
            descriptor_type: *descriptor_type,
            descriptor_count: 1,
            stage_flags: vk::ShaderStageFlags::COMPUTE,
            p_immutable_samplers: std::ptr::null(),
            _marker: std::marker::PhantomData,
        })
        .collect();
    let info = vk::DescriptorSetLayoutCreateInfo {
        binding_count: native.len() as u32,
        p_bindings: native.as_ptr(),
        ..Default::default()
    };
    unsafe { device.create_descriptor_set_layout(&info, None) }
        .map_err(|error| format!("Vulkan descriptor layout: {error}"))
}

fn create_pipeline_layout(
    device: &ash::Device,
    set_layout: vk::DescriptorSetLayout,
    push_size: u32,
) -> Result<vk::PipelineLayout, String> {
    let push = vk::PushConstantRange {
        stage_flags: vk::ShaderStageFlags::COMPUTE,
        offset: 0,
        size: push_size,
    };
    let info = vk::PipelineLayoutCreateInfo {
        set_layout_count: 1,
        p_set_layouts: &set_layout,
        push_constant_range_count: if push_size > 0 { 1 } else { 0 },
        p_push_constant_ranges: if push_size > 0 { &push } else { std::ptr::null() },
        ..Default::default()
    };
    unsafe { device.create_pipeline_layout(&info, None) }
        .map_err(|error| format!("Vulkan pipeline layout: {error}"))
}

fn create_compute_pipeline(
    device: &ash::Device,
    layout: vk::PipelineLayout,
    spv: &[u8],
    label: &str,
) -> Result<vk::Pipeline, String> {
    if spv.len() % 4 != 0 {
        return Err(format!("SPIR-V {label}: size is not a multiple of 4"));
    }
    let words: Vec<u32> = spv
        .chunks_exact(4)
        .map(|chunk| u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
        .collect();
    let module_info = vk::ShaderModuleCreateInfo {
        code_size: spv.len(),
        p_code: words.as_ptr(),
        ..Default::default()
    };
    let module = unsafe { device.create_shader_module(&module_info, None) }
        .map_err(|error| format!("Vulkan shader module {label}: {error}"))?;
    let main_name = CStr::from_bytes_with_nul(b"main\0").unwrap();
    let stage = vk::PipelineShaderStageCreateInfo {
        stage: vk::ShaderStageFlags::COMPUTE,
        module,
        p_name: main_name.as_ptr(),
        ..Default::default()
    };
    let info = vk::ComputePipelineCreateInfo {
        stage,
        layout,
        ..Default::default()
    };
    let pipelines = unsafe {
        device.create_compute_pipelines(vk::PipelineCache::null(), &[info], None)
    };
    unsafe { device.destroy_shader_module(module, None) };
    match pipelines {
        Ok(mut list) if !list.is_empty() => Ok(list.remove(0)),
        Ok(_) => Err(format!("Vulkan pipeline {label}: empty result")),
        Err((_, code)) => Err(format!("Vulkan pipeline {label}: {code}")),
    }
}

struct ImageResource {
    image: vk::Image,
    view: vk::ImageView,
    memory: vk::DeviceMemory,
}

struct BufferResource {
    buffer: vk::Buffer,
    memory: vk::DeviceMemory,
    ptr: *mut u8,
}

struct FrameCache {
    device: ash::Device,
    in_w: u32,
    in_h: u32,
    out_w: u32,
    out_h: u32,
    luma: ImageResource,
    uv: ImageResource,
    rgba_in: ImageResource,
    easu: ImageResource,
    final_out: ImageResource,
    input_stage: BufferResource,
    output_stage: BufferResource,
    descriptor_pool: vk::DescriptorPool,
    convert_set: vk::DescriptorSet,
    easu_set: vk::DescriptorSet,
    rcas_set: vk::DescriptorSet,
}

impl FrameCache {
    fn create(ctx: &VkContext, in_w: u32, in_h: u32, out_w: u32, out_h: u32) -> Result<Self, String> {
        let device = ctx.device.clone();
        let usage = vk::ImageUsageFlags::TRANSFER_DST
            | vk::ImageUsageFlags::TRANSFER_SRC
            | vk::ImageUsageFlags::SAMPLED
            | vk::ImageUsageFlags::STORAGE;
        let luma = create_image(ctx, in_w, in_h, vk::Format::R8_UNORM, usage)?;
        let uv = create_image(ctx, in_w / 2, in_h / 2, vk::Format::R8G8_UNORM, usage)?;
        let rgba_in = create_image(ctx, in_w, in_h, vk::Format::R8G8B8A8_UNORM, usage)?;
        let easu = create_image(ctx, out_w, out_h, vk::Format::R8G8B8A8_UNORM, usage)?;
        let final_out = create_image(ctx, out_w, out_h, vk::Format::R8G8B8A8_UNORM, usage)?;

        let input_stage = create_host_buffer(ctx, (in_w as usize) * (in_h as usize) * 3 / 2)?;
        let output_stage = create_host_buffer(ctx, (out_w as usize) * (out_h as usize) * 4)?;

        let pool_sizes = [
            vk::DescriptorPoolSize {
                ty: vk::DescriptorType::COMBINED_IMAGE_SAMPLER,
                descriptor_count: 4,
            },
            vk::DescriptorPoolSize {
                ty: vk::DescriptorType::STORAGE_IMAGE,
                descriptor_count: 5,
            },
        ];
        let pool_info = vk::DescriptorPoolCreateInfo {
            max_sets: 3,
            pool_size_count: pool_sizes.len() as u32,
            p_pool_sizes: pool_sizes.as_ptr(),
            ..Default::default()
        };
        let descriptor_pool = unsafe { device.create_descriptor_pool(&pool_info, None) }
            .map_err(|error| format!("Vulkan descriptor pool: {error}"))?;
        let layouts = [ctx.convert_layout, ctx.easu_layout, ctx.rcas_layout];
        let alloc_info = vk::DescriptorSetAllocateInfo {
            descriptor_pool,
            descriptor_set_count: layouts.len() as u32,
            p_set_layouts: layouts.as_ptr(),
            ..Default::default()
        };
        let sets = unsafe { device.allocate_descriptor_sets(&alloc_info) }
            .map_err(|error| format!("Vulkan descriptor sets: {error}"))?;
        let convert_set = sets[0];
        let easu_set = sets[1];
        let rcas_set = sets[2];

        let conv_sampled = [
            vk::DescriptorImageInfo {
                sampler: ctx.sampler_nearest,
                image_view: luma.view,
                image_layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            },
            vk::DescriptorImageInfo {
                sampler: ctx.sampler_nearest,
                image_view: uv.view,
                image_layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            },
        ];
        let conv_storage = [vk::DescriptorImageInfo {
            sampler: vk::Sampler::null(),
            image_view: rgba_in.view,
            image_layout: vk::ImageLayout::GENERAL,
        }];
        write_descriptor_set(&device, convert_set, 0, vk::DescriptorType::COMBINED_IMAGE_SAMPLER, &conv_sampled[..1]);
        write_descriptor_set(&device, convert_set, 1, vk::DescriptorType::COMBINED_IMAGE_SAMPLER, &conv_sampled[1..2]);
        write_descriptor_set(&device, convert_set, 2, vk::DescriptorType::STORAGE_IMAGE, &conv_storage);

        let easu_sampled = [vk::DescriptorImageInfo {
            sampler: ctx.sampler_linear,
            image_view: rgba_in.view,
            image_layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        }];
        let easu_storage = [vk::DescriptorImageInfo {
            sampler: vk::Sampler::null(),
            image_view: easu.view,
            image_layout: vk::ImageLayout::GENERAL,
        }];
        write_descriptor_set(&device, easu_set, 0, vk::DescriptorType::COMBINED_IMAGE_SAMPLER, &easu_sampled);
        write_descriptor_set(&device, easu_set, 1, vk::DescriptorType::STORAGE_IMAGE, &easu_storage);

        let rcas_sampled = [vk::DescriptorImageInfo {
            sampler: ctx.sampler_linear,
            image_view: easu.view,
            image_layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        }];
        let rcas_storage = [vk::DescriptorImageInfo {
            sampler: vk::Sampler::null(),
            image_view: final_out.view,
            image_layout: vk::ImageLayout::GENERAL,
        }];
        write_descriptor_set(&device, rcas_set, 0, vk::DescriptorType::COMBINED_IMAGE_SAMPLER, &rcas_sampled);
        write_descriptor_set(&device, rcas_set, 1, vk::DescriptorType::STORAGE_IMAGE, &rcas_storage);

        Ok(Self {
            device,
            in_w,
            in_h,
            out_w,
            out_h,
            luma,
            uv,
            rgba_in,
            easu,
            final_out,
            input_stage,
            output_stage,
            descriptor_pool,
            convert_set,
            easu_set,
            rcas_set,
        })
    }
}

impl Drop for FrameCache {
    fn drop(&mut self) {
        unsafe {
            let _ = self.device.device_wait_idle();
            self.device.destroy_descriptor_pool(self.descriptor_pool, None);
            destroy_buffer(&self.device, &self.input_stage);
            destroy_buffer(&self.device, &self.output_stage);
            destroy_image(&self.device, &self.luma);
            destroy_image(&self.device, &self.uv);
            destroy_image(&self.device, &self.rgba_in);
            destroy_image(&self.device, &self.easu);
            destroy_image(&self.device, &self.final_out);
        }
    }
}

fn destroy_image(device: &ash::Device, image: &ImageResource) {
    unsafe {
        device.destroy_image_view(image.view, None);
        device.destroy_image(image.image, None);
        device.free_memory(image.memory, None);
    }
}

fn destroy_buffer(device: &ash::Device, buffer: &BufferResource) {
    unsafe {
        device.unmap_memory(buffer.memory);
        device.destroy_buffer(buffer.buffer, None);
        device.free_memory(buffer.memory, None);
    }
}

fn create_image(
    ctx: &VkContext,
    width: u32,
    height: u32,
    format: vk::Format,
    usage: vk::ImageUsageFlags,
) -> Result<ImageResource, String> {
    let info = vk::ImageCreateInfo {
        image_type: vk::ImageType::TYPE_2D,
        format,
        extent: vk::Extent3D {
            width,
            height,
            depth: 1,
        },
        mip_levels: 1,
        array_layers: 1,
        samples: vk::SampleCountFlags::TYPE_1,
        tiling: vk::ImageTiling::OPTIMAL,
        usage,
        sharing_mode: vk::SharingMode::EXCLUSIVE,
        initial_layout: vk::ImageLayout::UNDEFINED,
        ..Default::default()
    };
    let image = unsafe { ctx.device.create_image(&info, None) }
        .map_err(|error| format!("Vulkan image {width}x{height}: {error}"))?;
    let requirements = unsafe { ctx.device.get_image_memory_requirements(image) };
    let memory_type = ctx.find_memory_type(requirements.memory_type_bits, vk::MemoryPropertyFlags::DEVICE_LOCAL)?;
    let alloc = vk::MemoryAllocateInfo {
        allocation_size: requirements.size,
        memory_type_index: memory_type,
        ..Default::default()
    };
    let memory = unsafe { ctx.device.allocate_memory(&alloc, None) }
        .map_err(|error| format!("Vulkan image memory: {error}"))?;
    unsafe { ctx.device.bind_image_memory(image, memory, 0) }
        .map_err(|error| format!("Vulkan bind image: {error}"))?;
    let view_info = vk::ImageViewCreateInfo {
        image,
        view_type: vk::ImageViewType::TYPE_2D,
        format,
        subresource_range: vk::ImageSubresourceRange {
            aspect_mask: vk::ImageAspectFlags::COLOR,
            base_mip_level: 0,
            level_count: 1,
            base_array_layer: 0,
            layer_count: 1,
        },
        ..Default::default()
    };
    let view = unsafe { ctx.device.create_image_view(&view_info, None) }
        .map_err(|error| format!("Vulkan image view: {error}"))?;
    Ok(ImageResource { image, view, memory })
}

fn create_host_buffer(ctx: &VkContext, size: usize) -> Result<BufferResource, String> {
    let info = vk::BufferCreateInfo {
        size: size as u64,
        usage: vk::BufferUsageFlags::TRANSFER_SRC | vk::BufferUsageFlags::TRANSFER_DST,
        sharing_mode: vk::SharingMode::EXCLUSIVE,
        ..Default::default()
    };
    let buffer = unsafe { ctx.device.create_buffer(&info, None) }
        .map_err(|error| format!("Vulkan buffer: {error}"))?;
    let requirements = unsafe { ctx.device.get_buffer_memory_requirements(buffer) };
    let memory_type = ctx.find_memory_type(
        requirements.memory_type_bits,
        vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
    )?;
    let alloc = vk::MemoryAllocateInfo {
        allocation_size: requirements.size,
        memory_type_index: memory_type,
        ..Default::default()
    };
    let memory = unsafe { ctx.device.allocate_memory(&alloc, None) }
        .map_err(|error| format!("Vulkan buffer memory: {error}"))?;
    unsafe { ctx.device.bind_buffer_memory(buffer, memory, 0) }
        .map_err(|error| format!("Vulkan bind buffer: {error}"))?;
    let ptr = unsafe { ctx.device.map_memory(memory, 0, requirements.size, vk::MemoryMapFlags::empty()) }
        .map_err(|error| format!("Vulkan map memory: {error}"))? as *mut u8;
    Ok(BufferResource {
        buffer,
        memory,
        ptr,
    })
}

fn write_descriptor_set(
    device: &ash::Device,
    set: vk::DescriptorSet,
    binding: u32,
    descriptor_type: vk::DescriptorType,
    infos: &[vk::DescriptorImageInfo],
) {
    let write = vk::WriteDescriptorSet {
        dst_set: set,
        dst_binding: binding,
        descriptor_count: infos.len() as u32,
        descriptor_type,
        p_image_info: infos.as_ptr(),
        ..Default::default()
    };
    unsafe { device.update_descriptor_sets(&[write], &[]) };
}

fn image_barrier(
    device: &ash::Device,
    cmd: vk::CommandBuffer,
    image: vk::Image,
    old_layout: vk::ImageLayout,
    new_layout: vk::ImageLayout,
    src_stage: vk::PipelineStageFlags,
    dst_stage: vk::PipelineStageFlags,
    src_access: vk::AccessFlags,
    dst_access: vk::AccessFlags,
) {
    let barrier = vk::ImageMemoryBarrier {
        src_access_mask: src_access,
        dst_access_mask: dst_access,
        old_layout,
        new_layout,
        src_queue_family_index: vk::QUEUE_FAMILY_IGNORED,
        dst_queue_family_index: vk::QUEUE_FAMILY_IGNORED,
        image,
        subresource_range: vk::ImageSubresourceRange {
            aspect_mask: vk::ImageAspectFlags::COLOR,
            base_mip_level: 0,
            level_count: 1,
            base_array_layer: 0,
            layer_count: 1,
        },
        ..Default::default()
    };
    unsafe {
        device.cmd_pipeline_barrier(
            cmd,
            src_stage,
            dst_stage,
            vk::DependencyFlags::empty(),
            &[],
            &[],
            &[barrier],
        );
    }
}

fn easu_constants(in_w: u32, in_h: u32, out_w: u32, out_h: u32) -> [[u32; 4]; 4] {
    let iw = in_w as f32;
    let ih = in_h as f32;
    let ow = out_w as f32;
    let oh = out_h as f32;
    let bits = |value: f32| value.to_bits();
    [
        [
            bits(iw / ow),
            bits(ih / oh),
            bits(0.5 * iw / ow - 0.5),
            bits(0.5 * ih / oh - 0.5),
        ],
        [bits(1.0 / iw), bits(1.0 / ih), bits(1.0 / iw), bits(-1.0 / ih)],
        [bits(-1.0 / iw), bits(2.0 / ih), bits(1.0 / iw), bits(2.0 / ih)],
        [0, bits(4.0 / ih), 0, 0],
    ]
}

fn rcas_constants(sharpness_stops: f32) -> [u32; 4] {
    let sharpness = 2f32.powf(-sharpness_stops);
    let half = f32::to_bits(sharpness);
    let packed = half.to_le_bytes();
    let con1 = u16::from_le_bytes([packed[0], packed[1]]);
    [f32::to_bits(sharpness), (u32::from(con1) | (u32::from(con1) << 16)), 0, 0]
}

/// Процессор FSR 1.x на Vulkan compute (переиспользует ресурсы под размеры).
pub struct FsrProcessor {
    ctx: VkContext,
    cache: Option<FrameCache>,
}

impl Drop for FsrProcessor {
    fn drop(&mut self) {
        // FrameCache использует device из VkContext: освобождаем кэш до того,
        // как VkContext уничтожит Vulkan device (порядок полей структуры сам
        // по себе этого не гарантирует).
        self.cache = None;
    }
}

impl FsrProcessor {
    pub fn new() -> Result<Self, String> {
        let ctx = VkContext::new()?;
        Ok(Self { ctx, cache: None })
    }

    pub fn device_name(&self) -> &str {
        &self.ctx.device_name
    }

    fn ensure_cache<'a>(
        ctx: &VkContext,
        slot: &'a mut Option<FrameCache>,
        in_w: u32,
        in_h: u32,
        out_w: u32,
        out_h: u32,
    ) -> Result<&'a FrameCache, String> {
        let recreate = match slot {
            Some(cache) => {
                cache.in_w != in_w || cache.in_h != in_h || cache.out_w != out_w || cache.out_h != out_h
            }
            None => true,
        };
        if recreate {
            *slot = None;
            *slot = Some(FrameCache::create(ctx, in_w, in_h, out_w, out_h)?);
        }
        Ok(slot.as_ref().unwrap())
    }

    /// NV12 кадр → BGRA целевого разрешения через EASU (+ RCAS резкость).
    ///
    /// При равенстве входного и выходного разрешения EASU пропускается.
    pub fn process(
        &mut self,
        frame: &DecodedFrame,
        target_w: u32,
        target_h: u32,
        sharpness: f32,
    ) -> Result<FsrFrame, String> {
        let started = monotonic_us();
        let in_w = (frame.width.saturating_add(1) & !1).max(2);
        let in_h = (frame.height.saturating_add(1) & !1).max(2);
        let out_w = (target_w.max(in_w).saturating_add(1) & !1).min(8192);
        let out_h = (target_h.max(in_h).saturating_add(1) & !1).min(8192);
        if in_w > 8192 || in_h > 8192 {
            return Err(format!("FSR: input resolution {in_w}x{in_h} is too large"));
        }
        let upscaled = out_w != in_w || out_h != in_h;
        let FsrProcessor { ctx, cache: cache_slot } = self;
        let cache = FsrProcessor::ensure_cache(&*ctx, cache_slot, in_w, in_h, out_w, out_h)?;
        upload_nv12_to_stage(frame, in_w, in_h, cache.input_stage.ptr)?;

        let device = ctx.device.clone();
        let cmd = ctx.command_buffer;
        let result = (|| -> Result<(), String> {
            unsafe {
                device.reset_command_buffer(cmd, vk::CommandBufferResetFlags::empty())
                    .map_err(|error| format!("FSR reset cmd: {error}"))?;
                device.begin_command_buffer(cmd, &vk::CommandBufferBeginInfo::default())
                    .map_err(|error| format!("FSR begin cmd: {error}"))?;
            }
            let top = vk::PipelineStageFlags::TOP_OF_PIPE;
            let transfer = vk::PipelineStageFlags::TRANSFER;
            let compute = vk::PipelineStageFlags::COMPUTE_SHADER;
            // Загрузка NV12 в R8/R8G8 текстуры.
            image_barrier(&device, cmd, cache.luma.image, vk::ImageLayout::UNDEFINED, vk::ImageLayout::TRANSFER_DST_OPTIMAL, top, transfer, vk::AccessFlags::empty(), vk::AccessFlags::TRANSFER_WRITE);
            image_barrier(&device, cmd, cache.uv.image, vk::ImageLayout::UNDEFINED, vk::ImageLayout::TRANSFER_DST_OPTIMAL, top, transfer, vk::AccessFlags::empty(), vk::AccessFlags::TRANSFER_WRITE);
            let regions = [
                vk::BufferImageCopy {
                    buffer_offset: 0,
                    buffer_row_length: in_w,
                    buffer_image_height: in_h,
                    image_subresource: vk::ImageSubresourceLayers {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        mip_level: 0,
                        base_array_layer: 0,
                        layer_count: 1,
                    },
                    image_offset: vk::Offset3D { x: 0, y: 0, z: 0 },
                    image_extent: vk::Extent3D { width: in_w, height: in_h, depth: 1 },
                },
                vk::BufferImageCopy {
                    buffer_offset: u64::from(in_w * in_h),
                    buffer_row_length: in_w / 2,
                    buffer_image_height: in_h / 2,
                    image_subresource: vk::ImageSubresourceLayers {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        mip_level: 0,
                        base_array_layer: 0,
                        layer_count: 1,
                    },
                    image_offset: vk::Offset3D { x: 0, y: 0, z: 0 },
                    image_extent: vk::Extent3D { width: in_w / 2, height: in_h / 2, depth: 1 },
                },
            ];
            unsafe {
                device.cmd_copy_buffer_to_image(
                    cmd,
                    cache.input_stage.buffer,
                    cache.luma.image,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    &regions[..1],
                );
                device.cmd_copy_buffer_to_image(
                    cmd,
                    cache.input_stage.buffer,
                    cache.uv.image,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    &regions[1..2],
                );
            }
            image_barrier(&device, cmd, cache.luma.image, vk::ImageLayout::TRANSFER_DST_OPTIMAL, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL, transfer, compute, vk::AccessFlags::TRANSFER_WRITE, vk::AccessFlags::SHADER_READ);
            image_barrier(&device, cmd, cache.uv.image, vk::ImageLayout::TRANSFER_DST_OPTIMAL, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL, transfer, compute, vk::AccessFlags::TRANSFER_WRITE, vk::AccessFlags::SHADER_READ);
            image_barrier(&device, cmd, cache.rgba_in.image, vk::ImageLayout::UNDEFINED, vk::ImageLayout::GENERAL, top, compute, vk::AccessFlags::empty(), vk::AccessFlags::SHADER_WRITE);

            // NV12 → RGBA.
            dispatch(
                &device,
                cmd,
                ctx.convert_pipeline,
                ctx.convert_pipeline_layout,
                cache.convert_set,
                None,
                in_w,
                in_h,
            );
            image_barrier(&device, cmd, cache.rgba_in.image, vk::ImageLayout::GENERAL, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL, compute, compute, vk::AccessFlags::SHADER_WRITE, vk::AccessFlags::SHADER_READ);

            if upscaled {
                image_barrier(&device, cmd, cache.easu.image, vk::ImageLayout::UNDEFINED, vk::ImageLayout::GENERAL, top, compute, vk::AccessFlags::empty(), vk::AccessFlags::SHADER_WRITE);
                let con = easu_constants(in_w, in_h, out_w, out_h);
                let bytes: &[u8] = unsafe {
                    std::slice::from_raw_parts(con.as_ptr() as *const u8, std::mem::size_of_val(&con))
                };
                dispatch(
                    &device,
                    cmd,
                    ctx.easu_pipeline,
                    ctx.easu_pipeline_layout,
                    cache.easu_set,
                    Some(bytes),
                    out_w,
                    out_h,
                );
                image_barrier(&device, cmd, cache.easu.image, vk::ImageLayout::GENERAL, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL, compute, compute, vk::AccessFlags::SHADER_WRITE, vk::AccessFlags::SHADER_READ);
                image_barrier(&device, cmd, cache.final_out.image, vk::ImageLayout::UNDEFINED, vk::ImageLayout::GENERAL, top, compute, vk::AccessFlags::empty(), vk::AccessFlags::SHADER_WRITE);
                let con = rcas_constants((1.0 - sharpness.clamp(0.0, 1.0)) * 2.0);
                let bytes: &[u8] = unsafe {
                    std::slice::from_raw_parts(con.as_ptr() as *const u8, std::mem::size_of_val(&con))
                };
                dispatch(
                    &device,
                    cmd,
                    ctx.rcas_pipeline,
                    ctx.rcas_pipeline_layout,
                    cache.rcas_set,
                    Some(bytes),
                    out_w,
                    out_h,
                );
            } else {
                // Без масштабирования: только RCAS-резкость на исходном RGBA.
                // Без EASU: rcas_set читает rgba_in напрямую.
                rewrite_sharpness_chain(ctx, cache);
                image_barrier(&device, cmd, cache.final_out.image, vk::ImageLayout::UNDEFINED, vk::ImageLayout::GENERAL, top, compute, vk::AccessFlags::empty(), vk::AccessFlags::SHADER_WRITE);
                let con = rcas_constants((1.0 - sharpness.clamp(0.0, 1.0)) * 2.0);
                let bytes: &[u8] = unsafe {
                    std::slice::from_raw_parts(con.as_ptr() as *const u8, std::mem::size_of_val(&con))
                };
                dispatch(
                    &device,
                    cmd,
                    ctx.rcas_pipeline,
                    ctx.rcas_pipeline_layout,
                    cache.rcas_set,
                    Some(bytes),
                    out_w,
                    out_h,
                );
            }
            image_barrier(&device, cmd, cache.final_out.image, vk::ImageLayout::GENERAL, vk::ImageLayout::TRANSFER_SRC_OPTIMAL, compute, transfer, vk::AccessFlags::SHADER_WRITE, vk::AccessFlags::TRANSFER_READ);
            let out_bytes = (out_w as usize) * (out_h as usize) * 4;
            let copy = vk::BufferImageCopy {
                buffer_offset: 0,
                buffer_row_length: out_w,
                buffer_image_height: out_h,
                image_subresource: vk::ImageSubresourceLayers {
                    aspect_mask: vk::ImageAspectFlags::COLOR,
                    mip_level: 0,
                    base_array_layer: 0,
                    layer_count: 1,
                },
                image_offset: vk::Offset3D { x: 0, y: 0, z: 0 },
                image_extent: vk::Extent3D { width: out_w, height: out_h, depth: 1 },
            };
            unsafe {
                device.cmd_copy_image_to_buffer(
                    cmd,
                    cache.final_out.image,
                    vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                    cache.output_stage.buffer,
                    &[copy],
                );
                device.end_command_buffer(cmd)
                    .map_err(|error| format!("FSR end cmd: {error}"))?;
                let submit = vk::SubmitInfo {
                    command_buffer_count: 1,
                    p_command_buffers: &cmd,
                    ..Default::default()
                };
                device.queue_submit(ctx.queue, &[submit], vk::Fence::null())
                    .map_err(|error| format!("FSR submit: {error}"))?;
                device.queue_wait_idle(ctx.queue)
                    .map_err(|error| format!("FSR wait: {error}"))?;
            }
            let _ = out_bytes;
            Ok(())
        })();

        if let Err(error) = result {
            stream_error("fsr", &error);
            return Err(error);
        }
        let mut data = vec![0u8; (out_w as usize) * (out_h as usize) * 4];
        unsafe {
            std::ptr::copy_nonoverlapping(cache.output_stage.ptr, data.as_mut_ptr(), data.len());
        }
        Ok(FsrFrame {
            data,
            width: out_w,
            height: out_h,
            fsr_us: monotonic_us().saturating_sub(started),
            upscaled,
        })
    }

    /// Только NV12 → BGRA8 без EASU/RCAS: используется при выключенном FSR,
    /// чтобы отображение оставалось на GPU-пути без лишних очередей.
    pub fn process_convert(&mut self, frame: &DecodedFrame) -> Result<FsrFrame, String> {
        let started = monotonic_us();
        let in_w = (frame.width.saturating_add(1) & !1).max(2);
        let in_h = (frame.height.saturating_add(1) & !1).max(2);
        if in_w > 8192 || in_h > 8192 {
            return Err(format!("FSR: input resolution {in_w}x{in_h} is too large"));
        }
        let FsrProcessor { ctx, cache: cache_slot } = self;
        let cache = FsrProcessor::ensure_cache(&*ctx, cache_slot, in_w, in_h, in_w, in_h)?;
        upload_nv12_to_stage(frame, in_w, in_h, cache.input_stage.ptr)?;
        let device = ctx.device.clone();
        let cmd = ctx.command_buffer;
        let result = (|| -> Result<(), String> {
            unsafe {
                device
                    .reset_command_buffer(cmd, vk::CommandBufferResetFlags::empty())
                    .map_err(|error| format!("FSR reset cmd: {error}"))?;
                device
                    .begin_command_buffer(cmd, &vk::CommandBufferBeginInfo::default())
                    .map_err(|error| format!("FSR begin cmd: {error}"))?;
            }
            let top = vk::PipelineStageFlags::TOP_OF_PIPE;
            let transfer = vk::PipelineStageFlags::TRANSFER;
            let compute = vk::PipelineStageFlags::COMPUTE_SHADER;
            image_barrier(&device, cmd, cache.luma.image, vk::ImageLayout::UNDEFINED, vk::ImageLayout::TRANSFER_DST_OPTIMAL, top, transfer, vk::AccessFlags::empty(), vk::AccessFlags::TRANSFER_WRITE);
            image_barrier(&device, cmd, cache.uv.image, vk::ImageLayout::UNDEFINED, vk::ImageLayout::TRANSFER_DST_OPTIMAL, top, transfer, vk::AccessFlags::empty(), vk::AccessFlags::TRANSFER_WRITE);
            let regions = [
                vk::BufferImageCopy {
                    buffer_offset: 0,
                    buffer_row_length: in_w,
                    buffer_image_height: in_h,
                    image_subresource: vk::ImageSubresourceLayers {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        mip_level: 0,
                        base_array_layer: 0,
                        layer_count: 1,
                    },
                    image_offset: vk::Offset3D { x: 0, y: 0, z: 0 },
                    image_extent: vk::Extent3D { width: in_w, height: in_h, depth: 1 },
                },
                vk::BufferImageCopy {
                    buffer_offset: u64::from(in_w * in_h),
                    buffer_row_length: in_w / 2,
                    buffer_image_height: in_h / 2,
                    image_subresource: vk::ImageSubresourceLayers {
                        aspect_mask: vk::ImageAspectFlags::COLOR,
                        mip_level: 0,
                        base_array_layer: 0,
                        layer_count: 1,
                    },
                    image_offset: vk::Offset3D { x: 0, y: 0, z: 0 },
                    image_extent: vk::Extent3D { width: in_w / 2, height: in_h / 2, depth: 1 },
                },
            ];
            unsafe {
                device.cmd_copy_buffer_to_image(cmd, cache.input_stage.buffer, cache.luma.image, vk::ImageLayout::TRANSFER_DST_OPTIMAL, &regions[..1]);
                device.cmd_copy_buffer_to_image(cmd, cache.input_stage.buffer, cache.uv.image, vk::ImageLayout::TRANSFER_DST_OPTIMAL, &regions[1..2]);
            }
            image_barrier(&device, cmd, cache.luma.image, vk::ImageLayout::TRANSFER_DST_OPTIMAL, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL, transfer, compute, vk::AccessFlags::TRANSFER_WRITE, vk::AccessFlags::SHADER_READ);
            image_barrier(&device, cmd, cache.uv.image, vk::ImageLayout::TRANSFER_DST_OPTIMAL, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL, transfer, compute, vk::AccessFlags::TRANSFER_WRITE, vk::AccessFlags::SHADER_READ);
            image_barrier(&device, cmd, cache.rgba_in.image, vk::ImageLayout::UNDEFINED, vk::ImageLayout::GENERAL, top, compute, vk::AccessFlags::empty(), vk::AccessFlags::SHADER_WRITE);
            dispatch(&device, cmd, ctx.convert_pipeline, ctx.convert_pipeline_layout, cache.convert_set, None, in_w, in_h);
            image_barrier(&device, cmd, cache.rgba_in.image, vk::ImageLayout::GENERAL, vk::ImageLayout::TRANSFER_SRC_OPTIMAL, compute, transfer, vk::AccessFlags::SHADER_WRITE, vk::AccessFlags::TRANSFER_READ);
            let copy = vk::BufferImageCopy {
                buffer_offset: 0,
                buffer_row_length: in_w,
                buffer_image_height: in_h,
                image_subresource: vk::ImageSubresourceLayers {
                    aspect_mask: vk::ImageAspectFlags::COLOR,
                    mip_level: 0,
                    base_array_layer: 0,
                    layer_count: 1,
                },
                image_offset: vk::Offset3D { x: 0, y: 0, z: 0 },
                image_extent: vk::Extent3D { width: in_w, height: in_h, depth: 1 },
            };
            unsafe {
                device.cmd_copy_image_to_buffer(cmd, cache.rgba_in.image, vk::ImageLayout::TRANSFER_SRC_OPTIMAL, cache.output_stage.buffer, &[copy]);
                device.end_command_buffer(cmd).map_err(|error| format!("FSR end cmd: {error}"))?;
                let submit = vk::SubmitInfo {
                    command_buffer_count: 1,
                    p_command_buffers: &cmd,
                    ..Default::default()
                };
                device.queue_submit(ctx.queue, &[submit], vk::Fence::null()).map_err(|error| format!("FSR submit: {error}"))?;
                device.queue_wait_idle(ctx.queue).map_err(|error| format!("FSR wait: {error}"))?;
            }
            Ok(())
        })();
        if let Err(error) = result {
            stream_error("fsr", &error);
            return Err(error);
        }
        let mut data = vec![0u8; (in_w as usize) * (in_h as usize) * 4];
        unsafe {
            std::ptr::copy_nonoverlapping(cache.output_stage.ptr, data.as_mut_ptr(), data.len());
        }
        Ok(FsrFrame {
            data,
            width: in_w,
            height: in_h,
            fsr_us: monotonic_us().saturating_sub(started),
            upscaled: false,
        })
    }
}

/// Скопировать NV12-кадр (с учётом его stride/chroma_offset) в staging
/// буфер Vulkan без промежуточного плотного Vec на каждый кадр.
fn upload_nv12_to_stage(
    frame: &DecodedFrame,
    in_w: u32,
    in_h: u32,
    dst: *mut u8,
) -> Result<(), String> {
    let src_w = frame.width as usize;
    let src_h = frame.height as usize;
    let src_stride = frame.stride as usize;
    let uv_start = frame.chroma_offset as usize;
    if src_w == 0 || src_h == 0 || src_stride < src_w {
        return Err("FSR: invalid NV12 geometry".to_string());
    }
    let uv_rows = src_h.div_ceil(2);
    let need = uv_start
        .checked_add(src_stride.saturating_mul(uv_rows))
        .ok_or_else(|| "FSR: NV12 size overflow".to_string())?;
    if frame.data.len() < need {
        return Err(format!(
            "FSR: NV12 frame shorter than expected ({} < {need})",
            frame.data.len()
        ));
    }
    let dst_w = in_w as usize;
    let dst_h = in_h as usize;
    let dst_uv = dst_w * dst_h;
    let dst_uv_rows = dst_h / 2;
    let src = &frame.data;
    unsafe {
        for row in 0..src_h.min(dst_h) {
            let from = row * src_stride;
            let to = dst.add(row * dst_w);
            std::ptr::copy_nonoverlapping(src.as_ptr().add(from), to, src_w.min(dst_w));
        }
        for row in src_h.min(dst_h)..dst_h {
            std::ptr::write_bytes(dst.add(row * dst_w), 0, dst_w);
        }
        for row in 0..uv_rows.min(dst_uv_rows) {
            let from = uv_start + row * src_stride;
            let to = dst.add(dst_uv + row * dst_w);
            std::ptr::copy_nonoverlapping(src.as_ptr().add(from), to, src_w.min(dst_w));
        }
        for row in uv_rows.min(dst_uv_rows)..dst_uv_rows {
            std::ptr::write_bytes(dst.add(dst_uv + row * dst_w), 128, dst_w);
        }
    }
    Ok(())
}

/// Перенастройка descriptor sets для режима без EASU (только RCAS).
fn rewrite_sharpness_chain(ctx: &VkContext, cache: &FrameCache) {
    let sampled = [vk::DescriptorImageInfo {
        sampler: ctx.sampler_linear,
        image_view: cache.rgba_in.view,
        image_layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
    }];
    let storage = [vk::DescriptorImageInfo {
        sampler: vk::Sampler::null(),
        image_view: cache.final_out.view,
        image_layout: vk::ImageLayout::GENERAL,
    }];
    write_descriptor_set(&ctx.device, cache.rcas_set, 0, vk::DescriptorType::COMBINED_IMAGE_SAMPLER, &sampled);
    write_descriptor_set(&ctx.device, cache.rcas_set, 1, vk::DescriptorType::STORAGE_IMAGE, &storage);
}

fn dispatch(
    device: &ash::Device,
    cmd: vk::CommandBuffer,
    pipeline: vk::Pipeline,
    pipeline_layout: vk::PipelineLayout,
    descriptor_set: vk::DescriptorSet,
    push: Option<&[u8]>,
    width: u32,
    height: u32,
) {
    unsafe {
        device.cmd_bind_pipeline(cmd, vk::PipelineBindPoint::COMPUTE, pipeline);
        device.cmd_bind_descriptor_sets(
            cmd,
            vk::PipelineBindPoint::COMPUTE,
            pipeline_layout,
            0,
            &[descriptor_set],
            &[],
        );
        if let Some(bytes) = push {
            device.cmd_push_constants(cmd, pipeline_layout, vk::ShaderStageFlags::COMPUTE, 0, bytes);
        }
        let groups_x = width.div_ceil(DISPATCH_LOCAL);
        let groups_y = height.div_ceil(DISPATCH_LOCAL);
        device.cmd_dispatch(cmd, groups_x, groups_y, 1);
    }
}

/// Конвертация NV12 → BGRA8 на CPU (FSR выключен или Vulkan недоступен).
/// BT.709 limited range, порядок каналов совпадает с `nv12_to_rgba.comp`
/// (GPUI `RenderImage::from_bgra` не требует swap на UI-потоке).
pub fn nv12_to_bgra_cpu(frame: &DecodedFrame) -> Vec<u8> {
    let width = frame.width as usize;
    let height = frame.height as usize;
    let stride = frame.stride as usize;
    let uv_start = frame.chroma_offset as usize;
    let mut out = vec![0u8; width * height * 4];
    for y in 0..height {
        let y_row = y * stride;
        let uv_row = uv_start + (y / 2) * stride;
        for x in 0..width {
            let luma = frame.data.get(y_row + x).copied().unwrap_or(16);
            let uv_x = uv_row + (x & !1);
            let u = frame.data.get(uv_x).copied().unwrap_or(128);
            let v = frame.data.get(uv_x + 1).copied().unwrap_or(128);
            let yy = (f32::from(luma) - 16.0) / 219.0;
            let uu = (f32::from(u) - 128.0) / 224.0;
            let vv = (f32::from(v) - 128.0) / 224.0;
            let r = (yy + 1.5748 * vv).clamp(0.0, 1.0);
            let g = (yy - 0.1873 * uu - 0.4681 * vv).clamp(0.0, 1.0);
            let b = (yy + 1.8556 * uu).clamp(0.0, 1.0);
            let offset = (y * width + x) * 4;
            out[offset] = (b * 255.0 + 0.5) as u8;
            out[offset + 1] = (g * 255.0 + 0.5) as u8;
            out[offset + 2] = (r * 255.0 + 0.5) as u8;
            out[offset + 3] = 255;
        }
    }
    out
}

/// CPU-фолбэк NV12 → BGRA8 с билинейным масштабированием (когда Vulkan
/// недоступен, а FSR включён). Используется только в аварийном режиме.
pub fn nv12_to_bgra_cpu_scaled(frame: &DecodedFrame, target_w: u32, target_h: u32) -> Vec<u8> {
    let src_w = frame.width.max(2);
    let src_h = frame.height.max(2);
    let dst_w = target_w.max(1) as usize;
    let dst_h = target_h.max(1) as usize;
    let stride = frame.stride as usize;
    let uv_start = frame.chroma_offset as usize;
    let max_x = i32::from(src_w as u16) - 1;
    let max_y = i32::from(src_h as u16) - 1;
    let read = |offset: usize| -> u8 { frame.data.get(offset).copied().unwrap_or(16) };
    let sample_y = |fx: f32, fy: f32| -> f32 {
        let x = fx.clamp(0.0, max_x as f32);
        let y = fy.clamp(0.0, max_y as f32);
        let x0 = x.floor() as usize;
        let y0 = y.floor() as usize;
        let x1 = (x0 + 1).min(src_w as usize - 1);
        let y1 = (y0 + 1).min(src_h as usize - 1);
        let tx = x - x0 as f32;
        let ty = y - y0 as f32;
        let p00 = f32::from(read(y0 * stride + x0));
        let p10 = f32::from(read(y0 * stride + x1));
        let p01 = f32::from(read(y1 * stride + x0));
        let p11 = f32::from(read(y1 * stride + x1));
        let top = p00 + (p10 - p00) * tx;
        let bottom = p01 + (p11 - p01) * tx;
        top + (bottom - top) * ty
    };
    let sample_uv = |fx: f32, fy: f32| -> (f32, f32) {
        let cx_max = (src_w / 2).max(1) - 1;
        let cy_max = (src_h / 2).max(1) - 1;
        let cx = (fx * 0.5).clamp(0.0, cx_max as f32);
        let cy = (fy * 0.5).clamp(0.0, cy_max as f32);
        let x0 = cx.floor() as usize;
        let y0 = cy.floor() as usize;
        let x1 = (x0 + 1).min(cx_max as usize);
        let y1 = (y0 + 1).min(cy_max as usize);
        let tx = cx - x0 as f32;
        let ty = cy - y0 as f32;
        let uv = |x: usize, y: usize| -> (f32, f32) {
            let base = uv_start + y * stride + x * 2;
            (f32::from(frame.data.get(base).copied().unwrap_or(128)), f32::from(frame.data.get(base + 1).copied().unwrap_or(128)))
        };
        let (u00, v00) = uv(x0, y0);
        let (u10, v10) = uv(x1, y0);
        let (u01, v01) = uv(x0, y1);
        let (u11, v11) = uv(x1, y1);
        let bu = |a: f32, b: f32, c: f32, d: f32| a + (b - a) * tx + (c - a) * ty + (a - b - c + d) * tx * ty;
        (bu(u00, u10, u01, u11), bu(v00, v10, v01, v11))
    };
    let mut out = vec![0u8; dst_w * dst_h * 4];
    let sx = src_w as f32 / dst_w as f32;
    let sy = src_h as f32 / dst_h as f32;
    for dy in 0..dst_h {
        let fy = (dy as f32 + 0.5) * sy - 0.5;
        for dx in 0..dst_w {
            let fx = (dx as f32 + 0.5) * sx - 0.5;
            let luma = sample_y(fx, fy);
            let (u, v) = sample_uv(fx, fy);
            let yy = (luma - 16.0) / 219.0;
            let uu = (u - 128.0) / 224.0;
            let vv = (v - 128.0) / 224.0;
            let r = (yy + 1.5748 * vv).clamp(0.0, 1.0);
            let g = (yy - 0.1873 * uu - 0.4681 * vv).clamp(0.0, 1.0);
            let b = (yy + 1.8556 * uu).clamp(0.0, 1.0);
            let offset = (dy * dst_w + dx) * 4;
            out[offset] = (b * 255.0 + 0.5) as u8;
            out[offset + 1] = (g * 255.0 + 0.5) as u8;
            out[offset + 2] = (r * 255.0 + 0.5) as u8;
            out[offset + 3] = 255;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn target_resolution_respects_input_and_even() {
        let settings = FsrSettings {
            enabled: true,
            sharpness: 0.5,
            target: FsrTarget::Custom { width: 1920, height: 1080 },
        }
        .normalized();
        assert_eq!(settings.resolve_target(1280, 720, 1920, 1080), (1920, 1080));
        assert_eq!(settings.resolve_target(1920, 1080, 1920, 1080), (1920, 1080));
        let tiny = FsrSettings {
            enabled: true,
            sharpness: 0.5,
            target: FsrTarget::Custom { width: 640, height: 360 },
        }
        .normalized();
        assert_eq!(tiny.resolve_target(1280, 720, 1920, 1080), (1280, 720));
    }

    #[test]
    fn rcas_constants_encode_sharpness() {
        let con = rcas_constants(0.0);
        assert_eq!(f32::from_bits(con[0]), 1.0);
        let con = rcas_constants(1.0);
        assert!((f32::from_bits(con[0]) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn cpu_nv12_to_bgra_black_and_white() {
        let frame = DecodedFrame {
            width: 2,
            height: 2,
            stride: 2,
            chroma_offset: 4,
            data: vec![16, 16, 16, 16, 128, 128, 128, 128],
            timestamp_us: 0,
            decode_us: 0,
            backend: crate::streaming::decoder::DecoderBackend::Vaapi,
        };
        let bgra = nv12_to_bgra_cpu(&frame);
        assert_eq!(&bgra[0..4], &[0, 0, 0, 255]);
        let white = DecodedFrame {
            data: vec![235, 235, 235, 235, 128, 128, 128, 128],
            ..frame
        };
        let bgra = nv12_to_bgra_cpu(&white);
        assert!(bgra[0] > 250 && bgra[1] > 250 && bgra[2] > 250);
    }

    #[test]
    fn cpu_bgra_channel_order_red() {
        // BT.709 limited: Y=63, U=102, V=240 даёт насыщенный красный.
        let frame = DecodedFrame {
            width: 2,
            height: 2,
            stride: 2,
            chroma_offset: 4,
            data: vec![63, 63, 63, 63, 102, 240, 102, 240],
            timestamp_us: 0,
            decode_us: 0,
            backend: crate::streaming::decoder::DecoderBackend::Vaapi,
        };
        let bgra = nv12_to_bgra_cpu(&frame);
        assert!(bgra[2] > 150, "R must be at BGRA position 2: {bgra:?}");
        assert!(bgra[0] < 100, "B must be at BGRA position 0: {bgra:?}");
    }

    /// Проверка реального Vulkan compute-тракта FSR на доступном GPU/lavapipe.
    /// cargo test -p protewine-core --offline streaming::fsr::tests::live_vulkan_fsr -- --ignored --nocapture
    #[test]
    #[ignore = "requires Vulkan-capable GPU or lavapipe"]
    fn live_vulkan_fsr_convert_and_upscale_bgra() {
        let mut processor = match FsrProcessor::new() {
            Ok(processor) => processor,
            Err(error) => {
                eprintln!("live_vulkan_fsr SKIP: {error}");
                return;
            }
        };
        let width = 16u32;
        let height = 16u32;
        let mut data = vec![128u8; (width * height) as usize];
        data.extend(vec![128u8; (width * height / 2) as usize]);
        let frame = DecodedFrame {
            width,
            height,
            stride: width,
            chroma_offset: width * height,
            data,
            timestamp_us: 0,
            decode_us: 0,
            backend: crate::streaming::decoder::DecoderBackend::Vaapi,
        };
        let converted = processor.process_convert(&frame).expect("process_convert");
        assert_eq!((converted.width, converted.height), (16, 16));
        assert_eq!(converted.data.len(), 16 * 16 * 4);
        assert!(converted.data[3] == 255);
        let upscaled = processor.process(&frame, 32, 32, 0.5).expect("process");
        assert_eq!((upscaled.width, upscaled.height), (32, 32));
        assert!(upscaled.upscaled);
        assert_eq!(upscaled.data.len(), 32 * 32 * 4);
        assert!(upscaled.data[3] == 255);
        println!("Vulkan FSR OK device={} convert={}us upscale={}us", processor.device_name(), converted.fsr_us, upscaled.fsr_us);
    }
}
