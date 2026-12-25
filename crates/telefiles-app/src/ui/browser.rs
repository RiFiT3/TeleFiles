use crate::icons;
use crate::messages::{ActiveSection, Message, SettingsTab};
use crate::state::TeleFilesState;
use crate::theme::{self, Palette};
use iced::widget::{Row, button, column, container, row, rule, scrollable, text};
use iced::{Alignment, Border, Element, Length};
use telefiles_core::config::ViewMode;
use telefiles_core::index::{IndexNode, NodeKind};
use telefiles_core::{format_bytes, format_timestamp_ms};
use telefiles_providers::ProviderState;

pub fn view(state: &TeleFilesState, p: Palette) -> Element<'_, Message> {
    let t = state.config.language.strings();
    let items = state.visible_nodes();
    let is_loading = state
        .loading_drives
        .get(&state.active_drive_id)
        .copied()
        .unwrap_or(false);

    if state.dragging_files && state.active_section == ActiveSection::Drive {
        return container(
            column![
                icons::upload(44.0, p.accent),
                text("Drop files to upload to this folder")
                    .size(18)
                    .color(p.accent),
                text(format!("Destination: {}", state.current_path))
                    .size(13)
                    .color(p.text_muted),
            ]
            .spacing(10)
            .align_x(Alignment::Center),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .style(move |_| container::Style {
            background: Some(p.accent_soft.into()),
            border: Border {
                color: p.accent,
                width: 2.0,
                radius: 12.0.into(),
            },
            ..Default::default()
        })
        .into();
    }

    if is_loading && items.is_empty() {
        return container(
            column![
                icons::sync(36.0, p.accent),
                text(t.loading).size(16).color(p.text),
                text("Refreshing drive index asynchronously — UI remains responsive.")
                    .size(12)
                    .color(p.text_muted),
            ]
            .spacing(8)
            .align_x(Alignment::Center),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .style(theme::card_style(p))
        .into();
    }

    if items.is_empty() {
        let drive_disconnected = state.active_section == ActiveSection::Drive
            && state
                .active_drive_entry()
                .map(|d| !matches!(d.status.state, ProviderState::Connected))
                .unwrap_or(true);
        let (title, subtitle, cta): (&str, String, Option<(&str, Message)>) = if drive_disconnected
            && state.search_query.trim().is_empty()
        {
            (
                    "Connect a cloud account to get started",
                    "TeleFiles ships with no embedded credentials. Add your Telegram API keys or Google Drive OAuth credentials in Settings -> Accounts. Your session stays only on this computer.".into(),
                    Some((t.connect_accounts, Message::SelectSection(ActiveSection::Settings))),
                )
        } else if !state.search_query.trim().is_empty() {
            (
                "No matching files",
                format!("No items matched \"{}\".", state.search_query),
                Some(("Clear search", Message::SearchChanged(String::new()))),
            )
        } else if state.active_section == ActiveSection::Trash {
            (
                "Recycle Bin is empty",
                "Deleted items remain recoverable before permanent removal.".into(),
                None,
            )
        } else if state.active_section == ActiveSection::Favorites {
            (
                "No favorites yet",
                "Click the star icon on any file or folder to pin it here.".into(),
                None,
            )
        } else if state.active_section == ActiveSection::Offline {
            (
                "No offline files marked",
                "Mark files or folders as Offline to keep a local copy outside the read cache."
                    .into(),
                None,
            )
        } else {
            (
                t.empty_folder,
                "Drop files here or use Upload / New Folder above.".into(),
                Some((t.upload, Message::PickUploadFiles)),
            )
        };

        let mut col = column![
            icons::folder(44.0, p.accent),
            text(title).size(17).color(p.text),
            text(subtitle).size(13).color(p.text_muted),
        ]
        .spacing(8)
        .align_x(Alignment::Center)
        .max_width(520.0);

        if let Some((btn_lbl, msg)) = cta {
            col = col.push(
                button(text(btn_lbl).size(13).color(iced::Color::WHITE))
                    .padding([8, 16])
                    .style(theme::primary_btn(p))
                    .on_press(msg),
            );
        }
        if drive_disconnected {
            col = col.push(
                button(text("Open Accounts Setup").size(12))
                    .padding([6, 12])
                    .style(theme::secondary_btn(p))
                    .on_press(Message::SetSettingsTab(SettingsTab::Accounts)),
            );
        }

        return container(col)
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill)
            .padding(24)
            .style(theme::card_style(p))
            .into();
    }

    let content: Element<'_, Message> = match state.config.view_mode {
        ViewMode::Details => details_view(state, &items, p),
        ViewMode::Thumbnails => grid_view(state, &items, 168.0, 122.0, p),
        ViewMode::Icons => grid_view(state, &items, 124.0, 98.0, p),
    };

    container(content)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(theme::card_style(p))
        .into()
}

