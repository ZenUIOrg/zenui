//! 应用提供的文本资产：固定字体、主家族、回退链、系统回退与分词语料。
//!
//! 资产在 [`crate::SceneCache::with_text_assets`] 构造时注册并校验；错误不会
//! 推迟到绘制。没有配置资产时，缓存沿用系统字体集合（[`crate::SceneCache::new`]）。

use std::borrow::Cow;
use std::error::Error;
use std::fmt;
use std::sync::Arc;

use parley::fontique::{Blob, Collection, CollectionOptions};
use parley::{DictionaryProvider, FontContext, FontFamilyName};

use crate::text::HyphenationProvider;

/// 随应用分发的一份字体字节。
///
/// 字节原样保存在内存中；同一份 [`FontAsset`] 克隆后共享同一份数据。
#[derive(Clone, Debug)]
pub struct FontAsset {
    data: Blob<u8>,
}

impl FontAsset {
    /// 从字体文件字节构造资产；解析与注册推迟到缓存构造。
    #[must_use]
    pub fn new(data: impl AsRef<[u8]>) -> Self {
        Self {
            data: Blob::new(Arc::new(data.as_ref().to_vec())),
        }
    }

    /// 零拷贝接管已分配的字体字节缓冲，避免大字体文件（如 CJK）启动时二次复制。
    #[must_use]
    pub fn from_vec(data: Vec<u8>) -> Self {
        Self {
            data: Blob::new(Arc::new(data)),
        }
    }
}

/// 一次缓存构造使用的字体与分词语料。
///
/// 主家族与有序回退家族构成传给 Parley 的家族列表；`system_fallback` 默认关闭，
/// 此时集合只含配置的字体，已覆盖的文本不会回退到系统字体。分词语料通过
/// Parley 的 [`DictionaryProvider`] 提供；配置后编译进二进制的 ICU4X 词典不再
/// 参与分词，因此 provider 必须覆盖应用用到的复杂脚本（[ADR-0020]）。
///
/// [ADR-0020]: https://github.com/ZenUIOrg/zenui/blob/main/docs/adr/0020-application-segmentation-data.md
#[derive(Clone)]
pub struct TextAssets {
    fonts: Vec<FontAsset>,
    primary: String,
    fallbacks: Vec<String>,
    system_fallback: bool,
    dictionary: Option<Arc<dyn DictionaryProvider>>,
    hyphenator: Option<Arc<dyn HyphenationProvider>>,
}

impl fmt::Debug for TextAssets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TextAssets")
            .field("fonts", &self.fonts)
            .field("primary", &self.primary)
            .field("fallbacks", &self.fallbacks)
            .field("system_fallback", &self.system_fallback)
            .field("dictionary", &self.dictionary.is_some())
            .field("hyphenator", &self.hyphenator.is_some())
            .finish()
    }
}

impl TextAssets {
    /// 以主家族名开始构造；至少还需要一个 [`Self::with_font`]。
    #[must_use]
    pub fn new(primary: impl Into<String>) -> Self {
        Self {
            fonts: Vec::new(),
            primary: primary.into(),
            fallbacks: Vec::new(),
            system_fallback: false,
            dictionary: None,
            hyphenator: None,
        }
    }

    /// 追加一份字体资产；注册顺序不影响家族选择。
    #[must_use]
    pub fn with_font(mut self, font: FontAsset) -> Self {
        self.fonts.push(font);
        self
    }

    /// 追加一个回退家族；按调用顺序排在主家族之后。
    #[must_use]
    pub fn with_fallback_family(mut self, family: impl Into<String>) -> Self {
        self.fallbacks.push(family.into());
        self
    }

    /// 是否允许回退到系统字体；默认关闭。
    ///
    /// 在关闭 `zenui-render/system-fonts` 特性（例如 `zenui-windows` 默认配置）的构建中，
    /// 启用系统字体回退需配合宿主动态提供器（经 `SceneCache::with_text_assets_and_provider`
    /// 或 `HostConfig::with_text_assets` 自动注入）；未开启该特性且未注入提供器时集合无系统字体源。
    #[must_use]
    pub fn with_system_fallback(mut self, enabled: bool) -> Self {
        self.system_fallback = enabled;
        self
    }

