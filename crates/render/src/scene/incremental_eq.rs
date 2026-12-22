//! Tier 1A/1B 增量发射的穷举结构等价比较辅助（`TextStyle` / `ResolvedStyle` / `PaintVisuals`）。
//!
//! 全部解构均禁止使用 `..` 省略：未来新增任何字段都会触发编译错误，强制显式归类到
//! 纯绘制白名单或结构回退字段，消除增量发射与全量重建之间的静默分叉。

use crate::text::TextStyle;

use super::paint_visuals::PaintVisuals;
use super::style::ResolvedStyle;

/// 穷举解构比较两份 [`TextStyle`] 的全部排版整形与渲染提示字段（排除由调用方另行校验的 `decoration`）。
pub(super) fn text_style_layout_eq(a: TextStyle, b: TextStyle) -> bool {
    let TextStyle {
        size: a_size,
        weight: a_weight,
        line_height: a_lh,
        align: a_align,
        decoration: _,
        letter_spacing: a_ls,
        word_spacing: a_ws,
        word_break: a_wb,
        text_wrap: a_tw,
        text_wrap_style: a_tws,
        white_space_collapse: a_wsc,
        overflow_wrap: a_ow,
        hyphens: a_hy,
        tab_size: a_ts,
        text_indent: a_ti,
        text_indent_flags: a_tif,
        text_transform: a_tt,
        line_clamp: a_lc,
        text_overflow: a_to,
        font_family: a_ff,
        font_style: a_fs,
        font_oblique_angle_cdeg: a_oa,
        font_stretch: a_fst,
        font_variant_caps: a_fvc,
        font_variant_numeric: a_fvn,
        font_features: a_feat,
        font_variations: a_var,
        font_smoothing: a_sm,
        direction: a_dir,
    } = a;
    let TextStyle {
        size: b_size,
        weight: b_weight,
        line_height: b_lh,
        align: b_align,
        decoration: _,
        letter_spacing: b_ls,
        word_spacing: b_ws,
        word_break: b_wb,
        text_wrap: b_tw,
        text_wrap_style: b_tws,
        white_space_collapse: b_wsc,
        overflow_wrap: b_ow,
        hyphens: b_hy,
        tab_size: b_ts,
        text_indent: b_ti,
        text_indent_flags: b_tif,
        text_transform: b_tt,
        line_clamp: b_lc,
        text_overflow: b_to,
        font_family: b_ff,
        font_style: b_fs,
        font_oblique_angle_cdeg: b_oa,
        font_stretch: b_fst,
        font_variant_caps: b_fvc,
        font_variant_numeric: b_fvn,
        font_features: b_feat,
        font_variations: b_var,
        font_smoothing: b_sm,
        direction: b_dir,
    } = b;
    a_size.to_bits() == b_size.to_bits()
        && a_weight == b_weight
        && a_lh.to_bits() == b_lh.to_bits()
        && a_align == b_align
        && a_ls == b_ls
        && a_ws == b_ws
        && a_wb == b_wb
        && a_tw == b_tw
        && a_tws == b_tws
        && a_wsc == b_wsc
        && a_ow == b_ow
        && a_hy == b_hy
        && a_ts == b_ts
        && a_ti == b_ti
        && a_tif == b_tif
        && a_tt == b_tt
        && a_lc == b_lc
        && a_to == b_to
        && a_ff == b_ff
        && a_fs == b_fs
        && a_oa == b_oa
        && a_fst == b_fst
        && a_fvc == b_fvc
        && a_fvn == b_fvn
        && a_feat == b_feat
        && a_var == b_var
        && a_sm == b_sm
        && a_dir == b_dir
}

/// 穷举解构 [`ResolvedStyle`] 校验全部非纯绘制结构字段是否相等。
pub(super) fn resolved_structural_equal(
    a: ResolvedStyle,
    b: ResolvedStyle,
    overflow_clips: bool,
) -> bool {
    let ResolvedStyle {
        // 允许 Tier 1A/1B 就地更新的纯绘制字段（其中 `opacity`、`outline_width`、图标/图像与装饰传播另行校验）：
        background: _,
        text_color: _,
        border_color: _,
        outline_width: _,
        outline_color: _,
        outline_offset: _,
        outline_radius: _,
        outline_radius_full: _,
        opacity: _,
        mirrored: _,
        icon_stroke: _,
        object_fit: _,
        image_align_x: _,
        image_align_y: _,
        shadow: _,
        pointer_events: _,
        user_select: _,
        // 结构/布局/层叠/裁剪/滚动/动效字段：
        border_widths: a_bw,
        border_style: a_bs,
        radius: a_rad,
        radius_full: a_rf,
        radius_lp: a_rlp,
        z_index: a_z,
        overflow_x: a_ox,
        overflow_y: a_oy,
        scrollbar_width: a_sw,
        transform: a_tr,
        transition: a_trans,
        animation: a_anim,
        loop_period_ms: a_lp,
        loop_easing: a_le,
        container: a_ct,
        visibility: a_vis,
        isolation: a_iso,
        has_declared_transform: a_hdt,
        has_declared_filter: a_hdf,
        has_declared_backdrop_filter: a_hdbf,
        has_declared_mask: a_hdm,
        mix_blend_mode: a_mbm,
        contain: a_contain,
        will_change: a_wc,
        direction: a_dir,
        text: a_text,
    } = a;
    let ResolvedStyle {
        background: _,
        text_color: _,
        border_color: _,
        outline_width: _,
        outline_color: _,
        outline_offset: _,
        outline_radius: _,
        outline_radius_full: _,
        opacity: _,
        mirrored: _,
        icon_stroke: _,
        object_fit: _,
        image_align_x: _,
        image_align_y: _,
        shadow: _,
        pointer_events: _,
        user_select: _,
        border_widths: b_bw,
        border_style: b_bs,
        radius: b_rad,
        radius_full: b_rf,
        radius_lp: b_rlp,
        z_index: b_z,
        overflow_x: b_ox,
        overflow_y: b_oy,
        scrollbar_width: b_sw,
        transform: b_tr,
        transition: b_trans,
        animation: b_anim,
        loop_period_ms: b_lp,
        loop_easing: b_le,
        container: b_ct,
        visibility: b_vis,
        isolation: b_iso,
        has_declared_transform: b_hdt,
        has_declared_filter: b_hdf,
        has_declared_backdrop_filter: b_hdbf,
        has_declared_mask: b_hdm,
        mix_blend_mode: b_mbm,
        contain: b_contain,
        will_change: b_wc,
        direction: b_dir,
        text: b_text,
    } = b;
    let radius_ok = !overflow_clips || (a_rad == b_rad && a_rf == b_rf && a_rlp == b_rlp);
    radius_ok
        && a_bw == b_bw
        && a_bs == b_bs
        && a_z == b_z
        && a_ox == b_ox
        && a_oy == b_oy
        && a_sw == b_sw
        && a_tr == b_tr
        && a_trans == b_trans
        && a_anim == b_anim
        && a_lp == b_lp
        && a_le == b_le
        && a_ct == b_ct
        && a_vis == b_vis
        && a_iso == b_iso
        && a_hdt == b_hdt
        && a_hdf == b_hdf
        && a_hdbf == b_hdbf
        && a_hdm == b_hdm
        && a_mbm == b_mbm
        && a_contain == b_contain
        && a_wc == b_wc
        && a_dir == b_dir
        && text_style_layout_eq(a_text, b_text)
        && a_text.decoration == b_text.decoration
}

