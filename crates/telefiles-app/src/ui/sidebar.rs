use crate::icons;
use crate::messages::{ActiveSection, Message};
use crate::state::TeleFilesState;
use crate::theme::{self, Palette};
use iced::widget::{button, column, container, row, rule, scrollable, space, text, tooltip};
use iced::{Alignment, Element, Length};
use telefiles_core::format_bytes;
use telefiles_core::index::DriveKind;
use telefiles_providers::ProviderState;

pub fn view(state: &TeleFilesState, p: Palette) -> Element<'_, Message> {
    let t = state.config.language.strings();

    // Brand Header (original TeleFiles logo + name, never copies Telegram branding)
    let brand = row![
        icons::logo(32.0),
        column![
            text("TeleFiles").size(17).color(p.text),
            text("Native Rust Client").size(11).color(p.text_muted),
        ]
        .spacing(1),
    ]
    .spacing(10)
    .align_y(Alignment::Center);

    // Quick Views
    let fav_count: usize = state.indices.values().map(|i| i.stats().favorites).sum();
    let trash_count: usize = state.indices.values().map(|i| i.stats().trashed).sum();
    let quick = column![
        section_label("LIBRARY", p),
        nav_item(
            icons::star(
                16.0,
                if state.active_section == ActiveSection::Favorites {
                    p.accent
                } else {
                    p.text_muted
                },
                false
            ),
            t.favorites,
            if fav_count > 0 {
                Some(fav_count.to_string())
            } else {
                None
            },
            state.active_section == ActiveSection::Favorites,
            Message::SelectSection(ActiveSection::Favorites),
            p,
        ),
        nav_item(
            icons::pin(
                16.0,
                if state.active_section == ActiveSection::Offline {
                    p.accent
                } else {
                    p.text_muted
                }
            ),
            t.offline,
            None,
            state.active_section == ActiveSection::Offline,
            Message::SelectSection(ActiveSection::Offline),
            p,
        ),
        nav_item(
            icons::trash(
                16.0,
                if state.active_section == ActiveSection::Trash {
                    p.accent
                } else {
                    p.text_muted
                }
            ),
            t.trash,
            if trash_count > 0 {
                Some(trash_count.to_string())
            } else {
                None
            },
            state.active_section == ActiveSection::Trash,
            Message::SelectSection(ActiveSection::Trash),
            p,
        ),
    ]
    .spacing(3);

    // Drives list
    let mut drives_col = column![
        row![
            section_label(t.drives, p),
            space::horizontal(),
            tooltip(
                button(text("+").size(14).color(p.accent))
                    .padding([1, 6])
                    .style(theme::nav_btn(p, false))
                    .on_press(Message::OpenNewTelegramDriveModal),
                container(text("Create new Telegram drive").size(11).color(p.text))
                    .padding([4, 8])
                    .style(theme::tooltip_style(p)),
                tooltip::Position::Right,
            )
            .gap(6.0),
        ]
        .align_y(Alignment::Center)
    ]
    .spacing(3);

    for d in &state.drives {
        let is_selected = state.active_section == ActiveSection::Drive
            && state.active_drive_id == d.descriptor.id;
        let dot_color = match d.status.state {
            ProviderState::Connected => p.success,
            ProviderState::Connecting => p.warning,
            ProviderState::Paused => p.warning,
            ProviderState::AuthRejected => p.danger,
            ProviderState::Offline | ProviderState::Disconnected => p.text_muted,
        };
        let icon = match d.kind {
            DriveKind::Telegram => {
                icons::drive_icon(16.0, if is_selected { p.accent } else { p.text_muted })
            }
            DriveKind::GoogleDrive => {
                icons::cloud(16.0, if is_selected { p.accent } else { p.text_muted })
            }
        };
        let label = d.descriptor.label.clone();
        let meta = if d.file_count > 0 {
            let word = if d.file_count == 1 { "file" } else { "files" };
            format!("{} {word} · {}", d.file_count, format_bytes(d.total_bytes))
        } else {
            match d.status.state {
                ProviderState::Connected => "Ready".into(),
                ProviderState::AuthRejected => "Auth error".into(),
                ProviderState::Paused => "Paused".into(),
                _ => "Offline".into(),
            }
        };
        let lock_badge: Element<'_, Message> = if d.descriptor.encrypted_default {
            icons::lock(12.0, p.orange).into()
        } else {
            space::horizontal().width(Length::Fixed(0.0)).into()
        };
        let item_btn = button(
            row![
                icon,
                column![
                    row![
                        text(label)
                            .size(13)
                            .color(if is_selected { p.accent } else { p.text }),
                        lock_badge
                    ]
                    .spacing(4)
                    .align_y(Alignment::Center),
                    text(meta).size(11).color(p.text_muted),
                ]
                .spacing(1)
                .width(Length::Fill),
                container(
                    space::horizontal()
                        .width(Length::Fixed(8.0))
                        .height(Length::Fixed(8.0))
                )
                .style(theme::pill_style(dot_color, dot_color)),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([7, 10])
        .style(theme::nav_btn(p, is_selected))
        .on_press(Message::SelectDrive(d.descriptor.id.clone()));
        drives_col = drives_col.push(item_btn);
    }

    // Tools
    let active_tx = state.active_transfer_count();
    let tools = column![
        section_label("TOOLS", p),
        nav_item(
            icons::transfer(
                16.0,
                if state.active_section == ActiveSection::Transfers {
                    p.accent
                } else {
                    p.text_muted
                }
            ),
            t.transfers,
            if active_tx > 0 {
                Some(active_tx.to_string())
            } else {
                None
            },
            state.active_section == ActiveSection::Transfers,
            Message::SelectSection(ActiveSection::Transfers),
            p,
        ),
        nav_item(
            icons::sync(
                16.0,
                if state.active_section == ActiveSection::Sync {
                    p.accent
                } else {
                    p.text_muted
                }
            ),
            t.folder_sync,
            if !state.sync_state.pairs.is_empty() {
                Some(state.sync_state.pairs.len().to_string())
            } else {
                None
            },
            state.active_section == ActiveSection::Sync,
            Message::SelectSection(ActiveSection::Sync),
            p,
        ),
        nav_item(
            icons::shield(
                16.0,
                if state.active_section == ActiveSection::Encryption {
                    p.orange
                } else {
                    p.text_muted
                }
            ),
            t.encryption,
            None,
            state.active_section == ActiveSection::Encryption,
            Message::SelectSection(ActiveSection::Encryption),
            p,
        ),
        nav_item(
            icons::settings(
                16.0,
                if state.active_section == ActiveSection::Settings {
                    p.accent
                } else {
                    p.text_muted
                }
            ),
            t.settings,
            None,
            state.active_section == ActiveSection::Settings,
            Message::SelectSection(ActiveSection::Settings),
            p,
        ),
    ]
    .spacing(3);

    // Compact footer summary
    let footer = container(
        column![
            row![
                text("Cache").size(11).color(p.text_muted),
                space::horizontal(),
                text(format_bytes(state.cache_stats.read_cache_bytes))
                    .size(11)
                    .color(p.text),
            ],
            row![
                text("Keys").size(11).color(p.text_muted),
                space::horizontal(),
                text(match state.secret_backend {
                    telefiles_core::SecretBackendKind::OsKeyring => "OS Keyring",
                    telefiles_core::SecretBackendKind::RestrictedFile => "Local 0600",
                })
                .size(11)
                .color(p.text),
            ],
        ]
        .spacing(4),
    )
    .padding([8, 10])
    .width(Length::Fill)
    .style(theme::card_style(p));

    let body = column![
        brand,
        rule::horizontal(1),
        scrollable(
            column![
                quick,
                space::vertical().height(Length::Fixed(10.0)),
                drives_col,
                space::vertical().height(Length::Fixed(10.0)),
                tools
            ]
            .spacing(4)
        )
        .height(Length::Fill)
        .style(theme::clean_scroll(p)),
        footer,
    ]
    .spacing(12)
    .padding(14);

    let sidebar_w = if state.window_live_width < 820.0 {
        174.0
    } else {
        238.0
    };
    container(body)
        .width(Length::Fixed(sidebar_w))
        .height(Length::Fill)
        .style(theme::sidebar_style(p))
        .into()
}

fn section_label(label: &str, p: Palette) -> Element<'static, Message> {
    container(
        text(label.to_ascii_uppercase())
            .size(10)
            .color(p.text_muted),
    )
    .padding([4, 8])
    .into()
}

fn nav_item<'a>(
    icon: iced::widget::Svg<'static>,
    label: &'a str,
    badge: Option<String>,
    active: bool,
    msg: Message,
    p: Palette,
) -> Element<'a, Message> {
    let mut r = row![
        icon,
        text(label)
            .size(13)
            .color(if active { p.accent } else { p.text })
            .width(Length::Fill),
    ]
    .spacing(9)
    .align_y(Alignment::Center);
    if let Some(b) = badge {
        r = r.push(
            container(
                text(b)
                    .size(11)
                    .color(if active { p.accent } else { p.text_muted }),
            )
            .padding([1, 7])
            .style(theme::pill_style(
                if active { p.surface } else { p.surface_alt },
                p.text_muted,
            )),
        );
    }
    button(r)
        .width(Length::Fill)
        .padding([7, 10])
        .style(theme::nav_btn(p, active))
        .on_press(msg)
        .into()
}
