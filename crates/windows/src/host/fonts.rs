//! Windows 动态按需 DirectWrite 系统字体提供器（零静态 `dwrite.dll` 导入）。
//!
//! 默认无 `TextAssets` 的常规拉丁与内置等宽启动页完全停留在 `zenui-render` 的零 DirectWrite
//! 启动子集，进程不会主动加载 `dwrite.dll`；仅在首次遇到 CJK、Emoji、非常规字重/斜体、显式
//! 系统字体家族，或应用主动启用 `TextAssets::with_system_fallback(true)` 时，经
//! `LoadLibraryExW("dwrite.dll", LOAD_LIBRARY_SEARCH_SYSTEM32)` +
//! `GetProcAddress("DWriteCreateFactory")` 惰性初始化 `IDWriteFactory` /
//! `IDWriteFontCollection` / `IDWriteFontFallback`，按需解析目标家族、家族白名单与回退字体。

use std::collections::HashSet;
use std::ffi::{OsString, c_void};
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE, DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL,
    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT_REGULAR, DWRITE_READING_DIRECTION,
    DWRITE_READING_DIRECTION_LEFT_TO_RIGHT, IDWriteFactory, IDWriteFactory2, IDWriteFont,
    IDWriteFontCollection, IDWriteFontFace, IDWriteFontFallback, IDWriteFontFamily,
    IDWriteFontFile, IDWriteLocalFontFileLoader, IDWriteNumberSubstitution,
    IDWriteTextAnalysisSource, IDWriteTextAnalysisSource_Impl,
};
use windows::Win32::System::LibraryLoader::{
    GetProcAddress, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW,
};
use windows::core::{GUID, HRESULT, Interface, OutRef, PCWSTR, implement, s, w};
use zenui_render::{
    SystemFontFamilyFiles, SystemFontFileRef, SystemFontProvider, SystemGenericFamily,
};

// 安全：严格匹配 Microsoft `dwrite.h` 中 `DWriteCreateFactory` 的 `extern "system"` ABI 签名，
// 仅对由 `LoadLibraryExW("dwrite.dll", LOAD_LIBRARY_SEARCH_SYSTEM32)` + `GetProcAddress` 解析出的入口调用。
type DWriteCreateFactoryFn = unsafe extern "system" fn(
    factory_type: DWRITE_FACTORY_TYPE,
    iid: *const GUID,
    factory: *mut *mut c_void,
) -> HRESULT;

const DEFAULT_GENERIC_FAMILIES: &[(SystemGenericFamily, &str)] = &[
    (SystemGenericFamily::Serif, "Times New Roman"),
    (SystemGenericFamily::SansSerif, "Arial"),
    (SystemGenericFamily::Monospace, "Consolas"),
    (SystemGenericFamily::Cursive, "Comic Sans MS"),
    (SystemGenericFamily::Fantasy, "Impact"),
    (SystemGenericFamily::SystemUi, "Segoe UI"),
    (SystemGenericFamily::Emoji, "Segoe UI Emoji"),
    (SystemGenericFamily::Math, "Cambria Math"),
    (SystemGenericFamily::FangSong, "FangSong"),
];

/// 返回进程级共享的 Windows 动态按需系统字体提供器。
///
/// 调用本函数不会加载 `dwrite.dll`；只有当渲染层真正触发系统字体升级、枚举系统族白名单
/// 或调用 trait 方法时，才会首次经 `LoadLibraryExW("dwrite.dll", LOAD_LIBRARY_SEARCH_SYSTEM32)`
/// 惰性初始化 DirectWrite。
pub(in crate::host) fn windows_system_font_provider() -> Arc<dyn SystemFontProvider> {
    static PROVIDER: OnceLock<Arc<dyn SystemFontProvider>> = OnceLock::new();
    Arc::clone(PROVIDER.get_or_init(|| Arc::new(WindowsDynamicFontProvider)))
}

struct WindowsDynamicFontProvider;

struct HModuleGuard(Option<HMODULE>);

impl HModuleGuard {
    fn into_raw(mut self) -> HMODULE {
        self.0.take().expect("HModuleGuard consumed once")
    }
}

impl Drop for HModuleGuard {
    fn drop(&mut self) {
        if let Some(module) = self.0.take() {
            // 安全：仅在初始化中途失败、且所有依赖 `dwrite.dll` 的 COM 接口已按逆序析构后，
            // 才释放由 `LoadLibraryExW` 获得的模块句柄，避免泄露加载计数。
            unsafe {
                let _ = FreeLibrary(module);
            }
        }
    }
}

