mod icons;
mod messages;
mod state;
mod theme;
mod ui;

use iced::widget::{button, column, container, row, space, stack, text};
use iced::{Alignment, Element, Length, Size, Subscription, Task, Theme};
use messages::{ActiveSection, Message, ModalState, SyncPreviewState};
use state::TeleFilesState;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};
use telefiles_core::cache::{
    cache_stats, clean_temp_orphans, clear_read_cache, clear_thumbnails, discard_pending_uploads,
    list_pending_rclone_uploads,
};
use telefiles_core::config::{AppConfig, AppPaths, ThemePreference};
use telefiles_core::crypto::{
    KeyScope, PendingKeyRequest, RECOVERY_CODE_LEN, encode_key_backup, format_code, generate_code,
    generate_key, key_id, open_key_backup_with_variants,
};
use telefiles_core::index::{
    IndexNode, IndexStore, NodeKind, join_path, normalize_path, parent_of, validate_entry_name,
};
use telefiles_core::instance::InstanceLock;
use telefiles_core::migration::{migrate_from_teldra_readonly, rollback_backup};
use telefiles_core::proxy::parse_proxy_link;
use telefiles_core::subtitles::{is_subtitle_file, parse_subtitles, render_webvtt};
use telefiles_core::sync::{
    SyncPairConfig, compute_sync_plan, scan_local_folder, scan_remote_folder,
};
use telefiles_core::transfers::{
    ConflictStrategy, TransferDirection, TransferItem, TransferState, unique_copy_name,
};
use telefiles_platform::{
    cleanup_orphan_mounts, convert_to_mp4, default_converted_dir, detect_capabilities_in,
    discover_cast_devices, download_official_rclone, evaluate_cast_compat, find_rclone_in,
    free_unix_mount_dir, free_windows_drive_letter, local_ip_for, mount_driver_help_url,
    mount_driver_status, open_in_vlc, open_in_vlc_url, open_url, probe_media,
    set_autostart_enabled, spawn_rclone_mount, start_cast_session,
};
use telefiles_providers::{
    StorageProvider, StreamServer, StreamSource, TelegramDriveProvider, probe_proxy,
    rclone_reveal_token,
};
use tokio::sync::watch;

fn main() -> iced::Result {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .without_time()
        .init();

    let boot_start = Instant::now();
    let paths = match AppPaths::resolve() {
        Ok(p) => p,
        Err(e) => {
            eprintln!("TeleFiles startup error: {e}");
            std::process::exit(1);
        }
    };
    let _ = paths.ensure_dirs();

    // Prevent duplicate instances sharing the same Telegram session or mount points.
    let _lock = match InstanceLock::acquire(&paths.data_dir) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("TeleFiles: {e}");
            std::process::exit(1);
        }
    };

    // Clean orphan temp files on startup (never touches pending uploads or offline files).
    let _ = clean_temp_orphans(&paths.temp_dir, Duration::from_secs(0));

    let (config, load_err) = match AppConfig::load(&paths.data_dir) {
        Ok(c) => (c, None),
        Err(e) => (AppConfig::default(), Some(e.to_string())),
    };
    let win_w = config.window_width;
    let win_h = config.window_height;
    let win_pos = match (config.window_x, config.window_y) {
        (Some(x), Some(y)) => iced::window::Position::Specific(iced::Point::new(x, y)),
        _ => iced::window::Position::Default,
    };
    let win_maximized = config.window_maximized;
    let bench_boot = std::env::args().any(|a| a == "--bench-boot");

    let app_icon = load_window_icon();

    iced::application(
        move || {
            let mut st = TeleFilesState::bootstrap(paths.clone(), config.clone());
            if let Some(ref err) = load_err {
                st.set_error(err.clone());
            }
            if bench_boot {
                let ms = boot_start.elapsed().as_secs_f64() * 1000.0;
                eprintln!("TELEFILES_FIRST_STATE_MS={ms:.2}");
            }
            let init_task = Task::perform(
                {
                    let data_dir = st.paths.data_dir.clone();
                    let dd_caps = data_dir.clone();
                    let vlc = st.config.external_vlc_path.clone();
                    async move {
                        let caps = tokio::task::spawn_blocking(move || {
                            detect_capabilities_in(&vlc, Some(&dd_caps))
                        })
                        .await
                        .unwrap_or(
                            telefiles_platform::MediaCapabilities {
                                ffmpeg: None,
                                ffprobe: None,
                                vlc: None,
                            },
                        );
                        let _ =
                            tokio::task::spawn_blocking(move || cleanup_orphan_mounts(&data_dir))
                                .await;
                        caps
                    }
                },
                Message::CapabilitiesLoaded,
            );
            (st, init_task)
        },
        update,
        view,
    )
    .title("TeleFiles")
    .theme(theme_of)
    .subscription(subscription)
    .window(iced::window::Settings {
        size: Size::new(win_w, win_h),
        position: win_pos,
        maximized: win_maximized,
        min_size: Some(Size::new(560.0, 420.0)),
        icon: app_icon,
        ..Default::default()
    })
    .run()
}

fn load_window_icon() -> Option<iced::window::Icon> {
    let png = include_bytes!("../../../assets/icons/telefiles-64.png");
    let img = image::load_from_memory(png).ok()?.into_rgba8();
    let (w, h) = img.dimensions();
    iced::window::icon::from_rgba(img.into_raw(), w, h).ok()
}

fn theme_of(state: &TeleFilesState) -> Theme {
    state.palette().iced_theme()
}

fn subscription(state: &TeleFilesState) -> Subscription<Message> {
    let mut subs = vec![iced::event::listen().map(Message::WindowEvent)];
    if state.active_transfer_count() > 0
        || state.is_converting()
        || state.cast_session.is_some()
        || state.window_dirty_since.is_some()
    {
        subs.push(iced::time::every(Duration::from_millis(300)).map(|_| Message::PeriodicTick));
    }
    if state.player.is_some() {
        subs.push(iced::time::every(Duration::from_millis(42)).map(|_| Message::PlayerTick));
    }
    Subscription::batch(subs)
}

fn active_provider(state: &TeleFilesState, drive_id: &str) -> Option<Arc<dyn StorageProvider>> {
    if drive_id == "gdrive" {
        Some(state.gdrive.clone())
    } else {
        state
            .tg_providers
            .get(drive_id)
            .map(|p| p.clone() as Arc<dyn StorageProvider>)
    }
}

fn reset_browser_scroll(state: &mut TeleFilesState) -> Task<Message> {
    state.browser_scroll_y = 0.0;
    iced::widget::operation::scroll_to(
        "browser-scroll",
        iced::widget::scrollable::AbsoluteOffset { x: 0.0, y: 0.0 },
    )
}

/// Schedules up to `MAX_CONCURRENT_THUMBS` visible file thumbnails at low priority.
/// Never blocks the UI thread: checks disk cache -> local offline copy -> Drive thumbnailLink
/// -> partial byte-range read (EXIF / ID3 / FLAC / Office / text SVG).
fn schedule_visible_thumbnails(state: &mut TeleFilesState) -> Task<Message> {
    use state::{MAX_CONCURRENT_THUMBS, TeleFilesState as S};
    use telefiles_platform::{
        FULL_IMAGE_PREVIEW_MAX_BYTES, THUMB_MAX_DIM, ThumbnailFormat, build_image_thumbnail,
        ext_of, extract_audio_cover, extract_exif_thumbnail, extract_text_head,
        extract_zip_thumbnail_from_bytes, fetch_remote_thumbnail, generate_thumbnail_from_local,
        is_audio_file, is_image_file, is_office_zip, is_text_previewable, load_cached_thumbnail,
        render_text_preview_svg, store_cached_thumbnail,
    };

    if state.thumb_inflight.len() >= MAX_CONCURRENT_THUMBS {
        return Task::none();
    }
    let slots = MAX_CONCURRENT_THUMBS - state.thumb_inflight.len();
    let cooldown = Duration::from_secs(600);
    let now = Instant::now();
    let generation = state.thumb_generation;
    let thumbs_dir = state.paths.data_dir.join("thumbnails");
    let offline_dir = state.paths.offline_dir.clone();
    let max_mb = state.config.cache.thumbnails_max_mb;

    let candidates: Vec<IndexNode> = state
        .visible_nodes()
        .into_iter()
        .filter(|n| n.kind == NodeKind::File)
        .filter(|n| {
            let k = S::thumb_key_for(n);
            if state.thumb_handles.contains_key(&k) || state.thumb_inflight.contains(&k) {
                return false;
            }
            if let Some(failed_at) = state.thumb_failed.get(&k)
                && now.duration_since(*failed_at) < cooldown
            {
                return false;
            }
            true
        })
        .take(slots)
        .collect();

    if candidates.is_empty() {
        return Task::none();
    }

    let mut tasks = Vec::with_capacity(candidates.len());
    for node in candidates {
        let key = S::thumb_key_for(&node);
        state.thumb_inflight.insert(key.clone());
        let local_copy = state.offline.valid_local_copy(
            &offline_dir,
            &node.drive_id,
            &node.path,
            &node.etag(),
            node.size,
        );
        let provider = active_provider(state, &node.drive_id);
        let gd_token = if node.drive_id == "gdrive" {
            state.gdrive.access_token_snapshot()
        } else {
            None
        };
        let thumbs_dir_c = thumbs_dir.clone();
        let key_c = key.clone();
        tasks.push(Task::perform(
            async move {
                // 1. Persistent disk cache hit (Teldra-compatible `m<sha1>.img`).
                let disk = {
                    let td = thumbs_dir_c.clone();
                    let k = key_c.clone();
                    tokio::task::spawn_blocking(move || load_cached_thumbnail(&td, &k))
                        .await
                        .ok()
                        .flatten()
                };
                if let Some(hit) = disk {
                    return (hit.format == ThumbnailFormat::Svg, Some(hit.bytes));
                }

                // 2. Local offline copy (photos, video frames via ffmpeg, album covers, Office, text).
                if let Some(local_path) = local_copy {
                    let td = thumbs_dir_c.clone();
                    let k = key_c.clone();
                    let name = node.name.clone();
                    let local_res = tokio::task::spawn_blocking(move || {
                        generate_thumbnail_from_local(&local_path, &name, &td, &k, max_mb)
                    })
                    .await
                    .ok()
                    .flatten();
                    if let Some(hit) = local_res {
                        return (hit.format == ThumbnailFormat::Svg, Some(hit.bytes));
                    }
                }

                // 3. Google Drive `thumbnailLink` (fast HTTPS fetch).
                if let Some(ref url) = node.thumb_url
                    && let Some(hit) = fetch_remote_thumbnail(
                        url,
                        gd_token.as_deref(),
                        &thumbs_dir_c,
                        &key_c,
                        max_mb,
                    )
                    .await
                {
                    return (hit.format == ThumbnailFormat::Svg, Some(hit.bytes));
                }

                // 4. Connected provider partial byte-range read (EXIF / ID3 / FLAC / Office / text).
                let Some(prov) = provider else {
                    return (false, None);
                };
                let status = prov.status();
                if status.state != telefiles_providers::ProviderState::Connected {
                    return (false, None);
                }
                let ext = ext_of(&node.name);
                if is_image_file(&node.name) {
                    if matches!(ext.as_str(), "jpg" | "jpeg")
                        && node.size > 256 * 1024
                        && let Ok(head) = prov.download_range(&node, 0, 131_071).await
                        && let Some(exif) = extract_exif_thumbnail(&head)
                        && exif.len() > 1024
                    {
                        store_cached_thumbnail(&thumbs_dir_c, &key_c, &exif, max_mb);
                        return (false, Some(exif));
                    }
                    if node.size > 0
                        && node.size <= FULL_IMAGE_PREVIEW_MAX_BYTES
                        && let Ok(raw) = prov.download_range(&node, 0, node.size - 1).await
                        && let Ok(thumb) = build_image_thumbnail(&raw, THUMB_MAX_DIM)
                    {
                        store_cached_thumbnail(&thumbs_dir_c, &key_c, &thumb, max_mb);
                        return (false, Some(thumb));
                    }
                } else if is_audio_file(&node.name) && node.size > 0 {
                    let end = (node.size - 1).min(524_287);
                    if let Ok(head) = prov.download_range(&node, 0, end).await
                        && let Some(cover) = extract_audio_cover(&head)
                        && let Ok(thumb) = build_image_thumbnail(&cover, THUMB_MAX_DIM)
                    {
                        store_cached_thumbnail(&thumbs_dir_c, &key_c, &thumb, max_mb);
                        return (false, Some(thumb));
                    }
                } else if is_text_previewable(&node.name) && node.size > 0 {
                    let end = (node.size - 1).min(4095);
                    if let Ok(head) = prov.download_range(&node, 0, end).await
                        && let Some(txt) = extract_text_head(&head)
                    {
                        let svg = render_text_preview_svg(&txt, &ext);
                        return (true, Some(svg));
                    }
                } else if is_office_zip(&node.name)
                    && node.size > 0
                    && node.size <= 8 * 1024 * 1024
                    && let Ok(raw) = prov.download_range(&node, 0, node.size - 1).await
                    && let Some(raw_thumb) = extract_zip_thumbnail_from_bytes(&raw)
                {
                    let final_bytes =
                        build_image_thumbnail(&raw_thumb, THUMB_MAX_DIM).unwrap_or(raw_thumb);
                    store_cached_thumbnail(&thumbs_dir_c, &key_c, &final_bytes, max_mb);
                    return (false, Some(final_bytes));
                }

                (false, None)
            },
            move |(is_svg, bytes)| Message::ThumbnailReady {
                generation,
                key: key.clone(),
                is_svg,
                bytes,
            },
        ));
    }

    Task::batch(tasks)
}

fn load_inspector_snippet(state: &TeleFilesState, node: &IndexNode) -> Task<Message> {
    use telefiles_platform::{
        ext_of, extract_office_text, extract_text_head, is_office_zip, is_text_previewable,
    };
    if node.kind == NodeKind::Dir
        || (!is_text_previewable(&node.name) && !is_office_zip(&node.name))
    {
        return Task::none();
    }
    let path = node.path.clone();
    let name = node.name.clone();
    let local_copy = state.offline.valid_local_copy(
        &state.paths.offline_dir,
        &node.drive_id,
        &node.path,
        &node.etag(),
        node.size,
    );
    let provider = active_provider(state, &node.drive_id);
    let node_c = node.clone();
    Task::perform(
        async move {
            let ext = ext_of(&name);
            let bytes = if let Some(lp) = local_copy {
                tokio::task::spawn_blocking(move || std::fs::read(lp).ok())
                    .await
                    .ok()
                    .flatten()
            } else if let Some(prov) = provider
                && prov.status().state == telefiles_providers::ProviderState::Connected
                && node_c.size > 0
                && node_c.size <= 4 * 1024 * 1024
            {
                let end = if is_office_zip(&name) {
                    node_c.size - 1
                } else {
                    (node_c.size - 1).min(4095)
                };
                prov.download_range(&node_c, 0, end).await.ok()
            } else {
                None
            };
            bytes.and_then(|b| {
                if is_office_zip(&name) {
                    extract_office_text(&b, &ext, 400).ok()
                } else {
                    extract_text_head(&b)
                }
            })
        },
        move |text| Message::InspectorTextReady {
            path: path.clone(),
            text,
        },
    )
}

