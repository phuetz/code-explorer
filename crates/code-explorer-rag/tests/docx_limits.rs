//! Hostile inputs must fail before unbounded decompression or image expansion.
use code_explorer_rag::docx::{
    docx_colored_paragraphs, docx_to_markdown, docx_to_markdown_with_images,
};
use std::io::Write;
use zip::write::SimpleFileOptions;

fn fixture(entries: &[(&str, &[u8])]) -> tempfile::NamedTempFile {
    let file = tempfile::NamedTempFile::new().unwrap();
    let mut zip = zip::ZipWriter::new(file.reopen().unwrap());
    for (name, bytes) in entries {
        zip.start_file(
            *name,
            SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated),
        )
        .unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap();
    file
}
const RELS: &str = r#"<Relationships><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="media/image.png"/></Relationships>"#;

#[test]
fn rejects_zip_bomb_for_all_document_readers() {
    let xml = format!(
        "<w:document><w:body><w:p><w:r><w:t>{}</w:t></w:r></w:p></w:body></w:document>",
        "x".repeat(33 * 1024 * 1024)
    );
    let file = fixture(&[("word/document.xml", xml.as_bytes())]);
    assert!(file.as_file().metadata().unwrap().len() < 40_000);
    assert!(docx_to_markdown(file.path()).is_err());
    assert!(docx_colored_paragraphs(file.path()).is_err());
    assert!(docx_to_markdown_with_images(file.path()).is_err());
}

#[test]
fn rejects_oversize_relationships_and_image() {
    let xml = b"<w:document><w:body/></w:document>";
    let rels = format!(
        "<Relationships>{}</Relationships>",
        " ".repeat(33 * 1024 * 1024)
    );
    let file = fixture(&[
        ("word/document.xml", xml),
        ("word/_rels/document.xml.rels", rels.as_bytes()),
    ]);
    assert!(docx_to_markdown_with_images(file.path()).is_err());
    let image = vec![0; 11 * 1024 * 1024];
    let file = fixture(&[
        ("word/document.xml", xml),
        ("word/_rels/document.xml.rels", RELS.as_bytes()),
        ("word/media/image.png", &image),
    ]);
    assert!(docx_to_markdown_with_images(file.path()).is_err());
}

#[test]
fn rejects_repeated_blips_before_expanding_output() {
    let xml = format!(
        "<w:document><w:body><w:p>{}</w:p></w:body></w:document>",
        r#"<a:blip r:embed="rId1"/>"#.repeat(30)
    );
    let image = vec![0; 1024 * 1024];
    let file = fixture(&[
        ("word/document.xml", xml.as_bytes()),
        ("word/_rels/document.xml.rels", RELS.as_bytes()),
        ("word/media/image.png", &image),
    ]);
    assert!(file.as_file().metadata().unwrap().len() < 3000);
    assert!(docx_to_markdown_with_images(file.path()).is_err());
}

#[test]
fn preserves_small_document_and_repeated_image() {
    let xml = br#"<w:document><w:body><w:p><w:r><w:t>Hello</w:t></w:r><a:blip r:embed="rId1"/><a:blip r:embed="rId1"/></w:p></w:body></w:document>"#;
    let file = fixture(&[
        ("word/document.xml", xml),
        ("word/_rels/document.xml.rels", RELS.as_bytes()),
        ("word/media/image.png", b"small"),
    ]);
    let md = docx_to_markdown_with_images(file.path()).unwrap();
    assert!(md.contains("Hello"));
    assert_eq!(md.matches("data:image/png;base64,").count(), 2);
}
