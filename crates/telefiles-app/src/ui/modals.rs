use crate::messages::{Message, ModalState};
use crate::state::{TeleFilesState, ThumbHandle, format_duration_ms};
use crate::theme::{self, Palette};
use iced::widget::{
    button, column, container, image, pick_list, row, rule, scrollable, space, svg, text,
    text_input,
};
use iced::{Alignment, Border, Color, ContentFit, Element, Length};
use telefiles_core::format_bytes;
use telefiles_core::transfers::ConflictStrategy;
use telefiles_platform::{ext_of, render_doc_badge_svg};

pub fn view(state: &TeleFilesState, p: Palette) -> Option<Element<'_, Message>> {
    let mut modal_width = 460.0;
    let dialog: Element<'_, Message> = match &state.modal {
        ModalState::None => return None,
        ModalState::NewFolder { name } => column![
            text("New Folder").size(16).color(p.text),
            text_input("Folder name", name)
                .on_input(Message::ModalInputChanged)
                .on_submit(Message::ModalSubmit)
                .padding([8, 10])
                .style(theme::input_style(p)),
            modal_buttons("Create", false, p),
        ]
        .spacing(12)
        .into(),
        ModalState::Rename { name, .. } => column![
            text("Rename Item").size(16).color(p.text),
            text_input("New name", name)
                .on_input(Message::ModalInputChanged)
                .on_submit(Message::ModalSubmit)
                .padding([8, 10])
                .style(theme::input_style(p)),
            modal_buttons("Rename", false, p),
        ]
        .spacing(12)
        .into(),
        ModalState::NewTelegramDrive { name } => column![
            text("Create Telegram Drive").size(16).color(p.text),
            text("Creates a private TeleDrive-compatible Telegram channel with warning metadata so you do not delete it accidentally.")
                .size(12)
                .color(p.text_muted),
            text_input("Drive name (e.g. Photos)", name)
                .on_input(Message::ModalInputChanged)
                .on_submit(Message::ModalSubmit)
                .padding([8, 10])
                .style(theme::input_style(p)),
            modal_buttons("Create Drive", false, p),
        ]
        .spacing(12)
        .into(),
        ModalState::ConfirmTrash { name, .. } => column![
            text("Move to Recycle Bin?").size(16).color(p.text),
            text(format!("\"{name}\" will be moved to the drive's Recycle Bin and can be restored."))
                .size(12)
                .color(p.text_muted),
            modal_buttons("Move to Trash", true, p),
        ]
        .spacing(12)
        .into(),
        ModalState::ConfirmPermanentDelete { name, .. } => column![
            text("Delete Permanently?").size(16).color(p.danger),
            text(format!("This permanently deletes \"{name}\" from the cloud provider and cannot be undone."))
                .size(12)
                .color(p.text_muted),
            modal_buttons("Delete Forever", true, p),
        ]
        .spacing(12)
        .into(),
        ModalState::ConfirmForgetKey => column![
            text("Forget Shared Key on This PC?").size(16).color(p.danger),
            text("Your encrypted files will NOT be readable here until you restore the key backup. Remote channel key backups are not deleted.")
                .size(12)
                .color(p.text_muted),
            row![
                space::horizontal(),
                button(text("Cancel").size(12)).padding([7, 14]).style(theme::secondary_btn(p)).on_press(Message::ModalClose),
                button(text("Forget Key").size(12)).padding([7, 14]).style(theme::danger_btn(p)).on_press(Message::ConfirmForgetKey),
            ]
            .spacing(8),
        ]
        .spacing(12)
        .into(),
        ModalState::ConfirmClearOffline => column![
            text("Delete All Offline Copies?").size(16).color(p.danger),
            text("Removes all locally pinned offline copies and clears offline marks. Cloud files remain untouched.")
                .size(12)
                .color(p.text_muted),
            row![
                space::horizontal(),
                button(text("Cancel").size(12)).padding([7, 14]).style(theme::secondary_btn(p)).on_press(Message::ModalClose),
                button(text("Delete Offline").size(12)).padding([7, 14]).style(theme::danger_btn(p)).on_press(Message::ConfirmClearOffline),
            ]
            .spacing(8),
        ]
        .spacing(12)
        .into(),
        ModalState::Conflict { file_name, .. } => column![
            text("File Already Exists").size(16).color(p.text),
            text(format!("\"{file_name}\" already exists in this folder. How would you like to proceed?"))
                .size(12)
                .color(p.text_muted),
            row![
                space::horizontal(),
                button(text("Skip").size(12)).padding([7, 12]).style(theme::secondary_btn(p)).on_press(Message::ResolveConflict(ConflictStrategy::Skip)),
                button(text("Keep Both").size(12)).padding([7, 12]).style(theme::secondary_btn(p)).on_press(Message::ResolveConflict(ConflictStrategy::KeepBoth)),
                button(text("Replace").size(12).color(Color::WHITE)).padding([7, 12]).style(theme::primary_btn(p)).on_press(Message::ResolveConflict(ConflictStrategy::Replace)),
            ]
            .spacing(8),
        ]
        .spacing(12)
        .into(),
        ModalState::ExportKeyBackup { passphrase, hint, is_drive_key } => column![
            text(if *is_drive_key { "Export Per-Drive Key Backup" } else { "Export Shared Key Backup" })
                .size(16)
                .color(p.text),
            text("Uses TeleDrive-compatible TDKB format (PBKDF2-HMAC-SHA256, 310,000 iterations + AES-256-GCM).")
                .size(12)
                .color(p.text_muted),
            text_input("Recovery passphrase (required)", passphrase)
                .on_input(Message::ModalInputChanged)
                .secure(true)
                .padding([8, 10])
                .style(theme::input_style(p)),
            text_input("Optional hint (stored unencrypted)", hint)
                .on_input(Message::ModalSecondaryInputChanged)
                .padding([8, 10])
                .style(theme::input_style(p)),
            modal_buttons("Export…", false, p),
        ]
        .spacing(12)
        .into(),
        ModalState::ImportKeyBackup { passphrase, file_path, .. } => column![
            text("Import Key Backup").size(16).color(p.text),
            text(format!("File: {}", file_path.display())).size(11).color(p.text_muted),
            text_input("Enter recovery passphrase", passphrase)
                .on_input(Message::ModalInputChanged)
                .on_submit(Message::ModalSubmit)
                .secure(true)
                .padding([8, 10])
                .style(theme::input_style(p)),
            modal_buttons("Unlock & Import", false, p),
        ]
        .spacing(12)
        .into(),
        ModalState::SubtitleViewer { name, cue_count, preview_vtt } => {
            modal_width = 720.0;
            column![
                text(format!("Subtitles · {name} ({cue_count} cues)")).size(15).color(p.text),
                scrollable(text(preview_vtt.clone()).size(11).color(p.text_muted))
                    .height(Length::Fixed(340.0))
                    .style(theme::clean_scroll(p)),
                row![
                    space::horizontal(),
                    button(text("Close").size(12)).padding([6, 14]).style(theme::secondary_btn(p)).on_press(Message::ModalClose),
                ],
            ]
            .spacing(12)
            .into()
        }
        ModalState::MediaPreview {
            node,
            text_content,
            editable,
            dirty,
            loading,
            error,
        } => {
            modal_width = 860.0;
            let mut meta_parts = vec![format_bytes(node.size)];
            if let (Some(w), Some(h)) = (node.width, node.height) {
                meta_parts.push(format!("{w}×{h}"));
            }
            if let Some(d) = node.duration_ms {
                meta_parts.push(format_duration_ms(d));
            }
            if node.encrypted {
                meta_parts.push("Encrypted (TDE1)".into());
            }

            let header = row![
                column![
                    text(node.name.clone()).size(16).color(p.text),
                    text(meta_parts.join(" · ")).size(11).color(p.text_muted),
                ]
                .spacing(2)
                .width(Length::Fill),
                button(text("◀ Prev").size(12))
                    .padding([6, 10])
                    .style(theme::secondary_btn(p))
                    .on_press(Message::PreviewStep(-1)),
                button(text("Next ▶").size(12))
                    .padding([6, 10])
                    .style(theme::secondary_btn(p))
                    .on_press(Message::PreviewStep(1)),
                button(text("Close").size(12))
                    .padding([6, 12])
                    .style(theme::secondary_btn(p))
                    .on_press(Message::ModalClose),
            ]
            .spacing(8)
            .align_y(Alignment::Center);

            let stage: Element<'_, Message> = if let Some(txt) = text_content {
                if *editable {
                    column![
                        text("Document / Subtitle Editor (saves back to drive when connected)")
                            .size(11)
                            .color(p.text_muted),
                        scrollable(
                            text_input("", txt)
                                .on_input(Message::PreviewTextChanged)
                                .padding(10)
                                .size(12)
                                .width(Length::Fill)
                                .style(theme::input_style(p)),
                        )
                        .height(Length::Fixed(180.0))
                        .style(theme::clean_scroll(p)),
                        container(
                            scrollable(text(txt.clone()).size(12).color(p.text))
                                .height(Length::Fixed(210.0))
                                .style(theme::clean_scroll(p)),
                        )
                        .padding(10)
                        .width(Length::Fill)
                        .style(move |_| container::Style {
                            background: Some(p.surface_alt.into()),
                            border: Border {
                                radius: 8.0.into(),
                                color: p.border,
                                width: 1.0,
                            },
                            ..Default::default()
                        }),
                    ]
                    .spacing(8)
                    .into()
                } else {
                    container(
                        scrollable(text(txt.clone()).size(12).color(p.text))
                            .height(Length::Fixed(390.0))
                            .style(theme::clean_scroll(p)),
                    )
                    .padding(14)
                    .width(Length::Fill)
                    .style(move |_| container::Style {
                        background: Some(p.surface_alt.into()),
                        border: Border {
                            radius: 8.0.into(),
                            color: p.border,
                            width: 1.0,
                        },
                        ..Default::default()
                    })
                    .into()
                }
            } else if let Some(handle) = state.thumb_handle_for(node) {
                let visual: Element<'_, Message> = match handle {
                    ThumbHandle::Raster(h) => image(h.clone())
                        .width(Length::Fill)
                        .height(Length::Fixed(410.0))
                        .content_fit(ContentFit::Contain)
                        .into(),
                    ThumbHandle::Svg(h) => svg(h.clone())
                        .width(Length::Fill)
                        .height(Length::Fixed(410.0))
                        .content_fit(ContentFit::Contain)
                        .into(),
                };
                container(visual)
                    .width(Length::Fill)
                    .height(Length::Fixed(420.0))
                    .center_x(Length::Fill)
                    .center_y(Length::Fill)
                    .style(move |_| container::Style {
                        background: Some(Color::from_rgb(0.05, 0.08, 0.13).into()),
                        border: Border {
                            radius: 10.0.into(),
                            color: p.border,
                            width: 1.0,
                        },
                        ..Default::default()
                    })
                    .into()
            } else if *loading {
                container(text("Loading preview…").size(14).color(p.text_muted))
                    .width(Length::Fill)
                    .height(Length::Fixed(360.0))
                    .center_x(Length::Fill)
                    .center_y(Length::Fill)
                    .into()
            } else if let Some(err) = error {
                container(text(err.clone()).size(12).color(p.danger))
                    .width(Length::Fill)
                    .height(Length::Fixed(240.0))
                    .center_x(Length::Fill)
                    .center_y(Length::Fill)
                    .into()
            } else {
                let badge = render_doc_badge_svg(&ext_of(&node.name));
                container(
                    svg(svg::Handle::from_memory(badge))
                        .width(Length::Fixed(280.0))
                        .height(Length::Fixed(220.0))
                        .content_fit(ContentFit::Contain),
                )
                .width(Length::Fill)
                .height(Length::Fixed(320.0))
                .center_x(Length::Fill)
                .center_y(Length::Fill)
                .style(move |_| container::Style {
                    background: Some(p.surface_alt.into()),
                    border: Border {
                        radius: 8.0.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                })
                .into()
            };

            let mut footer = row![].spacing(8).align_y(Alignment::Center);
            if node.mime.starts_with("video/") || node.mime.starts_with("audio/") {
                footer = footer.push(
                    button(text("Open in VLC").size(12))
                        .padding([7, 12])
                        .style(theme::secondary_btn(p))
                        .on_press(Message::OpenInVlc(node.clone())),
                );
            }
            footer = footer.push(space::horizontal());
            if *editable {
                footer = footer.push(if *dirty {
                    button(text("Save Changes").size(12).color(Color::WHITE))
                        .padding([7, 14])
                        .style(theme::primary_btn(p))
                        .on_press(Message::SavePreviewText)
                } else {
                    button(text("Saved").size(12))
                        .padding([7, 14])
                        .style(theme::secondary_btn(p))
                });
            }
            footer = footer.push(
                button(text("Download").size(12).color(Color::WHITE))
                    .padding([7, 14])
                    .style(theme::primary_btn(p))
                    .on_press(Message::DownloadSelected(node.clone())),
            );

            column![header, rule::horizontal(1), stage, footer]
                .spacing(12)
                .into()
        }
        ModalState::CopyToDrive {
            node,
            target_drive_id,
        } => {
            let options: Vec<String> = state
                .drives
                .iter()
                .filter(|d| d.descriptor.id != node.drive_id)
                .map(|d| d.descriptor.id.clone())
                .collect();
            column![
                text("Copy to Another Drive").size(16).color(p.text),
                text(format!(
                    "Copy \"{}\" from {} to:",
                    node.name, node.drive_id
                ))
                .size(12)
                .color(p.text_muted),
                pick_list(
                    options,
                    Some(target_drive_id.clone()),
                    Message::CopyTargetChanged
                ),
                row![
                    space::horizontal(),
                    button(text("Cancel").size(12))
                        .padding([7, 14])
                        .style(theme::secondary_btn(p))
                        .on_press(Message::ModalClose),
                    button(text("Copy File").size(12).color(Color::WHITE))
                        .padding([7, 14])
                        .style(theme::primary_btn(p))
                        .on_press(Message::ConfirmCopyToDrive),
                ]
                .spacing(8),
            ]
            .spacing(12)
            .into()
        }
    };

    Some(iced::widget::opaque(
        container(
            container(dialog)
                .padding(22)
                .width(Length::Fixed(modal_width))
                .style(theme::card_style(p)),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .style(|_| container::Style {
            background: Some(Color::from_rgba(0.04, 0.07, 0.12, 0.62).into()),
            ..Default::default()
        }),
    ))
}

fn modal_buttons(confirm_label: &str, danger: bool, p: Palette) -> Element<'static, Message> {
    let confirm_btn = if danger {
        button(text(confirm_label.to_string()).size(12))
            .padding([7, 14])
            .style(theme::danger_btn(p))
            .on_press(Message::ModalSubmit)
    } else {
        button(text(confirm_label.to_string()).size(12).color(Color::WHITE))
            .padding([7, 14])
            .style(theme::primary_btn(p))
            .on_press(Message::ModalSubmit)
    };
    row![
        space::horizontal(),
        button(text("Cancel").size(12))
            .padding([7, 14])
            .style(theme::secondary_btn(p))
            .on_press(Message::ModalClose),
        confirm_btn,
    ]
    .spacing(8)
    .align_y(Alignment::Center)
    .into()
}
