//! 平台无关的动态按需系统字体提供契约与运行时按需注册缓存。
//!
//! 当目标平台关闭 `zenui-render/system-fonts`（例如 Windows 宿主避免在 PE 导入表静态链接
//! `dwrite.dll`）时，宿主经 [`SystemFontProvider`] 注入按需查询实现：启动阶段常规拉丁文本
//! 走零 DirectWrite 静态字形快路径，仅在首次遇到非覆盖字符、CJK、Emoji、非常规字重/样式或
//! 显式系统字体家族时由宿主动态加载系统字体引擎并返回精确的字体文件路径与回退映射，由本模块
//! 经 `fontique::Collection` 无 `unsafe` 注册与缓存。

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

use icu_properties::props::Script as IcuScript;
use icu_properties::{CodePointMapData, PropertyNamesShort};
use parley::fontique::{Blob, FallbackKey, FontInfoOverride, GenericFamily, Script};
use parley::{FontContext, FontFamilyName, InlineBox};
use skrifa::FontRef;
use skrifa::raw::TableProvider;
use std::borrow::Cow;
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
            GenericFontFamily::Serif | GenericFontFamily::UiSerif => Some(Self::Serif),
            GenericFontFamily::SansSerif => Some(Self::SansSerif),
            GenericFontFamily::Monospace => Some(Self::Monospace),
            GenericFontFamily::Cursive => Some(Self::Cursive),
            GenericFontFamily::Fantasy => Some(Self::Fantasy),
            GenericFontFamily::SystemUi => Some(Self::SystemUi),
            GenericFontFamily::Emoji => Some(Self::Emoji),
            GenericFontFamily::Math => Some(Self::Math),
            GenericFontFamily::FangSong => Some(Self::FangSong),
            // 与 `fontique` Windows DirectWrite 默认表对齐：`ui-sans-serif`/`ui-monospace`
            // 未单独映射，保持透传继续匹配后续字体栈项。
            GenericFontFamily::UiSansSerif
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
}

const MAX_CHECKED_FALLBACK_CHARS: usize = 4_096;
const MAX_RESOLVED_SCRIPT_PAGES: usize = 2_048;

/// 单个 `TextShaper` 实例持有的动态系统字体注册与去重缓存。
pub(crate) struct DynamicSystemFontState {
    provider: Arc<dyn SystemFontProvider>,
    loaded_paths: HashSet<PathBuf>,
    checked_override_faces: HashSet<(PathBuf, String)>,
    resolved_family_ids: HashSet<FontFamilyId>,
    resolved_generics_mask: u16,
    /// 按 `(script_tag, codepoint >> 8)` 256-码位页粒度去重具体脚本回退，兼顾
    /// CJK 大文本 O(1) 去重与 CJK Ext-B / 罕见拉丁扩展等多字体回退完整性。
    resolved_script_pages: HashSet<([u8; 4], u32)>,
    registered_script_fids: HashSet<([u8; 4], parley::fontique::FamilyId)>,
    checked_fallback_chars: HashSet<char>,
    /// 非英文别名或 DirectWrite 家族名到 `fontique` 已注册家族名的小写映射。
    family_aliases: HashMap<String, String>,
    /// 已尝试解析但缺失的家族名（小写），避免每帧重复查询宿主 COM。
    missing_families: HashSet<String>,
    defaults_primed: bool,
}

impl DynamicSystemFontState {
    pub(crate) fn new(provider: Arc<dyn SystemFontProvider>) -> Self {
        Self {
            provider,
            loaded_paths: HashSet::new(),
            checked_override_faces: HashSet::new(),
            resolved_family_ids: HashSet::new(),
            resolved_generics_mask: 0,
            resolved_script_pages: HashSet::new(),
            registered_script_fids: HashSet::new(),
            checked_fallback_chars: HashSet::new(),
            family_aliases: HashMap::new(),
            missing_families: HashSet::new(),
            defaults_primed: false,
        }
    }

