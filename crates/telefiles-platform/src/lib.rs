pub mod autostart;
pub mod cast;
pub mod media;
pub mod mount;
pub mod opener;
pub mod player;
pub mod preview;
pub mod thumbnails;
pub mod tools;

pub use autostart::{is_autostart_enabled, set_autostart_enabled};
pub use cast::{
    ActiveCastSession, CastCommand, CastDevice, CastKind, CastPlaybackState, discover_cast_devices,
    local_ip_for, start_cast_session,
};
pub use media::{
    CastCompatReport, MediaCapabilities, MediaProbe, SubtitleTrackInfo, convert_to_mp4,
    default_converted_dir, detect_capabilities, detect_capabilities_in, detect_h264_encoder,
    evaluate_cast_compat, extract_embedded_subtitle_vtt, extract_video_thumbnail, probe_media,
};
pub use mount::{
    ActiveMountInfo, ManagedMount, RcloneQueueEntry, cleanup_orphan_mounts, find_rclone,
    find_rclone_in, free_unix_mount_dir, free_windows_drive_letter, is_mounted,
    mount_driver_status, sanitize_volume_label, spawn_rclone_mount,
};
pub use opener::{open_in_vlc, open_in_vlc_url, open_path, open_url};
pub use player::{EmbeddedPlayer, PlayerShared, VideoFrame, compute_fit_even};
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
pub use tools::{download_official_rclone, find_tool, mount_driver_help_url, rclone_archive_name};
