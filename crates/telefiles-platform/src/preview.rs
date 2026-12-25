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
pub const THUMB_MAX_DIM: u32 = 320;
pub const FULL_IMAGE_PREVIEW_MAX_BYTES: u64 = 12 * 1024 * 1024;

pub fn ext_of(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase())
        .unwrap_or_default()
}

pub fn is_image_file(name: &str) -> bool {
    matches!(
        ext_of(name).as_str(),
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp"
    )
}

pub fn is_video_file(name: &str) -> bool {
    matches!(
        ext_of(name).as_str(),
        "mp4" | "mkv" | "webm" | "avi" | "mov" | "m4v" | "mpg" | "mpeg" | "wmv" | "flv" | "ts"
    )
}

pub fn is_audio_file(name: &str) -> bool {
    matches!(
        ext_of(name).as_str(),
        "mp3" | "flac" | "ogg" | "opus" | "m4a" | "aac" | "wav" | "wma"
    )
}

pub fn is_office_zip(name: &str) -> bool {
    matches!(
        ext_of(name).as_str(),
        "docx"
            | "docm"
            | "dotx"
            | "dotm"
            | "xlsx"
            | "xlsm"
            | "xltx"
            | "xltm"
            | "pptx"
            | "pptm"
            | "ppsx"
            | "ppsm"
            | "potx"
            | "potm"
            | "odt"
            | "ods"
            | "odp"
            | "odg"
            | "ott"
            | "ots"
            | "otp"
    )
}

pub fn is_text_previewable(name: &str) -> bool {
    matches!(
        ext_of(name).as_str(),
        "txt"
            | "md"
            | "json"
            | "csv"
            | "tsv"
            | "srt"
            | "vtt"
            | "ass"
            | "ssa"
            | "sub"
            | "sbv"
            | "log"
            | "ini"
            | "cfg"
            | "toml"
            | "yaml"
            | "yml"
            | "xml"
            | "html"
            | "htm"
            | "css"
            | "js"
            | "ts"
            | "rs"
            | "py"
            | "sh"
    )
}

/// Generates a bounded PNG thumbnail from raw image bytes without retaining full-res bitmaps.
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

/// Extracts the embedded JPEG thumbnail from a JPEG's EXIF APP1 IFD1 header (first 64-128 KB).
/// Mirrors Teldra's `miniaturaExif` so large camera photos preview instantly.
pub fn extract_exif_thumbnail(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.len() < 4 || bytes[0] != 0xff || bytes[1] != 0xd8 {
        return None;
    }
    let mut o = 2usize;
    while o + 4 <= bytes.len() {
        if bytes[o] != 0xff {
            return None;
        }
        let marker = bytes[o + 1];
        if marker == 0xda || marker == 0xd9 {
            return None;
        }
        let len = u16::from_be_bytes([bytes[o + 2], bytes[o + 3]]) as usize;
        if len < 2 {
            return None;
        }
        if marker == 0xe1 && o + 10 <= bytes.len() && &bytes[o + 4..o + 10] == b"Exif\0\0" {
            let t = o + 10;
            let end = bytes.len().min(o + 2 + len);
            if t + 8 > end {
                return None;
            }
            let le = &bytes[t..t + 2] == b"II";
            let u16_at = |x: usize| -> Option<u16> {
                let s = bytes.get(x..x + 2)?;
                Some(if le {
                    u16::from_le_bytes([s[0], s[1]])
                } else {
                    u16::from_be_bytes([s[0], s[1]])
                })
            };
            let u32_at = |x: usize| -> Option<u32> {
                let s = bytes.get(x..x + 4)?;
                Some(if le {
                    u32::from_le_bytes([s[0], s[1], s[2], s[3]])
                } else {
                    u32::from_be_bytes([s[0], s[1], s[2], s[3]])
                })
            };
            let ifd0 = t.checked_add(u32_at(t + 4)? as usize)?;
            let n0 = u16_at(ifd0)? as usize;
            let ifd1_ptr = ifd0.checked_add(2)?.checked_add(n0.checked_mul(12)?)?;
            let ifd1_rel = u32_at(ifd1_ptr)? as usize;
            if ifd1_rel == 0 {
                return None;
            }
            let ifd1 = t.checked_add(ifd1_rel)?;
            let n1 = u16_at(ifd1)? as usize;
            let mut off = 0usize;
            let mut tam = 0usize;
            for i in 0..n1 {
                let e = ifd1.checked_add(2)?.checked_add(i * 12)?;
                let tag = u16_at(e)?;
                if tag == 0x0201 {
                    off = u32_at(e + 8)? as usize;
                } else if tag == 0x0202 {
                    tam = u32_at(e + 8)? as usize;
                }
            }
            if off == 0 || tam < 64 {
                return None;
            }
            let start = t.checked_add(off)?;
            let stop = start.checked_add(tam)?;
            if stop > end {
                return None;
            }
            let jpg = &bytes[start..stop];
            if jpg.starts_with(&[0xff, 0xd8]) {
                return Some(jpg.to_vec());
            }
            return None;
        }
        o = o.checked_add(2)?.checked_add(len)?;
    }
    None
}

