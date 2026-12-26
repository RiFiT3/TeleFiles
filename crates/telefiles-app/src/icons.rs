use iced::widget::{image, svg};
use iced::{Color, Length};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};
use telefiles_platform::render_doc_badge_svg;

pub const APP_LOGO_PNG: &[u8] = include_bytes!("../../../assets/icons/telefiles-128.png");

static APP_LOGO_HANDLE: LazyLock<image::Handle> =
    LazyLock::new(|| image::Handle::from_bytes(APP_LOGO_PNG));

static PLAY_BADGE_HANDLE: LazyLock<svg::Handle> = LazyLock::new(|| {
    const PLAY_BADGE_SVG: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="38" height="38" viewBox="0 0 38 38"><circle cx="19" cy="19" r="17.5" fill="#0D1729" fill-opacity="0.72" stroke="#FFFFFF" stroke-opacity="0.80" stroke-width="1.5"/><polygon points="15,11 27,19 15,27" fill="#FFFFFF"/></svg>"##;
    svg::Handle::from_memory(PLAY_BADGE_SVG)
});

static DOC_BADGE_CACHE: LazyLock<Mutex<HashMap<String, svg::Handle>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

pub fn logo(size: f32) -> image::Image<image::Handle> {
    image(APP_LOGO_HANDLE.clone())
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
}

pub fn play_badge(size: f32) -> svg::Svg<'static> {
    svg(PLAY_BADGE_HANDLE.clone())
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
}

pub fn doc_badge(ext: &str, w: f32, h: f32) -> svg::Svg<'static> {
    let key = ext.trim().to_ascii_lowercase();
    let handle = {
        let mut cache = DOC_BADGE_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = cache.get(&key) {
            existing.clone()
        } else {
            // Keep badge cache bounded even across arbitrary user extensions.
            if cache.len() >= 128 {
                cache.clear();
            }
            let h = svg::Handle::from_memory(render_doc_badge_svg(ext));
            cache.insert(key, h.clone());
            h
        }
    };
    svg(handle)
        .width(Length::Fixed(w))
        .height(Length::Fixed(h))
        .content_fit(iced::ContentFit::Contain)
}

fn tinted_icon(
    handle: &'static LazyLock<svg::Handle>,
    size: f32,
    color: Color,
) -> svg::Svg<'static> {
    svg((**handle).clone())
        .width(Length::Fixed(size))
        .height(Length::Fixed(size))
        .style(move |_, _| svg::Style { color: Some(color) })
}

macro_rules! cached_icon {
    ($fn_name:ident, $static_name:ident, $markup:literal) => {
        static $static_name: LazyLock<svg::Handle> =
            LazyLock::new(|| svg::Handle::from_memory($markup));

        pub fn $fn_name(size: f32, color: Color) -> svg::Svg<'static> {
            tinted_icon(&$static_name, size, color)
        }
    };
}

cached_icon!(
    folder,
    FOLDER_SVG,
    br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><path d="M3 6a2 2 0 0 1 2-2h4.2l2 2H19a2 2 0 0 1 2 2v10a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V6z"/></svg>"#
);
cached_icon!(
    file,
    FILE_SVG,
    br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round"><path d="M6 3h8l4 4v14H6z"/><path d="M14 3v4h4"/></svg>"#
);
cached_icon!(
    image_icon,
    IMAGE_SVG,
    br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round"><rect x="3" y="4" width="18" height="16" rx="2"/><circle cx="8.5" cy="9.5" r="1.5" fill="currentColor"/><path d="M21 15l-5-5-8 8"/></svg>"#
);
cached_icon!(
    video_icon,
    VIDEO_SVG,
    br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round"><rect x="3" y="5" width="18" height="14" rx="2"/><path d="M10 9l5 3-5 3z" fill="currentColor"/></svg>"#
);
cached_icon!(
    audio_icon,
    AUDIO_SVG,
    br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M9 18V6l10-2v12"/><circle cx="7" cy="18" r="2"/><circle cx="17" cy="16" r="2"/></svg>"#
);
cached_icon!(
    archive_icon,
    ARCHIVE_SVG,
    br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><rect x="3" y="4" width="18" height="4" rx="1"/><path d="M5 8h14v11a2 2 0 0 1-2 2H7a2 2 0 0 1-2-2V8z"/><path d="M10 12h4"/></svg>"#
);
cached_icon!(
    drive_icon,
    DRIVE_SVG,
    br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round"><path d="M4 13l2-7h12l2 7"/><rect x="3" y="13" width="18" height="7" rx="2"/><circle cx="7" cy="16.5" r="1" fill="currentColor"/></svg>"#
);

