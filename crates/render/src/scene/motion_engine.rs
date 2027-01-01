//! S06 统一预布局计算值动效引擎（CSS Transitions 1/2 + CSS Animations 1 `@keyframes`）。
//!
//! 严格位于 `Resolve -> Animate -> Layout -> Emit` 的 `Animate` 阶段：
//! - 以 [`MotionKey`] 统一索引普通元素与 `::before`/`::after` 伪元素；
//! - 为每个变化属性维护独立过渡轨道（含延迟、离散行为、`allow-discrete` 与 CSS Transitions 1 反向缩短因子）；
//! - 缓存每个活动 `@keyframes` 的 [`CompiledKeyframeTimeline`]，逐帧纯定点/Oklab 求值并按
//!   `base < @keyframes < transitions` 层序合成；
//! - 支持事务性 [`MotionEngine::checkpoint`] / [`MotionEngine::restore`]，确保悬停布局两遍收敛仅提交终遍状态。

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;
#[cfg(feature = "motion")]
use std::sync::OnceLock;

use zenui_presentation::NodeId;
use zenui_style::cascade::animate::{
    AnimCategoryFlags, AnimatableProp, CompiledKeyframeTimeline, all_animatable_standard_props,
    anim_category, apply_inherited_animation_deltas, can_interpolate_continuously,
    copy_property_value, evaluate_keyframe_timeline_layer, interpolate_property_into,
    property_differs, resync_animated_border_widths, resync_animated_current_color,
};
use zenui_style::cascade::motion_ir::{
    AnimationDirectionVal, AnimationIterationCountVal, AnimationPlayStateVal, EasingFunction,
    MotionStyle, ResolvedAnimationLayer, TransitionBehaviorVal,
};
use zenui_style::cascade::{
    ComputedStyle, DisplayVal, Environment, KeyframesDef, StandardProperty, ViewportUseFlags,
    WrittenProperties,
};

use super::pseudo::PseudoSlot;

/// 动效轨道的稳定身份键：覆盖源元素与生成盒伪元素。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum MotionKey {
    Element(NodeId),
    Pseudo(NodeId, PseudoSlot),
}

/// 单个属性的独立过渡轨道（遵循 CSS Transitions Level 1 & 2）。
#[derive(Clone, Debug)]
struct PropertyTransitionTrack {
    prop: AnimatableProp,
    from_style: Arc<ComputedStyle>,
    to_style: Arc<ComputedStyle>,
    /// CSS Transitions 1 反向缩短算法使用的基准起点值。
    reversing_adjusted_start: Arc<ComputedStyle>,
    /// CSS Transitions 1 反向缩短因子（`0.0..=1.0`）。
    reversing_shortening_factor: f64,
    start_ms: f64,
    delay_ms: f64,
    duration_ms: f64,
    easing: EasingFunction,
    allow_discrete: bool,
}

impl PropertyTransitionTrack {
    fn end_ms(&self) -> f64 {
        self.start_ms + self.delay_ms + self.duration_ms
    }

    fn is_running(&self, now_ms: f64) -> bool {
        self.duration_ms + self.delay_ms > 0.0 && now_ms < self.end_ms()
    }

    fn eased_progress(&self, now_ms: f64) -> (f64, bool) {
        let elapsed = now_ms - self.start_ms;
        if elapsed < self.delay_ms {
            return (0.0, true);
        }
        if self.duration_ms <= 0.0 || elapsed >= self.delay_ms + self.duration_ms {
            return (1.0, false);
        }
        let raw_p = ((elapsed - self.delay_ms) / self.duration_ms).clamp(0.0, 1.0);
        (self.easing.sample(raw_p, false), false)
    }

    fn sample_into(&self, now_ms: f64, dst: &mut ComputedStyle) {
        let elapsed = now_ms - self.start_ms;
        if elapsed < self.delay_ms {
            copy_property_value(&self.from_style, self.prop, dst);
            if let AnimatableProp::Standard(sp) = self.prop {
                dst.clear_current_color_expr(sp);
            }
            return;
        }
        if self.duration_ms <= 0.0 || elapsed >= self.delay_ms + self.duration_ms {
            copy_property_value(&self.to_style, self.prop, dst);
            return;
        }
        let (eased, _) = self.eased_progress(now_ms);
        interpolate_property_into(
            &self.from_style,
            &self.to_style,
            self.prop,
            eased,
            self.allow_discrete,
            dst,
        );
        if let AnimatableProp::Standard(sp) = self.prop {
            dst.clear_current_color_expr(sp);
        }
    }
}

/// 单个正在运行的 `@keyframes` 图层实例。
#[derive(Clone, Debug)]
struct ActiveKeyframeInstance {
    name: Arc<str>,
    layer_idx: usize,
    start_ms: f64,
    /// `animation-play-state: paused` 时冻结的累计已流逝毫秒数。
    paused_elapsed_ms: Option<f64>,
    /// 缓存预编译时间线及其对应的 `base_style`、关键帧值定义与环境快照（无裸指针 ABA）。
    cached_base: Arc<ComputedStyle>,
    cached_kf: KeyframesDef,
    cached_env: Environment,
    cached_timeline: Arc<CompiledKeyframeTimeline>,
    /// 编译期识别的纯线性 `±360°` 单轴旋转参数 `(start_deg_at_0, delta_deg)`。
    cached_linear_spin: Option<(f32, f32)>,
}

/// 按属性升序存放的紧凑过渡轨道表（单元素活跃过渡通常 0–4 条，零 BTree 节点堆分配与单态化开销）。
#[derive(Clone, Debug, Default)]
struct TransitionTrackMap(Vec<(AnimatableProp, PropertyTransitionTrack)>);

impl TransitionTrackMap {
    fn new() -> Self {
        Self(Vec::new())
    }

    fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    fn clear(&mut self) {
        self.0.clear();
    }

    fn get(&self, prop: &AnimatableProp) -> Option<&PropertyTransitionTrack> {
        let idx = self.0.binary_search_by_key(prop, |&(k, _)| k).ok()?;
        Some(&self.0[idx].1)
    }

    fn insert(&mut self, prop: AnimatableProp, track: PropertyTransitionTrack) {
        match self.0.binary_search_by_key(&prop, |&(k, _)| k) {
            Ok(idx) => self.0[idx].1 = track,
            Err(idx) => self.0.insert(idx, (prop, track)),
        }
    }

