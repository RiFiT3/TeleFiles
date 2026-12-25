pub mod autostart;
pub mod media;
pub mod mount;
pub mod opener;
pub mod preview;
pub mod thumbnails;

pub use autostart::{is_autostart_enabled, set_autostart_enabled};
pub use media::{
    MediaCapabilities, MediaProbe, detect_capabilities, extract_video_thumbnail, probe_media,
};
pub use mount::{
    ActiveMountInfo, ManagedMount, RcloneQueueEntry, cleanup_orphan_mounts, find_rclone,
    free_unix_mount_dir, mount_driver_status, sanitize_volume_label, spawn_rclone_mount,
};
pub use opener::{open_in_vlc, open_path, open_url};
pub use preview::{
    FULL_IMAGE_PREVIEW_MAX_BYTES, MAX_PREVIEW_TEXT_BYTES, THUMB_MAX_DIM, build_image_thumbnail,
    ext_of, extract_audio_cover, extract_exif_thumbnail, extract_office_text, extract_text_head,
    extract_zip_thumbnail_from_bytes, extract_zip_thumbnail_from_file, is_audio_file,
    is_image_file, is_image_magic, is_office_zip, is_text_previewable, is_video_file,
    load_text_preview, render_doc_badge_svg, render_text_preview_svg,
};
pub use thumbnails::{
    ThumbnailFormat, ThumbnailPayload, extract_video_thumbnail_best,
    extract_video_thumbnail_from_url, fetch_remote_thumbnail, generate_thumbnail_from_local,
    load_cached_thumbnail, store_cached_thumbnail, thumb_cache_key, thumb_cache_path,
    touch_cached_thumbnail,
};
