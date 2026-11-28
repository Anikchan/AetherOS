//! DA-AC-05 against **real poppler**: a 200-page PDF opens and is searched.
//!
//! `tests/pdf.rs` proves the flow with fake `pdfinfo`/`pdftotext`/`pdftoppm`
//! scripts on a temporary `PATH`, so it runs everywhere but never touches the
//! real tools. This test is the other half: it needs poppler installed
//! (`brew install poppler`, `apt-get install poppler-utils`) and then opens a
//! generated 200-page PDF through the app controller, searches it and jumps to
//! a hit. When poppler is missing it prints a `SKIP` line and passes, so the
//! macOS dev host and a CI runner without poppler stay green.
//!
//! It generates its own PDF (no fixture binary in git): a minimal PDF 1.4 file
//! with 200 pages of Helvetica text and one searchable marker on page 150.
//!
//! ```text
//! cargo test -p aether-documents --test pdf_real -- --nocapture
//! ```

use std::path::{Path, PathBuf};

use slint::{ComponentHandle, Model};

use aether_documents::document::RecentFiles;
use aether_documents::pdf::PdfAdapter;
use aether_documents::{DocumentsApp, DocumentsController};

const PAGES: u32 = 200;
/// Marker that only appears on page 150 (one-based).
const MARKER: &str = "needle-marker-150";
const MARKER_PAGE_ONE_BASED: u32 = 150;

fn temp_dir(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "aether-documents-pdfreal-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

#[test]
fn a_200_page_pdf_opens_and_searches_with_real_poppler() {
    let Ok(adapter) = PdfAdapter::detect() else {
        println!(
            "SKIP a_200_page_pdf_opens_and_searches_with_real_poppler: poppler-utils is not on \
             PATH (pdftoppm/pdftotext); install it to run DA-AC-05 against the real tools"
        );
        return;
    };

    i_slint_backend_testing::init_integration_test_with_system_time();

    let dir = temp_dir("open");
    std::fs::create_dir_all(&dir).unwrap();
    let pdf_path = dir.join("field-manual.pdf");
    write_pdf(&pdf_path, PAGES);
    assert!(
        std::fs::metadata(&pdf_path).unwrap().len() > 10_000,
        "the generated PDF looks empty"
    );

    let ui = DocumentsApp::new().unwrap();
    ui.show().unwrap();
    let recent = RecentFiles::new(dir.join("recent.txt"));
    let controller = DocumentsController::with_pdf_adapter(ui, recent, Ok(adapter));
    controller.open_path(&pdf_path);

    // Opened as a PDF, page count from `pdfinfo`, first page rendered by
    // `pdftoppm` and decoded (not a placeholder).
    assert!(
        controller.is_pdf(),
        "the controller did not open the PDF: {}",
        controller.ui().get_status()
    );
    assert_eq!(controller.pdf().as_ref().unwrap().page_count(), PAGES);
    assert_eq!(controller.ui().get_page_count(), PAGES as i32);
    assert_eq!(controller.ui().get_page_label().to_string(), "Page 1 of 200");
    let first = controller.ui().get_pdf_page_image();
    assert!(
        first.size().width > 100 && first.size().height > 100,
        "page 1 rendered as {}x{} (poppler output not decoded)",
        first.size().width,
        first.size().height
    );

    // The sidebar lists every page with a text summary.
    assert_eq!(controller.ui().get_pages().row_count(), PAGES as usize);

    // Search finds the marker on page 150 and nowhere else.
    controller.apply_find(MARKER);
    assert_eq!(
        controller.hits().len(),
        1,
        "expected exactly one hit for {MARKER}, got {:?}",
        controller
            .hits()
            .iter()
            .map(|hit| (hit.page, hit.preview.clone()))
            .collect::<Vec<_>>()
    );
    assert_eq!(controller.hits()[0].page, (MARKER_PAGE_ONE_BASED - 1) as usize);

    // The chip jumps to it and that page renders at the current zoom.
    controller.goto_page((MARKER_PAGE_ONE_BASED - 1) as usize);
    assert_eq!(
        controller.ui().get_page_label().to_string(),
        "Page 150 of 200"
    );
    let marked = controller.ui().get_pdf_page_image();
    assert!(
        marked.size().width > 100 && marked.size().height > 100,
        "page 150 rendered as {}x{}",
        marked.size().width,
        marked.size().height
    );
    // A different page must not share the marker.
    controller.apply_find("page 200 of 200");
    assert!(
        !controller.hits().iter().any(|hit| hit.page == 0),
        "the page-200 text was found on page 1"
    );

    std::fs::remove_dir_all(&dir).ok();
}

/// Write a minimal, valid PDF 1.4 file with `pages` pages of Helvetica text.
///
/// Object layout: 1 catalog, 2 page tree, 3 font, then a page object and a
/// content stream per page: `4 + 2 * i` and `5 + 2 * i`.
fn write_pdf(path: &Path, pages: u32) {
    let mut out: Vec<u8> = b"%PDF-1.4\n".to_vec();
    // offsets[n] = byte offset of object n, 1-based.
    let mut offsets: Vec<usize> = vec![0, 0];

    let object = |out: &mut Vec<u8>, offsets: &mut Vec<usize>, id: usize| {
        while offsets.len() <= id {
            offsets.push(0);
        }
        offsets[id] = out.len();
        out.extend_from_slice(format!("{id} 0 obj\n").as_bytes());
    };

    let page_id = |index: u32| 4 + 2 * index;
    let content_id = |index: u32| 5 + 2 * index;

    object(&mut out, &mut offsets, 1);
    out.extend_from_slice(b"<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");

    object(&mut out, &mut offsets, 2);
    let kids: Vec<String> = (0..pages).map(|i| format!("{} 0 R", page_id(i))).collect();
    out.extend_from_slice(
        format!(
            "<< /Type /Pages /Count {pages} /Kids [{}] >>\nendobj\n",
            kids.join(" ")
        )
        .as_bytes(),
    );

    object(&mut out, &mut offsets, 3);
    out.extend_from_slice(
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n",
    );

    for index in 0..pages {
        let number = index + 1;
        // Page object.
        object(&mut out, &mut offsets, page_id(index) as usize);
        out.extend_from_slice(
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] \
                 /Resources << /Font << /F1 3 0 R >> >> /Contents {} 0 R >>\nendobj\n",
                content_id(index)
            )
            .as_bytes(),
        );

        // Content stream: a heading line plus the marker on page 150.
        let mut content = format!(
            "BT /F1 20 Tf 72 720 Td (AetherOS field manual) Tj 0 -28 Td \
             (Page {number} of {pages}) Tj ET\n"
        );
        if number == MARKER_PAGE_ONE_BASED {
            content.push_str(&format!("BT /F1 12 Tf 72 660 Td ({MARKER}) Tj ET\n"));
        }
        object(&mut out, &mut offsets, content_id(index) as usize);
        out.extend_from_slice(
            format!(
                "<< /Length {} >>\nstream\n{}endstream\nendobj\n",
                content.len(),
                content
            )
            .as_bytes(),
        );
    }

    let xref_offset = out.len();
    let count = offsets.len() - 1;
    out.extend_from_slice(format!("xref\n0 {}\n", count + 1).as_bytes());
    out.extend_from_slice(b"0000000000 65535 f \n");
    for id in 1..=count {
        out.extend_from_slice(format!("{:010} 00000 n \n", offsets[id]).as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n",
            count + 1
        )
        .as_bytes(),
    );

    std::fs::write(path, out).expect("write the generated PDF");
}