    fn remove(&mut self, prop: &AnimatableProp) {
        if let Ok(idx) = self.0.binary_search_by_key(prop, |&(k, _)| k) {
            self.0.remove(idx);
        }
    }

    fn retain(&mut self, mut f: impl FnMut(&AnimatableProp, &mut PropertyTransitionTrack) -> bool) {
        self.0.retain_mut(|(k, v)| f(k, v));
    }

    fn keys(&self) -> impl Iterator<Item = &AnimatableProp> {
        self.0.iter().map(|(k, _)| k)
    }

    fn values(&self) -> impl Iterator<Item = &PropertyTransitionTrack> {
        self.0.iter().map(|(_, v)| v)
    }
}

/// 单个元素或伪元素的完整动效状态。
#[derive(Clone, Debug)]
struct NodeMotionState {
    last_target: Arc<ComputedStyle>,
    last_animated: Arc<ComputedStyle>,
    last_display_none: bool,
    transitions: TransitionTrackMap,
    animations: Vec<ActiveKeyframeInstance>,
}

/// 事务性检查点（供悬停两遍收敛在试探遍失败后无损回滚）。
#[derive(Clone)]
pub(super) struct MotionEngineCheckpoint {
    nodes: HashMap<MotionKey, NodeMotionState>,
    last_seen: HashMap<MotionKey, Arc<ComputedStyle>>,
    active_keys: HashSet<MotionKey>,
    seen_build: bool,
}

/// 单节点本帧动效求值结果。
#[derive(Clone, Debug)]
pub(super) struct NodeMotionOutcome {
    /// 本帧最终生效的计算样式（无活动动画时零克隆共享 `target` 的 `Arc`）。
    pub(super) animated: Arc<ComputedStyle>,
    /// 本帧实际触及的动画属性域（`PAINT`/`TEXT`/`LAYOUT`/`AFFECTS_FIXED_CB` 等）。
    pub(super) categories: AnimCategoryFlags,
    /// 是否仍有运行中的有限过渡或有限 `@keyframes`（决定 Presence 进出场完成时机）。
    pub(super) has_running_finite: bool,
    /// 是否仍有运行中的无限循环 `@keyframes`（调度下一帧但不阻塞 Presence 卸载）。
    pub(super) has_running_infinite: bool,
    /// 有限动效的最大结束时间戳（毫秒），供计算 `frame_delay`。
    pub(super) finite_deadline_ms: Option<f64>,
    /// 本节点是否满足硬件合成器线性无限旋转离载时间线前提。
    pub(super) compositor_spin: Option<super::compositor::CompositorSpinFact>,
    /// 是否存在无法交由硬件合成器离载的运行中无限关键帧动画。
    pub(super) has_unoffloadable_infinite: bool,
}

/// 单节点求值输入。
pub(super) struct NodeMotionInput<'a> {
    pub(super) key: MotionKey,
    pub(super) target: &'a Arc<ComputedStyle>,
    /// 仅当节点新入场且声明了 `@starting-style` 或 `[data-starting-style]` 时提供原子起点样式。
    pub(super) starting_before: Option<&'a Arc<ComputedStyle>>,
    /// 父节点 `(target, animated)` 对，用于自顶向下传播继承属性动画增量。
    pub(super) parent_delta: Option<(&'a ComputedStyle, &'a ComputedStyle)>,
    /// 本节点显式声明的标准物理属性掩码（避免父级继承动画覆写子级显式声明）。
    pub(super) written_explicit: WrittenProperties,
    /// 当前节点作用域内按层序解析生效的 `@keyframes` 定义表。
    pub(super) keyframes: &'a BTreeMap<String, KeyframesDef>,
    pub(super) env: &'a Environment,
    pub(super) now_ms: f64,
    pub(super) animations_enabled: bool,
}

/// 统一预布局计算值动效引擎。
#[derive(Default)]
pub(super) struct MotionEngine {
    nodes: HashMap<MotionKey, NodeMotionState>,
    /// 轻量记录所有最近出现节点的 `Arc<ComputedStyle>`（零深拷贝），支持后置声明过渡（如 `:hover` 或 `[data-ending-style]` 才声明 `transition`）与 `display: none` 切出判定。
    last_seen: HashMap<MotionKey, Arc<ComputedStyle>>,
    /// 当前仍有活动过渡/关键帧或 `last_animated != last_target` 的活跃节点集合（供 O(K) 增量动效遍直接遍历）。
    active_keys: HashSet<MotionKey>,
    touched: HashSet<MotionKey>,
    seen_build: bool,
}

impl MotionEngine {
    pub(super) fn new() -> Self {
        Self::default()
    }

    pub(super) fn checkpoint(&self) -> MotionEngineCheckpoint {
        MotionEngineCheckpoint {
            nodes: self.nodes.clone(),
            last_seen: self.last_seen.clone(),
            active_keys: self.active_keys.clone(),
            seen_build: self.seen_build,
        }
    }

    pub(super) fn restore(&mut self, cp: MotionEngineCheckpoint) {
        self.nodes = cp.nodes;
        self.last_seen = cp.last_seen;
        self.active_keys = cp.active_keys;
        self.touched.clear();
        self.seen_build = cp.seen_build;
    }

    pub(super) fn clear_all(&mut self) {
        self.nodes.clear();
        self.last_seen.clear();
        self.active_keys.clear();
        self.touched.clear();
        self.seen_build = false;
    }

    pub(super) const fn has_seen_build(&self) -> bool {
        self.seen_build
    }

    pub(super) fn active_keys(&self) -> &HashSet<MotionKey> {
        &self.active_keys
    }