/// Extracts an embedded thumbnail from Office (`docProps/thumbnail.*`) or OpenDocument ZIP archives.
pub fn extract_zip_thumbnail_from_bytes(bytes: &[u8]) -> Option<Vec<u8>> {
    extract_zip_thumbnail_from_reader(Cursor::new(bytes))
}

pub fn extract_zip_thumbnail_from_file(path: &Path) -> Option<Vec<u8>> {
    let f = File::open(path).ok()?;
    extract_zip_thumbnail_from_reader(f)
}

fn extract_zip_thumbnail_from_reader<R: Read + std::io::Seek>(reader: R) -> Option<Vec<u8>> {
    const CANDIDATES: &[&str] = &[
        "docProps/thumbnail.jpeg",
        "docProps/thumbnail.jpg",
        "docProps/thumbnail.png",
        "Thumbnails/thumbnail.png",
    ];
    let mut archive = ZipArchive::new(reader).ok()?;
    for name in CANDIDATES {
        if let Ok(mut entry) = archive.by_name(name)
            && entry.size() > 64
            && entry.size() <= 4 * 1024 * 1024
        {
            let mut out = Vec::with_capacity(entry.size() as usize);
            if entry.read_to_end(&mut out).is_ok() && !out.is_empty() {
                return Some(out);
            }
        }
    }
    None
}

/// Extracts embedded cover art from ID3v2 (`APIC` frame in MP3) or FLAC (`METADATA_BLOCK_PICTURE`).
pub fn extract_audio_cover(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.starts_with(b"ID3") && bytes.len() >= 10 {
        let major = bytes[3];
        let tag_size = syncsafe_u32(&bytes[6..10])? as usize;
        let end = bytes.len().min(10 + tag_size);
        let mut pos = 10usize;
        while pos + 10 <= end {
            let id = &bytes[pos..pos + 4];
            if id == [0, 0, 0, 0] {
                break;
            }
            let frame_size = if major == 4 {
                syncsafe_u32(&bytes[pos + 4..pos + 8])? as usize
            } else {
                u32::from_be_bytes([
                    bytes[pos + 4],
                    bytes[pos + 5],
                    bytes[pos + 6],
                    bytes[pos + 7],
                ]) as usize
            };
            let body_start = pos + 10;
            let body_end = body_start.checked_add(frame_size)?;
            if body_end > end {
                break;
            }
            if id == b"APIC" {
                let body = &bytes[body_start..body_end];
                if body.len() > 4 {
                    let enc = body[0];
                    // Skip MIME (null-terminated Latin-1)
                    let mime_end = body[1..].iter().position(|&b| b == 0)? + 1;
                    // Skip picture type byte
                    let desc_start = mime_end + 2;
                    if desc_start >= body.len() {
                        return None;
                    }
                    let img_start = match enc {
                        1 | 2 => {
                            let mut i = desc_start;
                            while i + 1 < body.len() {
                                if body[i] == 0 && body[i + 1] == 0 {
                                    i += 2;
                                    break;
                                }
                                i += 2;
                            }
                            i
                        }
                        _ => {
                            let rel = body[desc_start..].iter().position(|&b| b == 0)?;
                            desc_start + rel + 1
                        }
                    };
                    if img_start < body.len() {
                        let pic = &body[img_start..];
                        if pic.len() > 128 && pic.len() <= 4 * 1024 * 1024 && is_image_magic(pic) {
                            return Some(pic.to_vec());
                        }
                    }
                }
            }
            pos = body_end;
        }
    } else if bytes.starts_with(b"fLaC") && bytes.len() >= 8 {
        let mut pos = 4usize;
        while pos + 4 <= bytes.len() {
            let header = bytes[pos];
            let is_last = (header & 0x80) != 0;
            let block_type = header & 0x7f;
            let len =
                u32::from_be_bytes([0, bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]]) as usize;
            let start = pos + 4;
            let end = start.checked_add(len)?;
            if end > bytes.len() {
                break;
            }
            if block_type == 6 {
                let b = &bytes[start..end];
                if let Some(pic) = parse_flac_picture(b) {
                    return Some(pic);
                }
            }
            if is_last {
                break;
            }
            pos = end;
        }
    }
    None
}

