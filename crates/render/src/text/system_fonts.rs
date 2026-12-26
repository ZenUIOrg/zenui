//! 平台无关的动态按需系统字体提供契约与运行时按需注册缓存。
//!
//! 当目标平台关闭 `zenui-render/system-fonts`（例如 Windows 宿主避免在 PE 导入表静态链接
//! `dwrite.dll`）时，宿主经 [`SystemFontProvider`] 注入按需查询实现：启动阶段常规拉丁文本
//! 走零 DirectWrite 静态字形快路径，仅在首次遇到非覆盖字符、CJK、Emoji、非常规字重/样式或
//! 显式系统字体家族时由宿主动态加载系统字体引擎并返回精确的字体文件路径与回退映射，由本模块
//! 经 `fontique::Collection` 无 `unsafe` 注册与缓存。

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use icu_properties::props::Script as IcuScript;
use icu_properties::{CodePointMapData, PropertyNamesShort};
use parley::fontique::{Blob, FallbackKey, FontInfoOverride, GenericFamily, Script};
use parley::{FontContext, FontFamilyName, InlineBox};
use skrifa::raw::TableProvider;
use skrifa::{FontRef, MetadataProvider};
use zenui_style::cascade::{FontFamilyId, FontFamilyItem, GenericFontFamily};

/// 跨平台 CSS 通用字体族标识（不向公开 API 暴露 `parley`/`fontique` 类型）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SystemGenericFamily {
    /// `serif`
    Serif,
    /// `sans-serif`
    SansSerif,
    /// `monospace`
    Monospace,
    /// `cursive`
    Cursive,
    /// `fantasy`
    Fantasy,
    /// `system-ui`
    SystemUi,
    /// `emoji`
    Emoji,
    /// `math`
    Math,
    /// `fangsong`
    FangSong,
}

impl SystemGenericFamily {
    pub(crate) const fn bit(self) -> u16 {
        1_u16 << (self as u8)
    }

    pub(crate) const fn to_fontique(self) -> GenericFamily {
        match self {
            Self::Serif => GenericFamily::Serif,
            Self::SansSerif => GenericFamily::SansSerif,
            Self::Monospace => GenericFamily::Monospace,
            Self::Cursive => GenericFamily::Cursive,
            Self::Fantasy => GenericFamily::Fantasy,
            Self::SystemUi => GenericFamily::SystemUi,
            Self::Emoji => GenericFamily::Emoji,
            Self::Math => GenericFamily::Math,
            Self::FangSong => GenericFamily::FangSong,
        }
    }

    pub(crate) const fn from_css(generic: GenericFontFamily) -> Option<Self> {
        match generic {
            GenericFontFamily::Serif => Some(Self::Serif),
            GenericFontFamily::SansSerif => Some(Self::SansSerif),
            GenericFontFamily::Monospace => Some(Self::Monospace),
            GenericFontFamily::Cursive => Some(Self::Cursive),
            GenericFontFamily::Fantasy => Some(Self::Fantasy),
            GenericFontFamily::SystemUi => Some(Self::SystemUi),
            GenericFontFamily::Emoji => Some(Self::Emoji),
            GenericFontFamily::Math => Some(Self::Math),
            GenericFontFamily::FangSong => Some(Self::FangSong),
            // 与 `fontique` Windows DirectWrite 默认表对齐：`ui-serif`/`ui-sans-serif`/
            // `ui-monospace`/`ui-rounded` 未单独映射，保持透传继续匹配后续字体栈项。
            GenericFontFamily::UiSerif
            | GenericFontFamily::UiSansSerif
            | GenericFontFamily::UiMonospace
            | GenericFontFamily::UiRounded => None,
        }
    }
}

/// 单个系统字体文件与集合内面下标描述。
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct SystemFontFileRef {
    /// 字体文件在本地文件系统上的绝对路径（`.ttf`/`.otf`/`.ttc`/`.otc`）。
    pub path: PathBuf,
    /// 集合容器（`.ttc`/`.otc`）内的 0-based 字形面下标；单面文件为 `0`。
    pub index: u32,
}

/// 宿主按需解析得到的单个系统字体家族文件清单。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SystemFontFamilyFiles {
    /// 宿主字体集合返回的规范家族名（如 `"Segoe UI"`、`"Microsoft YaHei"`）。
    pub canonical_name: String,
    /// 该家族包含的全部本地字体文件（已剔除合成粗/斜模拟面）。
    pub files: Vec<SystemFontFileRef>,
}

/// 平台按需动态系统字体提供者契约（100% 安全 trait，供宿主按需加载系统字体并零启动期静态导入）。
pub trait SystemFontProvider: Send + Sync {
    /// 按家族名（支持英文名与本地化别名，大小写不敏感）解析系统已安装的字体家族文件列表。
    fn resolve_family(&self, family_name: &str) -> Option<SystemFontFamilyFiles>;

    /// 按 CSS 通用族名解析平台默认映射的系统字体家族。
    fn resolve_generic(&self, generic: SystemGenericFamily) -> Option<SystemFontFamilyFiles>;

    /// 为指定文本片段（及可选 BCP-47 locale）解析平台系统回退字体家族。
    fn resolve_fallback_for_text(
        &self,
        text: &str,
        locale: Option<&str>,
    ) -> Option<SystemFontFamilyFiles>;

    /// 枚举系统已安装的字体家族名（含英文规范名与本地化别名，仅读取元数据不打开字体文件）。
    ///
    /// 仅在应用显式配置 [`crate::TextAssets::with_system_fallback`] 为 `true` 时调用，
    /// 用以补齐级联白名单与 `parley/system` 的语义等价；默认无 `TextAssets` 启动路径永不调用。
    fn enumerate_system_families(&self) -> Vec<String> {
        Vec::new()
    }
}

const MAX_CHECKED_FALLBACK_CHARS: usize = 8_192;