    /// 只读判定节点在本帧是否可以安全走 O(K) 纯绘制/叶变换增量动效路径（无布局/文本/继承/`display` 动画）。
    ///
    /// 对严格叶节点（`!has_children`），纯 2D 变换（`transform`/`translate`/`scale`/`rotate`）
    /// 与持续运行中的纯绘制/纯变换 `@keyframes`（如 `<icon class="animate-spin">`）同样安全，
    /// 因为无后代节点可受 `position: fixed` 包含块变化影响。
    pub(super) fn is_paint_only_incremental_safe(
        &self,
        key: MotionKey,
        target: &Arc<ComputedStyle>,
        has_children: bool,
        env: &Environment,
        animations_enabled: bool,
    ) -> bool {
        if target.layout.display == DisplayVal::None {
            return false;
        }
        let motion_opt = target.effects.as_deref().and_then(|e| e.motion.as_deref());
        let has_anim_decl = motion_opt.is_some_and(MotionStyle::has_any_animation);
        let is_prop_safe = |prop: AnimatableProp| -> bool {
            let cat = anim_category(prop);
            if cat.contains(AnimCategoryFlags::LAYOUT)
                || cat.contains(AnimCategoryFlags::TEXT)
                || cat.contains(AnimCategoryFlags::DISCRETE)
            {
                return false;
            }
            if cat.contains(AnimCategoryFlags::AFFECTS_FIXED_CB) {
                let is_leaf_transform = !has_children
                    && matches!(
                        prop,
                        AnimatableProp::Standard(
                            StandardProperty::Transform
                                | StandardProperty::Translate
                                | StandardProperty::Scale
                                | StandardProperty::Rotate
                        )
                    );
                if !is_leaf_transform {
                    return false;
                }
            }
            if matches!(prop, AnimatableProp::Standard(StandardProperty::Display)) {
                return false;
            }
            if has_children && matches!(prop, AnimatableProp::Standard(sp) if sp.is_inherited()) {
                return false;
            }
            if has_children && matches!(prop, AnimatableProp::Custom(_)) {
                return false;
            }
            true
        };
        if let Some(state) = self.nodes.get(&key) {
            if state.last_display_none {
                return false;
            }
            if has_anim_decl || !state.animations.is_empty() {
                // 仅放行已在运行、目标样式未变且全部关键帧属性均属于安全纯绘制/叶变换集合的叶节点动画。
                if has_children
                    || !animations_enabled
                    || state.last_target != *target
                    || state.animations.is_empty()
                    || !has_anim_decl
                {
                    return false;
                }
                for inst in &state.animations {
                    if !inst.cached_timeline.animated_custom.is_empty()
                        || env_affects_keyframe_timeline(
                            &inst.cached_env,
                            env,
                            inst.cached_timeline.viewport_used,
                        )
                        || !all_animatable_standard_props()
                            .iter()
                            .copied()
                            .filter(|&sp| inst.cached_timeline.animated_standard.contains(sp))
                            .all(|sp| is_prop_safe(AnimatableProp::Standard(sp)))
                    {
                        return false;
                    }
                }
            }
            if !state.transitions.keys().all(|&p| is_prop_safe(p)) {
                return false;
            }
            if animations_enabled
                && state.last_target != *target
                && motion_opt.is_some_and(MotionStyle::has_any_transition)
            {
                for prop in collect_diff_props(&state.last_animated, target) {
                    if !is_prop_safe(prop) {
                        return false;
                    }
                }
            }
            return true;
        }
        if has_anim_decl {
            return false;
        }
        let has_trans = motion_opt.is_some_and(MotionStyle::has_any_transition);
        if !has_trans {
            return true;
        }
        if !animations_enabled {
            return true;
        }
        let Some(prev) = self.last_seen.get(&key) else {
            return false;
        };
        if prev.layout.display == DisplayVal::None {
            return false;
        }
        if prev != target {
            for prop in collect_diff_props(prev, target) {
                if !is_prop_safe(prop) {
                    return false;
                }
            }
        }
        true
    }

    pub(super) fn begin_frame(&mut self) {
        self.touched.clear();
    }

    pub(super) fn finish_frame(&mut self, keep_keys: &HashSet<MotionKey>) {
        self.nodes
            .retain(|k, _| self.touched.contains(k) || keep_keys.contains(k));
        self.last_seen
            .retain(|k, _| self.touched.contains(k) || keep_keys.contains(k));
        self.active_keys.retain(|k| {
            self.nodes.contains_key(k) && (self.touched.contains(k) || keep_keys.contains(k))
        });
        self.touched.clear();
        self.seen_build = true;
    }

    /// 增量动效遍结束：无拓扑卸载发生，仅清空本帧 `touched`，避免 O(N) 扫描 `last_seen`。
    pub(super) fn finish_frame_incremental(&mut self) {
        self.touched.clear();
        self.seen_build = true;
    }

    /// 查询节点是否首次出现在当前动效表中，或上一帧曾处于 `display: none`（满足 CSS `@starting-style` 触发条件）。
    pub(super) fn is_newly_styleable(&self, key: MotionKey, target_display: DisplayVal) -> bool {
        if target_display == DisplayVal::None {
            return false;
        }
        if let Some(state) = self.nodes.get(&key) {
            return state.last_display_none;
        }
        match self.last_seen.get(&key) {
            None => true,
            Some(prev) => prev.layout.display == DisplayVal::None,
        }
    }

    /// 检查动效表是否已记录过该节点（供纯旧通道快速跳过判断使用）。
    pub(super) fn contains_key(&self, key: MotionKey) -> bool {
        self.nodes.contains_key(&key)
    }

    /// 查询节点最近一帧的生效计算样式（供 Presence 退出启动与中途平滑反转使用）。
    pub(super) fn last_animated(&self, key: MotionKey) -> Option<&Arc<ComputedStyle>> {
        self.nodes
            .get(&key)
            .map(|s| &s.last_animated)
            .or_else(|| self.last_seen.get(&key))
    }

    /// 显式移除某个已彻底卸载节点的轨道。
    pub(super) fn remove_node(&mut self, key: MotionKey) {
        self.nodes.remove(&key);
        self.last_seen.remove(&key);
        self.active_keys.remove(&key);
    }

