//! 分层快捷键注册表：命名 scope、层序胜者、阻塞暂停、输入焦点门、重复按键门与 Escape 让位。

use std::cell::RefCell;
use std::collections::{HashSet, VecDeque};
use std::fmt;
use std::rc::Rc;

use zenui_view::{Code, Key, Modifiers};

use crate::popup::{LayerOrder, PopupId, PopupStack};

use super::chord::{ShortcutParseError, ShortcutPlatform, ShortcutSpec};

/// 未取走诊断的保留上限。
const MAX_DIAGNOSTICS: usize = 64;

/// 焦点位于文本输入框（如 `text-input`、多行编辑器）内时是否允许运行快捷键。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AllowInInput {
    /// 从不在文本输入焦点内运行（例如让输入框保留自己的撤销键）。
    Never,
    /// 默认：只在按键组合带有命令修饰键（Control、Alt 或 Meta）时运行；
    /// 单独字符或只带 Shift 的键留给文本输入。
    #[default]
    Modifier,
    /// 始终允许运行。
    Always,
}

/// 快捷键归属的层位置。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ShortcutLayer {
    /// 页面根层；打开阻塞/模态层时被暂停。
    #[default]
    Page,
    /// 归属到弹层栈中的某个已注册层；只在该层打开时可运行，层序取自弹层栈。
    Popup(PopupId),
    /// 持久层（如 toast 区域）；永远位于所有模态与阻塞层之上。
    Persistent,
}

/// 注册一条快捷键的选项。
#[derive(Clone)]
pub struct ShortcutOptions {
    scope: Option<String>,
    layer: ShortcutLayer,
    allow_in_input: AllowInInput,
    repeat: bool,
    when: Option<Rc<dyn Fn() -> bool>>,
    description: Option<String>,
}

impl Default for ShortcutOptions {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for ShortcutOptions {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ShortcutOptions")
            .field("scope", &self.scope)
            .field("layer", &self.layer)
            .field("allow_in_input", &self.allow_in_input)
            .field("repeat", &self.repeat)
            .field("has_when", &self.when.is_some())
            .field("description", &self.description)
            .finish()
    }
}

impl ShortcutOptions {
    /// 默认选项：全局 scope、页面根层、`AllowInInput::Modifier`、忽略按键重复。
    pub fn new() -> Self {
        Self {
            scope: None,
            layer: ShortcutLayer::Page,
            allow_in_input: AllowInInput::Modifier,
            repeat: false,
            when: None,
            description: None,
        }
    }

    /// 绑定到命名 scope；仅当 `set_scope(name, true)` 激活时可运行。
    #[must_use]
    pub fn with_scope(mut self, scope: impl Into<String>) -> Self {
        self.scope = Some(scope.into());
        self
    }

    /// 绑定到指定层位置（页面、弹层项或持久层）。
    #[must_use]
    pub const fn with_layer(mut self, layer: ShortcutLayer) -> Self {
        self.layer = layer;
        self
    }

    /// 设置输入焦点内的放行策略。
    #[must_use]
    pub const fn with_allow_in_input(mut self, policy: AllowInInput) -> Self {
        self.allow_in_input = policy;
        self
    }

    /// 是否允许长按重复触发；默认 `false`。
    #[must_use]
    pub const fn with_repeat(mut self, repeat: bool) -> Self {
        self.repeat = repeat;
        self
    }

    /// 每次按键与 `list()` 时评估的动态守卫；返回 `false` 时该条不参与匹配。
    #[must_use]
    pub fn with_when(mut self, predicate: impl Fn() -> bool + 'static) -> Self {
        self.when = Some(Rc::new(predicate));
        self
    }

    /// 面向帮助面板的说明文本。
    #[must_use]
    pub fn with_description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    /// 所属 scope。
    pub fn scope(&self) -> Option<&str> {
        self.scope.as_deref()
    }

    /// 所属层位置。
    pub const fn layer(&self) -> ShortcutLayer {
        self.layer
    }