    pub(crate) fn provider(&self) -> &dyn SystemFontProvider {
        self.provider.as_ref()
    }

    /// 首次从 Windows 启动子集升级到完整系统字体时预注册默认家族链：
    /// `Segoe UI`（`SystemUi`）、`Segoe UI Emoji`（`Emoji`）与 `Arial`（`SansSerif`）。
    pub(crate) fn prime_default_families(&mut self, fonts: &mut FontContext) {
        if self.defaults_primed {
            return;
        }
        self.defaults_primed = true;
        self.resolve_and_bind_generic(fonts, SystemGenericFamily::SystemUi);
        self.resolve_and_bind_generic(fonts, SystemGenericFamily::Emoji);
        self.resolve_and_bind_generic(fonts, SystemGenericFamily::SansSerif);
    }

    /// 按需确保本次整形请求的 `FontFamilyId` 与非 ASCII 文本所需系统字体均已注册进 `fonts`。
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
                        self.resolve_and_register_named(fonts, name);
                    }
                    FontFamilyItem::Generic(generic) => {
                        if let Some(sys_generic) = SystemGenericFamily::from_css(generic) {
                            self.resolve_and_bind_generic(fonts, sys_generic);
                        }
                    }
                }
            }
        }

        if !display.is_ascii() {
            self.ensure_fallbacks_for_text(fonts, display, inline_boxes);
        }
    }

    /// 若某请求家族名（例如中文系统上的 `"微软雅黑"`）在 `fontique` 中注册为其英文规范名，
    /// 返回映射后的已注册名称供 `parley_font_families` 使用。
    pub(crate) fn canonical_alias(&self, requested: &str) -> Option<&str> {
        let lower = requested.to_ascii_lowercase();
        self.family_aliases.get(&lower).map(String::as_str)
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
                if let Some(canonical) = dynamic_fonts.and_then(|d| d.canonical_alias(name)) {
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
    fn resolve_and_bind_generic(&mut self, fonts: &mut FontContext, generic: SystemGenericFamily) {
        let bit = generic.bit();
        if (self.resolved_generics_mask & bit) != 0 {
            return;
        }
        self.resolved_generics_mask |= bit;
        let Some(resolved) = self.provider.resolve_generic(generic) else {
            return;
        };
        if let Some(fid) = self.register_family_files(fonts, &resolved) {
            fonts
                .collection
                .set_generic_families(generic.to_fontique(), std::iter::once(fid));
        }
    }

    fn resolve_and_register_named(&mut self, fonts: &mut FontContext, requested: &str) {
        if fonts.collection.family_id(requested).is_some() {
            return;
        }
        let lower = requested.to_ascii_lowercase();
        if self.missing_families.contains(&lower) || self.family_aliases.contains_key(&lower) {
            return;
        }
        let Some(resolved) = self.provider.resolve_family(requested) else {
            self.missing_families.insert(lower);
            return;
        };
        if self.register_family_files(fonts, &resolved).is_some()
            && fonts.collection.family_id(requested).is_none()
            && fonts
                .collection
                .family_id(&resolved.canonical_name)
                .is_some()
        {
            self.family_aliases.insert(lower, resolved.canonical_name);
        }
    }

    /// 将宿主返回的字体文件按需注册进 `fonts.collection`，返回对应 `FamilyId`。
    ///
    /// - 常规 `.ttf`/`.otf`/`.ttc` 文件优先通过 `load_fonts_from_paths` 以延迟路径方式加载，
    ///   避免把 20 MiB 级 CJK `.ttc` 完整复制到堆上，并按路径去重；
    /// - 对与 DirectWrite 家族名不同的单面子家族文件（例如 `seguibl.ttf` 内嵌名可能为
    ///   `Segoe UI Black` 而在 DirectWrite 归属 `Segoe UI` 900 字重），补挂 `FontInfoOverride`
    ///   确保各字重与 `fontique` DirectWrite 后端完全一致。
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

        // 检查单面字体文件中是否有内嵌家族名与 DirectWrite 归属家族名不同的字重面（如 Black/Light），
        // 仅在确有差异时以 `FontInfoOverride` 补注进 `canonical_name`，确保 300/350/900 等字重完整匹配。
        for path in maybe_override_files {
            let ext_is_ttc = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("ttc") || e.eq_ignore_ascii_case("otc"));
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

        // 收集本段文本中出现的全部非 Common/Inherited 实际脚本，供 `Zyyy`/`Zinh` 字符共享回退锚点。
        let mut run_scripts: Vec<[u8; 4]> = Vec::new();
        let mut new_chars: Vec<(char, [u8; 4])> = Vec::new();
        for (byte_idx, ch) in display.char_indices() {
            if ch.is_ascii() || ch.is_control() || ch == '\u{00AD}' {
                continue;
            }
            if ch == '\u{FFFC}' && inline_boxes.iter().any(|b| b.index == byte_idx) {
                continue;
            }
            let icu_script = script_map.get(ch);
            let tag = icu_script_to_iso_tag(icu_script, script_names);
            if tag != *b"Zyyy" && tag != *b"Zinh" && tag != *b"Zzzz" && !run_scripts.contains(&tag)
            {
                run_scripts.push(tag);
            }
            if !self.checked_fallback_chars.contains(&ch) {
                if self.checked_fallback_chars.len() >= MAX_CHECKED_FALLBACK_CHARS {
                    self.checked_fallback_chars.clear();
                }
                self.checked_fallback_chars.insert(ch);
                new_chars.push((ch, tag));
            }
        }
        if new_chars.is_empty() {
            return;
        }
        if run_scripts.is_empty() {
            run_scripts.push(*b"Latn");
        }

        let mut buf = [0_u8; 4];
        for (ch, tag) in new_chars {
            let is_concrete_script = tag != *b"Zyyy" && tag != *b"Zinh" && tag != *b"Zzzz";
            let page_key = (tag, (ch as u32) >> 8);
            if is_concrete_script && self.resolved_script_pages.contains(&page_key) {
                continue;
            }
            let sample = ch.encode_utf8(&mut buf);
            let Some(resolved) = self.provider.resolve_fallback_for_text(sample, None) else {
                continue;
            };
            let Some(fid) = self.register_family_files(fonts, &resolved) else {
                continue;
            };
            if is_concrete_script {
                if self.resolved_script_pages.len() >= MAX_RESOLVED_SCRIPT_PAGES {
                    self.resolved_script_pages.clear();
                }
                self.resolved_script_pages.insert(page_key);
                if self.registered_script_fids.insert((tag, fid)) {
                    fonts.collection.append_fallbacks(
                        FallbackKey::new(Script::from_bytes(tag), None),
                        std::iter::once(fid),
                    );
                }
            } else {
                // Common/Inherited 字符（如 Emoji `⭐`/`🚀`、数学符号、全角标点）在 Parley
                // 分段时会被归并到邻近具体脚本（例如 `"Star ⭐"` 的 `Latn`）或保留为 `Zyyy`，
                // 追加到 `Zyyy` 与当前段落实际脚本的回退尾端即可无缝兜底且绝不覆盖主家族。
                if self.registered_script_fids.insert((*b"Zyyy", fid)) {
                    fonts.collection.append_fallbacks(
                        FallbackKey::new(Script::COMMON, None),
                        std::iter::once(fid),
                    );
                }
                for &rs in &run_scripts {
                    if self.registered_script_fids.insert((rs, fid)) {
                        fonts.collection.append_fallbacks(
                            FallbackKey::new(Script::from_bytes(rs), None),
                            std::iter::once(fid),
                        );
                    }
                }
            }
        }
    }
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