    /// 仅干跑判定从 `from_style` 切换到 `exit_target` 是否会启动至少一条有限退出过渡或有限 `@keyframes`
    /// （无限循环动画绝不计入有限退出等待）。
    pub(super) fn dry_run_has_finite_exit(
        &self,
        from_style: &ComputedStyle,
        exit_target: &ComputedStyle,
        keyframes: &BTreeMap<String, KeyframesDef>,
    ) -> bool {
        let Some(motion) = exit_target
            .effects
            .as_deref()
            .and_then(|e| e.motion.as_deref())
        else {
            return false;
        };
        let dir = exit_target.props.direction;
        if motion.has_any_transition() {
            for prop in collect_diff_props(from_style, exit_target) {
                if let Some(layer) = lookup_transition_layer(motion, prop, dir)
                    && f64::from(layer.duration_ms.max(0)) + f64::from(layer.delay_ms) > 0.0
                {
                    let allow_discrete = layer.behavior == TransitionBehaviorVal::AllowDiscrete;
                    if allow_discrete || can_interpolate_continuously(from_style, exit_target, prop)
                    {
                        return true;
                    }
                }
            }
        }
        if motion.has_any_animation() {
            for layer in motion.resolved_animations() {
                if let AnimationIterationCountVal::Finite(n) = layer.iteration_count {
                    let count = n.to_f64();
                    if count > 0.0
                        && f64::from(layer.duration_ms.max(0)) * count + f64::from(layer.delay_ms)
                            > 0.0
                        && lookup_keyframe_with_builtins(&layer.name, keyframes).is_some()
                    {
                        return true;
                    }
                }
            }
        }
        false
    }