fn find_sidecar_subtitle(state: &TeleFilesState, node: &IndexNode) -> Option<(IndexNode, PathBuf)> {
    let stem = node
        .name
        .rsplit_once('.')
        .map(|(s, _)| s)
        .unwrap_or(&node.name)
        .to_ascii_lowercase();
    let dir = parent_of(&node.path);
    let idx = state.indices.get(&node.drive_id)?;
    for cand in idx.list(&dir) {
        if cand.kind != NodeKind::File || !is_subtitle_file(&cand.name) {
            continue;
        }
        let cstem = cand
            .name
            .rsplit_once('.')
            .map(|(s, _)| s)
            .unwrap_or(&cand.name)
            .to_ascii_lowercase();
        if (cstem == stem || cstem.starts_with(&format!("{stem}.")))
            && let Some(lp) = state.offline.valid_local_copy(
                &state.paths.offline_dir,
                &cand.drive_id,
                &cand.path,
                &cand.etag(),
                cand.size,
            )
        {
            return Some((cand.clone(), lp));
        }
    }
    None
}

fn open_media_preview(state: &mut TeleFilesState, node: IndexNode) -> Task<Message> {
    use telefiles_platform::{
        ext_of, extract_office_text, is_audio_file, is_office_zip, is_text_previewable,
        is_video_file, load_text_preview,
    };
    state.stop_player();
    let editable = is_text_previewable(&node.name);
    let office = is_office_zip(&node.name);
    let is_video = is_video_file(&node.name);
    let is_audio = is_audio_file(&node.name);
    let thumb_task = schedule_visible_thumbnails(state);

    if (is_video || is_audio) && state.capabilities.ffmpeg.is_some() {
        let path = node.path.clone();
        let local_copy = state.offline.valid_local_copy(
            &state.paths.offline_dir,
            &node.drive_id,
            &node.path,
            &node.etag(),
            node.size,
        );
        let sidecar = find_sidecar_subtitle(state, &node);
        let existing_loopback = state.loopback_stream.clone();
        let provider = active_provider(state, &node.drive_id);

        state.modal = ModalState::MediaPreview {
            node: node.clone(),
            text_content: None,
            editable: false,
            dirty: false,
            loading: true,
            error: None,
        };
        let stream_task = Task::perform(
            async move {
                let (sub_cues, sub_label) = match sidecar {
                    Some((snode, spath)) => {
                        let bytes = tokio::fs::read(&spath).await.ok();
                        let cues = bytes
                            .and_then(|b| parse_subtitles(&b, &snode.name, 0).ok())
                            .unwrap_or_default();
                        (cues, snode.name)
                    }
                    None => (Vec::new(), String::new()),
                };

                if let Some(lp) = local_copy {
                    let compat_hint = if is_video {
                        let fname = node.name.clone();
                        let fsize = node.size;
                        let lp_p = lp.clone();
                        tokio::task::spawn_blocking(move || {
                            probe_media(&lp_p)
                                .ok()
                                .map(|pr| evaluate_cast_compat(&pr, &fname, fsize))
                        })
                        .await
                        .ok()
                        .flatten()
                    } else {
                        None
                    };
                    return Ok(crate::messages::PlayerStreamInfo {
                        source: lp.to_string_lossy().into_owned(),
                        stream_token: None,
                        loopback: existing_loopback,
                        is_audio,
                        sub_cues,
                        sub_label,
                        compat_hint,
                    });
                }

                let Some(prov) = provider else {
                    return Err("Download the file, mark it Offline, or connect this drive to stream inside TeleFiles.".into());
                };
                if prov.status().state != telefiles_providers::ProviderState::Connected {
                    return Err(
                        "Connect this drive (or mark Offline) to stream inside TeleFiles.".into(),
                    );
                }
                let srv = match existing_loopback {
                    Some(s) => s,
                    None => Arc::new(
                        StreamServer::start_loopback()
                            .await
                            .map_err(|e| e.to_string())?,
                    ),
                };
                let (tok, url, _) = srv.register(
                    StreamSource::ProviderRange {
                        provider: prov,
                        node,
                    },
                    None,
                );
                Ok(crate::messages::PlayerStreamInfo {
                    source: url,
                    stream_token: Some(tok),
                    loopback: Some(srv),
                    is_audio,
                    sub_cues,
                    sub_label,
                    compat_hint: None,
                })
            },
            move |result| Message::PlayerStreamReady {
                path: path.clone(),
                result,
            },
        );
        return Task::batch([thumb_task, stream_task]);
    }

    if !editable && !office {
        state.modal = ModalState::MediaPreview {
            node,
            text_content: None,
            editable: false,
            dirty: false,
            loading: false,
            error: None,
        };
        return thumb_task;
    }

    state.modal = ModalState::MediaPreview {
        node: node.clone(),
        text_content: None,
        editable,
        dirty: false,
        loading: true,
        error: None,
    };
    let path = node.path.clone();
    let local_copy = state.offline.valid_local_copy(
        &state.paths.offline_dir,
        &node.drive_id,
        &node.path,
        &node.etag(),
        node.size,
    );
    let provider = active_provider(state, &node.drive_id);
    let load_task = Task::perform(
        async move {
            let ext = ext_of(&node.name);
            let res: Result<Option<String>, String> = if let Some(lp) = local_copy {
                tokio::task::spawn_blocking(move || {
                    if office {
                        let raw = std::fs::read(&lp).map_err(|e| e.to_string())?;
                        extract_office_text(&raw, &ext, 40_000)
                            .map(Some)
                            .map_err(|e| e.to_string())
                    } else {
                        load_text_preview(&lp, 128 * 1024)
                            .map(|(t, _)| Some(t))
                            .map_err(|e| e.to_string())
                    }
                })
                .await
                .unwrap_or_else(|e| Err(e.to_string()))
            } else if let Some(prov) = provider
                && prov.status().state == telefiles_providers::ProviderState::Connected
                && node.size > 0
                && node.size <= 8 * 1024 * 1024
            {
                let end = if office {
                    node.size - 1
                } else {
                    (node.size - 1).min(128 * 1024 - 1)
                };
                match prov.download_range(&node, 0, end).await {
                    Ok(raw) => {
                        if office {
                            extract_office_text(&raw, &ext, 40_000)
                                .map(Some)
                                .map_err(|e| e.to_string())
                        } else {
                            Ok(Some(String::from_utf8_lossy(&raw).into_owned()))
                        }
                    }
                    Err(e) => Err(e.to_string()),
                }
            } else {
                Err("Connect this drive or mark the file for offline availability to open its full text.".into())
            };
            res
        },
        move |text| Message::PreviewLoaded {
            path: path.clone(),
            text,
            editable,
        },
    );
    Task::batch([thumb_task, load_task])
}

