//! Windows 启动期零 DirectWrite 扫描惰性字体集（Segoe UI + Consolas）。
//!
//! 启动阶段仅读取常规与半粗两个最常见字形文件（`segoeui.ttf` + `seguisb.ttf`），其余
//! Segoe UI（Bold/Italic/Semibold Italic/Bold Italic）与 Consolas（Regular/Bold × Normal/Italic）
//! 字形面按需惰性读盘并注册进局部 `Collection`，跨窗口经进程级 `OnceLock` 共享。
//! 通用族映射严格对齐 `fontique` 的 Windows DirectWrite 默认表（仅绑定 `SystemUi -> Segoe UI`
//! 与 `Monospace -> Consolas`，不覆写 `SansSerif`/`Ui*`）。遇到未覆盖字形（如 CJK、Emoji）、
//! 非常规字重/斜体/拉伸、非内置家族或可能已安装的前缀族名时，由上层一次性切换至宿主注入的
//! `SystemFontProvider` 动态集合（或启用 `system-fonts` 时的完整 `FontContext::new()`），
//! 确保启动快路径与全量系统集合 100% 整形等价。

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use parley::fontique::{Blob, Collection, CollectionOptions, GenericFamily};
use parley::{FontContext, FontFamilyName};
use skrifa::{FontRef, MetadataProvider};
use zenui_style::cascade::{
    FixedPercent, FontFamilyId, FontFamilyItem, FontStyleVal, GenericFontFamily,
};

pub(super) const SANS_400_N: usize = 0;
pub(super) const SANS_600_N: usize = 1;
pub(super) const SANS_700_N: usize = 2;
pub(super) const SANS_400_I: usize = 3;
pub(super) const SANS_600_I: usize = 4;
pub(super) const SANS_700_I: usize = 5;

pub(super) const MONO_400_N: usize = 6;
pub(super) const MONO_700_N: usize = 7;
pub(super) const MONO_400_I: usize = 8;
pub(super) const MONO_700_I: usize = 9;

pub(super) const FACE_COUNT: usize = 10;

const FACE_FILES: [&str; FACE_COUNT] = [
    "segoeui.ttf",
    "seguisb.ttf",
    "segoeuib.ttf",
    "segoeuii.ttf",
    "seguisbi.ttf",
    "segoeuiz.ttf",
    "consola.ttf",
    "consolab.ttf",
    "consolai.ttf",
    "consolaz.ttf",
];

pub(super) struct WindowsBootFonts {
    fonts_dir: PathBuf,
    faces: [OnceLock<Option<Blob<u8>>>; FACE_COUNT],
}

static BOOT_FONTS: OnceLock<Option<WindowsBootFonts>> = OnceLock::new();

fn read_validated_face(fonts_dir: &Path, name: &str) -> Option<Blob<u8>> {
    let bytes = std::fs::read(fonts_dir.join(name)).ok()?;
    if bytes.is_empty() || FontRef::from_index(&bytes, 0).is_err() {
        return None;
    }
    Some(Blob::new(Arc::new(bytes)))
}

fn init_boot_fonts() -> Option<WindowsBootFonts> {
    let sys_root = std::env::var_os("SystemRoot").unwrap_or_else(|| OsString::from(r"C:\Windows"));
    let fonts_dir = PathBuf::from(sys_root).join("Fonts");
    // 必须存在常规字重 `segoeui.ttf`，否则回退标准 DirectWrite 全量枚举。
    let regular = read_validated_face(&fonts_dir, FACE_FILES[SANS_400_N])?;
    let faces: [OnceLock<Option<Blob<u8>>>; FACE_COUNT] = std::array::from_fn(|_| OnceLock::new());
    let _ = faces[SANS_400_N].set(Some(regular));
    Some(WindowsBootFonts { fonts_dir, faces })
}

pub(super) fn get() -> Option<&'static WindowsBootFonts> {
    BOOT_FONTS.get_or_init(init_boot_fonts).as_ref()
}

impl WindowsBootFonts {
    /// 按需惰性读取并缓存单个静态字形文件，避免启动阶段一次性读入全部 10 个 `.ttf`。
    pub(super) fn face_blob(&self, idx: usize) -> Option<&Blob<u8>> {
        self.faces[idx]
            .get_or_init(|| read_validated_face(&self.fonts_dir, FACE_FILES[idx]))
            .as_ref()
    }

    /// 构建最小启动 `FontContext`：仅注册 `segoeui.ttf`（400）与 `seguisb.ttf`（600），
    /// 返回 `(FontContext, registered_mask)`，其余面在首次请求时再惰性注册。
    pub(super) fn build_context(&self) -> Option<(FontContext, u16)> {
        let mut collection = Collection::new(CollectionOptions {
            shared: false,
            system_fonts: false,
        });
        let regular = self.face_blob(SANS_400_N)?;
        collection.register_fonts(regular.clone(), None);
        let mut registered_mask: u16 = 1 << SANS_400_N;
        if let Some(semibold) = self.face_blob(SANS_600_N) {
            collection.register_fonts(semibold.clone(), None);
            registered_mask |= 1 << SANS_600_N;
        }
        // 严格镜像 `fontique` 的 Windows DirectWrite 默认通用族映射：
        // `SystemUi -> Segoe UI`；`Monospace -> Consolas` 在首次请求等宽字形时惰性绑定。
        // 若系统 `segoeui.ttf` 损坏导致未注册出 `Segoe UI` 家族，立即回退完整 DirectWrite 枚举。
        let sans_id = collection.family_id("Segoe UI")?;
        collection.set_generic_families(GenericFamily::SystemUi, std::iter::once(sans_id));
        Some((
            FontContext {
                collection,
                source_cache: Default::default(),
            },
            registered_mask,
        ))
    }

