//! 保留级联树的增量视口/DPR 依赖索引（[`TreeViewportIndex`]）。
//!
//! 将 `zenui-style` 的两层视口依赖追踪收口为渲染树级 O(1)/O(log B) 增量脏集：
//! - **编译期 `@media` 断点表**：按 [`CompiledSheet::identity_key`] 跨全树去重，汇总为单份
//!   全局 [`EvaluatedViewportMedia`]，稳态拖拽未跨任何断点时 O(log B) 直接跳过全部样式表；
//!   仅当实际跨过断点时，唤醒该表直属节点及后代传播根的子树，并在 `@keyframes` 位于受影响
//!   `@media` 内时标记 `keyframes_media_crossed`；
//! - **运行期动态视口轴追踪**：记录每个元素（含其伪元素）最近一次解析实际读取的
//!   [`ViewportUseFlags`]（`vw`/`vh`/`vmin`/`vmax`/视口回退 `cq*`/`@container (width > 50vw)` 等），
//!   按轴拆分为三个有序集合，仅脏化真正依赖已变化轴的节点。

use std::collections::{BTreeSet, HashMap};

use zenui_style::cascade::{
    CompiledSheet, EvaluatedViewportMedia, FixedFactor, FixedPx, NodeId as CascadeNodeId, SheetRef,
    StyleSet, ViewportUseFlags,
};

use crate::layout::geometry::Viewport;

use super::super::defaults::{intrinsic_components_sheet, preflight_base_sheet};

/// 单次视口变化增量扫描的结果摘要。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(in super::super) struct ViewportChangeOutcome {
    /// 视口逻辑宽或高是否发生变化（不含纯 DPR 变化）。
    #[allow(dead_code)]
    pub(in super::super) size_changed: bool,
    /// 设备像素比是否发生变化。
    #[allow(dead_code)]
    pub(in super::super) dpr_changed: bool,
    /// 是否有包裹 `@keyframes` 的 `@media` 条件在本次视口变化中跨过了断点。
    pub(in super::super) keyframes_media_crossed: bool,
}

struct MediaSheetEntry {
    /// 整张表的 `@media` 断点摘要（用于直属该表的节点与 `@keyframes`/`@property` 判定）。
    eval: EvaluatedViewportMedia,
    /// 自身 `StyleSet` 持有该表的节点集合。
    own_nodes: BTreeSet<CascadeNodeId>,
    /// 该表后代传播规则（及 `@property`/`@layer`）对应的 `@media` 断点摘要。
    desc_eval: Option<EvaluatedViewportMedia>,
    /// 经 `descendant_component_sheets` / `descendant_utility_sheets` 向子树传播该表的祖先根集合。
    desc_roots: BTreeSet<CascadeNodeId>,
}

/// 保留级联树专用的增量视口依赖索引。
pub(super) struct TreeViewportIndex {
    /// 构建本索引时用于求值 `@media` `em`/`rem` 断点的初始根字号。
    initial_root_font_size: FixedPx,
    /// 任意样式表编译引用读取失败或独立幽灵注入未知后代表时置真，视口变化退化为保守全脏。
    conservative_full: bool,
    /// 按 `CompiledSheet::identity_key()` 去重的视口 `@media` 样式表登记表。
    media_sheets: HashMap<u64, MediaSheetEntry>,
    /// 合并全树所有活跃 `media_sheets` 后的全局快速拒绝断点表。
    global_eval: EvaluatedViewportMedia,
    /// `media_sheets` 增删后置脏，下次视口变化前按需重建 `global_eval`。
    global_summary_dirty: bool,
    /// 每节点当前登记的动态 [`ViewportUseFlags`]（按 `CascadeNodeId::index()` 索引）。
    node_dynamic_flags: Vec<ViewportUseFlags>,
    /// 动态读取视口宽度的节点集合。
    dynamic_width_nodes: BTreeSet<CascadeNodeId>,
    /// 动态读取视口高度的节点集合。
    dynamic_height_nodes: BTreeSet<CascadeNodeId>,
    /// 动态读取 DPR 的节点集合。
    dynamic_dpr_nodes: BTreeSet<CascadeNodeId>,
    /// 动态读取容器查询长度单位（`cqw`/`cqh`/`cqi`/`cqb`/`cqmin`/`cqmax`）的节点集合。
    dynamic_container_unit_nodes: BTreeSet<CascadeNodeId>,
    /// 每节点自身登记的 `@media` 样式表身份键（常规无 `@media` 节点为空，零堆分配）。
    node_own_media_keys: Vec<Vec<u64>>,
    /// 每节点作为后代传播根登记的 `@media` 样式表身份键（常规节点为空，零堆分配）。
    node_desc_media_keys: Vec<Vec<u64>>,
}