/// 单个 `TextShaper` 实例持有的动态系统字体注册与去重缓存。
pub(crate) struct DynamicSystemFontState {
    provider: Arc<dyn SystemFontProvider>,
    loaded_paths: HashSet<PathBuf>,
    checked_override_faces: HashSet<(PathBuf, String)>,
    resolved_family_ids: HashSet<FontFamilyId>,
    /// 已显式完整查询过的系统或应用内嵌家族名（Unicode 小写）。
    /// 不以 `collection.family_id(requested).is_some()` 作为跳过判据，避免加载共享 `.ttc`
    /// 容器（例如 `cambria.ttc` 附带注册 `Cambria` Regular）后误跳过其同家族独立字重 `.ttf`。
    resolved_families: HashSet<String>,
    resolved_generics_mask: u16,
    registered_script_fids: HashSet<([u8; 4], parley::fontique::FamilyId)>,
    /// 各脚本已追加的有序回退家族 ID，供按字符 `cmap` 精确查覆盖避免 256-码位页误跳过。
    script_fallback_fids: HashMap<[u8; 4], Vec<parley::fontique::FamilyId>>,
    /// 已在本 shaper 文本中出现过的具体脚本集合（始终包含 `Latn`）。
    seen_concrete_scripts: HashSet<[u8; 4]>,
    /// 已验证覆盖或已查询过的具体脚本字符集合（有界去重）。
    checked_concrete_chars: HashSet<char>,
    /// 已解析过的 `Common`/`Inherited` 字符到回退家族 ID 的缓存，用于零 COM 跨脚本补挂。
    common_char_fallbacks: HashMap<char, Option<parley::fontique::FamilyId>>,
    /// 所有已发现的 `Common`/`Inherited` 回退家族列表，遇新具体脚本时自动追挂。
    common_fallback_fids: Vec<parley::fontique::FamilyId>,
    /// 非英文别名或 DirectWrite 家族名到 `fontique` 已注册规范家族名的 Unicode 小写映射。
    family_aliases: HashMap<String, String>,
    /// 已尝试解析但缺失的家族名（Unicode 小写），避免每帧重复查询宿主 COM。
    missing_families: HashSet<String>,
    defaults_primed: bool,
    defaults_primed_latin: bool,
    /// `TextAssets::with_system_fallback(true)` 模式启用 ASCII 覆盖回退检查，
    /// 兜底应用内嵌字体缺失部分 ASCII 字形（同时不影响无资产启动快路径）。
    asset_ascii_fallback: bool,
}

impl DynamicSystemFontState {
    pub(crate) fn new(provider: Arc<dyn SystemFontProvider>) -> Self {
        Self {
            provider,
            loaded_paths: HashSet::new(),
            checked_override_faces: HashSet::new(),
            resolved_family_ids: HashSet::new(),
            resolved_families: HashSet::new(),
            resolved_generics_mask: 0,
            registered_script_fids: HashSet::new(),
            script_fallback_fids: HashMap::new(),
            seen_concrete_scripts: HashSet::new(),
            checked_concrete_chars: HashSet::new(),
            common_char_fallbacks: HashMap::new(),
            common_fallback_fids: Vec::new(),
            family_aliases: HashMap::new(),
            missing_families: HashSet::new(),
            defaults_primed: false,
            defaults_primed_latin: false,
            asset_ascii_fallback: false,
        }
    }

    pub(crate) fn provider(&self) -> &dyn SystemFontProvider {
        self.provider.as_ref()
    }

    #[cfg(windows)]
    pub(crate) fn provider_arc(&self) -> Arc<dyn SystemFontProvider> {
        Arc::clone(&self.provider)
    }

    pub(crate) fn mark_bundled_families<'a>(&mut self, names: impl IntoIterator<Item = &'a str>) {
        for name in names {
            let lower = name.to_lowercase();
            self.resolved_families.insert(lower.clone());
            self.family_aliases.insert(lower, name.to_owned());
        }
    }

    pub(crate) fn set_asset_ascii_fallback(&mut self, enabled: bool) {
        self.asset_ascii_fallback = enabled;
    }

    /// 首次升级到完整系统字体或启用 `TextAssets::with_system_fallback(true)` 时预注册默认家族链：
    /// `SystemUi`（`Segoe UI`）、`Emoji`（`Segoe UI Emoji`）、`SansSerif`（`Arial`），
    /// 并先于任何 Emoji/符号把 `SystemUi`/`SansSerif` 绑定到 `Script::LATIN` 回退链首部，
    /// 保证缺失拉丁字形的字体始终回退到正规拉丁字体且绝不被 Emoji 抢占 `Latn`。
    ///
    /// 返回值指示本次预热是否成功注册了可用的默认拉丁字体族（`SystemUi`/`SansSerif` 或 ASCII `"A"` 回退），
    /// 供 Windows 启动快路径升级决定是整体切换到新集合还是保留并增量扩展既有启动字面。
    pub(crate) fn prime_default_families(&mut self, fonts: &mut FontContext) -> bool {
        if self.defaults_primed {
            return self.defaults_primed_latin;
        }
        self.defaults_primed = true;
        let ui_fid = self.resolve_and_bind_generic(fonts, SystemGenericFamily::SystemUi);
        let _emoji_fid = self.resolve_and_bind_generic(fonts, SystemGenericFamily::Emoji);
        let sans_fid = self.resolve_and_bind_generic(fonts, SystemGenericFamily::SansSerif);

        self.seen_concrete_scripts.insert(*b"Latn");
        if let Some(fid) = ui_fid {
            self.bind_script_fallback(fonts, *b"Latn", fid, true);
        }
        if let Some(fid) = sans_fid {
            self.bind_script_fallback(fonts, *b"Latn", fid, true);
        }
        if ui_fid.is_some() || sans_fid.is_some() {
            self.defaults_primed_latin = true;
            return true;
        }
        if let Some(resolved) = self.provider.resolve_fallback_for_text("A", None)
            && let Some(fid) = self.register_family_files(fonts, &resolved)
        {
            self.bind_script_fallback(fonts, *b"Latn", fid, true);
            self.defaults_primed_latin = true;
            return true;
        }
        self.defaults_primed_latin = false;
        false
    }

    /// 按需确保本次整形请求的 `FontFamilyId` 与文本所需系统回退字体均已注册进 `fonts`。
    pub(crate) fn ensure_for_run(
        &mut self,
        fonts: &mut FontContext,
        font_family: FontFamilyId,
        display: &str,
        inline_boxes: &[InlineBox],
    ) {
        if !self.defaults_primed {
            self.prime_default_families(fonts);
        }

        if font_family != FontFamilyId::DEFAULT_SANS && self.resolved_family_ids.insert(font_family)
        {
            for item in font_family.families() {
                match *item {
                    FontFamilyItem::Named(name) => {
                        let _ = self.resolve_and_register_named(fonts, name);
                    }
                    FontFamilyItem::Generic(generic) => {
                        if let Some(sys_generic) = SystemGenericFamily::from_css(generic) {
                            let _ = self.resolve_and_bind_generic(fonts, sys_generic);
                        }
                    }
                }
            }
        }

        if !display.is_ascii() || self.asset_ascii_fallback {
            self.ensure_fallbacks_for_text(fonts, display, inline_boxes);
        }
    }

    /// 若某请求家族名（例如中文系统上的 `"微软雅黑"`）在 `fontique` 中注册为其英文规范名，
    /// 返回映射后的已注册名称供 `parley_font_families` 与 `TextAssets` 使用。
    pub(crate) fn canonical_alias(&self, requested: &str) -> Option<&str> {
        let lower = requested.to_lowercase();
        self.family_aliases.get(&lower).map(String::as_str)
    }

    /// 按需解析单个具名系统字体家族并记录请求名到规范名的别名映射（含大小写归一化与本地化别名）。
    pub(crate) fn resolve_and_register_named(
        &mut self,
        fonts: &mut FontContext,
        requested: &str,
    ) -> Option<String> {
        let lower = requested.to_lowercase();
        if let Some(canonical) = self.family_aliases.get(&lower) {
            return Some(canonical.clone());
        }
        if self.resolved_families.contains(&lower) {
            return fonts.collection.family_id(requested).map(|fid| {
                let registered = fonts
                    .collection
                    .family(fid)
                    .map(|f| f.name().to_owned())
                    .unwrap_or_else(|| requested.to_owned());
                self.family_aliases.insert(lower, registered.clone());
                registered
            });
        }
        if self.missing_families.contains(&lower) {
            return None;
        }
        let Some(resolved) = self.provider.resolve_family(requested) else {
            self.missing_families.insert(lower);
            return None;
        };
        let canonical = resolved.canonical_name.clone();
        if let Some(fid) = self.register_family_files(fonts, &resolved) {
            let registered = fonts
                .collection
                .family(fid)
                .map(|f| f.name().to_owned())
                .unwrap_or_else(|| canonical.clone());
            let registered_lower = registered.to_lowercase();
            let canonical_lower = canonical.to_lowercase();
            self.resolved_families.insert(lower.clone());
            self.resolved_families.insert(canonical_lower.clone());
            self.resolved_families.insert(registered_lower.clone());
            self.family_aliases.insert(lower, registered.clone());
            self.family_aliases
                .insert(canonical_lower, registered.clone());
            self.family_aliases
                .insert(registered_lower, registered.clone());
            return Some(registered);
        }
        self.missing_families.insert(lower);
        None
    }
}

