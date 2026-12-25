use crate::icons;
use crate::messages::Message;
use crate::state::TeleFilesState;
use crate::theme::{self, Palette};
use iced::widget::{button, column, container, row, rule, space, text};
use iced::{Alignment, Element, Length};
use telefiles_core::index::NodeKind;
use telefiles_core::{format_bytes, format_timestamp_ms};

pub fn view(state: &TeleFilesState, p: Palette) -> Element<'_, Message> {
    let t = state.config.language.strings();
    let Some(node) = state.selected_node() else {
        return container(
            column![
                icons::file(34.0, p.text_muted),
                text("Select a file or folder").size(14).color(p.text),
                text("View metadata, encryption status, offline state, and quick actions here.")
                    .size(12)
                    .color(p.text_muted),
            ]
            .spacing(8)
            .align_x(Alignment::Center),
        )
        .width(Length::Fixed(272.0))
        .height(Length::Fill)
        .center_y(Length::Fill)
        .padding(18)
        .style(theme::card_style(p))
        .into();
    };

    let is_offline = state.offline.is_marked(&node.drive_id, &node.path);
    let mut actions = column![].spacing(6);

    if node.kind == NodeKind::Dir {
        actions = actions.push(
            button(text("Open Folder").size(12).color(iced::Color::WHITE))
                .width(Length::Fill)
                .padding([7, 10])
                .style(theme::primary_btn(p))
                .on_press(Message::OpenItem(node.clone())),
        );
    } else {
        actions = actions.push(
            button(
                row![
                    icons::download(14.0, iced::Color::WHITE),
                    text(t.download).size(12).color(iced::Color::WHITE)
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([7, 10])
            .style(theme::primary_btn(p))
            .on_press(Message::DownloadSelected(node.clone())),
        );
    }

    if let Some(ref url) = node.web_view_link {
        actions = actions.push(
            button(text("Open in Browser").size(12))
                .width(Length::Fill)
                .padding([6, 10])
                .style(theme::secondary_btn(p))
                .on_press(Message::OpenExternalUrl(url.clone())),
        );
    }

    if node.mime.starts_with("video/") || node.mime.starts_with("audio/") {
        actions = actions.push(
            button(text("Open in VLC").size(12))
                .width(Length::Fill)
                .padding([6, 10])
                .style(theme::secondary_btn(p))
                .on_press(Message::OpenInVlc(node.clone())),
        );
    }

    actions = actions.push(
        button(
            text(if node.favorite {
                "Remove Favorite"
            } else {
                "Add to Favorites"
            })
            .size(12),
        )
        .width(Length::Fill)
        .padding([6, 10])
        .style(theme::secondary_btn(p))
        .on_press(Message::ToggleFavorite(node.clone())),
    );
    actions = actions.push(
        button(
            text(if is_offline {
                "Remove Offline Copy"
            } else {
                "Keep Available Offline"
            })
            .size(12),
        )
        .width(Length::Fill)
        .padding([6, 10])
        .style(theme::secondary_btn(p))
        .on_press(Message::ToggleOffline(node.clone())),
    );
    actions = actions.push(
        button(text(t.rename).size(12))
            .width(Length::Fill)
            .padding([6, 10])
            .style(theme::secondary_btn(p))
            .on_press(Message::OpenRenameModal(node.clone())),
    );
    actions = actions.push(
        button(text(t.move_to_trash).size(12))
            .width(Length::Fill)
            .padding([6, 10])
            .style(theme::danger_btn(p))
            .on_press(Message::OpenTrashConfirm(node.clone())),
    );

    let enc_badge: Element<'_, Message> = if node.encrypted {
        container(
            row![
                icons::lock(12.0, p.orange),
                text(format!(
                    "Encrypted (TDE1 · {})",
                    node.key_id.as_deref().unwrap_or("key?")
                ))
                .size(11)
                .color(p.orange),
            ]
            .spacing(4)
            .align_y(Alignment::Center),
        )
        .padding([4, 8])
        .style(theme::pill_style(p.orange_soft, p.orange))
        .into()
    } else {
        container(text("Not encrypted").size(11).color(p.text_muted))
            .padding([4, 8])
            .style(theme::pill_style(p.surface_alt, p.text_muted))
            .into()
    };

    let body = column![
        column![
            icons::category_icon(node.category(), 44.0, p),
            text(node.name.clone()).size(15).color(p.text),
            enc_badge,
        ]
        .spacing(8)
        .align_x(Alignment::Center)
        .width(Length::Fill),
        rule::horizontal(1),
        meta_row("Path", &node.path, p),
        meta_row(
            t.size,
            &if node.kind == NodeKind::Dir {
                "Folder".into()
            } else {
                format_bytes(node.size)
            },
            p,
        ),
        meta_row(
            "MIME",
            &if node.mime.len() > 32 {
                format!("{}…", node.mime.chars().take(28).collect::<String>())
            } else {
                node.mime.clone()
            },
            p,
        ),
        meta_row(t.modified, &format_timestamp_ms(node.mtime_ms), p),
        if !node.parts.is_empty() {
            meta_row("Parts", &format!("{} part(s)", node.parts.len()), p)
        } else {
            meta_row("Drive", &node.drive_id, p)
        },
        rule::horizontal(1),
        actions,
        space::vertical(),
    ]
    .spacing(10)
    .padding(16);

    container(body)
        .width(Length::Fixed(272.0))
        .height(Length::Fill)
        .style(theme::card_style(p))
        .into()
}

fn meta_row(label: &str, value: &str, p: Palette) -> Element<'static, Message> {
    row![
        text(label.to_string())
            .size(11)
            .color(p.text_muted)
            .width(Length::Fixed(64.0)),
        text(value.to_string())
            .size(11)
            .color(p.text)
            .width(Length::Fill),
    ]
    .spacing(6)
    .into()
}