struct DWriteDynamicState {
    collection: IDWriteFontCollection,
    fallback: Option<IDWriteFontFallback>,
    map_buf: Vec<u16>,
    _module: HMODULE,
}

// 安全：DirectWrite 共享工厂（`DWRITE_FACTORY_TYPE_SHARED`）及其产出的只读系统集合
// `IDWriteFontCollection` 与 `IDWriteFontFallback` 按 Microsoft DirectWrite 文档为自由线程
// COM 对象，模块句柄 `_module` 为不透明进程级句柄；整体保存在 `OnceLock<Option<Mutex<...>>>`
// 中永不卸载，并由外层 `Mutex` 串行保护对 `map_buf` 与查询方法的访问。
unsafe impl Send for DWriteDynamicState {}

static DWRITE_STATE: OnceLock<Option<Mutex<DWriteDynamicState>>> = OnceLock::new();

fn dwrite_state() -> Option<&'static Mutex<DWriteDynamicState>> {
    DWRITE_STATE
        .get_or_init(|| init_dwrite_dynamic().map(Mutex::new))
        .as_ref()
}

fn init_dwrite_dynamic() -> Option<DWriteDynamicState> {
    // 先创建 `module_guard`，利用局部变量逆序析构保证任何后续失败路径都在 `factory`/
    // `collection`/`fallback` 释放后再调用 `FreeLibrary`，消除悬垂 COM 虚表与句柄泄露。
    // 安全：限定 `LOAD_LIBRARY_SEARCH_SYSTEM32` 仅从 `%SystemRoot%\System32` 动态加载
    // `dwrite.dll`，防范当前目录 DLL 劫持。
    let module_guard = HModuleGuard(Some(unsafe {
        LoadLibraryExW(w!("dwrite.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?
    }));
    let module = module_guard.0?;

    // 安全：`module` 刚由 `LoadLibraryExW` 加载成功且受 `module_guard` 存活保护；
    // `DWriteCreateFactoryFn` 签名与 Microsoft `dwrite.h` 一致。
    let factory: IDWriteFactory = unsafe {
        let proc = GetProcAddress(module, s!("DWriteCreateFactory"))?;
        let create_factory: DWriteCreateFactoryFn = std::mem::transmute(proc);
        let mut raw_factory: *mut c_void = std::ptr::null_mut();
        let hr = create_factory(
            DWRITE_FACTORY_TYPE_SHARED,
            &IDWriteFactory::IID,
            &mut raw_factory,
        );
        if hr.is_err() || raw_factory.is_null() {
            return None;
        }
        IDWriteFactory::from_raw(raw_factory)
    };

    // 安全：`factory` 为有效 `IDWriteFactory` COM 接口指针。
    let collection = unsafe {
        let mut col: Option<IDWriteFontCollection> = None;
        factory.GetSystemFontCollection(&mut col, false).ok()?;
        col?
    };
    let fallback = factory.cast::<IDWriteFactory2>().ok().and_then(|f2| {
        // 安全：`f2` 为有效 `IDWriteFactory2` COM 接口指针。
        unsafe { f2.GetSystemFontFallback().ok() }
    });

    // 所有 COM 对象初始化成功后，移交 `HMODULE` 到 `DWriteDynamicState` 并驻留 `OnceLock`。
    Some(DWriteDynamicState {
        collection,
        fallback,
        map_buf: Vec::new(),
        _module: module_guard.into_raw(),
    })
}

impl SystemFontProvider for WindowsDynamicFontProvider {
    fn resolve_family(&self, family_name: &str) -> Option<SystemFontFamilyFiles> {
        let guard = dwrite_state()?.lock().ok()?;
        guard.resolve_family_by_name(family_name)
    }

    fn resolve_generic(&self, generic: SystemGenericFamily) -> Option<SystemFontFamilyFiles> {
        let target = DEFAULT_GENERIC_FAMILIES
            .iter()
            .find_map(|&(g, name)| (g == generic).then_some(name))?;
        let guard = dwrite_state()?.lock().ok()?;
        guard.resolve_family_by_name(target)
    }

    fn resolve_fallback_for_text(
        &self,
        text: &str,
        locale: Option<&str>,
    ) -> Option<SystemFontFamilyFiles> {
        let mut guard = dwrite_state()?.lock().ok()?;
        guard.resolve_fallback_for_text(text, locale)
    }

    fn enumerate_system_families(&self) -> Vec<String> {
        let Some(state) = dwrite_state() else {
            return Vec::new();
        };
        let Ok(guard) = state.lock() else {
            return Vec::new();
        };
        guard.enumerate_all_family_names()
    }
}

impl DWriteDynamicState {
    fn enumerate_all_family_names(&self) -> Vec<String> {
        // 安全：`self.collection` 为有效 `IDWriteFontCollection`。
        let family_count = unsafe { self.collection.GetFontFamilyCount() };
        let mut out = Vec::with_capacity(family_count as usize);
        let mut seen = HashSet::with_capacity(family_count as usize);
        for i in 0..family_count {
            // 安全：`i < family_count`。
            let Ok(family) = (unsafe { self.collection.GetFontFamily(i) }) else {
                continue;
            };
            // 安全：`family` 为有效 `IDWriteFontFamily`。
            let Ok(names) = (unsafe { family.GetFamilyNames() }) else {
                continue;
            };
            // 安全：`names` 为有效 `IDWriteLocalizedStrings`。
            let name_count = unsafe { names.GetCount() };
            for j in 0..name_count {
                // 安全：`j < name_count`。
                let Ok(len) = (unsafe { names.GetStringLength(j) }) else {
                    continue;
                };
                let Some(cap) = (len as usize).checked_add(1) else {
                    continue;
                };
                let mut buf = vec![0_u16; cap];
                // 安全：`buf` 长度严格等于 `len + 1`。
                if unsafe { names.GetString(j, &mut buf) }.is_ok() {
                    if buf.last() == Some(&0) {
                        buf.pop();
                    }
                    let text = String::from_utf16_lossy(&buf);
                    if !text.is_empty() && seen.insert(text.clone()) {
                        out.push(text);
                    }
                }
            }
        }
        out
    }

    fn resolve_family_by_name(&self, name: &str) -> Option<SystemFontFamilyFiles> {
        if name.is_empty() || name.contains('\0') {
            return None;
        }
        let mut wide: Vec<u16> = name.encode_utf16().collect();
        wide.push(0);
        let mut index = 0_u32;
        let mut exists = windows::core::BOOL(0);
        // 安全：`wide` 为 NUL 结尾 UTF-16 缓冲，`index` 与 `exists` 为有效输出指针。
        unsafe {
            self.collection
                .FindFamilyName(PCWSTR(wide.as_ptr()), &mut index, &mut exists)
                .ok()?;
        }
        if !exists.as_bool() {
            return None;
        }
        // 安全：`FindFamilyName` 已证实 `index` 有效。
        let family = unsafe { self.collection.GetFontFamily(index).ok()? };
        let canonical_name = first_english_or_primary_family_name(&family)?;
        let files = collect_family_files(&family);
        if files.is_empty() {
            return None;
        }
        Some(SystemFontFamilyFiles {
            canonical_name,
            files,
        })
    }

    fn resolve_fallback_for_text(
        &mut self,
        text: &str,
        locale: Option<&str>,
    ) -> Option<SystemFontFamilyFiles> {
        let fallback = self.fallback.as_ref()?;
        self.map_buf.clear();
        self.map_buf.extend(text.encode_utf16());
        let text_len = self.map_buf.len();
        if text_len == 0 || u32::try_from(text_len).is_err() {
            return None;
        }
        if let Some(loc) = locale {
            if loc.contains('\0') {
                return None;
            }
            self.map_buf.extend(loc.encode_utf16());
        }
        self.map_buf.push(0);
        let (text_u16, locale_u16) = self.map_buf.split_at(text_len);
        let source: IDWriteTextAnalysisSource = TextSource {
            text: text_u16,
            locale: locale_u16,
        }
        .into();

        let mut cur_offset = 0_usize;
        while cur_offset < text_len {
            let mut mapped_len = 0_u32;
            let mut mapped_font: Option<IDWriteFont> = None;
            let mut scale = 1.0_f32;
            // 安全：`source` 持有指向 `self.map_buf` 切片的借用并在本函数返回前保持存活。
            let ok = unsafe {
                fallback
                    .MapCharacters(
                        &source,
                        cur_offset as u32,
                        (text_len - cur_offset) as u32,
                        &self.collection,
                        None,
                        DWRITE_FONT_WEIGHT_REGULAR,
                        DWRITE_FONT_STYLE_NORMAL,
                        DWRITE_FONT_STRETCH_NORMAL,
                        &mut mapped_len,
                        &mut mapped_font,
                        &mut scale,
                    )
                    .is_ok()
            };
            if ok && let Some(font) = mapped_font {
                // 安全：`font` 为有效 `IDWriteFont` COM 对象。
                let family = unsafe { font.GetFontFamily().ok()? };
                let canonical_name = first_english_or_primary_family_name(&family)?;
                let files = collect_family_files(&family);
                if files.is_empty() {
                    return None;
                }
                return Some(SystemFontFamilyFiles {
                    canonical_name,
                    files,
                });
            }
            cur_offset += (mapped_len as usize).max(1);
        }
        None
    }
}

fn first_english_or_primary_family_name(family: &IDWriteFontFamily) -> Option<String> {
    // 安全：`family` 为有效 `IDWriteFontFamily` COM 对象。
    let names = unsafe { family.GetFamilyNames().ok()? };
    // 安全：`names` 为有效 `IDWriteLocalizedStrings` COM 对象。
    let count = unsafe { names.GetCount() };
    if count == 0 {
        return None;
    }
    let mut en_idx = 0_u32;
    let mut en_exists = windows::core::BOOL(0);
    // 安全：查询标准 `"en-us"` locale 索引。
    let idx = if unsafe {
        names
            .FindLocaleName(w!("en-us"), &mut en_idx, &mut en_exists)
            .is_ok()
    } && en_exists.as_bool()
    {
        en_idx
    } else {
        0
    };
    // 安全：`idx < count` 已保证。
    let len = unsafe { names.GetStringLength(idx).ok()? } as usize;
    let mut buf = vec![0_u16; len.checked_add(1)?];
    // 安全：`buf` 长度严格等于 `len + 1`。
    unsafe {
        names.GetString(idx, &mut buf).ok()?;
    }
    buf.pop();
    Some(String::from_utf16_lossy(&buf))
}

fn collect_family_files(family: &IDWriteFontFamily) -> Vec<SystemFontFileRef> {
    let mut out = Vec::new();
    // 安全：`family` 为有效 `IDWriteFontFamily`。
    let count = unsafe { family.GetFontCount() };
    for i in 0..count {
        // 安全：`i < count`。
        let Ok(font) = (unsafe { family.GetFont(i) }) else {
            continue;
        };
        // 跳过合成粗/斜模拟面，与 `fontique` DirectWrite 后端保持一致。
        // 安全：`font` 为有效 `IDWriteFont`。
        if unsafe { font.GetSimulations().0 } != 0 {
            continue;
        }
        // 安全：`font` 为有效 `IDWriteFont`。
        let Ok(face) = (unsafe { font.CreateFontFace() }) else {
            continue;
        };
        if let Some(file_ref) = face_local_file_ref(&face)
            && !out.contains(&file_ref)
        {
            out.push(file_ref);
        }
    }
    out
}

fn face_local_file_ref(face: &IDWriteFontFace) -> Option<SystemFontFileRef> {
    // 安全：所有输出指针均为本地栈变量且 COM 接口调用严格检查返回值。
    unsafe {
        let mut count = 1_u32;
        let mut file: Option<IDWriteFontFile> = None;
        face.GetFiles(&mut count, Some(&mut file)).ok()?;
        let file = file?;
        let mut ref_key: *mut c_void = std::ptr::null_mut();
        let mut ref_key_size = 0_u32;
        file.GetReferenceKey(&mut ref_key, &mut ref_key_size).ok()?;
        let loader = file.GetLoader().ok()?;
        let local_loader: IDWriteLocalFontFileLoader = loader.cast().ok()?;
        let path_len = local_loader
            .GetFilePathLengthFromKey(ref_key, ref_key_size)
            .ok()? as usize;
        let mut buf = vec![0_u16; path_len.checked_add(1)?];
        local_loader
            .GetFilePathFromKey(ref_key, ref_key_size, &mut buf)
            .ok()?;
        if buf.last() == Some(&0) {
            buf.pop();
        }
        let path = PathBuf::from(OsString::from_wide(&buf));
        let index = face.GetIndex();
        Some(SystemFontFileRef { path, index })
    }
}

#[implement(IDWriteTextAnalysisSource)]
struct TextSource<'a> {
    text: &'a [u16],
    locale: &'a [u16],
}

impl IDWriteTextAnalysisSource_Impl for TextSource_Impl<'_> {
    fn GetLocaleName(
        &self,
        textposition: u32,
        textlength: *mut u32,
        localename: *mut *mut u16,
    ) -> windows::core::Result<()> {
        // 安全：DirectWrite 调用约定保证 `textlength` 与 `localename` 为有效可写输出指针，
        // 且 `self.locale` 在 `MapCharacters` 调用期间持续存活并以 NUL 结尾。
        unsafe {
            *textlength = (self.text.len() as u32).saturating_sub(textposition);
            *localename = self.locale.as_ptr().cast_mut();
        }
        Ok(())
    }

    fn GetNumberSubstitution(
        &self,
        textposition: u32,
        textlength: *mut u32,
        numbersubstitution: OutRef<'_, IDWriteNumberSubstitution>,
    ) -> windows::core::Result<()> {
        numbersubstitution.write(None)?;
        // 安全：DirectWrite 调用约定保证 `textlength` 为有效可写输出指针。
        unsafe {
            *textlength = (self.text.len() as u32).saturating_sub(textposition);
        }
        Ok(())
    }

    fn GetParagraphReadingDirection(&self) -> DWRITE_READING_DIRECTION {
        DWRITE_READING_DIRECTION_LEFT_TO_RIGHT
    }

    fn GetTextAtPosition(
        &self,
        textposition: u32,
        textstring: *mut *mut u16,
        textlength: *mut u32,
    ) -> windows::core::Result<()> {
        let slice = self.text.get(textposition as usize..).unwrap_or_default();
        // 安全：DirectWrite 调用约定保证 `textstring` 与 `textlength` 为有效可写输出指针；
        // 按 DirectWrite 文档，无剩余文本时必须返回 `NULL` 与长度 `0`。
        unsafe {
            *textlength = slice.len() as u32;
            *textstring = if slice.is_empty() {
                std::ptr::null_mut()
            } else {
                slice.as_ptr().cast_mut()
            };
        }
        Ok(())
    }

    fn GetTextBeforePosition(
        &self,
        textposition: u32,
        textstring: *mut *mut u16,
        textlength: *mut u32,
    ) -> windows::core::Result<()> {
        let slice = self.text.get(..textposition as usize).unwrap_or_default();
        // 安全：DirectWrite 调用约定保证 `textstring` 与 `textlength` 为有效可写输出指针；
        // 按 DirectWrite 文档，前驱为空时必须返回 `NULL` 与长度 `0`。
        unsafe {
            *textlength = slice.len() as u32;
            *textstring = if slice.is_empty() {
                std::ptr::null_mut()
            } else {
                slice.as_ptr().cast_mut()
            };
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dynamic_dwrite_provider_resolves_generics_families_and_cjk_emoji_fallbacks() {
        let provider = windows_system_font_provider();
        let sans = provider
            .resolve_generic(SystemGenericFamily::SansSerif)
            .expect("Windows must resolve SansSerif -> Arial");
        assert_eq!(sans.canonical_name, "Arial");
        assert!(!sans.files.is_empty());

        let segoe = provider
            .resolve_family("Segoe UI")
            .expect("Windows must resolve Segoe UI");
        assert!(
            segoe.files.len() >= 4,
            "Segoe UI should include multiple weight faces"
        );

        let cjk = provider
            .resolve_fallback_for_text("中", None)
            .expect("Windows must resolve CJK fallback via IDWriteFontFallback");
        assert!(!cjk.files.is_empty());

        let emoji = provider
            .resolve_fallback_for_text("🚀", None)
            .expect("Windows must resolve Emoji fallback");
        assert!(!emoji.files.is_empty());

        // 含内部 NUL 字节的家族名必须拒绝，不可因 NUL 截断误命中 `"Arial"`。
        assert!(provider.resolve_family("Arial\0x").is_none());
        let names = provider.enumerate_system_families();
        assert!(
            names.iter().any(|n| n.eq_ignore_ascii_case("Arial"))
                && names.iter().any(|n| n.eq_ignore_ascii_case("Consolas")),
            "enumerate_system_families must include standard Windows fonts"
        );
    }

    #[test]
    fn windows_dynamic_font_scene_cache_shapes_latin_cjk_emoji_serif_mono_and_weights() {
        use zenui_macro::view;
        use zenui_render::{InteractionPaths, Scene, SceneCache, SceneEnv, Viewport};
        use zenui_runtime::Runtime;

        let mut rt = Runtime::new();
        rt.mount(|| {
            view! {
                root = ::zenui_runtime;
                <view class="flex flex-col gap-1 p-2">
                    <text aria:label="latin">"Button Ready 123"</text>
                    <text aria:label="cjk">"你好世界，动态字体回退"</text>
                    <text aria:label="emoji">"Launch 🚀 ⭐"</text>
                    <text aria:label="serif" class="font-serif">"Serif Heading"</text>
                    <text aria:label="mono" class="font-mono">"fn main() {}"</text>
                    <text aria:label="light" class="font-light">"Light 300"</text>
                    <text aria:label="black" class="font-black italic">"Black 900 Italic"</text>
                </view>
            }
        })
        .expect("mount");
        let snap = rt.presentation().expect("snapshot");
        let vp = Viewport::new(600.0, 400.0, 1.0).expect("viewport");
        let env = SceneEnv::default();
        let paths = InteractionPaths::default();

        let mut dyn_cache = SceneCache::with_windows_font_support(
            Arc::from([] as [String; 0]),
            windows_system_font_provider(),
        );
        let dyn_scene =
            Scene::build_cached(&snap, vp, &env, &paths, &mut dyn_cache).expect("dynamic scene");

        let face_key = |label: &str| -> (usize, u32, Vec<u8>) {
            let id = snap.find_label(label).expect(label).id();
            let el = dyn_scene
                .elements()
                .iter()
                .find(|e| e.id() == id)
                .expect("scene element");
            assert!(
                el.rect().width > 10.0 && el.rect().height > 8.0,
                "dynamic font provider must measure non-empty box for `{label}`: {:?}",
                el.rect()
            );
            assert!(
                !el.text().is_empty(),
                "dynamic font provider must produce shaped text runs for `{label}`"
            );
            for run in el.text() {
                for g in run.glyphs() {
                    assert_ne!(
                        g.id, 0,
                        "glyph in `{label}` must not resolve to .notdef (gid=0)"
                    );
                }
            }
            let first = &el.text()[0];
            let data = first.font().data.as_ref();
            (
                data.len(),
                first.font().index,
                data[..data.len().min(64)].to_vec(),
            )
        };

        let latin_face = face_key("latin");
        let cjk_face = face_key("cjk");
        let _emoji_face = face_key("emoji");
        let serif_face = face_key("serif");
        let mono_face = face_key("mono");
        let light_face = face_key("light");
        let black_face = face_key("black");

        assert_ne!(latin_face, serif_face, "serif must select distinct face");
        assert_ne!(latin_face, mono_face, "mono must select distinct face");
        assert_ne!(latin_face, cjk_face, "CJK must select CJK fallback face");
        assert_ne!(
            latin_face, light_face,
            "font-light (300) must select Segoe UI Light face rather than Regular"
        );
        assert_ne!(
            latin_face, black_face,
            "font-black italic (900) must select Segoe UI Black Italic face rather than Regular"
        );
        assert_ne!(light_face, black_face);
    }

    #[test]
    fn windows_dynamic_font_parity_latin_fallback_cross_script_ttc_and_text_assets() {
        use zenui_macro::view;
        use zenui_render::{
            FontAsset, InteractionPaths, Scene, SceneCache, SceneEnv, SceneError, TextAssets,
            Viewport,
        };
        use zenui_runtime::Runtime;

        let vp = Viewport::new(600.0, 400.0, 1.0).expect("viewport");
        let env = SceneEnv::default();
        let paths = InteractionPaths::default();

        // 1. 先整形 `"Star ⭐"` 后再整形缺失家族 `"NonExistentFont913"` 与符号字体 `"Segoe MDL2 Assets"`，
        //    确认 `Script::LATIN` 优先回退到 `Segoe UI` 而非被 Emoji 抢占或退化为 `.notdef`。
        let mut rt = Runtime::new();
        rt.mount(|| {
            view! {
                root = ::zenui_runtime;
                <view class="flex flex-col gap-1 p-2">
                    <text aria:label="ref_latin">"Hello World"</text>
                    <text aria:label="star">"Star ⭐"</text>
                    <text aria:label="missing_fam" style="font-family: 'NonExistentFont913'">"Hello World"</text>
                    <text aria:label="next_arrow" class="font-serif">"Next ⟶"</text>
                    <text aria:label="greek_after_math" style="font-family: 'NonExistentFont913'">"αβγ"</text>
                    <text aria:label="cyrl_digits" style="font-family: 'NonExistentFont913'">"Привет 123"</text>
                    <text aria:label="cyrl_arrow" class="font-serif">"Привет ⟶"</text>
                    <text aria:label="mixed_emoji" class="font-serif">"Hello 🚀 你好"</text>
                    <text aria:label="math_ttc" style="font-family: math">"x"</text>
                    <text aria:label="cambria_reg" style="font-family: 'Cambria'; font-weight: 400">"Normal"</text>
                    <text aria:label="cambria_bi" style="font-family: 'Cambria'; font-weight: 700; font-style: italic">"Bold Italic"</text>
                </view>
            }
        })
        .expect("mount");
        let snap = rt.presentation().expect("snap");
        let mut cache = SceneCache::with_windows_font_support(
            Arc::from([] as [String; 0]),
            windows_system_font_provider(),
        );
        let scene = Scene::build_cached(&snap, vp, &env, &paths, &mut cache).expect("scene");

        let assert_no_tofu = |label: &str| {
            let id = snap.find_label(label).expect(label).id();
            let el = scene
                .elements()
                .iter()
                .find(|e| e.id() == id)
                .expect("element");
            assert!(!el.text().is_empty(), "`{label}` must produce shaped runs");
            for run in el.text() {
                for g in run.glyphs() {
                    assert_ne!(g.id, 0, "`{label}` must not emit .notdef (gid=0) glyphs");
                }
            }
            el
        };

        let ref_latin = assert_no_tofu("ref_latin");
        let _ = assert_no_tofu("star");
        let missing_fam = assert_no_tofu("missing_fam");
        assert_eq!(
            missing_fam.text()[0].font().data.as_ref().len(),
            ref_latin.text()[0].font().data.as_ref().len(),
            "missing font-family must fall back to Segoe UI rather than Segoe UI Emoji"
        );
        let _ = assert_no_tofu("next_arrow");
        let greek_after_math = assert_no_tofu("greek_after_math");
        assert_eq!(
            greek_after_math.text()[0].font().data.as_ref().len(),
            ref_latin.text()[0].font().data.as_ref().len(),
            "Greek after `Next ⟶` must resolve Segoe UI rather than being hijacked by Cambria Math"
        );
        let cyrl_digits = assert_no_tofu("cyrl_digits");
        for run in cyrl_digits.text() {
            assert_eq!(
                run.font().data.as_ref().len(),
                ref_latin.text()[0].font().data.as_ref().len(),
                "Cyrillic + digits after `Star ⭐` must stay on Segoe UI rather than Segoe UI Emoji"
            );
        }
        let _ = assert_no_tofu("cyrl_arrow");
        let _ = assert_no_tofu("mixed_emoji");
        let _ = assert_no_tofu("math_ttc");
        let cambria_reg = assert_no_tofu("cambria_reg");
        let cambria_bi = assert_no_tofu("cambria_bi");
        assert_ne!(
            (
                cambria_reg.text()[0].font().data.as_ref().len(),
                cambria_reg.text()[0].font().index,
            ),
            (
                cambria_bi.text()[0].font().data.as_ref().len(),
                cambria_bi.text()[0].font().index,
            ),
            "Cambria Bold Italic must load cambriaz.ttf instead of staying on cambria.ttc Regular"
        );

        // 2. TextAssets::with_system_fallback(true) + windows_system_font_provider() 必须接受已安装系统字体
        //    （如 Arial）并拒绝不存在的字体族（UnknownFontFamily）。
        let provider = windows_system_font_provider();
        let consolas = provider
            .resolve_family("Consolas")
            .expect("Windows has Consolas");
        let consolas_bytes = std::fs::read(&consolas.files[0].path).expect("read consola.ttf");
        let assets = TextAssets::new("Consolas")
            .with_font(FontAsset::new(consolas_bytes.clone()))
            .with_system_fallback(true);
        let mut asset_cache =
            SceneCache::with_text_assets_and_provider(assets, provider).expect("asset cache");

        let mut rt_ok = Runtime::new();
        rt_ok
            .mount(|| {
                view! {
                    root = ::zenui_runtime;
                    <text aria:label="sys_arial" style="font-family: Arial">"System Arial"</text>
                }
            })
            .expect("mount ok");
        let snap_ok = rt_ok.presentation().expect("snap ok");
        let scene_ok = Scene::build_cached(&snap_ok, vp, &env, &paths, &mut asset_cache)
            .expect("installed system font Arial must be allowed with system_fallback(true)");
        let ok_id = snap_ok.find_label("sys_arial").expect("sys_arial").id();
        let ok_el = scene_ok
            .elements()
            .iter()
            .find(|e| e.id() == ok_id)
            .expect("el");
        assert!(!ok_el.text().is_empty());
        assert!(
            ok_el
                .text()
                .iter()
                .all(|r| r.glyphs().iter().all(|g| g.id != 0))
        );

        let mut rt_bad = Runtime::new();
        rt_bad
            .mount(|| {
                view! {
                    root = ::zenui_runtime;
                    <text style="font-family: 'DefinitelyNotInstalledFont913'">"Fail"</text>
                }
            })
            .expect("mount bad");
        let snap_bad = rt_bad.presentation().expect("snap bad");
        let err = Scene::build_cached(&snap_bad, vp, &env, &paths, &mut asset_cache)
            .expect_err("non-existent font family must still fail with UnknownFontFamily");
        assert!(
            matches!(err, SceneError::UnknownFontFamily { .. }),
            "expected UnknownFontFamily, got {err:?}"
        );

        // 3. TextAssets 将 `.ttc` 同胞族 `Cambria Math` 设为主族、`Cambria` 设为回退族时，
        //    必须完整解析 `Cambria` 的独立粗斜体文件（cambriaz.ttf），而非被 `cambria.ttc` 已有族名短路。
        let ttc_assets = TextAssets::new("Cambria Math")
            .with_fallback_family("Cambria")
            .with_font(FontAsset::new(consolas_bytes))
            .with_system_fallback(true);
        let mut ttc_cache =
            SceneCache::with_text_assets_and_provider(ttc_assets, windows_system_font_provider())
                .expect("ttc asset cache");
        let mut rt_ttc = Runtime::new();
        rt_ttc
            .mount(|| {
                view! {
                    root = ::zenui_runtime;
                    <view class="flex flex-col gap-1">
                        <text aria:label="ttc_reg" style="font-family: 'Cambria'; font-weight: 400">"Normal"</text>
                        <text aria:label="ttc_bi" style="font-family: 'Cambria'; font-weight: 700; font-style: italic">"Bold Italic"</text>
                    </view>
                }
            })
            .expect("mount ttc");
        let snap_ttc = rt_ttc.presentation().expect("snap ttc");
        let scene_ttc =
            Scene::build_cached(&snap_ttc, vp, &env, &paths, &mut ttc_cache).expect("scene ttc");
        let ttc_face = |label: &str| {
            let id = snap_ttc.find_label(label).expect(label).id();
            let el = scene_ttc
                .elements()
                .iter()
                .find(|e| e.id() == id)
                .expect("element");
            assert!(!el.text().is_empty());
            for run in el.text() {
                for g in run.glyphs() {
                    assert_ne!(g.id, 0, "`{label}` must not emit .notdef");
                }
            }
            let f = el.text()[0].font();
            (f.data.as_ref().len(), f.index)
        };
        assert_ne!(
            ttc_face("ttc_reg"),
            ttc_face("ttc_bi"),
            "TextAssets Cambria fallback after Cambria Math must load cambriaz.ttf for Bold Italic"
        );
    }

    #[test]
    fn windows_lazy_absent_font_probe_deferred_until_non_boot_named_family() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use zenui_macro::view;
        use zenui_render::{InteractionPaths, Scene, SceneCache, SceneEnv, Viewport};
        use zenui_runtime::Runtime;

        static PROBE_CALLS: AtomicUsize = AtomicUsize::new(0);
        fn counting_probe() -> Arc<[String]> {
            PROBE_CALLS.fetch_add(1, Ordering::Relaxed);
            Arc::from([
                String::from("SFMono-Regular"),
                String::from("Menlo"),
                String::from("Monaco"),
            ])
        }
        PROBE_CALLS.store(0, Ordering::Relaxed);

        let vp = Viewport::new(400.0, 200.0, 1.0).expect("viewport");
        let env = SceneEnv::default();
        let paths = InteractionPaths::default();

        // 1. 纯默认 Segoe UI 文本构造与布局期间绝不触发注册表/字体目录扫描回调。
        let mut rt_sans = Runtime::new();
        rt_sans
            .mount(|| {
                view! {
                    root = ::zenui_runtime;
                    <view class="p-2">
                        <text>"Default Segoe UI Boot Path"</text>
                    </view>
                }
            })
            .expect("mount sans");
        let snap_sans = rt_sans.presentation().expect("snap sans");
        let mut cache = SceneCache::with_windows_font_support_lazy_absent(
            counting_probe,
            windows_system_font_provider(),
        );
        let _scene_sans =
            Scene::build_cached(&snap_sans, vp, &env, &paths, &mut cache).expect("scene sans");
        assert_eq!(
            PROBE_CALLS.load(Ordering::Relaxed),
            0,
            "default Segoe UI layout must not eagerly invoke absent-font registry scan"
        );

        // 2. 首次渲染 `font-mono` 时按需执行一次回调并缓存结果，后续再次布局不再重复调用。
        let mut rt_mono = Runtime::new();
        rt_mono
            .mount(|| {
                view! {
                    root = ::zenui_runtime;
                    <view class="p-2">
                        <text class="font-mono">"fn main() {}"</text>
                    </view>
                }
            })
            .expect("mount mono");
        let snap_mono = rt_mono.presentation().expect("snap mono");
        let _scene_mono_1 =
            Scene::build_cached(&snap_mono, vp, &env, &paths, &mut cache).expect("scene mono 1");
        assert_eq!(
            PROBE_CALLS.load(Ordering::Relaxed),
            1,
            "first font-mono layout must invoke lazy absent-font probe exactly once"
        );
        let _scene_mono_2 =
            Scene::build_cached(&snap_mono, vp, &env, &paths, &mut cache).expect("scene mono 2");
        assert_eq!(
            PROBE_CALLS.load(Ordering::Relaxed),
            1,
            "subsequent layouts must reuse cached absent-font probe result"
        );
    }
}