pub(crate) fn parley_font_families(
    id: FontFamilyId,
    dynamic_fonts: Option<&DynamicSystemFontState>,
) -> Vec<FontFamilyName<'static>> {
    id.families()
        .iter()
        .map(|item| match *item {
            FontFamilyItem::Named(name) => {
                if let Some(canonical) = dynamic_fonts.and_then(|d| d.canonical_alias(name))
                    && canonical != name
                {
                    FontFamilyName::Named(Cow::Owned(canonical.to_owned()))
                } else {
                    FontFamilyName::Named(Cow::Borrowed(name))
                }
            }
            FontFamilyItem::Generic(generic) => FontFamilyName::Generic(match generic {
                GenericFontFamily::Serif => GenericFamily::Serif,
                GenericFontFamily::SansSerif => GenericFamily::SansSerif,
                GenericFontFamily::Monospace => GenericFamily::Monospace,
                GenericFontFamily::Cursive => GenericFamily::Cursive,
                GenericFontFamily::Fantasy => GenericFamily::Fantasy,
                GenericFontFamily::SystemUi => GenericFamily::SystemUi,
                GenericFontFamily::UiSerif => GenericFamily::UiSerif,
                GenericFontFamily::UiSansSerif => GenericFamily::UiSansSerif,
                GenericFontFamily::UiMonospace => GenericFamily::UiMonospace,
                GenericFontFamily::UiRounded => GenericFamily::UiRounded,
                GenericFontFamily::Emoji => GenericFamily::Emoji,
                GenericFontFamily::Math => GenericFamily::Math,
                GenericFontFamily::FangSong => GenericFamily::FangSong,
            }),
        })
        .collect()
}

impl DynamicSystemFontState {
    fn bind_script_fallback(
        &mut self,
        fonts: &mut FontContext,
        tag: [u8; 4],
        fid: parley::fontique::FamilyId,
        record_concrete_coverage: bool,
    ) {
        if self.registered_script_fids.insert((tag, fid)) {
            fonts.collection.append_fallbacks(
                FallbackKey::new(Script::from_bytes(tag), None),
                std::iter::once(fid),
            );
        }
        if record_concrete_coverage {
            let entry = self.script_fallback_fids.entry(tag).or_default();
            if !entry.contains(&fid) {
                entry.push(fid);
            }
        }
    }

    fn resolve_and_bind_generic(
        &mut self,
        fonts: &mut FontContext,
        generic: SystemGenericFamily,
    ) -> Option<parley::fontique::FamilyId> {
        let bit = generic.bit();
        if (self.resolved_generics_mask & bit) != 0 {
            return None;
        }
        self.resolved_generics_mask |= bit;
        let resolved = self.provider.resolve_generic(generic)?;
        let fid = self.register_family_files(fonts, &resolved)?;
        let registered = fonts
            .collection
            .family(fid)
            .map(|f| f.name().to_owned())
            .unwrap_or_else(|| resolved.canonical_name.clone());
        let canonical_lower = resolved.canonical_name.to_lowercase();
        let registered_lower = registered.to_lowercase();
        self.resolved_families.insert(canonical_lower.clone());
        self.resolved_families.insert(registered_lower.clone());
        self.family_aliases
            .insert(canonical_lower, registered.clone());
        self.family_aliases.insert(registered_lower, registered);
        fonts
            .collection
            .set_generic_families(generic.to_fontique(), std::iter::once(fid));
        Some(fid)
    }