    /// 输入焦点门策略。
    pub const fn allow_in_input(&self) -> AllowInInput {
        self.allow_in_input
    }

    /// 是否允许重复触发。
    pub const fn allows_repeat(&self) -> bool {
        self.repeat
    }

    /// 帮助面板描述。
    pub fn description(&self) -> Option<&str> {
        self.description.as_deref()
    }
}

/// 一次送入快捷键注册表裁决的键盘输入事实。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShortcutInput {
    /// 逻辑按键。
    pub key: Key,
    /// 可选物理键；用于 `Option+字母` 或非拉丁键盘布局下的字母/数字匹配回落。
    pub code: Option<Code>,
    /// 当前按下的修饰键。
    pub modifiers: Modifiers,
    /// 是否是按键长按重复事件。
    pub repeat: bool,
    /// 当前是否处于输入法组合态（IME composition）。
    pub composing: bool,
    /// 事件是否已被更早处理器消费。
    pub default_prevented: bool,
    /// 当前焦点是否位于文本输入控件内。
    pub typing_in_input: bool,
}

impl ShortcutInput {
    /// 以按键与修饰键构造一次非重复、非组合、非输入焦点的输入事实。
    pub const fn new(key: Key, modifiers: Modifiers) -> Self {
        Self {
            key,
            code: None,
            modifiers,
            repeat: false,
            composing: false,
            default_prevented: false,
            typing_in_input: false,
        }
    }

    /// 附带物理键编码（供跨键盘布局与 Apple `Option+字母` 匹配）。
    #[must_use]
    pub const fn with_code(mut self, code: Code) -> Self {
        self.code = Some(code);
        self
    }

    /// 标记为按键长按重复事件。
    #[must_use]
    pub const fn with_repeat(mut self, repeat: bool) -> Self {
        self.repeat = repeat;
        self
    }

    /// 标记是否处于 IME 组合态。
    #[must_use]
    pub const fn with_composing(mut self, composing: bool) -> Self {
        self.composing = composing;
        self
    }

    /// 标记事件是否已被消费。
    #[must_use]
    pub const fn with_default_prevented(mut self, prevented: bool) -> Self {
        self.default_prevented = prevented;
        self
    }

    /// 标记当前焦点是否位于文本输入控件内。
    #[must_use]
    pub const fn with_typing_in_input(mut self, typing: bool) -> Self {
        self.typing_in_input = typing;
        self
    }
}

/// 已注册快捷键的稳定标识。
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ShortcutId(u64);

impl ShortcutId {
    /// 单调递增的注册序号；同层冲突时序号更大者胜出。
    pub const fn value(self) -> u64 {
        self.0
    }
}

/// `list()` 返回的可展示快捷键信息（面向帮助面板与辅助技术）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShortcutInfo {
    /// 注册标识。
    pub id: ShortcutId,
    /// 注册时传入的原始按键串。
    pub keys: String,
    /// 当前平台的格式化提示（如 `Ctrl+K`、`⌘K`）。
    pub hint: String,
    /// 规范的 `aria-keyshortcuts` 字符串。
    pub aria_keyshortcuts: String,
    /// 可选描述。
    pub description: Option<String>,
    /// 可选命名 scope。
    pub scope: Option<String>,
}

/// 快捷键注册诊断（例如同 scope 同层重复注册同一组合）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShortcutDiagnostic {
    /// 冲突的按键声明串。
    pub keys: String,
    /// 所在命名 scope（全局为 `None`）。
    pub scope: Option<String>,
    /// 所在层位置。
    pub layer: ShortcutLayer,
}

type ShortcutHandler = Rc<dyn Fn(ShortcutInput)>;
type DynamicKeysProvider = Rc<dyn Fn() -> Option<String>>;

#[derive(Clone)]
enum EntryKeys {
    Static(ShortcutSpec),
    Dynamic(DynamicKeysProvider),
}

impl EntryKeys {
    fn resolve(&self) -> Option<ShortcutSpec> {
        match self {
            Self::Static(spec) => Some(spec.clone()),
            Self::Dynamic(provider) => {
                let raw = provider()?;
                ShortcutSpec::parse(&raw).ok()
            }
        }
    }