/// 穷举解构 [`PaintVisuals`] 校验全部影响裁剪、变换、滤镜、装饰传播与离屏文本整形的字段是否相等。
pub(super) fn paint_visuals_structural_equal(
    a: Option<&PaintVisuals>,
    b: Option<&PaintVisuals>,
    overflow_clips: bool,
) -> bool {
    static DEFAULT_VISUALS: std::sync::OnceLock<PaintVisuals> = std::sync::OnceLock::new();
    let default = DEFAULT_VISUALS.get_or_init(PaintVisuals::default);
    let PaintVisuals {
        // 允许 Tier 1A 就地更新的纯绘制字段（其中 `box_shadows` 的模糊标志与包围盒另行校验）：
        border_colors: _,
        border_styles: _,
        outline_style: _,
        box_shadows: _,
        bg_layers: _,
        bg_pos_x: _,
        bg_pos_y: _,
        bg_repeat: _,
        bg_origin: _,
        bg_clip: _,
        bg_blend_mode: _,
        caret_color: _,
        accent_color: _,
        fill: _,
        stroke: _,
        image_rendering: _,
        // 影响裁剪/变换/滤镜/装饰/离屏文本整形的结构字段：
        corner_radii_x: a_rx,
        corner_radii_y: a_ry,
        text_shadows: a_ts,
        text_decoration_line: a_tdl,
        text_decoration_stop: a_tds,
        text_decoration_color: a_tdc,
        text_decoration_style: a_tdst,
        text_decoration_thickness: a_tdt,
        text_underline_offset: a_tuo,
        transform_origin: a_to,
        transform_box: a_tb,
        clip_path: a_cp,
        filter_ops: a_filters,
        backdrop_filter_ops: a_backdrop_filters,
        mask_layers: a_mask_layers,
        placeholder_visual: a_ph,
        selection_visual: a_sel,
        scroll: a_scroll,
    } = a.unwrap_or(default);
    let PaintVisuals {
        border_colors: _,
        border_styles: _,
        outline_style: _,
        box_shadows: _,
        bg_layers: _,
        bg_pos_x: _,
        bg_pos_y: _,
        bg_repeat: _,
        bg_origin: _,
        bg_clip: _,
        bg_blend_mode: _,
        caret_color: _,
        accent_color: _,
        fill: _,
        stroke: _,
        image_rendering: _,
        corner_radii_x: b_rx,
        corner_radii_y: b_ry,
        text_shadows: b_ts,
        text_decoration_line: b_tdl,
        text_decoration_stop: b_tds,
        text_decoration_color: b_tdc,
        text_decoration_style: b_tdst,
        text_decoration_thickness: b_tdt,
        text_underline_offset: b_tuo,
        transform_origin: b_to,
        transform_box: b_tb,
        clip_path: b_cp,
        filter_ops: b_filters,
        backdrop_filter_ops: b_backdrop_filters,
        mask_layers: b_mask_layers,
        placeholder_visual: b_ph,
        selection_visual: b_sel,
        scroll: b_scroll,
    } = b.unwrap_or(default);
    let radii_ok = !overflow_clips || (a_rx == b_rx && a_ry == b_ry);
    radii_ok
        && a_ts == b_ts
        && a_tdl == b_tdl
        && a_tds == b_tds
        && a_tdc == b_tdc
        && a_tdst == b_tdst
        && a_tdt == b_tdt
        && a_tuo == b_tuo
        && a_to == b_to
        && a_tb == b_tb
        && a_cp == b_cp
        && a_filters == b_filters
        && a_backdrop_filters == b_backdrop_filters
        && a_mask_layers == b_mask_layers
        && a_ph == b_ph
        && a_sel == b_sel
        && a_scroll == b_scroll
}
