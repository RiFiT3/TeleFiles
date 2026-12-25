use crate::error::{Result, TeleFilesError};
use regex::Regex;
use std::path::Path;
use std::sync::OnceLock;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtitleCue {
    pub start_ms: i64,
    pub end_ms: i64,
    pub text: String,
}

pub fn is_subtitle_file(name: &str) -> bool {
    let ext = Path::new(name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    matches!(
        ext.as_str(),
        "srt" | "vtt" | "ass" | "ssa" | "sub" | "sbv" | "idx"
    )
}

/// Detects binary VobSub MPEG-PS `.sub` files instead of text MicroDVD/SubViewer.
pub fn is_binary_vobsub(bytes: &[u8]) -> bool {
    if bytes.len() < 4 {
        return false;
    }
    if bytes.starts_with(&[0x00, 0x00, 0x01, 0xba]) {
        return true;
    }
    if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        return false;
    }
    let sample = &bytes[..bytes.len().min(512)];
    let zeros = sample.iter().filter(|b| **b == 0).count();
    zeros * 5 > sample.len()
}

/// Decodes subtitle bytes supporting UTF-8 BOM, UTF-16LE/BE, strict UTF-8, and Windows-1252 fallback.
pub fn decode_subtitle_bytes(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xef, 0xbb, 0xbf]) {
        return String::from_utf8_lossy(&bytes[3..]).into_owned();
    }
    if bytes.starts_with(&[0xff, 0xfe]) {
        let (cow, _, _) = encoding_rs::UTF_16LE.decode(&bytes[2..]);
        return cow.into_owned();
    }
    if bytes.starts_with(&[0xfe, 0xff]) {
        let (cow, _, _) = encoding_rs::UTF_16BE.decode(&bytes[2..]);
        return cow.into_owned();
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        s.to_string()
    } else {
        let (cow, _, _) = encoding_rs::WINDOWS_1252.decode(bytes);
        cow.into_owned()
    }
}

pub fn format_vtt_time(ms: i64) -> String {
    let clamped = ms.max(0);
    let h = clamped / 3_600_000;
    let m = (clamped % 3_600_000) / 60_000;
    let s = (clamped % 60_000) / 1_000;
    let rem = clamped % 1_000;
    format!("{h:02}:{m:02}:{s:02}.{rem:03}")
}

fn parse_hms_ms(raw: &str) -> Option<i64> {
    static RE_HMS: OnceLock<Regex> = OnceLock::new();
    static RE_MS: OnceLock<Regex> = OnceLock::new();
    let t = raw.trim();
    let re_hms =
        RE_HMS.get_or_init(|| Regex::new(r"^(\d{1,2}):(\d{2}):(\d{2})[.,:](\d{1,3})$").unwrap());
    if let Some(c) = re_hms.captures(t) {
        let h: i64 = c[1].parse().ok()?;
        let m: i64 = c[2].parse().ok()?;
        let s: i64 = c[3].parse().ok()?;
        let f = &c[4];
        let mut ms: i64 = f.parse().ok()?;
        if f.len() == 1 {
            ms *= 100;
        } else if f.len() == 2 {
            ms *= 10;
        }
        return Some((h * 3600 + m * 60 + s) * 1000 + ms);
    }
    let re_ms = RE_MS.get_or_init(|| Regex::new(r"^(\d{1,2}):(\d{2})[.,](\d{1,3})$").unwrap());
    if let Some(c) = re_ms.captures(t) {
        let m: i64 = c[1].parse().ok()?;
        let s: i64 = c[2].parse().ok()?;
        let f = &c[3];
        let mut ms: i64 = f.parse().ok()?;
        if f.len() == 1 {
            ms *= 100;
        } else if f.len() == 2 {
            ms *= 10;
        }
        return Some((m * 60 + s) * 1000 + ms);
    }
    None
}

fn strip_ass_tags(s: &str) -> String {
    static RE_TAG: OnceLock<Regex> = OnceLock::new();
    let re = RE_TAG.get_or_init(|| Regex::new(r"\{[^}]*\}").unwrap());
    re.replace_all(s, "")
        .replace("\\N", "\n")
        .replace("\\n", "\n")
        .replace("\\h", " ")
        .trim()
        .to_string()
}