    /// 评估单个节点本帧的计算值动效（按 `base + inherited deltas -> @keyframes -> transitions` 合成）。
    pub(super) fn evaluate_node(&mut self, input: NodeMotionInput<'_>) -> NodeMotionOutcome {
        let key = input.key;
        self.touched.insert(key);

        let target = input.target;
        let target_display_none = target.layout.display == DisplayVal::None;
        let motion_opt = target.effects.as_deref().and_then(|e| e.motion.as_deref());

        // 1. 先计算带父级继承动画增量的基准样式。
        let mut inherited_cats = AnimCategoryFlags::NONE;
        let mut working_base: Option<ComputedStyle> = None;
        if let Some((p_target, p_anim)) = input.parent_delta
            && p_target != p_anim
        {
            let mut base = (**target).clone();
            let cats = apply_inherited_animation_deltas(
                p_target,
                p_anim,
                input.written_explicit,
                &mut base,
                input.env,
            );
            if !cats.is_empty() {
                inherited_cats = cats;
                working_base = Some(base);
            }
        }

        // 2. 快速路径：节点历史上无轨道且当前既无过渡/动画声明也无 `@starting-style` 起点。
        let has_motion_decl =
            motion_opt.is_some_and(|m| m.has_any_transition() || m.has_any_animation());
        if !self.nodes.contains_key(&key)
            && !has_motion_decl
            && input.starting_before.is_none()
            && !target_display_none
        {
            let animated = working_base.map_or_else(
                || Arc::clone(target),
                |mut base| {
                    if base.text.color != target.text.color {
                        resync_animated_current_color(
                            &mut base,
                            input.env,
                            WrittenProperties::EMPTY,
                        );
                    }
                    Arc::new(base)
                },
            );
            self.last_seen.insert(key, Arc::clone(&animated));
            if animated != *target {
                self.active_keys.insert(key);
            } else {
                self.active_keys.remove(&key);
            }
            return NodeMotionOutcome {
                animated,
                categories: inherited_cats,
                has_running_finite: false,
                has_running_infinite: false,
                finite_deadline_ms: None,
                compositor_spin: None,
                has_unoffloadable_infinite: false,
            };
        }

        // 3. 系统关闭动效（`reduced_motion`）：
        //    跳过过渡与无限循环，并将有限 `@keyframes` 直接定格到终态（`is_animating == false`）。
        if !input.animations_enabled {
            let mut out = working_base.unwrap_or_else(|| (**target).clone());
            let mut snapped_cats = inherited_cats;
            let mut snapped_written = WrittenProperties::EMPTY;
            if !target_display_none
                && let Some(motion) = motion_opt
                && motion.has_any_animation()
            {
                for layer in motion.resolved_animations() {
                    if let AnimationIterationCountVal::Finite(count) = layer.iteration_count {
                        let Some(kf) = lookup_keyframe_with_builtins(&layer.name, input.keyframes)
                        else {
                            continue;
                        };
                        let timeline = CompiledKeyframeTimeline::compile(kf, target, input.env);
                        let end_elapsed = f64::from(layer.delay_ms)
                            + f64::from(layer.duration_ms.max(0)) * count.to_f64().max(0.0)
                            + 1.0;
                        let res = evaluate_keyframe_timeline_layer(
                            &timeline,
                            target,
                            &layer,
                            end_elapsed,
                            &mut out,
                        );
                        if res.applied {
                            snapped_cats = snapped_cats.union(res.affected_categories);
                            snapped_written = snapped_written.union(res.written);
                        }
                    }
                }
            }
            if !snapped_cats.is_empty() {
                if snapped_written.contains(StandardProperty::Color)
                    || out.text.color != target.text.color
                {
                    resync_animated_current_color(&mut out, input.env, snapped_written);
                }
                resync_animated_border_widths(&mut out, target, snapped_written);
            }
            let animated = if snapped_cats.is_empty() {
                Arc::clone(target)
            } else {
                Arc::new(out)
            };
            self.last_seen.insert(key, Arc::clone(&animated));
            if animated != *target {
                self.active_keys.insert(key);
            } else {
                self.active_keys.remove(&key);
            }
            self.nodes.insert(
                key,
                NodeMotionState {
                    last_target: Arc::clone(target),
                    last_animated: Arc::clone(&animated),
                    last_display_none: animated.layout.display == DisplayVal::None,
                    transitions: TransitionTrackMap::new(),
                    animations: Vec::new(),
                },
            );
            return NodeMotionOutcome {
                animated,
                categories: snapped_cats,
                has_running_finite: false,
                has_running_infinite: false,
                finite_deadline_ms: None,
                compositor_spin: None,
                has_unoffloadable_infinite: false,
            };
        }

        // 4. 取或建本节点状态，同步过渡轨道与关键帧实例。
        let now_ms = input.now_ms;
        let dir = target.props.direction;
        let state = match self.nodes.get_mut(&key) {
            Some(existing) => {
                // 节点刚从 `display: none` 恢复呈现：有 `@starting-style` 时按原子入场对待；
                // 无 `@starting-style` 时按 CSS Transitions 1/2 清除旧不可见态，不从 `display: none` 伪造过渡，
                // 并重置 `@keyframes` 实例以便按 CSS Animations 1 从头启动。
                if existing.last_display_none && !target_display_none {
                    let reset_ref = input.starting_before.unwrap_or(target);
                    existing.last_target = Arc::clone(reset_ref);
                    existing.last_animated = Arc::clone(reset_ref);
                    existing.transitions.clear();
                    existing.animations.clear();
                }
                existing
            }
            None => {
                let prev_seen = self.last_seen.get(&key);
                let prev_was_display_none =
                    prev_seen.is_some_and(|s| s.layout.display == DisplayVal::None);
                let initial_ref = match (input.starting_before, prev_seen) {
                    (Some(before), None) => before,
                    (Some(before), Some(_)) if prev_was_display_none => before,
                    (None, Some(_)) if prev_was_display_none => target,
                    (_, Some(prev)) => prev,
                    (None, None) => target,
                };
                self.nodes.insert(
                    key,
                    NodeMotionState {
                        last_target: Arc::clone(initial_ref),
                        last_animated: Arc::clone(initial_ref),
                        last_display_none: prev_was_display_none,
                        transitions: TransitionTrackMap::new(),
                        animations: Vec::new(),
                    },
                );
                self.nodes.get_mut(&key).expect("just inserted")
            }
        };

        // 4a. 检测目标计算样式变化，按 CSS Transitions 1 & 2 启动/反转/更新逐属性过渡轨道。
        if state.last_target != *target {
            let prev_target = Arc::clone(&state.last_target);
            // 先在 `now_ms` 采样当前正在运行中的过渡快照，作为中途改目标的真实起点。
            let mut current_snapshot = (*prev_target).clone();
            let mut sampled_written = WrittenProperties::EMPTY;
            for track in state.transitions.values() {
                if track.is_running(now_ms) {
                    track.sample_into(now_ms, &mut current_snapshot);
                    if let AnimatableProp::Standard(sp) = track.prop {
                        sampled_written.insert(sp);
                    }
                }
            }
            if !sampled_written.is_empty() {
                if current_snapshot.text.color != prev_target.text.color {
                    resync_animated_current_color(
                        &mut current_snapshot,
                        input.env,
                        sampled_written,
                    );
                }
                resync_animated_border_widths(&mut current_snapshot, &prev_target, sampled_written);
            }
            let current_snapshot = Arc::new(current_snapshot);

            // CSS Transitions 1：对目标值未变的运行中过渡，仅当 `transition-property` 不再包含该属性时才取消；
            // 仅修改 `transition-duration` / `transition-delay` / `transition-timing-function` 不影响已在运行的过渡。
            state.transitions.retain(|&prop, old| {
                if !old.is_running(now_ms) {
                    return false;
                }
                if !property_differs(&old.to_style, target, prop) {
                    return motion_opt.is_none_or(|m| matches_transition_property(m, prop, dir));
                }
                true
            });

            if let Some(motion) = motion_opt
                && motion.has_any_transition()
            {
                let mut diff_props = collect_diff_props(&prev_target, target);
                for &running_prop in state.transitions.keys() {
                    if !diff_props.contains(&running_prop)
                        && property_differs(&current_snapshot, target, running_prop)
                    {
                        diff_props.push(running_prop);
                    }
                }
                for prop in diff_props {
                    // 若目标值未变且存在运行中轨道，保留原轨道继续推进（不受 duration/delay 变更影响）。
                    if let Some(old) = state.transitions.get(&prop)
                        && old.is_running(now_ms)
                        && !property_differs(&old.to_style, target, prop)
                    {
                        continue;
                    }
                    // 若当前采样值已等于新目标（例如在正 `transition-delay` 期间退回原值），
                    // 按 CSS Transitions 1 取消旧轨道且绝不启动零变化的幽灵过渡。
                    if !property_differs(&current_snapshot, target, prop) {
                        state.transitions.remove(&prop);
                        continue;
                    }
                    let Some(layer) = lookup_transition_layer(motion, prop, dir) else {
                        state.transitions.remove(&prop);
                        continue;
                    };
                    let combined = f64::from(layer.duration_ms.max(0)) + f64::from(layer.delay_ms);
                    if combined <= 0.0 {
                        state.transitions.remove(&prop);
                        continue;
                    }
                    let allow_discrete = layer.behavior == TransitionBehaviorVal::AllowDiscrete;
                    if !allow_discrete
                        && !can_interpolate_continuously(&current_snapshot, target, prop)
                    {
                        state.transitions.remove(&prop);
                        continue;
                    }
                    let mut duration_ms = f64::from(layer.duration_ms.max(0));
                    let mut delay_ms = f64::from(layer.delay_ms);
                    let mut rev_start = Arc::clone(&current_snapshot);
                    let mut rsf = 1.0_f64;

                    if let Some(old) = state.transitions.get(&prop)
                        && old.is_running(now_ms)
                    {
                        // CSS Transitions 1 精确反向缩短因子。
                        if !property_differs(&old.reversing_adjusted_start, target, prop) {
                            let (y, _) = old.eased_progress(now_ms);
                            rsf = (y * old.reversing_shortening_factor
                                + (1.0 - old.reversing_shortening_factor))
                                .abs()
                                .clamp(0.0, 1.0);
                            duration_ms *= rsf;
                            if delay_ms < 0.0 {
                                delay_ms *= rsf;
                            }
                            rev_start = Arc::clone(&old.to_style);
                        }
                    }

                    state.transitions.insert(
                        prop,
                        PropertyTransitionTrack {
                            prop,
                            from_style: Arc::clone(&current_snapshot),
                            to_style: Arc::clone(target),
                            reversing_adjusted_start: rev_start,
                            reversing_shortening_factor: rsf,
                            start_ms: now_ms,
                            delay_ms,
                            duration_ms,
                            easing: layer.easing,
                            allow_discrete,
                        },
                    );
                }
            } else {
                // 没有可启动的新过渡时，清理所有目标值已变化的旧轨道（保留目标未变且 `transition-property` 仍匹配的轨道）。
                state
                    .transitions
                    .retain(|&prop, old| !property_differs(&old.to_style, target, prop));
            }
            state.last_target = Arc::clone(target);
        }

        // 清理已过期的过渡轨道。
        state.transitions.retain(|_, tr| tr.is_running(now_ms));

        // 若目标为 `display: none` 且不存在维持非 `none` 盒的活跃 `allow-discrete` `Display` 过渡，
        // 按 CSS Transitions 1 & CSS Animations 1 立即终止本节点全部过渡与关键帧动画，不空转调度帧。
        let kept_visible_by_display_transition = target_display_none
            && state
                .transitions
                .get(&AnimatableProp::Standard(StandardProperty::Display))
                .is_some_and(|tr| {
                    let mut probe = (**target).clone();
                    tr.sample_into(now_ms, &mut probe);
                    probe.layout.display != DisplayVal::None
                });
        if target_display_none && !kept_visible_by_display_transition {
            state.transitions.clear();
            state.animations.clear();
            state.last_display_none = true;
            state.last_animated = Arc::clone(target);
            self.last_seen.insert(key, Arc::clone(target));
            self.active_keys.remove(&key);
            return NodeMotionOutcome {
                animated: Arc::clone(target),
                categories: AnimCategoryFlags::NONE,
                has_running_finite: false,
                has_running_infinite: false,
                finite_deadline_ms: None,
                compositor_spin: None,
                has_unoffloadable_infinite: false,
            };
        }

        // 4b. 同步 `@keyframes` 动画实例列表（按 `(name, layer_idx)` 保持运行连续性，支持 pause/resume）。
        let desired_anims = motion_opt
            .filter(|m| m.has_any_animation())
            .map(MotionStyle::resolved_animations)
            .unwrap_or_default();

        let mut next_anims = Vec::with_capacity(desired_anims.len());
        let mut active_anim_layers: Vec<(ResolvedAnimationLayer, usize)> =
            Vec::with_capacity(desired_anims.len());
        for (layer_idx, layer) in desired_anims.into_iter().enumerate() {
            let Some(kf) = lookup_keyframe_with_builtins(&layer.name, input.keyframes) else {
                continue;
            };
            let prev = state
                .animations
                .iter()
                .find(|inst| inst.name == layer.name && inst.layer_idx == layer_idx);
            let mut inst = match prev {
                Some(existing) => {
                    let mut cloned = existing.clone();
                    if cloned.cached_base != *target
                        || cloned.cached_kf != *kf
                        || env_affects_keyframe_timeline(
                            &cloned.cached_env,
                            input.env,
                            cloned.cached_timeline.viewport_used,
                        )
                    {
                        cloned.cached_base = Arc::clone(target);
                        cloned.cached_kf = kf.clone();
                        cloned.cached_env = input.env.clone();
                        let timeline =
                            Arc::new(CompiledKeyframeTimeline::compile(kf, target, input.env));
                        cloned.cached_linear_spin =
                            super::compositor::classify_linear_spin_timeline(&timeline, target);
                        cloned.cached_timeline = timeline;
                    }
                    cloned
                }
                None => {
                    let timeline =
                        Arc::new(CompiledKeyframeTimeline::compile(kf, target, input.env));
                    let cached_linear_spin =
                        super::compositor::classify_linear_spin_timeline(&timeline, target);
                    ActiveKeyframeInstance {
                        name: Arc::clone(&layer.name),
                        layer_idx,
                        start_ms: now_ms,
                        paused_elapsed_ms: (layer.play_state == AnimationPlayStateVal::Paused)
                            .then_some(0.0),
                        cached_base: Arc::clone(target),
                        cached_kf: kf.clone(),
                        cached_env: input.env.clone(),
                        cached_timeline: timeline,
                        cached_linear_spin,
                    }
                }
            };
            match (layer.play_state, inst.paused_elapsed_ms) {
                (AnimationPlayStateVal::Paused, None) => {
                    inst.paused_elapsed_ms = Some((now_ms - inst.start_ms).max(0.0));
                }
                (AnimationPlayStateVal::Running, Some(frozen)) => {
                    inst.start_ms = now_ms - frozen;
                    inst.paused_elapsed_ms = None;
                }
                _ => {}
            }
            let out_idx = next_anims.len();
            next_anims.push(inst);
            active_anim_layers.push((layer, out_idx));
        }
        state.animations = next_anims;

        // 5. 按 CSS Cascade 5 顺序合成：`base (+ inherited deltas) -> @keyframes -> transitions`。
        let has_any_work = !state.transitions.is_empty() || !active_anim_layers.is_empty();
        if !has_any_work {
            let animated = working_base.map_or_else(
                || Arc::clone(target),
                |mut base| {
                    if base.text.color != target.text.color {
                        resync_animated_current_color(
                            &mut base,
                            input.env,
                            WrittenProperties::EMPTY,
                        );
                    }
                    Arc::new(base)
                },
            );
            state.last_display_none = animated.layout.display == DisplayVal::None;
            state.last_animated = Arc::clone(&animated);
            self.last_seen.insert(key, Arc::clone(&animated));
            if animated != *target {
                self.active_keys.insert(key);
            } else {
                self.active_keys.remove(&key);
            }
            return NodeMotionOutcome {
                animated,
                categories: inherited_cats,
                has_running_finite: false,
                has_running_infinite: false,
                finite_deadline_ms: None,
                compositor_spin: None,
                has_unoffloadable_infinite: false,
            };
        }

        let mut out = working_base.unwrap_or_else(|| (**target).clone());
        let mut cats = inherited_cats;
        let mut explicit_anim_written = WrittenProperties::EMPTY;
        let mut has_running_finite = false;
        let mut has_running_infinite = false;
        let mut finite_deadline_ms: Option<f64> = None;

        // 5a. 叠加 `@keyframes`（后声明层覆写前声明层）。
        for (layer, inst_idx) in &active_anim_layers {
            let inst = &state.animations[*inst_idx];
            let elapsed = inst
                .paused_elapsed_ms
                .unwrap_or_else(|| (now_ms - inst.start_ms).max(0.0));
            let res = evaluate_keyframe_timeline_layer(
                &inst.cached_timeline,
                target,
                layer,
                elapsed,
                &mut out,
            );
            if res.applied {
                cats = cats.union(res.affected_categories);
                explicit_anim_written = explicit_anim_written.union(res.written);
            }
            let timeline_non_empty = !inst.cached_timeline.animated_standard.is_empty()
                || !inst.cached_timeline.animated_custom.is_empty();
            if res.active && timeline_non_empty {
                match layer.iteration_count {
                    AnimationIterationCountVal::Infinite => {
                        has_running_infinite = true;
                    }
                    AnimationIterationCountVal::Finite(count) => {
                        has_running_finite = true;
                        let end = inst.start_ms
                            + f64::from(layer.delay_ms)
                            + f64::from(layer.duration_ms.max(0)) * count.to_f64().max(0.0);
                        if end > now_ms {
                            finite_deadline_ms =
                                Some(finite_deadline_ms.map_or(end, |cur| cur.max(end)));
                        }
                    }
                }
            }
        }

        // 5b. 叠加 CSS Transitions（高于 `@keyframes`，遵循 CSS Cascade 5 层序）。
        let mut color_transitioned = false;
        for track in state.transitions.values() {
            track.sample_into(now_ms, &mut out);
            cats = cats.union(anim_category(track.prop));
            if let AnimatableProp::Standard(sp) = track.prop {
                explicit_anim_written.insert(sp);
                if sp == StandardProperty::Color {
                    color_transitioned = true;
                }
            }
            if track.is_running(now_ms) {
                has_running_finite = true;
                let end = track.end_ms();
                finite_deadline_ms = Some(finite_deadline_ms.map_or(end, |cur| cur.max(end)));
            }
        }

        if color_transitioned
            || explicit_anim_written.contains(StandardProperty::Color)
            || out.text.color != target.text.color
        {
            resync_animated_current_color(&mut out, input.env, explicit_anim_written);
        }
        resync_animated_border_widths(&mut out, target, explicit_anim_written);

        let animated = if cats.is_empty() {
            Arc::clone(target)
        } else {
            Arc::new(out)
        };
        state.last_display_none = animated.layout.display == DisplayVal::None;
        state.last_animated = Arc::clone(&animated);
        let still_active = has_running_finite
            || has_running_infinite
            || !state.transitions.is_empty()
            || !state.animations.is_empty()
            || animated != *target;
        self.last_seen.insert(key, Arc::clone(&animated));
        if still_active {
            self.active_keys.insert(key);
        } else {
            self.active_keys.remove(&key);
        }

        let compositor_spin = if let MotionKey::Element(node_id) = key
            && inherited_cats.is_empty()
            && state.transitions.is_empty()
            && active_anim_layers.len() == 1
            && has_running_infinite
            && !has_running_finite
        {
            let (layer, inst_idx) = &active_anim_layers[0];
            let inst = &state.animations[*inst_idx];
            if layer.play_state == AnimationPlayStateVal::Running
                && layer.iteration_count == AnimationIterationCountVal::Infinite
                && layer.easing == EasingFunction::LINEAR
                && matches!(
                    layer.direction,
                    AnimationDirectionVal::Normal | AnimationDirectionVal::Reverse
                )
                && layer.duration_ms > 0
                && let Some((base_a0, base_delta)) = inst.cached_linear_spin
            {
                let elapsed = inst
                    .paused_elapsed_ms
                    .unwrap_or_else(|| (now_ms - inst.start_ms).max(0.0));
                let active_elapsed = elapsed - f64::from(layer.delay_ms);
                if active_elapsed >= 0.0 && active_elapsed.is_finite() {
                    let period_ms = f64::from(layer.duration_ms);
                    let period_sec = period_ms / 1000.0;
                    let frac = (active_elapsed / period_ms).rem_euclid(1.0);
                    let (start_deg, deg_per_sec) = match layer.direction {
                        AnimationDirectionVal::Normal => (
                            (f64::from(base_a0) + f64::from(base_delta) * frac) as f32,
                            (f64::from(base_delta) / period_sec) as f32,
                        ),
                        AnimationDirectionVal::Reverse => (
                            (f64::from(base_a0) + f64::from(base_delta) * (1.0 - frac)) as f32,
                            (-f64::from(base_delta) / period_sec) as f32,
                        ),
                        _ => unreachable!(),
                    };
                    Some(super::compositor::CompositorSpinFact {
                        node_id,
                        epoch_start_ms: inst.start_ms + f64::from(layer.delay_ms),
                        sample_time_ms: now_ms,
                        start_deg,
                        deg_per_sec,
                        period_sec,
                    })
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };

        NodeMotionOutcome {
            animated,
            categories: cats,
            has_running_finite,
            has_running_infinite,
            finite_deadline_ms,
            has_unoffloadable_infinite: has_running_infinite && compositor_spin.is_none(),
            compositor_spin,
        }
    }
}

/// 判断环境变化是否会影响已编译的关键帧时间线：未读取视口/DPR 轴的 `@keyframes`（如 `spin`）
/// 在窗口拖拽缩放期间跳过重编译；使用穷举字段解构确保新增 `Environment` 字段不会静默漏检。
fn env_affects_keyframe_timeline(
    old: &Environment,
    new: &Environment,
    used: ViewportUseFlags,
) -> bool {
    if old == new {
        return false;
    }
    let Environment {
        viewport_width: old_vw,
        viewport_height: old_vh,
        device_pixel_ratio: old_dpr,
        initial_root_font_size: old_init_fs,
        root_font_size: old_root_fs,
        text_scale: old_text_scale,
        direction: old_dir,
        media_type: old_media,
        color_scheme: old_scheme,
        reduced_motion: old_rm,
        contrast: old_contrast,
        forced_colors: old_fc,
        pointer: old_ptr,
        any_pointer: old_any_ptr,
        hover: old_hover,
        any_hover: old_any_hover,
        system_colors: old_sys,
        default_root_color: old_drc,
        theme_vars: old_tv,
        capability: old_cap,
        strict_theme_tokens: old_strict,
        registered_fonts: old_fonts,
    } = old;
    let Environment {
        viewport_width: new_vw,
        viewport_height: new_vh,
        device_pixel_ratio: new_dpr,
        initial_root_font_size: new_init_fs,
        root_font_size: new_root_fs,
        text_scale: new_text_scale,
        direction: new_dir,
        media_type: new_media,
        color_scheme: new_scheme,
        reduced_motion: new_rm,
        contrast: new_contrast,
        forced_colors: new_fc,
        pointer: new_ptr,
        any_pointer: new_any_ptr,
        hover: new_hover,
        any_hover: new_any_hover,
        system_colors: new_sys,
        default_root_color: new_drc,
        theme_vars: new_tv,
        capability: new_cap,
        strict_theme_tokens: new_strict,
        registered_fonts: new_fonts,
    } = new;
    if (used.contains(ViewportUseFlags::WIDTH) && old_vw != new_vw)
        || (used.contains(ViewportUseFlags::HEIGHT) && old_vh != new_vh)
        || (used.contains(ViewportUseFlags::DPR) && old_dpr != new_dpr)
    {
        return true;
    }
    old_init_fs != new_init_fs
        || old_root_fs != new_root_fs
        || old_text_scale != new_text_scale
        || old_dir != new_dir
        || old_media != new_media
        || old_scheme != new_scheme
        || old_rm != new_rm
        || old_contrast != new_contrast
        || old_fc != new_fc
        || old_ptr != new_ptr
        || old_any_ptr != new_any_ptr
        || old_hover != new_hover
        || old_any_hover != new_any_hover
        || old_sys != new_sys
        || old_drc != new_drc
        || old_tv != new_tv
        || old_cap != new_cap
        || old_strict != new_strict
        || old_fonts != new_fonts
}

/// 收集两个 [`ComputedStyle`] 间发生变化的全部可动画属性（标准物理长手 + 已注册自定义属性）。
fn collect_diff_props(a: &ComputedStyle, b: &ComputedStyle) -> Vec<AnimatableProp> {
    if a == b {
        return Vec::new();
    }
    let mut out = Vec::new();
    for &prop in all_animatable_standard_props() {
        let ap = AnimatableProp::Standard(prop);
        if property_differs(a, b, ap) {
            out.push(ap);
        }
    }
    if a.slots.is_some() || b.slots.is_some() {
        let mut ids = BTreeSet::new();
        if let Some(s) = a.slots.as_deref() {
            ids.extend(s.values.keys().copied());
        }
        if let Some(s) = b.slots.as_deref() {
            ids.extend(s.values.keys().copied());
        }
        for id in ids {
            let ap = AnimatableProp::Custom(id);
            if property_differs(a, b, ap) {
                out.push(ap);
            }
        }
    }
    out
}

fn lookup_transition_layer(
    motion: &MotionStyle,
    prop: AnimatableProp,
    dir: zenui_style::cascade::CascadeDirection,
) -> Option<zenui_style::cascade::motion_ir::ResolvedTransitionLayer> {
    match prop {
        AnimatableProp::Standard(sp) => motion.transition_for_standard_in(sp, dir),
        AnimatableProp::Custom(cid) => motion.transition_for_custom(cid),
    }
}

fn matches_transition_property(
    motion: &MotionStyle,
    prop: AnimatableProp,
    dir: zenui_style::cascade::CascadeDirection,
) -> bool {
    match prop {
        AnimatableProp::Standard(sp) => motion.matches_transition_property_standard(sp, dir),
        AnimatableProp::Custom(cid) => motion.matches_transition_property_custom(cid),
    }
}

/// 判定给定关键帧定义是否为 Tailwind 内置主题默认 `@keyframes`（`spin`/`ping`/`pulse`/`bounce`）。
#[cfg(feature = "motion")]
pub(super) fn is_builtin_tailwind_keyframe(def: &KeyframesDef) -> bool {
    builtin_fallback_keyframes()
        .get(&def.name)
        .is_some_and(|builtin| builtin == def)
}

#[cfg(not(feature = "motion"))]
pub(super) fn is_builtin_tailwind_keyframe(_def: &KeyframesDef) -> bool {
    false
}

/// 优先查找当前元素可见样式层解析出的 `@keyframes`，缺失时仅对 S01 旧通道内建 `spin`/`pulse` 回退。
fn lookup_keyframe_with_builtins<'a>(
    name: &str,
    keyframes: &'a BTreeMap<String, KeyframesDef>,
) -> Option<&'a KeyframesDef> {
    if let Some(kf) = keyframes.get(name) {
        return Some(kf);
    }
    #[cfg(feature = "motion")]
    {
        matches!(name, "spin" | "pulse")
            .then(|| builtin_fallback_keyframes().get(name))
            .flatten()
    }
    #[cfg(not(feature = "motion"))]
    {
        let _ = name;
        None
    }
}

