//! `Dx12CommandRecorder` 绘制与计算派发前的延迟状态刷出（根签名、PSO、描述符表、动态 Root CBV、
//! 顶点/索引缓冲步幅绑定、只读状态位合并与 RTV/SRV 读写冲突拦截）。

use windows::Win32::Graphics::Direct3D12::{
    D3D12_INDEX_BUFFER_VIEW, D3D12_RESOURCE_STATE_INDEX_BUFFER,
    D3D12_RESOURCE_STATE_UNORDERED_ACCESS, D3D12_RESOURCE_STATE_VERTEX_AND_CONSTANT_BUFFER,
    D3D12_RESOURCE_STATES, D3D12_VERTEX_BUFFER_VIEW, ID3D12Resource,
};
use zenui_gpu::{TargetOpacityClass, TextureFormat, TextureId};

use crate::conv::to_dxgi_index_format;
use crate::recorder::{ActivePass, Dx12CommandRecorder, TrackedResourceKind};

impl Dx12CommandRecorder {
    pub(crate) fn flush_graphics_state(&mut self, indexed: bool) -> bool {
        if self.error.is_some() {
            return false;
        }
        let (opacity_class, active_color_formats, active_depth_format, active_attachment_tex_ids) =
            match &self.active_pass {
                ActivePass::Render {
                    opacity_class,
                    colors,
                    depth,
                    ..
                } => {
                    let cf: Vec<TextureFormat> = colors.iter().map(|c| c.format).collect();
                    let df = depth.as_ref().map(|d| d.format);
                    let mut ids: Vec<TextureId> = colors.iter().map(|c| c.texture_id).collect();
                    if let Some(d) = depth {
                        ids.push(d.texture_id);
                    }
                    (*opacity_class, cf, df, ids)
                }
                _ => {
                    self.latch_invalid("draw requires an active render pass");
                    return false;
                }
            };

        let Some(pipe) = self.bound_gfx_pipeline.clone() else {
            self.latch_invalid("draw requires a bound render pipeline");
            return false;
        };
        if pipe.uses_dual_source_lcd && opacity_class == TargetOpacityClass::AlphaBearing {
            self.latch_invalid(
                "DualSourceLcd pipeline cannot draw into an AlphaBearing render pass",
            );
            return false;
        }
        if pipe.color_formats != active_color_formats || pipe.depth_format != active_depth_format {
            self.latch_invalid(format!(
                "render pipeline attachment formats ({:?}, {:?}) do not match render pass ({:?}, {:?})",
                pipe.color_formats, pipe.depth_format, active_color_formats, active_depth_format
            ));
            return false;
        }

        // 1. 校验所需绑定组并先发状态屏障（同时拦截 RTV/SRV 读写冲突）。
        let mut transitions: Vec<(
            TrackedResourceKind,
            ID3D12Resource,
            D3D12_RESOURCE_STATES,
            bool,
        )> = Vec::new();
        for (g, group_spec) in pipe.root_sig.groups.iter().enumerate() {
            let Some(ref bg) = self.bound_groups[g] else {
                self.latch_invalid(format!("draw missing bound bind group for group {g}"));
                return false;
            };
            if bg.layout_fingerprint != group_spec.layout_fingerprint {
                self.latch_invalid(format!(
                    "bind group {g} layout mismatch with active pipeline"
                ));
                return false;
            }
            if bg.dynamic_offsets.len() != bg.dynamic_ubos.len() {
                self.latch_invalid(format!(
                    "bind group {g} dynamic_offsets len {} != expected {}",
                    bg.dynamic_offsets.len(),
                    bg.dynamic_ubos.len()
                ));
                return false;
            }
            for &sampled_tex in &bg.sampled_textures {
                if active_attachment_tex_ids.contains(&sampled_tex) {
                    self.latch_invalid(format!(
                        "read-write hazard: texture {} is bound as both render attachment and SRV",
                        sampled_tex.raw()
                    ));
                    return false;
                }
            }
            for r in &bg.referenced_resources {
                transitions.push((r.kind, r.resource.clone(), r.needed_state, r.is_fixed_state));
            }
            for (ubo, &dyn_off) in bg.dynamic_ubos.iter().zip(bg.dynamic_offsets.iter()) {
                if !dyn_off.is_multiple_of(256) {
                    self.latch_invalid(format!(
                        "dynamic uniform offset {dyn_off} must be 256-byte aligned"
                    ));
                    return false;
                }
                let end = ubo
                    .base_offset
                    .checked_add(u64::from(dyn_off))
                    .and_then(|v| v.checked_add(ubo.window_size));
                if end.is_none_or(|e| e > ubo.buffer_logical_size) {
                    self.latch_invalid(format!(
                        "dynamic uniform offset {dyn_off} out of bounds for buffer {}",
                        ubo.buffer_id.raw()
                    ));
                    return false;
                }
                transitions.push((
                    TrackedResourceKind::Buffer(ubo.buffer_id),
                    ubo.resource.clone(),
                    D3D12_RESOURCE_STATE_VERTEX_AND_CONSTANT_BUFFER,
                    ubo.is_fixed_state,
                ));
            }
        }

        // 2. 校验并准备顶点/实例缓冲与可选索引缓冲状态转换。
        for slot in 0..pipe.vertex_strides.len() {
            let Some(ref vb) = self.bound_vbs[slot] else {
                self.latch_invalid(format!("draw missing bound vertex buffer at slot {slot}"));
                return false;
            };
            transitions.push((
                TrackedResourceKind::Buffer(vb.buffer_id),
                vb.resource.clone(),
                D3D12_RESOURCE_STATE_VERTEX_AND_CONSTANT_BUFFER,
                vb.is_fixed_state,
            ));
        }
        if indexed {
            let Some(ref ib) = self.bound_ib else {
                self.latch_invalid("draw_indexed requires a bound index buffer");
                return false;
            };
            transitions.push((
                TrackedResourceKind::Buffer(ib.buffer_id),
                ib.resource.clone(),
                D3D12_RESOURCE_STATE_INDEX_BUFFER,
                ib.is_fixed_state,
            ));
        }

        if !self.apply_merged_read_transitions(transitions) {
            return false;
        }

        let Some(ref list) = self.cmd_list else {
            return false;
        };

        // 3. 仅在根签名变更时重绑根签名、共享 `space8` 与 `nagaSamplerHeap[2048]`。
        if self.active_gfx_root_sig != Some(pipe.root_sig.hash) {
            // SAFETY: 命令列表打开，根签名与全局描述符堆均有效。
            unsafe {
                list.SetGraphicsRootSignature(&pipe.root_sig.raw);
                if let Some(p) = pipe.root_sig.space8_table_param {
                    list.SetGraphicsRootDescriptorTable(p, self.space8_gpu_handle);
                }
                if let Some(p) = pipe.root_sig.sampler_heap_param {
                    list.SetGraphicsRootDescriptorTable(p, self.sampler_heap_gpu_handle);
                }
            }
            self.active_gfx_root_sig = Some(pipe.root_sig.hash);
            self.groups_dirty_mask = u8::MAX;
            // D3D12 切换根签名会使先前全部根参数失效，必须强制重传新根签名所需的 32-bit 根常量。
            self.root_constants_dirty = pipe.root_sig.root_constants_param.is_some();
        }

        if self.gfx_pipeline_dirty {
            // SAFETY: PSO 与当前根签名匹配且由 `kept_alive_pipelines` 持有生命周期。
            unsafe {
                list.SetPipelineState(&pipe.pso);
                list.IASetPrimitiveTopology(pipe.topology);
            }
            if !pipe.vertex_strides.is_empty() {
                self.vb_dirty_mask |= ((1u32 << pipe.vertex_strides.len()) - 1) as u16;
            }
            self.gfx_pipeline_dirty = false;
        }

        for (g, group_spec) in pipe.root_sig.groups.iter().enumerate() {
            if (self.groups_dirty_mask & (1u8 << g)) == 0 {
                continue;
            }
            let bg = self.bound_groups[g].as_ref().expect("validated above");
            // SAFETY: 描述符表句柄位于当前已绑定的着色器可见堆内；Root CBV 地址 256B 对齐且在界内。
            unsafe {
                if let (Some(param), Some(gpu_handle)) =
                    (group_spec.table_param, bg.table_gpu_handle)
                {
                    list.SetGraphicsRootDescriptorTable(param, gpu_handle);
                }
                for ((&param, ubo), &dyn_off) in group_spec
                    .dynamic_cbv_params
                    .iter()
                    .zip(bg.dynamic_ubos.iter())
                    .zip(bg.dynamic_offsets.iter())
                {
                    let va = ubo.gpu_va + ubo.base_offset + u64::from(dyn_off);
                    list.SetGraphicsRootConstantBufferView(param, va);
                }
            }
        }
        self.groups_dirty_mask = 0;

        if self.root_constants_dirty
            && let Some(rc_param) = pipe.root_sig.root_constants_param
        {
            let count = pipe.root_sig.root_constants_bytes / 4;
            // SAFETY: `count <= 32` 与根签名声明的 32-bit 根常量槽位严格匹配。
            unsafe {
                list.SetGraphicsRoot32BitConstants(
                    rc_param,
                    count,
                    self.root_constants_shadow.as_ptr().cast(),
                    0,
                );
            }
            self.root_constants_dirty = false;
        }

        for (slot, &stride) in pipe.vertex_strides.iter().enumerate() {
            if (self.vb_dirty_mask & (1u16 << slot)) == 0 {
                continue;
            }
            let vb = self.bound_vbs[slot].as_ref().expect("validated above");
            let view = D3D12_VERTEX_BUFFER_VIEW {
                BufferLocation: vb.gpu_va,
                SizeInBytes: vb.size_bytes,
                StrideInBytes: stride,
            };
            // SAFETY: 顶点缓冲存活且步幅与当前 PSO 输入布局严格匹配。
            unsafe {
                list.IASetVertexBuffers(slot as u32, Some(&[view]));
            }
        }
        self.vb_dirty_mask = 0;

        if indexed && self.ib_dirty {
            let ib = self.bound_ib.as_ref().expect("validated above");
            let (dxgi_fmt, _) = to_dxgi_index_format(ib.format);
            let view = D3D12_INDEX_BUFFER_VIEW {
                BufferLocation: ib.gpu_va,
                SizeInBytes: ib.size_bytes,
                Format: dxgi_fmt,
            };
            // SAFETY: 索引缓冲存活且已转换至 `INDEX_BUFFER` 状态。
            unsafe {
                list.IASetIndexBuffer(Some(&view));
            }
            self.ib_dirty = false;
        }

        true
    }

