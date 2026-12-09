//! 静态 Tailwind 4.3.5 工具类到 CSS AST 节点的展开表。

use crate::order::AstNode;

pub(super) fn compile_static_utility(name: &str) -> Option<Vec<AstNode>> {
    let d = |p: &str, v: &str| vec![AstNode::decl(p, v)];
    Some(match name {
        // Display
        "block" => d("display", "block"),
        "inline-block" => d("display", "inline-block"),
        "inline" => d("display", "inline"),
        "flex" => d("display", "flex"),
        "inline-flex" => d("display", "inline-flex"),
        "table" => d("display", "table"),
        "inline-table" => d("display", "inline-table"),
        "grid" => d("display", "grid"),
        "inline-grid" => d("display", "inline-grid"),
        "contents" => d("display", "contents"),
        "flow-root" => d("display", "flow-root"),
        "list-item" => d("display", "list-item"),
        "hidden" => d("display", "none"),

        // Position & Visibility & Isolation
        "static" => d("position", "static"),
        "fixed" => d("position", "fixed"),
        "absolute" => d("position", "absolute"),
        "relative" => d("position", "relative"),
        "sticky" => d("position", "sticky"),
        "visible" => d("visibility", "visible"),
        "invisible" => d("visibility", "hidden"),
        "collapse" => d("visibility", "collapse"),
        "isolate" => d("isolation", "isolate"),
        "isolation-auto" => d("isolation", "auto"),

        // Box sizing / Float / Clear
        "box-border" => d("box-sizing", "border-box"),
        "box-content" => d("box-sizing", "content-box"),
        "float-right" => d("float", "right"),
        "float-left" => d("float", "left"),
        "float-start" => d("float", "inline-start"),
        "float-end" => d("float", "inline-end"),
        "float-none" => d("float", "none"),
        "clear-left" => d("clear", "left"),
        "clear-right" => d("clear", "right"),
        "clear-both" => d("clear", "both"),
        "clear-none" => d("clear", "none"),

        // Screen reader only
        "sr-only" => vec![
            AstNode::decl("position", "absolute"),
            AstNode::decl("width", "1px"),
            AstNode::decl("height", "1px"),
            AstNode::decl("padding", "0"),
            AstNode::decl("margin", "-1px"),
            AstNode::decl("overflow", "hidden"),
            AstNode::decl("clip-path", "inset(50%)"),
            AstNode::decl("white-space", "nowrap"),
            AstNode::decl("border-width", "0"),
        ],
        "not-sr-only" => vec![
            AstNode::decl("position", "static"),
            AstNode::decl("width", "auto"),
            AstNode::decl("height", "auto"),
            AstNode::decl("padding", "0"),
            AstNode::decl("margin", "0"),
            AstNode::decl("overflow", "visible"),
            AstNode::decl("clip-path", "none"),
            AstNode::decl("white-space", "normal"),
        ],

        // Flex / Grid alignment & flow
        "flex-row" => d("flex-direction", "row"),
        "flex-row-reverse" => d("flex-direction", "row-reverse"),
        "flex-col" => d("flex-direction", "column"),
        "flex-col-reverse" => d("flex-direction", "column-reverse"),
        "flex-wrap" => d("flex-wrap", "wrap"),
        "flex-wrap-reverse" => d("flex-wrap", "wrap-reverse"),
        "flex-nowrap" => d("flex-wrap", "nowrap"),
        "flex-1" => d("flex", "1"),
        "flex-auto" => d("flex", "auto"),
        "flex-initial" => d("flex", "0 auto"),
        "flex-none" => d("flex", "none"),
        "grow" => d("flex-grow", "1"),
        "grow-0" => d("flex-grow", "0"),
        "shrink" => d("flex-shrink", "1"),
        "shrink-0" => d("flex-shrink", "0"),
        "grid-flow-row" => d("grid-auto-flow", "row"),
        "grid-flow-col" => d("grid-auto-flow", "column"),
        "grid-flow-dense" => d("grid-auto-flow", "dense"),
        "grid-flow-row-dense" => d("grid-auto-flow", "row dense"),
        "grid-flow-col-dense" => d("grid-auto-flow", "column dense"),
        "auto-rows-auto" => d("grid-auto-rows", "auto"),
        "auto-rows-min" => d("grid-auto-rows", "min-content"),
        "auto-rows-max" => d("grid-auto-rows", "max-content"),
        "auto-rows-fr" => d("grid-auto-rows", "minmax(0, 1fr)"),
        "auto-cols-auto" => d("grid-auto-columns", "auto"),
        "auto-cols-min" => d("grid-auto-columns", "min-content"),
        "auto-cols-max" => d("grid-auto-columns", "max-content"),
        "auto-cols-fr" => d("grid-auto-columns", "minmax(0, 1fr)"),
        "items-start" => d("align-items", "flex-start"),
        "items-end" => d("align-items", "flex-end"),
        "items-center" => d("align-items", "center"),
        "items-baseline" => d("align-items", "baseline"),
        "items-stretch" => d("align-items", "stretch"),
        "justify-start" => d("justify-content", "flex-start"),
        "justify-end" => d("justify-content", "flex-end"),
        "justify-center" => d("justify-content", "center"),
        "justify-between" => d("justify-content", "space-between"),
        "justify-around" => d("justify-content", "space-around"),
        "justify-evenly" => d("justify-content", "space-evenly"),
        "justify-stretch" => d("justify-content", "stretch"),
        "content-start" => d("align-content", "flex-start"),
        "content-end" => d("align-content", "flex-end"),
        "content-center" => d("align-content", "center"),
        "content-between" => d("align-content", "space-between"),
        "content-around" => d("align-content", "space-around"),
        "content-evenly" => d("align-content", "space-evenly"),
        "content-normal" => d("align-content", "normal"),
        "self-auto" => d("align-self", "auto"),
        "self-start" => d("align-self", "flex-start"),
        "self-end" => d("align-self", "flex-end"),
        "self-center" => d("align-self", "center"),
        "self-stretch" => d("align-self", "stretch"),
        "place-content-center" => d("place-content", "center"),
        "place-content-start" => d("place-content", "start"),
        "place-content-end" => d("place-content", "end"),
        "place-content-between" => d("place-content", "space-between"),
        "place-items-start" => d("place-items", "start"),
        "place-items-end" => d("place-items", "end"),
        "place-items-center" => d("place-items", "center"),
        "place-items-stretch" => d("place-items", "stretch"),
        "place-self-auto" => d("place-self", "auto"),
        "place-self-start" => d("place-self", "start"),
        "place-self-end" => d("place-self", "end"),
        "place-self-center" => d("place-self", "center"),
        "place-self-stretch" => d("place-self", "stretch"),

        // Overflow / Overscroll / Break
        "overflow-auto" => d("overflow", "auto"),
        "overflow-hidden" => d("overflow", "hidden"),
        "overflow-clip" => d("overflow", "clip"),
        "overflow-visible" => d("overflow", "visible"),
        "overflow-scroll" => d("overflow", "scroll"),
        "overflow-x-auto" => d("overflow-x", "auto"),
        "overflow-x-hidden" => d("overflow-x", "hidden"),
        "overflow-x-visible" => d("overflow-x", "visible"),
        "overflow-x-scroll" => d("overflow-x", "scroll"),
        "overflow-y-auto" => d("overflow-y", "auto"),
        "overflow-y-hidden" => d("overflow-y", "hidden"),
        "overflow-y-visible" => d("overflow-y", "visible"),
        "overflow-y-scroll" => d("overflow-y", "scroll"),
        "overscroll-auto" => d("overscroll-behavior", "auto"),
        "overscroll-contain" => d("overscroll-behavior", "contain"),
        "overscroll-none" => d("overscroll-behavior", "none"),
        "break-after-page" => d("break-after", "page"),
        "break-inside-avoid" => d("break-inside", "avoid"),

        // Border styles
        "border-solid" => vec![
            AstNode::decl("--tw-border-style", "solid"),
            AstNode::decl("border-style", "solid"),
        ],
        "border-dashed" => vec![
            AstNode::decl("--tw-border-style", "dashed"),
            AstNode::decl("border-style", "dashed"),
        ],
        "border-dotted" => vec![
            AstNode::decl("--tw-border-style", "dotted"),
            AstNode::decl("border-style", "dotted"),
        ],
        "border-double" => vec![
            AstNode::decl("--tw-border-style", "double"),
            AstNode::decl("border-style", "double"),
        ],
        "border-hidden" => vec![
            AstNode::decl("--tw-border-style", "hidden"),
            AstNode::decl("border-style", "hidden"),
        ],
        "border-none" => vec![
            AstNode::decl("--tw-border-style", "none"),
            AstNode::decl("border-style", "none"),
        ],

        // Outline static
        "outline" => vec![
            AstNode::decl("outline-style", "var(--tw-outline-style)"),
            AstNode::decl("outline-width", "1px"),
        ],
        "outline-none" => vec![
            AstNode::decl("--tw-outline-style", "none"),
            AstNode::decl("outline-style", "none"),
        ],
        "outline-hidden" => vec![
            AstNode::decl("--tw-outline-style", "none"),
            AstNode::decl("outline-style", "none"),
            AstNode::at_rule(
                "@media",
                "(forced-colors: active)",
                vec![
                    AstNode::decl("outline", "2px solid transparent"),
                    AstNode::decl("outline-offset", "2px"),
                ],
            ),
        ],

        // Ring static
        "ring" => vec![
            AstNode::decl(
                "--tw-ring-shadow",
                "var(--tw-ring-inset,) 0 0 0 calc(1px + var(--tw-ring-offset-width)) var(--tw-ring-color, currentcolor)",
            ),
            AstNode::decl("box-shadow", BOX_SHADOW_VALUE),
        ],
        "ring-inset" => d("--tw-ring-inset", "inset"),

        // Background static
        "bg-fixed" => d("background-attachment", "fixed"),
        "bg-local" => d("background-attachment", "local"),
        "bg-scroll" => d("background-attachment", "scroll"),
        "bg-clip-border" => d("background-clip", "border-box"),
        "bg-clip-padding" => d("background-clip", "padding-box"),
        "bg-clip-content" => d("background-clip", "content-box"),
        "bg-clip-text" => d("background-clip", "text"),
        "bg-origin-border" => d("background-origin", "border-box"),
        "bg-origin-padding" => d("background-origin", "padding-box"),
        "bg-origin-content" => d("background-origin", "content-box"),
        "bg-center" => d("background-position", "center"),
        "bg-top" => d("background-position", "top"),
        "bg-bottom" => d("background-position", "bottom"),
        "bg-left" => d("background-position", "left"),
        "bg-right" => d("background-position", "right"),
        "bg-repeat" => d("background-repeat", "repeat"),
        "bg-no-repeat" => d("background-repeat", "no-repeat"),
        "bg-repeat-x" => d("background-repeat", "repeat-x"),
        "bg-repeat-y" => d("background-repeat", "repeat-y"),
        "bg-auto" => d("background-size", "auto"),
        "bg-cover" => d("background-size", "cover"),
        "bg-contain" => d("background-size", "contain"),
        "bg-radial" => vec![
            AstNode::decl("--tw-gradient-position", "in oklab"),
            AstNode::decl(
                "background-image",
                "radial-gradient(var(--tw-gradient-stops))",
            ),
        ],
        "bg-conic" => vec![
            AstNode::decl("--tw-gradient-position", "in oklab"),
            AstNode::decl(
                "background-image",
                "conic-gradient(var(--tw-gradient-stops))",
            ),
        ],

        // Typography static
        "italic" => d("font-style", "italic"),
        "not-italic" => d("font-style", "normal"),
        "antialiased" => vec![
            AstNode::decl("-webkit-font-smoothing", "antialiased"),
            AstNode::decl("-moz-osx-font-smoothing", "grayscale"),
        ],
        "subpixel-antialiased" => vec![
            AstNode::decl("-webkit-font-smoothing", "auto"),
            AstNode::decl("-moz-osx-font-smoothing", "auto"),
        ],
        "tabular-nums" => vec![
            AstNode::decl("--tw-numeric-spacing", "tabular-nums"),
            AstNode::decl("font-variant-numeric", FONT_VARIANT_NUMERIC_VALUE),
        ],
        "underline" => d("text-decoration-line", "underline"),
        "overline" => d("text-decoration-line", "overline"),
        "line-through" => d("text-decoration-line", "line-through"),
        "no-underline" => d("text-decoration-line", "none"),
        "uppercase" => d("text-transform", "uppercase"),
        "lowercase" => d("text-transform", "lowercase"),
        "capitalize" => d("text-transform", "capitalize"),
        "normal-case" => d("text-transform", "none"),
        "truncate" => vec![
            AstNode::decl("overflow", "hidden"),
            AstNode::decl("text-overflow", "ellipsis"),
            AstNode::decl("white-space", "nowrap"),
        ],
        "text-ellipsis" => d("text-overflow", "ellipsis"),
        "text-clip" => d("text-overflow", "clip"),
        "text-wrap" => d("text-wrap", "wrap"),
        "text-nowrap" => d("text-wrap", "nowrap"),
        "text-balance" => d("text-wrap", "balance"),
        "text-pretty" => d("text-wrap", "pretty"),
        "text-left" => d("text-align", "left"),
        "text-center" => d("text-align", "center"),
        "text-right" => d("text-align", "right"),
        "text-justify" => d("text-align", "justify"),
        "text-start" => d("text-align", "start"),
        "text-end" => d("text-align", "end"),
        "align-baseline" => d("vertical-align", "baseline"),
        "align-top" => d("vertical-align", "top"),
        "align-middle" => d("vertical-align", "middle"),
        "align-bottom" => d("vertical-align", "bottom"),
        "whitespace-normal" => d("white-space", "normal"),
        "whitespace-nowrap" => d("white-space", "nowrap"),
        "whitespace-pre" => d("white-space", "pre"),
        "whitespace-pre-line" => d("white-space", "pre-line"),
        "whitespace-pre-wrap" => d("white-space", "pre-wrap"),
        "break-normal" => vec![
            AstNode::decl("overflow-wrap", "normal"),
            AstNode::decl("word-break", "normal"),
        ],
        "break-words" => d("overflow-wrap", "break-word"),
        "break-all" => d("word-break", "break-all"),
        "break-keep" => d("word-break", "keep-all"),
        "hyphens-none" => vec![
            AstNode::decl("-webkit-hyphens", "none"),
            AstNode::decl("hyphens", "none"),
        ],
        "hyphens-manual" => vec![
            AstNode::decl("-webkit-hyphens", "manual"),
            AstNode::decl("hyphens", "manual"),
        ],
        "hyphens-auto" => vec![
            AstNode::decl("-webkit-hyphens", "auto"),
            AstNode::decl("hyphens", "auto"),
        ],
        "list-none" => d("list-style-type", "none"),
        "list-disc" => d("list-style-type", "disc"),
        "list-decimal" => d("list-style-type", "decimal"),
        "list-inside" => d("list-style-position", "inside"),
        "list-outside" => d("list-style-position", "outside"),

        // Interactivity / Effects / Filters / Transforms / Transitions
        "cursor-auto" => d("cursor", "auto"),
        "cursor-default" => d("cursor", "default"),
        "cursor-pointer" => d("cursor", "pointer"),
        "cursor-wait" => d("cursor", "wait"),
        "cursor-text" => d("cursor", "text"),
        "cursor-move" => d("cursor", "move"),
        "cursor-not-allowed" => d("cursor", "not-allowed"),
        "cursor-grab" => d("cursor", "grab"),
        "cursor-grabbing" => d("cursor", "grabbing"),
        "cursor-col-resize" => d("cursor", "col-resize"),
        "cursor-row-resize" => d("cursor", "row-resize"),
        "object-center" => d("object-position", "center"),
        "object-top" => d("object-position", "top"),
        "object-bottom" => d("object-position", "bottom"),
        "object-left" => d("object-position", "left"),
        "object-right" => d("object-position", "right"),
        "object-left-top" | "object-top-left" => d("object-position", "left top"),
        "object-left-bottom" | "object-bottom-left" => d("object-position", "left bottom"),
        "object-right-top" | "object-top-right" => d("object-position", "right top"),
        "object-right-bottom" | "object-bottom-right" => d("object-position", "right bottom"),
        "bg-none" => d("background-image", "none"),
        "border-t" => vec![
            AstNode::decl("border-top-style", "var(--tw-border-style)"),
            AstNode::decl("border-top-width", "1px"),
        ],
        "border-r" => vec![
            AstNode::decl("border-right-style", "var(--tw-border-style)"),
            AstNode::decl("border-right-width", "1px"),
        ],
        "border-b" => vec![
            AstNode::decl("border-bottom-style", "var(--tw-border-style)"),
            AstNode::decl("border-bottom-width", "1px"),
        ],
        "border-l" => vec![
            AstNode::decl("border-left-style", "var(--tw-border-style)"),
            AstNode::decl("border-left-width", "1px"),
        ],
        "border-x" => vec![
            AstNode::decl("border-inline-style", "var(--tw-border-style)"),
            AstNode::decl("border-inline-width", "1px"),
        ],
        "border-y" => vec![
            AstNode::decl("border-block-style", "var(--tw-border-style)"),
            AstNode::decl("border-block-width", "1px"),
        ],
        "border-s" => vec![
            AstNode::decl("border-inline-start-style", "var(--tw-border-style)"),
            AstNode::decl("border-inline-start-width", "1px"),
        ],
        "border-e" => vec![
            AstNode::decl("border-inline-end-style", "var(--tw-border-style)"),
            AstNode::decl("border-inline-end-width", "1px"),
        ],
        "divide-x" => vec![
            AstNode::at_root(vec![]),
            AstNode::rule(
                ":where(& > :not(:last-child))",
                vec![
                    AstNode::decl("--tw-sort", "divide-x-width"),
                    AstNode::decl("--tw-divide-x-reverse", "0"),
                    AstNode::decl("border-inline-style", "var(--tw-border-style)"),
                    AstNode::decl(
                        "border-inline-start-width",
                        "calc(1px * var(--tw-divide-x-reverse))",
                    ),
                    AstNode::decl(
                        "border-inline-end-width",
                        "calc(1px * calc(1 - var(--tw-divide-x-reverse)))",
                    ),
                ],
            ),
        ],
        "divide-y" => vec![
            AstNode::at_root(vec![]),
            AstNode::rule(
                ":where(& > :not(:last-child))",
                vec![
                    AstNode::decl("--tw-sort", "divide-y-width"),
                    AstNode::decl("--tw-divide-y-reverse", "0"),
                    AstNode::decl("border-bottom-style", "var(--tw-border-style)"),
                    AstNode::decl("border-top-style", "var(--tw-border-style)"),
                    AstNode::decl("border-top-width", "calc(1px * var(--tw-divide-y-reverse))"),
                    AstNode::decl(
                        "border-bottom-width",
                        "calc(1px * calc(1 - var(--tw-divide-y-reverse)))",
                    ),
                ],
            ),
        ],
        "divide-x-reverse" => vec![
            AstNode::at_root(vec![]),
            AstNode::rule(
                ":where(& > :not(:last-child))",
                vec![
                    AstNode::decl("--tw-sort", "divide-x-width"),
                    AstNode::decl("--tw-divide-x-reverse", "1"),
                ],
            ),
        ],
        "divide-y-reverse" => vec![
            AstNode::at_root(vec![]),
            AstNode::rule(
                ":where(& > :not(:last-child))",
                vec![
                    AstNode::decl("--tw-sort", "divide-y-width"),
                    AstNode::decl("--tw-divide-y-reverse", "1"),
                ],
            ),
        ],
        "divide-solid" => vec![AstNode::rule(
            ":where(& > :not(:last-child))",
            vec![
                AstNode::decl("--tw-border-style", "solid"),
                AstNode::decl("border-style", "solid"),
            ],
        )],
        "divide-dashed" => vec![AstNode::rule(
            ":where(& > :not(:last-child))",
            vec![
                AstNode::decl("--tw-border-style", "dashed"),
                AstNode::decl("border-style", "dashed"),
            ],
        )],
        "divide-dotted" => vec![AstNode::rule(
            ":where(& > :not(:last-child))",
            vec![
                AstNode::decl("--tw-border-style", "dotted"),
                AstNode::decl("border-style", "dotted"),
            ],
        )],
        "divide-double" => vec![AstNode::rule(
            ":where(& > :not(:last-child))",
            vec![
                AstNode::decl("--tw-border-style", "double"),
                AstNode::decl("border-style", "double"),
            ],
        )],
        "divide-none" => vec![AstNode::rule(
            ":where(& > :not(:last-child))",
            vec![
                AstNode::decl("--tw-border-style", "none"),
                AstNode::decl("border-style", "none"),
            ],
        )],
        "pointer-events-none" => d("pointer-events", "none"),
        "pointer-events-auto" => d("pointer-events", "auto"),
        "select-none" => vec![
            AstNode::decl("-webkit-user-select", "none"),
            AstNode::decl("user-select", "none"),
        ],
        "select-text" => vec![
            AstNode::decl("-webkit-user-select", "text"),
            AstNode::decl("user-select", "text"),
        ],
        "select-all" => vec![
            AstNode::decl("-webkit-user-select", "all"),
            AstNode::decl("user-select", "all"),
        ],
        "select-auto" => vec![
            AstNode::decl("-webkit-user-select", "auto"),
            AstNode::decl("user-select", "auto"),
        ],
        "resize-none" => d("resize", "none"),
        "resize" => d("resize", "both"),
        "resize-y" => d("resize", "vertical"),
        "resize-x" => d("resize", "horizontal"),
        "touch-pan-x" => vec![
            AstNode::decl("--tw-pan-x", "pan-x"),
            AstNode::decl(
                "touch-action",
                "var(--tw-pan-x, ) var(--tw-pan-y, ) var(--tw-pinch-zoom, )",
            ),
        ],
        "snap-x" => d("scroll-snap-type", "x var(--tw-scroll-snap-strictness)"),
        "snap-y" => d("scroll-snap-type", "y var(--tw-scroll-snap-strictness)"),
        "snap-mandatory" => d("--tw-scroll-snap-strictness", "mandatory"),
        "snap-proximity" => d("--tw-scroll-snap-strictness", "proximity"),
        "snap-start" => d("scroll-snap-align", "start"),
        "snap-end" => d("scroll-snap-align", "end"),
        "snap-center" => d("scroll-snap-align", "center"),
        "appearance-none" => d("appearance", "none"),
        "appearance-auto" => d("appearance", "auto"),
        "filter" => d("filter", FILTER_VALUE),
        "filter-none" => d("filter", "none"),
        "blur-none" => vec![
            AstNode::at_root(vec![]),
            AstNode::decl("--tw-blur", " "),
            AstNode::decl("filter", FILTER_VALUE),
        ],
        "drop-shadow" => vec![
            AstNode::at_root(vec![]),
            AstNode::decl(
                "--tw-drop-shadow-size",
                "drop-shadow(0 1px 2px var(--tw-drop-shadow-color, rgb(0 0 0 / 0.1))) drop-shadow(0 1px 1px var(--tw-drop-shadow-color, rgb(0 0 0 / 0.06)))",
            ),
            AstNode::decl(
                "--tw-drop-shadow",
                "drop-shadow(0 1px 2px rgb(0 0 0 / 0.1)) drop-shadow(0 1px 1px rgb(0 0 0 / 0.06))",
            ),
            AstNode::decl("filter", FILTER_VALUE),
        ],
        "drop-shadow-none" => vec![
            AstNode::at_root(vec![]),
            AstNode::decl("--tw-drop-shadow", " "),
            AstNode::decl("filter", FILTER_VALUE),
        ],
        "grayscale" => vec![
            AstNode::decl("--tw-grayscale", "grayscale(100%)"),
            AstNode::decl("filter", FILTER_VALUE),
        ],
        "grayscale-0" => vec![
            AstNode::decl("--tw-grayscale", "grayscale(0%)"),
            AstNode::decl("filter", FILTER_VALUE),
        ],
        "invert" => vec![
            AstNode::decl("--tw-invert", "invert(100%)"),
            AstNode::decl("filter", FILTER_VALUE),
        ],
        "invert-0" => vec![
            AstNode::decl("--tw-invert", "invert(0%)"),
            AstNode::decl("filter", FILTER_VALUE),
        ],
        "sepia" => vec![
            AstNode::decl("--tw-sepia", "sepia(100%)"),
            AstNode::decl("filter", FILTER_VALUE),
        ],
        "sepia-0" => vec![
            AstNode::decl("--tw-sepia", "sepia(0%)"),
            AstNode::decl("filter", FILTER_VALUE),
        ],
        "backdrop-filter" => d("backdrop-filter", BACKDROP_FILTER_VALUE),
        "backdrop-filter-none" => d("backdrop-filter", "none"),
        "backdrop-blur-none" => vec![
            AstNode::at_root(vec![]),
            AstNode::decl("--tw-backdrop-blur", " "),
            AstNode::decl("backdrop-filter", BACKDROP_FILTER_VALUE),
        ],
        "backdrop-grayscale" => vec![
            AstNode::at_root(vec![]),
            AstNode::decl("--tw-backdrop-grayscale", "grayscale(100%)"),
            AstNode::decl("backdrop-filter", BACKDROP_FILTER_VALUE),
        ],
        "backdrop-grayscale-0" => vec![
            AstNode::at_root(vec![]),
            AstNode::decl("--tw-backdrop-grayscale", "grayscale(0%)"),
            AstNode::decl("backdrop-filter", BACKDROP_FILTER_VALUE),
        ],
        "backdrop-invert" => vec![
            AstNode::at_root(vec![]),
            AstNode::decl("--tw-backdrop-invert", "invert(100%)"),
            AstNode::decl("backdrop-filter", BACKDROP_FILTER_VALUE),
        ],
        "backdrop-invert-0" => vec![
            AstNode::at_root(vec![]),
            AstNode::decl("--tw-backdrop-invert", "invert(0%)"),
            AstNode::decl("backdrop-filter", BACKDROP_FILTER_VALUE),
        ],
        "backdrop-sepia" => vec![
            AstNode::at_root(vec![]),
            AstNode::decl("--tw-backdrop-sepia", "sepia(100%)"),
            AstNode::decl("backdrop-filter", BACKDROP_FILTER_VALUE),
        ],
        "backdrop-sepia-0" => vec![
            AstNode::at_root(vec![]),
            AstNode::decl("--tw-backdrop-sepia", "sepia(0%)"),
            AstNode::decl("backdrop-filter", BACKDROP_FILTER_VALUE),
        ],
        "outline-solid" => vec![
            AstNode::decl("--tw-outline-style", "solid"),
            AstNode::decl("outline-style", "solid"),
        ],
        "outline-dashed" => vec![
            AstNode::decl("--tw-outline-style", "dashed"),
            AstNode::decl("outline-style", "dashed"),
        ],
        "outline-dotted" => vec![
            AstNode::decl("--tw-outline-style", "dotted"),
            AstNode::decl("outline-style", "dotted"),
        ],
        "outline-double" => vec![
            AstNode::decl("--tw-outline-style", "double"),
            AstNode::decl("outline-style", "double"),
        ],
        "transform-gpu" => d(
            "transform",
            "translateZ(0) var(--tw-rotate-x, ) var(--tw-rotate-y, ) var(--tw-rotate-z, ) var(--tw-skew-x, ) var(--tw-skew-y, )",
        ),
        "transform-none" => d("transform", "none"),
        "translate-none" => d("translate", "none"),
        "scale-none" => d("scale", "none"),
        "rotate-none" => d("rotate", "none"),
        "origin-center" => d("transform-origin", "center"),
        "origin-top" => d("transform-origin", "top"),
        "origin-top-left" => d("transform-origin", "0 0"),
        "origin-top-right" => d("transform-origin", "100% 0"),
        "origin-right" => d("transform-origin", "100%"),
        "origin-bottom" => d("transform-origin", "bottom"),
        "origin-bottom-left" => d("transform-origin", "0 100%"),
        "origin-bottom-right" => d("transform-origin", "100% 100%"),
        "origin-left" => d("transform-origin", "0"),
        "transition" => vec![
            AstNode::decl(
                "transition-property",
                "color, background-color, border-color, outline-color, text-decoration-color, fill, stroke, --tw-gradient-from, --tw-gradient-via, --tw-gradient-to, opacity, box-shadow, transform, translate, scale, rotate, filter, -webkit-backdrop-filter, backdrop-filter, display, content-visibility, overlay, pointer-events",
            ),
            AstNode::decl(
                "transition-timing-function",
                "var(--tw-ease, var(--default-transition-timing-function))",
            ),
            AstNode::decl(
                "transition-duration",
                "var(--tw-duration, var(--default-transition-duration))",
            ),
        ],
        "transition-all" => vec![
            AstNode::decl("transition-property", "all"),
            AstNode::decl(
                "transition-timing-function",
                "var(--tw-ease, var(--default-transition-timing-function))",
            ),
            AstNode::decl(
                "transition-duration",
                "var(--tw-duration, var(--default-transition-duration))",
            ),
        ],
        "transition-colors" => vec![
            AstNode::decl(
                "transition-property",
                "color, background-color, border-color, outline-color, text-decoration-color, fill, stroke, --tw-gradient-from, --tw-gradient-via, --tw-gradient-to",
            ),
            AstNode::decl(
                "transition-timing-function",
                "var(--tw-ease, var(--default-transition-timing-function))",
            ),
            AstNode::decl(
                "transition-duration",
                "var(--tw-duration, var(--default-transition-duration))",
            ),
        ],
        "transition-opacity" => vec![
            AstNode::decl("transition-property", "opacity"),
            AstNode::decl(
                "transition-timing-function",
                "var(--tw-ease, var(--default-transition-timing-function))",
            ),
            AstNode::decl(
                "transition-duration",
                "var(--tw-duration, var(--default-transition-duration))",
            ),
        ],
        "transition-shadow" => vec![
            AstNode::decl("transition-property", "box-shadow"),
            AstNode::decl(
                "transition-timing-function",
                "var(--tw-ease, var(--default-transition-timing-function))",
            ),
            AstNode::decl(
                "transition-duration",
                "var(--tw-duration, var(--default-transition-duration))",
            ),
        ],
        "transition-transform" => vec![
            AstNode::decl("transition-property", "transform, translate, scale, rotate"),
            AstNode::decl(
                "transition-timing-function",
                "var(--tw-ease, var(--default-transition-timing-function))",
            ),
            AstNode::decl(
                "transition-duration",
                "var(--tw-duration, var(--default-transition-duration))",
            ),
        ],
        "transition-none" => d("transition-property", "none"),
        "will-change-auto" => d("will-change", "auto"),
        "will-change-scroll" => d("will-change", "scroll-position"),
        "will-change-contents" => d("will-change", "contents"),
        "will-change-transform" => d("will-change", "transform"),
        "object-contain" => d("object-fit", "contain"),
        "object-cover" => d("object-fit", "cover"),
        "object-fill" => d("object-fit", "fill"),
        "object-none" => d("object-fit", "none"),
        "object-scale-down" => d("object-fit", "scale-down"),
        "content-none" => vec![
            AstNode::decl("--tw-content", "none"),
            AstNode::decl("content", "none"),
        ],
        _ => return None,
    })
}