fn syncsafe_u32(s: &[u8]) -> Option<u32> {
    if s.len() < 4 || s.iter().any(|&b| b & 0x80 != 0) {
        return None;
    }
    Some(((s[0] as u32) << 21) | ((s[1] as u32) << 14) | ((s[2] as u32) << 7) | (s[3] as u32))
}

fn parse_flac_picture(b: &[u8]) -> Option<Vec<u8>> {
    let mut o = 4usize; // picture type
    let mime_len = u32::from_be_bytes(b.get(o..o + 4)?.try_into().ok()?) as usize;
    o = o.checked_add(4)?.checked_add(mime_len)?;
    let desc_len = u32::from_be_bytes(b.get(o..o + 4)?.try_into().ok()?) as usize;
    o = o.checked_add(4)?.checked_add(desc_len)?;
    o = o.checked_add(16)?; // width, height, depth, colors
    let data_len = u32::from_be_bytes(b.get(o..o + 4)?.try_into().ok()?) as usize;
    o = o.checked_add(4)?;
    let pic = b.get(o..o.checked_add(data_len)?)?;
    if pic.len() > 128 && pic.len() <= 4 * 1024 * 1024 && is_image_magic(pic) {
        Some(pic.to_vec())
    } else {
        None
    }
}

pub fn is_image_magic(b: &[u8]) -> bool {
    (b.len() > 3 && b[0] == 0xff && b[1] == 0xd8)
        || (b.len() > 8 && &b[..4] == b"\x89PNG")
        || (b.len() > 12 && &b[..4] == b"RIFF" && &b[8..12] == b"WEBP")
        || (b.len() > 6 && &b[..3] == b"GIF")
}

/// Decodes first slice of a text file (UTF-8 / UTF-16 LE / UTF-16 BE), returning None for binary content.
pub fn extract_text_head(bytes: &[u8]) -> Option<String> {
    if bytes.is_empty() {
        return None;
    }
    let slice = &bytes[..bytes.len().min(4096)];
    let s = if slice.starts_with(&[0xff, 0xfe]) && slice.len() >= 4 {
        let u16s: Vec<u16> = slice[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&u16s)
    } else if slice.starts_with(&[0xfe, 0xff]) && slice.len() >= 4 {
        let u16s: Vec<u16> = slice[2..]
            .as_chunks::<2>()
            .0
            .iter()
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&u16s)
    } else {
        String::from_utf8_lossy(slice)
            .trim_start_matches('\u{feff}')
            .to_string()
    };
    let check: String = s.chars().take(400).collect();
    if check.trim().is_empty()
        || check
            .chars()
            .any(|c| matches!(c as u32, 0..=8 | 0x0e..=0x1f))
    {
        return None;
    }
    Some(s)
}

fn esc_xml(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '&' => out.push_str("&amp;"),
            '\'' => out.push_str("&apos;"),
            '"' => out.push_str("&quot;"),
            c if c.is_control() && c != ' ' => {}
            c => out.push(c),
        }
    }
    out
}