    fn static_spec(&self) -> Option<&ShortcutSpec> {
        match self {
            Self::Static(spec) => Some(spec),
            Self::Dynamic(_) => None,
        }
    }

    const fn is_dynamic(&self) -> bool {
        matches!(self, Self::Dynamic(_))
    }
}

#[derive(Clone)]
struct Entry {
    id: ShortcutId,
    keys: EntryKeys,
    options: ShortcutOptions,
    handler: ShortcutHandler,
}

struct RegistryInner {
    platform: ShortcutPlatform,
    next_id: u64,
    version: u64,
    entries: Vec<Entry>,
    scopes: HashSet<String>,
    diagnostics: VecDeque<ShortcutDiagnostic>,
}

/// 应用内分层快捷键注册表。
///
/// 按实例持有（没有进程级全局单例），与 [`PopupStack`] 协作裁决层序、阻塞层暂停
/// 与 Escape 让位。`Clone` 共享同一份注册表状态。
#[derive(Clone)]
pub struct ShortcutRegistry {
    inner: Rc<RefCell<RegistryInner>>,
}

impl Default for ShortcutRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for ShortcutRegistry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let inner = self.inner.borrow();
        f.debug_struct("ShortcutRegistry")
            .field("platform", &inner.platform)
            .field("entries", &inner.entries.len())
            .field("scopes", &inner.scopes.len())
            .finish()
    }
}

impl ShortcutRegistry {
    /// 以标准平台约定（`mod` = `Control`）创建空注册表。
    pub fn new() -> Self {
        Self::for_platform(ShortcutPlatform::Standard)
    }

    /// 以显式平台约定创建空注册表（测试可用它确定性覆盖 Apple 与 Standard 映射）。
    pub fn for_platform(platform: ShortcutPlatform) -> Self {
        Self {
            inner: Rc::new(RefCell::new(RegistryInner {
                platform,
                next_id: 1,
                version: 0,
                entries: Vec::new(),
                scopes: HashSet::new(),
                diagnostics: VecDeque::new(),
            })),
        }
    }

    /// 注册一条快捷键，返回用于注销的稳定 [`ShortcutId`]。
    ///
    /// 同层、同 scope 且均无 `when` 守卫的重复绑定不拒绝，但记录一条
    /// [`ShortcutDiagnostic`]；运行时按 LIFO 由后注册者胜出。
    ///
    /// # Errors
    ///
    /// `keys` 无法解析为有效快捷键组合时返回 [`ShortcutParseError`]。
    pub fn register(
        &self,
        keys: &str,
        options: ShortcutOptions,
        handler: impl Fn(ShortcutInput) + 'static,
    ) -> Result<ShortcutId, ShortcutParseError> {
        let spec = ShortcutSpec::parse(keys)?;
        let mut inner = self.inner.borrow_mut();
        let platform = inner.platform;
        if options.when.is_none() {
            let new_canon: Vec<String> = spec
                .chords()
                .iter()
                .map(|c| c.canonical_for(platform))
                .collect();
            let duplicate = inner.entries.iter().any(|existing| {
                existing.options.when.is_none()
                    && existing.options.scope == options.scope
                    && existing.options.layer == options.layer
                    && existing.keys.static_spec().is_some_and(|existing_spec| {
                        existing_spec
                            .chords()
                            .iter()
                            .any(|c| new_canon.contains(&c.canonical_for(platform)))
                    })
            });
            if duplicate {
                if inner.diagnostics.len() >= MAX_DIAGNOSTICS {
                    inner.diagnostics.pop_front();
                }
                inner.diagnostics.push_back(ShortcutDiagnostic {
                    keys: spec.raw().to_owned(),
                    scope: options.scope.clone(),
                    layer: options.layer,
                });
            }
        }
        let id = ShortcutId(inner.next_id);
        inner.next_id = inner.next_id.wrapping_add(1).max(1);
        inner.version = inner.version.wrapping_add(1);
        inner.entries.push(Entry {
            id,
            keys: EntryKeys::Static(spec),
            options,
            handler: Rc::new(handler),
        });
        Ok(id)
    }