fn details_view<'a>(
    state: &'a TeleFilesState,
    items: &[IndexNode],
    p: Palette,
) -> Element<'a, Message> {
    let t = state.config.language.strings();
    let header = container(
        row![
            text(t.name)
                .size(12)
                .color(p.text_muted)
                .width(Length::FillPortion(5)),
            text(t.kind)
                .size(12)
                .color(p.text_muted)
                .width(Length::Fixed(72.0)),
            text(t.size)
                .size(12)
                .color(p.text_muted)
                .width(Length::Fixed(80.0)),
            text(t.modified)
                .size(12)
                .color(p.text_muted)
                .width(Length::Fixed(116.0)),
            text("Actions")
                .size(12)
                .color(p.text_muted)
                .width(Length::Fixed(122.0)),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    .padding([10, 14]);

    let mut list = column![].spacing(2).padding([6, 8]);
    for item in items {
        let selected = state.selected_path.as_deref() == Some(item.path.as_str());
        let is_offline = state.offline.is_marked(&item.drive_id, &item.path);

        let mut badges = row![].spacing(4).align_y(Alignment::Center);
        if item.encrypted {
            badges = badges.push(icons::lock(12.0, p.orange));
        }
        if is_offline {
            badges = badges.push(icons::pin(12.0, p.success));
        }
        if item.incomplete {
            badges = badges.push(
                container(text("incomplete").size(10).color(p.danger))
                    .padding([1, 5])
                    .style(theme::pill_style(p.danger_soft, p.danger)),
            );
        }

        let name_cell = row![
            icons::category_icon(item.category(), 18.0, p),
            column![
                row![text(item.name.clone()).size(13).color(p.text), badges]
                    .spacing(5)
                    .align_y(Alignment::Center),
                if state.active_section != ActiveSection::Drive
                    || !state.search_query.trim().is_empty()
                {
                    text(item.path.clone()).size(10).color(p.text_muted)
                } else {
                    text("").size(1)
                },
            ]
            .spacing(1),
        ]
        .spacing(10)
        .align_y(Alignment::Center)
        .width(Length::FillPortion(5));

        let kind_label = short_kind_label(item);

        let size_label = if item.kind == NodeKind::Dir {
            "—".to_string()
        } else {
            format_bytes(item.size)
        };

        let actions: Element<'_, Message> = if item.is_trashed() {
            row![
                button(text(t.restore).size(11))
                    .padding([3, 7])
                    .style(theme::secondary_btn(p))
                    .on_press(Message::RestoreItem(item.clone())),
                button(text("Delete").size(11))
                    .padding([3, 7])
                    .style(theme::danger_btn(p))
                    .on_press(Message::OpenPermanentDeleteConfirm(item.clone())),
            ]
            .spacing(4)
            .width(Length::Fixed(122.0))
            .into()
        } else {
            let star_icon = icons::star(
                14.0,
                if item.favorite {
                    p.warning
                } else {
                    p.text_muted
                },
                item.favorite,
            );
            row![
                button(star_icon)
                    .padding([3, 5])
                    .style(theme::nav_btn(p, false))
                    .on_press(Message::ToggleFavorite(item.clone())),
                button(icons::pin(
                    14.0,
                    if is_offline { p.success } else { p.text_muted }
                ))
                .padding([3, 5])
                .style(theme::nav_btn(p, false))
                .on_press(Message::ToggleOffline(item.clone())),
                if item.kind == NodeKind::Dir {
                    button(text("Open").size(11))
                        .padding([3, 7])
                        .style(theme::secondary_btn(p))
                        .on_press(Message::OpenItem(item.clone()))
                } else {
                    button(icons::download(14.0, p.accent))
                        .padding([3, 5])
                        .style(theme::nav_btn(p, false))
                        .on_press(Message::DownloadSelected(item.clone()))
                },
                button(icons::trash(14.0, p.danger))
                    .padding([3, 5])
                    .style(theme::nav_btn(p, false))
                    .on_press(Message::OpenTrashConfirm(item.clone())),
            ]
            .spacing(2)
            .width(Length::Fixed(122.0))
            .into()
        };

        let row_widget = button(
            row![
                name_cell,
                text(kind_label)
                    .size(12)
                    .color(p.text_muted)
                    .width(Length::Fixed(72.0)),
                text(size_label)
                    .size(12)
                    .color(p.text_muted)
                    .width(Length::Fixed(80.0)),
                text(format_timestamp_ms(item.mtime_ms))
                    .size(11)
                    .color(p.text_muted)
                    .width(Length::Fixed(116.0)),
                actions,
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([7, 10])
        .style(theme::row_btn(p, selected))
        .on_press(if item.kind == NodeKind::Dir && selected {
            Message::OpenItem(item.clone())
        } else {
            Message::SelectItem(Some(item.path.clone()))
        });

        list = list.push(row_widget);
    }

    column![
        header,
        rule::horizontal(1),
        scrollable(list)
            .height(Length::Fill)
            .style(theme::clean_scroll(p)),
    ]
    .into()
}

fn short_kind_label(item: &IndexNode) -> String {
    if item.kind == NodeKind::Dir {
        return "Folder".to_string();
    }
    if let Some(ref gm) = item.google_mime {
        return telefiles_core::gdocs::lookup_google_doc(gm)
            .label
            .to_string();
    }
    if let Some(ext) = item.name.rsplit_once('.').map(|(_, e)| e)
        && !ext.is_empty()
        && ext.len() <= 6
    {
        return ext.to_ascii_uppercase();
    }
    match item.mime.as_str() {
        s if s.contains("spreadsheetml") => "XLSX".into(),
        s if s.contains("wordprocessingml") => "DOCX".into(),
        s if s.contains("presentationml") => "PPTX".into(),
        "application/x-subrip" => "SRT".into(),
        "text/markdown" => "MD".into(),
        "application/gzip" => "GZIP".into(),
        "application/pdf" => "PDF".into(),
        other => other
            .split('/')
            .next_back()
            .unwrap_or("FILE")
            .chars()
            .take(6)
            .collect::<String>()
            .to_ascii_uppercase(),
    }
}

fn grid_view<'a>(
    state: &'a TeleFilesState,
    items: &[IndexNode],
    card_w: f32,
    card_h: f32,
    p: Palette,
) -> Element<'a, Message> {
    let per_row = if state.config.show_inspector {
        3usize
    } else {
        5usize
    };
    let mut rows_col = column![].spacing(10).padding(14);
    for chunk in items.chunks(per_row) {
        let mut r = Row::new().spacing(10);
        for item in chunk {
            let selected = state.selected_path.as_deref() == Some(item.path.as_str());
            let tile = button(
                column![
                    icons::category_icon(item.category(), 34.0, p),
                    text(item.name.clone()).size(12).color(p.text),
                    text(if item.kind == NodeKind::Dir {
                        "Folder".to_string()
                    } else {
                        format_bytes(item.size)
                    })
                    .size(10)
                    .color(p.text_muted),
                ]
                .spacing(6)
                .align_x(Alignment::Center)
                .width(Length::Fill),
            )
            .width(Length::Fixed(card_w))
            .height(Length::Fixed(card_h))
            .padding(10)
            .style(theme::row_btn(p, selected))
            .on_press(if item.kind == NodeKind::Dir && selected {
                Message::OpenItem(item.clone())
            } else {
                Message::SelectItem(Some(item.path.clone()))
            });
            r = r.push(tile);
        }
        rows_col = rows_col.push(r);
    }
    scrollable(rows_col)
        .height(Length::Fill)
        .style(theme::clean_scroll(p))
        .into()
}