impl TreeViewportIndex {
    /// 构造空索引。
    pub(super) fn empty() -> Self {
        Self::new(FixedPx::from_px_i32(16), 0)
    }

    /// 按指定初始根字号与初始节点容量构造索引，并一次性检查内置默认表是否含视口 `@media`。
    pub(super) fn new(initial_root_font_size: FixedPx, node_len: usize) -> Self {
        let defaults_have_media = preflight_base_sheet().has_viewport_media_queries()
            || intrinsic_components_sheet().has_viewport_media_queries();
        Self {
            initial_root_font_size,
            conservative_full: defaults_have_media,
            media_sheets: HashMap::new(),
            global_eval: EvaluatedViewportMedia::default(),
            global_summary_dirty: false,
            node_dynamic_flags: vec![ViewportUseFlags::NONE; node_len],
            dynamic_width_nodes: BTreeSet::new(),
            dynamic_height_nodes: BTreeSet::new(),
            dynamic_dpr_nodes: BTreeSet::new(),
            dynamic_container_unit_nodes: BTreeSet::new(),
            node_own_media_keys: vec![Vec::new(); node_len],
            node_desc_media_keys: vec![Vec::new(); node_len],
        }
    }

    /// 扩容节点索引槽位以匹配拓扑增量分配的新 `CascadeNodeId`。
    pub(super) fn ensure_capacity(&mut self, min_len: usize) {
        if self.node_dynamic_flags.len() < min_len {
            self.node_dynamic_flags
                .resize(min_len, ViewportUseFlags::NONE);
            self.node_own_media_keys.resize_with(min_len, Vec::new);
            self.node_desc_media_keys.resize_with(min_len, Vec::new);
        }
    }

    /// 登记节点自身 `StyleSet` 与后代传播表的编译期 `@media` 视口依赖。
    pub(super) fn register_node_sheets(
        &mut self,
        nid: CascadeNodeId,
        style_set: StyleSet,
        own_desc_comps: &[SheetRef],
        own_desc_utils: &[SheetRef],
    ) {
        let idx = nid.index();
        self.ensure_capacity(idx + 1);

        let initial_root_font_size = self.initial_root_font_size;
        let media_sheets = &mut self.media_sheets;
        let summary_dirty = &mut self.global_summary_dirty;
        let own_keys = &mut self.node_own_media_keys[idx];
        own_keys.clear();

        let inspect_res = style_set.try_for_each_compiled_sheet(|sheet: &CompiledSheet, _| {
            if !sheet.has_viewport_media_queries() {
                return;
            }
            let key = sheet.identity_key();
            if own_keys.contains(&key) {
                return;
            }
            own_keys.push(key);
            let entry = media_sheets.entry(key).or_insert_with(|| {
                *summary_dirty = true;
                MediaSheetEntry {
                    eval: sheet.evaluate_viewport_media_deps(initial_root_font_size),
                    own_nodes: BTreeSet::new(),
                    desc_eval: None,
                    desc_roots: BTreeSet::new(),
                }
            });
            entry.own_nodes.insert(nid);
        });
        if inspect_res.is_err() {
            self.conservative_full = true;
        }

        let desc_keys = &mut self.node_desc_media_keys[idx];
        desc_keys.clear();
        for sr in own_desc_comps.iter().chain(own_desc_utils.iter()) {
            match sr.sheet().try_compiled_ref() {
                Ok(Some(sheet)) => {
                    if !sheet.has_descendant_viewport_media_queries()
                        && !sheet.has_viewport_media_queries()
                    {
                        continue;
                    }
                    let key = sheet.identity_key();
                    if desc_keys.contains(&key) {
                        continue;
                    }
                    desc_keys.push(key);
                    let entry = media_sheets.entry(key).or_insert_with(|| {
                        *summary_dirty = true;
                        MediaSheetEntry {
                            eval: sheet.evaluate_viewport_media_deps(initial_root_font_size),
                            own_nodes: BTreeSet::new(),
                            desc_eval: None,
                            desc_roots: BTreeSet::new(),
                        }
                    });
                    if entry.desc_eval.is_none() && sheet.has_descendant_viewport_media_queries() {
                        entry.desc_eval = Some(
                            sheet.evaluate_descendant_viewport_media_deps(initial_root_font_size),
                        );
                        *summary_dirty = true;
                    }
                    entry.desc_roots.insert(nid);
                }
                Ok(None) => {}
                Err(_) => {
                    self.conservative_full = true;
                }
            }
        }
    }