    /// 将宿主返回的字体文件按需注册进 `fonts.collection`，返回对应 `FamilyId`。
    ///
    /// - 常规 `.ttf`/`.otf`/`.ttc` 文件优先通过 `load_fonts_from_paths` 以延迟路径方式加载，
    ///   避免把 20 MiB 级 CJK `.ttc` 完整复制到堆上，并按路径去重；
    /// - 仅当规范家族下实际注册的面数量少于宿主返回的文件清单时，才检查单面字体文件是否存在
    ///   内嵌子家族名差异（例如 `seguibl.ttf` 内嵌名可能为 `Segoe UI Black` 而在 DirectWrite
    ///   归属 `Segoe UI` 900 字重）并补挂 `FontInfoOverride`，避免常规家族重复读盘。
    pub(crate) fn register_family_files(
        &mut self,
        fonts: &mut FontContext,
        resolved: &SystemFontFamilyFiles,
    ) -> Option<parley::fontique::FamilyId> {
        let mut new_paths: Vec<PathBuf> = Vec::new();
        let mut maybe_override_files: Vec<PathBuf> = Vec::new();
        for file in &resolved.files {
            if self.loaded_paths.insert(file.path.clone()) {
                new_paths.push(file.path.clone());
            }
            if file.index == 0 {
                maybe_override_files.push(file.path.clone());
            }
        }
        if !new_paths.is_empty() {
            fonts.collection.load_fonts_from_paths(&new_paths);
        }

        let already_covers_all = fonts
            .collection
            .family_by_name(&resolved.canonical_name)
            .is_some_and(|fam| fam.fonts().len() >= resolved.files.len());
        if !already_covers_all {
            for path in maybe_override_files {
                let ext_is_ttc = path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                    e.eq_ignore_ascii_case("ttc") || e.eq_ignore_ascii_case("otc")
                });
                if ext_is_ttc {
                    continue;
                }
                let key = (path.clone(), resolved.canonical_name.clone());
                if !self.checked_override_faces.insert(key) {
                    continue;
                }
                if let Ok(bytes) = std::fs::read(&path)
                    && single_face_needs_family_override(&bytes, &resolved.canonical_name)
                {
                    let blob = Blob::new(Arc::new(bytes));
                    let ov = FontInfoOverride {
                        family_name: Some(resolved.canonical_name.as_str()),
                        ..Default::default()
                    };
                    fonts.collection.register_fonts(blob, Some(ov));
                }
            }
        }

        fonts.collection.family_id(&resolved.canonical_name)
    }

    fn ensure_fallbacks_for_text(
        &mut self,
        fonts: &mut FontContext,
        display: &str,
        inline_boxes: &[InlineBox],
    ) {
        let script_map = CodePointMapData::<IcuScript>::new();
        let script_names = PropertyNamesShort::<IcuScript>::new();

        // 收集本段文本中出现的全部具体脚本（含 ASCII 拉丁字母对应的 `Latn`），
        // 供 `Zyyy`/`Zinh` 字符在跨脚本混排与后续跨段复用时获得完整回退锚点。
        let mut run_scripts: Vec<[u8; 4]> = Vec::new();
        let mut newly_seen_scripts: Vec<[u8; 4]> = Vec::new();
        let mut pending_concrete: Vec<(char, [u8; 4])> = Vec::new();
        let mut pending_concrete_seen: HashSet<char> = HashSet::new();
        let mut pending_common: Vec<char> = Vec::new();
        let mut pending_common_seen: HashSet<char> = HashSet::new();

        for (byte_idx, ch) in display.char_indices() {
            if ch.is_control() || ch == '\u{00AD}' {
                continue;
            }
            if ch == '\u{FFFC}' && inline_boxes.iter().any(|b| b.index == byte_idx) {
                continue;
            }
            if ch.is_ascii() {
                if ch.is_ascii_alphabetic() {
                    if !run_scripts.contains(b"Latn") {
                        run_scripts.push(*b"Latn");
                    }
                    if self.seen_concrete_scripts.insert(*b"Latn") {
                        newly_seen_scripts.push(*b"Latn");
                    }
                }
                if self.asset_ascii_fallback
                    && !self.checked_concrete_chars.contains(&ch)
                    && pending_concrete_seen.insert(ch)
                {
                    pending_concrete.push((ch, *b"Latn"));
                }
                continue;
            }
            let icu_script = script_map.get(ch);
            let tag = icu_script_to_iso_tag(icu_script, script_names);
            let is_concrete = tag != *b"Zyyy" && tag != *b"Zinh" && tag != *b"Zzzz";
            if is_concrete {
                if !run_scripts.contains(&tag) {
                    run_scripts.push(tag);
                }
                if self.seen_concrete_scripts.insert(tag) {
                    newly_seen_scripts.push(tag);
                }
                if !self.checked_concrete_chars.contains(&ch) && pending_concrete_seen.insert(ch) {
                    pending_concrete.push((ch, tag));
                }
            } else if pending_common_seen.insert(ch) {
                pending_common.push(ch);
            }
        }

        if run_scripts.is_empty() {
            run_scripts.push(*b"Latn");
            if self.seen_concrete_scripts.insert(*b"Latn") {
                newly_seen_scripts.push(*b"Latn");
            }
        }

        // 先为本段具体脚本解析并绑定各自的主系统回退（排在索引 0 且记入 `script_fallback_fids`），
        // 再在尾端追挂既有与新发现的 `Common`/`Inherited` 符号/Emoji/数学回退，绝不让符号字体
        // 抢占新脚本首位或短路 `any_script_fallback_covers`。
        let mut buf = [0_u8; 4];
        for (ch, tag) in pending_concrete {
            if self.checked_concrete_chars.len() >= MAX_CHECKED_FALLBACK_CHARS {
                self.checked_concrete_chars.clear();
            }
            self.checked_concrete_chars.insert(ch);

            // 先检查本脚本已注册的具体脚本回退家族 `cmap` 是否覆盖 `ch`：
            // 覆盖则零 COM 跳过，未覆盖则精确查询宿主回退（避免 256-码位页合并误跳过同页另一字体）。
            if any_script_fallback_covers(fonts, &self.script_fallback_fids, tag, ch) {
                continue;
            }
            let sample = ch.encode_utf8(&mut buf);
            let Some(resolved) = self.provider.resolve_fallback_for_text(sample, None) else {
                continue;
            };
            let Some(fid) = self.register_family_files(fonts, &resolved) else {
                continue;
            };
            self.bind_script_fallback(fonts, tag, fid, true);
        }

        if !newly_seen_scripts.is_empty() && !self.common_fallback_fids.is_empty() {
            let common_fids = self.common_fallback_fids.clone();
            for tag in newly_seen_scripts {
                for &fid in &common_fids {
                    self.bind_script_fallback(fonts, tag, fid, false);
                }
            }
        }

        for ch in pending_common {
            let fid_opt = if let Some(&cached) = self.common_char_fallbacks.get(&ch) {
                cached
            } else {
                let sample = ch.encode_utf8(&mut buf);
                let resolved_fid = self
                    .provider
                    .resolve_fallback_for_text(sample, None)
                    .and_then(|resolved| self.register_family_files(fonts, &resolved));
                if self.common_char_fallbacks.len() >= MAX_CHECKED_FALLBACK_CHARS {
                    self.common_char_fallbacks.clear();
                }
                self.common_char_fallbacks.insert(ch, resolved_fid);
                if let Some(fid) = resolved_fid
                    && !self.common_fallback_fids.contains(&fid)
                {
                    self.common_fallback_fids.push(fid);
                }
                resolved_fid
            };

            let Some(fid) = fid_opt else {
                continue;
            };
            self.bind_script_fallback(fonts, *b"Zyyy", fid, false);
            let all_seen: Vec<[u8; 4]> = self.seen_concrete_scripts.iter().copied().collect();
            for tag in all_seen {
                self.bind_script_fallback(fonts, tag, fid, false);
            }
            for &rs in &run_scripts {
                self.bind_script_fallback(fonts, rs, fid, false);
            }
        }
    }
}

