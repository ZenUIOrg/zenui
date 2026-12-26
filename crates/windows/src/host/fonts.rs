//! Windows 动态按需 DirectWrite 系统字体提供器（零静态 `dwrite.dll` 导入）。
//!
//! 常规拉丁与内置等宽启动页完全停留在 `zenui-render` 的零 DirectWrite 启动子集，进程永远不加载
//! `dwrite.dll`；仅在首次遇到 CJK、Emoji、非常规字重/斜体或显式系统字体家族时，经
//! `LoadLibraryW("dwrite.dll")` + `GetProcAddress("DWriteCreateFactory")` 惰性初始化
//! `IDWriteFactory` / `IDWriteFontCollection` / `IDWriteFontFallback`，按需解析目标家族与回退字体。

use std::ffi::{OsString, c_void};
use std::os::windows::ffi::OsStringExt;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};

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
/// 调用本函数不会加载 `dwrite.dll`；只有当渲染层真正触发系统字体升级并调用 trait 方法时，
/// 才会首次经 `LoadLibraryW("dwrite.dll")` 惰性初始化 DirectWrite。
pub(in crate::host) fn windows_system_font_provider() -> Arc<dyn SystemFontProvider> {
    static PROVIDER: OnceLock<Arc<dyn SystemFontProvider>> = OnceLock::new();
    Arc::clone(PROVIDER.get_or_init(|| Arc::new(WindowsDynamicFontProvider)))
}

struct WindowsDynamicFontProvider;

struct DWriteDynamicState {
    collection: IDWriteFontCollection,
    fallback: Option<IDWriteFontFallback>,
    map_buf: Vec<u16>,
}

// 安全：DirectWrite 共享工厂（`DWRITE_FACTORY_TYPE_SHARED`）及其产出的只读系统集合
// `IDWriteFontCollection` 与 `IDWriteFontFallback` 按 Microsoft DirectWrite 文档为自由线程
// COM 对象，并由外层 `Mutex` 串行保护对 `map_buf` 与查询方法的访问。
unsafe impl Send for DWriteDynamicState {}

static DWRITE_STATE: OnceLock<Option<Mutex<DWriteDynamicState>>> = OnceLock::new();

fn dwrite_state() -> Option<&'static Mutex<DWriteDynamicState>> {
    DWRITE_STATE
        .get_or_init(|| init_dwrite_dynamic().map(Mutex::new))
        .as_ref()
}

fn init_dwrite_dynamic() -> Option<DWriteDynamicState> {
    // 安全：限定 `LOAD_LIBRARY_SEARCH_SYSTEM32` 仅从 `%SystemRoot%\System32` 动态加载
    // `dwrite.dll`（防范当前目录 DLL 劫持）并解析 `DWriteCreateFactory` 导出符号；
    // 返回的模块句柄与 COM 接口保存在进程级 `OnceLock` 中永不卸载，无悬垂代码页风险。
    let factory: IDWriteFactory = unsafe {
        let module = LoadLibraryExW(w!("dwrite.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32).ok()?;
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

    Some(DWriteDynamicState {
        collection,
        fallback,
        map_buf: Vec::new(),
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
        let family_name = guard.fallback_family_name_for_text(text, locale)?;
        guard.resolve_family_by_name(&family_name)
    }
}

impl DWriteDynamicState {
    fn resolve_family_by_name(&self, name: &str) -> Option<SystemFontFamilyFiles> {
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

    fn fallback_family_name_for_text(
        &mut self,
        text: &str,
        locale: Option<&str>,
    ) -> Option<String> {
        let fallback = self.fallback.as_ref()?;
        self.map_buf.clear();
        self.map_buf.extend(text.encode_utf16());
        let text_len = self.map_buf.len();
        if text_len == 0 {
            return None;
        }
        if let Some(loc) = locale {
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
                return first_english_or_primary_family_name(&family);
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
    let mut buf = vec![0_u16; len + 1];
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
        let mut buf = vec![0_u16; path_len + 1];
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
        // 安全：DirectWrite 调用约定保证 `textstring` 与 `textlength` 为有效可写输出指针。
        unsafe {
            *textlength = slice.len() as u32;
            *textstring = slice.as_ptr().cast_mut();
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
        // 安全：DirectWrite 调用约定保证 `textstring` 与 `textlength` 为有效可写输出指针。
        unsafe {
            *textlength = slice.len() as u32;
            *textstring = slice.as_ptr().cast_mut();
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

        for label in ["latin", "cjk", "emoji", "serif", "mono", "light", "black"] {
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
        }
    }
}
