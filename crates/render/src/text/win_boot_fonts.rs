//! Windows 启动期零 DirectWrite 扫描最小字体集（Segoe UI + Consolas）。
//!
//! 仅在首次创建默认系统 `TextShaper` 时读取一次本地 `%SystemRoot%\Fonts\` 下的
//! Segoe UI（Regular/Semibold/Bold × Normal/Italic）与 Consolas（Regular/Bold × Normal/Italic）
//! 静态字形文件并跨窗口共享；通用族映射严格对齐 `fontique` 的 Windows DirectWrite 默认表
//! （仅绑定 `SystemUi -> Segoe UI` 与 `Monospace -> Consolas`，不覆写 `SansSerif`/`Ui*`）。
//! 当遇到未覆盖字形（如 CJK、Emoji）、非常规字重/斜体/拉伸、非内置家族或可能由宿主安装的
//! 前缀族名时，由上层一次性切换至完整系统 `FontContext::new()`，确保启动快路径与全量系统集合
//! 100% 整形等价。

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use parley::fontique::{Blob, Collection, CollectionOptions, GenericFamily};
use parley::{FontContext, FontFamilyName};
use skrifa::{FontRef, MetadataProvider};
use zenui_style::cascade::FontStyleVal;

const SANS_400_N: usize = 0;
const SANS_600_N: usize = 1;
const SANS_700_N: usize = 2;
const SANS_400_I: usize = 3;
const SANS_600_I: usize = 4;
const SANS_700_I: usize = 5;

const MONO_400_N: usize = 0;
const MONO_700_N: usize = 1;
const MONO_400_I: usize = 2;
const MONO_700_I: usize = 3;

pub(super) struct WindowsBootFonts {
    sans: [Option<Blob<u8>>; 6],
    mono: [Option<Blob<u8>>; 4],
}

static BOOT_FONTS: OnceLock<Option<WindowsBootFonts>> = OnceLock::new();

fn load_boot_fonts() -> Option<WindowsBootFonts> {
    let sys_root = std::env::var_os("SystemRoot").unwrap_or_else(|| OsString::from(r"C:\Windows"));
    let fonts_dir = PathBuf::from(sys_root).join("Fonts");
    let read_blob = |name: &str| -> Option<Blob<u8>> {
        let bytes = std::fs::read(fonts_dir.join(name)).ok()?;
        if bytes.is_empty() || FontRef::from_index(&bytes, 0).is_err() {
            return None;
        }
        Some(Blob::new(Arc::new(bytes)))
    };

    // 必须存在常规字重 `segoeui.ttf`，否则回退标准 DirectWrite 全量枚举。
    let regular = read_blob("segoeui.ttf")?;
    let sans = [
        Some(regular),
        read_blob("seguisb.ttf"),
        read_blob("segoeuib.ttf"),
        read_blob("segoeuii.ttf"),
        read_blob("seguisbi.ttf"),
        read_blob("segoeuiz.ttf"),
    ];
    let mono = [
        read_blob("consola.ttf"),
        read_blob("consolab.ttf"),
        read_blob("consolai.ttf"),
        read_blob("consolaz.ttf"),
    ];
    Some(WindowsBootFonts { sans, mono })
}

pub(super) fn get() -> Option<&'static WindowsBootFonts> {
    BOOT_FONTS.get_or_init(load_boot_fonts).as_ref()
}

impl WindowsBootFonts {
    pub(super) fn build_context(&self) -> Option<(FontContext, bool)> {
        let mut collection = Collection::new(CollectionOptions {
            shared: false,
            system_fonts: false,
        });
        for blob in self.sans.iter().flatten() {
            collection.register_fonts(blob.clone(), None);
        }
        for blob in self.mono.iter().flatten() {
            collection.register_fonts(blob.clone(), None);
        }
        // 严格镜像 `fontique` 的 Windows DirectWrite 默认通用族映射：
        // `SystemUi -> Segoe UI`、`Monospace -> Consolas`，不将 `SansSerif`（DWrite 默认为 Arial）
        // 或未映射的 `UiSansSerif`/`UiMonospace` 篡改指向启动子集。
        // 若系统 `segoeui.ttf` 损坏导致未注册出 `Segoe UI` 家族，立即回退完整 DirectWrite 枚举。
        let sans_id = collection.family_id("Segoe UI")?;
        collection.set_generic_families(GenericFamily::SystemUi, std::iter::once(sans_id));
        let has_mono = if let Some(id) = collection.family_id("Consolas") {
            collection.set_generic_families(GenericFamily::Monospace, std::iter::once(id));
            true
        } else {
            false
        };
        Some((
            FontContext {
                collection,
                source_cache: Default::default(),
            },
            has_mono,
        ))
    }