    /// 用应用提供的分词语料替换编译进二进制的 ICU4X 词典。
    ///
    /// provider 必须同时实现自动与扩展两个词典 marker；它的版本要与 Parley 的
    /// `icu_segmenter` 兼容。除 `IdentifierNotFound` 外的加载错误会在布局期间
    /// panic，因此覆盖应用用到的复杂脚本是调用方的责任（[ADR-0020]）。
    ///
    /// [ADR-0020]: https://github.com/ZenUIOrg/zenui/blob/main/docs/adr/0020-application-segmentation-data.md
    #[must_use]
    pub fn with_dictionary_provider(mut self, provider: Arc<dyn DictionaryProvider>) -> Self {
        self.dictionary = Some(provider);
        self
    }

    /// 注入自定义自动断词连字符提供器，用于覆盖内置英文 Liang 规则或扩展多语言词典。
    ///
    /// 未配置时，启用 `hyphenation-en` 特性后 `hyphens: auto` 对英文单词使用内置纯 Rust Liang 引擎；
    /// 关闭该特性或遇到未覆盖脚本时，按 CSS Text 3 规范优雅降级为 `hyphens: manual`（仅响应显式软连字符 `\u{00AD}`）。
    #[must_use]
    pub fn with_hyphenation_provider(mut self, provider: Arc<dyn HyphenationProvider>) -> Self {
        self.hyphenator = Some(provider);
        self
    }
}

/// 文本资产在缓存构造期的显式失败。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TextAssetError {
    /// 没有提供任何字体资产。
    NoFonts,
    /// 第 `index` 份资产没有字节。
    MissingFont {
        /// 资产在构造 [`TextAssets`] 时的顺序。
        index: usize,
    },
    /// 第 `index` 份资产不是受支持的 sfnt、OpenType 或字体集合容器。
    UnsupportedFont {
        /// 资产在构造 [`TextAssets`] 时的顺序。
        index: usize,
    },
    /// 第 `index` 份资产没有注册出任何可用家族；容器可能损坏或缺少名称表。
    NoUsableFamily {
        /// 资产在构造 [`TextAssets`] 时的顺序。
        index: usize,
    },
    /// 主家族没有出现在已注册的家族里。
    UnknownPrimaryFamily {
        /// 配置的主家族名。
        family: String,
    },
    /// 回退家族没有出现在已注册的家族里。
    UnknownFallbackFamily {
        /// 配置的回退家族名。
        family: String,
    },
}

impl fmt::Display for TextAssetError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoFonts => f.write_str("text assets configure no font"),
            Self::MissingFont { index } => write!(f, "font asset {index} has no bytes"),
            Self::UnsupportedFont { index } => {
                write!(
                    f,
                    "font asset {index} is not a supported sfnt, OpenType or collection file"
                )
            }
            Self::NoUsableFamily { index } => {
                write!(f, "font asset {index} exposes no usable font family")
            }
            Self::UnknownPrimaryFamily { family } => {
                write!(f, "the primary font family {family:?} is not registered")
            }
            Self::UnknownFallbackFamily { family } => {
                write!(f, "the fallback font family {family:?} is not registered")
            }
        }
    }
}

impl Error for TextAssetError {}

/// 资产构造出的字体上下文；由 `TextShaper` 持有。
pub(crate) struct TextFonts {
    pub(crate) context: FontContext,
    pub(crate) families: Vec<FontFamilyName<'static>>,
    pub(crate) registered_families: Arc<[String]>,
    pub(crate) dictionary: Option<Arc<dyn DictionaryProvider>>,
    pub(crate) hyphenator: Option<Arc<dyn HyphenationProvider>>,
    pub(crate) system_fallback: bool,
}

