//! Gallery 确定性离屏回归门禁。
//!
//! 检查仓库里的绘制记录黄金、两次生成的逐字节一致性、文件索引完整性与
//! 证据体积预算。失配时 `check_workspace` 会把 actual 与首个差异写入
//! `target/gallery-artifacts/`。

use std::sync::OnceLock;

use zenui::style::Direction;
use zenui_gallery::Page;
use zenui_gallery::golden::{
    self, CheckReport, GOLDEN_FILE_BUDGET_BYTES, GOLDEN_TOTAL_BUDGET_BYTES,
};

/// 三个只读断言共用一次矩阵生成，避免在 CI 里重复构建同一批场景。
fn report() -> &'static CheckReport {
    static REPORT: OnceLock<CheckReport> = OnceLock::new();
    REPORT.get_or_init(|| golden::check_workspace().expect("generate the gallery matrix"))
}

#[test]
fn checked_in_goldens_match_the_headless_matrix() {
    let report = report();
    assert!(report.is_ok(), "{}", report.message());
}

#[test]
fn two_consecutive_generations_are_byte_identical() {
    let first = golden::golden_files().expect("first generation");
    let second = golden::golden_files().expect("second generation");
    assert_eq!(
        first, second,
        "the paint-record projection is not reproducible"
    );
    let font_identity = format!("text font={}/", zenui_gallery::FONT_BYTES.len());
    for (page, text) in &first {
        for forbidden in [
            "NodeId",
            "Blob",
            "Instant",
            "elapsed",
            "thread",
            "SystemTime",
            "ptr=",
        ] {
            assert!(
                !text.contains(forbidden),
                "{page}: golden contains run-dependent marker {forbidden:?}"
            );
        }
        assert!(
            text.contains(&font_identity),
            "{page}: text is not shaped with the bundled Tuffy font"
        );
        assert!(
            !text.contains("text font=0/"),
            "{page}: a text run lost its font identity"
        );
    }
}

#[test]
fn golden_files_match_the_page_index() {
    let report = report();
    assert!(report.missing.is_empty(), "missing: {:?}", report.missing);
    assert!(report.orphans.is_empty(), "orphans: {:?}", report.orphans);
    for page in Page::ALL {
        assert!(
            golden::golden_path(page).is_file(),
            "{} golden is not in the repository",
            page.name()
        );
    }
}

#[test]
fn the_matrix_covers_pages_themes_scales_and_states() {
    assert_eq!(golden::all_cells().len(), 100);
    assert_eq!(golden::cells(Page::Rtl).len(), 12);
    assert_eq!(golden::cells(Page::TextScale).len(), 12);
    assert_eq!(golden::cells(Page::Actions).len(), 8);
    assert_eq!(golden::cells(Page::Forms).len(), 7);
    assert_eq!(golden::cells(Page::Overlays).len(), 7);
    assert_eq!(golden::cells(Page::Navigation).len(), 6);
    assert_eq!(golden::cells(Page::Feedback).len(), 6);
    for page in Page::ALL {
        let cells = golden::cells(page);
        assert!(cells.len() >= 6, "{} lost its base matrix", page.name());
        for (index, cell) in cells.iter().take(6).enumerate() {
            assert_eq!(cell.page, page);
            assert_eq!(cell.theme, golden::ThemeKind::ALL[index / 2]);
            assert_eq!(
                cell.window_scale_percent,
                if index % 2 == 0 { 100 } else { 150 }
            );
            assert_eq!(cell.direction, Direction::Ltr);
            assert_eq!(cell.text_scale_percent, 100);
        }
    }
}

#[test]
fn theme_scale_direction_and_state_cells_are_all_distinct() {
    for page in Page::ALL {
        let cells = golden::cells(page);
        let mut rendered = Vec::with_capacity(cells.len());
        for cell in cells {
            rendered.push((
                cell.header(),
                golden::render_cell(cell).expect("render every matrix cell"),
            ));
        }
        for (index, (left_header, left)) in rendered.iter().enumerate() {
            for (right_header, right) in rendered.iter().skip(index + 1) {
                assert_ne!(
                    left,
                    right,
                    "{}: cells are identical:\n  {left_header}\n  {right_header}",
                    page.name()
                );
            }
        }
    }
}

#[test]
fn golden_artifacts_fit_the_evidence_budget() {
    let report = report();
    assert!(
        report.bytes <= GOLDEN_TOTAL_BUDGET_BYTES,
        "goldens use {} bytes, over the {} byte budget",
        report.bytes,
        GOLDEN_TOTAL_BUDGET_BYTES
    );
    assert!(
        report.max_file_bytes <= GOLDEN_FILE_BUDGET_BYTES,
        "largest golden uses {} bytes, over the {} byte file budget",
        report.max_file_bytes,
        GOLDEN_FILE_BUDGET_BYTES
    );
}
