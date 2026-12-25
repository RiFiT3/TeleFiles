use crate::icons;
use crate::messages::Message;
use crate::state::{TeleFilesState, format_duration_ms};
use crate::theme::{self, Palette};
use crate::ui::browser::preview_tile_widget;
use iced::widget::{button, column, container, row, rule, scrollable, space, text};
use iced::{Alignment, Border, Element, Length};
use telefiles_core::index::NodeKind;
use telefiles_core::{format_bytes, format_timestamp_ms};

pub fn view(state: &TeleFilesState, p: Palette) -> Element<'_, Message> {
    let t = state.config.language.strings();
    let Some(node) = state.selected_node() else {
        return container(
            column![
                icons::file(34.0, p.text_muted),
                text("Select a file or folder").size(14).color(p.text),
                text("View live thumbnails, text/document previews, encryption status, and quick actions here.")
                    .size(12)
                    .color(p.text_muted),
            ]
            .spacing(8)
            .align_x(Alignment::Center),
        )
        .width(Length::Fixed(282.0))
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
            button(text("Preview / Open").size(12).color(iced::Color::WHITE))
                .width(Length::Fill)
                .padding([7, 10])
                .style(theme::primary_btn(p))
                .on_press(Message::OpenPreview(node.clone())),
        );
        actions = actions.push(
            button(
                row![
                    icons::download(14.0, p.accent),
                    text(t.download).size(12).color(p.text)
                ]
                .spacing(6)
                .align_y(Alignment::Center),
            )
            .width(Length::Fill)
            .padding([6, 10])
            .style(theme::secondary_btn(p))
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
            button(text("Cast to TV…").size(12))
                .width(Length::Fill)
                .padding([6, 10])
                .style(theme::secondary_btn(p))
                .on_press(Message::OpenCastModal(node.clone())),
        );
        actions = actions.push(
            button(text("Open in VLC").size(12))
                .width(Length::Fill)
                .padding([6, 10])
                .style(theme::secondary_btn(p))
                .on_press(Message::OpenInVlc(node.clone())),
        );
    }
    if node.mime.starts_with("video/") {
        let conv_label = if let Ok(guard) = state.convert_progress.lock()
            && let Some((ref cname, pct)) = *guard
            && cname == &node.name
        {
            Some(format!("Converting… {:.0}% (Cancel)", pct * 100.0))
        } else {
            None
        };
        if let Some(lbl) = conv_label {
            actions = actions.push(
                button(text(lbl).size(12))
                    .width(Length::Fill)
                    .padding([6, 10])
                    .style(theme::danger_btn(p))
                    .on_press(Message::ConvertCancel),
            );
        } else if !state.is_converting() {
            actions = actions.push(
                button(text("Convert to MP4").size(12))
                    .width(Length::Fill)
                    .padding([6, 10])
                    .style(theme::secondary_btn(p))
                    .on_press(Message::ConvertToMp4(node.clone())),
            );
        }
    }

    if node.kind == NodeKind::File && state.drives.len() > 1 {
        actions = actions.push(
            button(text("Copy to Drive…").size(12))
                .width(Length::Fill)
                .padding([6, 10])
                .style(theme::secondary_btn(p))
                .on_press(Message::OpenCopyToDrive(node.clone())),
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

    let preview_box = button(preview_tile_widget(state, &node, 244.0, 146.0, p))
        .padding(0)
        .style(theme::nav_btn(p, false))
        .on_press(if node.kind == NodeKind::Dir {
            Message::OpenItem(node.clone())
        } else {
            Message::OpenPreview(node.clone())
        });

    let mut body = column![
        column![
            preview_box,
            text(node.name.clone()).size(14).color(p.text),
            enc_badge,
        ]
        .spacing(8)
        .align_x(Alignment::Center)
        .width(Length::Fill),
    ]
    .spacing(10)
    .padding(16);

    if let Some((ref path, ref snippet)) = state.inspector_preview_text
        && path == &node.path
        && !snippet.trim().is_empty()
    {
        body = body.push(
            container(
                text(snippet.chars().take(280).collect::<String>())
                    .size(10)
                    .color(p.text_muted),
            )
            .padding(8)
            .width(Length::Fill)
            .style(move |_| container::Style {
                background: Some(p.surface_alt.into()),
                border: Border {
                    radius: 6.0.into(),
                    color: p.border,
                    width: 1.0,
                },
                ..Default::default()
            }),
        );
    }

    body = body.push(rule::horizontal(1));
    body = body.push(meta_row("Path", &node.path, p));
    body = body.push(meta_row(
        t.size,
        &if node.kind == NodeKind::Dir {
            "Folder".into()
        } else {
            format_bytes(node.size)
        },
        p,
    ));
    if let (Some(w), Some(h)) = (node.width, node.height) {
        body = body.push(meta_row("Size px", &format!("{w} × {h}"), p));
    }
    if let Some(dur) = node.duration_ms {
        body = body.push(meta_row("Length", &format_duration_ms(dur), p));
    }
    body = body.push(meta_row(
        "MIME",
        &if node.mime.len() > 30 {
            format!("{}…", node.mime.chars().take(26).collect::<String>())
        } else {
            node.mime.clone()
        },
        p,
    ));
    body = body.push(meta_row(t.modified, &format_timestamp_ms(node.mtime_ms), p));
    body = body.push(if !node.parts.is_empty() {
        meta_row("Parts", &format!("{} part(s)", node.parts.len()), p)
    } else {
        meta_row("Drive", &node.drive_id, p)
    });
    body = body.push(rule::horizontal(1));
    body = body.push(actions);
    body = body.push(space::vertical());

    container(
        scrollable(body)
            .height(Length::Fill)
            .style(theme::clean_scroll(p)),
    )
    .width(Length::Fixed(282.0))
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