impl TextAssets {
    /// 注册字体、校验家族并构造字体上下文；在启用 `system_fallback` 且宿主提供动态字体解析器时，
    /// 允许按需解析应用主/回退族中引用的系统字体。
    pub(crate) fn into_fonts_with_provider(
        self,
        dynamic_fonts: Option<&mut crate::text::DynamicSystemFontState>,
    ) -> Result<TextFonts, TextAssetError> {
        if self.fonts.is_empty() {
            return Err(TextAssetError::NoFonts);
        }
        let mut collection = Collection::new(CollectionOptions {
            // 集合只在创建缓存的线程上使用；共享层没有收益。
            // 注入动态 `SystemFontProvider` 时关闭 `parley/system` 全量扫描，避免 workspace
            // feature 统一打开 `zenui-render/system-fonts` 时绕过提供器或触发全量 DirectWrite 枚举。
            shared: false,
            system_fonts: self.system_fallback && dynamic_fonts.is_none(),
        });
        for (index, font) in self.fonts.iter().enumerate() {
            let bytes = font.data.as_ref();
            if bytes.is_empty() {
                return Err(TextAssetError::MissingFont { index });
            }
            if !has_supported_signature(bytes) {
                return Err(TextAssetError::UnsupportedFont { index });
            }
            if collection
                .register_fonts(font.data.clone(), None)
                .is_empty()
            {
                return Err(TextAssetError::NoUsableFamily { index });
            }
        }

        let mut context = FontContext {
            collection,
            source_cache: Default::default(),
        };
        let mut dyn_state_opt = if self.system_fallback {
            dynamic_fonts
        } else {
            None
        };
        let mut system_family_names: Vec<String> = Vec::new();
        if let Some(dyn_state) = dyn_state_opt.as_deref_mut() {
            let bundled_names: Vec<String> = context
                .collection
                .family_names()
                .map(str::to_owned)
                .collect();
            dyn_state.mark_bundled_families(bundled_names.iter().map(String::as_str));
            dyn_state.set_asset_ascii_fallback(true);
            dyn_state.prime_default_families(&mut context);
            for name in std::iter::once(self.primary.as_str())
                .chain(self.fallbacks.iter().map(String::as_str))
            {
                let _ = dyn_state.resolve_and_register_named(&mut context, name);
            }
            system_family_names = dyn_state.provider().enumerate_system_families();
        }

        let collection_names: Vec<String> = context
            .collection
            .family_names()
            .map(str::to_owned)
            .collect();

        let mut resolve_registered = |requested: &str| -> Option<String> {
            if collection_names.iter().any(|name| name == requested) {
                return Some(requested.to_owned());
            }
            if let Some(fid) = context.collection.family_id(requested)
                && let Some(family) = context.collection.family(fid)
            {
                let canonical = family.name();
                if collection_names.iter().any(|name| name == canonical) {
                    return Some(canonical.to_owned());
                }
            }
            let canonical = dyn_state_opt
                .as_deref()
                .and_then(|d| d.canonical_alias(requested))?;
            collection_names
                .iter()
                .any(|name| name == canonical)
                .then(|| canonical.to_owned())
        };

        let Some(primary_parley) = resolve_registered(&self.primary) else {
            return Err(TextAssetError::UnknownPrimaryFamily {
                family: self.primary,
            });
        };
        let mut fallback_parley = Vec::with_capacity(self.fallbacks.len());
        for family in &self.fallbacks {
            let Some(resolved_name) = resolve_registered(family) else {
                return Err(TextAssetError::UnknownFallbackFamily {
                    family: family.clone(),
                });
            };
            fallback_parley.push(resolved_name);
        }

        let mut available = collection_names;
        if self.system_fallback {
            let mut seen: std::collections::HashSet<String> = available.iter().cloned().collect();
            for name in system_family_names
                .into_iter()
                .chain(std::iter::once(self.primary))
                .chain(self.fallbacks)
            {
                if seen.insert(name.clone()) {
                    available.push(name);
                }
            }
        }

        let mut families = Vec::with_capacity(1 + fallback_parley.len());
        families.push(FontFamilyName::Named(Cow::Owned(primary_parley)));
        families.extend(
            fallback_parley
                .into_iter()
                .map(|name| FontFamilyName::Named(Cow::Owned(name))),
        );

        Ok(TextFonts {
            context,
            families,
            registered_families: Arc::from(available),
            dictionary: self.dictionary,
            hyphenator: self.hyphenator,
            system_fallback: self.system_fallback,
        })
    }
}

/// 受支持的 sfnt 容器签名；字体集合也以 `ttcf` 开头。
const FONT_SIGNATURES: [[u8; 4]; 5] = [
    [0x00, 0x01, 0x00, 0x00],
    *b"OTTO",
    *b"true",
    *b"typ1",
    *b"ttcf",
];

/// 字节是否以受支持的容器签名开头；签名之后的内容由字体扫描器判断。
fn has_supported_signature(bytes: &[u8]) -> bool {
    let Some(signature) = bytes.get(..4).and_then(|head| head.try_into().ok()) else {
        return false;
    };
    FONT_SIGNATURES.contains(&signature)
}
