use crate::messages::{Message, SettingsTab};
use crate::state::TeleFilesState;
use crate::theme::{self, Palette};
use iced::widget::{
    button, checkbox, column, container, pick_list, qr_code, row, rule, scrollable, space, text,
    text_input,
};
use iced::{Alignment, Element, Length};
use telefiles_core::cache::{VALID_THUMB_LIMITS_MB, VALID_VFS_AGES, VALID_VFS_SIZES};
use telefiles_core::config::ThemePreference;
use telefiles_core::format_bytes;
use telefiles_core::i18n::Language;
use telefiles_core::proxy::ProxyKind;
use telefiles_providers::StorageProvider;

pub fn view(state: &TeleFilesState, p: Palette) -> Element<'_, Message> {
    let tabs = row![
        tab_btn(
            "Accounts",
            state.settings_tab == SettingsTab::Accounts,
            Message::SetSettingsTab(SettingsTab::Accounts),
            p
        ),
        tab_btn(
            "Mounts",
            state.settings_tab == SettingsTab::Mounts,
            Message::SetSettingsTab(SettingsTab::Mounts),
            p
        ),
        tab_btn(
            "Cache",
            state.settings_tab == SettingsTab::Cache,
            Message::SetSettingsTab(SettingsTab::Cache),
            p
        ),
        tab_btn(
            "Proxy",
            state.settings_tab == SettingsTab::Proxy,
            Message::SetSettingsTab(SettingsTab::Proxy),
            p
        ),
        tab_btn(
            "Rate Limits",
            state.settings_tab == SettingsTab::RateLimits,
            Message::SetSettingsTab(SettingsTab::RateLimits),
            p
        ),
        tab_btn(
            "General",
            state.settings_tab == SettingsTab::General,
            Message::SetSettingsTab(SettingsTab::General),
            p
        ),
        tab_btn(
            "About & Safety",
            state.settings_tab == SettingsTab::About,
            Message::SetSettingsTab(SettingsTab::About),
            p
        ),
    ]
    .spacing(4);

    let body: Element<'_, Message> = match state.settings_tab {
        SettingsTab::Accounts => accounts_tab(state, p),
        SettingsTab::Mounts => mounts_tab(state, p),
        SettingsTab::Cache => cache_tab(state, p),
        SettingsTab::Proxy => proxy_tab(state, p),
        SettingsTab::RateLimits => rate_tab(state, p),
        SettingsTab::General => general_tab(state, p),
        SettingsTab::About => about_tab(state, p),
    };

    container(
        column![
            tabs,
            rule::horizontal(1),
            scrollable(body)
                .height(Length::Fill)
                .style(theme::clean_scroll(p)),
        ]
        .spacing(12)
        .padding(18),
    )
    .width(Length::Fill)
    .height(Length::Fill)
    .style(theme::card_style(p))
    .into()
}

fn tab_btn(label: &str, active: bool, msg: Message, p: Palette) -> Element<'static, Message> {
    button(
        text(label.to_string())
            .size(12)
            .color(if active { p.accent } else { p.text_muted }),
    )
    .padding([6, 12])
    .style(theme::nav_btn(p, active))
    .on_press(msg)
    .into()
}

