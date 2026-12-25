pub const FOLDER_MIME: &str = "application/vnd.google-apps.folder";
pub const SHORTCUT_MIME: &str = "application/vnd.google-apps.shortcut";

#[derive(Debug, Clone, Copy)]
pub struct GoogleDocType {
    pub mime: &'static str,
    pub ext: &'static str,
    pub label: &'static str,
    pub export_ext: Option<&'static str>,
    pub export_mime: Option<&'static str>,
}

pub const GOOGLE_DOC_TYPES: &[GoogleDocType] = &[
    GoogleDocType {
        mime: "application/vnd.google-apps.document",
        ext: ".gdoc",
        label: "Google Docs",
        export_ext: Some(".docx"),
        export_mime: Some(
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        ),
    },
    GoogleDocType {
        mime: "application/vnd.google-apps.spreadsheet",
        ext: ".gsheet",
        label: "Google Sheets",
        export_ext: Some(".xlsx"),
        export_mime: Some("application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"),
    },
    GoogleDocType {
        mime: "application/vnd.google-apps.presentation",
        ext: ".gslides",
        label: "Google Slides",
        export_ext: Some(".pptx"),
        export_mime: Some(
            "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        ),
    },
    GoogleDocType {
        mime: "application/vnd.google-apps.drawing",
        ext: ".gdraw",
        label: "Google Drawings",
        export_ext: Some(".png"),
        export_mime: Some("image/png"),
    },
    GoogleDocType {
        mime: "application/vnd.google-apps.form",
        ext: ".gform",
        label: "Google Forms",
        export_ext: None,
        export_mime: None,
    },
    GoogleDocType {
        mime: "application/vnd.google-apps.site",
        ext: ".gsite",
        label: "Google Sites",
        export_ext: None,
        export_mime: None,
    },
    GoogleDocType {
        mime: "application/vnd.google-apps.map",
        ext: ".gmap",
        label: "Google My Maps",
        export_ext: None,
        export_mime: None,
    },
    GoogleDocType {
        mime: "application/vnd.google-apps.script",
        ext: ".gscript",
        label: "Google Apps Script",
        export_ext: None,
        export_mime: None,
    },
    GoogleDocType {
        mime: "application/vnd.google-apps.jam",
        ext: ".gjam",
        label: "Google Jamboard",
        export_ext: None,
        export_mime: None,
    },
    GoogleDocType {
        mime: "application/vnd.google-apps.table",
        ext: ".gtable",
        label: "Google Tables",
        export_ext: None,
        export_mime: None,
    },
];

pub const GENERIC_GOOGLE_DOC: GoogleDocType = GoogleDocType {
    mime: "application/vnd.google-apps.unknown",
    ext: ".glink",
    label: "Google Drive Link",
    export_ext: Some(".pdf"),
    export_mime: Some("application/pdf"),
};

pub fn is_google_native_doc(mime: &str) -> bool {
    mime.starts_with("application/vnd.google-apps.") && mime != FOLDER_MIME && mime != SHORTCUT_MIME
}

pub fn lookup_google_doc(mime: &str) -> GoogleDocType {
    GOOGLE_DOC_TYPES
        .iter()
        .copied()
        .find(|t| t.mime == mime)
        .unwrap_or(GENERIC_GOOGLE_DOC)
}

pub fn doc_url(web_view_link: Option<&str>, gd_id: &str, email: &str) -> String {
    let base = match web_view_link {
        Some(link) if !link.trim().is_empty() => link.trim().to_string(),
        _ if !gd_id.is_empty() => format!("https://drive.google.com/open?id={gd_id}"),
        _ => "https://drive.google.com/".to_string(),
    };
    if email.is_empty() || base.contains("authuser=") {
        base
    } else {
        let sep = if base.contains('?') { '&' } else { '?' };
        let enc: String = url::form_urlencoded::byte_serialize(email.as_bytes()).collect();
        format!("{base}{sep}authuser={enc}")
    }
}

/// JSON content stored inside a `.gdoc` / `.gsheet` shortcut file.
pub fn shortcut_payload(gd_id: &str, email: &str, web_view_link: Option<&str>) -> String {
    serde_json::json!({
        "doc_id": gd_id,
        "email": email,
        "url": doc_url(web_view_link, gd_id, email),
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_google_docs_and_builds_url() {
        assert!(is_google_native_doc(
            "application/vnd.google-apps.spreadsheet"
        ));
        assert!(!is_google_native_doc(FOLDER_MIME));
        let u = doc_url(
            Some("https://docs.google.com/document/d/abc/edit"),
            "abc",
            "user@example.com",
        );
        assert!(u.contains("authuser=user%40example.com"));
        assert_eq!(
            lookup_google_doc("application/vnd.google-apps.presentation").ext,
            ".gslides"
        );
    }
}
