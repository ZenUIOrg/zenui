//! Linux Vulkan 1.3 缓冲/纹理创建、描述符集、图形/计算管线构建与同步纹理传输（`#[cfg(target_os = "linux")]`）。

use std::collections::HashSet;
use std::ffi::CString;
use std::sync::Arc;
use std::sync::atomic::AtomicI32;

use ash::vk;
use zenui_gpu::{
    BindGroupDescriptor, BindGroupId, BindSlotEntry, BindSlotLayoutId, BindSlotResource,
    BindingSlotKind, BufferBindingLimits, BufferDescriptor, BufferId, BufferUsages,
    ComputePipelineDescriptor, ComputePipelineId, DynamicUboSpec, Extent3d, GpuError, PsoCacheKey,
    ReadbackPixels, RenderDevice, RenderPipelineDescriptor, RenderPipelineId, ShaderSourcePayload,
    TextureCopyOrigin, TextureDataLayout, TextureDescriptor, TextureDimension, TextureFormat,
    TextureId, TextureUsages, ValidatedTexMeta, validate_buffer_binding,
    validate_buffer_descriptor, validate_compute_pipeline_common, validate_readback_texture,
    validate_render_pipeline_common, validate_texture_descriptor, validate_write_texture_region,
};

use crate::native::{VulkanDevice, VulkanDeviceOptions};
use crate::native_conv::{
    to_vk_blend_factor, to_vk_blend_op, to_vk_buffer_usage, to_vk_color_write, to_vk_compare,
    to_vk_descriptor_type, to_vk_format, to_vk_image_aspect, to_vk_image_usage, to_vk_topology,
    to_vk_vertex_format, to_vk_vertex_input_rate,
};
use crate::native_resources::{
    VkBindGroupObj, VkBufferObj, VkImageObj, VkPinnedResource, VkPipelineCachePersist,
    VkPipelineObj,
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
    /// 分配底层托管 `VkBufferObj`（不写入设备句柄表，供内部暂存/读回零污染复用）。
    pub(crate) fn create_raw_buffer_obj(
        &self,
        size: u64,
        usage: BufferUsages,
    ) -> Result<Arc<VkBufferObj>, GpuError> {
        if size == 0 || size > self.max_buffer_size() {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "Vulkan buffer size {size} invalid or exceeds max_buffer_size {}",
                    self.max_buffer_size()
                ),
            });
        }
        let vk_usage = to_vk_buffer_usage(usage)
            | vk::BufferUsageFlags::TRANSFER_SRC
            | vk::BufferUsageFlags::TRANSFER_DST;
        let info = vk::BufferCreateInfo::default()
            .size(size)
            .usage(vk_usage)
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
        Ok(Arc::new(VkBufferObj {
            core: self.core_arc(),
            buffer,
            memory,
            size,
            usage,
        }))
    }

    pub(crate) fn create_buffer_impl(
        &self,
        desc: &BufferDescriptor<'_>,
    ) -> Result<BufferId, GpuError> {
        validate_buffer_descriptor(desc, self.max_buffer_size())?;
        let obj = self.create_raw_buffer_obj(desc.size, desc.usage)?;
        Ok(self.insert_buffer(obj))
    }

    pub(crate) fn create_texture_impl(
        &self,
        desc: &TextureDescriptor<'_>,
    ) -> Result<TextureId, GpuError> {
        validate_texture_descriptor(
            desc,
            self.capabilities().max_texture_dimension_2d,
            self.capabilities().max_texture_dimension_3d,
        )?;
        let vk_fmt = to_vk_format(desc.format);
        let image_type = match desc.dimension {
            TextureDimension::D2 => vk::ImageType::TYPE_2D,
            TextureDimension::D3 => vk::ImageType::TYPE_3D,
        };
        let vk_usage = to_vk_image_usage(desc.usage, desc.format)
            | vk::ImageUsageFlags::TRANSFER_SRC
            | vk::ImageUsageFlags::TRANSFER_DST;
        // SAFETY: `physical_device` 来自当前 `instance`，查询物理设备对 `OPTIMAL` 布局的只读格式能力掩码。
        let fmt_features = unsafe {
            self.raw_instance()
                .get_physical_device_format_properties(self.physical_device(), vk_fmt)
        }
        .optimal_tiling_features;
        let mut req_features =
            vk::FormatFeatureFlags::TRANSFER_SRC | vk::FormatFeatureFlags::TRANSFER_DST;
        if desc.usage.contains(TextureUsages::TEXTURE_BINDING) {
            req_features |= vk::FormatFeatureFlags::SAMPLED_IMAGE;
        }
        if desc.usage.contains(TextureUsages::STORAGE_BINDING) {
            req_features |= vk::FormatFeatureFlags::STORAGE_IMAGE;
        }
        if desc.usage.contains(TextureUsages::RENDER_ATTACHMENT) {
            if desc.format.is_depth() {
                req_features |= vk::FormatFeatureFlags::DEPTH_STENCIL_ATTACHMENT;
            } else {
                req_features |= vk::FormatFeatureFlags::COLOR_ATTACHMENT;
            }
        }
        if !fmt_features.contains(req_features) {
            return Err(GpuError::UnsupportedFormat {
                format: desc.format,
            });
        }
        // SAFETY: 查询物理设备对具体图像类型、格式、布局与用途组合的支持范围，无任何状态写入。
        let img_props = unsafe {
            self.raw_instance()
                .get_physical_device_image_format_properties(
                    self.physical_device(),
                    vk_fmt,
                    image_type,
                    vk::ImageTiling::OPTIMAL,
                    vk_usage,
                    vk::ImageCreateFlags::empty(),
                )
        }
        .map_err(|_| GpuError::UnsupportedFormat {
            format: desc.format,
        })?;
        if desc.size.width > img_props.max_extent.width
            || desc.size.height > img_props.max_extent.height
            || desc.size.depth_or_array_layers > img_props.max_extent.depth
            || desc.mip_level_count > img_props.max_mip_levels
            || !img_props
                .sample_counts
                .contains(vk::SampleCountFlags::TYPE_1)
        {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "Vulkan texture {:?} mips={} exceeds format limits max_extent={:?} max_mips={}",
                    desc.size, desc.mip_level_count, img_props.max_extent, img_props.max_mip_levels
                ),
            });
        }
        let info = vk::ImageCreateInfo::default()
            .image_type(image_type)
            .format(vk_fmt)
            .extent(vk::Extent3D {
                width: desc.size.width,
                height: desc.size.height,
                depth: desc.size.depth_or_array_layers,
            })
            .mip_levels(desc.mip_level_count)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::OPTIMAL)
            .usage(vk_usage)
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
        let obj = Arc::new(VkImageObj {
            core: self.core_arc(),
            image,
            memory,
            meta: ValidatedTexMeta {
                size: desc.size,
                format: desc.format,
                dimension: desc.dimension,
                usage: desc.usage,
                mip_levels: desc.mip_level_count,
            },
            committed_layout: AtomicI32::new(vk::ImageLayout::UNDEFINED.as_raw()),
        });
        Ok(self.insert_image(obj))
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
    ) -> Result<(vk::PipelineLayout, Vec<[u8; 32]>), GpuError> {
        let (set_layouts, fps) = self.collect_bind_slot_layouts(bind_slot_layouts)?;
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
        let pipe_layout = unsafe { self.raw_device().create_pipeline_layout(&info, None) }
            .map_err(|e| GpuError::Validation {
                message: format!("vkCreatePipelineLayout failed: {e}"),
            })?;
        Ok((pipe_layout, fps))
    }

    pub(crate) fn create_bind_group_impl(
        &self,
        desc: &BindGroupDescriptor<'_>,
    ) -> Result<BindGroupId, GpuError> {
        let layout_obj = self.get_bind_slot_layout(desc.layout)?;
        if desc.entries.len() != layout_obj.entries.len() {
            return Err(GpuError::InvalidDescriptor {
                message: format!(
                    "Vulkan bind group entry count {} != layout count {}",
                    desc.entries.len(),
                    layout_obj.entries.len()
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
        let mut pinned_buffers = Vec::new();
        let mut pinned_views = Vec::new();
        let mut pinned_samplers = Vec::new();
        let mut sampled_textures = Vec::new();
        let mut ro_storage_buffers = Vec::new();
        let mut rw_storage_buffers = Vec::new();
        let mut dynamic_ubos = Vec::new();

        for &BindSlotEntry { binding, resource } in desc.entries {
            if !seen.insert(binding) {
                return Err(GpuError::InvalidDescriptor {
                    message: format!("duplicate Vulkan bind group binding {binding}"),
                });
            }
            let slot_kind = layout_obj
                .entries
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
                    let buf_obj =
                        self.get_buffer(buffer)
                            .ok_or_else(|| GpuError::InvalidDescriptor {
                                message: format!("unknown Vulkan buffer {}", buffer.raw()),
                            })?;
                    let range = validate_buffer_binding(
                        buf_obj.size,
                        buf_obj.usage,
                        BufferUsages::UNIFORM,
                        BufferBindingLimits {
                            offset_align: self.min_ubo_align(),
                            min_size,
                            max_range: Some(self.max_uniform_buffer_range()),
                        },
                        offset,
                        size,
                    )?;
                    if dynamic_offset {
                        dynamic_ubos.push(DynamicUboSpec {
                            binding,
                            base_offset: offset,
                            window_size: range,
                            buffer_size: buf_obj.size,
                        });
                    }
                    let info = vk::DescriptorBufferInfo {
                        buffer: buf_obj.buffer,
                        offset,
                        range,
                    };
                    pinned_buffers.push(buf_obj);
                    WritePayload::Buffer(info)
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
                    let buf_obj =
                        self.get_buffer(buffer)
                            .ok_or_else(|| GpuError::InvalidDescriptor {
                                message: format!("unknown Vulkan buffer {}", buffer.raw()),
                            })?;
                    let range = validate_buffer_binding(
                        buf_obj.size,
                        buf_obj.usage,
                        BufferUsages::STORAGE,
                        BufferBindingLimits {
                            offset_align: self.min_ssbo_align(),
                            min_size,
                            max_range: Some(self.max_storage_buffer_range()),
                        },
                        offset,
                        size,
                    )?;
                    if matches!(slot_kind, BindingSlotKind::StorageBuffer { .. }) {
                        rw_storage_buffers.push(buffer);
                    } else {
                        ro_storage_buffers.push(buffer);
                    }
                    let info = vk::DescriptorBufferInfo {
                        buffer: buf_obj.buffer,
                        offset,
                        range,
                    };
                    pinned_buffers.push(buf_obj);
                    WritePayload::Buffer(info)
                }
                (
                    BindingSlotKind::Texture2d { .. } | BindingSlotKind::Texture3d { .. },
                    BindSlotResource::TextureView(view_id),
                ) => {
                    let view_obj = self.get_image_view(view_id).ok_or_else(|| {
                        GpuError::InvalidDescriptor {
                            message: format!("unknown Vulkan view {}", view_id.raw()),
                        }
                    })?;
                    // 拒绝游离视图（底层纹理句柄已从设备表销毁）。
                    if self.get_image(view_obj.texture_id).is_none() {
                        return Err(GpuError::InvalidDescriptor {
                            message: format!(
                                "Vulkan view {} references destroyed texture {}",
                                view_id.raw(),
                                view_obj.texture_id.raw()
                            ),
                        });
                    }
                    let meta = view_obj.image.meta;
                    if !meta.usage.contains(TextureUsages::TEXTURE_BINDING) {
                        return Err(GpuError::InvalidDescriptor {
                            message: format!(
                                "Vulkan texture {} lacks TEXTURE_BINDING usage",
                                view_obj.texture_id.raw()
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
                    let info = vk::DescriptorImageInfo {
                        sampler: vk::Sampler::null(),
                        image_view: view_obj.view,
                        image_layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                    };
                    sampled_textures.push((view_obj.texture_id, view_obj.image.clone()));
                    pinned_views.push(view_obj);
                    WritePayload::Image(info)
                }
                (BindingSlotKind::Sampler, BindSlotResource::Sampler(samp_id)) => {
                    let samp_obj =
                        self.get_sampler(samp_id)
                            .ok_or_else(|| GpuError::InvalidDescriptor {
                                message: format!("unknown Vulkan sampler {}", samp_id.raw()),
                            })?;
                    let info = vk::DescriptorImageInfo {
                        sampler: samp_obj.sampler,
                        image_view: vk::ImageView::null(),
                        image_layout: vk::ImageLayout::UNDEFINED,
                    };
                    pinned_samplers.push(samp_obj);
                    WritePayload::Image(info)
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

        // 按 `binding` 升序排列动态偏移条目，与 Vulkan 规范的 `pDynamicOffsets` 顺序严格一致。
        dynamic_ubos.sort_by_key(|u| u.binding);

        let set = self.allocate_descriptor_set(layout_obj.layout)?;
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
        // SAFETY: 全部引用的缓冲/图像视图/采样器均已由 `pinned_*` 钉扎存活，且 `set` 尚未发布。
        unsafe { self.raw_device().update_descriptor_sets(&writes, &[]) };

        Ok(self.insert_bind_group(Arc::new(VkBindGroupObj {
            core: self.core_arc(),
            set,
            layout_fingerprint: layout_obj.fingerprint,
            _layout: layout_obj,
            _pinned_buffers: pinned_buffers,
            _pinned_views: pinned_views,
            _pinned_samplers: pinned_samplers,
            sampled_textures,
            ro_storage_buffers,
            rw_storage_buffers,
            dynamic_ubos,
        })))
    }

    pub(crate) fn create_render_pipeline_impl(
        &self,
        desc: &RenderPipelineDescriptor<'_>,
    ) -> Result<RenderPipelineId, GpuError> {
        let uses_dual_source_lcd =
            validate_render_pipeline_common(desc, &self.render_pipeline_limits())?;
        for ct in desc.color_targets {
            // SAFETY: 只读查询物理设备颜色附件与硬件混合能力掩码。
            let feats = unsafe {
                self.raw_instance().get_physical_device_format_properties(
                    self.physical_device(),
                    to_vk_format(ct.format),
                )
            }
            .optimal_tiling_features;
            let mut req = vk::FormatFeatureFlags::COLOR_ATTACHMENT;
            if ct.blend.to_blend_state().is_some() {
                req |= vk::FormatFeatureFlags::COLOR_ATTACHMENT_BLEND;
            }
            if !feats.contains(req) {
                return Err(GpuError::UnsupportedFormat { format: ct.format });
            }
        }
        if let Some(ds) = desc.depth_stencil {
            // SAFETY: 只读查询物理设备深度附件能力掩码。
            let feats = unsafe {
                self.raw_instance().get_physical_device_format_properties(
                    self.physical_device(),
                    to_vk_format(ds.format),
                )
            }
            .optimal_tiling_features;
            if !feats.contains(vk::FormatFeatureFlags::DEPTH_STENCIL_ATTACHMENT) {
                return Err(GpuError::UnsupportedFormat { format: ds.format });
            }
        }
        if !self.independent_blend() && desc.color_targets.len() > 1 {
            let first = &desc.color_targets[0];
            let first_blend = first.blend.to_blend_state();
            if desc.color_targets.iter().skip(1).any(|ct| {
                ct.blend.to_blend_state() != first_blend || ct.write_mask != first.write_mask
            }) {
                return Err(GpuError::InvalidDescriptor {
                    message: String::from(
                        "Vulkan device lacks independentBlend; MRT color targets must share identical blend and write_mask",
                    ),
                });
            }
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

        let (pipe_layout, group_layout_fingerprints) = match self.create_pipeline_layout_for(
            desc.bind_slot_layouts,
            desc.root_constants_bytes,
            vk::ShaderStageFlags::ALL_GRAPHICS,
        ) {
            Ok(v) => v,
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
        Ok(self.insert_render_pipeline(Arc::new(VkPipelineObj {
            core: self.core_arc(),
            pipeline: pipelines[0],
            layout: pipe_layout,
            root_constants_bytes: desc.root_constants_bytes,
            group_layout_fingerprints,
            color_formats: desc.color_targets.iter().map(|c| c.format).collect(),
            depth_format: desc.depth_stencil.map(|d| d.format),
            vertex_buffer_count: desc.vertex_buffers.len(),
            uses_dual_source_lcd,
        })))
    }

    pub(crate) fn create_compute_pipeline_impl(
        &self,
        desc: &ComputePipelineDescriptor<'_>,
    ) -> Result<ComputePipelineId, GpuError> {
        validate_compute_pipeline_common(
            desc,
            self.max_bound_descriptor_sets(),
            self.capabilities().max_root_constants_bytes,
        )?;
        let cs_entry =
            CString::new(desc.shader.compute_entry.unwrap_or("cs_main")).map_err(|_| {
                GpuError::InvalidDescriptor {
                    message: String::from("compute entry contains NUL"),
                }
            })?;
        let module = self.create_shader_module_from_payload(desc.shader.source)?;
        let (pipe_layout, group_layout_fingerprints) = match self.create_pipeline_layout_for(
            desc.bind_slot_layouts,
            desc.root_constants_bytes,
            vk::ShaderStageFlags::COMPUTE,
        ) {
            Ok(v) => v,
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
        Ok(self.insert_compute_pipeline(Arc::new(VkPipelineObj {
            core: self.core_arc(),
            pipeline: pipelines[0],
            layout: pipe_layout,
            root_constants_bytes: desc.root_constants_bytes,
            group_layout_fingerprints,
            color_formats: Vec::new(),
            depth_format: None,
            vertex_buffer_count: 0,
            uses_dual_source_lcd: false,
        })))
    }

    pub(crate) fn write_texture_region_impl(
        &self,
        dst: TextureCopyOrigin,
        data: &[u8],
        layout: TextureDataLayout,
        extent: Extent3d,
    ) -> Result<(), GpuError> {
        let img = self
            .get_image(dst.texture)
            .ok_or_else(|| GpuError::InvalidDescriptor {
                message: format!("unknown Vulkan texture {}", dst.texture.raw()),
            })?;
        let Some(tr) = validate_write_texture_region(&img.meta, dst, data.len(), layout, extent)?
        else {
            return Ok(());
        };
        let payload = &data[tr.start..tr.end];
        let staging =
            self.create_raw_buffer_obj((payload.len() as u64).max(4), BufferUsages::COPY_SRC)?;
        self.write_raw_buffer_obj(&staging, 0, payload)?;

        let fence = {
            let queue_guard = self.lock_queue_submit();
            let prev_lay = img.committed_layout();
            let cb = self.allocate_command_buffer()?;
            let aspect = to_vk_image_aspect(img.meta.format);
            let to_dst = vk::ImageMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
                .src_access_mask(vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE)
                .dst_stage_mask(vk::PipelineStageFlags2::ALL_TRANSFER)
                .dst_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
                .old_layout(prev_lay)
                .new_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .image(img.image)
                .subresource_range(vk::ImageSubresourceRange {
                    aspect_mask: aspect,
                    base_mip_level: 0,
                    level_count: vk::REMAINING_MIP_LEVELS,
                    base_array_layer: 0,
                    layer_count: vk::REMAINING_ARRAY_LAYERS,
                });
            let region = vk::BufferImageCopy {
                buffer_offset: 0,
                buffer_row_length: tr.row_texels,
                buffer_image_height: if extent.depth_or_array_layers > 1 {
                    tr.rows_per_image
                } else {
                    0
                },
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
            let has_sampled = img.meta.usage.contains(TextureUsages::TEXTURE_BINDING);
            let final_lay = if has_sampled {
                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL
            } else {
                vk::ImageLayout::TRANSFER_DST_OPTIMAL
            };
            // SAFETY: `staging` 与 `img` 均经 `Arc` 钉扎存活，目标布局严格遵守 `TEXTURE_BINDING` 用途要求。
            let end_res = unsafe {
                let b1 = [to_dst];
                self.raw_device().cmd_pipeline_barrier2(
                    cb,
                    &vk::DependencyInfo::default().image_memory_barriers(&b1),
                );
                self.raw_device().cmd_copy_buffer_to_image(
                    cb,
                    staging.buffer,
                    img.image,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    &[region],
                );
                if has_sampled {
                    let b2 = [vk::ImageMemoryBarrier2::default()
                        .src_stage_mask(vk::PipelineStageFlags2::ALL_TRANSFER)
                        .src_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
                        .dst_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
                        .dst_access_mask(vk::AccessFlags2::SHADER_READ)
                        .old_layout(vk::ImageLayout::TRANSFER_DST_OPTIMAL)
                        .new_layout(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL)
                        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                        .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                        .image(img.image)
                        .subresource_range(vk::ImageSubresourceRange {
                            aspect_mask: aspect,
                            base_mip_level: 0,
                            level_count: vk::REMAINING_MIP_LEVELS,
                            base_array_layer: 0,
                            layer_count: vk::REMAINING_ARRAY_LAYERS,
                        })];
                    self.raw_device().cmd_pipeline_barrier2(
                        cb,
                        &vk::DependencyInfo::default().image_memory_barriers(&b2),
                    );
                } else {
                    let mb = [vk::MemoryBarrier2::default()
                        .src_stage_mask(vk::PipelineStageFlags2::ALL_TRANSFER)
                        .src_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
                        .dst_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
                        .dst_access_mask(
                            vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE,
                        )];
                    self.raw_device().cmd_pipeline_barrier2(
                        cb,
                        &vk::DependencyInfo::default().memory_barriers(&mb),
                    );
                }
                self.raw_device().end_command_buffer(cb)
            };
            if let Err(e) = end_res {
                self.free_unused_command_buffer(cb);
                return Err(GpuError::Validation {
                    message: format!("vkEndCommandBuffer(upload) failed: {e}"),
                });
            }
            self.submit_cb_locked(
                &queue_guard,
                cb,
                Vec::new(),
                vec![(img.clone(), final_lay)],
                vec![
                    VkPinnedResource::Image(img),
                    VkPinnedResource::Buffer(staging),
                ],
            )?
        };
        if !self.wait_fence(fence, 10_000)? {
            return Err(GpuError::FenceFailed {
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
        let img = self
            .get_image(texture)
            .ok_or_else(|| GpuError::InvalidDescriptor {
                message: format!("unknown Vulkan texture {}", texture.raw()),
            })?;
        let (bytes_per_row, total) = validate_readback_texture(&img.meta, extent, format)?;
        let staging = self.create_raw_buffer_obj(
            total.max(4),
            BufferUsages::COPY_DST | BufferUsages::COPY_SRC,
        )?;
        let bpp = format.bytes_per_pixel();
        let fence = {
            let queue_guard = self.lock_queue_submit();
            let prev_lay = img.committed_layout();
            let cb = self.allocate_command_buffer()?;
            let aspect = to_vk_image_aspect(img.meta.format);
            let to_src = vk::ImageMemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
                .src_access_mask(vk::AccessFlags2::MEMORY_WRITE)
                .dst_stage_mask(vk::PipelineStageFlags2::ALL_TRANSFER)
                .dst_access_mask(vk::AccessFlags2::TRANSFER_READ)
                .old_layout(prev_lay)
                .new_layout(vk::ImageLayout::TRANSFER_SRC_OPTIMAL)
                .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
                .image(img.image)
                .subresource_range(vk::ImageSubresourceRange {
                    aspect_mask: aspect,
                    base_mip_level: 0,
                    level_count: vk::REMAINING_MIP_LEVELS,
                    base_array_layer: 0,
                    layer_count: vk::REMAINING_ARRAY_LAYERS,
                });
            let region = vk::BufferImageCopy {
                buffer_offset: 0,
                buffer_row_length: bytes_per_row / bpp,
                buffer_image_height: 0,
                image_subresource: vk::ImageSubresourceLayers {
                    aspect_mask: aspect,
                    mip_level: 0,
                    base_array_layer: 0,
                    layer_count: 1,
                },
                image_offset: vk::Offset3D { x: 0, y: 0, z: 0 },
                image_extent: vk::Extent3D {
                    width: extent.width,
                    height: extent.height,
                    depth: 1,
                },
            };
            let host_bar = vk::MemoryBarrier2::default()
                .src_stage_mask(vk::PipelineStageFlags2::ALL_TRANSFER)
                .src_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
                .dst_stage_mask(
                    vk::PipelineStageFlags2::ALL_COMMANDS | vk::PipelineStageFlags2::HOST,
                )
                .dst_access_mask(
                    vk::AccessFlags2::MEMORY_READ
                        | vk::AccessFlags2::MEMORY_WRITE
                        | vk::AccessFlags2::HOST_READ,
                );
            // SAFETY: 源图像与目标暂存缓冲经 `Arc` 钉扎存活，范围与行步长已校验。
            let end_res = unsafe {
                let b1 = [to_src];
                self.raw_device().cmd_pipeline_barrier2(
                    cb,
                    &vk::DependencyInfo::default().image_memory_barriers(&b1),
                );
                self.raw_device().cmd_copy_image_to_buffer(
                    cb,
                    img.image,
                    vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                    staging.buffer,
                    &[region],
                );
                let mb = [host_bar];
                self.raw_device()
                    .cmd_pipeline_barrier2(cb, &vk::DependencyInfo::default().memory_barriers(&mb));
                self.raw_device().end_command_buffer(cb)
            };
            if let Err(e) = end_res {
                self.free_unused_command_buffer(cb);
                return Err(GpuError::ReadbackFailed {
                    message: format!("vkEndCommandBuffer(readback) failed: {e}"),
                });
            }
            self.submit_cb_locked(
                &queue_guard,
                cb,
                Vec::new(),
                vec![(img.clone(), vk::ImageLayout::TRANSFER_SRC_OPTIMAL)],
                vec![
                    VkPinnedResource::Image(img),
                    VkPinnedResource::Buffer(staging.clone()),
                ],
            )?
        };
        if !self.wait_fence(fence, 10_000)? {
            return Err(GpuError::ReadbackFailed {
                message: String::from("Vulkan readback_texture fence wait timed out"),
            });
        }
        let bytes = self.read_raw_buffer_obj(&staging, 0, total as usize)?;
        Ok(ReadbackPixels {
            bytes,
            bytes_per_row,
            width: extent.width,
            height: extent.height,
            format,
        })
    }
}