static STAR_FILLED_SVG: LazyLock<svg::Handle> = LazyLock::new(|| {
    svg::Handle::from_memory(
        br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="currentColor"><path d="M12 2.8l2.8 5.7 6.3.9-4.5 4.4 1 6.2L12 17l-5.6 3 1-6.2L2.9 9.4l6.3-.9z"/></svg>"#,
    )
});
static STAR_OUTLINE_SVG: LazyLock<svg::Handle> = LazyLock::new(|| {
    svg::Handle::from_memory(
        br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round"><path d="M12 2.8l2.8 5.7 6.3.9-4.5 4.4 1 6.2L12 17l-5.6 3 1-6.2L2.9 9.4l6.3-.9z"/></svg>"#,
    )
});

pub fn star(size: f32, color: Color, filled: bool) -> svg::Svg<'static> {
    if filled {
        tinted_icon(&STAR_FILLED_SVG, size, color)
    } else {
        tinted_icon(&STAR_OUTLINE_SVG, size, color)
    }
}

cached_icon!(
    pin,
    PIN_SVG,
    br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M12 17v4"/><path d="M8 4h8l-1 6 3 3H6l3-3z"/></svg>"#
);
cached_icon!(
    trash,
    TRASH_SVG,
    br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M4 7h16"/><path d="M9 7V4h6v3"/><path d="M6 7l1 13h10l1-13"/></svg>"#
);
cached_icon!(
    lock,
    LOCK_SVG,
    br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2"><rect x="5" y="11" width="14" height="9" rx="2"/><path d="M8 11V8a4 4 0 0 1 8 0v3"/></svg>"#
);
cached_icon!(
    shield,
    SHIELD_SVG,
    br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round"><path d="M12 3l8 3v6c0 4.5-3.4 8-8 9-4.6-1-8-4.5-8-9V6z"/><path d="M9 12l2 2 4-4"/></svg>"#
);
cached_icon!(
    sync,
    SYNC_SVG,
    br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M4 12a8 8 0 0 1 13.7-5.6L20 9"/><path d="M20 4v5h-5"/><path d="M20 12a8 8 0 0 1-13.7 5.6L4 15"/><path d="M4 20v-5h5"/></svg>"#
);
cached_icon!(
    transfer,
    TRANSFER_SVG,
    br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M7 16V4m0 0L3 8m4-4l4 4"/><path d="M17 8v12m0 0l4-4m-4 4l-4-4"/></svg>"#
);
cached_icon!(
    settings,
    SETTINGS_SVG,
    br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><circle cx="12" cy="12" r="3"/><path d="M12 3v2m0 14v2M3 12h2m14 0h2m-3.6-6.4L16 7m-8 10l-1.4 1.4m0-12.8L8 7m8 10l1.4 1.4"/></svg>"#
);
cached_icon!(
    upload,
    UPLOAD_SVG,
    br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 15V4m0 0l-4 4m4-4l4 4"/><path d="M4 17v2a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-2"/></svg>"#
);
cached_icon!(
    download,
    DOWNLOAD_SVG,
    br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M12 4v11m0 0l-4-4m4 4l4-4"/><path d="M4 17v2a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2v-2"/></svg>"#
);
cached_icon!(
    refresh,
    REFRESH_SVG,
    br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round"><path d="M20 12a8 8 0 1 1-2.3-5.7"/><path d="M20 4v5h-5"/></svg>"#
);
cached_icon!(
    folder_plus,
    FOLDER_PLUS_SVG,
    br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round"><path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v8a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7z"/><path d="M12 10v6m-3-3h6"/></svg>"#
);
cached_icon!(
    cloud,
    CLOUD_SVG,
    br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linejoin="round"><path d="M7 18h10a4 4 0 0 0 .8-7.9A5.5 5.5 0 0 0 7.2 8.7 3.8 3.8 0 0 0 7 18z"/></svg>"#
);

pub fn category_icon(
    cat: telefiles_core::index::FileCategory,
    size: f32,
    p: crate::theme::Palette,
) -> svg::Svg<'static> {
    use telefiles_core::index::FileCategory;
    match cat {
        FileCategory::Folder => folder(size, p.accent),
        FileCategory::Image => image_icon(size, p.success),
        FileCategory::Video => video_icon(size, p.orange),
        FileCategory::Audio => audio_icon(size, p.accent),
        FileCategory::Document => file(size, p.text_muted),
        FileCategory::Archive => archive_icon(size, p.warning),
        FileCategory::Other => file(size, p.text_muted),
    }
}