fn accounts_tab<'a>(state: &'a TeleFilesState, p: Palette) -> Element<'a, Message> {
    let mut tg_col = column![
        row![
            text("Telegram (Native MTProto via grammers)").size(15).color(p.text),
            space::horizontal(),
            container(
                text(if state.tg_connected { "Connected" } else { "Disconnected" })
                    .size(11)
                    .color(if state.tg_connected { p.success } else { p.text_muted }),
            )
            .padding([2, 8])
            .style(theme::pill_style(
                if state.tg_connected { p.success_soft } else { p.surface_alt },
                if state.tg_connected { p.success } else { p.text_muted },
            )),
        ]
        .align_y(Alignment::Center),
        text("Create your own api_id and api_hash at https://my.telegram.org. TeleFiles ships with no embedded credentials; secrets stay only on this computer.")
            .size(12)
            .color(p.text_muted),
        row![
            text_input("api_id (integer)", &state.tg_api_id_input)
                .on_input(Message::TgApiIdChanged)
                .padding([7, 10])
                .width(Length::Fixed(180.0))
                .style(theme::input_style(p)),
            text_input("api_hash", &state.tg_api_hash_input)
                .on_input(Message::TgApiHashChanged)
                .secure(true)
                .padding([7, 10])
                .width(Length::Fill)
                .style(theme::input_style(p)),
            button(text("Connect").size(12).color(iced::Color::WHITE))
                .padding([7, 14])
                .style(theme::primary_btn(p))
                .on_press(Message::TgConnect),
        ]
        .spacing(8),
        row![
            button(text("Generate QR Login").size(12))
                .padding([6, 12])
                .style(theme::secondary_btn(p))
                .on_press(Message::TgRequestQr),
            button(text("Discover Drives").size(12))
                .padding([6, 12])
                .style(theme::secondary_btn(p))
                .on_press(Message::TgRefreshChannels),
            button(text("New Drive Channel").size(12))
                .padding([6, 12])
                .style(theme::secondary_btn(p))
                .on_press(Message::OpenNewTelegramDriveModal),
            button(text("Disconnect").size(12))
                .padding([6, 12])
                .style(theme::danger_btn(p))
                .on_press(Message::TgDisconnect),
        ]
        .spacing(8),
        row![
            text_input("Phone (+15551234567)", &state.tg_phone_input)
                .on_input(Message::TgPhoneChanged)
                .padding([7, 10])
                .width(Length::Fixed(228.0))
                .style(theme::input_style(p)),
            button(text("Send Code").size(12))
                .padding([7, 12])
                .style(theme::secondary_btn(p))
                .on_press(Message::TgSendPhoneCode),
            text_input("Login code", &state.tg_code_input)
                .on_input(Message::TgCodeChanged)
                .padding([7, 10])
                .width(Length::Fixed(120.0))
                .style(theme::input_style(p)),
            button(text("Sign In").size(12))
                .padding([7, 12])
                .style(theme::secondary_btn(p))
                .on_press(Message::TgSubmitCode),
        ]
        .spacing(8),
    ]
    .spacing(10);

    if state.tg_awaiting_2fa {
        tg_col = tg_col.push(
            row![
                text_input("2FA cloud password", &state.tg_password_input)
                    .on_input(Message::TgPasswordChanged)
                    .secure(true)
                    .padding([7, 10])
                    .width(Length::Fixed(260.0))
                    .style(theme::input_style(p)),
                button(text("Verify 2FA").size(12).color(iced::Color::WHITE))
                    .padding([7, 12])
                    .style(theme::primary_btn(p))
                    .on_press(Message::TgSubmit2fa),
            ]
            .spacing(8),
        );
    }

    if let Some(ref data) = state.tg_qr_data {
        tg_col = tg_col.push(
            container(
                column![
                    text("Scan this QR code in Telegram -> Settings -> Devices")
                        .size(12)
                        .color(p.text),
                    qr_code(data).cell_size(4),
                ]
                .spacing(6)
                .align_x(Alignment::Center),
            )
            .padding(12)
            .style(theme::card_style(p)),
        );
    }

    let gd_status = state.gdrive.status();
    let mut gd_col = column![
        row![
            text("Google Drive (API v3 · Incremental Delta Sync)").size(15).color(p.text),
            space::horizontal(),
            text(gd_status.message).size(11).color(p.text_muted),
        ]
        .align_y(Alignment::Center),
        text("Provide your Google Cloud Desktop OAuth Client ID and Client Secret, then click Start OAuth Login to sign in automatically in your browser (PKCE + local loopback callback). You can also import an existing rclone.conf.")
            .size(12)
            .color(p.text_muted),
        row![
            text_input("Google OAuth Client ID", &state.gd_client_id_input)
                .on_input(Message::GdClientIdChanged)
                .padding([7, 10])
                .width(Length::FillPortion(2))
                .style(theme::input_style(p)),
            text_input("Google OAuth Client Secret", &state.gd_client_secret_input)
                .on_input(Message::GdClientSecretChanged)
                .secure(true)
                .padding([7, 10])
                .width(Length::FillPortion(2))
                .style(theme::input_style(p)),
            button(text("Save Keys").size(12).color(iced::Color::WHITE))
                .padding([7, 12])
                .style(theme::primary_btn(p))
                .on_press(Message::GdSaveCredentials),
        ]
        .spacing(8),
        row![
            button(text("Start OAuth Login").size(12))
                .padding([6, 12])
                .style(theme::secondary_btn(p))
                .on_press(Message::GdStartOAuth),
            button(text("Import rclone.conf…").size(12))
                .padding([6, 12])
                .style(theme::secondary_btn(p))
                .on_press(Message::GdImportRclonePath),
            button(text("Disconnect").size(12))
                .padding([6, 12])
                .style(theme::danger_btn(p))
                .on_press(Message::GdDisconnect),
        ]
        .spacing(8),
    ]
    .spacing(10);

    if let Some(ref url) = state.gd_oauth_url {
        gd_col = gd_col.push(
            column![
                text("Waiting for Google sign-in callback on 127.0.0.1… (or paste the code manually below for headless setups).")
                    .size(11)
                    .color(p.accent),
                row![
                    text_input("Paste OAuth authorization code (fallback)", &state.gd_oauth_code_input)
                        .on_input(Message::GdOAuthCodeChanged)
                        .padding([7, 10])
                        .width(Length::Fill)
                        .style(theme::input_style(p)),
                    button(text("Exchange Code").size(12).color(iced::Color::WHITE))
                        .padding([7, 12])
                        .style(theme::primary_btn(p))
                        .on_press(Message::GdExchangeCode),
                    button(text("Open URL").size(12))
                        .padding([7, 12])
                        .style(theme::secondary_btn(p))
                        .on_press(Message::OpenExternalUrl(url.clone())),
                    button(text("Cancel").size(12))
                        .padding([7, 12])
                        .style(theme::danger_btn(p))
                        .on_press(Message::GdCancelOAuth),
                ]
                .spacing(8),
            ]
            .spacing(6),
        );
    }

    column![
        container(tg_col)
            .padding(16)
            .width(Length::Fill)
            .style(theme::card_style(p)),
        container(gd_col)
            .padding(16)
            .width(Length::Fill)
            .style(theme::card_style(p)),
    ]
    .spacing(12)
    .into()
}

