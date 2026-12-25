use crate::messages::{Message, ModalState};
use crate::state::TeleFilesState;
use crate::theme::{self, Palette};
use iced::widget::{button, column, container, row, scrollable, space, text, text_input};
use iced::{Alignment, Color, Element, Length};
use telefiles_core::transfers::ConflictStrategy;

pub fn view(state: &TeleFilesState, p: Palette) -> Option<Element<'_, Message>> {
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
        ModalState::SubtitleViewer { name, cue_count, preview_vtt } => column![
            text(format!("Subtitles · {name} ({cue_count} cues)")).size(15).color(p.text),
            scrollable(text(preview_vtt.clone()).size(11).color(p.text_muted))
                .height(Length::Fixed(260.0))
                .style(theme::clean_scroll(p)),
            row![
                space::horizontal(),
                button(text("Close").size(12)).padding([6, 14]).style(theme::secondary_btn(p)).on_press(Message::ModalClose),
            ],
        ]
        .spacing(12)
        .into(),
    };

    Some(
        container(
            container(dialog)
                .padding(22)
                .width(Length::Fixed(460.0))
                .style(theme::card_style(p)),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .style(|_| container::Style {
            background: Some(Color::from_rgba(0.04, 0.07, 0.12, 0.55).into()),
            ..Default::default()
        })
        .into(),
    )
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