pub fn badge_color_for_ext(ext: &str) -> &'static str {
    match ext.trim_start_matches('.').to_ascii_lowercase().as_str() {
        "doc" | "docx" | "docm" | "dot" | "dotx" | "dotm" | "odt" | "ott" | "rtf" => "#2B579A",
        "xls" | "xlsx" | "xlsm" | "xlsb" | "xltx" | "xltm" | "ods" | "ots" | "csv" | "tsv" => {
            "#217346"
        }
        "ppt" | "pptx" | "pptm" | "pps" | "ppsx" | "ppsm" | "potx" | "potm" | "odp" | "otp" => {
            "#C43E1C"
        }
        "pdf" => "#D93025",
        "srt" | "vtt" | "ass" | "ssa" | "sub" | "sbv" => "#7C3AED",
        "odg" | "zip" | "tar" | "gz" | "7z" | "rar" => "#B45309",
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "bmp" | "svg" | "heic" => "#16A34A",
        "mp4" | "mkv" | "webm" | "avi" | "mov" | "m4v" => "#1B6EF3",
        "mp3" | "flac" | "ogg" | "opus" | "m4a" | "wav" | "aac" => "#0284C7",
        "md" | "txt" | "json" | "toml" | "yaml" | "yml" | "rs" | "js" | "py" => "#334155",
        _ => "#64748B",
    }
}

/// Renders a Teldra-style mini page SVG showing the actual first 14 lines of a text/code/subtitle file.
pub fn render_text_preview_svg(content: &str, ext: &str) -> Vec<u8> {
    let color = badge_color_for_ext(ext);
    let label = esc_xml(
        &ext.trim_start_matches('.')
            .to_ascii_uppercase()
            .chars()
            .take(4)
            .collect::<String>(),
    );
    let mut svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="160" height="104" viewBox="0 0 160 104">
<rect x="1" y="1" width="158" height="102" rx="6" fill="#FFFFFF" stroke="#DFE7F1" stroke-width="1"/>
<rect x="1" y="1" width="158" height="14" rx="5" fill="{color}"/>
<text x="8" y="11" font-family="DejaVu Sans,Arial,sans-serif" font-size="8" font-weight="700" fill="#FFFFFF">{label}</text>
<g font-family="DejaVu Sans Mono,Consolas,monospace" font-size="6.8" fill="#334155">"##
    );
    let normalized = content.replace('\r', "").replace('\t', "  ");
    for (i, raw_line) in normalized.lines().take(10).enumerate() {
        let line: String = if raw_line.chars().count() > 32 {
            let mut s: String = raw_line.chars().take(31).collect();
            s.push('…');
            s
        } else {
            raw_line.to_string()
        };
        let y = 26 + i * 8;
        svg.push_str(&format!(
            r##"<text x="8" y="{y}" xml:space="preserve">{}</text>"##,
            esc_xml(&line)
        ));
    }
    svg.push_str("</g></svg>");
    svg.into_bytes()
}

