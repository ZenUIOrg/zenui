//! ADR-0075 框架内置默认样式表：`Origin::Base` preflight 与 `Origin::Components` 控件固有基底。
//!
//! 两张表由 `xtask generate-render` 离线经 [`zenui_style::cascade::CapabilityMatrix::CURRENT`] 预编译为确定性
//! 类型化静态级联 IR（`StaticSheet`）入库，首次级联求值时通过 [`OnceLock`] 零解析水合并长期驻留，帧路径零字符串解析；
//! 所有规则处于 `Base` / `Components` 底部，可被任意作者 `css!`、工具类或内联声明按标准级联覆盖。

use std::sync::OnceLock;

use zenui_style::cascade::{CompiledSheet, static_ir::StaticSheet};

const PREFLIGHT_BASE_STATIC: StaticSheet = include!("preflight_base_gen.rs");
const INTRINSIC_COMPONENTS_STATIC: StaticSheet = include!("intrinsic_components_gen.rs");

/// 返回内置 `Origin::Base` preflight 已编译样式表。
pub(super) fn preflight_base_sheet() -> &'static CompiledSheet {
    static SHEET: OnceLock<CompiledSheet> = OnceLock::new();
    SHEET.get_or_init(|| {
        CompiledSheet::from_static_sheet(&PREFLIGHT_BASE_STATIC)
            .expect("precompiled preflight base StaticSheet must hydrate cleanly")
    })
}

/// 返回内置 `Origin::Components` 控件固有基底已编译样式表。
pub(super) fn intrinsic_components_sheet() -> &'static CompiledSheet {
    static SHEET: OnceLock<CompiledSheet> = OnceLock::new();
    SHEET.get_or_init(|| {
        CompiledSheet::from_static_sheet(&INTRINSIC_COMPONENTS_STATIC)
            .expect("precompiled intrinsic components StaticSheet must hydrate cleanly")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use zenui_style::cascade::{
        CapabilityMatrix, CascadePseudoElement, Environment, Facts, Inherited, NodeFacts,
        PseudoStateFlags, Resolve, StyleLayers,
    };

    #[test]
    fn precompiled_default_sheets_match_live_current_parse_css() {
        let live_base = CompiledSheet::parse_css(
            super::super::builtin_css_sources::PREFLIGHT_BASE_CSS,
            CapabilityMatrix::CURRENT,
        )
        .expect("live preflight parse");
        let live_comp = CompiledSheet::parse_css(
            super::super::builtin_css_sources::INTRINSIC_COMPONENTS_CSS,
            CapabilityMatrix::CURRENT,
        )
        .expect("live intrinsic parse");

        let pre_base = preflight_base_sheet();
        let pre_comp = intrinsic_components_sheet();
        assert_eq!(pre_base.rule_count(), live_base.rule_count());
        assert_eq!(pre_base.hooks(), live_base.hooks());
        assert_eq!(pre_base.required_caps(), live_base.required_caps());
        assert_eq!(pre_comp.rule_count(), live_comp.rule_count());
        assert_eq!(pre_comp.hooks(), live_comp.hooks());
        assert_eq!(pre_comp.required_caps(), live_comp.required_caps());

        let env = Environment::new();
        let pre_layers = StyleLayers {
            base: &[pre_base],
            components: &[pre_comp],
            utilities: &[],
            inline: &[],
        };
        let live_layers = StyleLayers {
            base: &[&live_base],
            components: &[&live_comp],
            utilities: &[],
            inline: &[],
        };
        let inherited = Inherited::root(&env);

        for tag in [
            "view",
            "form",
            "text",
            "overlay",
            "button",
            "text-input",
            "checkbox",
            "icon",
            "image",
        ] {
            for pseudo in [
                None,
                Some(CascadePseudoElement::Before),
                Some(CascadePseudoElement::After),
            ] {
                let facts = Facts::standalone(NodeFacts::new(tag)).with_pseudo_element(pseudo);
                let pre_style =
                    Resolve::resolve_layers(&pre_layers, &facts, &inherited, None, &env)
                        .expect("precompiled resolve");
                let live_style =
                    Resolve::resolve_layers(&live_layers, &facts, &inherited, None, &env)
                        .expect("live resolve");
                assert_eq!(
                    pre_style, live_style,
                    "tag={tag} pseudo={pseudo:?} computed style parity"
                );
            }
        }

        // 显式覆盖 `:root` 规则（根视图节点携带 `PseudoStateFlags::ROOT`）。
        let root_facts =
            Facts::standalone(NodeFacts::new("view").with_states(PseudoStateFlags::ROOT));
        let pre_root = Resolve::resolve_layers(&pre_layers, &root_facts, &inherited, None, &env)
            .expect("precompiled :root resolve");
        let live_root = Resolve::resolve_layers(&live_layers, &root_facts, &inherited, None, &env)
            .expect("live :root resolve");
        assert_eq!(pre_root, live_root, ":root computed style parity");
    }
}
