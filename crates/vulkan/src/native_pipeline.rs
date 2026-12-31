//! Linux Vulkan 1.3 描述符集、图形/计算管线构建与 SPIR-V 着色器模块加载（`#[cfg(target_os = "linux")]`）。

use std::ffi::CString;

use ash::vk;
use zenui_gpu::{
    BindGroupDescriptor, BindGroupId, BindSlotEntry, BindSlotLayoutId, BindSlotResource,
    BufferDescriptor, BufferUsages, CommandRecorder, ComputePipelineDescriptor, ComputePipelineId,
    Extent3d, GpuError, Origin3d, ReadbackPixels, RenderDevice, RenderPipelineDescriptor,
    RenderPipelineId, ShaderSourcePayload, TextureCopyOrigin, TextureDataLayout, TextureFormat,
    TextureId,
};

use crate::native::{VkPipelineEntry, VulkanDevice};
use crate::native_conv::{
    to_vk_blend_factor, to_vk_blend_op, to_vk_color_write, to_vk_compare, to_vk_descriptor_type,
    to_vk_format, to_vk_image_aspect, to_vk_topology, to_vk_vertex_format, to_vk_vertex_input_rate,
};
use crate::native_recorder::VulkanCommandBuffer;
use crate::spirv::{decode_spirv_words, validate_spirv_words};

impl VulkanDevice {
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
        let layouts = [set_layout];
        let alloc_info = vk::DescriptorSetAllocateInfo::default()
            .descriptor_pool(self.descriptor_pool())
            .set_layouts(&layouts);
        // SAFETY: 描述符池与布局有效。
        let sets =
            unsafe { self.raw_device().allocate_descriptor_sets(&alloc_info) }.map_err(|e| {
                GpuError::OutOfMemory {
                    message: format!("vkAllocateDescriptorSets failed: {e}"),
                }
            })?;
        let set = sets[0];

        enum WritePayload {
            Buffer(vk::DescriptorBufferInfo),
            Image(vk::DescriptorImageInfo),
        }
        let mut items: Vec<(u32, vk::DescriptorType, WritePayload)> =
            Vec::with_capacity(desc.entries.len());
        for &BindSlotEntry { binding, resource } in desc.entries {
            let slot_kind = layout_entries
                .iter()
                .find(|e| e.binding == binding)
                .map(|e| e.kind)
                .ok_or_else(|| GpuError::InvalidDescriptor {
                    message: format!("binding {binding} not found in Vulkan layout"),
                })?;
            let ty = to_vk_descriptor_type(slot_kind);
            let payload = match resource {
                BindSlotResource::Buffer {
                    buffer,
                    offset,
                    size,
                } => {
                    let vk_buf =
                        self.get_buffer(buffer)
                            .ok_or_else(|| GpuError::InvalidDescriptor {
                                message: format!("unknown Vulkan buffer {}", buffer.raw()),
                            })?;
                    WritePayload::Buffer(vk::DescriptorBufferInfo {
                        buffer: vk_buf,
                        offset,
                        range: size.unwrap_or(vk::WHOLE_SIZE),
                    })
                }
                BindSlotResource::TextureView(view_id) => {
                    let (vk_view, _, _, _, _, _) = self
                        .get_image_view_details(view_id)
                        .ok_or_else(|| GpuError::InvalidDescriptor {
                            message: format!("unknown Vulkan view {}", view_id.raw()),
                        })?;
                    WritePayload::Image(vk::DescriptorImageInfo {
                        sampler: vk::Sampler::null(),
                        image_view: vk_view,
                        image_layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                    })
                }
                BindSlotResource::Sampler(samp_id) => {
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
            };
            items.push((binding, ty, payload));
        }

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
        // SAFETY: 所有引用到的缓冲/图像视图/采样器与 `buf_infos`/`img_infos` 均存活。
        unsafe { self.raw_device().update_descriptor_sets(&writes, &[]) };

        Ok(self.insert_bind_group(set))
    }

    pub(crate) fn create_render_pipeline_impl(
        &self,
        desc: &RenderPipelineDescriptor<'_>,
    ) -> Result<RenderPipelineId, GpuError> {
        let module = self.create_shader_module_from_payload(desc.shader.source)?;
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
        }))
    }

    pub(crate) fn create_compute_pipeline_impl(
        &self,
        desc: &ComputePipelineDescriptor<'_>,
    ) -> Result<ComputePipelineId, GpuError> {
        let module = self.create_shader_module_from_payload(desc.shader.source)?;
        let cs_entry =
            CString::new(desc.shader.compute_entry.unwrap_or("cs_main")).map_err(|_| {
                GpuError::InvalidDescriptor {
                    message: String::from("compute entry contains NUL"),
                }
            })?;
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
        }))
    }

    pub(crate) fn write_texture_region_impl(
        &self,
        dst: TextureCopyOrigin,
        data: &[u8],
        layout: TextureDataLayout,
        extent: Extent3d,
    ) -> Result<(), GpuError> {
        if extent.width == 0 || extent.height == 0 || data.is_empty() {
            return Ok(());
        }
        let Some((image, format, prev_lay)) = self.get_image_details(dst.texture) else {
            return Err(GpuError::InvalidDescriptor {
                message: format!("unknown Vulkan texture {}", dst.texture.raw()),
            });
        };
        let staging = self.create_buffer(&BufferDescriptor {
            label: Some("vulkan texture upload staging"),
            size: data.len() as u64,
            usage: BufferUsages::COPY_SRC,
        })?;
        self.write_buffer(staging, 0, data)?;
        let stg_buf = self.get_buffer(staging).expect("just created");
        let cb = self.allocate_command_buffer()?;
        let aspect = to_vk_image_aspect(format);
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
        let bpp = format.bytes_per_pixel().max(1);
        let region = vk::BufferImageCopy {
            buffer_offset: layout.offset,
            buffer_row_length: layout.bytes_per_row / bpp,
            buffer_image_height: layout.rows_per_image.unwrap_or(extent.height),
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
                depth: extent.depth_or_array_layers.max(1),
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
        // SAFETY: 暂存缓冲与目标图像有效；上传后同步等待围栏完成再释放暂存缓冲。
        unsafe {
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
            self.raw_device()
                .end_command_buffer(cb)
                .map_err(|e| GpuError::Validation {
                    message: format!("vkEndCommandBuffer(upload) failed: {e}"),
                })?;
        }
        let submit_res = self.submit(VulkanCommandBuffer { cmd_buf: Ok(cb) });
        let wait_res = self.signal_and_wait_fence(10_000);
        self.destroy_buffer(staging);
        submit_res?;
        let _ = wait_res?;
        self.set_image_layout(dst.texture, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
        Ok(())
    }

    pub(crate) fn readback_texture_impl(
        &self,
        texture: TextureId,
        extent: Extent3d,
        format: TextureFormat,
    ) -> Result<ReadbackPixels, GpuError> {
        let bpp = format.bytes_per_pixel();
        let bytes_per_row = extent.width.saturating_mul(bpp).next_multiple_of(256);
        let total = (bytes_per_row as u64).saturating_mul(u64::from(extent.height));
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