    /// 注册一条按键声明可动态变化的快捷键。
    ///
    /// 每次 `list()`、`resolve()` 或 `dispatch()` 都在释放内部借用之后调用 `keys`；
    /// 返回 `None`、空串或无效声明时该条本轮不参与匹配。
    pub fn register_dynamic(
        &self,
        keys: impl Fn() -> Option<String> + 'static,
        options: ShortcutOptions,
        handler: impl Fn(ShortcutInput) + 'static,
    ) -> ShortcutId {
        let mut inner = self.inner.borrow_mut();
        let id = ShortcutId(inner.next_id);
        inner.next_id = inner.next_id.wrapping_add(1).max(1);
        inner.version = inner.version.wrapping_add(1);
        inner.entries.push(Entry {
            id,
            keys: EntryKeys::Dynamic(Rc::new(keys)),
            options,
            handler: Rc::new(handler),
        });
        id
    }

    /// 注销一条快捷键；未知或已注销返回 `false`。
    pub fn unregister(&self, id: ShortcutId) -> bool {
        // 先把条目移出可变借用再释放，防止 handler/`when` 捕获值的 `Drop` 重入同一 `RefCell`。
        let removed = {
            let mut inner = self.inner.borrow_mut();
            let mut removed = Vec::new();
            let mut idx = 0;
            while idx < inner.entries.len() {
                if inner.entries[idx].id == id {
                    removed.push(inner.entries.remove(idx));
                } else {
                    idx += 1;
                }
            }
            if !removed.is_empty() {
                inner.version = inner.version.wrapping_add(1);
            }
            removed
        };
        let found = !removed.is_empty();
        drop(removed);
        found
    }

    /// 启用或停用命名 scope。
    pub fn set_scope(&self, name: impl Into<String>, active: bool) {
        let name = name.into();
        let mut inner = self.inner.borrow_mut();
        let changed = if active {
            inner.scopes.insert(name)
        } else {
            inner.scopes.remove(&name)
        };
        if changed {
            inner.version = inner.version.wrapping_add(1);
        }
    }

    /// 命名 scope 当前是否激活。
    pub fn is_scope_active(&self, name: &str) -> bool {
        self.inner.borrow().scopes.contains(name)
    }

    /// 清空全部已注册快捷键与激活的 scope。
    pub fn clear(&self) {
        let removed = {
            let mut inner = self.inner.borrow_mut();
            if !inner.scopes.is_empty() || !inner.entries.is_empty() {
                inner.version = inner.version.wrapping_add(1);
            }
            inner.scopes.clear();
            std::mem::take(&mut inner.entries)
        };
        drop(removed);
    }

    /// 取走并清空记录的重复绑定诊断。
    pub fn take_diagnostics(&self) -> Vec<ShortcutDiagnostic> {
        self.inner.borrow_mut().diagnostics.drain(..).collect()
    }