    /// 返回按 CSS Fonts 4 规则与完整 DirectWrite 集合精确同面匹配的启动字形 blob；
    /// 若请求字重/样式可能落到未预载的静态字形面（如 Semilight 350、Black 900、Oblique 或缺失斜体），
    /// 返回 `None` 触发全量系统字体加载以保证 100% 整形等价。
    pub(super) fn face_for(
        &self,
        mono: bool,
        weight: u16,
        font_style: FontStyleVal,
    ) -> Option<&Blob<u8>> {
        let is_italic = match font_style {
            FontStyleVal::Normal => false,
            FontStyleVal::Italic => true,
            FontStyleVal::Oblique => return None,
        };
        if mono {
            // Windows 标准 Consolas 仅含 400 与 700 两档字重（正体/斜体各 2 面）；
            // 需确保该样式下 400 与 700 均已实际加载，避免缺面导致错误回退。
            let (reg_idx, bold_idx) = if is_italic {
                (MONO_400_I, MONO_700_I)
            } else {
                (MONO_400_N, MONO_700_N)
            };
            let reg = self.mono[reg_idx].as_ref()?;
            let bold = self.mono[bold_idx].as_ref()?;
            Some(if weight <= 500 { reg } else { bold })
        } else {
            // 完整 Windows Segoe UI 含 300/350/400/600/700/900；仅 `[400, 700]` 区间在 CSS Fonts 4
            // 下严格落入预载的 `{400, 600, 700}` 三档（`<400` 选 Semilight/Light，`>700` 选 Black）。
            if !(400..=700).contains(&weight) {
                return None;
            }
            let (r_idx, sb_idx, b_idx) = if is_italic {
                (SANS_400_I, SANS_600_I, SANS_700_I)
            } else {
                (SANS_400_N, SANS_600_N, SANS_700_N)
            };
            // CSS Fonts 4 匹配：`400..=500 -> 400`，`501..=600 -> 600`，`601..=700 -> 700`。
            let target_idx = if weight <= 500 {
                r_idx
            } else if weight <= 600 {
                sb_idx
            } else {
                b_idx
            };
            self.sans[target_idx].as_ref()
        }
    }

    /// 单次解析目标字形 `cmap`，校验 `display` 中的全部非 ASCII 字符均由该静态字形以非 `.notdef`
    /// 字形覆盖且非 Emoji；`U+FFFC` 仅在确实对应 `inline_boxes` 制表占位符时豁免，字面量 `U+FFFC` 仍参与校验。
    pub(super) fn covers_str(
        face: &Blob<u8>,
        display: &str,
        inline_boxes: &[parley::InlineBox],
    ) -> bool {
        let Ok(font) = FontRef::from_index(face.data(), 0) else {
            return false;
        };
        let charmap = font.charmap();
        for (byte_idx, ch) in display.char_indices() {
            if ch.is_ascii() || ch.is_control() || ch == '\u{00AD}' {
                continue;
            }
            if ch == '\u{FFFC}' && inline_boxes.iter().any(|b| b.index == byte_idx) {
                continue;
            }
            if is_emoji_or_presentation(ch) || charmap.map(ch).is_none_or(|gid| gid.to_u32() == 0) {
                return false;
            }
        }
        true
    }
}

/// 仅跳过绝不可在 Windows 上作为具名系统字体安装的合成平台关键字前缀；
/// 任何真实可安装字体（如 Roboto、Noto Sans、Liberation Mono、Menlo、Courier New）均不跳过。
pub(super) fn is_synthetic_non_windows_alias(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "-apple-system" | "blinkmacsystemfont"
    )
}

/// Emoji、变体选择符与零宽连接符一律触发完整系统字体集，确保彩色 `Segoe UI Emoji` 正常回退。
pub(super) fn is_emoji_or_presentation(ch: char) -> bool {
    matches!(
        ch,
        '\u{200D}'
            | '\u{20E3}'
            | '\u{2300}'..='\u{27BF}'
            | '\u{2B00}'..='\u{2BFF}'
            | '\u{FE0E}'..='\u{FE0F}'
            | '\u{1F000}'..='\u{1FAFF}'
    )
}

pub(super) fn full_default_family() -> Vec<FontFamilyName<'static>> {
    vec![
        FontFamilyName::Named(std::borrow::Cow::Borrowed("Segoe UI")),
        FontFamilyName::Named(std::borrow::Cow::Borrowed("Segoe UI Emoji")),
        FontFamilyName::Generic(GenericFamily::SansSerif),
    ]
}