    pub(crate) fn flush_compute_state(&mut self) -> bool {
        if self.error.is_some() {
            return false;
        }
        if !matches!(self.active_pass, ActivePass::Compute) {
            self.latch_invalid("dispatch requires an active compute pass");
            return false;
        }
        let Some(pipe) = self.bound_cmp_pipeline.clone() else {
            self.latch_invalid("dispatch requires a bound compute pipeline");
            return false;
        };

        let mut transitions: Vec<(
            TrackedResourceKind,
            ID3D12Resource,
            D3D12_RESOURCE_STATES,
            bool,
        )> = Vec::new();
        for (g, group_spec) in pipe.root_sig.groups.iter().enumerate() {
            let Some(ref bg) = self.bound_groups[g] else {
                self.latch_invalid(format!("dispatch missing bound bind group for group {g}"));
                return false;
            };
            if bg.layout_fingerprint != group_spec.layout_fingerprint {
                self.latch_invalid(format!(
                    "compute bind group {g} layout mismatch with active pipeline"
                ));
                return false;
            }
            if bg.dynamic_offsets.len() != bg.dynamic_ubos.len() {
                self.latch_invalid(format!(
                    "compute bind group {g} dynamic_offsets count mismatch"
                ));
                return false;
            }
            for r in &bg.referenced_resources {
                transitions.push((r.kind, r.resource.clone(), r.needed_state, r.is_fixed_state));
            }
            for (ubo, &dyn_off) in bg.dynamic_ubos.iter().zip(bg.dynamic_offsets.iter()) {
                if !dyn_off.is_multiple_of(256) {
                    self.latch_invalid("compute dynamic uniform offset must be 256-byte aligned");
                    return false;
                }
                let end = ubo
                    .base_offset
                    .checked_add(u64::from(dyn_off))
                    .and_then(|v| v.checked_add(ubo.window_size));
                if end.is_none_or(|e| e > ubo.buffer_logical_size) {
                    self.latch_invalid("compute dynamic uniform offset out of bounds");
                    return false;
                }
                transitions.push((
                    TrackedResourceKind::Buffer(ubo.buffer_id),
                    ubo.resource.clone(),
                    D3D12_RESOURCE_STATE_VERTEX_AND_CONSTANT_BUFFER,
                    ubo.is_fixed_state,
                ));
            }
        }
        if !self.apply_merged_read_transitions(transitions) {
            return false;
        }

        let Some(ref list) = self.cmd_list else {
            return false;
        };
        if self.active_cmp_root_sig != Some(pipe.root_sig.hash) {
            // SAFETY: 计算根签名与全局描述符堆均有效。
            unsafe {
                list.SetComputeRootSignature(&pipe.root_sig.raw);
                if let Some(p) = pipe.root_sig.space8_table_param {
                    list.SetComputeRootDescriptorTable(p, self.space8_gpu_handle);
                }
                if let Some(p) = pipe.root_sig.sampler_heap_param {
                    list.SetComputeRootDescriptorTable(p, self.sampler_heap_gpu_handle);
                }
            }
            self.active_cmp_root_sig = Some(pipe.root_sig.hash);
            self.groups_dirty_mask = u8::MAX;
            // D3D12 切换计算根签名会使先前全部根参数失效，必须强制重传 32-bit 根常量。
            self.root_constants_dirty = pipe.root_sig.root_constants_param.is_some();
        }
        if self.cmp_pipeline_dirty {
            // SAFETY: 计算 PSO 有效。
            unsafe {
                list.SetPipelineState(&pipe.pso);
            }
            self.cmp_pipeline_dirty = false;
        }
        for (g, group_spec) in pipe.root_sig.groups.iter().enumerate() {
            if (self.groups_dirty_mask & (1u8 << g)) == 0 {
                continue;
            }
            let bg = self.bound_groups[g].as_ref().expect("validated above");
            // SAFETY: 绑定计算根参数。
            unsafe {
                if let (Some(param), Some(gpu_handle)) =
                    (group_spec.table_param, bg.table_gpu_handle)
                {
                    list.SetComputeRootDescriptorTable(param, gpu_handle);
                }
                for ((&param, ubo), &dyn_off) in group_spec
                    .dynamic_cbv_params
                    .iter()
                    .zip(bg.dynamic_ubos.iter())
                    .zip(bg.dynamic_offsets.iter())
                {
                    let va = ubo.gpu_va + ubo.base_offset + u64::from(dyn_off);
                    list.SetComputeRootConstantBufferView(param, va);
                }
            }
        }
        self.groups_dirty_mask = 0;

        if self.root_constants_dirty
            && let Some(rc_param) = pipe.root_sig.root_constants_param
        {
            let count = pipe.root_sig.root_constants_bytes / 4;
            // SAFETY: `count <= 32` 与计算根签名声明的 32-bit 根常量槽位严格匹配。
            unsafe {
                list.SetComputeRoot32BitConstants(
                    rc_param,
                    count,
                    self.root_constants_shadow.as_ptr().cast(),
                    0,
                );
            }
            self.root_constants_dirty = false;
        }
        true
    }