fn mounts_tab<'a>(state: &'a TeleFilesState, p: Palette) -> Element<'a, Message> {
    let rclone_status = match state.rclone_found {
        Some(ref path) => format!("rclone found: {}", path.display()),
        None => {
            "rclone not found on PATH or vendor/ — install rclone to enable system-drive mounting."
                .into()
        }
    };
    let driver_status = match state.mount_driver_error {
        Some(ref err) => err.clone(),
        None => "Platform mount driver available (FUSE3 / macFUSE / WinFsp).".into(),
    };

    let mut col = column![
        container(
            column![
                text("System Drive Mounting").size(15).color(p.text),
                text(rclone_status).size(12).color(if state.rclone_found.is_some() { p.success } else { p.warning }),
                text(driver_status).size(12).color(if state.mount_driver_error.is_none() { p.success } else { p.warning }),
                text("TeleFiles manages rclone child processes safely, holds back dirty unfinished uploads before mounting, cleans dead FUSE mounts (ENOTCONN), and unmounts cleanly on exit.")
                    .size(12)
                    .color(p.text_muted),
                row![
                    if state.rclone_found.is_none() {
                        button(text(if state.rclone_downloading { "Downloading rclone…" } else { "Download rclone" }).size(12).color(iced::Color::WHITE))
                            .padding([6, 12])
                            .style(theme::primary_btn(p))
                            .on_press_maybe((!state.rclone_downloading).then_some(Message::DownloadRclone))
                    } else {
                        button(text("Re-download rclone").size(12))
                            .padding([6, 12])
                            .style(theme::secondary_btn(p))
                            .on_press_maybe((!state.rclone_downloading).then_some(Message::DownloadRclone))
                    },
                    button(text("Install Mount Driver…").size(12))
                        .padding([6, 12])
                        .style(theme::secondary_btn(p))
                        .on_press(Message::OpenMountDriverHelp),
                    button(text("Clean Up Orphan Mounts").size(12))
                        .padding([6, 12])
                        .style(theme::secondary_btn(p))
                        .on_press(Message::CleanupOrphanMounts),
                ]
                .spacing(8),
            ]
            .spacing(8),
        )
        .padding(16)
        .width(Length::Fill)
        .style(theme::card_style(p)),
    ]
    .spacing(10);

    for d in &state.drives {
        let did = d.descriptor.id.clone();
        let draft = state
            .mount_drafts
            .get(&did)
            .cloned()
            .unwrap_or_else(|| "auto".into());
        let is_mounted = state.active_mounts.contains_key(&did);
        let did_for_input = did.clone();
        let btn = if is_mounted {
            button(text("Unmount").size(12))
                .padding([6, 12])
                .style(theme::danger_btn(p))
                .on_press(Message::UnmountDrive(did))
        } else {
            button(text("Mount").size(12).color(iced::Color::WHITE))
                .padding([6, 12])
                .style(theme::primary_btn(p))
                .on_press(Message::MountDrive(did))
        };
        col = col.push(
            container(
                row![
                    text(d.descriptor.label.clone())
                        .size(13)
                        .color(p.text)
                        .width(Length::Fixed(180.0)),
                    text_input("auto (or path / T:)", &draft)
                        .on_input(move |v| Message::MountPointChanged(did_for_input.clone(), v))
                        .padding([6, 10])
                        .width(Length::Fill)
                        .style(theme::input_style(p)),
                    btn,
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            )
            .padding(12)
            .width(Length::Fill)
            .style(theme::card_style(p)),
        );
    }
    col.into()
}