    /// 独立幽灵子树前置注入祖先表时检查是否存在视口 `@media`，必要时退化为保守全脏。
    pub(super) fn note_prepended_ancestor_sheets(&mut self, sheets: &[SheetRef]) {
        for sr in sheets {
            match sr.sheet().try_compiled_ref() {
                Ok(Some(sheet)) => {
                    if sheet.has_descendant_viewport_media_queries()
                        || sheet.has_viewport_media_queries()
                    {
                        self.conservative_full = true;
                        return;
                    }
                }
                Ok(None) => {}
                Err(_) => {
                    self.conservative_full = true;
                    return;
                }
            }
        }
    }

    /// 撤销节点已登记的 `@media` 样式表订阅（供动态 `class` 变更重注册与节点卸载共用）。
    pub(super) fn unregister_node_sheets(&mut self, nid: CascadeNodeId) {
        let idx = nid.index();
        if idx >= self.node_own_media_keys.len() {
            return;
        }
        for key in self.node_own_media_keys[idx].drain(..) {
            if let Some(entry) = self.media_sheets.get_mut(&key) {
                entry.own_nodes.remove(&nid);
                if entry.own_nodes.is_empty() && entry.desc_roots.is_empty() {
                    self.media_sheets.remove(&key);
                    self.global_summary_dirty = true;
                }
            }
        }
        for key in self.node_desc_media_keys[idx].drain(..) {
            if let Some(entry) = self.media_sheets.get_mut(&key) {
                entry.desc_roots.remove(&nid);
                if entry.own_nodes.is_empty() && entry.desc_roots.is_empty() {
                    self.media_sheets.remove(&key);
                    self.global_summary_dirty = true;
                }
            }
        }
    }

    /// 节点从拓扑移除时清理其全部 `@media` 订阅与动态视口轴集合记录。
    pub(super) fn remove_node(&mut self, nid: CascadeNodeId) {
        self.unregister_node_sheets(nid);
        self.record_dynamic_flags(nid, ViewportUseFlags::NONE);
    }

    /// 记录节点最近一次解析的动态视口读取标志（含自身与伪元素），仅在标志变更时更新轴集合。
    pub(super) fn record_dynamic_flags(&mut self, nid: CascadeNodeId, flags: ViewportUseFlags) {
        let idx = nid.index();
        if idx >= self.node_dynamic_flags.len() {
            if flags.is_empty() {
                return;
            }
            self.ensure_capacity(idx + 1);
        }
        let prev = self.node_dynamic_flags[idx];
        if prev == flags {
            return;
        }
        self.node_dynamic_flags[idx] = flags;
        let update_axis = |set: &mut BTreeSet<CascadeNodeId>, axis: ViewportUseFlags| {
            let had = prev.contains(axis);
            let has = flags.contains(axis);
            if had && !has {
                set.remove(&nid);
            } else if !had && has {
                set.insert(nid);
            }
        };
        update_axis(&mut self.dynamic_width_nodes, ViewportUseFlags::WIDTH);
        update_axis(&mut self.dynamic_height_nodes, ViewportUseFlags::HEIGHT);
        update_axis(&mut self.dynamic_dpr_nodes, ViewportUseFlags::DPR);
        update_axis(
            &mut self.dynamic_container_unit_nodes,
            ViewportUseFlags::CONTAINER_UNIT,
        );
    }

    /// 将所有最近一次解析读取过 `cq*` 单位的节点加入脏集（容器测量被清空前调用）。
    pub(super) fn enqueue_container_unit_nodes(&self, dirty: &mut BTreeSet<CascadeNodeId>) {
        dirty.extend(self.dynamic_container_unit_nodes.iter().copied());
    }