pub fn parse_subtitles(bytes: &[u8], file_name: &str, offset_ms: i64) -> Result<Vec<SubtitleCue>> {
    let ext = Path::new(file_name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    if ext == "idx" || (ext == "sub" && is_binary_vobsub(bytes)) {
        return Err(TeleFilesError::Unsupported(
            "Binary VobSub (.idx/.sub) bitmap subtitles cannot be converted to text; open the video in VLC instead.".into(),
        ));
    }
    let txt = decode_subtitle_bytes(bytes)
        .replace("\r\n", "\n")
        .replace('\r', "\n");

    let raw_cues = match ext.as_str() {
        "ass" | "ssa" => parse_ass(&txt),
        "sub" => parse_microdvd(&txt, 23.976),
        "sbv" => parse_sbv(&txt),
        _ => parse_srt_vtt(&txt),
    };

    let cues = raw_cues
        .into_iter()
        .map(|c| SubtitleCue {
            start_ms: (c.start_ms + offset_ms).max(0),
            end_ms: (c.end_ms + offset_ms).max(0),
            text: c.text,
        })
        .filter(|c| c.end_ms > c.start_ms && !c.text.trim().is_empty())
        .collect();
    Ok(cues)
}

pub fn render_webvtt(cues: &[SubtitleCue]) -> String {
    let mut out = String::from("WEBVTT\n\n");
    for c in cues {
        out.push_str(&format!(
            "{} --> {}\n{}\n\n",
            format_vtt_time(c.start_ms),
            format_vtt_time(c.end_ms),
            c.text.trim()
        ));
    }
    out
}

fn parse_srt_vtt(txt: &str) -> Vec<SubtitleCue> {
    let mut cues = Vec::new();
    for block in txt.split("\n\n") {
        let lines: Vec<&str> = block.lines().map(str::trim_end).collect();
        let Some(ti) = lines.iter().position(|l| l.contains("-->")) else {
            continue;
        };
        let parts: Vec<&str> = lines[ti].split("-->").collect();
        if parts.len() < 2 {
            continue;
        }
        let end_tok = parts[1].split_whitespace().next().unwrap_or("");
        let (Some(start_ms), Some(end_ms)) = (parse_hms_ms(parts[0]), parse_hms_ms(end_tok)) else {
            continue;
        };
        let text = strip_ass_tags(&lines[ti + 1..].join("\n"));
        if !text.is_empty() {
            cues.push(SubtitleCue {
                start_ms,
                end_ms,
                text,
            });
        }
    }
    cues
}

fn parse_ass(txt: &str) -> Vec<SubtitleCue> {
    let mut in_events = false;
    let mut format: Vec<String> = Vec::new();
    let mut cues = Vec::new();
    for raw in txt.lines() {
        let line = raw.trim();
        if line.eq_ignore_ascii_case("[events]") {
            in_events = true;
            continue;
        }
        if line.starts_with('[') && line.ends_with(']') {
            in_events = false;
            continue;
        }
        if !in_events {
            continue;
        }
        if let Some(rest) = line
            .strip_prefix("Format:")
            .or_else(|| line.strip_prefix("format:"))
        {
            format = rest
                .split(',')
                .map(|s| s.trim().to_ascii_lowercase())
                .collect();
            continue;
        }
        if let Some(body) = line
            .strip_prefix("Dialogue:")
            .or_else(|| line.strip_prefix("dialogue:"))
        {
            let cols = if format.is_empty() {
                vec![
                    "layer", "start", "end", "style", "name", "marginl", "marginr", "marginv",
                    "effect", "text",
                ]
            } else {
                format.iter().map(String::as_str).collect()
            };
            let (Some(si), Some(ei), Some(ti)) = (
                cols.iter().position(|c| *c == "start"),
                cols.iter().position(|c| *c == "end"),
                cols.iter().position(|c| *c == "text"),
            ) else {
                continue;
            };
            let parts: Vec<&str> = body.trim().splitn(ti + 1, ',').collect();
            if parts.len() <= ti {
                continue;
            }
            if let (Some(start_ms), Some(end_ms)) =
                (parse_hms_ms(parts[si]), parse_hms_ms(parts[ei]))
            {
                let text = strip_ass_tags(parts[ti]);
                if !text.is_empty() {
                    cues.push(SubtitleCue {
                        start_ms,
                        end_ms,
                        text,
                    });
                }
            }
        }
    }
    cues
}

fn parse_microdvd(txt: &str, fps: f64) -> Vec<SubtitleCue> {
    static RE: OnceLock<Regex> = OnceLock::new();
    let re = RE.get_or_init(|| Regex::new(r"^\{(\d+)\}\{(\d+)\}(.+)$").unwrap());
    let mut cues = Vec::new();
    for line in txt.lines() {
        if let Some(c) = re.captures(line.trim()) {
            let f1: f64 = c[1].parse().unwrap_or(0.0);
            let f2: f64 = c[2].parse().unwrap_or(0.0);
            let text = strip_ass_tags(&c[3].replace('|', "\n"));
            cues.push(SubtitleCue {
                start_ms: (f1 / fps * 1000.0).round() as i64,
                end_ms: (f2 / fps * 1000.0).round() as i64,
                text,
            });
        }
    }
    cues
}

fn parse_sbv(txt: &str) -> Vec<SubtitleCue> {
    let mut cues = Vec::new();
    for block in txt.split("\n\n") {
        let mut lines = block.lines();
        let Some(header) = lines.next() else { continue };
        let Some((a, b)) = header.split_once(',') else {
            continue;
        };
        let (Some(start_ms), Some(end_ms)) = (parse_hms_ms(a), parse_hms_ms(b)) else {
            continue;
        };
        let text = lines.collect::<Vec<_>>().join("\n").trim().to_string();
        if !text.is_empty() {
            cues.push(SubtitleCue {
                start_ms,
                end_ms,
                text,
            });
        }
    }
    cues
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_srt_windows1252_and_ass_and_rejects_vobsub() {
        let srt_win1252 = b"1\r\n00:00:01,000 --> 00:00:03,500\r\nOl\xe1, a\xe7\xe3o!\r\n";
        let cues = parse_subtitles(srt_win1252, "movie.srt", 500).unwrap();
        assert_eq!(cues.len(), 1);
        assert_eq!(cues[0].text, "Olá, ação!");
        assert_eq!(cues[0].start_ms, 1500);
        let vtt = render_webvtt(&cues);
        assert!(vtt.starts_with("WEBVTT"));
        assert!(vtt.contains("00:00:01.500 --> 00:00:04.000"));

        let ass = "[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\nDialogue: 0,0:00:02.00,0:00:05.00,Default,,0,0,0,,{\\i1}Hello\\NWorld";
        let ass_cues = parse_subtitles(ass.as_bytes(), "ep.ass", 0).unwrap();
        assert_eq!(ass_cues[0].text, "Hello\nWorld");

        let vobsub = [0x00, 0x00, 0x01, 0xba, 0x44, 0x00];
        assert!(parse_subtitles(&vobsub, "dvd.sub", 0).is_err());
    }
}
