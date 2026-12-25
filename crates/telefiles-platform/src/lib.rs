pub mod autostart;
pub mod media;
pub mod mount;
pub mod opener;
pub mod preview;

pub use autostart::{is_autostart_enabled, set_autostart_enabled};
pub use media::{
    MediaCapabilities, MediaProbe, detect_capabilities, extract_video_thumbnail, probe_media,
};
pub use mount::{
    ActiveMountInfo, ManagedMount, RcloneQueueEntry, cleanup_orphan_mounts, find_rclone,
    free_unix_mount_dir, mount_driver_status, sanitize_volume_label, spawn_rclone_mount,
};
pub use opener::{open_in_vlc, open_path, open_url};
pub use preview::{build_image_thumbnail, extract_office_text, load_text_preview};