#[cfg(feature = "motion")]
const BUILTIN_FALLBACK_KEYFRAMES_STATIC: zenui_style::cascade::static_ir::StaticSheet =
    include!(concat!(env!("OUT_DIR"), "/builtin_fallback_keyframes.rs"));

#[cfg(feature = "motion")]
fn builtin_fallback_keyframes() -> &'static BTreeMap<String, KeyframesDef> {
    static FALLBACK: OnceLock<BTreeMap<String, KeyframesDef>> = OnceLock::new();
    FALLBACK.get_or_init(|| {
        let sheet = zenui_style::cascade::CompiledSheet::from_static_sheet(
            &BUILTIN_FALLBACK_KEYFRAMES_STATIC,
        )
        .expect("precompiled builtin fallback keyframes StaticSheet must hydrate cleanly");
        let mut map = BTreeMap::new();
        for kf in sheet.keyframes() {
            map.insert(kf.name.clone(), kf.clone());
        }
        map
    })
}

#[cfg(all(test, feature = "motion"))]
mod builtin_keyframes_parity_tests {
    use super::*;
    use zenui_style::cascade::{CapabilityMatrix, CompiledSheet};

    #[test]
    fn precompiled_builtin_keyframes_match_live_current_parse_css() {
        let live = CompiledSheet::parse_css(
            super::super::builtin_css_sources::BUILTIN_FALLBACK_KEYFRAMES_CSS,
            CapabilityMatrix::CURRENT,
        )
        .expect("live CURRENT parse of builtin fallback keyframes");
        let map = builtin_fallback_keyframes();
        assert_eq!(map.len(), live.keyframes().len());
        for kf in live.keyframes() {
            assert_eq!(
                map.get(&kf.name),
                Some(kf),
                "precompiled keyframe `{}` must match live parse",
                kf.name
            );
        }
    }
}
