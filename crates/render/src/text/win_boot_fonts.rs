//! Windows 启动期零 DirectWrite 扫描最小字体集（Segoe UI + Consolas）。
//!
//! 仅在首次创建默认系统 `TextShaper` 时读取一次本地 `%SystemRoot%\Fonts\` 下的
//! 常规/粗体/斜体 Segoe UI 与 Consolas 字节流并跨窗口共享；当遇到未覆盖字形
//! （如 CJK、Emoji、生僻符号）、非常规字重或显式非内置字体族时，由上层惰性切换
//! 至完整系统 `FontContext::new()`，确保启动快路径与全量系统字体集 100% 整形等价。

use std::ffi::OsString;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};

use parley::fontique::{Blob, Collection, CollectionOptions, GenericFamily};
use parley::{FontContext, FontFamilyName};
use skrifa::{FontRef, MetadataProvider};

pub(super) struct WindowsBootFonts {
    sans_blobs: Vec<Blob<u8>>,
    mono_blobs: Vec<Blob<u8>>,
}

static BOOT_FONTS: OnceLock<Option<WindowsBootFonts>> = OnceLock::new();

fn load_boot_fonts() -> Option<WindowsBootFonts> {
    let sys_root = std::env::var_os("SystemRoot").unwrap_or_else(|| OsString::from(r"C:\Windows"));
    let fonts_dir = PathBuf::from(sys_root).join("Fonts");
    let read_blob = |name: &str| -> Option<Blob<u8>> {
        let bytes = std::fs::read(fonts_dir.join(name)).ok()?;
        if bytes.is_empty() {
            return None;
        }
        Some(Blob::new(Arc::new(bytes)))
    };

    // 必须存在常规字重 `segoeui.ttf`，否则回退标准 DirectWrite 全量枚举。
    let regular = read_blob("segoeui.ttf")?;
    let mut sans_blobs = Vec::with_capacity(5);
    sans_blobs.push(regular);
    for extra in [
        "seguisb.ttf",
        "segoeuib.ttf",
        "segoeuii.ttf",
        "segoeuiz.ttf",
    ] {
        if let Some(blob) = read_blob(extra) {
            sans_blobs.push(blob);
        }
    }
    let mut mono_blobs = Vec::with_capacity(2);
    for mono in ["consola.ttf", "consolab.ttf"] {
        if let Some(blob) = read_blob(mono) {
            mono_blobs.push(blob);
        }
    }
    Some(WindowsBootFonts {
        sans_blobs,
        mono_blobs,
    })
}

pub(super) fn get() -> Option<&'static WindowsBootFonts> {
    BOOT_FONTS.get_or_init(load_boot_fonts).as_ref()
}

impl WindowsBootFonts {
    pub(super) fn build_context(&self) -> (FontContext, bool) {
        let mut collection = Collection::new(CollectionOptions {
            shared: false,
            system_fonts: false,
        });
        for blob in &self.sans_blobs {
            collection.register_fonts(blob.clone(), None);
        }
        for blob in &self.mono_blobs {
            collection.register_fonts(blob.clone(), None);
        }
        if let Some(id) = collection.family_id("Segoe UI") {
            collection.set_generic_families(GenericFamily::SystemUi, std::iter::once(id));
            collection.set_generic_families(GenericFamily::SansSerif, std::iter::once(id));
            collection.set_generic_families(GenericFamily::UiSansSerif, std::iter::once(id));
        }
        let has_mono = if let Some(id) = collection.family_id("Consolas") {
            collection.set_generic_families(GenericFamily::Monospace, std::iter::once(id));
            collection.set_generic_families(GenericFamily::UiMonospace, std::iter::once(id));
            true
        } else {
            false
        };
        (
            FontContext {
                collection,
                source_cache: Default::default(),
            },
            has_mono,
        )
    }

    pub(super) fn covers_char(&self, mono: bool, ch: char) -> bool {
        let blob = if mono {
            self.mono_blobs.first()
        } else {
            self.sans_blobs.first()
        };
        let Some(blob) = blob else {
            return false;
        };
        FontRef::from_index(blob.data(), 0)
            .ok()
            .is_some_and(|font| font.charmap().map(ch).is_some())
    }
}

/// 常见非 Windows 平台前缀族名（排在 `Segoe UI` / `Consolas` 之前的跨平台回退栈项）。
pub(super) fn is_non_windows_prefix_family(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        "-apple-system"
            | "blinkmacsystemfont"
            | "sfmono-regular"
            | "sf pro"
            | "sf pro text"
            | "sf pro display"
            | "menlo"
            | "monaco"
            | "liberation mono"
            | "ubuntu"
            | "cantarell"
            | "noto sans"
            | "roboto"
            | "helvetica neue"
    )
}

/// Emoji、变体选择符与零宽连接符一律触发完整系统字体集，确保彩色 `Segoe UI Emoji` 正常回退。
pub(super) fn is_emoji_or_presentation(ch: char) -> bool {
    matches!(
        ch,
        '\u{200D}'
            | '\u{20E3}'
            | '\u{2300}'..='\u{27BF}'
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