    /// 按需合并全树活跃 `@media` 样式表的断点为单份全局 [`EvaluatedViewportMedia`]。
    fn ensure_global_summary(&mut self) {
        if !self.global_summary_dirty {
            return;
        }
        self.global_summary_dirty = false;
        let mut merged = EvaluatedViewportMedia::default();
        let merge_one = |dst: &mut EvaluatedViewportMedia, src: &EvaluatedViewportMedia| {
            dst.width_breakpoints
                .extend_from_slice(&src.width_breakpoints);
            dst.height_breakpoints
                .extend_from_slice(&src.height_breakpoints);
            dst.dpr_breakpoints.extend_from_slice(&src.dpr_breakpoints);
            dst.has_dynamic_width_media |= src.has_dynamic_width_media;
            dst.has_dynamic_height_media |= src.has_dynamic_height_media;
            dst.has_dynamic_dpr_media |= src.has_dynamic_dpr_media;
            dst.has_orientation_media |= src.has_orientation_media;
            dst.has_aspect_ratio_media |= src.has_aspect_ratio_media;
            dst.affects_doc_rules |= src.affects_doc_rules;
            dst.affects_keyframes |= src.affects_keyframes;
        };
        for entry in self.media_sheets.values() {
            merge_one(&mut merged, &entry.eval);
            if let Some(desc) = &entry.desc_eval {
                merge_one(&mut merged, desc);
            }
        }
        sort_dedup_f64(&mut merged.width_breakpoints);
        sort_dedup_f64(&mut merged.height_breakpoints);
        sort_dedup_f64(&mut merged.dpr_breakpoints);
        self.global_eval = merged;
    }

    /// 视口从 `old_vp` 变为 `new_vp` 时，精确收集所有需要重新解析样式的节点集合。
    pub(super) fn collect_dirty_on_viewport_change(
        &mut self,
        old_vp: Viewport,
        new_vp: Viewport,
        mut enqueue_subtree: impl FnMut(CascadeNodeId, &mut BTreeSet<CascadeNodeId>),
        all_live_nodes: impl FnOnce(&mut BTreeSet<CascadeNodeId>),
        dirty: &mut BTreeSet<CascadeNodeId>,
    ) -> ViewportChangeOutcome {
        // 与 `build_cascade_environment_with_theme_vars` 使用完全一致的定点量化，杜绝浮点边界分叉。
        let old_w = FixedPx::from_f64_px(f64::from(old_vp.width())).to_f64_px();
        let new_w = FixedPx::from_f64_px(f64::from(new_vp.width())).to_f64_px();
        let old_h = FixedPx::from_f64_px(f64::from(old_vp.height())).to_f64_px();
        let new_h = FixedPx::from_f64_px(f64::from(new_vp.height())).to_f64_px();
        let old_dpr = FixedFactor::from_f64(f64::from(old_vp.scale())).to_f64();
        let new_dpr = FixedFactor::from_f64(f64::from(new_vp.scale())).to_f64();

        let width_changed = old_w != new_w;
        let height_changed = old_h != new_h;
        let dpr_changed = old_dpr != new_dpr;
        let size_changed = old_vp.width() != new_vp.width() || old_vp.height() != new_vp.height();

        if !width_changed && !height_changed && !dpr_changed {
            return ViewportChangeOutcome {
                size_changed,
                dpr_changed: old_vp.scale() != new_vp.scale(),
                keyframes_media_crossed: false,
            };
        }

        if self.conservative_full {
            all_live_nodes(dirty);
            return ViewportChangeOutcome {
                size_changed,
                dpr_changed,
                keyframes_media_crossed: true,
            };
        }

        // 1. 收集动态视口轴依赖节点（O(D_axis)，典型静态页面 D == 0）。
        if width_changed && !self.dynamic_width_nodes.is_empty() {
            dirty.extend(self.dynamic_width_nodes.iter().copied());
        }
        if height_changed && !self.dynamic_height_nodes.is_empty() {
            dirty.extend(self.dynamic_height_nodes.iter().copied());
        }
        if dpr_changed && !self.dynamic_dpr_nodes.is_empty() {
            dirty.extend(self.dynamic_dpr_nodes.iter().copied());
        }

        // 2. O(log B) 全局 `@media` 断点快速拒绝；未跨过任何断点时零样式表遍历。
        let mut keyframes_media_crossed = false;
        if !self.media_sheets.is_empty() {
            self.ensure_global_summary();
            if self
                .global_eval
                .crossed(old_w, new_w, old_h, new_h, old_dpr, new_dpr)
            {
                for entry in self.media_sheets.values() {
                    let self_crossed = entry
                        .eval
                        .crossed(old_w, new_w, old_h, new_h, old_dpr, new_dpr);
                    if self_crossed {
                        dirty.extend(entry.own_nodes.iter().copied());
                        if entry.eval.affects_keyframes {
                            keyframes_media_crossed = true;
                        }
                        if entry.eval.affects_doc_rules {
                            for &root in &entry.desc_roots {
                                enqueue_subtree(root, dirty);
                            }
                        }
                    }
                    if let Some(desc_eval) = &entry.desc_eval
                        && desc_eval.crossed(old_w, new_w, old_h, new_h, old_dpr, new_dpr)
                    {
                        for &root in &entry.desc_roots {
                            enqueue_subtree(root, dirty);
                        }
                        if desc_eval.affects_keyframes {
                            keyframes_media_crossed = true;
                        }
                    }
                }
            }
        }

        ViewportChangeOutcome {
            size_changed,
            dpr_changed,
            keyframes_media_crossed,
        }
    }
}

