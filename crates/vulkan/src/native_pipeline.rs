//! Linux Vulkan 1.3 描述符集、图形/计算管线构建、缓存加载与纹理传输（`#[cfg(target_os = "linux")]`）。

use std::collections::{HashMap, HashSet};
use std::ffi::CString;

use ash::vk;
use zenui_gpu::{
    BindGroupDescriptor, BindGroupId, BindSlotEntry, BindSlotLayoutId, BindSlotResource,
    BindingSlotKind, BufferDescriptor, BufferId, BufferUsages, CommandRecorder,
    ComputePipelineDescriptor, ComputePipelineId, Extent3d, GpuError, Origin3d, PsoCacheKey,
    ReadbackPixels, RenderDevice, RenderPipelineDescriptor, RenderPipelineId, ShaderSourcePayload,
    TextureCopyOrigin, TextureDataLayout, TextureDescriptor, TextureDimension, TextureFormat,
    TextureId, TextureUsages,
};

use crate::native::{
    VkBindGroupEntry, VkPipelineCachePersist, VkPipelineEntry, VulkanDevice, VulkanDeviceOptions,
};
use crate::native_conv::{
    VkTexMeta, to_vk_blend_factor, to_vk_blend_op, to_vk_buffer_usage, to_vk_color_write,
    to_vk_compare, to_vk_descriptor_type, to_vk_format, to_vk_image_aspect, to_vk_image_usage,
    to_vk_topology, to_vk_vertex_format, to_vk_vertex_input_rate, validate_vulkan_texture_readback,
    validate_vulkan_texture_write,
};
use crate::spirv::{
    VULKAN_CACHE_SCHEMA_VERSION, decode_spirv_words, decode_vk_cache_file,
    should_use_disk_pipeline_cache, validate_spirv_words,
};

pub(crate) fn load_initial_vk_pipeline_cache(
    options: &VulkanDeviceOptions,
    props: &vk::PhysicalDeviceProperties,
    is_fallback: bool,
) -> (Vec<u8>, Option<VkPipelineCachePersist>) {
    if !should_use_disk_pipeline_cache(options.cache_policy, is_fallback) {
        return (Vec::new(), None);
    }
    let Some(ref path) = options.cache_path else {
        return (Vec::new(), None);
    };
    let adapter_luid =
        u64::from_le_bytes(props.pipeline_cache_uuid[..8].try_into().expect("8 bytes"));
    let key = PsoCacheKey {
        adapter_luid,
        vendor_id: props.vendor_id,
        device_id: props.device_id,
        subsys_id: 0,
        revision: 0,
        driver_version: u64::from(props.driver_version),
        shader_bundle_sha256: options.shader_bundle_sha256,
        root_sig_hash: [0u8; 32],
        pso_desc_hash: [0u8; 32],
        schema_version: VULKAN_CACHE_SCHEMA_VERSION,
    };
    let initial = std::fs::read(path)
        .ok()
        .and_then(|raw| {
            decode_vk_cache_file(&raw, props.pipeline_cache_uuid, &key)
                .ok()
                .map(|(_, payload)| payload.to_vec())
        })
        .unwrap_or_default();
    let persist = VkPipelineCachePersist {
        path: path.clone(),
        uuid: props.pipeline_cache_uuid,
        key,
    };
    (initial, Some(persist))
}

impl VulkanDevice {
    pub(crate) fn create_buffer_impl(
        &self,
        desc: &BufferDescriptor<'_>,
    ) -> Result<BufferId, GpuError> {
        if desc.size == 0 {
            return Err(GpuError::InvalidDescriptor {
                message: String::from("Vulkan buffer size must be > 0"),
            });
        }
        let usage = to_vk_buffer_usage(desc.usage)
            | vk::BufferUsageFlags::TRANSFER_SRC
            | vk::BufferUsageFlags::TRANSFER_DST;
        let info = vk::BufferCreateInfo::default()
            .size(desc.size)
            .usage(usage)
            .sharing_mode(vk::SharingMode::EXCLUSIVE);
        // SAFETY: 逻辑设备有效。
        let buffer = unsafe { self.raw_device().create_buffer(&info, None) }.map_err(|e| {
            GpuError::OutOfMemory {
                message: format!("vkCreateBuffer failed: {e}"),
            }
        })?;
        // SAFETY: 查询刚创建缓冲的内存需求。
        let req = unsafe { self.raw_device().get_buffer_memory_requirements(buffer) };
        let mem_idx = match self.find_memory_type(
            req.memory_type_bits,
            vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
        ) {
            Ok(idx) => idx,
            Err(err) => {
                // SAFETY: 内存类型查找失败销毁缓冲避免泄漏。
                unsafe { self.raw_device().destroy_buffer(buffer, None) };
                return Err(err);
            }
        };
        let alloc_info = vk::MemoryAllocateInfo::default()
            .allocation_size(req.size)
            .memory_type_index(mem_idx);
        // SAFETY: 内存类型下标满足 `req.memory_type_bits` 且设备有效。
        let memory =
            unsafe { self.raw_device().allocate_memory(&alloc_info, None) }.map_err(|e| {
                // SAFETY: 分配失败销毁缓冲避免泄漏。
                unsafe { self.raw_device().destroy_buffer(buffer, None) };
                GpuError::OutOfMemory {
                    message: format!("vkAllocateMemory(buffer) failed: {e}"),
                }
            })?;
        // SAFETY: `memory` 满足对齐与尺寸需求。
        if let Err(e) = unsafe { self.raw_device().bind_buffer_memory(buffer, memory, 0) } {
            // SAFETY: 绑定失败释放缓冲与显存。
            unsafe {
                self.raw_device().destroy_buffer(buffer, None);
                self.raw_device().free_memory(memory, None);
            }
            return Err(GpuError::Validation {
                message: format!("vkBindBufferMemory failed: {e}"),
            });
        }
        Ok(self.insert_buffer(buffer, memory, desc.size, desc.usage))
    }

