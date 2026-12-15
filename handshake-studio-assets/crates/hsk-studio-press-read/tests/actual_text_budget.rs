//! A marked span can cover many glyphs. Account its UTF-8 bytes over the entire document.
use hsk_studio_accord::CancellationToken;
use hsk_studio_press_read::{VectorItem, VectorNote, read_vector_document, read_vector_document_per_glyph};
use std::fmt::Write;

fn marked_pdf(text: &str, counts: &[usize]) -> Vec<u8> {
    let mut encoded = String::from("FEFF");
    for unit in text.encode_utf16() {
        write!(encoded, "{unit:04X}").unwrap();
    }
    let kids = (0..counts.len()).map(|i| format!("{} 0 R", 4 + 2 * i)).collect::<Vec<_>>().join(" ");
    let mut objects = vec![
        "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
        format!("<< /Type /Pages /Count {} /Kids [{kids}] >>", counts.len()),
        "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
    ];
    for (i, &count) in counts.iter().enumerate() {
        let stream = format!(
            "BT /F 8 Tf 20 100 Td /Span << /ActualText <{encoded}> >> BDC ({}) Tj EMC ET\n",
            "A".repeat(count)
        );
        objects.push(format!(
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Resources << /Font << /F 3 0 R >> >> /Contents {} 0 R >>",
            5 + 2 * i
        ));
        objects.push(format!("<< /Length {} >>\nstream\n{stream}endstream", stream.len()));
    }
    let mut pdf = String::from("%PDF-1.7\n");
    let mut index = String::from("0000000000 65535 f \n");
    let size = objects.len() + 1;
    for (i, object) in objects.iter().enumerate() {
        writeln!(index, "{:010} 00000 n ", pdf.len()).unwrap();
        writeln!(pdf, "{} 0 obj\n{object}\nendobj", i + 1).unwrap();
    }
    let offset = pdf.len();
    write!(pdf, "xref\n0 {size}\n{index}trailer\n<< /Size {size} /Root 1 0 R >>\nstartxref\n{offset}\n%%EOF\n").unwrap();
    pdf.into_bytes()
}

fn check_marked_spans(text: &str, requested: &[usize], expected: &[usize]) {
    let pdf = marked_pdf(text, requested);
    let doc = read_vector_document_per_glyph(&pdf, 1 << 20, &CancellationToken::default()).unwrap();
    assert_eq!(doc.pages.len(), expected.len());
    let mut retained = 0;
    for (i, page) in doc.pages.iter().enumerate() {
        let mut count = 0;
        for item in &page.items {
            if let VectorItem::Draw { glyph: Some(g), .. } = item {
                assert_eq!(g.actual_text.as_deref(), Some(text));
                retained += text.len();
                count += 1;
            }
        }
        assert_eq!(count, expected[i], "page {i}: {:?}", page.notes);
        assert_eq!(page.notes.contains(&VectorNote::Budget), count < requested[i]);
    }
    assert!(retained <= 1 << 20);
}

#[test]
fn one_replacement_preserves_every_draw_in_the_span() {
    let text = "m".repeat(4096);
    let pdf = marked_pdf(&text, &[20_000]);
    let doc = read_vector_document(&pdf, pdf.len(), &CancellationToken::default()).unwrap();
    let mut extracted = String::new();
    let mut count = 0;
    for item in &doc.pages[0].items {
        if let VectorItem::Draw { glyph: Some(g), .. } = item {
            assert_eq!(g.unicode.as_deref(), Some("A"));
            assert_eq!(g.actual_text.as_deref(), Some(if count == 0 { text.as_str() } else { "" }));
            extracted.push_str(g.extraction_text().unwrap());
            count += 1;
        }
    }
    assert_eq!(count, 20_000);
    assert_eq!(extracted, text);
    assert!(!doc.pages[0].notes.contains(&VectorNote::Budget));
}

#[test]
fn distinct_spans_share_the_same_utf8_budget_across_pages() {
    let text = "\u{e9}".repeat(4096);
    let pdf = marked_pdf(&text, &[1; 129]);
    let doc = read_vector_document(&pdf, pdf.len(), &CancellationToken::default()).unwrap();
    assert_eq!(doc.pages.len(), 129);
    for (i, page) in doc.pages.iter().enumerate() {
        let mut spans = page.items.iter().filter_map(|item| match item {
            VectorItem::Draw { glyph: Some(g), .. } => g.extraction_text(),
            _ => None,
        });
        assert_eq!(spans.next(), (i < 128).then_some(text.as_str()), "page {i}");
        assert_eq!(spans.next(), None);
        assert_eq!(page.notes.contains(&VectorNote::Budget), i == 128);
    }
}

#[test]
fn layout_repair_actual_text_aggregate_over_budget_stops_before_the_next_copy() {
    check_marked_spans(&"m".repeat(4096), &[20_000], &[256]);
}

#[test]
fn layout_repair_actual_text_utf8_bytes_span_pages_and_the_exact_limit_is_valid() {
    check_marked_spans(&"é".repeat(4096), &[100, 28, 1], &[100, 28, 0]);
    check_marked_spans("été", &[2, 3], &[2, 3]);
}