/// Renders a Teldra-style crisp document / video / audio card SVG badge.
pub fn render_doc_badge_svg(ext: &str) -> Vec<u8> {
    let clean = ext.trim_start_matches('.').to_ascii_lowercase();
    let color = badge_color_for_ext(&clean);
    let rot = esc_xml(&if clean.is_empty() {
        "FILE".to_string()
    } else {
        clean
            .to_ascii_uppercase()
            .chars()
            .take(5)
            .collect::<String>()
    });
    let is_video = matches!(
        clean.as_str(),
        "mp4" | "mkv" | "webm" | "avi" | "mov" | "m4v" | "mpg" | "mpeg"
    );
    let is_audio = matches!(
        clean.as_str(),
        "mp3" | "flac" | "ogg" | "opus" | "m4a" | "wav" | "aac"
    );
    let svg = if is_video {
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="160" height="104" viewBox="0 0 160 104">
<rect x="0" y="0" width="160" height="104" rx="6" fill="#0F172A"/>
<rect x="0" y="0" width="160" height="104" rx="6" fill="{color}" fill-opacity="0.16"/>
<circle cx="80" cy="48" r="22" fill="#FFFFFF" fill-opacity="0.18"/>
<polygon points="73,37 94,48 73,59" fill="#FFFFFF"/>
<rect x="10" y="76" width="44" height="18" rx="4" fill="{color}"/>
<text x="32" y="88.5" font-family="DejaVu Sans,Arial,sans-serif" font-size="9.5" font-weight="700" fill="#FFFFFF" text-anchor="middle">{rot}</text>
</svg>"##
        )
    } else if is_audio {
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="160" height="104" viewBox="0 0 160 104">
<rect x="0" y="0" width="160" height="104" rx="6" fill="#EFF6FF"/>
<circle cx="80" cy="48" r="28" fill="{color}" fill-opacity="0.16"/>
<circle cx="80" cy="48" r="18" fill="{color}" fill-opacity="0.28"/>
<path d="M77 36h13v16a5 5 0 1 1-2-4v-7h-9v14a5 5 0 1 1-2-4V36z" fill="{color}"/>
<rect x="10" y="76" width="46" height="18" rx="4" fill="{color}"/>
<text x="33" y="88.5" font-family="DejaVu Sans,Arial,sans-serif" font-size="9.5" font-weight="700" fill="#FFFFFF" text-anchor="middle">{rot}</text>
</svg>"##
        )
    } else {
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" width="160" height="104" viewBox="0 0 160 104">
<rect x="1" y="1" width="158" height="102" rx="6" fill="#F8FAFC" stroke="#E2E8F0" stroke-width="1"/>
<path d="M52 12h40l16 16v64a4 4 0 0 1-4 4H52a4 4 0 0 1-4-4V16a4 4 0 0 1 4-4z" fill="#FFFFFF" stroke="#CBD5E1" stroke-width="1"/>
<path d="M92 12v13a3 3 0 0 0 3 3h13z" fill="#CBD5E1"/>
<rect x="57" y="34" width="36" height="4" rx="2" fill="#CBD5E1"/>
<rect x="57" y="43" width="42" height="4" rx="2" fill="#E2E8F0"/>
<rect x="57" y="52" width="30" height="4" rx="2" fill="#E2E8F0"/>
<rect x="44" y="64" width="72" height="22" rx="5" fill="{color}"/>
<text x="80" y="78.5" font-family="DejaVu Sans,Arial,sans-serif" font-size="11" font-weight="700" fill="#FFFFFF" text-anchor="middle">{rot}</text>
</svg>"##
        )
    };
    svg.into_bytes()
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

