//! render 场景 harness：场景构建、presentation delta 追赶、文本资产与分词。
//!
//! 子模块保留原顶层集成目标的用例与断言。GPU 用例共享显示与合成资源，
//! 仍单独留在 `tests/gpu.rs`，在 `E:/zenui-test.lock` 下串行运行。

#![allow(dead_code, unused_braces)]

mod anchor_facts;
mod cascade_invalidation;
mod cascade_render;
mod class_merge;
mod color_glyphs;
mod containment_and_will_change;
mod cursor;
mod damage;
mod data_conditions;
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
mod size_conditions;
mod stacking;
mod text_assets;
mod text_layout;
mod virtualized;