    /// 合并同一资源在本次绘制/派发中的全部只读需求状态（如同一 DEFAULT 缓冲同时充当 VB/CBV/SRV 时取按位或）；
    /// 若同一资源同时出现 `UNORDERED_ACCESS` 与任意其他只读/写状态则直接判定读写冲突并中止本次绘制/派发。
    fn apply_merged_read_transitions(
        &mut self,
        transitions: Vec<(
            TrackedResourceKind,
            ID3D12Resource,
            D3D12_RESOURCE_STATES,
            bool,
        )>,
    ) -> bool {
        let mut merged: Vec<(
            TrackedResourceKind,
            ID3D12Resource,
            D3D12_RESOURCE_STATES,
            bool,
        )> = Vec::with_capacity(transitions.len());
        for (kind, res, needed, fixed) in transitions {
            if let Some(existing) = merged.iter_mut().find(|(k, _, _, _)| *k == kind) {
                if existing.2 == D3D12_RESOURCE_STATE_UNORDERED_ACCESS
                    || needed == D3D12_RESOURCE_STATE_UNORDERED_ACCESS
                {
                    self.latch_invalid(
                        "read-write hazard: storage buffer bound as UAV and another slot in the same draw/dispatch",
                    );
                    return false;
                }
                existing.2 |= needed;
            } else {
                merged.push((kind, res, needed, fixed));
            }
        }
        for (kind, res, needed, fixed) in merged {
            self.ensure_state(kind, &res, needed, fixed);
        }
        true
    }
}
