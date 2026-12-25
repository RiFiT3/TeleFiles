use image::ImageReader;
use image::imageops::FilterType;
use quick_xml::Reader;
use quick_xml::events::Event;
use std::fs::File;
use std::io::{Cursor, Read};
use std::path::Path;
use telefiles_core::error::{Result, TeleFilesError};
use zip::ZipArchive;

pub const MAX_PREVIEW_TEXT_BYTES: usize = 128 * 1024;
pub const THUMB_MAX_DIM: u32 = 256;

/// Generates a bounded JPEG/PNG thumbnail from raw image bytes without keeping full-res bitmaps.
pub fn build_image_thumbnail(bytes: &[u8], max_dim: u32) -> Result<Vec<u8>> {
    let img = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .map_err(|e| TeleFilesError::Format(format!("image format error: {e}")))?
        .decode()
        .map_err(|e| TeleFilesError::Format(format!("image decode error: {e}")))?;
    let thumb = img.resize(max_dim, max_dim, FilterType::Triangle);
    let mut out = Cursor::new(Vec::new());
    thumb
        .write_to(&mut out, image::ImageFormat::Png)
        .map_err(|e| TeleFilesError::Format(format!("thumbnail encode error: {e}")))?;
    Ok(out.into_inner())
}

/// Reads a bounded UTF-8/lossy text preview from a local file.
pub fn load_text_preview(path: &Path, max_bytes: usize) -> Result<(String, bool)> {
    let mut f = File::open(path)
        .map_err(|e| TeleFilesError::io(format!("opening {}", path.display()), e))?;
    let mut buf = vec![0u8; max_bytes + 1];
    let n = f
        .read(&mut buf)
        .map_err(|e| TeleFilesError::io("reading preview bytes", e))?;
    let truncated = n > max_bytes;
    let slice = &buf[..n.min(max_bytes)];
    Ok((String::from_utf8_lossy(slice).into_owned(), truncated))
}

/// Extracts plain text preview from Office `.docx` or `.pptx` XML archives (pure Rust, zero Node/mammoth).
pub fn extract_office_text(bytes: &[u8], ext: &str, max_chars: usize) -> Result<String> {
    let cursor = Cursor::new(bytes);
    let mut archive = ZipArchive::new(cursor)
        .map_err(|e| TeleFilesError::Format(format!("Invalid Office archive: {e}")))?;
    let target_entries: Vec<String> = match ext.to_ascii_lowercase().as_str() {
        ".docx" | "docx" => vec!["word/document.xml".to_string()],
        ".xlsx" | "xlsx" => {
            let mut v = vec!["xl/sharedStrings.xml".to_string()];
            if archive.by_name("xl/worksheets/sheet1.xml").is_ok() {
                v.push("xl/worksheets/sheet1.xml".to_string());
            }
            v
        }
        ".pptx" | "pptx" => {
            let mut names: Vec<String> = (0..archive.len())
                .filter_map(|i| archive.by_index(i).ok().map(|f| f.name().to_string()))
                .filter(|n| n.starts_with("ppt/slides/slide") && n.ends_with(".xml"))
                .collect();
            names.sort();
            names
        }
        _ => {
            return Err(TeleFilesError::Unsupported(
                "Office preview supports .docx, .xlsx, and .pptx archives".into(),
            ));
        }
    };

    let mut text = String::new();
    for entry_name in target_entries {
        if text.chars().count() >= max_chars {
            break;
        }
        let Ok(mut file) = archive.by_name(&entry_name) else {
            continue;
        };
        let mut xml = String::new();
        if file.read_to_string(&mut xml).is_err() {
            continue;
        }
        let mut reader = Reader::from_str(&xml);
        let mut buf = Vec::new();
        loop {
            match reader.read_event_into(&mut buf) {
                Ok(Event::Text(e)) => {
                    if let Ok(t) = e.unescape() {
                        let s = t.trim();
                        if !s.is_empty() {
                            text.push_str(s);
                            text.push(' ');
                        }
                    }
                }
                Ok(Event::End(e)) => {
                    let local = e.name().local_name();
                    if local.as_ref() == b"p" || local.as_ref() == b"row" || local.as_ref() == b"si"
                    {
                        text.push('\n');
                    }
                }
                Ok(Event::Eof) | Err(_) => break,
                _ => {}
            }
            buf.clear();
            if text.chars().count() >= max_chars {
                break;
            }
        }
    }
    let trimmed: String = text.chars().take(max_chars).collect();
    Ok(trimmed.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn extracts_docx_text_and_builds_thumbnail() {
        // Minimal docx zip
        let mut raw = Vec::new();
        {
            let mut z = zip::ZipWriter::new(Cursor::new(&mut raw));
            let opts = zip::write::SimpleFileOptions::default();
            z.start_file("word/document.xml", opts).unwrap();
            z.write_all(br#"<w:document><w:body><w:p><w:r><w:t>Hello TeleFiles</w:t></w:r></w:p></w:body></w:document>"#).unwrap();
            z.finish().unwrap();
        }
        let txt = extract_office_text(&raw, "docx", 500).unwrap();
        assert_eq!(txt, "Hello TeleFiles");

        // Minimal PNG thumbnail
        let img = image::RgbaImage::from_pixel(64, 64, image::Rgba([37, 117, 252, 255]));
        let mut png_bytes = Vec::new();
        img.write_to(&mut Cursor::new(&mut png_bytes), image::ImageFormat::Png)
            .unwrap();
        let thumb = build_image_thumbnail(&png_bytes, 32).unwrap();
        assert!(!thumb.is_empty());
    }
}