fn any_script_fallback_covers(
    fonts: &mut FontContext,
    script_fallback_fids: &HashMap<[u8; 4], Vec<parley::fontique::FamilyId>>,
    tag: [u8; 4],
    ch: char,
) -> bool {
    let Some(fids) = script_fallback_fids.get(&tag) else {
        return false;
    };
    fids.iter().any(|&fid| family_covers_char(fonts, fid, ch))
}

fn family_covers_char(fonts: &mut FontContext, fid: parley::fontique::FamilyId, ch: char) -> bool {
    let Some(family) = fonts.collection.family(fid) else {
        return false;
    };
    let Some(info) = family.default_font() else {
        return false;
    };
    let Some(blob) = info.load(Some(&mut fonts.source_cache)) else {
        return false;
    };
    let Ok(font) = FontRef::from_index(blob.data(), info.index()) else {
        return false;
    };
    font.charmap().map(ch).is_some_and(|gid| gid.to_u32() != 0)
}

fn icu_script_to_iso_tag(
    script: IcuScript,
    names: icu_properties::PropertyNamesShortBorrowed<'static, IcuScript>,
) -> [u8; 4] {
    if let Some(short) = names.get(script) {
        let bytes = short.as_bytes();
        if bytes.len() == 4 {
            return [bytes[0], bytes[1], bytes[2], bytes[3]];
        }
    }
    *b"Zzzz"
}