fn cache_tab<'a>(state: &'a TeleFilesState, p: Palette) -> Element<'a, Message> {
    let cs = &state.cache_stats;
    let sizes: Vec<String> = VALID_VFS_SIZES.iter().map(|s| (*s).to_string()).collect();
    let ages: Vec<String> = VALID_VFS_AGES.iter().map(|s| (*s).to_string()).collect();
    let thumb_opts: Vec<u64> = VALID_THUMB_LIMITS_MB.to_vec();
    let (off_bytes, off_files) = state.offline.usage(&state.paths.offline_dir);

    container(
        column![
            text("Cache & Offline Storage").size(15).color(p.text),
            text(format!(
                "Read cache (rclone + previews): {}   |   Pending uploads (protected): {} ({} file(s))",
                format_bytes(cs.read_cache_bytes),
                format_bytes(cs.pending_upload_bytes),
                cs.pending_upload_files
            ))
            .size(12)
            .color(p.text),
            text(format!(
                "Thumbnails: {} ({} file(s))   |   Temp orphans: {}   |   Offline copies: {} ({} file(s))",
                format_bytes(cs.thumbnails_bytes),
                cs.thumbnails_files,
                format_bytes(cs.temp_bytes),
                format_bytes(off_bytes),
                off_files
            ))
            .size(12)
            .color(p.text_muted),
            row![
                text("VFS Max Size:").size(12).color(p.text_muted),
                pick_list(sizes, Some(state.config.cache.vfs_max_size.clone()), Message::CacheMaxSizeChanged),
                text("VFS Max Age:").size(12).color(p.text_muted),
                pick_list(ages, Some(state.config.cache.vfs_max_age.clone()), Message::CacheMaxAgeChanged),
                text("Thumbnails Limit (MiB, 0=keep):").size(12).color(p.text_muted),
                pick_list(thumb_opts, Some(state.config.cache.thumbnails_max_mb), Message::CacheThumbLimitChanged),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            row![
                button(text("Clear Read Cache").size(12))
                    .padding([7, 12])
                    .style(theme::secondary_btn(p))
                    .on_press(Message::ClearReadCache),
                button(text("Clean Temp Orphans").size(12))
                    .padding([7, 12])
                    .style(theme::secondary_btn(p))
                    .on_press(Message::CleanTempOrphans),
                button(text("Delete Thumbnails").size(12))
                    .padding([7, 12])
                    .style(theme::secondary_btn(p))
                    .on_press(Message::ClearThumbnails),
                button(text("Delete Offline Copies").size(12))
                    .padding([7, 12])
                    .style(theme::danger_btn(p))
                    .on_press(Message::OpenClearOfflineModal),
            ]
            .spacing(8),
        ]
        .spacing(12),
    )
    .padding(16)
    .width(Length::Fill)
    .style(theme::card_style(p))
    .into()
}

