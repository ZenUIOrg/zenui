//! 注释里的断言：每条注释声称的胜者、命中、顺序、特异性与取值，逐条对着语料数据核对。
//! 断言表由注释逐条读出，测试保证注释与已入库的数据一致。

use std::collections::HashSet;

use serde_json::Value;

use super::{class_order, entries, entry, strings, winner, winner_classes, winner_value};
use crate::tables::property_order;

/// 注释里的断言。每条断言对着已入库的数据核对，注释与数据不会各走各的。
#[derive(Clone, Copy, Debug)]
enum Claim {
    /// 这个类在所有有竞争的属性上胜出（至少有一个这样的属性）。
    Wins(&'static str),
    /// 这个类在 `winner` 胜出的属性上被命中但落败。
    Loses {
        winner: &'static str,
        loser: &'static str,
    },
    /// 这个类至少命中一个属性。
    Hits(&'static str),
    /// 这个类不命中任何属性。
    Misses(&'static str),
    /// 命中的属性只有这个类。
    OnlyHits(&'static str),
    /// 没有任何属性被命中。
    AllMiss,
    /// 这个属性的胜者只有这个类。
    Winner {
        property: &'static str,
        class: &'static str,
    },
    /// `first` 的 `getClassOrder` 名次小于 `second`。
    Order {
        first: &'static str,
        second: &'static str,
    },
    /// 这个类的名次高于条目里其它所有类。
    RanksAfterAll(&'static str),
    /// `property-order.tsv` 里 `first` 的序号小于 `second`。
    PropertyOrder {
        first: &'static str,
        second: &'static str,
    },
    /// 命中的规则里这个类最高的特异性。
    Specificity(&'static str, [u64; 3]),
    /// 这个属性的计算值。
    Value {
        property: &'static str,
        value: &'static str,
    },
    /// 不写这个属性、但去掉后会改变最终值的类只有这一个。
    Affects {
        property: &'static str,
        class: &'static str,
    },
    /// 条目的视口宽度。
    StateWidth(&'static str),
    /// 夹具 HTML 里的片段。
    FixtureContains(&'static str),
    /// 生成的 CSS 里的片段（空白按单个空格计）。
    CssContains(&'static str),
}

/// 每条注释里的断言；条目顺序与语料一致。
#[rustfmt::skip]
const NOTE_CLAIMS: &[(&str, &[Claim])] = &[
    ("specificity-hover-p4-beats-dark-p2", &[Claim::Wins("hover:p-4"), Claim::Specificity("hover:p-4", [0, 2, 0]), Claim::Specificity("dark:p-2", [0, 1, 0]), Claim::RanksAfterAll("dark:p-2")]),
    ("specificity-hover-bg-blue-500-beats-has-h1-bg-red-500", &[Claim::Wins("hover:bg-blue-500"), Claim::Specificity("hover:bg-blue-500", [0, 2, 0]), Claim::Specificity("has-[h1]:bg-red-500", [0, 1, 1])]),
    ("specificity-has-h1-applies-without-hover", &[Claim::Hits("has-[h1]:bg-red-500"), Claim::Misses("hover:bg-blue-500")]),
    ("specificity-focus-p4-beats-dark-p6", &[Claim::Wins("focus:p-4"), Claim::Specificity("focus:p-4", [0, 2, 0]), Claim::Specificity("dark:p-6", [0, 1, 0])]),
    ("specificity-group-hover-p4-beats-dark-p6", &[Claim::Wins("group-hover:p-4"), Claim::Specificity("group-hover:p-4", [0, 2, 0]), Claim::Specificity("dark:p-6", [0, 1, 0])]),
    ("specificity-has-checked-p4-beats-p6", &[Claim::Wins("has-[:checked]:p-4"), Claim::Specificity("has-[:checked]:p-4", [0, 2, 0]), Claim::Specificity("p-6", [0, 1, 0])]),
    ("specificity-not-hover-p6-beats-p4", &[Claim::Wins("not-hover:p-6"), Claim::Specificity("not-hover:p-6", [0, 2, 0]), Claim::Specificity("p-4", [0, 1, 0])]),
    ("specificity-data-state-open-beats-p4", &[Claim::Wins("data-[state=open]:p-6"), Claim::Specificity("data-[state=open]:p-6", [0, 2, 0]), Claim::Specificity("p-4", [0, 1, 0])]),
    ("specificity-aria-checked-beats-p4", &[Claim::Wins("aria-checked:p-6"), Claim::Specificity("aria-checked:p-6", [0, 2, 0]), Claim::Specificity("p-4", [0, 1, 0])]),
    ("specificity-pseudo-element-adds-c", &[Claim::Specificity("before:content-['x']", [0, 1, 1])]),
    ("specificity-where-adds-nothing", &[Claim::Specificity("in-hover:p-6", [0, 1, 0]), Claim::Specificity("hover:p-4", [0, 2, 0]), Claim::Wins("hover:p-4"), Claim::Loses { winner: "hover:p-4", loser: "in-hover:p-6" }]),
    ("specificity-nth-beats-supports", &[Claim::Specificity("nth-[2]:p-2", [0, 2, 0]), Claim::Specificity("supports-[display:flex]:p-4", [0, 1, 0]), Claim::Wins("nth-[2]:p-2")]),
    ("specificity-beats-source-order-at-equal-value", &[Claim::Specificity("has-[:checked]:p-4", [0, 2, 0]), Claim::Specificity("md:p-4", [0, 1, 0]), Claim::Wins("has-[:checked]:p-4")]),
    ("order-px2-then-p4", &[Claim::PropertyOrder { first: "padding", second: "padding-inline" }, Claim::Wins("px-2"), Claim::Loses { winner: "px-2", loser: "p-4" }]),
    ("order-p4-then-px2", &[Claim::Wins("px-2")]),
    ("order-px4-then-pl2", &[Claim::PropertyOrder { first: "padding-inline", second: "padding-left" }, Claim::Wins("pl-2")]),
    ("order-pl2-then-px4", &[Claim::Wins("pl-2")]),
    ("order-p1-px1-pl1", &[Claim::Winner { property: "padding-top", class: "p-1" }, Claim::Winner { property: "padding-bottom", class: "p-1" }, Claim::Winner { property: "padding-left", class: "pl-1" }, Claim::Winner { property: "padding-right", class: "px-1" }, Claim::Order { first: "p-1", second: "px-1" }, Claim::Order { first: "px-1", second: "pl-1" }]),
    ("order-pt2-pb4-p1", &[Claim::Winner { property: "padding-top", class: "pt-2" }, Claim::Winner { property: "padding-bottom", class: "pb-4" }, Claim::Winner { property: "padding-left", class: "p-1" }, Claim::Winner { property: "padding-right", class: "p-1" }, Claim::Order { first: "p-1", second: "pt-2" }, Claim::Order { first: "pt-2", second: "pb-4" }]),
    ("order-mt4-then-mb2", &[Claim::Winner { property: "margin-top", class: "mt-4" }, Claim::Winner { property: "margin-bottom", class: "mb-2" }]),
    ("order-m4-mx2-mt6", &[Claim::Order { first: "m-4", second: "mx-2" }, Claim::Order { first: "mx-2", second: "mt-6" }, Claim::Winner { property: "margin-top", class: "mt-6" }, Claim::Winner { property: "margin-left", class: "mx-2" }, Claim::Winner { property: "margin-right", class: "mx-2" }, Claim::Winner { property: "margin-bottom", class: "m-4" }]),
    ("order-gap4-then-gap-x-2", &[Claim::PropertyOrder { first: "gap", second: "column-gap" }, Claim::Winner { property: "column-gap", class: "gap-x-2" }, Claim::Winner { property: "row-gap", class: "gap-4" }]),
    ("order-gap-x-2-gap-y-4-gap-6", &[Claim::Value { property: "column-gap", value: "8px" }, Claim::Value { property: "row-gap", value: "16px" }]),
    ("order-w20-h20-then-size-10", &[Claim::Order { first: "size-10", second: "w-20" }, Claim::Order { first: "size-10", second: "h-20" }, Claim::Winner { property: "width", class: "w-20" }, Claim::Winner { property: "height", class: "h-20" }]),
    ("order-size-10-then-w20", &[Claim::Wins("w-20")]),
    ("order-border-then-border-2", &[Claim::Order { first: "border", second: "border-2" }]),
    ("order-border-2-then-border", &[Claim::Wins("border-2")]),
    ("order-border-2-then-border-red-500", &[Claim::Winner { property: "border-top-width", class: "border-2" }, Claim::Winner { property: "border-top-color", class: "border-red-500" }]),
    ("order-border-red-500-then-border-2", &[Claim::Winner { property: "border-top-width", class: "border-2" }, Claim::Winner { property: "border-top-color", class: "border-red-500" }]),
    ("order-border-x-2-then-border-l-4", &[Claim::PropertyOrder { first: "border-inline-start-width", second: "border-left-width" }, Claim::PropertyOrder { first: "border-inline-end-width", second: "border-left-width" }, Claim::Winner { property: "border-left-width", class: "border-l-4" }]),
    ("order-rounded-lg-then-rounded-t-sm", &[Claim::PropertyOrder { first: "border-radius", second: "border-top-left-radius" }, Claim::PropertyOrder { first: "border-radius", second: "border-top-right-radius" }, Claim::Value { property: "border-top-left-radius", value: "4px" }, Claim::Value { property: "border-top-right-radius", value: "4px" }, Claim::Value { property: "border-bottom-left-radius", value: "8px" }, Claim::Value { property: "border-bottom-right-radius", value: "8px" }]),
    ("order-rounded-t-sm-then-rounded-lg", &[Claim::Value { property: "border-top-left-radius", value: "4px" }, Claim::Value { property: "border-top-right-radius", value: "4px" }, Claim::Value { property: "border-bottom-left-radius", value: "8px" }, Claim::Value { property: "border-bottom-right-radius", value: "8px" }]),
    ("order-inset-0-then-top-2", &[Claim::Order { first: "inset-0", second: "top-2" }, Claim::PropertyOrder { first: "inset", second: "top" }, Claim::Wins("top-2")]),
    ("order-overflow-hidden-then-overflow-x-auto", &[Claim::PropertyOrder { first: "overflow", second: "overflow-x" }, Claim::Winner { property: "overflow-x", class: "overflow-x-auto" }, Claim::Winner { property: "overflow-y", class: "overflow-hidden" }]),
    ("order-leading-6-then-text-lg", &[Claim::Winner { property: "line-height", class: "leading-6" }, Claim::Winner { property: "font-size", class: "text-lg" }]),
    ("order-text-lg-then-leading-6", &[Claim::Wins("leading-6")]),
    ("order-transition-then-transition-colors", &[Claim::Wins("transition-colors"), Claim::Winner { property: "transition-property", class: "transition-colors" }]),
    ("order-transition-colors-then-duration-300", &[Claim::Wins("duration-300"), Claim::Winner { property: "transition-duration", class: "duration-300" }]),
    ("order-flex-1-then-grow", &[Claim::PropertyOrder { first: "flex", second: "flex-grow" }, Claim::Winner { property: "flex-grow", class: "grow" }]),
    ("order-basis-1-2-then-w-20", &[Claim::Winner { property: "width", class: "w-20" }, Claim::Winner { property: "flex-basis", class: "basis-1/2" }]),
    ("order-text-lg-then-text-sm", &[Claim::Wins("text-sm")]),
    ("order-text-sm-then-text-lg", &[Claim::Wins("text-sm")]),
    ("order-bg-red-500-then-bg-blue-500", &[Claim::Order { first: "bg-blue-500", second: "bg-red-500" }]),
    ("order-bg-blue-500-then-bg-red-500", &[Claim::Wins("bg-red-500")]),
    ("order-text-red-500-then-text-blue-500", &[Claim::Order { first: "text-blue-500", second: "text-red-500" }, Claim::Wins("text-red-500")]),
    ("order-bg-red-500-then-bg-red-500-50", &[Claim::Wins("bg-red-500/50")]),
    ("order-font-bold-then-font-medium", &[Claim::Wins("font-medium")]),
    ("order-z-10-then-z-20", &[Claim::Wins("z-20")]),
    ("order-grid-cols-2-then-grid-cols-10", &[Claim::Wins("grid-cols-10")]),
    ("order-duration-75-then-duration-150", &[Claim::Order { first: "duration-75", second: "duration-150" }, Claim::Wins("duration-150")]),
    ("order-duration-150-then-duration-75", &[Claim::Wins("duration-150")]),
    ("order-p-2-then-p-10", &[Claim::Wins("p-10")]),
    ("order-opacity-50-then-opacity-75", &[Claim::Wins("opacity-75")]),
    ("order-shadow-sm-then-shadow-lg", &[Claim::Order { first: "shadow-lg", second: "shadow-sm" }, Claim::Wins("shadow-sm")]),
    ("order-ring-2-then-ring-4", &[Claim::Wins("ring-4")]),
    ("order-cursor-pointer-then-cursor-not-allowed", &[Claim::Order { first: "cursor-not-allowed", second: "cursor-pointer" }, Claim::Wins("cursor-pointer")]),
    ("order-block-then-hidden", &[Claim::RanksAfterAll("hidden"), Claim::Value { property: "display", value: "none" }]),
    ("order-hidden-then-block", &[Claim::Wins("hidden")]),
    ("order-flex-then-inline-flex", &[Claim::Order { first: "flex", second: "inline-flex" }, Claim::Wins("inline-flex")]),
    ("order-grid-then-flex", &[Claim::Order { first: "flex", second: "grid" }, Claim::Wins("grid")]),
    ("order-flex-then-grid", &[Claim::Wins("grid")]),
    ("order-underline-then-line-through", &[Claim::Order { first: "line-through", second: "underline" }, Claim::Wins("underline")]),
    ("order-text-left-then-text-center", &[Claim::Order { first: "text-center", second: "text-left" }, Claim::Wins("text-left")]),
    ("order-bg-red-500-then-bg-transparent", &[Claim::Wins("bg-transparent")]),
    ("variant-focus-after-hover", &[Claim::Order { first: "hover:p-4", second: "focus:p-6" }]),
    ("variant-active-after-focus", &[Claim::Order { first: "focus:p-4", second: "active:p-6" }]),
    ("variant-disabled-after-active", &[Claim::Order { first: "active:p-4", second: "disabled:p-6" }]),
    ("variant-enabled-after-active", &[Claim::Order { first: "active:p-4", second: "enabled:p-6" }]),
    ("variant-inert-after-disabled", &[Claim::Order { first: "disabled:p-4", second: "inert:p-6" }]),
    ("variant-hover-after-focus-within", &[Claim::Order { first: "focus-within:p-4", second: "hover:p-6" }]),
    ("variant-focus-visible-after-focus", &[Claim::Order { first: "focus:p-4", second: "focus-visible:p-6" }]),
    ("variant-dark-hover-after-focus", &[Claim::Specificity("dark:hover:p-4", [0, 2, 0]), Claim::Specificity("focus:p-6", [0, 2, 0]), Claim::Wins("dark:hover:p-4")]),
    ("variant-stacked-lg-hover-beats-md-focus", &[Claim::Order { first: "md:focus:p-4", second: "lg:hover:p-6" }, Claim::Wins("lg:hover:p-6")]),
    ("variant-stacked-hover-focus-beats-disabled", &[Claim::Specificity("hover:focus:p-4", [0, 3, 0]), Claim::Wins("hover:focus:p-4"), Claim::Loses { winner: "hover:focus:p-4", loser: "disabled:p-2" }]),
    ("variant-stacked-dark-focus-beats-hover", &[Claim::Wins("dark:focus:p-4")]),
    ("variant-stacked-dark-hover-beats-focus", &[Claim::Wins("dark:hover:p-4")]),
    ("variant-hover-after-group-hover", &[Claim::Order { first: "group-hover:p-4", second: "hover:p-2" }, Claim::Wins("hover:p-2")]),
    ("variant-checked-after-peer-checked", &[Claim::Order { first: "peer-checked:p-4", second: "checked:p-2" }, Claim::Wins("checked:p-2")]),
    ("variant-peer-after-group", &[Claim::Order { first: "group-hover:p-4", second: "peer-checked:p-2" }]),
    ("variant-group-after-not", &[Claim::Order { first: "not-hover:p-4", second: "group-hover:p-2" }, Claim::Wins("group-hover:p-2")]),
    ("variant-has-after-in", &[Claim::Order { first: "in-hover:p-2", second: "has-[:where(:checked)]:p-4" }, Claim::Specificity("in-hover:p-2", [0, 1, 0]), Claim::Specificity("has-[:where(:checked)]:p-4", [0, 1, 0])]),
    ("variant-data-after-aria", &[Claim::Order { first: "aria-checked:p-2", second: "data-[state=open]:p-4" }]),
    ("variant-nth-after-data", &[Claim::Order { first: "data-[x]:p-2", second: "nth-[2]:p-4" }]),
    ("variant-motion-safe-after-supports", &[Claim::Order { first: "supports-[display:flex]:p-2", second: "motion-safe:p-4" }]),
    ("variant-contrast-more-after-motion-safe", &[Claim::Order { first: "motion-safe:p-2", second: "contrast-more:p-4" }]),
    ("variant-breakpoint-after-contrast-more", &[Claim::Order { first: "contrast-more:p-2", second: "md:p-4" }]),
    ("variant-dark-after-breakpoint", &[Claim::Wins("dark:p-2"), Claim::Loses { winner: "dark:p-2", loser: "md:p-4" }, Claim::Order { first: "md:p-4", second: "dark:p-2" }]),
    ("variant-dark-after-landscape", &[Claim::Order { first: "landscape:p-4", second: "dark:p-2" }]),
    ("variant-rtl-single-state", &[Claim::OnlyHits("rtl:p-4"), Claim::Hits("rtl:p-4")]),
    ("variant-print-after-dark", &[Claim::Hits("dark:p-2"), Claim::Hits("print:p-4"), Claim::Wins("print:p-4")]),
    ("variant-forced-colors-after-print", &[Claim::Order { first: "print:p-2", second: "forced-colors:p-4" }]),
    ("variant-pointer-fine-single-state", &[Claim::OnlyHits("pointer-fine:p-4"), Claim::Hits("pointer-fine:p-4")]),
    ("variant-any-pointer-fine-single-state", &[Claim::OnlyHits("any-pointer-fine:p-4"), Claim::Hits("any-pointer-fine:p-4")]),
    ("breakpoint-sm-md-lg-at-1024", &[Claim::Wins("lg:p-6")]),
    ("breakpoint-sm-md-lg-at-800", &[Claim::Hits("md:p-4"), Claim::Wins("md:p-4"), Claim::StateWidth("800px")]),
    ("breakpoint-sm-md-lg-at-700", &[Claim::Hits("sm:p-2"), Claim::StateWidth("700px")]),
    ("breakpoint-sm-md-lg-at-500", &[Claim::StateWidth("500px"), Claim::AllMiss]),
    ("breakpoint-max-descending-at-700", &[Claim::Hits("max-lg:p-6"), Claim::Wins("max-md:p-4"), Claim::StateWidth("700px")]),
    ("breakpoint-max-descending-at-500", &[Claim::Wins("max-sm:p-2"), Claim::StateWidth("500px")]),
    ("breakpoint-max-group-before-min-group", &[Claim::Wins("min-sm:p-4")]),
    ("breakpoint-min-ascending", &[Claim::Wins("min-[600px]:p-4")]),
    ("breakpoint-max-descending-arbitrary", &[Claim::Order { first: "max-[600px]:p-2", second: "max-[500px]:p-4" }, Claim::StateWidth("450px")]),
    ("breakpoint-bare-and-min-same-width", &[Claim::RanksAfterAll("min-md:p-2")]),
    ("breakpoint-xl-at-1300", &[Claim::Hits("xl:p-2"), Claim::StateWidth("1300px")]),
    ("breakpoint-2xl-at-1600", &[Claim::Wins("2xl:p-4"), Claim::StateWidth("1600px")]),
    ("container-md-lg-at-600", &[Claim::Wins("@lg:p-2"), Claim::FixtureContains("600px")]),
    ("container-md-lg-at-500", &[Claim::Hits("@md:p-4"), Claim::FixtureContains("500px")]),
    ("container-md-lg-at-400", &[Claim::FixtureContains("400px"), Claim::AllMiss]),
    ("container-max-group-before-min-group", &[Claim::Misses("@max-md:p-2"), Claim::Hits("@min-md:p-4"), Claim::FixtureContains("500px")]),
    ("container-bare-after-max-group", &[Claim::Hits("@max-lg:p-2"), Claim::Hits("@md:p-4"), Claim::Wins("@md:p-4"), Claim::FixtureContains("500px")]),
    ("container-min-ascending", &[Claim::Wins("@min-[500px]:p-4"), Claim::FixtureContains("600px")]),
    ("container-max-descending", &[Claim::Order { first: "@max-[600px]:p-2", second: "@max-[500px]:p-4" }, Claim::FixtureContains("450px")]),
    ("container-named-match", &[Claim::Hits("@md/sidebar:p-4"), Claim::FixtureContains("600px")]),
    ("container-named-miss", &[Claim::Misses("@md/sidebar:p-4")]),
    ("container-threshold-exact", &[Claim::Hits("@md:p-4"), Claim::FixtureContains("448px")]),
    ("container-without-container-type", &[Claim::Misses("@md:p-4")]),
    ("container-with-state", &[Claim::Hits("@md:hover:p-4"), Claim::FixtureContains("600px")]),
    ("group-has-after-group-hover", &[Claim::Order { first: "group-hover:p-2", second: "group-has-[:checked]:p-4" }]),
    ("peer-checked-and-hover", &[Claim::Hits("peer-checked:p-2"), Claim::Hits("hover:p-4"), Claim::Wins("hover:p-4")]),
    ("peer-matches-any-preceding-sibling", &[Claim::Hits("peer-hover:p-4")]),
    ("has-checked-and-hover", &[Claim::Hits("has-[:checked]:p-2"), Claim::Hits("hover:p-4"), Claim::Order { first: "hover:p-4", second: "has-[:checked]:p-2" }, Claim::Wins("has-[:checked]:p-2")]),
    ("star-descendant-after-star-child", &[Claim::Order { first: "*:p-2", second: "**:p-4" }]),
    ("not-hover", &[Claim::Hits("not-hover:p-4")]),
    ("not-hover-when-hovered", &[Claim::Misses("not-hover:p-4")]),
    ("not-class", &[Claim::Hits("not-[.foo]:p-4")]),
    ("not-class-miss", &[Claim::Misses("not-[.foo]:p-4")]),
    ("not-hover-and-focus", &[Claim::Hits("not-hover:p-2"), Claim::Hits("focus:p-4"), Claim::Wins("focus:p-4")]),
    ("aria-checked-false", &[Claim::Misses("aria-checked:p-4")]),
    ("data-state-closed", &[Claim::Misses("data-[state=open]:p-4")]),
    ("structural-first-miss", &[Claim::Misses("first:p-4")]),
    ("structural-odd", &[Claim::Misses("odd:p-4")]),
    ("structural-even", &[Claim::Hits("even:p-4")]),
    ("structural-nth-2n-plus-1", &[Claim::Misses("nth-[2n+1]:p-4")]),
    ("state-checked-miss", &[Claim::Misses("checked:p-4")]),
    ("state-default-miss", &[Claim::Misses("default:opacity-50")]),
    ("media-motion-reduce-single-state", &[Claim::Hits("motion-reduce:p-4")]),
    ("media-forced-colors-system-colors", &[Claim::Value { property: "background-color", value: "rgb(255, 255, 255)" }, Claim::Value { property: "color", value: "rgb(0, 0, 0)" }, Claim::Value { property: "border-top-color", value: "rgb(0, 0, 0)" }]),
    ("media-print-color", &[Claim::Wins("print:bg-blue-500")]),
    ("media-supports-shorthand", &[Claim::CssContains("(display: var(--tw))")]),
    ("media-supports-unknown", &[Claim::Misses("supports-[display:unknown-prop]:p-4")]),
    ("media-arbitrary-width", &[Claim::CssContains("@media (width>=600px)")]),
    ("media-arbitrary-width-miss", &[Claim::StateWidth("500px"), Claim::Misses("[@media(width>=600px)]:p-4")]),
    ("media-dark-miss", &[Claim::Misses("dark:p-4")]),
    ("important-suffix", &[Claim::Wins("p-4!"), Claim::Loses { winner: "p-4!", loser: "p-6" }]),
    ("important-beats-variant-specificity", &[Claim::Wins("p-4!")]),
    ("important-both-natural-order", &[Claim::Wins("p-6!")]),
    ("important-does-not-change-order", &[Claim::Wins("p-6!"), Claim::Loses { winner: "p-6!", loser: "p-4" }]),
    ("important-variant", &[Claim::Wins("hover:p-4!"), Claim::Loses { winner: "hover:p-4!", loser: "p-6" }]),
    ("important-shadow", &[Claim::Wins("shadow-sm!"), Claim::Loses { winner: "shadow-sm!", loser: "shadow-lg" }]),
    ("important-shorthand-vs-longhand", &[Claim::Wins("px-2!"), Claim::Loses { winner: "px-2!", loser: "p-4" }]),
    ("important-logical-vs-physical", &[Claim::Wins("ps-2!"), Claim::Loses { winner: "ps-2!", loser: "pl-4" }]),
    ("value-arbitrary-calc", &[Claim::CssContains("calc(100% - 1rem)")]),
    ("value-arbitrary-color-oklch", &[Claim::CssContains("oklch(0.72 0.19 145)")]),
    ("value-logical-ps2-pl4-ltr", &[Claim::Wins("pl-4")]),
    ("value-logical-ps2-pl4-rtl", &[Claim::Winner { property: "padding-right", class: "ps-2" }, Claim::Winner { property: "padding-left", class: "pl-4" }]),
    ("value-logical-ms4-ml2-rtl", &[Claim::Winner { property: "margin-right", class: "ms-4" }, Claim::Winner { property: "margin-left", class: "ml-2" }]),
    ("value-logical-start-left-ltr", &[Claim::Wins("left-2")]),
    ("value-logical-start-left-rtl", &[Claim::Winner { property: "right", class: "start-0" }, Claim::Winner { property: "left", class: "left-2" }]),
    ("value-logical-text-start-text-left-rtl", &[Claim::Wins("text-start"), Claim::Loses { winner: "text-start", loser: "text-left" }, Claim::Value { property: "text-align", value: "start" }]),
    ("value-color-current", &[Claim::CssContains("background-color: currentcolor")]),
    ("value-theme-text-lg", &[Claim::Winner { property: "font-size", class: "text-lg" }, Claim::Winner { property: "line-height", class: "text-lg" }]),
    ("value-theme-container", &[Claim::Value { property: "width", value: "100%" }, Claim::Value { property: "max-width", value: "1024px" }]),
    ("value-space-x", &[Claim::CssContains(".space-x-4 > :not(:last-child)")]),
    ("value-divide-x", &[Claim::CssContains(".divide-x-2 > :not(:last-child)")]),
    ("box-w20-border-4", &[Claim::Value { property: "width", value: "80px" }]),
    ("box-w20-border-4-content", &[Claim::Value { property: "width", value: "80px" }]),
    ("box-border-none", &[Claim::Value { property: "border-top-style", value: "none" }, Claim::Value { property: "border-right-style", value: "none" }, Claim::Value { property: "border-bottom-style", value: "none" }, Claim::Value { property: "border-left-style", value: "none" }]),
    ("box-border-none-with-border-4", &[Claim::Value { property: "border-top-style", value: "none" }, Claim::Value { property: "border-right-style", value: "none" }, Claim::Value { property: "border-bottom-style", value: "none" }, Claim::Value { property: "border-left-style", value: "none" }, Claim::Value { property: "border-top-width", value: "0px" }, Claim::Value { property: "border-right-width", value: "0px" }, Claim::Value { property: "border-bottom-width", value: "0px" }, Claim::Value { property: "border-left-width", value: "0px" }]),
    ("box-hidden", &[Claim::Value { property: "display", value: "none" }]),
    ("box-invisible", &[Claim::Value { property: "visibility", value: "hidden" }]),
    ("spacing-space-y-2", &[Claim::CssContains(".space-y-2 > :not(:last-child)")]),
    ("inherit-parent-red-child-border", &[Claim::Value { property: "border-top-color", value: "oklch(0.637 0.237 25.331)" }]),
    ("inherit-text-red-and-border", &[Claim::Affects { property: "border-top-color", class: "text-red-500" }, Claim::Value { property: "border-top-color", value: "oklch(0.637 0.237 25.331)" }]),
    ("inherit-text-red-border-red", &[Claim::Winner { property: "border-top-color", class: "border-red-500" }]),
    ("inherit-bg-current", &[Claim::Affects { property: "background-color", class: "text-red-500" }, Claim::Winner { property: "background-color", class: "bg-current" }]),
    ("inherit-decoration-current", &[Claim::Affects { property: "text-decoration-color", class: "text-red-500" }, Claim::Winner { property: "text-decoration-color", class: "decoration-current" }]),
    ("inherit-parent-font", &[Claim::Value { property: "font-size", value: "18px" }, Claim::Value { property: "font-weight", value: "700" }, Claim::Value { property: "line-height", value: "28px" }]),
    ("inherit-visibility", &[Claim::Value { property: "visibility", value: "visible" }]),
    ("inherit-visibility-hidden", &[Claim::Value { property: "visibility", value: "hidden" }]),
    ("inherit-pointer-events", &[Claim::Value { property: "pointer-events", value: "auto" }]),
    ("inherit-pointer-events-none", &[Claim::Value { property: "pointer-events", value: "none" }]),
    ("inherit-cursor", &[Claim::Value { property: "cursor", value: "pointer" }]),
    ("inherit-border-color-not-inherited", &[Claim::Value { property: "border-top-color", value: "rgb(0, 0, 0)" }]),
    ("inherit-custom-property", &[Claim::Value { property: "--sheen", value: "oklch(1 0 0/0.35)" }]),
    ("card-example-closed", &[Claim::Winner { property: "flex-direction", class: "flex-col" }, Claim::Winner { property: "border-top-color", class: "border-red-500" }, Claim::Winner { property: "box-shadow", class: "shadow-sm" }]),
    ("card-example-open-hovered-dark", &[Claim::FixtureContains("900px"), Claim::Winner { property: "flex-direction", class: "@md:flex-row" }, Claim::Winner { property: "border-top-color", class: "data-[state=open]:border-amber-500" }, Claim::Winner { property: "box-shadow", class: "data-[state=open]:shadow-lg" }]),
];

fn records(id: &str) -> Vec<(&'static str, &'static Value)> {
    entry(id)["winners"]
        .as_object()
        .unwrap_or_else(|| panic!("{id} 的 winners 不是对象"))
        .iter()
        .map(|(property, record)| (property.as_str(), record))
        .collect()
}

fn check_claim(id: &str, claim: Claim) {
    let data = records(id);
    match claim {
        Claim::Wins(class) => {
            let contested: Vec<&str> = data
                .iter()
                .filter(|(_, record)| {
                    let matched = strings(&record["matched"]);
                    matched.contains(&class) && matched.len() > 1
                })
                .map(|(property, _)| *property)
                .collect();
            assert!(!contested.is_empty(), "{id}: {class} 没有参与任何竞争");
            for property in contested {
                assert_eq!(winner_classes(id, property), [class], "{id}.{property}");
            }
        }
        Claim::Loses { winner, loser } => {
            let lost = data.iter().any(|(_, record)| {
                let matched = strings(&record["matched"]);
                matched.contains(&winner)
                    && matched.contains(&loser)
                    && strings(&record["winner"]) == [winner]
            });
            assert!(lost, "{id}: {loser} 没有在 {winner} 胜出的属性上落败");
        }
        Claim::Hits(class) => {
            assert!(
                data.iter()
                    .any(|(_, record)| strings(&record["matched"]).contains(&class)),
                "{id}: {class} 没有命中任何属性",
            );
        }
        Claim::Misses(class) => {
            assert!(
                data.iter()
                    .all(|(_, record)| !strings(&record["matched"]).contains(&class)),
                "{id}: {class} 命中了属性",
            );
        }
        Claim::OnlyHits(class) => {
            for (property, record) in &data {
                let matched = strings(&record["matched"]);
                assert!(
                    matched.is_empty() || matched == [class],
                    "{id}.{property}: {matched:?}"
                );
            }
        }
        Claim::AllMiss => {
            for (property, record) in &data {
                assert!(
                    strings(&record["matched"]).is_empty(),
                    "{id}.{property} 有命中的写入者"
                );
            }
        }
        Claim::Winner { property, class } => {
            assert_eq!(winner_classes(id, property), [class], "{id}.{property}");
        }
        Claim::Order { first, second } => {
            let first_rank =
                class_order(id, first).unwrap_or_else(|| panic!("{id}: {first} 没有名次"));
            let second_rank =
                class_order(id, second).unwrap_or_else(|| panic!("{id}: {second} 没有名次"));
            assert!(
                first_rank < second_rank,
                "{id}: {first}@{first_rank} {second}@{second_rank}"
            );
        }
        Claim::RanksAfterAll(class) => {
            let rank = class_order(id, class).unwrap_or_else(|| panic!("{id}: {class} 没有名次"));
            for other in strings(&entry(id)["classes"]) {
                if other == class {
                    continue;
                }
                if let Some(other_rank) = class_order(id, other) {
                    assert!(
                        rank > other_rank,
                        "{id}: {class}@{rank} {other}@{other_rank}"
                    );
                }
            }
        }
        Claim::PropertyOrder { first, second } => {
            let first_index = property_order::index_of(first)
                .unwrap_or_else(|| panic!("property-order.tsv 没有 {first}"));
            let second_index = property_order::index_of(second)
                .unwrap_or_else(|| panic!("property-order.tsv 没有 {second}"));
            assert!(
                first_index < second_index,
                "{first}@{first_index} {second}@{second_index}"
            );
        }
        Claim::Specificity(class, expected) => {
            let spec = entry(id)["specificity"][class]
                .as_array()
                .unwrap_or_else(|| panic!("{id}: {class} 没有特异性"));
            let got: Vec<u64> = spec
                .iter()
                .map(|part| part.as_u64().expect("特异性是数字"))
                .collect();
            assert_eq!(got, expected, "{id}: {class}");
        }
        Claim::Value { property, value } => {
            assert_eq!(winner_value(id, property), value, "{id}.{property}");
        }
        Claim::Affects { property, class } => {
            assert_eq!(
                strings(&winner(id, property)["affects"]),
                [class],
                "{id}.{property}"
            );
        }
        Claim::StateWidth(width) => {
            let actual = entry(id)["state"]["width"].as_u64().expect("宽度是数字");
            assert_eq!(format!("{actual}px"), width, "{id}");
        }
        Claim::FixtureContains(fragment) => {
            let fixture = entry(id)["fixture"].as_str().expect("fixture 是字符串");
            assert!(fixture.contains(fragment), "{id}: 夹具里没有 {fragment}");
        }
        Claim::CssContains(fragment) => {
            let css = entry(id)["css"].as_str().expect("css 是字符串");
            let normalized = css.split_whitespace().collect::<Vec<_>>().join(" ");
            assert!(
                normalized.contains(fragment),
                "{id}: 生成的 CSS 里没有 {fragment}"
            );
        }
    }
}

#[test]
fn every_note_claim_holds_against_the_committed_data() {
    let mut seen = HashSet::new();
    for (id, claims) in NOTE_CLAIMS {
        assert!(seen.insert(*id), "断言表里 {id} 重复");
        for claim in claims.iter().copied() {
            check_claim(id, claim);
        }
    }
}

/// `(a,b,c)` 形式的特异性。
fn has_specificity(text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    chars.windows(7).any(|window| {
        window[0] == '('
            && window[1].is_ascii_digit()
            && window[2] == ','
            && window[3].is_ascii_digit()
            && window[4] == ','
            && window[5].is_ascii_digit()
            && window[6] == ')'
    })
}

/// 带单位的数值；前一个字符是标识符或选择器里的字符时不算（那是类名的一部分）。
fn has_value_token(text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    for (index, character) in chars.iter().enumerate() {
        if !character.is_ascii_digit() {
            continue;
        }
        if index > 0 {
            let previous = chars[index - 1];
            if previous.is_alphanumeric() || "_[=:/<>.-".contains(previous) {
                continue;
            }
        }
        let mut cursor = index;
        while cursor < chars.len() && (chars[cursor].is_ascii_digit() || chars[cursor] == '.') {
            cursor += 1;
        }
        let rest: String = chars[cursor..].iter().take(3).collect();
        let unit = ["px", "rem", "deg", "ms", "em"]
            .iter()
            .find(|unit| rest.starts_with(**unit))
            .map(|unit| unit.len())
            .or_else(|| (chars.get(cursor) == Some(&'%')).then_some(1));
        let Some(unit) = unit else {
            continue;
        };
        if chars
            .get(cursor + unit)
            .is_none_or(|character| !(character.is_alphanumeric() || *character == '-'))
        {
            return true;
        }
    }
    false
}

/// 注释里是否有断言关键词；类名里的内容不算。
fn note_has_claim(entry: &Value) -> bool {
    let mut stripped = entry["note"].as_str().expect("note 是字符串").to_owned();
    let mut candidates = strings(&entry["classes"]);
    candidates.extend(strings(&entry["extra_candidates"]));
    candidates.sort_by_key(|class| std::cmp::Reverse(class.len()));
    for class in candidates {
        stripped = stripped.replace(class, &" ".repeat(class.len()));
    }
    const KEYWORDS: [&str; 11] = [
        "胜", "命中", "生效", "之后", "之前", "靠后", "靠前", "互斥", "为 none", "列 ", "行 ",
    ];
    KEYWORDS.iter().any(|keyword| stripped.contains(keyword))
        || has_specificity(&stripped)
        || has_value_token(&stripped)
}

#[test]
fn every_note_with_a_claim_is_asserted() {
    let asserted: HashSet<&str> = NOTE_CLAIMS.iter().map(|(id, _)| *id).collect();
    for entry in entries() {
        let id = entry["id"].as_str().expect("id 是字符串");
        if note_has_claim(entry) {
            assert!(
                asserted.contains(id),
                "{id}: 注释里有断言，断言表里没有这一条"
            );
        }
    }
}

#[test]
fn single_class_entries_agree_with_their_data() {
    // 注释只有类名的条目：命中的属性只有这一个类，胜者也只能是它；没有命中的
    // 属性没有胜者。
    for entry in entries() {
        let id = entry["id"].as_str().expect("id 是字符串");
        let classes = strings(&entry["classes"]);
        if classes.len() != 1 || !strings(&entry["extra_candidates"]).is_empty() {
            continue;
        }
        let class = classes[0];
        for (property, record) in records(id) {
            let matched = strings(&record["matched"]);
            assert!(
                matched.is_empty() || matched == [class],
                "{id}.{property}: matched {matched:?}"
            );
            let winner = strings(&record["winner"]);
            if matched.is_empty() {
                assert!(winner.is_empty(), "{id}.{property}: winner {winner:?}");
            } else {
                assert_eq!(winner, [class], "{id}.{property}");
            }
        }
    }
}