fn single_face_needs_family_override(bytes: &[u8], canonical_name: &str) -> bool {
    let Ok(font) = FontRef::from_index(bytes, 0) else {
        return false;
    };
    let Ok(name_table) = font.name() else {
        return false;
    };
    let mut typographic: Option<String> = None;
    let mut legacy: Option<String> = None;
    for rec in name_table.name_record() {
        let id = rec.name_id.get();
        if id != skrifa::string::StringId::TYPOGRAPHIC_FAMILY_NAME
            && id != skrifa::string::StringId::FAMILY_NAME
        {
            continue;
        }
        let Ok(s) = rec.string(name_table.string_data()) else {
            continue;
        };
        let text: String = s.chars().collect();
        if text.is_empty() {
            continue;
        }
        let is_english = rec.language_id.get() == 0x0409 || rec.language_id.get() == 0;
        if id == skrifa::string::StringId::TYPOGRAPHIC_FAMILY_NAME {
            if is_english || typographic.is_none() {
                typographic = Some(text);
            }
        } else if is_english || legacy.is_none() {
            legacy = Some(text);
        }
    }
    let embedded = typographic.or(legacy);
    embedded.is_some_and(|name| !name.eq_ignore_ascii_case(canonical_name))
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use parley::PositionedLayoutItem;

    use super::*;
    use crate::assets::{FontAsset, TextAssets};
    use crate::text::{TextShaper, TextStyle};

    #[test]
    fn dynamic_system_font_provider_handles_aliases_ascii_fallback_whitelist_and_same_page_scripts()
    {
        let tmp_dir =
            std::env::temp_dir().join(format!("zenui-dyn-font-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&tmp_dir);
        let tuffy_path = tmp_dir.join("tuffy.ttf");
        let mono_emoji_path = tmp_dir.join("emoji_mono.ttf");
        std::fs::write(&tuffy_path, zenui_test_support::TUFFY).expect("write tuffy fixture");
        std::fs::write(&mono_emoji_path, zenui_test_support::COLOR_EMOJI_MONO)
            .expect("write mono emoji fixture");

        struct MockProvider {
            tuffy: PathBuf,
            emoji_mono: PathBuf,
            fallback_queries: Mutex<Vec<String>>,
        }

        impl SystemFontProvider for MockProvider {
            fn resolve_family(&self, family_name: &str) -> Option<SystemFontFamilyFiles> {
                if family_name == "微软雅黑" || family_name.eq_ignore_ascii_case("Tuffy") {
                    Some(SystemFontFamilyFiles {
                        canonical_name: "Tuffy".to_owned(),
                        files: vec![SystemFontFileRef {
                            path: self.tuffy.clone(),
                            index: 0,
                        }],
                    })
                } else {
                    None
                }
            }

            fn resolve_generic(
                &self,
                _generic: SystemGenericFamily,
            ) -> Option<SystemFontFamilyFiles> {
                None
            }

            fn resolve_fallback_for_text(
                &self,
                text: &str,
                _locale: Option<&str>,
            ) -> Option<SystemFontFamilyFiles> {
                self.fallback_queries
                    .lock()
                    .expect("lock")
                    .push(text.to_owned());
                if text == "\u{0400}" {
                    // 返回不含 U+04FF 的字体，确认同页 0x0400..0x04FF 不会误跳过 U+04FF 查询。
                    Some(SystemFontFamilyFiles {
                        canonical_name: "ZenUI Color Mono".to_owned(),
                        files: vec![SystemFontFileRef {
                            path: self.emoji_mono.clone(),
                            index: 0,
                        }],
                    })
                } else {
                    Some(SystemFontFamilyFiles {
                        canonical_name: "Tuffy".to_owned(),
                        files: vec![SystemFontFileRef {
                            path: self.tuffy.clone(),
                            index: 0,
                        }],
                    })
                }
            }

            fn enumerate_system_families(&self) -> Vec<String> {
                vec!["MockSysConsolas".to_owned(), "微软雅黑".to_owned()]
            }
        }

        let provider = Arc::new(MockProvider {
            tuffy: tuffy_path.clone(),
            emoji_mono: mono_emoji_path.clone(),
            fallback_queries: Mutex::new(Vec::new()),
        });

        // 1. 本地化主家族别名（"微软雅黑" -> "Tuffy"）在 TextAssets::with_system_fallback(true)
        //    下可成功构造、注入白名单并正确整形非零字形。
        let alias_assets = TextAssets::new("微软雅黑")
            .with_font(FontAsset::new(zenui_test_support::COLOR_EMOJI_MONO))
            .with_system_fallback(true);
        let mut alias_shaper =
            TextShaper::with_assets_and_provider(alias_assets, Some(provider.clone()))
                .expect("localized alias primary must succeed with dynamic provider");
        let reg = alias_shaper
            .registered_fonts()
            .expect("TextAssets exposes registered_fonts");
        assert!(reg.iter().any(|n| n == "MockSysConsolas"));
        assert!(reg.iter().any(|n| n == "微软雅黑"));
        assert!(reg.iter().any(|n| n == "Tuffy"));

        let shaped_alias = alias_shaper.shape("B", 120.0, TextStyle::DEFAULT);
        let mut alias_gids = Vec::new();
        let mut alias_uses_tuffy = true;
        for line in shaped_alias.layout().lines() {
            for item in line.items() {
                if let PositionedLayoutItem::GlyphRun(gr) = item {
                    if gr.run().font().data.as_ref() != zenui_test_support::TUFFY {
                        alias_uses_tuffy = false;
                    }
                    alias_gids.extend(gr.positioned_glyphs().map(|g| g.id));
                }
            }
        }
        assert!(!alias_gids.is_empty());
        assert!(
            alias_gids.iter().all(|&gid| gid != 0) && alias_uses_tuffy,
            "localized alias must shape 'B' via resolved Tuffy face, got {alias_gids:?}"
        );

        // 2. 应用主字体不含 ASCII 'B'（ZenUI Color Mono 仅覆盖 U+0020/U+0041/emoji）时，
        //    启用 system_fallback 必须经动态提供器回退到 Tuffy。
        let no_ascii_assets = TextAssets::new("ZenUI Color Mono")
            .with_font(FontAsset::new(zenui_test_support::COLOR_EMOJI_MONO))
            .with_system_fallback(true);
        let mut ascii_shaper =
            TextShaper::with_assets_and_provider(no_ascii_assets, Some(provider.clone()))
                .expect("asset without ASCII 'B' constructs");
        let shaped_b = ascii_shaper.shape("B", 120.0, TextStyle::DEFAULT);
        let mut b_gids = Vec::new();
        let mut b_faces_match_tuffy = true;
        for line in shaped_b.layout().lines() {
            for item in line.items() {
                if let PositionedLayoutItem::GlyphRun(gr) = item {
                    if gr.run().font().data.as_ref() != zenui_test_support::TUFFY {
                        b_faces_match_tuffy = false;
                    }
                    b_gids.extend(gr.positioned_glyphs().map(|g| g.id));
                }
            }
        }
        assert!(!b_gids.is_empty());
        assert!(
            b_gids.iter().all(|&gid| gid != 0),
            "ASCII 'B' must fall back to system font instead of .notdef, got {b_gids:?}"
        );
        assert!(
            b_faces_match_tuffy,
            "ASCII 'B' fallback must use MockProvider's TUFFY bytes rather than parley/system OS fonts"
        );

        // 2b. 负例对照：空提供器在启用 `with_system_fallback(true)` 时不得绕过提供器借 `parley/system` 偷取 OS 字体。
        struct EmptyProvider;
        impl SystemFontProvider for EmptyProvider {
            fn resolve_family(&self, _: &str) -> Option<SystemFontFamilyFiles> {
                None
            }
            fn resolve_generic(&self, _: SystemGenericFamily) -> Option<SystemFontFamilyFiles> {
                None
            }
            fn resolve_fallback_for_text(
                &self,
                _: &str,
                _: Option<&str>,
            ) -> Option<SystemFontFamilyFiles> {
                None
            }
        }
        let empty_assets = TextAssets::new("ZenUI Color Mono")
            .with_font(FontAsset::new(zenui_test_support::COLOR_EMOJI_MONO))
            .with_system_fallback(true);
        let mut empty_shaper =
            TextShaper::with_assets_and_provider(empty_assets, Some(Arc::new(EmptyProvider)))
                .expect("empty provider constructs");
        let empty_shaped = empty_shaper.shape("B", 120.0, TextStyle::DEFAULT);
        let mut empty_gids = Vec::new();
        let mut empty_used_only_bundled = true;
        for line in empty_shaped.layout().lines() {
            for item in line.items() {
                if let PositionedLayoutItem::GlyphRun(gr) = item {
                    if gr.run().font().data.as_ref() != zenui_test_support::COLOR_EMOJI_MONO {
                        empty_used_only_bundled = false;
                    }
                    empty_gids.extend(gr.positioned_glyphs().map(|g| g.id));
                }
            }
        }
        assert!(
            empty_used_only_bundled && !empty_gids.is_empty() && empty_gids.iter().all(|&g| g == 0),
            "EmptyProvider must keep 'B' on bundled .notdef without leaking parley/system OS fonts, got {empty_gids:?}"
        );

        // 3. 同一 256-码位页（Cyrillic 0x0400 与 0x04FF）首字体未覆盖第二字符时，必须继续查询宿主。
        provider.fallback_queries.lock().expect("lock").clear();
        let _ = ascii_shaper.shape("\u{0400}\u{04FF}", 120.0, TextStyle::DEFAULT);
        let queried = provider.fallback_queries.lock().expect("lock").clone();
        assert!(
            queried.iter().any(|q| q == "\u{0400}") && queried.iter().any(|q| q == "\u{04FF}"),
            "same 256-codepoint page must still query provider for uncovered codepoint, got {queried:?}"
        );

        // 4. 先解析 Common 字符（如 `⟶`）绑定到 `common_fallback_fids`，再遇新具体脚本（如 `α`），
        //    不得抢占新脚本首位或短路具体脚本主回退查询。
        provider.fallback_queries.lock().expect("lock").clear();
        let _ = ascii_shaper.shape("\u{27F6}", 120.0, TextStyle::DEFAULT);
        let _ = ascii_shaper.shape("α", 120.0, TextStyle::DEFAULT);
        let q_after_common = provider.fallback_queries.lock().expect("lock").clone();
        assert!(
            q_after_common.iter().any(|q| q == "α"),
            "Common fallback must not hijack or short-circuit newly seen concrete script query: {q_after_common:?}"
        );

        // 5. 仅大小写差异的家族名（"tuffy" -> "Tuffy"）在捆绑字体、未预热系统族与已预热通用族下均须归一化通过。
        let lower_bundled = TextAssets::new("tuffy")
            .with_font(FontAsset::new(zenui_test_support::TUFFY))
            .with_system_fallback(false);
        let mut lower_bundled_shaper = TextShaper::with_assets_and_provider(lower_bundled, None)
            .expect("case-only bundled primary must succeed");
        let lb_shaped = lower_bundled_shaper.shape("B", 120.0, TextStyle::DEFAULT);
        assert!(
            lb_shaped
                .layout()
                .lines()
                .flat_map(|l| l.items())
                .filter_map(|it| match it {
                    PositionedLayoutItem::GlyphRun(gr) => Some(gr),
                    _ => None,
                })
                .all(|gr| gr.run().font().data.as_ref() == zenui_test_support::TUFFY)
        );

        let lower_sys = TextAssets::new("tuffy")
            .with_font(FontAsset::new(zenui_test_support::COLOR_EMOJI_MONO))
            .with_system_fallback(true);
        let mut lower_sys_shaper =
            TextShaper::with_assets_and_provider(lower_sys, Some(provider.clone()))
                .expect("case-only system primary must succeed with dynamic provider");
        let ls_shaped = lower_sys_shaper.shape("B", 120.0, TextStyle::DEFAULT);
        assert!(
            ls_shaped
                .layout()
                .lines()
                .flat_map(|l| l.items())
                .filter_map(|it| match it {
                    PositionedLayoutItem::GlyphRun(gr) => Some(gr),
                    _ => None,
                })
                .all(|gr| gr.run().font().data.as_ref() == zenui_test_support::TUFFY)
        );

        struct PrimedCaseProvider {
            tuffy: PathBuf,
            generic_queries: Mutex<Vec<SystemGenericFamily>>,
        }
        impl SystemFontProvider for PrimedCaseProvider {
            fn resolve_family(&self, family_name: &str) -> Option<SystemFontFamilyFiles> {
                if family_name.eq_ignore_ascii_case("Tuffy") {
                    Some(SystemFontFamilyFiles {
                        canonical_name: "Tuffy".to_owned(),
                        files: vec![SystemFontFileRef {
                            path: self.tuffy.clone(),
                            index: 0,
                        }],
                    })
                } else {
                    None
                }
            }
            fn resolve_generic(
                &self,
                generic: SystemGenericFamily,
            ) -> Option<SystemFontFamilyFiles> {
                self.generic_queries.lock().expect("lock").push(generic);
                if generic == SystemGenericFamily::SansSerif {
                    self.resolve_family("Tuffy")
                } else {
                    None
                }
            }
            fn resolve_fallback_for_text(
                &self,
                _: &str,
                _: Option<&str>,
            ) -> Option<SystemFontFamilyFiles> {
                None
            }
        }
        let primed_provider = Arc::new(PrimedCaseProvider {
            tuffy: tuffy_path.clone(),
            generic_queries: Mutex::new(Vec::new()),
        });
        let primed_lower = TextAssets::new("tuffy")
            .with_font(FontAsset::new(zenui_test_support::COLOR_EMOJI_MONO))
            .with_system_fallback(true);
        let _primed_shaper =
            TextShaper::with_assets_and_provider(primed_lower, Some(primed_provider.clone()))
                .expect("primed generic family queried with lowercase alias must succeed");
        let missing_assets = TextAssets::new("missing-font-case-test")
            .with_font(FontAsset::new(zenui_test_support::COLOR_EMOJI_MONO))
            .with_system_fallback(true);
        assert!(
            TextShaper::with_assets_and_provider(missing_assets, Some(primed_provider.clone()))
                .is_err(),
            "unknown primary must still return UnknownPrimaryFamily"
        );

        // 6. `ui-serif` 保持与 Windows DirectWrite 默认表一致透传，不触发多余 `Serif` 通用族查询。
        assert!(SystemGenericFamily::from_css(GenericFontFamily::UiSerif).is_none());
        primed_provider
            .generic_queries
            .lock()
            .expect("lock")
            .clear();
        let mut ui_serif_state = DynamicSystemFontState::new(primed_provider.clone());
        let mut ui_serif_fonts = FontContext {
            collection: parley::fontique::Collection::new(parley::fontique::CollectionOptions {
                shared: false,
                system_fonts: false,
            }),
            source_cache: Default::default(),
        };
        ui_serif_state.prime_default_families(&mut ui_serif_fonts);
        primed_provider
            .generic_queries
            .lock()
            .expect("lock")
            .clear();
        let ui_serif_fid = FontFamilyId::try_intern("ui-serif").expect("intern ui-serif");
        ui_serif_state.ensure_for_run(&mut ui_serif_fonts, ui_serif_fid, "A", &[]);
        assert!(
            primed_provider
                .generic_queries
                .lock()
                .expect("lock")
                .is_empty(),
            "ui-serif must not trigger wasted resolve_generic(Serif) calls"
        );

        // 7. 启动字体不可用回退路径注入动态提供器时，即使 feature 统一打开 `system-fonts` 也不泄露 OS 字体。
        #[cfg(windows)]
        {
            let mut fallback_shaper =
                TextShaper::new_windows_without_boot(Some(Arc::new(EmptyProvider)));
            assert!(
                fallback_shaper
                    .fonts
                    .collection
                    .family_names()
                    .next()
                    .is_none(),
                "new_windows_without_boot with EmptyProvider must not scan OS fonts via parley/system"
            );
        }

        // 8. 启动快路径遇未覆盖字重触发 `load_system_fonts_now` 且动态提供器全部返回 None 时，
        //    必须保留原有启动字体集合并继续正常整形拉丁文本，绝不清空成无字体集合。
        #[cfg(windows)]
        {
            let mut boot_shaper = TextShaper::new_windows(
                Arc::from([] as [String; 0]),
                Some(Arc::new(EmptyProvider)),
            );
            if boot_shaper.system_fonts_deferred {
                let mut light_style = crate::text::TextStyle::DEFAULT;
                light_style.weight = 300;
                let shaped_light = boot_shaper.shape("Hello", 400.0, light_style);
                assert!(
                    !boot_shaper.system_fonts_deferred,
                    "weight 300 must trigger load_system_fonts_now upgrade"
                );
                assert!(
                    boot_shaper.fonts.collection.family_names().next().is_some(),
                    "failed dynamic provider must preserve working boot fonts"
                );
                assert!(
                    shaped_light.layout().width() > 0.0,
                    "Latin text must still shape with nonzero width after empty provider upgrade"
                );
                let shaped_default =
                    boot_shaper.shape("Hello", 400.0, crate::text::TextStyle::DEFAULT);
                assert!(
                    shaped_default.layout().width() > 0.0,
                    "subsequent default-weight text must keep shaping cleanly"
                );
            }

            // 9. 部分动态提供器仅返回 `Emoji` 而不返回 `SystemUi`/`SansSerif`/`"A"` 回退时，
            //    升级必须保留既有启动拉丁字体并将 `Emoji` 增量合并进同一集合，绝不丢弃 Segoe UI。
            struct EmojiOnlyProvider {
                emoji_path: PathBuf,
            }
            impl SystemFontProvider for EmojiOnlyProvider {
                fn resolve_family(&self, _name: &str) -> Option<SystemFontFamilyFiles> {
                    None
                }
                fn resolve_generic(
                    &self,
                    generic: SystemGenericFamily,
                ) -> Option<SystemFontFamilyFiles> {
                    if generic == SystemGenericFamily::Emoji {
                        Some(SystemFontFamilyFiles {
                            canonical_name: "Tuffy".to_owned(),
                            files: vec![SystemFontFileRef {
                                path: self.emoji_path.clone(),
                                index: 0,
                            }],
                        })
                    } else {
                        None
                    }
                }
                fn resolve_fallback_for_text(
                    &self,
                    _text: &str,
                    _locale: Option<&str>,
                ) -> Option<SystemFontFamilyFiles> {
                    None
                }
            }
            let mut partial_shaper = TextShaper::new_windows(
                Arc::from([] as [String; 0]),
                Some(Arc::new(EmojiOnlyProvider {
                    emoji_path: tuffy_path.clone(),
                })),
            );
            if partial_shaper.system_fonts_deferred {
                let mut light_style = crate::text::TextStyle::DEFAULT;
                light_style.weight = 300;
                let _ = partial_shaper.shape("你好", 400.0, light_style);
                assert!(
                    !partial_shaper.system_fonts_deferred,
                    "CJK + weight 300 must trigger lazy upgrade"
                );
                let families: Vec<String> = partial_shaper
                    .fonts
                    .collection
                    .family_names()
                    .map(str::to_owned)
                    .collect();
                assert!(
                    families.iter().any(|f| f.eq_ignore_ascii_case("Segoe UI")),
                    "partial Emoji-only provider must preserve boot Segoe UI, got {families:?}"
                );
                assert!(
                    families.iter().any(|f| f.eq_ignore_ascii_case("Tuffy")),
                    "partial Emoji-only provider must also merge its Emoji family, got {families:?}"
                );
                let shaped_latin =
                    partial_shaper.shape("Hello", 400.0, crate::text::TextStyle::DEFAULT);
                assert!(
                    shaped_latin.layout().width() > 0.0,
                    "default Latin text must still shape after partial provider upgrade"
                );
            }
        }

        // 10. 空提供器连续调用 `prime_default_families` 始终返回 `false`，
        //     且 12,000 个独立 CJK Extension B 字符收集去重为 O(N) 线性时间（不退化为 O(N^2)）。
        {
            struct EmptyProvider;
            impl SystemFontProvider for EmptyProvider {
                fn resolve_family(&self, _name: &str) -> Option<SystemFontFamilyFiles> {
                    None
                }
                fn resolve_generic(
                    &self,
                    _generic: SystemGenericFamily,
                ) -> Option<SystemFontFamilyFiles> {
                    None
                }
                fn resolve_fallback_for_text(
                    &self,
                    _text: &str,
                    _locale: Option<&str>,
                ) -> Option<SystemFontFamilyFiles> {
                    None
                }
            }
            let mut empty_fonts = FontContext {
                collection: parley::fontique::Collection::new(
                    parley::fontique::CollectionOptions {
                        shared: false,
                        system_fonts: false,
                    },
                ),
                source_cache: Default::default(),
            };
            let mut empty_state = DynamicSystemFontState::new(Arc::new(EmptyProvider));
            assert!(!empty_state.prime_default_families(&mut empty_fonts));
            assert!(
                !empty_state.prime_default_families(&mut empty_fonts),
                "second call on empty provider must still report false"
            );
            let distinct_cjk: String = (0x20000_u32..0x20000_u32 + 12_000)
                .filter_map(char::from_u32)
                .collect();
            let start = std::time::Instant::now();
            empty_state.ensure_for_run(
                &mut empty_fonts,
                FontFamilyId::DEFAULT_SANS,
                &distinct_cjk,
                &[],
            );
            assert!(
                start.elapsed() < std::time::Duration::from_secs(5),
                "12,000 distinct CJK Extension B chars must finish in linear time, took {:?}",
                start.elapsed()
            );
        }

        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