    /// 解析当前请求在完整 DirectWrite 集合下对应的静态字形下标集合：
    /// 返回 `(target_face_idx, required_face_indices)`；若请求可能命中未预载字形面
    /// （如 Semilight 350、Black 900、Oblique 或缺失斜体/粗体），返回 `None` 触发全量枚举。
    pub(super) fn resolve_face_indices(
        &self,
        mono: bool,
        weight: u16,
        font_style: FontStyleVal,
    ) -> Option<(usize, [usize; 2], usize)> {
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
            self.face_blob(reg_idx)?;
            self.face_blob(bold_idx)?;
            let target = if weight <= 500 { reg_idx } else { bold_idx };
            Some((target, [reg_idx, bold_idx], 2))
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
            let target = if weight <= 500 {
                r_idx
            } else if weight <= 600 {
                sb_idx
            } else {
                b_idx
            };
            self.face_blob(target)?;
            Some((target, [target, target], 1))
        }
    }

    /// 确保目标字形面已注册进当前窗口的 `FontContext`；首次注册 `Consolas` 时同步绑定
    /// `GenericFamily::Monospace`，确保 `font-mono` 与完整 DirectWrite 集合行为完全一致。
    pub(super) fn ensure_registered(
        &self,
        fonts: &mut FontContext,
        registered_mask: &mut u16,
        indices: &[usize],
        mono: bool,
    ) -> bool {
        let mut added_any = false;
        for &idx in indices {
            let bit = 1_u16 << idx;
            if (*registered_mask & bit) != 0 {
                continue;
            }
            let Some(blob) = self.face_blob(idx) else {
                return false;
            };
            fonts.collection.register_fonts(blob.clone(), None);
            *registered_mask |= bit;
            added_any = true;
        }
        if mono && added_any {
            let Some(mono_id) = fonts.collection.family_id("Consolas") else {
                return false;
            };
            fonts
                .collection
                .set_generic_families(GenericFamily::Monospace, std::iter::once(mono_id));
        }
        true
    }

    /// 校验系统是否可加载至少一个 `Consolas` 常规字形面（供 `boot_has_mono` 惰性探测）。
    pub(super) fn has_mono_regular(&self) -> bool {
        self.face_blob(MONO_400_N).is_some()
    }

    /// 校验当前请求能否由 Windows 启动子集零 DirectWrite 扫描精确满足；
    /// 若可满足则按需惰性注册对应字形面并返回 `true`，否则返回 `false` 交由上层升级到完整系统字体。
    pub(super) fn try_satisfy_run(
        &self,
        fonts: &mut FontContext,
        registered_mask: &mut u16,
        verified_absent_families: &[String],
        style: super::TextStyle,
        display: &str,
        inline_boxes: &[parley::InlineBox],
    ) -> bool {
        if style.font_stretch != FixedPercent::HUNDRED {
            return false;
        }
        let mut use_mono = false;
        if style.font_family != FontFamilyId::DEFAULT_SANS {
            let mut matched_boot = false;
            for item in style.font_family.families() {
                match *item {
                    FontFamilyItem::Named(name) => {
                        if name.eq_ignore_ascii_case("Segoe UI") {
                            matched_boot = true;
                            use_mono = false;
                            break;
                        }
                        if name.eq_ignore_ascii_case("Consolas") && self.has_mono_regular() {
                            matched_boot = true;
                            use_mono = true;
                            break;
                        }
                        let verified_absent = verified_absent_families
                            .iter()
                            .any(|absent| absent.eq_ignore_ascii_case(name));
                        if !verified_absent && !is_synthetic_non_windows_alias(name) {
                            break;
                        }
                    }
                    // `fontique` Windows DirectWrite 默认未映射 `ui-sans-serif`/`ui-monospace`，
                    // 完整集合会自动跳过它们继续匹配后续栈项，这里保持完全一致的透传语义。
                    FontFamilyItem::Generic(
                        GenericFontFamily::UiSansSerif | GenericFontFamily::UiMonospace,
                    ) => continue,
                    FontFamilyItem::Generic(GenericFontFamily::SystemUi) => {
                        matched_boot = true;
                        use_mono = false;
                        break;
                    }
                    FontFamilyItem::Generic(GenericFontFamily::Monospace)
                        if self.has_mono_regular() =>
                    {
                        matched_boot = true;
                        use_mono = true;
                        break;
                    }
                    // `sans-serif` 在 DirectWrite 默认映射到 Arial，其余通用族同理均回退完整系统集合。
                    FontFamilyItem::Generic(_) => break,
                }
            }
            if !matched_boot {
                return false;
            }
        }

        let Some((target_idx, req_indices, req_len)) =
            self.resolve_face_indices(use_mono, style.weight, style.font_style)
        else {
            return false;
        };
        let Some(face) = self.face_blob(target_idx) else {
            return false;
        };
        if !display.is_ascii() && !Self::covers_str(face, display, inline_boxes) {
            return false;
        }
        self.ensure_registered(fonts, registered_mask, &req_indices[..req_len], use_mono)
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
/// 任何真实可安装字体（如 Roboto、Noto Sans、Liberation Mono、Menlo、Courier New）均不默认跳过，
/// 仅在宿主经 Windows 注册表核实对应家族未安装时由 `absent_prefixes` 白名单显式放行。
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