fn proxy_tab<'a>(state: &'a TeleFilesState, p: Palette) -> Element<'a, Message> {
    let mut col = column![
        text("Telegram Proxy").size(15).color(p.text),
        text("Only Telegram traffic uses this proxy. SOCKS5, HTTP CONNECT, and MTProto (16-byte standard & 'dd' padded) connect natively via an authenticated loopback bridge. Fake-TLS MTProto ('ee...' secrets) is rejected.")
            .size(12)
            .color(p.text_muted),
        checkbox(state.config.proxy.enabled)
            .label("Route Telegram connections through the active proxy")
            .on_toggle(Message::ToggleProxyEnabled),
        row![
            text_input("Paste tg://proxy, tg://socks, or https://t.me/socks link", &state.proxy_draft.link_input)
                .on_input(Message::ProxyLinkInputChanged)
                .padding([7, 10])
                .width(Length::Fill)
                .style(theme::input_style(p)),
            button(text("Import Link").size(12).color(iced::Color::WHITE))
                .padding([7, 12])
                .style(theme::primary_btn(p))
                .on_press(Message::ParseAndAddProxyLink),
        ]
        .spacing(8),
        row![
            pick_list(vec![ProxyKind::Socks5, ProxyKind::Http, ProxyKind::Mtproto], Some(state.proxy_draft.kind), Message::ProxyKindChanged),
            text_input("Label", &state.proxy_draft.name).on_input(Message::ProxyNameChanged).padding([6, 8]).width(Length::Fixed(120.0)).style(theme::input_style(p)),
            text_input("Host", &state.proxy_draft.host).on_input(Message::ProxyHostChanged).padding([6, 8]).width(Length::Fill).style(theme::input_style(p)),
            text_input("Port", &state.proxy_draft.port).on_input(Message::ProxyPortChanged).padding([6, 8]).width(Length::Fixed(72.0)).style(theme::input_style(p)),
            button(text("Add").size(12)).padding([6, 12]).style(theme::secondary_btn(p)).on_press(Message::AddManualProxy),
        ]
        .spacing(8),
        if state.proxy_draft.kind == ProxyKind::Mtproto {
            row![
                text_input("MTProto hex secret (32 hex or dd+32 hex; fake-TLS ee... rejected)", &state.proxy_draft.secret)
                    .on_input(Message::ProxySecretChanged)
                    .padding([6, 8])
                    .width(Length::Fill)
                    .style(theme::input_style(p)),
            ]
            .spacing(8)
        } else {
            row![
                text_input("Username (optional)", &state.proxy_draft.user)
                    .on_input(Message::ProxyUserChanged)
                    .padding([6, 8])
                    .width(Length::Fill)
                    .style(theme::input_style(p)),
                text_input("Password (optional)", &state.proxy_draft.pass)
                    .on_input(Message::ProxyPassChanged)
                    .secure(true)
                    .padding([6, 8])
                    .width(Length::Fill)
                    .style(theme::input_style(p)),
            ]
            .spacing(8)
        },
    ]
    .spacing(10);

    for s in &state.config.proxy.servers {
        let active = state.config.proxy.active_id == s.id;
        let probing = state.proxy_probing.contains(&s.id);
        let probe_badge: Element<'a, Message> = if probing {
            container(text("Testing…").size(10).color(p.accent))
                .padding([3, 7])
                .style(theme::pill_style(p.accent_soft, p.accent))
                .into()
        } else if let Some((status, ms, _detail)) = state.proxy_probe_results.get(&s.id) {
            let (label, fg, bg) = match status {
                telefiles_providers::ProxyProbeStatus::Responded => {
                    (format!("Responded · {ms} ms"), p.success, p.surface_alt)
                }
                telefiles_providers::ProxyProbeStatus::Reachable => {
                    (format!("Reachable · {ms} ms"), p.warning, p.orange_soft)
                }
                telefiles_providers::ProxyProbeStatus::Unreachable => {
                    ("Unreachable".into(), p.danger, p.surface_alt)
                }
            };
            container(text(label).size(10).color(fg))
                .padding([3, 7])
                .style(theme::pill_style(bg, fg))
                .into()
        } else {
            text("").size(10).into()
        };
        col = col.push(
            container(
                row![
                    text(format!(
                        "[{}] {} ({}:{})",
                        s.kind,
                        s.display_name(),
                        s.host,
                        s.port
                    ))
                    .size(12)
                    .color(p.text)
                    .width(Length::Fill),
                    probe_badge,
                    button(text(if probing { "…" } else { "Test" }).size(11))
                        .padding([4, 9])
                        .style(theme::secondary_btn(p))
                        .on_press_maybe((!probing).then_some(Message::TestProxy(s.id.clone()))),
                    button(text(if active { "Active" } else { "Use" }).size(11))
                        .padding([4, 9])
                        .style(theme::nav_btn(p, active))
                        .on_press(Message::SelectActiveProxy(s.id.clone())),
                    button(text("Delete").size(11))
                        .padding([4, 9])
                        .style(theme::danger_btn(p))
                        .on_press(Message::DeleteProxy(s.id.clone())),
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .padding(10)
            .width(Length::Fill)
            .style(theme::card_style(p)),
        );
    }

    container(col)
        .padding(16)
        .width(Length::Fill)
        .style(theme::card_style(p))
        .into()
}