fn sort_dedup_f64(values: &mut Vec<f64>) {
    values.retain(|v| v.is_finite());
    values.sort_by(f64::total_cmp);
    values.dedup_by(|a, b| (*a - *b).abs() <= 1e-6);
}

#[cfg(test)]
mod tests {
    use std::sync::OnceLock;

    use super::*;
    use zenui_style::cascade::{
        CapabilityMatrix, Compose, ComposeInput, ElementTree, NodeFacts, Sheet,
    };

    #[test]
    fn container_unit_flag_and_dpr_media_tracking_work_independently_of_size() {
        let mut tree = ElementTree::new();
        let n1 = tree.add_node(None, NodeFacts::new("view")).expect("n1");
        let n2 = tree.add_node(None, NodeFacts::new("view")).expect("n2");

        let mut idx = TreeViewportIndex::new(FixedPx::from_px_i32(16), 4);
        idx.record_dynamic_flags(n1, ViewportUseFlags::CONTAINER_UNIT);
        idx.record_dynamic_flags(
            n2,
            ViewportUseFlags::WIDTH | ViewportUseFlags::CONTAINER_UNIT,
        );

        let mut dirty = BTreeSet::new();
        idx.enqueue_container_unit_nodes(&mut dirty);
        assert_eq!(dirty, BTreeSet::from([n1, n2]));

        // 移除节点与清零标志后必须同步清理容器单位集合。
        idx.remove_node(n1);
        idx.record_dynamic_flags(n2, ViewportUseFlags::WIDTH);
        dirty.clear();
        idx.enqueue_container_unit_nodes(&mut dirty);
        assert!(dirty.is_empty());

        // 纯 DPR 变化跨越 `@media (max-resolution: 1dppx)` 断点时，`size_changed == false` 仍必须标脏节点。
        const DPR_CSS: &str = "@media (max-resolution: 1dppx) { .dpr-driver { width: 200px; } }";
        static DPR_COMPILED: OnceLock<CompiledSheet> = OnceLock::new();
        static DPR_SHEET: Sheet = Sheet::scope_css(&[], DPR_CSS, &DPR_COMPILED);
        let _ = DPR_COMPILED.get_or_init(|| {
            CompiledSheet::parse_css(DPR_CSS, CapabilityMatrix::FULL_CASCADE)
                .expect("full cascade resolution media")
        });
        let mut input = ComposeInput::default();
        input.push_scope(SheetRef::new(&DPR_SHEET));
        let style_set = Compose::run(input).expect("intern style set");
        idx.register_node_sheets(n2, style_set, &[], &[]);
        dirty.clear();
        let vp_1x = Viewport::new(900.0, 600.0, 1.0).expect("1x");
        let vp_2x = Viewport::new(900.0, 600.0, 2.0).expect("2x");
        let outcome =
            idx.collect_dirty_on_viewport_change(vp_1x, vp_2x, |_, _| {}, |_| {}, &mut dirty);
        assert!(!outcome.size_changed && outcome.dpr_changed);
        assert!(
            dirty.contains(&n2),
            "pure DPR breakpoint crossing must dirty subscribed node so retained layout resets container measures"
        );
    }
}