fn update(state: &mut TeleFilesState, message: Message) -> Task<Message> {
    match message {
        Message::WindowEvent(ev) => {
            if let iced::Event::Keyboard(iced::keyboard::Event::KeyPressed {
                key: iced::keyboard::Key::Named(iced::keyboard::key::Named::Escape),
                ..
            }) = ev
                && !matches!(state.modal, ModalState::None)
            {
                return update(state, Message::ModalClose);
            }
            if let iced::Event::Window(we) = ev {
                match we {
                    iced::window::Event::FileHovered(_) => state.dragging_files = true,
                    iced::window::Event::FilesHoveredLeft => state.dragging_files = false,
                    iced::window::Event::FileDropped(path) => {
                        state.dragging_files = false;
                        return update(state, Message::FilesDropped(vec![path]));
                    }
                    iced::window::Event::Resized(size) => {
                        state.window_live_width = size.width;
                        state.window_live_height = size.height;
                        if size.width >= 560.0 && size.height >= 420.0 && !state.window_is_maximized
                        {
                            state.config.window_width = size.width;
                            state.config.window_height = size.height;
                            state.window_dirty_since = Some(Instant::now());
                        }
                        return iced::window::latest().and_then(|id| {
                            iced::window::is_maximized(id).map(Message::WindowMaximizedChanged)
                        });
                    }
                    iced::window::Event::Moved(pos) => {
                        let sane = pos.x.is_finite()
                            && pos.y.is_finite()
                            && pos.x > -4000.0
                            && pos.y > -4000.0
                            && pos.x < 8192.0
                            && pos.y < 8192.0;
                        if sane && !state.window_is_maximized {
                            state.config.window_x = Some(pos.x);
                            state.config.window_y = Some(pos.y);
                            state.window_dirty_since = Some(Instant::now());
                        }
                    }
                    iced::window::Event::CloseRequested => {
                        // Gracefully stop player, cast, conversions, OAuth listener, mounts, and Telegram.
                        state.stop_player();
                        state.stop_cast();
                        if let Some(cancel) = state.convert_cancel.take() {
                            cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                        }
                        if let Some(tx) = state.gd_oauth_cancel.take() {
                            let _ = tx.send(true);
                        }
                        state.loopback_stream = None;
                        let keys: Vec<String> = state.active_mounts.keys().cloned().collect();
                        for k in keys {
                            if let Some(m) = state.active_mounts.remove(&k) {
                                m.unmount();
                            }
                        }
                        let wkeys: Vec<String> = state.active_webdavs.keys().cloned().collect();
                        for k in wkeys {
                            if let Some(w) = state.active_webdavs.remove(&k) {
                                w.stop();
                            }
                        }
                        state.tg_manager.shutdown();
                        state.persist_queue();
                        let _ = state.history.save(&state.paths.data_dir);
                        let _ = state.offline.save(&state.paths.data_dir);
                        if state.window_is_maximized {
                            state.config.window_width = state.window_last_normal_size.0;
                            state.config.window_height = state.window_last_normal_size.1;
                            if let Some((nx, ny)) = state.window_last_normal_pos {
                                state.config.window_x = Some(nx);
                                state.config.window_y = Some(ny);
                            }
                        }
                        state.window_dirty_since = None;
                        let _ = state.config.save(&state.paths.data_dir);
                    }
                    _ => {}
                }
            }
            Task::none()
        }
        Message::WindowMaximizedChanged(max) => {
            if max && !state.window_is_maximized {
                state.config.window_width = state.window_last_normal_size.0;
                state.config.window_height = state.window_last_normal_size.1;
                if let Some((nx, ny)) = state.window_last_normal_pos {
                    state.config.window_x = Some(nx);
                    state.config.window_y = Some(ny);
                }
            } else if !max && state.window_live_width >= 560.0 && state.window_live_height >= 420.0
            {
                state.window_last_normal_size = (state.window_live_width, state.window_live_height);
                state.window_last_normal_pos = state.config.window_x.zip(state.config.window_y);
            }
            state.window_is_maximized = max;
            state.config.window_maximized = max;
            state.window_dirty_since = Some(Instant::now());
            Task::none()
        }
        Message::DismissBanner => {
            state.banner = None;
            Task::none()
        }
        Message::PeriodicTick => {
            if let Ok(map) = state.live_progress.lock() {
                for item in &mut state.transfers {
                    if let Some(&(done, total)) = map.get(&item.id) {
                        item.bytes_done = done;
                        if total > 0 {
                            item.bytes_total = total;
                        }
                    }
                }
            }
            if let Some(ref sess) = state.cast_session {
                state.cast_status = Some(sess.snapshot());
            }
            if let Some(since) = state.window_dirty_since
                && since.elapsed() >= Duration::from_millis(600)
            {
                state.window_dirty_since = None;
                let _ = state.config.save(&state.paths.data_dir);
            }
            Task::none()
        }
        Message::CapabilitiesLoaded(caps) => {
            state.capabilities = caps;
            state.rclone_found = find_rclone_in(Some(&state.paths.data_dir));
            state.mount_driver_error = mount_driver_status().err();
            state.pending_rclone = list_pending_rclone_uploads(&state.paths.data_dir);
            schedule_visible_thumbnails(state)
        }
        Message::ThumbnailReady {
            generation,
            key,
            is_svg,
            bytes,
        } => {
            state.thumb_inflight.remove(&key);
            if generation != state.thumb_generation {
                return schedule_visible_thumbnails(state);
            }
            if let Some(data) = bytes {
                let sz = data.len();
                let handle = if is_svg {
                    state::ThumbHandle::Svg(iced::widget::svg::Handle::from_memory(data))
                } else {
                    state::ThumbHandle::Raster(iced::widget::image::Handle::from_bytes(data))
                };
                state.insert_thumb(key, handle, sz);
            } else {
                state.thumb_failed.insert(key, Instant::now());
            }
            schedule_visible_thumbnails(state)
        }
        Message::InspectorTextReady { path, text } => {
            if state.selected_path.as_deref() == Some(path.as_str()) {
                state.inspector_preview_text = text.map(|t| (path, t));
            }
            Task::none()
        }
        Message::SyncCurrentDrive { full } => {
            let did = state.active_drive_id.clone();
            let Some(provider) = active_provider(state, &did) else {
                state.set_error("Drive is not connected. Open Settings -> Accounts first.");
                return Task::none();
            };
            let mut idx_clone = state
                .indices
                .get(&did)
                .cloned()
                .unwrap_or_else(|| IndexStore::new(&did));
            state.loading_drives.insert(did.clone(), true);
            let data_dir = state.paths.data_dir.clone();
            let label = provider.descriptor().label;
            let kind = provider.descriptor().kind;
            Task::perform(
                async move {
                    let res = provider.sync(&mut idx_clone, full).await;
                    if let Ok(count) = res {
                        if let Ok(mut db) = telefiles_core::SqliteIndexCache::open(&data_dir) {
                            let _ = db.save_drive_meta(&idx_clone.drive_id, kind, &label, "");
                            let _ = db.replace_drive_nodes(&idx_clone);
                        }
                        Ok((idx_clone, count))
                    } else {
                        Err(res.unwrap_err().to_string())
                    }
                },
                move |res| match res {
                    Ok((updated, count)) => {
                        let _ = updated;
                        Message::SyncCompleted {
                            drive_id: did.clone(),
                            result: Ok(count),
                        }
                    }
                    Err(e) => Message::SyncCompleted {
                        drive_id: did.clone(),
                        result: Err(e),
                    },
                },
            )
        }
        Message::SyncCompleted { drive_id, result } => {
            state.loading_drives.insert(drive_id.clone(), false);
            match result {
                Ok(n) => {
                    if let Ok(db) = telefiles_core::SqliteIndexCache::open(&state.paths.data_dir)
                        && let Ok(fresh) = db.load_drive(&drive_id)
                    {
                        state.indices.insert(drive_id.clone(), fresh);
                    }
                    state.rebuild_drive_entries();
                    state.set_info(format!("Drive synced ({n} update(s))."));
                }
                Err(e) => state.set_error(e),
            }
            Task::none()
        }

        // ---------------- Navigation ----------------
        Message::BrowserScrolled(vp) => {
            state.browser_scroll_y = vp.absolute_offset().y.max(0.0);
            state.browser_viewport_h = vp.bounds().height.max(120.0);
            Task::none()
        }
        Message::SelectSection(sec) => {
            state.active_section = sec;
            let scroll_task = reset_browser_scroll(state);
            if sec == ActiveSection::Settings {
                state.cache_stats = cache_stats(&state.paths.data_dir, &state.config.cache);
                state.rclone_found = find_rclone_in(Some(&state.paths.data_dir));
                state.mount_driver_error = mount_driver_status().err();
                return scroll_task;
            }
            if matches!(
                sec,
                ActiveSection::Drive
                    | ActiveSection::Favorites
                    | ActiveSection::Offline
                    | ActiveSection::Trash
            ) {
                state.bump_thumb_generation();
                return Task::batch([scroll_task, schedule_visible_thumbnails(state)]);
            }
            scroll_task
        }
        Message::SelectDrive(did) => {
            let mut scroll_task = Task::none();
            if state.active_drive_id != did || state.active_section != ActiveSection::Drive {
                state
                    .nav_history
                    .push((state.active_drive_id.clone(), state.current_path.clone()));
                state.active_drive_id = did;
                state.current_path = "/".into();
                state.selected_path = None;
                state.inspector_preview_text = None;
                state.active_section = ActiveSection::Drive;
                state.bump_thumb_generation();
                scroll_task = reset_browser_scroll(state);
            }
            Task::batch([scroll_task, schedule_visible_thumbnails(state)])
        }
        Message::NavigateTo(path) => {
            let norm = normalize_path(&path);
            let mut scroll_task = Task::none();
            if norm != state.current_path {
                state
                    .nav_history
                    .push((state.active_drive_id.clone(), state.current_path.clone()));
                state.current_path = norm;
                state.selected_path = None;
                state.inspector_preview_text = None;
                state.bump_thumb_generation();
                scroll_task = reset_browser_scroll(state);
            }
            Task::batch([scroll_task, schedule_visible_thumbnails(state)])
        }
        Message::NavigateUp => {
            if state.current_path != "/" {
                let p = parent_of(&state.current_path);
                return update(state, Message::NavigateTo(p));
            }
            Task::none()
        }
        Message::NavigateBack => {
            let mut scroll_task = Task::none();
            if let Some((did, path)) = state.nav_history.pop() {
                state.active_drive_id = did;
                state.current_path = path;
                state.selected_path = None;
                state.inspector_preview_text = None;
                state.bump_thumb_generation();
                scroll_task = reset_browser_scroll(state);
            }
            Task::batch([scroll_task, schedule_visible_thumbnails(state)])
        }
        Message::ToggleInspector => {
            state.config.show_inspector = !state.config.show_inspector;
            state.save_config();
            Task::none()
        }
        Message::SetViewMode(m) => {
            state.config.view_mode = m;
            state.save_config();
            Task::batch([
                reset_browser_scroll(state),
                schedule_visible_thumbnails(state),
            ])
        }
        Message::SetSortField(f) => {
            state.config.sort_field = f;
            state.save_config();
            reset_browser_scroll(state)
        }
        Message::ToggleSortOrder => {
            state.config.sort_order = match state.config.sort_order {
                telefiles_core::SortOrder::Asc => telefiles_core::SortOrder::Desc,
                telefiles_core::SortOrder::Desc => telefiles_core::SortOrder::Asc,
            };
            state.save_config();
            reset_browser_scroll(state)
        }
        Message::SearchChanged(q) => {
            state.search_query = q;
            Task::batch([
                reset_browser_scroll(state),
                schedule_visible_thumbnails(state),
            ])
        }
        Message::SelectItem(p) => {
            state.selected_path = p;
            state.inspector_preview_text = None;
            if let Some(node) = state.selected_node() {
                let t1 = load_inspector_snippet(state, &node);
                let t2 = schedule_visible_thumbnails(state);
                return Task::batch([t1, t2]);
            }
            Task::none()
        }
        Message::OpenItem(node) => {
            if node.kind == NodeKind::Dir {
                state.active_section = ActiveSection::Drive;
                state.active_drive_id = node.drive_id;
                state.current_path = node.path;
                state.selected_path = None;
                state.inspector_preview_text = None;
                state.bump_thumb_generation();
                return Task::batch([
                    reset_browser_scroll(state),
                    schedule_visible_thumbnails(state),
                ]);
            }
            if is_subtitle_file(&node.name)
                && let Some(local) = state.offline.valid_local_copy(
                    &state.paths.offline_dir,
                    &node.drive_id,
                    &node.path,
                    &node.etag(),
                    node.size,
                )
                && let Ok(raw) = std::fs::read(&local)
            {
                match parse_subtitles(&raw, &node.name, 0) {
                    Ok(cues) => {
                        let vtt = render_webvtt(&cues);
                        state.modal = ModalState::SubtitleViewer {
                            name: node.name,
                            cue_count: cues.len(),
                            preview_vtt: vtt.chars().take(12_000).collect(),
                        };
                    }
                    Err(e) => state.set_error(e.to_string()),
                }
                return Task::none();
            }
            if let Some(ref url) = node.web_view_link {
                return update(state, Message::OpenExternalUrl(url.clone()));
            }
            open_media_preview(state, node)
        }
        Message::OpenPreview(node) => open_media_preview(state, node),
        Message::PreviewLoaded {
            path,
            text,
            editable,
        } => {
            if let ModalState::MediaPreview {
                node,
                text_content,
                editable: ed,
                loading,
                error,
                ..
            } = &mut state.modal
                && node.path == path
            {
                *loading = false;
                *ed = editable;
                match text {
                    Ok(t) => {
                        *text_content = t;
                        *error = None;
                    }
                    Err(e) => {
                        *error = Some(e);
                    }
                }
            }
            Task::none()
        }
        Message::PreviewStep(delta) => {
            let current_path = match &state.modal {
                ModalState::MediaPreview { node, .. } => node.path.clone(),
                _ => return Task::none(),
            };
            let files: Vec<IndexNode> = state
                .visible_nodes()
                .into_iter()
                .filter(|n| n.kind == NodeKind::File)
                .collect();
            if files.is_empty() {
                return Task::none();
            }
            let idx = files
                .iter()
                .position(|n| n.path == current_path)
                .unwrap_or(0);
            let next_idx = ((idx as i32 + delta).rem_euclid(files.len() as i32)) as usize;
            let next_node = files[next_idx].clone();
            state.selected_path = Some(next_node.path.clone());
            open_media_preview(state, next_node)
        }
        Message::PreviewTextChanged(val) => {
            if let ModalState::MediaPreview {
                text_content,
                dirty,
                ..
            } = &mut state.modal
            {
                *text_content = Some(val);
                *dirty = true;
            }
            Task::none()
        }
        Message::SavePreviewText => {
            let (node, content) = match &state.modal {
                ModalState::MediaPreview {
                    node,
                    text_content: Some(txt),
                    ..
                } => (node.clone(), txt.clone()),
                _ => return Task::none(),
            };
            let tmp_path =
                state
                    .paths
                    .temp_dir
                    .join(format!("edit-{}-{}", uuid::Uuid::new_v4(), node.name));
            if let Err(e) = std::fs::write(&tmp_path, content.as_bytes()) {
                state.set_error(format!("Failed to write temp file: {e}"));
                return Task::none();
            }
            let remote_dir = parent_of(&node.path);
            let name = node.name.clone();
            state.modal = ModalState::None;
            update(
                state,
                Message::StartUpload {
                    local_path: tmp_path,
                    remote_dir,
                    file_name: name,
                    conflict: ConflictStrategy::Replace,
                },
            )
        }
        Message::OpenCopyToDrive(node) => {
            let target = state
                .drives
                .iter()
                .find(|d| d.descriptor.id != node.drive_id)
                .map(|d| d.descriptor.id.clone())
                .unwrap_or_default();
            state.modal = ModalState::CopyToDrive {
                node,
                target_drive_id: target,
            };
            Task::none()
        }
        Message::CopyTargetChanged(target) => {
            if let ModalState::CopyToDrive {
                target_drive_id, ..
            } = &mut state.modal
            {
                *target_drive_id = target;
            }
            Task::none()
        }
        Message::ConfirmCopyToDrive => {
            let (node, target_drive_id) = match state.modal.clone() {
                ModalState::CopyToDrive {
                    node,
                    target_drive_id,
                } => (node, target_drive_id),
                _ => return Task::none(),
            };
            state.modal = ModalState::None;
            let Some(src_prov) = active_provider(state, &node.drive_id) else {
                state.set_error("Source drive is not connected.");
                return Task::none();
            };
            let Some(dst_prov) = active_provider(state, &target_drive_id) else {
                state.set_error(
                    "Destination drive is not connected. Connect it in Settings -> Accounts.",
                );
                return Task::none();
            };
            let mut dst_idx = state
                .indices
                .get(&target_drive_id)
                .cloned()
                .unwrap_or_else(|| IndexStore::new(&target_drive_id));
            let encrypt = state
                .keyring
                .lock()
                .unwrap()
                .encrypt_uploads_enabled(&target_drive_id);
            let tmp =
                state
                    .paths
                    .temp_dir
                    .join(format!("copy-{}-{}", uuid::Uuid::new_v4(), node.name));
            let data_dir = state.paths.data_dir.clone();
            let (_tx, cancel_rx) = watch::channel(false);
            let progress: Arc<dyn Fn(u64, u64) + Send + Sync> = Arc::new(|_, _| {});
            state.set_info(format!("Copying \"{}\" to {target_drive_id}…", node.name));
            Task::perform(
                async move {
                    let res = async {
                        src_prov
                            .download_file(&node, &tmp, cancel_rx.clone(), progress.clone())
                            .await?;
                        dst_prov
                            .upload_file(
                                &tmp,
                                "/",
                                &node.name,
                                encrypt,
                                &mut dst_idx,
                                cancel_rx,
                                progress,
                            )
                            .await?;
                        if let Ok(mut db) = telefiles_core::SqliteIndexCache::open(&data_dir) {
                            let _ = db.replace_drive_nodes(&dst_idx);
                        }
                        Ok::<_, telefiles_core::TeleFilesError>(format!(
                            "Copied \"{}\" to {target_drive_id}.",
                            node.name
                        ))
                    }
                    .await;
                    let _ = std::fs::remove_file(&tmp);
                    res.map_err(|e| e.to_string())
                },
                |message| Message::ProviderOpFinished {
                    message,
                    refresh: true,
                },
            )
        }
        Message::ToggleTheme => {
            state.config.theme = if state.is_dark_theme() {
                ThemePreference::Light
            } else {
                ThemePreference::Dark
            };
            state.save_config();
            Task::none()
        }

        // ---------------- File Operations ----------------
        Message::PickUploadFiles => {
            let files = rfd::FileDialog::new()
                .set_title("Upload files to TeleFiles")
                .pick_files();
            if let Some(paths) = files {
                return update(state, Message::FilesDropped(paths));
            }
            Task::none()
        }
        Message::FilesDropped(paths) => {
            if paths.is_empty() {
                return Task::none();
            }
            if state.active_section != ActiveSection::Drive {
                state.active_section = ActiveSection::Drive;
            }
            let first = paths[0].clone();
            let file_name = first
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| "file".into());
            let target_dir = state.current_path.clone();
            let target_full = join_path(&target_dir, &file_name);
            let exists = state
                .active_index()
                .map(|idx| idx.get(&target_full).is_some())
                .unwrap_or(false);
            if exists {
                state.modal = ModalState::Conflict {
                    local_path: first,
                    remote_dir: target_dir,
                    file_name,
                };
                return Task::none();
            }
            let mut tasks = Vec::new();
            for p in paths {
                if !p.is_file() {
                    continue;
                }
                let name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_else(|| "file".into());
                tasks.push(update(
                    state,
                    Message::StartUpload {
                        local_path: p,
                        remote_dir: state.current_path.clone(),
                        file_name: name,
                        conflict: ConflictStrategy::Replace,
                    },
                ));
            }
            Task::batch(tasks)
        }
        Message::StartUpload {
            local_path,
            remote_dir,
            mut file_name,
            conflict,
        } => {
            if conflict == ConflictStrategy::Skip {
                return Task::none();
            }
            let did = state.active_drive_id.clone();
            let Some(provider) = active_provider(state, &did) else {
                state.set_error("Connect this drive in Settings -> Accounts before uploading.");
                return Task::none();
            };
            if conflict == ConflictStrategy::KeepBoth {
                let existing: Vec<String> = state
                    .active_index()
                    .map(|idx| {
                        idx.list(&remote_dir)
                            .iter()
                            .map(|n| n.name.clone())
                            .collect()
                    })
                    .unwrap_or_default();
                file_name = unique_copy_name(&existing, &file_name);
            }
            let size = std::fs::metadata(&local_path).map(|m| m.len()).unwrap_or(0);
            let tx_id = uuid::Uuid::new_v4().to_string();
            let (cancel_tx, cancel_rx) = watch::channel(false);
            state.transfer_cancels.insert(tx_id.clone(), cancel_tx);
            let encrypt = state.keyring.lock().unwrap().encrypt_uploads_enabled(&did);
            state.transfers.insert(
                0,
                TransferItem {
                    id: tx_id.clone(),
                    direction: TransferDirection::Upload,
                    state: TransferState::Running,
                    name: file_name.clone(),
                    drive_id: did.clone(),
                    remote_path: join_path(&remote_dir, &file_name),
                    local_path: Some(local_path.display().to_string()),
                    bytes_total: size,
                    bytes_done: 0,
                    speed_bps: 0,
                    started_ms: chrono::Utc::now().timestamp_millis(),
                    finished_ms: None,
                    error: None,
                    retries: 0,
                },
            );
            state.persist_queue();
            let mut idx_clone = state
                .indices
                .get(&did)
                .cloned()
                .unwrap_or_else(|| IndexStore::new(&did));
            let progress_map = Arc::clone(&state.live_progress);
            let tx_prog = tx_id.clone();
            let progress: Arc<dyn Fn(u64, u64) + Send + Sync> = Arc::new(move |done, total| {
                if let Ok(mut map) = progress_map.lock() {
                    map.insert(tx_prog.clone(), (done, total));
                }
            });
            let data_dir = state.paths.data_dir.clone();
            let tx_out = tx_id.clone();
            Task::perform(
                async move {
                    let res = provider
                        .upload_file(
                            &local_path,
                            &remote_dir,
                            &file_name,
                            encrypt,
                            &mut idx_clone,
                            cancel_rx,
                            progress,
                        )
                        .await;
                    if res.is_ok()
                        && let Ok(mut db) = telefiles_core::SqliteIndexCache::open(&data_dir)
                    {
                        let _ = db.replace_drive_nodes(&idx_clone);
                    }
                    res.map_err(|e| e.to_string())
                },
                move |res| Message::UploadFinished {
                    id: tx_out.clone(),
                    result: res,
                },
            )
        }
        Message::UploadFinished { id, result } => {
            state.transfer_cancels.remove(&id);
            if let Ok(mut map) = state.live_progress.lock() {
                map.remove(&id);
            }
            let now = chrono::Utc::now().timestamp_millis();
            let mut banner_msg: Option<(String, bool)> = None;
            let mut uploaded_node: Option<IndexNode> = None;
            if let Some(item) = state.transfers.iter_mut().find(|t| t.id == id) {
                item.finished_ms = Some(now);
                match result {
                    Ok(node) => {
                        item.state = TransferState::Completed;
                        item.bytes_done = item.bytes_total;
                        banner_msg = Some((format!("Uploaded \"{}\".", node.name), false));
                        uploaded_node = Some(node);
                    }
                    Err(err) => {
                        item.state = if err.contains("cancelled") {
                            TransferState::Cancelled
                        } else {
                            TransferState::Failed
                        };
                        banner_msg = Some((format!("Upload failed: {err}"), true));
                        item.error = Some(err);
                    }
                }
                state.history.record(item);
                let _ = state.history.save(&state.paths.data_dir);
            }
            if let Some(node) = uploaded_node {
                state
                    .indices
                    .entry(node.drive_id.clone())
                    .or_insert_with(|| IndexStore::new(&node.drive_id))
                    .upsert(node);
                state.rebuild_drive_entries();
            }
            if let Some((txt, is_err)) = banner_msg {
                if is_err {
                    state.set_error(txt);
                } else {
                    state.set_info(txt);
                }
            }
            state.persist_queue();
            Task::none()
        }
        Message::DownloadSelected(node) => {
            let Some(dest) = rfd::FileDialog::new()
                .set_file_name(&node.name)
                .set_title("Save file as")
                .save_file()
            else {
                return Task::none();
            };
            let Some(provider) = active_provider(state, &node.drive_id) else {
                state.set_error("Drive provider is not connected.");
                return Task::none();
            };
            let tx_id = uuid::Uuid::new_v4().to_string();
            let (cancel_tx, cancel_rx) = watch::channel(false);
            state.transfer_cancels.insert(tx_id.clone(), cancel_tx);
            state.transfers.insert(
                0,
                TransferItem {
                    id: tx_id.clone(),
                    direction: TransferDirection::Download,
                    state: TransferState::Running,
                    name: node.name.clone(),
                    drive_id: node.drive_id.clone(),
                    remote_path: node.path.clone(),
                    local_path: Some(dest.display().to_string()),
                    bytes_total: node.size,
                    bytes_done: 0,
                    speed_bps: 0,
                    started_ms: chrono::Utc::now().timestamp_millis(),
                    finished_ms: None,
                    error: None,
                    retries: 0,
                },
            );
            state.persist_queue();
            let progress_map = Arc::clone(&state.live_progress);
            let tx_prog = tx_id.clone();
            let progress: Arc<dyn Fn(u64, u64) + Send + Sync> = Arc::new(move |done, total| {
                if let Ok(mut map) = progress_map.lock() {
                    map.insert(tx_prog.clone(), (done, total));
                }
            });
            let dest_out = dest.clone();
            Task::perform(
                async move {
                    provider
                        .download_file(&node, &dest, cancel_rx, progress)
                        .await
                        .map(|_| dest_out)
                        .map_err(|e| e.to_string())
                },
                move |res| Message::DownloadFinished {
                    id: tx_id.clone(),
                    result: res,
                },
            )
        }
        Message::DownloadFinished { id, result } => {
            state.transfer_cancels.remove(&id);
            if let Ok(mut map) = state.live_progress.lock() {
                map.remove(&id);
            }
            let mut banner_msg: Option<(String, bool)> = None;
            if let Some(item) = state.transfers.iter_mut().find(|t| t.id == id) {
                item.finished_ms = Some(chrono::Utc::now().timestamp_millis());
                match result {
                    Ok(path) => {
                        item.state = TransferState::Completed;
                        item.bytes_done = item.bytes_total;
                        banner_msg = Some((format!("Saved to {}", path.display()), false));
                    }
                    Err(err) => {
                        item.state = if err.contains("cancelled") {
                            TransferState::Cancelled
                        } else {
                            TransferState::Failed
                        };
                        banner_msg = Some((format!("Download failed: {err}"), true));
                        item.error = Some(err);
                    }
                }
                state.history.record(item);
                let _ = state.history.save(&state.paths.data_dir);
            }
            if let Some((txt, is_err)) = banner_msg {
                if is_err {
                    state.set_error(txt);
                } else {
                    state.set_info(txt);
                }
            }
            state.persist_queue();
            Task::none()
        }
        Message::ToggleFavorite(node) => {
            let new_fav = !node.favorite;
            let Some(provider) = active_provider(state, &node.drive_id) else {
                state.set_error("Drive is not connected.");
                return Task::none();
            };
            let mut idx_clone = state
                .indices
                .get(&node.drive_id)
                .cloned()
                .unwrap_or_else(|| IndexStore::new(&node.drive_id));
            let path = node.path.clone();
            let did = node.drive_id.clone();
            let data_dir = state.paths.data_dir.clone();
            Task::perform(
                async move {
                    provider
                        .set_favorite(&path, new_fav, &mut idx_clone)
                        .await?;
                    if let Ok(mut db) = telefiles_core::SqliteIndexCache::open(&data_dir) {
                        let _ = db.replace_drive_nodes(&idx_clone);
                    }
                    Ok::<_, telefiles_core::TeleFilesError>(())
                },
                move |res| match res {
                    Ok(()) => Message::SyncCompleted {
                        drive_id: did.clone(),
                        result: Ok(1),
                    },
                    Err(e) => Message::ProviderOpFinished {
                        message: Err(e.to_string()),
                        refresh: false,
                    },
                },
            )
        }
        Message::ToggleOffline(node) => {
            let currently = state.offline.is_marked(&node.drive_id, &node.path);
            state
                .offline
                .set_mark(&node.drive_id, &node.path, !currently);
            if let Err(e) = state.offline.save(&state.paths.data_dir) {
                state.set_error(e.to_string());
            } else {
                state.set_info(if !currently {
                    format!("Marked \"{}\" for offline availability.", node.name)
                } else {
                    format!("Removed offline mark from \"{}\".", node.name)
                });
            }
            Task::none()
        }
        Message::OpenNewFolderModal => {
            state.modal = ModalState::NewFolder {
                name: String::new(),
            };
            Task::none()
        }
        Message::OpenRenameModal(node) => {
            state.modal = ModalState::Rename {
                path: node.path,
                name: node.name,
            };
            Task::none()
        }
        Message::OpenTrashConfirm(node) => {
            state.modal = ModalState::ConfirmTrash {
                path: node.path,
                name: node.name,
            };
            Task::none()
        }
        Message::OpenPermanentDeleteConfirm(node) => {
            state.modal = ModalState::ConfirmPermanentDelete {
                path: node.path,
                name: node.name,
            };
            Task::none()
        }
        Message::RestoreItem(node) => {
            let Some(provider) = active_provider(state, &node.drive_id) else {
                state.set_error("Drive is not connected.");
                return Task::none();
            };
            let mut idx_clone = state
                .indices
                .get(&node.drive_id)
                .cloned()
                .unwrap_or_else(|| IndexStore::new(&node.drive_id));
            let path = node.path.clone();
            let did = node.drive_id.clone();
            let data_dir = state.paths.data_dir.clone();
            Task::perform(
                async move {
                    provider.restore_from_trash(&path, &mut idx_clone).await?;
                    if let Ok(mut db) = telefiles_core::SqliteIndexCache::open(&data_dir) {
                        let _ = db.replace_drive_nodes(&idx_clone);
                    }
                    Ok::<_, telefiles_core::TeleFilesError>(format!("Restored \"{}\".", node.name))
                },
                move |res| match res {
                    Ok(msg) => Message::ProviderOpFinished {
                        message: Ok(msg),
                        refresh: true,
                    },
                    Err(e) => Message::ProviderOpFinished {
                        message: Err(format!("{did}: {e}")),
                        refresh: false,
                    },
                },
            )
        }
        Message::ModalInputChanged(val) => {
            match &mut state.modal {
                ModalState::NewFolder { name }
                | ModalState::Rename { name, .. }
                | ModalState::NewTelegramDrive { name } => *name = val,
                ModalState::ExportKeyBackup { passphrase, .. }
                | ModalState::ImportKeyBackup { passphrase, .. } => *passphrase = val,
                _ => {}
            }
            Task::none()
        }
        Message::ModalSecondaryInputChanged(val) => {
            if let ModalState::ExportKeyBackup { hint, .. } = &mut state.modal {
                *hint = val;
            }
            Task::none()
        }
        Message::ModalClose => {
            state.stop_player();
            state.modal = ModalState::None;
            Task::none()
        }
        Message::ModalSubmit => {
            let current = std::mem::replace(&mut state.modal, ModalState::None);
            match current {
                ModalState::NewFolder { name } => {
                    let valid = match validate_entry_name(&name) {
                        Ok(n) => n,
                        Err(e) => {
                            state.set_error(e.to_string());
                            return Task::none();
                        }
                    };
                    let did = state.active_drive_id.clone();
                    let Some(provider) = active_provider(state, &did) else {
                        state.set_error("Drive is not connected.");
                        return Task::none();
                    };
                    let target = join_path(&state.current_path, &valid);
                    let mut idx_clone = state
                        .indices
                        .get(&did)
                        .cloned()
                        .unwrap_or_else(|| IndexStore::new(&did));
                    let data_dir = state.paths.data_dir.clone();
                    Task::perform(
                        async move {
                            provider.mkdir(&target, &mut idx_clone).await?;
                            if let Ok(mut db) = telefiles_core::SqliteIndexCache::open(&data_dir) {
                                let _ = db.replace_drive_nodes(&idx_clone);
                            }
                            Ok::<_, telefiles_core::TeleFilesError>(format!(
                                "Created folder \"{valid}\"."
                            ))
                        },
                        |res| Message::ProviderOpFinished {
                            message: res.map_err(|e| e.to_string()),
                            refresh: true,
                        },
                    )
                }
                ModalState::Rename { path, name } => {
                    let valid = match validate_entry_name(&name) {
                        Ok(n) => n,
                        Err(e) => {
                            state.set_error(e.to_string());
                            return Task::none();
                        }
                    };
                    let dst = join_path(&parent_of(&path), &valid);
                    let did = state.active_drive_id.clone();
                    let Some(provider) = active_provider(state, &did) else {
                        state.set_error("Drive is not connected.");
                        return Task::none();
                    };
                    let mut idx_clone = state
                        .indices
                        .get(&did)
                        .cloned()
                        .unwrap_or_else(|| IndexStore::new(&did));
                    let data_dir = state.paths.data_dir.clone();
                    Task::perform(
                        async move {
                            provider.rename_or_move(&path, &dst, &mut idx_clone).await?;
                            if let Ok(mut db) = telefiles_core::SqliteIndexCache::open(&data_dir) {
                                let _ = db.replace_drive_nodes(&idx_clone);
                            }
                            Ok::<_, telefiles_core::TeleFilesError>(format!(
                                "Renamed to \"{valid}\"."
                            ))
                        },
                        |res| Message::ProviderOpFinished {
                            message: res.map_err(|e| e.to_string()),
                            refresh: true,
                        },
                    )
                }
                ModalState::ConfirmTrash { path, name } => {
                    let did = state.active_drive_id.clone();
                    let Some(provider) = active_provider(state, &did) else {
                        state.set_error("Drive is not connected.");
                        return Task::none();
                    };
                    let mut idx_clone = state
                        .indices
                        .get(&did)
                        .cloned()
                        .unwrap_or_else(|| IndexStore::new(&did));
                    let data_dir = state.paths.data_dir.clone();
                    Task::perform(
                        async move {
                            provider.move_to_trash(&path, &mut idx_clone).await?;
                            if let Ok(mut db) = telefiles_core::SqliteIndexCache::open(&data_dir) {
                                let _ = db.replace_drive_nodes(&idx_clone);
                            }
                            Ok::<_, telefiles_core::TeleFilesError>(format!(
                                "Moved \"{name}\" to Trash."
                            ))
                        },
                        |res| Message::ProviderOpFinished {
                            message: res.map_err(|e| e.to_string()),
                            refresh: true,
                        },
                    )
                }
                ModalState::ConfirmPermanentDelete { path, name } => {
                    let did = state.active_drive_id.clone();
                    let Some(provider) = active_provider(state, &did) else {
                        state.set_error("Drive is not connected.");
                        return Task::none();
                    };
                    let mut idx_clone = state
                        .indices
                        .get(&did)
                        .cloned()
                        .unwrap_or_else(|| IndexStore::new(&did));
                    let data_dir = state.paths.data_dir.clone();
                    Task::perform(
                        async move {
                            provider.delete_permanent(&path, &mut idx_clone).await?;
                            if let Ok(mut db) = telefiles_core::SqliteIndexCache::open(&data_dir) {
                                let _ = db.replace_drive_nodes(&idx_clone);
                            }
                            Ok::<_, telefiles_core::TeleFilesError>(format!(
                                "Permanently deleted \"{name}\"."
                            ))
                        },
                        |res| Message::ProviderOpFinished {
                            message: res.map_err(|e| e.to_string()),
                            refresh: true,
                        },
                    )
                }
                ModalState::NewTelegramDrive { name } => {
                    if !state.tg_connected {
                        state.set_error("Connect to Telegram in Settings -> Accounts first.");
                        return Task::none();
                    }
                    let mgr = state.tg_manager.clone();
                    let lang = state.config.language;
                    Task::perform(
                        async move {
                            mgr.create_drive_channel(&name, lang)
                                .await
                                .map_err(|e| e.to_string())
                        },
                        Message::TgCreateDriveDone,
                    )
                }
                ModalState::ExportKeyBackup {
                    passphrase,
                    hint,
                    is_drive_key,
                } => {
                    if passphrase.trim().is_empty() {
                        state.set_error("Enter a recovery passphrase to protect the key backup.");
                        return Task::none();
                    }
                    let key_opt = {
                        let kr = state.keyring.lock().unwrap();
                        if is_drive_key {
                            kr.drive_key(&state.active_drive_id)
                        } else {
                            kr.shared_key()
                        }
                    };
                    let Some(key) = key_opt else {
                        state.set_error("No key exists yet to export.");
                        return Task::none();
                    };
                    let default_name = if is_drive_key {
                        "teldra.keybackup"
                    } else {
                        "teledrive.keybackup"
                    };
                    if let Some(save_path) = rfd::FileDialog::new()
                        .set_file_name(default_name)
                        .save_file()
                    {
                        let scope = if is_drive_key {
                            Some(KeyScope::Drive)
                        } else {
                            None
                        };
                        match encode_key_backup(&key, &passphrase, &hint, scope) {
                            Ok(blob) => {
                                if let Err(e) = std::fs::write(&save_path, blob) {
                                    state.set_error(format!("Write failed: {e}"));
                                } else {
                                    state.set_info(format!(
                                        "Exported key backup to {}",
                                        save_path.display()
                                    ));
                                }
                            }
                            Err(e) => state.set_error(e.to_string()),
                        }
                    }
                    Task::none()
                }
                ModalState::ImportKeyBackup {
                    file_path,
                    passphrase,
                    is_drive_key,
                } => {
                    let blob = match std::fs::read(&file_path) {
                        Ok(b) => b,
                        Err(e) => {
                            state.set_error(format!("Could not read key backup: {e}"));
                            return Task::none();
                        }
                    };
                    match open_key_backup_with_variants(&blob, &passphrase) {
                        Ok((key, variant)) => {
                            let res = {
                                let mut kr = state.keyring.lock().unwrap();
                                if is_drive_key {
                                    kr.set_drive_key(&state.active_drive_id, *key, Some(false))
                                } else {
                                    kr.set_shared_key(*key)
                                }
                            };
                            match res {
                                Ok(()) => {
                                    let note = if variant > 0 {
                                        " (matched keyboard variant)"
                                    } else {
                                        ""
                                    };
                                    state.set_info(format!(
                                        "Key imported (ID {}){note}.",
                                        key_id(&key)
                                    ));
                                }
                                Err(e) => state.set_error(e.to_string()),
                            }
                        }
                        Err(e) => state.set_error(format!("{e}. {}", e.user_hint())),
                    }
                    Task::none()
                }
                _ => Task::none(),
            }
        }
        Message::ResolveConflict(strategy) => {
            let current = std::mem::replace(&mut state.modal, ModalState::None);
            if let ModalState::Conflict {
                local_path,
                remote_dir,
                file_name,
            } = current
            {
                return update(
                    state,
                    Message::StartUpload {
                        local_path,
                        remote_dir,
                        file_name,
                        conflict: strategy,
                    },
                );
            }
            Task::none()
        }
        Message::ProviderOpFinished { message, refresh } => {
            match message {
                Ok(m) => state.set_info(m),
                Err(e) => state.set_error(e),
            }
            if refresh {
                if let Ok(db) = telefiles_core::SqliteIndexCache::open(&state.paths.data_dir)
                    && let Ok(fresh) = db.load_drive(&state.active_drive_id)
                {
                    state.indices.insert(state.active_drive_id.clone(), fresh);
                }
                state.rebuild_drive_entries();
            }
            Task::none()
        }
        Message::OpenExternalUrl(url) => {
            if let Err(e) = open_url(&url) {
                state.set_error(e.to_string());
            }
            Task::none()
        }
        Message::OpenInVlc(node) => {
            if let Some(local) = state.offline.valid_local_copy(
                &state.paths.offline_dir,
                &node.drive_id,
                &node.path,
                &node.etag(),
                node.size,
            ) {
                if let Err(e) = open_in_vlc(&local, &state.config.external_vlc_path) {
                    state.set_error(e.to_string());
                }
                return Task::none();
            }
            if let Some(prov) = active_provider(state, &node.drive_id)
                && prov.status().state == telefiles_providers::ProviderState::Connected
            {
                let existing = state.loopback_stream.clone();
                let node_c = node.clone();
                let custom_vlc = state.config.external_vlc_path.clone();
                return Task::perform(
                    async move {
                        let srv = match existing {
                            Some(s) => s,
                            None => Arc::new(
                                StreamServer::start_loopback()
                                    .await
                                    .map_err(|e| e.to_string())?,
                            ),
                        };
                        let (_tok, url, _) = srv.register(
                            StreamSource::ProviderRange {
                                provider: prov,
                                node: node_c,
                            },
                            None,
                        );
                        open_in_vlc_url(&url, &custom_vlc).map_err(|e| e.to_string())?;
                        Ok((srv, url))
                    },
                    Message::VlcStreamReady,
                );
            }
            state.set_error(
                "Download the file, mark it Offline, or connect this drive to stream in VLC.",
            );
            Task::none()
        }

        // ---------------- Transfers ----------------
        Message::SetTransfersTab(t) => {
            state.transfers_tab = t;
            if t == messages::TransfersTab::PendingMounts {
                state.pending_rclone = list_pending_rclone_uploads(&state.paths.data_dir);
            }
            Task::none()
        }
        Message::CancelTransfer(id) => {
            if let Some(tx) = state.transfer_cancels.get(&id) {
                let _ = tx.send(true);
            }
            Task::none()
        }
        Message::RetryTransfer(id) => {
            let found = state.transfers.iter().find(|t| t.id == id).cloned();
            if let Some(it) = found
                && it.direction == TransferDirection::Upload
                && let Some(local) = it.local_path
            {
                return update(
                    state,
                    Message::StartUpload {
                        local_path: PathBuf::from(local),
                        remote_dir: parent_of(&it.remote_path),
                        file_name: it.name,
                        conflict: ConflictStrategy::Replace,
                    },
                );
            }
            Task::none()
        }
        Message::ClearFinishedHistory => {
            let n = state.history.clear_finished();
            let _ = state.history.save(&state.paths.data_dir);
            state.set_info(format!("Cleared {n} finished transfer record(s)."));
            Task::none()
        }
        Message::ClearAllHistory => {
            let n = state.history.clear_all();
            let _ = state.history.save(&state.paths.data_dir);
            state.set_info(format!("Cleared {n} history record(s)."));
            Task::none()
        }
        Message::DiscardPendingRclone => {
            let freed = discard_pending_uploads(&state.pending_rclone);
            state.pending_rclone.clear();
            state.cache_stats = cache_stats(&state.paths.data_dir, &state.config.cache);
            state.set_info(format!(
                "Discarded held uploads ({} freed).",
                telefiles_core::format_bytes(freed)
            ));
            Task::none()
        }

        // ---------------- Folder Sync ----------------
        Message::SyncPickLocalFolder => {
            if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                state.sync_draft_local = dir.display().to_string();
                if state.sync_draft_name.trim().is_empty() {
                    state.sync_draft_name = dir
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                }
            }
            Task::none()
        }
        Message::SyncNameChanged(v) => {
            state.sync_draft_name = v;
            Task::none()
        }
        Message::SyncRemoteDirChanged(v) => {
            state.sync_draft_remote = v;
            Task::none()
        }
        Message::SyncModeSelected(m) => {
            state.sync_draft_mode = m;
            Task::none()
        }
        Message::SyncExclusionsChanged(v) => {
            state.sync_draft_exclusions = v;
            Task::none()
        }
        Message::SyncAddPair => {
            if state.sync_draft_local.trim().is_empty() {
                state.set_error("Choose a local folder first.");
                return Task::none();
            }
            let exclusions: Vec<String> = state
                .sync_draft_exclusions
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            let pair = SyncPairConfig {
                id: uuid::Uuid::new_v4().to_string(),
                name: if state.sync_draft_name.trim().is_empty() {
                    "Sync Pair".into()
                } else {
                    state.sync_draft_name.trim().to_string()
                },
                local_dir: state.sync_draft_local.trim().to_string(),
                drive_id: state.active_drive_id.clone(),
                remote_dir: normalize_path(&state.sync_draft_remote),
                mode: state.sync_draft_mode,
                exclusions,
                last_sync_ms: None,
                memory: Default::default(),
            };
            state.sync_state.pairs.push(pair);
            if let Err(e) = state.sync_state.save(&state.paths.data_dir) {
                state.set_error(e.to_string());
            } else {
                state.sync_draft_name.clear();
                state.sync_draft_local.clear();
                state.set_info("Folder sync pair saved.");
            }
            Task::none()
        }
        Message::SyncRemovePair(id) => {
            state.sync_state.pairs.retain(|p| p.id != id);
            if state.sync_preview.as_ref().map(|p| p.pair_id.as_str()) == Some(&id) {
                state.sync_preview = None;
            }
            let _ = state.sync_state.save(&state.paths.data_dir);
            Task::none()
        }
        Message::SyncPreviewPair(id) => {
            let Some(pair) = state.sync_state.pairs.iter().find(|p| p.id == id).cloned() else {
                return Task::none();
            };
            let idx = state
                .indices
                .get(&pair.drive_id)
                .cloned()
                .unwrap_or_else(|| IndexStore::new(&pair.drive_id));
            match scan_local_folder(std::path::Path::new(&pair.local_dir), &pair.exclusions) {
                Ok((local, warnings)) => {
                    let remote = scan_remote_folder(&idx, &pair.remote_dir, &pair.exclusions);
                    let plan = compute_sync_plan(&local, &remote, &pair.memory, pair.mode);
                    state.sync_preview = Some(SyncPreviewState {
                        pair_id: id,
                        plan,
                        confirm_large_delete: false,
                        warnings,
                    });
                }
                Err(e) => state.set_error(e.to_string()),
            }
            Task::none()
        }
        Message::SyncToggleDeleteConfirm(v) => {
            if let Some(ref mut p) = state.sync_preview {
                p.confirm_large_delete = v;
            }
            Task::none()
        }
        Message::SyncExecutePair(id) => {
            let Some(pair) = state.sync_state.pairs.iter().find(|p| p.id == id).cloned() else {
                return Task::none();
            };
            let Some(prev) = state.sync_preview.clone().filter(|p| p.pair_id == id) else {
                return Task::none();
            };
            let Some(provider) = active_provider(state, &pair.drive_id) else {
                state.set_error("Connect the target drive before running folder sync.");
                return Task::none();
            };
            state.sync_running = true;
            let mut idx = state
                .indices
                .get(&pair.drive_id)
                .cloned()
                .unwrap_or_else(|| IndexStore::new(&pair.drive_id));
            let encrypt = state
                .keyring
                .lock()
                .unwrap()
                .encrypt_uploads_enabled(&pair.drive_id);
            let data_dir = state.paths.data_dir.clone();
            Task::perform(
                async move {
                    let (_tx, rx) = watch::channel(false);
                    let prog = Arc::new(|_d, _t| {});
                    let mut uploaded = 0usize;
                    let mut trashed = 0usize;
                    for dir in &prev.plan.new_folders {
                        let remote_path = join_path(&pair.remote_dir, dir);
                        let _ = provider.mkdir(&remote_path, &mut idx).await;
                    }
                    for up in &prev.plan.uploads {
                        let local_file = PathBuf::from(&pair.local_dir).join(&up.rel_path);
                        let full_remote = join_path(&pair.remote_dir, &up.rel_path);
                        let rem_dir = parent_of(&full_remote);
                        let fname = full_remote
                            .rsplit('/')
                            .next()
                            .unwrap_or(&up.rel_path)
                            .to_string();
                        provider
                            .upload_file(
                                &local_file,
                                &rem_dir,
                                &fname,
                                encrypt,
                                &mut idx,
                                rx.clone(),
                                prog.clone(),
                            )
                            .await
                            .map_err(|e| e.to_string())?;
                        uploaded += 1;
                    }
                    for del in &prev.plan.deletes {
                        let full_remote = join_path(&pair.remote_dir, &del.rel_path);
                        provider
                            .move_to_trash(&full_remote, &mut idx)
                            .await
                            .map_err(|e| e.to_string())?;
                        trashed += 1;
                    }
                    if let Ok(mut db) = telefiles_core::SqliteIndexCache::open(&data_dir) {
                        let _ = db.replace_drive_nodes(&idx);
                    }
                    Ok(format!(
                        "Sync complete: {uploaded} uploaded, {trashed} moved to Trash."
                    ))
                },
                Message::SyncRunFinished,
            )
        }
        Message::SyncRunFinished(res) => {
            state.sync_running = false;
            match res {
                Ok(msg) => {
                    state.sync_preview = None;
                    state.set_info(msg);
                    if let Ok(db) = telefiles_core::SqliteIndexCache::open(&state.paths.data_dir)
                        && let Ok(fresh) = db.load_drive(&state.active_drive_id)
                    {
                        state.indices.insert(state.active_drive_id.clone(), fresh);
                    }
                    state.rebuild_drive_entries();
                }
                Err(e) => state.set_error(e),
            }
            Task::none()
        }

        // ---------------- Encryption ----------------
        Message::GenerateSharedKey => {
            let k = generate_key();
            let res = state.keyring.lock().unwrap().set_shared_key(*k);
            match res {
                Ok(()) => state.set_info(format!(
                    "Generated shared key (ID {}). Export a backup right away!",
                    key_id(&k)
                )),
                Err(e) => state.set_error(e.to_string()),
            }
            Task::none()
        }
        Message::GenerateDriveKey => {
            let k = generate_key();
            let res = state.keyring.lock().unwrap().set_drive_key(
                &state.active_drive_id,
                *k,
                Some(false),
            );
            match res {
                Ok(()) => state.set_info(format!("Generated per-drive key (ID {}).", key_id(&k))),
                Err(e) => state.set_error(e.to_string()),
            }
            Task::none()
        }
        Message::OpenExportKeyModal { is_drive_key } => {
            state.modal = ModalState::ExportKeyBackup {
                passphrase: String::new(),
                hint: String::new(),
                is_drive_key,
            };
            Task::none()
        }
        Message::PickImportKeyBackup { is_drive_key } => {
            if let Some(p) = rfd::FileDialog::new()
                .set_title("Select .keybackup file")
                .pick_file()
            {
                state.modal = ModalState::ImportKeyBackup {
                    file_path: p,
                    passphrase: String::new(),
                    is_drive_key,
                };
            }
            Task::none()
        }
        Message::ToggleDriveEncryption(enabled) => {
            let did = state.active_drive_id.clone();
            let res = state
                .keyring
                .lock()
                .unwrap()
                .set_encrypt_uploads(&did, enabled);
            match res {
                Ok(()) => state.rebuild_drive_entries(),
                Err(e) => state.set_error(e.to_string()),
            }
            Task::none()
        }
        Message::GenerateRecoveryCode => {
            let code = format_code(&generate_code(RECOVERY_CODE_LEN));
            state.last_recovery_code = Some(code);
            state.set_info("Generated 120-bit Crockford Base32 recovery code.");
            Task::none()
        }
        Message::GenerateKeyRequest => {
            let req = PendingKeyRequest::generate();
            let exp = chrono::Utc::now().timestamp_millis() + 600_000;
            state.last_keyreq_code = Some(req.verification_code.clone());
            state.last_keyreq_msg = Some(req.format_request_msg(exp));
            state.set_info("Created P-256 ECDH key request.");
            Task::none()
        }
        Message::OpenForgetKeyModal => {
            state.modal = ModalState::ConfirmForgetKey;
            Task::none()
        }
        Message::ConfirmForgetKey => {
            state.modal = ModalState::None;
            let res = state.keyring.lock().unwrap().forget_shared_key_locally();
            match res {
                Ok(()) => {
                    state.rebuild_drive_entries();
                    state.set_info("Shared key removed from this computer.");
                }
                Err(e) => state.set_error(e.to_string()),
            }
            Task::none()
        }
        Message::ForgetRetiredKey(kid) => {
            let res = state.keyring.lock().unwrap().forget_retired_key(&kid);
            match res {
                Ok(true) => state.set_info(format!("Forgot retired key {kid}.")),
                Ok(false) => state.set_error("Key is still in use or not found."),
                Err(e) => state.set_error(e.to_string()),
            }
            Task::none()
        }
        Message::StartBatchEncrypt => {
            use telefiles_core::cipher_job::{
                CipherItemState, CipherJob, CipherJobItem, CipherJobKind, CipherJobState,
                MAX_CONSECUTIVE_ERRORS,
            };
            let did = state.active_drive_id.clone();
            let Some(provider) = active_provider(state, &did) else {
                state.set_error(
                    "Connect this drive in Settings -> Accounts before running batch encryption.",
                );
                return Task::none();
            };
            let nodes: Vec<IndexNode> = state
                .indices
                .get(&did)
                .map(|idx| {
                    idx.all_nodes()
                        .filter(|n| n.kind == NodeKind::File && !n.encrypted && !n.is_trashed())
                        .cloned()
                        .collect()
                })
                .unwrap_or_default();
            if nodes.is_empty() {
                state.set_info(
                    "All files on the active drive are already encrypted (or drive is empty).",
                );
                return Task::none();
            }
            let items: Vec<CipherJobItem> = nodes
                .iter()
                .map(|n| CipherJobItem {
                    drive_id: did.clone(),
                    file_id: n.path.clone(),
                    name: n.name.clone(),
                    bytes: n.size,
                    msg_ids: n.parts.iter().map(|p| p.msg_id).collect(),
                    new_file_id: None,
                    target_key_id: None,
                    state: CipherItemState::Pending,
                    error: None,
                })
                .collect();
            let mut job = CipherJob::new(CipherJobKind::Rotate, Some(did.clone()), None, items);
            let _ = job.save(&state.paths.data_dir);
            let (cancel_tx, cancel_rx) = watch::channel(false);
            state.cipher_cancel = Some(cancel_tx);
            state.cipher_job = Some(job.clone());
            let mut idx_clone = state
                .indices
                .get(&did)
                .cloned()
                .unwrap_or_else(|| IndexStore::new(&did));
            let data_dir = state.paths.data_dir.clone();
            let temp_dir = state.paths.temp_dir.clone();
            Task::perform(
                async move {
                    let mut consecutive_errs = 0u32;
                    let mut encrypted_ok = 0usize;
                    let progress: Arc<dyn Fn(u64, u64) + Send + Sync> = Arc::new(|_, _| {});
                    for (i, node) in nodes.iter().enumerate() {
                        if *cancel_rx.borrow() {
                            job.state = CipherJobState::Cancelled;
                            let _ = job.save(&data_dir);
                            return Err("Batch encryption cancelled.".into());
                        }
                        let tmp =
                            temp_dir.join(format!("cipher-{}-{}", uuid::Uuid::new_v4(), node.name));
                        let step = async {
                            provider
                                .download_file(node, &tmp, cancel_rx.clone(), progress.clone())
                                .await?;
                            let dir = parent_of(&node.path);
                            provider
                                .upload_file(
                                    &tmp,
                                    &dir,
                                    &node.name,
                                    true,
                                    &mut idx_clone,
                                    cancel_rx.clone(),
                                    progress.clone(),
                                )
                                .await?;
                            Ok::<_, telefiles_core::TeleFilesError>(())
                        }
                        .await;
                        let _ = std::fs::remove_file(&tmp);
                        match step {
                            Ok(()) => {
                                consecutive_errs = 0;
                                encrypted_ok += 1;
                                job.items[i].state = CipherItemState::Done;
                                job.bytes_done = job.bytes_done.saturating_add(node.size);
                            }
                            Err(e) => {
                                consecutive_errs += 1;
                                job.items[i].state = CipherItemState::Error;
                                job.items[i].error = Some(e.to_string());
                                if consecutive_errs >= MAX_CONSECUTIVE_ERRORS {
                                    job.state = CipherJobState::Error;
                                    job.message = Some(format!(
                                        "Stopped after {MAX_CONSECUTIVE_ERRORS} consecutive errors."
                                    ));
                                    let _ = job.save(&data_dir);
                                    return Err(format!(
                                        "Stopped after {MAX_CONSECUTIVE_ERRORS} consecutive errors ({encrypted_ok} encrypted)."
                                    ));
                                }
                            }
                        }
                        let _ = job.save(&data_dir);
                    }
                    job.state = CipherJobState::Completed;
                    job.finished_ms = Some(chrono::Utc::now().timestamp_millis());
                    let _ = job.save(&data_dir);
                    if let Ok(mut db) = telefiles_core::SqliteIndexCache::open(&data_dir) {
                        let _ = db.replace_drive_nodes(&idx_clone);
                    }
                    Ok(format!("Encrypted {encrypted_ok} file(s) with TDE1."))
                },
                Message::BatchCipherDone,
            )
        }
        Message::BatchCipherTogglePause => {
            if let Some(ref mut job) = state.cipher_job {
                job.state = if job.state == telefiles_core::cipher_job::CipherJobState::Paused {
                    telefiles_core::cipher_job::CipherJobState::Running
                } else {
                    telefiles_core::cipher_job::CipherJobState::Paused
                };
                let _ = job.save(&state.paths.data_dir);
            }
            Task::none()
        }
        Message::BatchCipherCancel => {
            if let Some(tx) = state.cipher_cancel.take() {
                let _ = tx.send(true);
            }
            if let Some(ref mut job) = state.cipher_job {
                job.state = telefiles_core::cipher_job::CipherJobState::Cancelled;
                let _ = job.save(&state.paths.data_dir);
            }
            Task::none()
        }
        Message::BatchCipherDone(res) => {
            state.cipher_cancel = None;
            state.cipher_job = None;
            match res {
                Ok(msg) => {
                    state.set_info(msg);
                    let did = state.active_drive_id.clone();
                    if let Ok(db) = telefiles_core::SqliteIndexCache::open(&state.paths.data_dir)
                        && let Ok(fresh) = db.load_drive(&did)
                    {
                        state.indices.insert(did, fresh);
                        state.rebuild_drive_entries();
                    }
                }
                Err(e) => state.set_error(e),
            }
            Task::none()
        }

        // ---------------- Settings ----------------
        Message::SetSettingsTab(t) => {
            state.settings_tab = t;
            Task::none()
        }
        Message::SetLanguage(l) => {
            state.config.language = l;
            state.save_config();
            Task::none()
        }
        Message::SetThemePreference(tp) => {
            state.config.theme = tp;
            state.save_config();
            Task::none()
        }
        Message::ToggleAutostart(enabled) => {
            match set_autostart_enabled(enabled) {
                Ok(val) => {
                    state.autostart_enabled = val;
                    state.config.autostart = val;
                    state.save_config();
                    state.set_info(if val {
                        "Autostart enabled."
                    } else {
                        "Autostart disabled."
                    });
                }
                Err(e) => state.set_error(e.to_string()),
            }
            Task::none()
        }
        Message::VlcPathChanged(v) => {
            state.config.external_vlc_path = v;
            Task::none()
        }
        Message::SaveGeneralSettings => {
            state.save_config();
            state.capabilities = detect_capabilities_in(
                &state.config.external_vlc_path,
                Some(&state.paths.data_dir),
            );
            state.set_info("General settings saved.");
            Task::none()
        }
        Message::RunTeldraMigration => {
            let Some(src) = state.teldra_detected.clone() else {
                state.set_error("No existing Teldra directory detected.");
                return Task::none();
            };
            match migrate_from_teldra_readonly(&src, &state.paths.data_dir, &mut state.config) {
                Ok(report) => {
                    state.last_backup_dir = Some(report.backup_dir);
                    *state.keyring.lock().unwrap() =
                        telefiles_core::crypto::EncryptionKeyring::load(&state.paths.data_dir);
                    state.set_info(format!(
                        "Imported {} file(s), skipped {} existing (backup saved).",
                        report.copied_files.len(),
                        report.skipped_files.len()
                    ));
                }
                Err(e) => state.set_error(e.to_string()),
            }
            Task::none()
        }
        Message::RollbackLastMigration => {
            let Some(backup) = state.last_backup_dir.clone() else {
                return Task::none();
            };
            match rollback_backup(&backup, &state.paths.data_dir) {
                Ok(restored) => {
                    state.set_info(format!(
                        "Rolled back {} file(s) from backup.",
                        restored.len()
                    ));
                }
                Err(e) => state.set_error(e.to_string()),
            }
            Task::none()
        }

        // ---------------- Telegram ----------------
        Message::TgApiIdChanged(v) => {
            state.tg_api_id_input = v;
            Task::none()
        }
        Message::TgApiHashChanged(v) => {
            state.tg_api_hash_input = v;
            Task::none()
        }
        Message::TgPhoneChanged(v) => {
            state.tg_phone_input = v;
            Task::none()
        }
        Message::TgCodeChanged(v) => {
            state.tg_code_input = v;
            Task::none()
        }
        Message::TgPasswordChanged(v) => {
            state.tg_password_input = v;
            Task::none()
        }
        Message::TgConnect => {
            let Ok(api_id) = state.tg_api_id_input.trim().parse::<i32>() else {
                state.set_error("Enter a valid numeric Telegram api_id.");
                return Task::none();
            };
            let api_hash = state.tg_api_hash_input.trim().to_string();
            if let Err(e) = state.tg_manager.save_api_credentials(api_id, &api_hash) {
                state.set_error(e.to_string());
                return Task::none();
            }
            state.config.telegram.api_id = Some(api_id);
            state.save_config();
            let mgr = state.tg_manager.clone();
            let proxy = state.config.proxy.active().cloned();
            Task::perform(
                async move {
                    mgr.connect(api_id, proxy.as_ref())
                        .await
                        .map_err(|e| e.to_string())
                },
                Message::TgConnected,
            )
        }
        Message::TgConnected(res) => match res {
            Ok(auth) => {
                state.tg_connected = auth;
                if auth {
                    state.set_info("Connected to Telegram! Discovering drive channels…");
                    return update(state, Message::TgRefreshChannels);
                } else {
                    state.set_info("Connected to Telegram servers. Sign in via QR code or phone.");
                }
                Task::none()
            }
            Err(e) => {
                state.set_error(format!("Telegram connection failed: {e}"));
                Task::none()
            }
        },
        Message::TgRequestQr => {
            let Ok(api_id) = state.tg_api_id_input.trim().parse::<i32>() else {
                state.set_error("Enter api_id and connect first.");
                return Task::none();
            };
            let api_hash = state.tg_api_hash_input.trim().to_string();
            let mgr = state.tg_manager.clone();
            Task::perform(
                async move {
                    mgr.export_qr_login_url(api_id, &api_hash)
                        .await
                        .map_err(|e| e.to_string())
                },
                Message::TgQrReady,
            )
        }
        Message::TgQrReady(res) => {
            match res {
                Ok(url) if url == "SUCCESS" => {
                    state.tg_connected = true;
                    state.tg_qr_data = None;
                    state.set_info("Telegram QR login complete!");
                    return update(state, Message::TgRefreshChannels);
                }
                Ok(url) => match iced::widget::qr_code::Data::new(&url) {
                    Ok(data) => {
                        state.tg_qr_data = Some(data);
                        state.tg_qr_url = Some(url);
                        state.set_info("Scan the QR code in Telegram on your phone.");
                    }
                    Err(e) => state.set_error(format!("QR generation error: {e}")),
                },
                Err(e) => state.set_error(e),
            }
            Task::none()
        }
        Message::TgSendPhoneCode => {
            let phone = state.tg_phone_input.clone();
            let hash = state.tg_api_hash_input.clone();
            let mgr = state.tg_manager.clone();
            Task::perform(
                async move {
                    mgr.request_phone_code(&phone, &hash)
                        .await
                        .map_err(|e| e.to_string())
                },
                Message::TgPhoneCodeSent,
            )
        }
        Message::TgPhoneCodeSent(res) => {
            match res {
                Ok(()) => state.set_info("Login code sent to your Telegram app / SMS."),
                Err(e) => state.set_error(e),
            }
            Task::none()
        }
        Message::TgSubmitCode => {
            let code = state.tg_code_input.clone();
            let mgr = state.tg_manager.clone();
            Task::perform(
                async move {
                    mgr.submit_login_code(&code)
                        .await
                        .map_err(|e| e.to_string())
                },
                Message::TgCodeVerified,
            )
        }
        Message::TgCodeVerified(res) => match res {
            Ok(true) => {
                state.tg_connected = true;
                state.tg_awaiting_2fa = false;
                state.set_info("Signed in to Telegram!");
                update(state, Message::TgRefreshChannels)
            }
            Ok(false) => {
                state.tg_awaiting_2fa = true;
                state.set_info("Two-factor password required.");
                Task::none()
            }
            Err(e) => {
                state.set_error(e);
                Task::none()
            }
        },
        Message::TgSubmit2fa => {
            let pw = state.tg_password_input.clone();
            let mgr = state.tg_manager.clone();
            Task::perform(
                async move {
                    mgr.submit_2fa_password(&pw)
                        .await
                        .map_err(|e| e.to_string())
                },
                Message::Tg2faVerified,
            )
        }
        Message::Tg2faVerified(res) => {
            match res {
                Ok(()) => {
                    state.tg_connected = true;
                    state.tg_awaiting_2fa = false;
                    state.tg_password_input.clear();
                    state.set_info("2FA verified — signed in to Telegram!");
                    return update(state, Message::TgRefreshChannels);
                }
                Err(e) => state.set_error(e),
            }
            Task::none()
        }
        Message::TgRefreshChannels => {
            let mgr = state.tg_manager.clone();
            Task::perform(
                async move { mgr.list_drive_channels().await.map_err(|e| e.to_string()) },
                Message::TgChannelsLoaded,
            )
        }
        Message::TgChannelsLoaded(res) => {
            match res {
                Ok(channels) => {
                    state.tg_providers.clear();
                    for ch in &channels {
                        let prov = Arc::new(TelegramDriveProvider::new(
                            ch.clone(),
                            state.tg_manager.clone(),
                            &state.paths.data_dir,
                            state.keyring.clone(),
                        ));
                        state
                            .indices
                            .entry(prov.drive_id.clone())
                            .or_insert_with(|| IndexStore::new(&prov.drive_id));
                        state.tg_providers.insert(prov.drive_id.clone(), prov);
                    }
                    state.tg_channels = channels;
                    state.rebuild_drive_entries();
                    state.set_info(format!(
                        "Found {} TeleDrive-compatible channel(s).",
                        state.tg_channels.len()
                    ));
                }
                Err(e) => state.set_error(e),
            }
            Task::none()
        }
        Message::OpenNewTelegramDriveModal => {
            state.modal = ModalState::NewTelegramDrive {
                name: String::new(),
            };
            Task::none()
        }
        Message::TgCreateDriveDone(res) => {
            match res {
                Ok(ch) => {
                    let prov = Arc::new(TelegramDriveProvider::new(
                        ch.clone(),
                        state.tg_manager.clone(),
                        &state.paths.data_dir,
                        state.keyring.clone(),
                    ));
                    let did = prov.drive_id.clone();
                    state
                        .indices
                        .entry(did.clone())
                        .or_insert_with(|| IndexStore::new(&did));
                    state.tg_providers.insert(did.clone(), prov);
                    state.tg_channels.push(ch);
                    state.rebuild_drive_entries();
                    state.active_drive_id = did;
                    state.set_info("Created new private Telegram drive channel.");
                }
                Err(e) => state.set_error(e),
            }
            Task::none()
        }
        Message::TgDisconnect => {
            state.tg_manager.shutdown();
            let _ = std::fs::remove_file(state.paths.data_dir.join("telegram.session.json"));
            state.tg_connected = false;
            state.tg_providers.clear();
            state.rebuild_drive_entries();
            state.set_info("Disconnected Telegram session locally.");
            Task::none()
        }

        // ---------------- Google Drive ----------------
        Message::GdClientIdChanged(v) => {
            state.gd_client_id_input = v;
            Task::none()
        }
        Message::GdClientSecretChanged(v) => {
            state.gd_client_secret_input = v;
            Task::none()
        }
        Message::GdSaveCredentials => {
            match state
                .gdrive
                .save_credentials(&state.gd_client_id_input, &state.gd_client_secret_input)
            {
                Ok(()) => {
                    state.config.gdrive.client_id_masked = state.gdrive.masked_client_id();
                    state.save_config();
                    state.set_info("Saved Google OAuth credentials securely.");
                }
                Err(e) => state.set_error(e.to_string()),
            }
            Task::none()
        }
        Message::GdStartOAuth => {
            if let Some(old_tx) = state.gd_oauth_cancel.take() {
                let _ = old_tx.send(true);
            }
            let gd = state.gdrive.clone();
            Task::perform(
                async move {
                    let (url, redirect, pkce, listener) =
                        gd.bind_oauth_loopback().await.map_err(|e| e.to_string())?;
                    Ok(crate::messages::OAuthLoopbackInfo::new(
                        url, redirect, pkce, listener,
                    ))
                },
                Message::GdLoopbackStarted,
            )
        }
        Message::GdLoopbackStarted(res) => match res {
            Ok(info) => {
                let url = info.auth_url.clone();
                let redirect = info.redirect_uri.clone();
                let pkce = info.pkce.clone();
                let Some(listener) = info.take_listener() else {
                    state.set_error("Failed to claim OAuth loopback listener.");
                    return Task::none();
                };
                let (tx, rx) = watch::channel(false);
                state.gd_oauth_cancel = Some(tx);
                state.gd_oauth_url = Some(url.clone());
                state.gd_pending_pkce = Some((pkce.clone(), redirect.clone()));
                let _ = open_url(&url);
                state.set_info(
                    "Browser opened for Google sign-in. TeleFiles will finish automatically once you authorize.",
                );
                let gd = state.gdrive.clone();
                Task::perform(
                    async move {
                        gd.complete_oauth_loopback(listener, &redirect, &pkce, rx)
                            .await
                            .map_err(|e| e.to_string())
                    },
                    Message::GdOAuthFinished,
                )
            }
            Err(e) => {
                state.set_error(e);
                Task::none()
            }
        },
        Message::GdCancelOAuth => {
            if let Some(tx) = state.gd_oauth_cancel.take() {
                let _ = tx.send(true);
            }
            state.gd_oauth_url = None;
            state.gd_oauth_code_input.clear();
            state.gd_pending_pkce = None;
            state.set_info("Google OAuth sign-in cancelled.");
            Task::none()
        }
        Message::GdOAuthCodeChanged(v) => {
            state.gd_oauth_code_input = v;
            Task::none()
        }
        Message::GdExchangeCode => {
            let Some((pkce, redirect)) = state.gd_pending_pkce.clone() else {
                state.set_error("Click Start OAuth Login first.");
                return Task::none();
            };
            let code = state.gd_oauth_code_input.trim().to_string();
            let gd = state.gdrive.clone();
            Task::perform(
                async move {
                    gd.exchange_oauth_code(&code, &redirect, &pkce.verifier)
                        .await
                        .map_err(|e| e.to_string())
                },
                Message::GdOAuthFinished,
            )
        }
        Message::GdOAuthFinished(res) => {
            if let Some(tx) = state.gd_oauth_cancel.take() {
                let _ = tx.send(true);
            }
            match res {
                Ok(()) => {
                    state.gd_oauth_url = None;
                    state.gd_oauth_code_input.clear();
                    state.gd_pending_pkce = None;
                    state.rebuild_drive_entries();
                    state.set_info("Google Drive connected!");
                }
                Err(e) => {
                    if e != "Operation cancelled" {
                        state.set_error(e);
                    }
                }
            }
            Task::none()
        }
        Message::GdDisconnect => {
            let _ = state.gdrive.disconnect();
            state.rebuild_drive_entries();
            state.set_info("Google Drive disconnected.");
            Task::none()
        }
        Message::GdImportRclonePath => {
            if let Some(p) = rfd::FileDialog::new()
                .set_title("Select rclone.conf")
                .pick_file()
            {
                match std::fs::read_to_string(&p) {
                    Ok(raw) => {
                        let mut token_json = None;
                        let mut client_id = String::new();
                        let mut client_secret = String::new();
                        for line in raw.lines() {
                            let l = line.trim();
                            if let Some(rest) = l.strip_prefix("token =") {
                                token_json = Some(rest.trim().to_string());
                            } else if let Some(rest) = l.strip_prefix("client_id =") {
                                client_id = rest.trim().to_string();
                            } else if let Some(rest) = l.strip_prefix("client_secret =") {
                                client_secret = rest.trim().to_string();
                            }
                        }
                        if let Some(tj) = token_json {
                            let revealed = rclone_reveal_token(&tj).unwrap_or(tj);
                            if let Ok(parsed) = serde_json::from_str::<serde_json::Value>(&revealed)
                            {
                                if !client_id.is_empty() && !client_secret.is_empty() {
                                    let _ =
                                        state.gdrive.save_credentials(&client_id, &client_secret);
                                }
                                let acc = parsed
                                    .get("access_token")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("");
                                let ref_tok = parsed
                                    .get("refresh_token")
                                    .and_then(|v| v.as_str())
                                    .unwrap_or("");
                                match state.gdrive.set_tokens(acc, ref_tok, 0, "", "rclone") {
                                    Ok(()) => {
                                        state.rebuild_drive_entries();
                                        state.set_info(
                                            "Imported Google Drive token from rclone.conf.",
                                        );
                                    }
                                    Err(e) => state.set_error(e.to_string()),
                                }
                            } else {
                                state.set_error("Could not parse token JSON inside rclone.conf.");
                            }
                        } else {
                            state.set_error("No Google Drive token found in selected rclone.conf.");
                        }
                    }
                    Err(e) => state.set_error(format!("Read error: {e}")),
                }
            }
            Task::none()
        }

        // ---------------- Mounts ----------------
        Message::MountPointChanged(did, val) => {
            state.mount_drafts.insert(did, val);
            Task::none()
        }
        Message::MountDrive(did) => {
            if let Err(e) = mount_driver_status() {
                state.set_error(e);
                return Task::none();
            }
            if find_rclone_in(Some(&state.paths.data_dir)).is_none() {
                state.set_error(
                    "rclone is not installed. Click 'Download rclone' in Settings -> Mounts.",
                );
                return Task::none();
            }
            let Some(provider) = active_provider(state, &did) else {
                state.set_error("Connect this drive in Settings -> Accounts before mounting.");
                return Task::none();
            };
            let label = state
                .drives
                .iter()
                .find(|d| d.descriptor.id == did)
                .map(|d| d.descriptor.label.clone())
                .unwrap_or_else(|| "TeleFiles".into());
            let draft = state
                .mount_drafts
                .get(&did)
                .cloned()
                .unwrap_or_else(|| "auto".into());
            let mount_point = if draft.trim().is_empty() || draft.trim() == "auto" {
                #[cfg(target_os = "windows")]
                {
                    free_windows_drive_letter().unwrap_or_else(|| "T:".into())
                }
                #[cfg(not(target_os = "windows"))]
                {
                    let _ = free_windows_drive_letter();
                    let home = directories::BaseDirs::new()
                        .map(|b| b.home_dir().to_path_buf())
                        .unwrap_or_else(|| PathBuf::from("."));
                    free_unix_mount_dir(&label, &home).display().to_string()
                }
            } else {
                draft
            };
            let idx_store = Arc::new(tokio::sync::Mutex::new(
                state
                    .indices
                    .get(&did)
                    .cloned()
                    .unwrap_or_else(|| IndexStore::new(&did)),
            ));
            let encrypt = state.keyring.lock().unwrap().encrypt_uploads_enabled(&did);
            let data_dir = state.paths.data_dir.clone();
            let temp_dir = state.paths.temp_dir.clone();
            let vfs_size = state.config.cache.vfs_max_size.clone();
            let vfs_age = state.config.cache.vfs_max_age.clone();
            let is_gd = did == "gdrive";
            let did_clone = did.clone();
            let label_clone = label.clone();
            let mp_clone = mount_point.clone();

            state.set_info(format!("Mounting \"{label}\"…"));
            Task::perform(
                async move {
                    let dav = telefiles_providers::LoopbackWebDav::start(
                        provider, idx_store, temp_dir, encrypt,
                    )
                    .await
                    .map_err(|e| format!("Failed to start loopback WebDAV bridge: {e}"))?;
                    let url = dav.url();
                    let token = dav.token.clone();
                    let mount_res = tokio::task::spawn_blocking(move || {
                        spawn_rclone_mount(
                            &data_dir,
                            &did_clone,
                            &label_clone,
                            &url,
                            &token,
                            &mp_clone,
                            &vfs_size,
                            &vfs_age,
                            is_gd,
                        )
                    })
                    .await
                    .map_err(|e| format!("Mount task failed: {e}"))?;
                    match mount_res {
                        Ok(m) => Ok(crate::messages::MountHandles::new(dav, m)),
                        Err(e) => {
                            let hint = e.user_hint();
                            dav.stop();
                            Err(format!("{e} {hint}"))
                        }
                    }
                },
                move |result| Message::MountReady {
                    drive_id: did.clone(),
                    label: label.clone(),
                    mount_point: mount_point.clone(),
                    result,
                },
            )
        }
        Message::MountReady {
            drive_id,
            label,
            mount_point,
            result,
        } => {
            match result {
                Ok(handles) => {
                    if let Some((dav, m)) = handles.take() {
                        state.active_webdavs.insert(drive_id.clone(), dav);
                        state.active_mounts.insert(drive_id, m);
                        state.set_info(format!("Mounted \"{label}\" at {mount_point}."));
                    }
                }
                Err(err) => state.set_error(err),
            }
            Task::none()
        }
        Message::UnmountDrive(did) => {
            if let Some(m) = state.active_mounts.remove(&did) {
                let mp = m.info.mount_point.clone();
                m.unmount();
                if let Some(dav) = state.active_webdavs.remove(&did) {
                    dav.stop();
                }
                state.set_info(format!("Unmounted {mp}."));
            }
            Task::none()
        }
        Message::CleanupOrphanMounts => {
            let cleaned = cleanup_orphan_mounts(&state.paths.data_dir);
            if cleaned.is_empty() {
                state.set_info("No orphan rclone mounts found.");
            } else {
                state.set_info(format!("Cleaned orphan mount(s): {}", cleaned.join(", ")));
            }
            Task::none()
        }

        // ---------------- Cache ----------------
        Message::CacheMaxSizeChanged(v) => {
            state.config.cache.vfs_max_size = v;
            state.save_config();
            state.cache_stats = cache_stats(&state.paths.data_dir, &state.config.cache);
            Task::none()
        }
        Message::CacheMaxAgeChanged(v) => {
            state.config.cache.vfs_max_age = v;
            state.save_config();
            Task::none()
        }
        Message::CacheThumbLimitChanged(v) => {
            state.config.cache.thumbnails_max_mb = v;
            state.save_config();
            Task::none()
        }
        Message::ClearReadCache => {
            let res = clear_read_cache(&state.paths.data_dir);
            state.cache_stats = cache_stats(&state.paths.data_dir, &state.config.cache);
            state.set_info(format!(
                "Cleared {} read cache file(s) ({}). Pending uploads and offline files were preserved.",
                res.removed_files,
                telefiles_core::format_bytes(res.freed_bytes)
            ));
            Task::none()
        }
        Message::ClearThumbnails => {
            let res = clear_thumbnails(&state.paths.data_dir);
            state.clear_thumb_memory();
            state.cache_stats = cache_stats(&state.paths.data_dir, &state.config.cache);
            state.set_info(format!(
                "Deleted {} thumbnail(s) ({}).",
                res.removed_files,
                telefiles_core::format_bytes(res.freed_bytes)
            ));
            Task::none()
        }
        Message::OpenClearOfflineModal => {
            state.modal = ModalState::ConfirmClearOffline;
            Task::none()
        }
        Message::ConfirmClearOffline => {
            state.modal = ModalState::None;
            match state.offline.clear_all(&state.paths.data_dir) {
                Ok((bytes, files)) => state.set_info(format!(
                    "Removed {files} offline copy(ies) ({}).",
                    telefiles_core::format_bytes(bytes)
                )),
                Err(e) => state.set_error(e.to_string()),
            }
            Task::none()
        }
        Message::CleanTempOrphans => {
            let res = clean_temp_orphans(&state.paths.temp_dir, Duration::from_secs(0));
            state.cache_stats = cache_stats(&state.paths.data_dir, &state.config.cache);
            state.set_info(format!(
                "Cleaned {} temp file(s) ({}).",
                res.removed_files,
                telefiles_core::format_bytes(res.freed_bytes)
            ));
            Task::none()
        }

        // ---------------- Proxy ----------------
        Message::ProxyLinkInputChanged(v) => {
            state.proxy_draft.link_input = v;
            Task::none()
        }
        Message::ParseAndAddProxyLink => {
            match parse_proxy_link(&state.proxy_draft.link_input) {
                Ok(srv) => {
                    let name = srv.display_name();
                    state.config.proxy.active_id = srv.id.clone();
                    state.config.proxy.servers.push(srv);
                    state.config.proxy = state.config.proxy.clone().normalized();
                    state.proxy_draft.link_input.clear();
                    state.save_config();
                    state.set_info(format!("Added proxy \"{name}\"."));
                }
                Err(e) => state.set_error(e.to_string()),
            }
            Task::none()
        }
        Message::ProxyNameChanged(v) => {
            state.proxy_draft.name = v;
            Task::none()
        }
        Message::ProxyHostChanged(v) => {
            state.proxy_draft.host = v;
            Task::none()
        }
        Message::ProxyPortChanged(v) => {
            state.proxy_draft.port = v;
            Task::none()
        }
        Message::ProxyKindChanged(k) => {
            state.proxy_draft.kind = k;
            Task::none()
        }
        Message::ProxyUserChanged(v) => {
            state.proxy_draft.user = v;
            Task::none()
        }
        Message::ProxyPassChanged(v) => {
            state.proxy_draft.pass = v;
            Task::none()
        }
        Message::ProxySecretChanged(v) => {
            state.proxy_draft.secret = v;
            Task::none()
        }
        Message::AddManualProxy => {
            match state.proxy_draft.build_server() {
                Ok(srv) => {
                    let name = srv.display_name();
                    state.config.proxy.active_id = srv.id.clone();
                    state.config.proxy.servers.push(srv);
                    state.config.proxy = state.config.proxy.clone().normalized();
                    state.proxy_draft = Default::default();
                    state.save_config();
                    state.set_info(format!("Added proxy \"{name}\"."));
                }
                Err(e) => state.set_error(e),
            }
            Task::none()
        }
        Message::ToggleProxyEnabled(enabled) => {
            state.config.proxy.enabled = enabled;
            state.save_config();
            Task::none()
        }
        Message::SelectActiveProxy(id) => {
            state.config.proxy.active_id = id;
            state.save_config();
            Task::none()
        }
        Message::DeleteProxy(id) => {
            state.config.proxy.servers.retain(|s| s.id != id);
            state.config.proxy = state.config.proxy.clone().normalized();
            state.save_config();
            Task::none()
        }

        // ---------------- Rate Limits ----------------
        Message::RateIntervalChanged(v) => {
            state.rate_interval_input = v;
            Task::none()
        }
        Message::RateBurstChanged(v) => {
            state.rate_burst_input = v;
            Task::none()
        }
        Message::RateWorkersChanged(v) => {
            state.rate_workers_input = v;
            Task::none()
        }
        Message::BgPollSecsChanged(v) => {
            state.bg_poll_input = v;
            Task::none()
        }
        Message::MaxConcurrentChanged(v) => {
            state.max_concurrent_input = v;
            Task::none()
        }
        Message::SaveRateLimits => {
            if let Ok(ms) = state.rate_interval_input.trim().parse::<u64>() {
                state.config.rate.interval_ms = ms;
            }
            if let Ok(b) = state.rate_burst_input.trim().parse::<u32>() {
                state.config.rate.burst = b;
            }
            if let Ok(w) = state.rate_workers_input.trim().parse::<usize>() {
                state.config.rate.workers = w;
            }
            if let Ok(ps) = state.bg_poll_input.trim().parse::<u64>() {
                state.config.background_poll_secs = ps;
            }
            if let Ok(mc) = state.max_concurrent_input.trim().parse::<usize>() {
                state.config.max_concurrent_transfers = mc;
            }
            state.config.normalize();
            state.save_config();
            state.set_info("Saved rate limits and background polling settings.");
            Task::none()
        }

        // ---------------- Embedded Native Player ----------------
        Message::PlayerStreamReady { path, result } => {
            let matches_modal =
                matches!(&state.modal, ModalState::MediaPreview { node, .. } if node.path == path);
            if !matches_modal {
                return Task::none();
            }
            if let ModalState::MediaPreview { loading, error, .. } = &mut state.modal {
                *loading = false;
                if let Err(ref e) = result {
                    *error = Some(e.clone());
                }
            }
            match result {
                Ok(info) => {
                    if let Some(srv) = info.loopback {
                        state.loopback_stream = Some(srv);
                    }
                    state.player_stream_token = info.stream_token;
                    state.player_sub_cues = info.sub_cues;
                    state.player_sub_label = info.sub_label;
                    state.media_compat_hint = info.compat_hint.map(|r| (path.clone(), r));
                    let known_dur = match &state.modal {
                        ModalState::MediaPreview { node, .. } => node.duration_ms,
                        _ => None,
                    };
                    match telefiles_platform::EmbeddedPlayer::start(
                        info.source,
                        info.is_audio,
                        0,
                        state.player_speed,
                        known_dur,
                        state.player_volume_pct,
                        state.player_muted,
                    ) {
                        Ok(player) => {
                            state.player = Some(player);
                        }
                        Err(e) => {
                            if let ModalState::MediaPreview { error, .. } = &mut state.modal {
                                *error = Some(e.to_string());
                            }
                        }
                    }
                }
                Err(e) => state.set_error(e),
            }
            Task::none()
        }
        Message::PlayerTick => {
            if let Some(ref player) = state.player {
                if let Some(frame) = player.shared.latest_frame() {
                    state.player_frame = Some(iced::widget::image::Handle::from_rgba(
                        frame.width,
                        frame.height,
                        frame.rgba,
                    ));
                }
                if let Some(err) = player.shared.take_error() {
                    state.set_error(err);
                }
            }
            Task::none()
        }
        Message::PlayerTogglePause => {
            if let Some(old) = state.player.take() {
                if old.shared.is_ended() {
                    let src = old.source.clone();
                    let audio = old.is_audio_only;
                    let spd = old.speed;
                    let dur = old.shared.dur_ms();
                    old.stop();
                    if let Ok(p) = telefiles_platform::EmbeddedPlayer::start(
                        src,
                        audio,
                        0,
                        spd,
                        (dur > 0).then_some(dur),
                        state.player_volume_pct,
                        state.player_muted,
                    ) {
                        state.player = Some(p);
                    }
                } else {
                    old.toggle_pause();
                    state.player = Some(old);
                }
            }
            Task::none()
        }
        Message::PlayerSeek(target_ms) => {
            if let Some(old) = state.player.take() {
                let src = old.source.clone();
                let audio = old.is_audio_only;
                let spd = old.speed;
                let dur = old.shared.dur_ms();
                let was_paused = old.shared.is_paused();
                old.stop();
                if let Ok(p) = telefiles_platform::EmbeddedPlayer::start(
                    src,
                    audio,
                    target_ms.max(0.0) as u64,
                    spd,
                    (dur > 0).then_some(dur),
                    state.player_volume_pct,
                    state.player_muted,
                ) {
                    p.set_paused(was_paused);
                    state.player = Some(p);
                }
            }
            Task::none()
        }
        Message::PlayerJumpSecs(delta) => {
            let cur = state
                .player
                .as_ref()
                .map(|p| p.shared.pos_ms() as i64)
                .unwrap_or(0);
            let dur = state
                .player
                .as_ref()
                .map(|p| p.shared.dur_ms() as i64)
                .unwrap_or(i64::MAX);
            let next = (cur + delta * 1000).clamp(0, dur.max(0)) as f64;
            update(state, Message::PlayerSeek(next))
        }
        Message::PlayerVolumeChanged(val) => {
            let pct = val.clamp(0.0, 100.0).round() as u32;
            state.player_volume_pct = pct;
            if let Some(ref p) = state.player {
                p.set_volume_pct(pct);
            }
            Task::none()
        }
        Message::PlayerToggleMute => {
            state.player_muted = !state.player_muted;
            if let Some(ref p) = state.player {
                p.set_muted(state.player_muted);
            }
            Task::none()
        }
        Message::PlayerSpeedChanged(speed) => {
            state.player_speed = speed;
            if let Some(old) = state.player.take() {
                let src = old.source.clone();
                let audio = old.is_audio_only;
                let pos = old.shared.pos_ms();
                let dur = old.shared.dur_ms();
                let was_paused = old.shared.is_paused();
                old.stop();
                if let Ok(p) = telefiles_platform::EmbeddedPlayer::start(
                    src,
                    audio,
                    pos,
                    speed,
                    (dur > 0).then_some(dur),
                    state.player_volume_pct,
                    state.player_muted,
                ) {
                    p.set_paused(was_paused);
                    state.player = Some(p);
                }
            }
            Task::none()
        }
        Message::PlayerToggleSubtitles => {
            state.player_sub_enabled = !state.player_sub_enabled;
            Task::none()
        }
        Message::VlcStreamReady(res) => {
            match res {
                Ok((srv, _url)) => {
                    state.loopback_stream = Some(srv);
                    state.set_info("Streaming to VLC media player…");
                }
                Err(e) => state.set_error(e),
            }
            Task::none()
        }

        // ---------------- Video Conversion to MP4 ----------------
        Message::ConvertToMp4(node) => {
            if state.is_converting() {
                state.set_error("A video conversion is already running.");
                return Task::none();
            }
            let local_copy = state.offline.valid_local_copy(
                &state.paths.offline_dir,
                &node.drive_id,
                &node.path,
                &node.etag(),
                node.size,
            );
            let prov = active_provider(state, &node.drive_id);
            let temp_dir = state.paths.temp_dir.clone();
            let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let cancel_bg = Arc::clone(&cancel);
            let prog_arc = Arc::clone(&state.convert_progress);
            let stem = node
                .name
                .rsplit_once('.')
                .map(|(s, _)| s)
                .unwrap_or(&node.name)
                .to_string();
            let out_path = default_converted_dir().join(format!("{stem}.mp4"));
            let name_for_prog = node.name.clone();
            if let Ok(mut g) = prog_arc.lock() {
                *g = Some((name_for_prog.clone(), 0.0));
            }
            state.convert_cancel = Some(cancel);
            state.set_info(format!(
                "Converting \"{}\" to MP4 (H.264 + AAC)…",
                node.name
            ));
            Task::perform(
                async move {
                    let (input_path, cleanup_tmp) = if let Some(lp) = local_copy {
                        (lp, false)
                    } else if let Some(p) = prov
                        && p.status().state == telefiles_providers::ProviderState::Connected
                    {
                        let tmp =
                            temp_dir.join(format!("conv-{}-{}", uuid::Uuid::new_v4(), node.name));
                        let (_tx, rx) = watch::channel(false);
                        let pf = Arc::new(|_, _| {});
                        p.download_file(&node, &tmp, rx, pf)
                            .await
                            .map_err(|e| e.to_string())?;
                        (tmp, true)
                    } else {
                        return Err(
                            "Connect this drive or mark the video Offline before converting."
                                .into(),
                        );
                    };
                    let out_c = out_path.clone();
                    tokio::task::spawn_blocking(move || {
                        let r = convert_to_mp4(&input_path, &out_c, &cancel_bg, |pct| {
                            if let Ok(mut g) = prog_arc.lock() {
                                *g = Some((name_for_prog.clone(), pct));
                            }
                        });
                        if cleanup_tmp {
                            let _ = std::fs::remove_file(&input_path);
                        }
                        r.map(|()| out_c).map_err(|e| e.to_string())
                    })
                    .await
                    .unwrap_or_else(|e| Err(e.to_string()))
                },
                Message::ConvertDone,
            )
        }
        Message::ConvertCancel => {
            if let Some(cancel) = state.convert_cancel.take() {
                cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            }
            if let Ok(mut g) = state.convert_progress.lock() {
                *g = None;
            }
            state.set_info("Video conversion cancelled.");
            Task::none()
        }
        Message::ConvertDone(res) => {
            state.convert_cancel = None;
            if let Ok(mut g) = state.convert_progress.lock() {
                *g = None;
            }
            match res {
                Ok(out) => state.set_info(format!("Converted MP4 saved to {}", out.display())),
                Err(e) => {
                    if e != "Operation cancelled" {
                        state.set_error(e);
                    }
                }
            }
            Task::none()
        }

        // ---------------- Chromecast & DLNA TV Casting ----------------
        Message::OpenCastModal(node) => {
            state.stop_player();
            state.modal = ModalState::Cast { node };
            update(state, Message::CastScanDevices)
        }
        Message::CastScanDevices => {
            state.cast_scanning = true;
            Task::perform(
                async move { discover_cast_devices(Duration::from_secs(3)).await },
                Message::CastDevicesFound,
            )
        }
        Message::CastDevicesFound(list) => {
            state.cast_scanning = false;
            state.cast_devices = list;
            Task::none()
        }
        Message::CastStartOn(device) => {
            let Some(node) = (match &state.modal {
                ModalState::Cast { node } => Some(node.clone()),
                _ => None,
            }) else {
                return Task::none();
            };
            state.stop_cast();
            let local_copy = state.offline.valid_local_copy(
                &state.paths.offline_dir,
                &node.drive_id,
                &node.path,
                &node.etag(),
                node.size,
            );
            let sidecar = find_sidecar_subtitle(state, &node);
            let prov = active_provider(state, &node.drive_id);
            let subs_on = state.cast_subs_enabled;
            state.set_info(format!("Connecting to {}…", device.name));
            Task::perform(
                async move {
                    let lan_ip = local_ip_for(&device.ip)
                        .unwrap_or(std::net::IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));
                    let srv = Arc::new(
                        StreamServer::start_lan(lan_ip)
                            .await
                            .map_err(|e| e.to_string())?,
                    );
                    let sub_vtt = if subs_on
                        && let Some((snode, spath)) = sidecar
                        && let Ok(raw) = tokio::fs::read(&spath).await
                        && let Ok(cues) = parse_subtitles(&raw, &snode.name, 0)
                    {
                        Some(render_webvtt(&cues).into_bytes())
                    } else {
                        None
                    };
                    let source = if let Some(lp) = local_copy {
                        StreamSource::LocalFile {
                            path: lp,
                            mime: node.mime.clone(),
                            name: node.name.clone(),
                        }
                    } else if let Some(p) = prov
                        && p.status().state == telefiles_providers::ProviderState::Connected
                    {
                        StreamSource::ProviderRange {
                            provider: p,
                            node: node.clone(),
                        }
                    } else {
                        return Err("Download the file, mark it Offline, or connect this drive before casting.".into());
                    };
                    let (tok, media_url, sub_url) = srv.register(source, sub_vtt);
                    let sess = start_cast_session(device, node.name, media_url, node.mime, sub_url)
                        .map_err(|e| e.to_string())?;
                    Ok(crate::messages::CastHandles::new(srv, tok, sess))
                },
                Message::CastStarted,
            )
        }
        Message::CastStarted(res) => match res {
            Ok(handles) => {
                if let Some((srv, tok, sess)) = handles.take() {
                    state.cast_status = Some(sess.snapshot());
                    state.cast_stream = Some(srv);
                    state.cast_stream_token = Some(tok);
                    state.cast_session = Some(sess);
                }
                Task::none()
            }
            Err(e) => {
                state.set_error(e);
                Task::none()
            }
        },
        Message::CastPlay => {
            if let Some(ref s) = state.cast_session {
                s.send(telefiles_platform::CastCommand::Play);
            }
            Task::none()
        }
        Message::CastPause => {
            if let Some(ref s) = state.cast_session {
                s.send(telefiles_platform::CastCommand::Pause);
            }
            Task::none()
        }
        Message::CastStop => {
            state.stop_cast();
            state.set_info("Casting stopped.");
            Task::none()
        }
        Message::CastSeekSecs(secs) => {
            if let Some(ref s) = state.cast_session {
                s.send(telefiles_platform::CastCommand::Seek(secs.max(0.0)));
            }
            Task::none()
        }
        Message::CastVolumeChanged(vol) => {
            if let Some(ref s) = state.cast_session {
                s.send(telefiles_platform::CastCommand::SetVolume(vol));
            }
            Task::none()
        }
        Message::CastToggleMute => {
            let next = !state.cast_status.as_ref().is_some_and(|s| s.muted);
            if let Some(ref s) = state.cast_session {
                s.send(telefiles_platform::CastCommand::SetMuted(next));
            }
            Task::none()
        }
        Message::CastToggleSubtitles(on) => {
            state.cast_subs_enabled = on;
            if let Some(ref s) = state.cast_session {
                s.send(telefiles_platform::CastCommand::ToggleSubtitles(on));
            }
            Task::none()
        }

        // ---------------- Proxy Probe & Tool Download ----------------
        Message::TestProxy(id) => {
            let Some(srv) = state
                .config
                .proxy
                .servers
                .iter()
                .find(|s| s.id == id)
                .cloned()
            else {
                return Task::none();
            };
            state.proxy_probing.insert(id.clone());
            Task::perform(
                async move {
                    let res = probe_proxy(&srv, Duration::from_secs(8)).await;
                    (id, res)
                },
                |(id, res)| Message::ProxyTested {
                    id,
                    status: res.status,
                    latency_ms: res.latency_ms,
                    detail: res.detail,
                },
            )
        }
        Message::ProxyTested {
            id,
            status,
            latency_ms,
            detail,
        } => {
            state.proxy_probing.remove(&id);
            state
                .proxy_probe_results
                .insert(id, (status, latency_ms, detail.clone()));
            if matches!(status, telefiles_providers::ProxyProbeStatus::Unreachable) {
                state.set_error(format!("Proxy test failed: {detail}"));
            } else {
                state.set_info(format!("Proxy test: {detail} ({latency_ms} ms)"));
            }
            Task::none()
        }
        Message::DownloadRclone => {
            state.rclone_downloading = true;
            let data_dir = state.paths.data_dir.clone();
            state.set_info("Downloading official rclone (SHA-256 verified)…");
            Task::perform(
                async move {
                    download_official_rclone(&data_dir)
                        .await
                        .map_err(|e| e.to_string())
                },
                Message::DownloadRcloneDone,
            )
        }
        Message::DownloadRcloneDone(res) => {
            state.rclone_downloading = false;
            match res {
                Ok(path) => {
                    state.rclone_found = Some(path.clone());
                    state.set_info(format!("Installed verified rclone at {}", path.display()));
                }
                Err(e) => state.set_error(format!("Could not install rclone: {e}")),
            }
            Task::none()
        }
        Message::OpenMountDriverHelp => {
            let _ = open_url(mount_driver_help_url());
            Task::none()
        }
    }
}