    pub(crate) fn create_texture_impl(
        &self,
        desc: &TextureDescriptor<'_>,
    ) -> Result<TextureId, GpuError> {
        if desc.size.width == 0
            || desc.size.height == 0
            || desc.size.depth_or_array_layers == 0
            || desc.mip_level_count == 0
            || (desc.dimension == TextureDimension::D2 && desc.size.depth_or_array_layers != 1)
        {
            return Err(GpuError::InvalidDescriptor {
                message: String::from(
                    "Vulkan texture dimensions/mip must be > 0 and D2 depth_or_array_layers must be 1",
                ),
            });
        }
        let image_type = match desc.dimension {
            TextureDimension::D2 => vk::ImageType::TYPE_2D,
            TextureDimension::D3 => vk::ImageType::TYPE_3D,
        };
        let info = vk::ImageCreateInfo::default()
            .image_type(image_type)
            .format(to_vk_format(desc.format))
            .extent(vk::Extent3D {
                width: desc.size.width,
                height: desc.size.height,
                depth: desc.size.depth_or_array_layers,
            })
            .mip_levels(desc.mip_level_count)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::OPTIMAL)
            .usage(
                to_vk_image_usage(desc.usage, desc.format)
                    | vk::ImageUsageFlags::TRANSFER_SRC
                    | vk::ImageUsageFlags::TRANSFER_DST,
            )
            .sharing_mode(vk::SharingMode::EXCLUSIVE)
            .initial_layout(vk::ImageLayout::UNDEFINED);
        // SAFETY: 逻辑设备有效。
        let image = unsafe { self.raw_device().create_image(&info, None) }.map_err(|e| {
            GpuError::OutOfMemory {
                message: format!("vkCreateImage failed: {e}"),
            }
        })?;
        // SAFETY: 查询图像内存需求。
        let req = unsafe { self.raw_device().get_image_memory_requirements(image) };
        let mem_idx = match self
            .find_memory_type(req.memory_type_bits, vk::MemoryPropertyFlags::DEVICE_LOCAL)
            .or_else(|_| {
                self.find_memory_type(req.memory_type_bits, vk::MemoryPropertyFlags::empty())
            }) {
            Ok(idx) => idx,
            Err(err) => {
                // SAFETY: 查找内存类型失败销毁图像避免泄漏。
                unsafe { self.raw_device().destroy_image(image, None) };
                return Err(err);
            }
        };
        let alloc = vk::MemoryAllocateInfo::default()
            .allocation_size(req.size)
            .memory_type_index(mem_idx);
        // SAFETY: 内存类型满足图像需求。
        let memory = unsafe { self.raw_device().allocate_memory(&alloc, None) }.map_err(|e| {
            // SAFETY: 分配失败销毁图像。
            unsafe { self.raw_device().destroy_image(image, None) };
            GpuError::OutOfMemory {
                message: format!("vkAllocateMemory(image) failed: {e}"),
            }
        })?;
        // SAFETY: 绑定图像与对应显存。
        if let Err(e) = unsafe { self.raw_device().bind_image_memory(image, memory, 0) } {
            // SAFETY: 绑定失败释放图像与显存。
            unsafe {
                self.raw_device().destroy_image(image, None);
                self.raw_device().free_memory(memory, None);
            }
            return Err(GpuError::Validation {
                message: format!("vkBindImageMemory failed: {e}"),
            });
        }
        Ok(self.insert_image(
            image,
            memory,
            VkTexMeta {
                size: desc.size,
                format: desc.format,
                dimension: desc.dimension,
                usage: desc.usage,
                mip_levels: desc.mip_level_count,
            },
        ))
    }

    pub(crate) fn create_shader_module_from_payload(
        &self,
        source: ShaderSourcePayload<'_>,
    ) -> Result<vk::ShaderModule, GpuError> {
        let owned_words: Vec<u32>;
        let words: &[u32] = match source {
            ShaderSourcePayload::SpirV(w) => {
                validate_spirv_words(w)?;
                w
            }
            ShaderSourcePayload::Aot(aot) => {
                let Some(spv) = aot.spirv else {
                    return Err(GpuError::ShaderBundleInvalid {
                        message: format!("AOT shader `{}` missing SPIR-V payload", aot.name),
                    });
                };
                let (_, w) = decode_spirv_words(spv)?;
                owned_words = w;
                &owned_words
            }
            _ => {
                return Err(GpuError::ShaderBundleInvalid {
                    message: String::from("Vulkan backend requires SpirV or Aot shader payload"),
                });
            }
        };
        let info = vk::ShaderModuleCreateInfo::default().code(words);
        // SAFETY: SPIR-V 字流已通过魔数/版本/长度校验且 4 字节对齐。
        unsafe { self.raw_device().create_shader_module(&info, None) }.map_err(|e| {
            GpuError::ShaderBundleInvalid {
                message: format!("vkCreateShaderModule failed: {e}"),
            }
        })
    }

    pub(crate) fn create_pipeline_layout_for(
        &self,
        bind_slot_layouts: &[BindSlotLayoutId],
        root_constants_bytes: u32,
        stages: vk::ShaderStageFlags,
    ) -> Result<vk::PipelineLayout, GpuError> {
        let set_layouts = self.collect_descriptor_set_layouts(bind_slot_layouts)?;
        let pc_range = vk::PushConstantRange {
            stage_flags: stages,
            offset: 0,
            size: root_constants_bytes,
        };
        let mut info = vk::PipelineLayoutCreateInfo::default().set_layouts(&set_layouts);
        let pc_slice = [pc_range];
        if root_constants_bytes > 0 {
            info = info.push_constant_ranges(&pc_slice);
        }
        // SAFETY: 所有描述符集布局句柄有效。
        unsafe { self.raw_device().create_pipeline_layout(&info, None) }.map_err(|e| {
            GpuError::Validation {
                message: format!("vkCreatePipelineLayout failed: {e}"),
            }
        })
    }

    pub(crate) fn create_bind_group_impl(
        &self,
        desc: &BindGroupDescriptor<'_>,
    ) -> Result<BindGroupId, GpuError> {
        let (set_layout, layout_entries) = self.get_bind_slot_layout(desc.layout)?;
        if desc.entries.len() != layout_entries.len() {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "Vulkan bind group entry count {} != layout count {}",
                    desc.entries.len(),
                    layout_entries.len()
                ),
            });
        }

        enum WritePayload {
            Buffer(vk::DescriptorBufferInfo),
            Image(vk::DescriptorImageInfo),
        }

        let mut seen = HashSet::with_capacity(desc.entries.len());
        let mut items: Vec<(u32, vk::DescriptorType, WritePayload)> =
            Vec::with_capacity(desc.entries.len());
        let mut sampled_textures = Vec::new();
        let mut ro_storage_buffers = Vec::new();
        let mut rw_storage_buffers = Vec::new();
        let mut dynamic_offset_count = 0usize;

        for &BindSlotEntry { binding, resource } in desc.entries {
            if !seen.insert(binding) {
                return Err(GpuError::InvalidDescriptor {
                    message: format!("duplicate Vulkan bind group binding {binding}"),
                });
            }
            let slot_kind = layout_entries
                .iter()
                .find(|e| e.binding == binding)
                .map(|e| e.kind)
                .ok_or_else(|| GpuError::InvalidDescriptor {
                    message: format!("binding {binding} not found in Vulkan layout"),
                })?;
            let ty = to_vk_descriptor_type(slot_kind);
            let payload = match (slot_kind, resource) {
                (
                    BindingSlotKind::UniformBuffer {
                        dynamic_offset,
                        min_size,
                    },
                    BindSlotResource::Buffer {
                        buffer,
                        offset,
                        size,
                    },
                ) => {
                    let (vk_buf, buf_size, buf_usage) = self
                        .get_buffer_details(buffer)
                        .ok_or_else(|| GpuError::InvalidDescriptor {
                            message: format!("unknown Vulkan buffer {}", buffer.raw()),
                        })?;
                    if !buf_usage.contains(BufferUsages::UNIFORM) {
                        return Err(GpuError::InvalidDescriptor {
                            message: format!(
                                "Vulkan buffer {} lacks UNIFORM usage for binding {binding}",
                                buffer.raw()
                            ),
                        });
                    }
                    if !offset.is_multiple_of(self.min_ubo_align()) {
                        return Err(GpuError::InvalidDescriptor {
                            message: format!(
                                "Vulkan UBO offset {offset} not aligned to {}",
                                self.min_ubo_align()
                            ),
                        });
                    }
                    let eff = validate_buffer_binding_range(buf_size, offset, size, min_size)?;
                    if dynamic_offset {
                        dynamic_offset_count += 1;
                    }
                    WritePayload::Buffer(vk::DescriptorBufferInfo {
                        buffer: vk_buf,
                        offset,
                        range: size.unwrap_or(eff),
                    })
                }
                (
                    BindingSlotKind::ReadOnlyStorageBuffer { min_size }
                    | BindingSlotKind::StorageBuffer { min_size },
                    BindSlotResource::Buffer {
                        buffer,
                        offset,
                        size,
                    },
                ) => {
                    let (vk_buf, buf_size, buf_usage) = self
                        .get_buffer_details(buffer)
                        .ok_or_else(|| GpuError::InvalidDescriptor {
                            message: format!("unknown Vulkan buffer {}", buffer.raw()),
                        })?;
                    if !buf_usage.contains(BufferUsages::STORAGE) {
                        return Err(GpuError::InvalidDescriptor {
                            message: format!(
                                "Vulkan buffer {} lacks STORAGE usage for binding {binding}",
                                buffer.raw()
                            ),
                        });
                    }
                    if !offset.is_multiple_of(self.min_ssbo_align()) {
                        return Err(GpuError::InvalidDescriptor {
                            message: format!(
                                "Vulkan SSBO offset {offset} not aligned to {}",
                                self.min_ssbo_align()
                            ),
                        });
                    }
                    let eff = validate_buffer_binding_range(buf_size, offset, size, min_size)?;
                    if matches!(slot_kind, BindingSlotKind::StorageBuffer { .. }) {
                        rw_storage_buffers.push(buffer);
                    } else {
                        ro_storage_buffers.push(buffer);
                    }
                    WritePayload::Buffer(vk::DescriptorBufferInfo {
                        buffer: vk_buf,
                        offset,
                        range: size.unwrap_or(eff),
                    })
                }
                (
                    BindingSlotKind::Texture2d { .. } | BindingSlotKind::Texture3d { .. },
                    BindSlotResource::TextureView(view_id),
                ) => {
                    let (vk_view, tex_id, _, meta, _) =
                        self.get_image_view_full_details(view_id).ok_or_else(|| {
                            GpuError::InvalidDescriptor {
                                message: format!("unknown Vulkan view {}", view_id.raw()),
                            }
                        })?;
                    if !meta.usage.contains(TextureUsages::TEXTURE_BINDING) {
                        return Err(GpuError::InvalidDescriptor {
                            message: format!(
                                "Vulkan texture {} lacks TEXTURE_BINDING usage",
                                tex_id.raw()
                            ),
                        });
                    }
                    let expected_dim = match slot_kind {
                        BindingSlotKind::Texture3d { .. } => TextureDimension::D3,
                        _ => TextureDimension::D2,
                    };
                    if meta.dimension != expected_dim {
                        return Err(GpuError::InvalidDescriptor {
                            message: format!(
                                "Vulkan binding {binding} dimension {:?} != expected {expected_dim:?}",
                                meta.dimension
                            ),
                        });
                    }
                    sampled_textures.push(tex_id);
                    WritePayload::Image(vk::DescriptorImageInfo {
                        sampler: vk::Sampler::null(),
                        image_view: vk_view,
                        image_layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                    })
                }
                (BindingSlotKind::Sampler, BindSlotResource::Sampler(samp_id)) => {
                    let samp =
                        self.get_sampler(samp_id)
                            .ok_or_else(|| GpuError::InvalidDescriptor {
                                message: format!("unknown Vulkan sampler {}", samp_id.raw()),
                            })?;
                    WritePayload::Image(vk::DescriptorImageInfo {
                        sampler: samp,
                        image_view: vk::ImageView::null(),
                        image_layout: vk::ImageLayout::UNDEFINED,
                    })
                }
                _ => {
                    return Err(GpuError::InvalidDescriptor {
                        message: format!(
                            "Vulkan bind group resource kind mismatch at binding {binding}"
                        ),
                    });
                }
            };
            items.push((binding, ty, payload));
        }

        // 所有参数全部校验通过后再分配描述符集，确保无效描述符零泄漏。
        let set = self.allocate_descriptor_set(set_layout)?;

        let buf_infos: Vec<vk::DescriptorBufferInfo> = items
            .iter()
            .filter_map(|(_, _, p)| match p {
                WritePayload::Buffer(b) => Some(*b),
                WritePayload::Image(_) => None,
            })
            .collect();
        let img_infos: Vec<vk::DescriptorImageInfo> = items
            .iter()
            .filter_map(|(_, _, p)| match p {
                WritePayload::Image(i) => Some(*i),
                WritePayload::Buffer(_) => None,
            })
            .collect();

        let mut writes = Vec::with_capacity(items.len());
        let mut bi = 0usize;
        let mut ii = 0usize;
        for (binding, ty, payload) in &items {
            let w = match payload {
                WritePayload::Buffer(_) => {
                    let slice = &buf_infos[bi..=bi];
                    bi += 1;
                    vk::WriteDescriptorSet::default()
                        .dst_set(set)
                        .dst_binding(*binding)
                        .descriptor_type(*ty)
                        .buffer_info(slice)
                }
                WritePayload::Image(_) => {
                    let slice = &img_infos[ii..=ii];
                    ii += 1;
                    vk::WriteDescriptorSet::default()
                        .dst_set(set)
                        .dst_binding(*binding)
                        .descriptor_type(*ty)
                        .image_info(slice)
                }
            };
            writes.push(w);
        }
        // SAFETY: 所有引用到的缓冲/图像视图/采样器与 `buf_infos`/`img_infos` 均存活，且 `set` 尚未发布。
        unsafe { self.raw_device().update_descriptor_sets(&writes, &[]) };

        Ok(self.insert_bind_group(VkBindGroupEntry {
            set,
            sampled_textures,
            ro_storage_buffers,
            rw_storage_buffers,
            dynamic_offset_count,
        }))
    }

    pub(crate) fn create_render_pipeline_impl(
        &self,
        desc: &RenderPipelineDescriptor<'_>,
    ) -> Result<RenderPipelineId, GpuError> {
        if desc.color_targets.len() > 8 {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "Vulkan render pipeline color_targets {} exceeds 8",
                    desc.color_targets.len()
                ),
            });
        }
        if desc.root_constants_bytes > self.capabilities().max_root_constants_bytes
            || !desc.root_constants_bytes.is_multiple_of(4)
        {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "Vulkan push constant size {} invalid or exceeds {}",
                    desc.root_constants_bytes,
                    self.capabilities().max_root_constants_bytes
                ),
            });
        }
        let vs_entry =
            CString::new(desc.shader.vertex_entry.unwrap_or("vs_main")).map_err(|_| {
                GpuError::InvalidDescriptor {
                    message: String::from("vertex entry contains NUL"),
                }
            })?;
        let fs_entry = desc
            .shader
            .fragment_entry
            .map(|n| {
                CString::new(n).map_err(|_| GpuError::InvalidDescriptor {
                    message: String::from("fragment entry contains NUL"),
                })
            })
            .transpose()?;
        let module = self.create_shader_module_from_payload(desc.shader.source)?;

        let mut stages = vec![
            vk::PipelineShaderStageCreateInfo::default()
                .stage(vk::ShaderStageFlags::VERTEX)
                .module(module)
                .name(&vs_entry),
        ];
        if let Some(ref fs) = fs_entry {
            stages.push(
                vk::PipelineShaderStageCreateInfo::default()
                    .stage(vk::ShaderStageFlags::FRAGMENT)
                    .module(module)
                    .name(fs),
            );
        }

        let mut v_bindings = Vec::with_capacity(desc.vertex_buffers.len());
        let mut v_attrs = Vec::new();
        for (i, vb) in desc.vertex_buffers.iter().enumerate() {
            v_bindings.push(vk::VertexInputBindingDescription {
                binding: i as u32,
                stride: vb.array_stride as u32,
                input_rate: to_vk_vertex_input_rate(vb.step_mode),
            });
            for attr in vb.attributes {
                v_attrs.push(vk::VertexInputAttributeDescription {
                    location: attr.shader_location,
                    binding: i as u32,
                    format: to_vk_vertex_format(attr.format),
                    offset: attr.offset as u32,
                });
            }
        }
        let vertex_input = vk::PipelineVertexInputStateCreateInfo::default()
            .vertex_binding_descriptions(&v_bindings)
            .vertex_attribute_descriptions(&v_attrs);
        let input_assembly = vk::PipelineInputAssemblyStateCreateInfo::default()
            .topology(to_vk_topology(desc.topology));
        let viewport_state = vk::PipelineViewportStateCreateInfo::default()
            .viewport_count(1)
            .scissor_count(1);
        let rasterizer = vk::PipelineRasterizationStateCreateInfo::default()
            .polygon_mode(vk::PolygonMode::FILL)
            .cull_mode(vk::CullModeFlags::NONE)
            .front_face(vk::FrontFace::CLOCKWISE)
            .line_width(1.0);
        let multisample = vk::PipelineMultisampleStateCreateInfo::default()
            .rasterization_samples(vk::SampleCountFlags::TYPE_1);
        let depth_stencil = if let Some(ds) = desc.depth_stencil {
            vk::PipelineDepthStencilStateCreateInfo::default()
                .depth_test_enable(true)
                .depth_write_enable(ds.depth_write_enabled)
                .depth_compare_op(to_vk_compare(ds.depth_compare))
        } else {
            vk::PipelineDepthStencilStateCreateInfo::default()
        };
        let blend_atts: Vec<vk::PipelineColorBlendAttachmentState> = desc
            .color_targets
            .iter()
            .map(|ct| {
                let mut a = vk::PipelineColorBlendAttachmentState::default()
                    .color_write_mask(to_vk_color_write(ct.write_mask));
                if let Some(bs) = ct.blend.to_blend_state() {
                    a = a
                        .blend_enable(true)
                        .src_color_blend_factor(to_vk_blend_factor(bs.color.src_factor))
                        .dst_color_blend_factor(to_vk_blend_factor(bs.color.dst_factor))
                        .color_blend_op(to_vk_blend_op(bs.color.operation))
                        .src_alpha_blend_factor(to_vk_blend_factor(bs.alpha.src_factor))
                        .dst_alpha_blend_factor(to_vk_blend_factor(bs.alpha.dst_factor))
                        .alpha_blend_op(to_vk_blend_op(bs.alpha.operation));
                }
                a
            })
            .collect();
        let color_blend = vk::PipelineColorBlendStateCreateInfo::default().attachments(&blend_atts);
        let dyn_states = [vk::DynamicState::VIEWPORT, vk::DynamicState::SCISSOR];
        let dynamic_state =
            vk::PipelineDynamicStateCreateInfo::default().dynamic_states(&dyn_states);

        let color_formats: Vec<vk::Format> = desc
            .color_targets
            .iter()
            .map(|ct| to_vk_format(ct.format))
            .collect();
        let mut rendering_ci =
            vk::PipelineRenderingCreateInfo::default().color_attachment_formats(&color_formats);
        if let Some(ds) = desc.depth_stencil {
            rendering_ci = rendering_ci.depth_attachment_format(to_vk_format(ds.format));
        }

        let pipe_layout = match self.create_pipeline_layout_for(
            desc.bind_slot_layouts,
            desc.root_constants_bytes,
            vk::ShaderStageFlags::ALL_GRAPHICS,
        ) {
            Ok(l) => l,
            Err(err) => {
                // SAFETY: 管线布局失败清理临时着色器模块。
                unsafe { self.raw_device().destroy_shader_module(module, None) };
                return Err(err);
            }
        };

        let gp_info = vk::GraphicsPipelineCreateInfo::default()
            .stages(&stages)
            .vertex_input_state(&vertex_input)
            .input_assembly_state(&input_assembly)
            .viewport_state(&viewport_state)
            .rasterization_state(&rasterizer)
            .multisample_state(&multisample)
            .depth_stencil_state(&depth_stencil)
            .color_blend_state(&color_blend)
            .dynamic_state(&dynamic_state)
            .layout(pipe_layout)
            .push_next(&mut rendering_ci);
        // SAFETY: 所有指针字段均指向当前栈帧存活切片；`VkPipelineCache` 与 `dynamic_rendering` 均有效。
        let res = unsafe {
            self.raw_device()
                .create_graphics_pipelines(self.pipeline_cache(), &[gp_info], None)
        };
        // SAFETY: 着色器模块在管线构建完成后立即释放。
        unsafe { self.raw_device().destroy_shader_module(module, None) };
        let pipelines = res.map_err(|(_, e)| {
            // SAFETY: 管线创建失败清理已创建的管线布局。
            unsafe { self.raw_device().destroy_pipeline_layout(pipe_layout, None) };
            GpuError::Validation {
                message: format!("vkCreateGraphicsPipelines failed: {e}"),
            }
        })?;
        Ok(self.insert_render_pipeline(VkPipelineEntry {
            pipeline: pipelines[0],
            layout: pipe_layout,
            root_constants_bytes: desc.root_constants_bytes,
            set_layout_count: desc.bind_slot_layouts.len(),
        }))
    }

    pub(crate) fn create_compute_pipeline_impl(
        &self,
        desc: &ComputePipelineDescriptor<'_>,
    ) -> Result<ComputePipelineId, GpuError> {
        if desc.root_constants_bytes > self.capabilities().max_root_constants_bytes
            || !desc.root_constants_bytes.is_multiple_of(4)
        {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "Vulkan compute push constant size {} invalid or exceeds {}",
                    desc.root_constants_bytes,
                    self.capabilities().max_root_constants_bytes
                ),
            });
        }
        let cs_entry =
            CString::new(desc.shader.compute_entry.unwrap_or("cs_main")).map_err(|_| {
                GpuError::InvalidDescriptor {
                    message: String::from("compute entry contains NUL"),
                }
            })?;
        let module = self.create_shader_module_from_payload(desc.shader.source)?;
        let pipe_layout = match self.create_pipeline_layout_for(
            desc.bind_slot_layouts,
            desc.root_constants_bytes,
            vk::ShaderStageFlags::COMPUTE,
        ) {
            Ok(l) => l,
            Err(err) => {
                // SAFETY: 管线布局失败清理着色器模块。
                unsafe { self.raw_device().destroy_shader_module(module, None) };
                return Err(err);
            }
        };
        let stage = vk::PipelineShaderStageCreateInfo::default()
            .stage(vk::ShaderStageFlags::COMPUTE)
            .module(module)
            .name(&cs_entry);
        let cp_info = vk::ComputePipelineCreateInfo::default()
            .stage(stage)
            .layout(pipe_layout);
        // SAFETY: 着色器模块与管线布局有效。
        let res = unsafe {
            self.raw_device()
                .create_compute_pipelines(self.pipeline_cache(), &[cp_info], None)
        };
        // SAFETY: 计算管线构建完成后即可释放着色器模块。
        unsafe { self.raw_device().destroy_shader_module(module, None) };
        let pipelines = res.map_err(|(_, e)| {
            // SAFETY: 计算管线创建失败清理管线布局。
            unsafe { self.raw_device().destroy_pipeline_layout(pipe_layout, None) };
            GpuError::Validation {
                message: format!("vkCreateComputePipelines failed: {e}"),
            }
        })?;
        Ok(self.insert_compute_pipeline(VkPipelineEntry {
            pipeline: pipelines[0],
            layout: pipe_layout,
            root_constants_bytes: desc.root_constants_bytes,
            set_layout_count: desc.bind_slot_layouts.len(),
        }))
    }

    pub(crate) fn write_texture_region_impl(
        &self,
        dst: TextureCopyOrigin,
        data: &[u8],
        layout: TextureDataLayout,
        extent: Extent3d,
    ) -> Result<(), GpuError> {
        let Some((image, meta, prev_lay)) = self.get_image_full_details(dst.texture) else {
            return Err(GpuError::InvalidDescriptor {
                message: format!("unknown Vulkan texture {}", dst.texture.raw()),
            });
        };
        let Some((start, end, row_texels, rows_per_img)) =
            validate_vulkan_texture_write(&meta, dst, data.len(), layout, extent)?
        else {
            return Ok(());
        };
        let payload = &data[start..end];
        let staging = self.create_buffer(&BufferDescriptor {
            label: Some("vulkan texture upload staging"),
            size: (payload.len() as u64).max(4),
            usage: BufferUsages::COPY_SRC,
        })?;
        if let Err(err) = self.write_buffer_inner(staging, 0, payload, false) {
            self.destroy_buffer(staging);
            return Err(err);
        }
        let stg_buf = self.get_buffer_details(staging).expect("just created").0;
        let cb = match self.allocate_command_buffer() {
            Ok(cb) => cb,
            Err(err) => {
                self.destroy_buffer(staging);
                return Err(err);
            }
        };
        let aspect = to_vk_image_aspect(meta.format);
        let to_dst = vk::ImageMemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
            .src_access_mask(vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE)
            .dst_stage_mask(vk::PipelineStageFlags2::ALL_TRANSFER)
            .dst_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
            .old_layout(prev_lay)
            .new_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
            .image(image)
            .subresource_range(vk::ImageSubresourceRange {
                aspect_mask: aspect,
                base_mip_level: 0,
                level_count: vk::REMAINING_MIP_LEVELS,
                base_array_layer: 0,
                layer_count: vk::REMAINING_ARRAY_LAYERS,
            });
        let region = vk::BufferImageCopy {
            buffer_offset: 0,
            buffer_row_length: row_texels,
            buffer_image_height: rows_per_img,
            image_subresource: vk::ImageSubresourceLayers {
                aspect_mask: aspect,
                mip_level: dst.mip_level,
                base_array_layer: 0,
                layer_count: 1,
            },
            image_offset: vk::Offset3D {
                x: dst.origin.x as i32,
                y: dst.origin.y as i32,
                z: dst.origin.z as i32,
            },
            image_extent: vk::Extent3D {
                width: extent.width,
                height: extent.height,
                depth: extent.depth_or_array_layers,
            },
        };
        let to_read = vk::ImageMemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::ALL_TRANSFER)
            .src_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
            .dst_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
            .dst_access_mask(vk::AccessFlags2::SHADER_READ)
            .old_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
            .new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
            .image(image)
            .subresource_range(vk::ImageSubresourceRange {
                aspect_mask: aspect,
                base_mip_level: 0,
                level_count: vk::REMAINING_MIP_LEVELS,
                base_array_layer: 0,
                layer_count: vk::REMAINING_ARRAY_LAYERS,
            });
        // SAFETY: 暂存缓冲与目标图像有效且经过全量边界校验。
        let end_res = unsafe {
            let b1 = [to_dst];
            self.raw_device().cmd_pipeline_barrier2(
                cb,
                &vk::DependencyInfo::default().image_memory_barriers(&b1),
            );
            self.raw_device().cmd_copy_buffer_to_image(
                cb,
                stg_buf,
                image,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                &[region],
            );
            let b2 = [to_read];
            self.raw_device().cmd_pipeline_barrier2(
                cb,
                &vk::DependencyInfo::default().image_memory_barriers(&b2),
            );
            self.raw_device().end_command_buffer(cb)
        };
        if let Err(e) = end_res {
            self.free_unused_command_buffer(cb);
            self.destroy_buffer(staging);
            return Err(GpuError::Validation {
                message: format!("vkEndCommandBuffer(upload) failed: {e}"),
            });
        }
        let mut final_layouts = HashMap::with_capacity(1);
        final_layouts.insert(dst.texture.raw(), vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
        let fence_res = self.submit_cb_returning_fence(cb, final_layouts, false);
        let wait_res = fence_res.and_then(|fence| self.wait_fence(fence, 10_000));
        // `destroy_buffer` 经围栏退役队列延迟释放，即使超时也不会销毁在途暂存缓冲。
        self.destroy_buffer(staging);
        if !wait_res? {
            return Err(GpuError::ReadbackFailed {
                message: String::from("Vulkan write_texture_region fence wait timed out"),
            });
        }
        Ok(())
    }

    pub(crate) fn readback_texture_impl(
        &self,
        texture: TextureId,
        extent: Extent3d,
        format: TextureFormat,
    ) -> Result<ReadbackPixels, GpuError> {
        let Some((_, meta, _)) = self.get_image_full_details(texture) else {
            return Err(GpuError::InvalidDescriptor {
                message: format!("unknown Vulkan texture {}", texture.raw()),
            });
        };
        let (bytes_per_row, total) = validate_vulkan_texture_readback(&meta, extent, format)?;
        let staging = self.create_buffer(&BufferDescriptor {
            label: Some("vulkan texture readback"),
            size: total.max(4),
            usage: BufferUsages::COPY_DST | BufferUsages::MAP_READ | BufferUsages::COPY_SRC,
        })?;
        let mut rec = self.create_command_recorder(Some("readback_texture"));
        rec.copy_texture_to_buffer(
            TextureCopyOrigin {
                texture,
                mip_level: 0,
                origin: Origin3d::ZERO,
            },
            staging,
            TextureDataLayout {
                offset: 0,
                bytes_per_row,
                rows_per_image: Some(extent.height),
            },
            extent,
        );
        let submit_res = self.submit(self.finish_recorder(rec));
        let bytes_res = submit_res.and_then(|()| self.readback_buffer(staging, 0, total));
        self.destroy_buffer(staging);
        let bytes = bytes_res?;
        Ok(ReadbackPixels {
            bytes,
            bytes_per_row,
            width: extent.width,
            height: extent.height,
            format,
        })
    }
}

fn validate_buffer_binding_range(
    buf_size: u64,
    offset: u64,
    size: Option<u64>,
    min_size: u64,
) -> Result<u64, GpuError> {
    if offset >= buf_size {
        return Err(GpuError::InvalidDescriptor {
            message: format!("Vulkan buffer binding offset {offset} >= buffer size {buf_size}"),
        });
    }
    let eff = match size {
        Some(0) => {
            return Err(GpuError::InvalidDescriptor {
                message: String::from("Vulkan buffer binding size must be > 0"),
            });
        }
        Some(s) => {
            let end = offset
                .checked_add(s)
                .ok_or_else(|| GpuError::InvalidDescriptor {
                    message: String::from("Vulkan buffer binding offset + size overflow"),
                })?;
            if end > buf_size {
                return Err(GpuError::InvalidDescriptor {
                    message: format!(
                        "Vulkan buffer binding {offset}..{end} exceeds buffer size {buf_size}"
                    ),
                });
            }
            s
        }
        None => buf_size - offset,
    };
    if min_size > 0 && eff < min_size {
        return Err(GpuError::InvalidDescriptor {
            message: format!("Vulkan buffer binding size {eff} < min_size {min_size}"),
        });
    }
    Ok(eff)
}