fn rate_tab<'a>(state: &'a TeleFilesState, p: Palette) -> Element<'a, Message> {
    container(
        column![
            text("Rate Limits & Background Activity").size(15).color(p.text),
            text("Token-bucket throttling protects your Telegram account from FloodWait limits. Background polling is conservative and cancellable.")
                .size(12)
                .color(p.text_muted),
            row![
                text("RPC Interval (ms):").size(12).color(p.text_muted).width(Length::Fixed(150.0)),
                text_input("50", &state.rate_interval_input).on_input(Message::RateIntervalChanged).padding([6, 10]).width(Length::Fixed(120.0)).style(theme::input_style(p)),
                text("Burst tokens:").size(12).color(p.text_muted).width(Length::Fixed(110.0)),
                text_input("10", &state.rate_burst_input).on_input(Message::RateBurstChanged).padding([6, 10]).width(Length::Fixed(120.0)).style(theme::input_style(p)),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
            row![
                text("Workers (1-16):").size(12).color(p.text_muted).width(Length::Fixed(150.0)),
                text_input("4", &state.rate_workers_input).on_input(Message::RateWorkersChanged).padding([6, 10]).width(Length::Fixed(120.0)).style(theme::input_style(p)),
                text("Poll interval (s, 0=off):").size(12).color(p.text_muted).width(Length::Fixed(150.0)),
                text_input("60", &state.bg_poll_input).on_input(Message::BgPollSecsChanged).padding([6, 10]).width(Length::Fixed(120.0)).style(theme::input_style(p)),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
            row![
                text("Max concurrent transfers:").size(12).color(p.text_muted).width(Length::Fixed(180.0)),
                text_input("2", &state.max_concurrent_input).on_input(Message::MaxConcurrentChanged).padding([6, 10]).width(Length::Fixed(120.0)).style(theme::input_style(p)),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
            button(text("Save Limits").size(12).color(iced::Color::WHITE))
                .padding([7, 14])
                .style(theme::primary_btn(p))
                .on_press(Message::SaveRateLimits),
        ]
        .spacing(12),
    )
    .padding(16)
    .width(Length::Fill)
    .style(theme::card_style(p))
    .into()
}

fn general_tab<'a>(state: &'a TeleFilesState, p: Palette) -> Element<'a, Message> {
    let mut col = column![
        container(
            column![
                text("Appearance & Language").size(15).color(p.text),
                row![
                    text("Language:")
                        .size(12)
                        .color(p.text_muted)
                        .width(Length::Fixed(100.0)),
                    pick_list(
                        Language::ALL,
                        Some(state.config.language),
                        Message::SetLanguage
                    ),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
                row![
                    text("Theme:")
                        .size(12)
                        .color(p.text_muted)
                        .width(Length::Fixed(100.0)),
                    button(text("Light").size(12))
                        .padding([5, 12])
                        .style(theme::nav_btn(
                            p,
                            state.config.theme == ThemePreference::Light
                        ))
                        .on_press(Message::SetThemePreference(ThemePreference::Light)),
                    button(text("Dark").size(12))
                        .padding([5, 12])
                        .style(theme::nav_btn(
                            p,
                            state.config.theme == ThemePreference::Dark
                        ))
                        .on_press(Message::SetThemePreference(ThemePreference::Dark)),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
                checkbox(state.autostart_enabled)
                    .label("Launch TeleFiles automatically when signing in")
                    .on_toggle(Message::ToggleAutostart),
                row![
                    text("Custom VLC path:").size(12).color(p.text_muted),
                    text_input("Auto-detect VLC on PATH", &state.config.external_vlc_path)
                        .on_input(Message::VlcPathChanged)
                        .padding([6, 10])
                        .width(Length::Fill)
                        .style(theme::input_style(p)),
                    button(text("Save").size(12))
                        .padding([6, 12])
                        .style(theme::primary_btn(p))
                        .on_press(Message::SaveGeneralSettings),
                ]
                .spacing(8)
                .align_y(Alignment::Center),
            ]
            .spacing(12),
        )
        .padding(16)
        .width(Length::Fill)
        .style(theme::card_style(p)),
    ]
    .spacing(12);

    let mig_card = container(
        column![
            text("Import Existing Teldra Data (Non-Destructive)").size(15).color(p.text),
            text(match state.teldra_detected {
                Some(ref dir) => format!("Detected Teldra folder: {}. Source files are read-only and never modified or deleted. Existing TeleFiles data is backed up before copying.", dir.display()),
                None => "No existing Teldra data folder detected in standard OS locations.".into(),
            })
            .size(12)
            .color(p.text_muted),
            row![
                button(text("Import with Backup").size(12))
                    .padding([6, 12])
                    .style(theme::secondary_btn(p))
                    .on_press(Message::RunTeldraMigration),
                if state.last_backup_dir.is_some() {
                    button(text("Rollback Last Migration").size(12))
                        .padding([6, 12])
                        .style(theme::danger_btn(p))
                        .on_press(Message::RollbackLastMigration)
                } else {
                    button(text("No Backup Available").size(12))
                        .padding([6, 12])
                        .style(theme::secondary_btn(p))
                },
            ]
            .spacing(8),
        ]
        .spacing(10),
    )
    .padding(16)
    .width(Length::Fill)
    .style(theme::card_style(p));

    col = col.push(mig_card);
    col.into()
}

fn about_tab<'a>(state: &'a TeleFilesState, p: Palette) -> Element<'a, Message> {
    let caps = &state.capabilities;
    container(
        column![
            text(format!("TeleFiles v{}", env!("CARGO_PKG_VERSION"))).size(17).color(p.text),
            text("Built in Rust with Iced 0.14 (tiny-skia native renderer). No Electron, WebView, Node.js, or embedded browser.")
                .size(12)
                .color(p.accent),
            text("Independent open-source project. Not affiliated with, sponsored by, or endorsed by Telegram FZ-LLC, Google LLC, Teldra, or TeleDrive.")
                .size(12)
                .color(p.text_muted),
            rule::horizontal(1),
            text("Diagnostics").size(14).color(p.text),
            text(format!("Data directory: {}", state.paths.data_dir.display())).size(12).color(p.text_muted),
            text(format!("Secret backend: {}", state.secret_backend)).size(12).color(p.text_muted),
            text(format!("FFmpeg: {}", caps.ffmpeg.as_deref().unwrap_or("not installed (optional)"))).size(12).color(p.text_muted),
            text(format!("ffprobe: {}", caps.ffprobe.as_deref().unwrap_or("not installed (optional)"))).size(12).color(p.text_muted),
            text(format!("VLC: {}", caps.vlc.as_deref().unwrap_or("not installed (optional)"))).size(12).color(p.text_muted),
            text(format!("rclone: {}", state.rclone_found.as_ref().map(|d| d.display().to_string()).unwrap_or_else(|| "not installed (optional)".into()))).size(12).color(p.text_muted),
            rule::horizontal(1),
            text("Backup Caveats & Limitations").size(14).color(p.orange),
            text("• Telegram-backed drives are NOT a standalone backup: deleting the private channel, its messages, or losing your Telegram account permanently destroys the files.")
                .size(12)
                .color(p.text_muted),
            text("• Losing your encryption key or recovery passphrase makes encrypted files permanently unrecoverable.")
                .size(12)
                .color(p.text_muted),
            text("• Always keep originals elsewhere. Avoid running databases, VM disks, or live Git repos directly from network drives.")
                .size(12)
                .color(p.text_muted),
            text("• Accessibility note: Iced 0.14 supports keyboard focus, high contrast, and clear labels, though native AccessKit screen-reader trees are still maturing.")
                .size(12)
                .color(p.text_muted),
        ]
        .spacing(8),
    )
    .padding(16)
    .width(Length::Fill)
    .style(theme::card_style(p))
    .into()
}