fn view(state: &TeleFilesState) -> Element<'_, Message> {
    let p = state.palette();

    let banner: Element<'_, Message> = if let Some(ref b) = state.banner {
        let (bg, fg) = if b.is_error {
            (p.danger_soft, p.danger)
        } else {
            (p.accent_soft, p.accent)
        };
        container(
            row![
                text(b.text.clone()).size(12).color(fg).width(Length::Fill),
                button(text("✕").size(11).color(fg))
                    .padding([2, 6])
                    .style(theme::nav_btn(p, false))
                    .on_press(Message::DismissBanner),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .padding([8, 14])
        .width(Length::Fill)
        .style(move |_| iced::widget::container::Style {
            background: Some(bg.into()),
            border: iced::Border {
                radius: 8.0.into(),
                color: fg,
                width: 1.0,
            },
            ..Default::default()
        })
        .into()
    } else {
        space::vertical().height(Length::Fixed(0.0)).into()
    };

    let main_body: Element<'_, Message> = match state.active_section {
        ActiveSection::Drive
        | ActiveSection::Favorites
        | ActiveSection::Offline
        | ActiveSection::Trash => {
            if state.config.show_inspector && state.window_live_width >= 940.0 {
                row![ui::browser::view(state, p), ui::inspector::view(state, p)]
                    .spacing(12)
                    .height(Length::Fill)
                    .into()
            } else {
                ui::browser::view(state, p)
            }
        }
        ActiveSection::Transfers => ui::transfers::view(state, p),
        ActiveSection::Sync => ui::sync_view::view(state, p),
        ActiveSection::Encryption => ui::encryption::view(state, p),
        ActiveSection::Settings => ui::settings::view(state, p),
    };

    let workspace = column![ui::toolbar::view(state, p), banner, main_body]
        .spacing(12)
        .padding(14)
        .width(Length::Fill)
        .height(Length::Fill);

    let base = container(
        row![ui::sidebar::view(state, p), workspace]
            .width(Length::Fill)
            .height(Length::Fill),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .style(theme::app_bg(p));

    if let Some(modal) = ui::modals::view(state, p) {
        stack![base, modal].into()
    } else {
        base.into()
    }
}