/// Extracts plain text preview from Office `.docx`, `.xlsx`, or `.pptx` XML archives (pure Rust).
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
        let mut raw = Vec::new();
        {
            let mut z = zip::ZipWriter::new(Cursor::new(&mut raw));
            let opts = zip::write::SimpleFileOptions::default();
            z.start_file("word/document.xml", opts).unwrap();
            z.write_all(br#"<w:document><w:body><w:p><w:r><w:t>Hello TeleFiles</w:t></w:r></w:p></w:body></w:document>"#).unwrap();
            z.start_file("docProps/thumbnail.png", opts).unwrap();
            let img = image::RgbaImage::from_pixel(32, 32, image::Rgba([27, 110, 243, 255]));
            let mut thumb_png = Vec::new();
            img.write_to(&mut Cursor::new(&mut thumb_png), image::ImageFormat::Png)
                .unwrap();
            z.write_all(&thumb_png).unwrap();
            z.finish().unwrap();
        }
        let txt = extract_office_text(&raw, "docx", 500).unwrap();
        assert_eq!(txt, "Hello TeleFiles");
        let zip_thumb = extract_zip_thumbnail_from_bytes(&raw).unwrap();
        assert!(is_image_magic(&zip_thumb));

        let img = image::RgbaImage::from_pixel(64, 64, image::Rgba([37, 117, 252, 255]));
        let mut png_bytes = Vec::new();
        img.write_to(&mut Cursor::new(&mut png_bytes), image::ImageFormat::Png)
            .unwrap();
        let thumb = build_image_thumbnail(&png_bytes, 32).unwrap();
        assert!(!thumb.is_empty());
    }

    #[test]
    fn renders_text_and_badge_svgs_safely() {
        let svg = render_text_preview_svg("Hello <world> & \"friends\"\nline 2", "md");
        let s = String::from_utf8(svg).unwrap();
        assert!(s.contains("&lt;world&gt;"));
        assert!(s.contains("#334155"));

        let vid = String::from_utf8(render_doc_badge_svg("mp4")).unwrap();
        assert!(vid.contains("MP4"));
        assert!(vid.contains("polygon"));

        let pdf = String::from_utf8(render_doc_badge_svg("pdf")).unwrap();
        assert!(pdf.contains("#D93025"));
    }

    #[test]
    fn extracts_synthetic_exif_ifd1_thumbnail() {
        // Minimal JPEG SOI + APP1 Exif (LE TIFF) with IFD0 -> IFD1 pointing to fake JPEG thumbnail bytes
        let fake_thumb = [vec![0xffu8, 0xd8, 0xff, 0xe0], vec![0x11; 70]].concat();
        let mut tiff = Vec::new();
        tiff.extend_from_slice(b"II");
        tiff.extend_from_slice(&42u16.to_le_bytes());
        tiff.extend_from_slice(&8u32.to_le_bytes()); // ifd0 at 8
        // IFD0: 0 entries + next=14
        tiff.extend_from_slice(&0u16.to_le_bytes());
        tiff.extend_from_slice(&14u32.to_le_bytes()); // ifd1 at 14
        // IFD1: 2 entries (0x0201 offset, 0x0202 len) + next=0
        let thumb_off = (14 + 2 + 24 + 4) as u32;
        tiff.extend_from_slice(&2u16.to_le_bytes());
        tiff.extend_from_slice(&0x0201u16.to_le_bytes());
        tiff.extend_from_slice(&4u16.to_le_bytes());
        tiff.extend_from_slice(&1u32.to_le_bytes());
        tiff.extend_from_slice(&thumb_off.to_le_bytes());
        tiff.extend_from_slice(&0x0202u16.to_le_bytes());
        tiff.extend_from_slice(&4u16.to_le_bytes());
        tiff.extend_from_slice(&1u32.to_le_bytes());
        tiff.extend_from_slice(&(fake_thumb.len() as u32).to_le_bytes());
        tiff.extend_from_slice(&0u32.to_le_bytes());
        tiff.extend_from_slice(&fake_thumb);

        let app1_len = (2 + 6 + tiff.len()) as u16;
        let mut jpeg = vec![0xff, 0xd8, 0xff, 0xe1];
        jpeg.extend_from_slice(&app1_len.to_be_bytes());
        jpeg.extend_from_slice(b"Exif\0\0");
        jpeg.extend_from_slice(&tiff);
        jpeg.extend_from_slice(&[0xff, 0xd9]);

        let got = extract_exif_thumbnail(&jpeg).expect("should extract IFD1 thumb");
        assert_eq!(got, fake_thumb);
    }

    #[test]
    fn extracts_flac_picture_cover() {
        let img = image::RgbaImage::from_pixel(24, 24, image::Rgba([217, 88, 38, 255]));
        let mut png = Vec::new();
        img.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let mut pic_block = Vec::new();
        pic_block.extend_from_slice(&3u32.to_be_bytes()); // front cover
        let mime = b"image/png";
        pic_block.extend_from_slice(&(mime.len() as u32).to_be_bytes());
        pic_block.extend_from_slice(mime);
        pic_block.extend_from_slice(&0u32.to_be_bytes()); // desc
        pic_block.extend_from_slice(&[0u8; 16]); // w, h, depth, colors
        pic_block.extend_from_slice(&(png.len() as u32).to_be_bytes());
        pic_block.extend_from_slice(&png);

        let mut flac = b"fLaC".to_vec();
        let len = pic_block.len() as u32;
        flac.push(0x80 | 6); // last + PICTURE block
        flac.extend_from_slice(&len.to_be_bytes()[1..4]);
        flac.extend_from_slice(&pic_block);

        let got = extract_audio_cover(&flac).expect("should extract FLAC cover");
        assert_eq!(got, png);
    }
}