    /// 列出在当前弹层栈与 scope 状态下可运行的全部快捷键（按注册先后顺序）。
    ///
    /// `when` 守卫与动态按键提供者在释放内部借用之后求值，避免回调重入导致借用冲突；
    /// 若求值期间回调修改了注册表、scope 或共享外部状态，则在有界次数内重跑至结果稳定。
    pub fn list<T: Clone>(&self, stack: &PopupStack<T>) -> Vec<ShortcutInfo> {
        let max_passes = self.inner.borrow().entries.len().saturating_add(4);
        let mut prev_signature: Option<Vec<(ShortcutId, String)>> = None;
        let mut last_out = Vec::new();
        for _ in 0..max_passes {
            let (platform, entries, start_version) = {
                let inner = self.inner.borrow();
                (inner.platform, inner.entries.clone(), inner.version)
            };
            let mut out = Vec::new();
            let mut signature = Vec::new();
            let mut seen_sensitive = false;
            let mut needs_verify = false;
            for entry in &entries {
                if !self.is_registered(entry.id) {
                    continue;
                }
                let is_dynamic = entry.keys.is_dynamic();
                let has_when = entry.options.when.is_some();
                if seen_sensitive && is_dynamic {
                    needs_verify = true;
                }
                let Some(spec) = entry.keys.resolve() else {
                    if is_dynamic {
                        seen_sensitive = true;
                    }
                    continue;
                };
                if seen_sensitive && has_when {
                    needs_verify = true;
                }
                if is_dynamic && has_when {
                    needs_verify = true;
                }
                let runnable = self.runnable_order(entry, stack).is_some();
                if is_dynamic || has_when {
                    seen_sensitive = true;
                }
                if !runnable {
                    continue;
                }
                signature.push((entry.id, spec.raw().to_owned()));
                out.push(ShortcutInfo {
                    id: entry.id,
                    keys: spec.raw().to_owned(),
                    hint: spec.hint(platform),
                    aria_keyshortcuts: spec.aria_keyshortcuts(platform),
                    description: entry.options.description.clone(),
                    scope: entry.options.scope.clone(),
                });
            }
            // 注册表条目或 scope 发生变化时，放弃本次候选并基于最新状态重跑。
            if self.inner.borrow().version != start_version {
                prev_signature = None;
                last_out = out;
                continue;
            }
            if needs_verify && prev_signature.as_ref() != Some(&signature) {
                prev_signature = Some(signature);
                last_out = out;
                continue;
            }
            return out;
        }
        // 回调持续振荡达到上限时，按实时注册表过滤后返回最后一轮结果。
        last_out.retain(|info| self.is_registered(info.id) && self.is_scope_allowed(&info.scope));
        last_out
    }

    /// 按当前弹层栈与输入事实解析胜出的快捷键标识，不调用处理器。
    ///
    /// 裁决规则与 UI SDK 一致：
    ///
    /// 1. 已消费或处于 IME 组合态的输入直接返回 `None`。
    /// 2. 文本输入焦点中遵循每条快捷键的 [`AllowInInput`] 门（默认要求命令修饰键）。
    /// 3. 过滤掉未激活 scope、`when` 为假、所属弹层已关闭，或被阻塞层暂停的条目。
    /// 4. 层序更高者胜；同层由注册序号更大者（LIFO）胜出。
    /// 5. 若最终胜者不允许重复按键而本次是 `repeat`，返回 `None`（不回落到下层）。
    /// 6. 若按键是 `Escape` 且存在层序高于胜者的打开弹层，返回 `None` 让位给上层。
    pub fn resolve<T: Clone>(
        &self,
        input: &ShortcutInput,
        stack: &PopupStack<T>,
    ) -> Option<ShortcutId> {
        self.pick_winner(input, stack).map(|(id, _)| id)
    }

    /// 裁决并运行胜出快捷键的处理器；命中并执行返回 `Some(ShortcutId)`，否则返回 `None`。
    ///
    /// 处理器在释放内部借用之后执行，允许处理器安全地注册/注销快捷键或切换 scope。
    pub fn dispatch<T: Clone>(
        &self,
        input: &ShortcutInput,
        stack: &PopupStack<T>,
    ) -> Option<ShortcutId> {
        let (id, handler) = self.pick_winner(input, stack)?;
        handler(*input);
        Some(id)
    }