pub(super) const BOX_SHADOW_VALUE: &str = "var(--tw-inset-shadow), var(--tw-inset-ring-shadow), var(--tw-ring-offset-shadow), var(--tw-ring-shadow), var(--tw-shadow)";
pub(super) const FILTER_VALUE: &str = "var(--tw-blur, ) var(--tw-brightness, ) var(--tw-contrast, ) var(--tw-grayscale, ) var(--tw-hue-rotate, ) var(--tw-invert, ) var(--tw-saturate, ) var(--tw-sepia, ) var(--tw-drop-shadow, )";
pub(super) const BACKDROP_FILTER_VALUE: &str = "var(--tw-backdrop-blur, ) var(--tw-backdrop-brightness, ) var(--tw-backdrop-contrast, ) var(--tw-backdrop-grayscale, ) var(--tw-backdrop-hue-rotate, ) var(--tw-backdrop-invert, ) var(--tw-backdrop-opacity, ) var(--tw-backdrop-saturate, ) var(--tw-backdrop-sepia, )";
pub(super) const TRANSFORM_VALUE: &str = "var(--tw-rotate-x, ) var(--tw-rotate-y, ) var(--tw-rotate-z, ) var(--tw-skew-x, ) var(--tw-skew-y, )";
const FONT_VARIANT_NUMERIC_VALUE: &str = "var(--tw-ordinal, ) var(--tw-slashed-zero, ) var(--tw-numeric-figure, ) var(--tw-numeric-spacing, ) var(--tw-numeric-fraction, )";
