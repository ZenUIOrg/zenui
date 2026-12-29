//! render 场景 harness：场景构建、presentation delta 追赶、文本资产与分词。
//!
//! 子模块保留原顶层集成目标的用例与断言。GPU 用例共享显示与合成资源，
//! 仍单独留在 `tests/gpu.rs`，在 `E:/zenui-test.lock` 下串行运行。

#![allow(dead_code, unused_braces)]

mod anchor_facts;
mod cascade_invalidation;
mod cascade_render;
mod color_glyphs;
mod compositor_offload;
mod containment_and_will_change;
mod cursor;
mod damage;
mod feedback_semantics;
mod grid;
mod icons;
mod images;
mod layout;
mod loop_motion;
mod motion;
mod multiline;
mod nested_scroll;
mod outline;
mod overlay;
mod presentation_view;
mod retained;
mod s02_layout;
mod s03_paint_and_pseudo;
mod s04_paint_groups_and_geometry;
mod s05_filters_and_blending;
mod s06_motion_and_animations;
mod s07_incremental_emit;
mod s08_text_engine;
mod s09_mask_and_backdrop_filter;
mod scene;
mod scroll_extensions;
mod segmentation;
mod shadcn_batch3a;
mod shadcn_batch3b;
mod size_conditions;
mod stacking;
mod text_assets;
mod text_layout;
mod virtualized;

pub(crate) mod tw_fixture {
    use std::collections::HashMap;
    use std::convert::Infallible;
    use std::sync::{Mutex, OnceLock};

    use zenui::presentation::{
        NodeId, SnapshotAttr, SnapshotElement, SnapshotNode, SnapshotSemantics, TextEditState,
    };
    use zenui::style::cascade::{
        CapabilityMatrix, Compose, ComposeInput, InlineDecl, Sheet, StyleSet,
    };
    use zenui_tailwind::utility::DesignSystem;

    struct Cache {
        ds: DesignSystem,
        sheets: HashMap<String, &'static Sheet>,
        sets: HashMap<String, StyleSet>,
    }

    static TW_CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();

    /// Compile Tailwind 4.3.5 utility tokens into a cached `&'static Sheet`.
    pub(crate) fn tw_sheet(classes: &str) -> &'static Sheet {
        let trimmed = classes.trim();
        let cache = TW_CACHE.get_or_init(|| {
            Mutex::new(Cache {
                ds: DesignSystem::zenui(),
                sheets: HashMap::new(),
                sets: HashMap::new(),
            })
        });
        let mut guard = cache.lock().unwrap();
        if let Some(&sheet) = guard.sheets.get(trimmed) {
            return sheet;
        }
        let tokens: Vec<&str> = trimmed.split_whitespace().collect();
        let lowered = guard
            .ds
            .lower_candidates_with_defaults(&tokens, CapabilityMatrix::CURRENT)
            .unwrap_or_else(|err| panic!("invalid Tailwind fixture classes {trimmed:?}: {err}"));
        assert!(
            lowered.unknown.is_empty(),
            "unknown Tailwind fixture classes in {trimmed:?}: {:?}",
            lowered.unknown
        );
        let sheet =
            Sheet::try_intern_lowered_class_with(&tokens, || Ok::<_, Infallible>(lowered.sheet))
                .expect("infallible")
                .expect("intern fixture tailwind sheet");
        guard.sheets.insert(trimmed.to_owned(), sheet);
        sheet
    }

    /// Compile Tailwind 4.3.5 utility tokens into a real `StyleSet` (preserving class tokens for selector matching).
    pub(crate) fn style_set(classes: &str) -> StyleSet {
        let trimmed = classes.trim();
        if trimmed.is_empty() {
            return StyleSet::EMPTY;
        }
        let sheet = tw_sheet(trimmed);
        let cache = TW_CACHE.get().expect("initialized by tw_sheet");
        let mut guard = cache.lock().unwrap();
        if let Some(&ss) = guard.sets.get(trimmed) {
            return ss;
        }
        let ss = Compose::run(ComposeInput::new().with_caller(sheet))
            .expect("compose fixture tailwind style set");
        guard.sets.insert(trimmed.to_owned(), ss);
        ss
    }

    /// Parse raw CSS inline declarations through `CapabilityMatrix::CURRENT`.
    pub(crate) fn inline_css(css: &str) -> Vec<InlineDecl> {
        let trimmed = css.trim();
        if trimmed.is_empty() {
            return Vec::new();
        }
        InlineDecl::parse_css(trimmed, CapabilityMatrix::CURRENT)
            .unwrap_or_else(|err| panic!("invalid fixture inline CSS {trimmed:?}: {err}"))
    }

    /// Construct a `SnapshotElement` carrying real Tailwind `StyleSet` + CSS `inline_decls`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn element(
        id: NodeId,
        tag: &'static str,
        classes: &str,
        css: &str,
        attrs: Vec<SnapshotAttr>,
        edit: Option<TextEditState>,
        semantics: SnapshotSemantics,
        children: Vec<SnapshotNode>,
    ) -> SnapshotElement {
        SnapshotElement::new(id, tag, attrs, edit, semantics, children)
            .with_style_set(style_set(classes))
            .with_inline_decls(inline_css(css))
    }

    /// Join multiple CSS snippets (skipping empty ones) and parse into `InlineDecl`s.
    pub(crate) fn join_css(parts: &[String]) -> Vec<InlineDecl> {
        let joined: String = parts
            .iter()
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("; ");
        inline_css(&joined)
    }
}