    fn pick_winner<T: Clone>(
        &self,
        input: &ShortcutInput,
        stack: &PopupStack<T>,
    ) -> Option<(ShortcutId, ShortcutHandler)> {
        if input.default_prevented || input.composing {
            return None;
        }
        let max_passes = self.inner.borrow().entries.len().saturating_add(4);
        let mut prev_winner: Option<Option<ShortcutId>> = None;
        for _ in 0..max_passes {
            let (platform, entries, start_version) = {
                let inner = self.inner.borrow();
                (inner.platform, inner.entries.clone(), inner.version)
            };
            let mut best: Option<(Entry, LayerOrder)> = None;
            let mut seen_sensitive = false;
            let mut needs_verify = false;
            for entry in entries {
                if !self.is_registered(entry.id) {
                    continue;
                }
                let is_dynamic = entry.keys.is_dynamic();
                let has_when = entry.options.when.is_some();
                if seen_sensitive && is_dynamic {
                    needs_verify = true;
                }
                let Some(spec) = entry.keys.resolve() else {
                    if is_dynamic {
                        seen_sensitive = true;
                    }
                    continue;
                };
                if !Self::spec_matches_input(&spec, input, platform, entry.options.allow_in_input) {
                    if is_dynamic {
                        seen_sensitive = true;
                    }
                    continue;
                }
                if seen_sensitive && has_when {
                    needs_verify = true;
                }
                if is_dynamic && has_when {
                    needs_verify = true;
                }
                let order = self.runnable_order(&entry, stack);
                if is_dynamic || has_when {
                    seen_sensitive = true;
                }
                let Some(order) = order else {
                    continue;
                };
                let beats = match &best {
                    None => true,
                    Some((prev, prev_order)) => {
                        order > *prev_order || (order == *prev_order && entry.id > prev.id)
                    }
                };
                if beats {
                    best = Some((entry, order));
                }
            }
            // 本轮任意 `when` 或动态按键回调修改了注册表条目或 scope 集合时，基于最新实时状态重跑裁决。
            if self.inner.borrow().version != start_version {
                prev_winner = None;
                continue;
            }
            // 后续回调可能修改了外部共享状态（使先前跳过的更高层条目变为可运行，或使先前胜者失效）；
            // 再跑一轮确认胜出者稳定后才提交执行。
            let winner_id = best.as_ref().map(|(entry, _)| entry.id);
            if needs_verify && prev_winner != Some(winner_id) {
                prev_winner = Some(winner_id);
                continue;
            }
            let (winner, winner_order) = best?;
            if input.repeat && !winner.options.repeat {
                return None;
            }
            if input.key == Key::Escape
                && input.modifiers == Modifiers::default()
                && stack.topmost_takes_escape_above(winner_order)
            {
                return None;
            }
            return Some((winner.id, winner.handler));
        }
        None
    }

    fn spec_matches_input(
        spec: &ShortcutSpec,
        input: &ShortcutInput,
        platform: ShortcutPlatform,
        allow_in_input: AllowInInput,
    ) -> bool {
        let Some(chord) = spec.matched_with_code(input.key, input.code, input.modifiers, platform)
        else {
            return false;
        };
        if input.typing_in_input {
            match allow_in_input {
                AllowInInput::Always => true,
                AllowInInput::Never => false,
                AllowInInput::Modifier => chord.has_command_modifier(platform),
            }
        } else {
            true
        }
    }

    fn is_registered(&self, id: ShortcutId) -> bool {
        self.inner
            .borrow()
            .entries
            .iter()
            .any(|entry| entry.id == id)
    }

    fn is_scope_allowed(&self, scope: &Option<String>) -> bool {
        match scope {
            None => true,
            Some(name) => self.inner.borrow().scopes.contains(name),
        }
    }

    fn runnable_order<T: Clone>(&self, entry: &Entry, stack: &PopupStack<T>) -> Option<LayerOrder> {
        if !self.is_registered(entry.id) || !self.is_scope_allowed(&entry.options.scope) {
            return None;
        }
        if let Some(when) = &entry.options.when
            && !when()
        {
            return None;
        }
        // `when` 守卫自身可能注销条目或停用其 scope；求值后再确认条目与 scope 仍有效。
        if !self.is_registered(entry.id) || !self.is_scope_allowed(&entry.options.scope) {
            return None;
        }
        let order = match entry.options.layer {
            ShortcutLayer::Page => LayerOrder::Page,
            ShortcutLayer::Persistent => LayerOrder::Persistent,
            ShortcutLayer::Popup(id) => stack.layer_order(id)?,
        };
        stack.is_layer_allowed(order).then_some(order)
    }
}
