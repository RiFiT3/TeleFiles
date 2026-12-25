use crate::icons;
use crate::messages::Message;
use crate::state::TeleFilesState;
use crate::theme::{self, Palette};
use iced::widget::{button, checkbox, column, container, row, rule, scrollable, space, text};
use iced::{Alignment, Element, Length};
use telefiles_core::crypto::key_id;

pub fn view(state: &TeleFilesState, p: Palette) -> Element<'_, Message> {
    let kr = state.keyring.lock().unwrap();
    let shared_kid = kr.shared_key().map(|k| key_id(&k));
    let active_drive_id = state.active_drive_id.clone();
    let drive_kid = kr.drive_key(&active_drive_id).map(|k| key_id(&k));
    let uses_tdk = kr.uses_tdk1(&active_drive_id);
    let encrypt_enabled = kr.encrypt_uploads_enabled(&active_drive_id);
    let retired: Vec<String> = kr
        .data
        .retired_keys
        .iter()
        .filter_map(|r| {
            use base64::Engine;
            base64::engine::general_purpose::STANDARD
                .decode(&r.key_b64)
                .ok()
                .and_then(|b| b.try_into().ok())
                .map(|k: [u8; 32]| key_id(&k))
        })
        .collect();
    drop(kr);

    let shared_card = container(
        column![
            row![
                icons::shield(22.0, p.orange),
                column![
                    text("Shared TeleDrive Encryption Key").size(15).color(p.text),
                    text("AES-256-GCM (TDE1 1 MiB chunks · tde1: captions · TDKB PBKDF2-310k backup). Compatible with TeleDrive and Teldra.")
                        .size(12)
                        .color(p.text_muted),
                ]
                .spacing(2),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
            rule::horizontal(1),
            text(match shared_kid {
                Some(ref kid) => format!("Active shared key ID: {kid}"),
                None => "No shared key loaded on this computer.".into(),
            })
            .size(13)
            .color(if shared_kid.is_some() { p.success } else { p.warning }),
            row![
                button(text("Generate Shared Key").size(12).color(iced::Color::WHITE))
                    .padding([7, 12])
                    .style(theme::primary_btn(p))
                    .on_press(Message::GenerateSharedKey),
                button(text("Export Backup (.keybackup)").size(12))
                    .padding([7, 12])
                    .style(theme::secondary_btn(p))
                    .on_press(Message::OpenExportKeyModal { is_drive_key: false }),
                button(text("Import Backup…").size(12))
                    .padding([7, 12])
                    .style(theme::secondary_btn(p))
                    .on_press(Message::PickImportKeyBackup { is_drive_key: false }),
                button(text("Forget Local Key").size(12))
                    .padding([7, 12])
                    .style(theme::danger_btn(p))
                    .on_press(Message::OpenForgetKeyModal),
            ]
            .spacing(8),
        ]
        .spacing(12),
    )
    .padding(18)
    .width(Length::Fill)
    .style(theme::card_style(p));

    let drive_card = container(
        column![
            text(format!("Active Drive Key ({active_drive_id})"))
                .size(15)
                .color(p.text),
            text(match drive_kid {
                Some(ref kid) => format!(
                    "Per-drive key active: {kid} ({})",
                    if uses_tdk {
                        "TeleDrive 1.8+ tdk1: format"
                    } else {
                        "Teldra-compatible tde1: format"
                    }
                ),
                None =>
                    "Using shared TeleDrive key for this drive (optional per-drive key not set)."
                        .into(),
            })
            .size(12)
            .color(p.text_muted),
            checkbox(encrypt_enabled)
                .label("Encrypt new uploads to this drive with TDE1")
                .on_toggle(Message::ToggleDriveEncryption),
            row![
                button(text("Generate Per-Drive Key").size(12))
                    .padding([6, 12])
                    .style(theme::secondary_btn(p))
                    .on_press(Message::GenerateDriveKey),
                button(text("Export Drive Key Backup").size(12))
                    .padding([6, 12])
                    .style(theme::secondary_btn(p))
                    .on_press(Message::OpenExportKeyModal { is_drive_key: true }),
                button(text("Import Drive Key…").size(12))
                    .padding([6, 12])
                    .style(theme::secondary_btn(p))
                    .on_press(Message::PickImportKeyBackup { is_drive_key: true }),
            ]
            .spacing(8),
        ]
        .spacing(10),
    )
    .padding(18)
    .width(Length::Fill)
    .style(theme::card_style(p));

    let mut recovery_col = column![
        text("Key Recovery & Device Transfer").size(15).color(p.text),
        text("Generate a 24-character Crockford Base32 recovery code or a P-256 ECDH key request message to transfer keys safely between your devices without typing passphrases.")
            .size(12)
            .color(p.text_muted),
        row![
            button(text("Generate Recovery Code").size(12))
                .padding([6, 12])
                .style(theme::secondary_btn(p))
                .on_press(Message::GenerateRecoveryCode),
            button(text("Create P-256 Key Request").size(12))
                .padding([6, 12])
                .style(theme::secondary_btn(p))
                .on_press(Message::GenerateKeyRequest),
        ]
        .spacing(8),
    ]
    .spacing(10);

    if let Some(ref code) = state.last_recovery_code {
        recovery_col = recovery_col.push(
            container(
                column![
                    text("Recovery code (store offline safely — shown once):")
                        .size(11)
                        .color(p.orange),
                    text(code.clone()).size(16).color(p.text),
                ]
                .spacing(4),
            )
            .padding(12)
            .width(Length::Fill)
            .style(theme::pill_style(p.orange_soft, p.orange)),
        );
    }

    if let (Some(pin), Some(msg)) = (&state.last_keyreq_code, &state.last_keyreq_msg) {
        recovery_col = recovery_col.push(
            container(
                column![
                    text(format!("Device verification code: {pin}"))
                        .size(14)
                        .color(p.accent),
                    text(msg.clone()).size(10).color(p.text_muted),
                ]
                .spacing(4),
            )
            .padding(10)
            .width(Length::Fill)
            .style(theme::card_style(p)),
        );
    }

    let recovery_card = container(recovery_col)
        .padding(18)
        .width(Length::Fill)
        .style(theme::card_style(p));

    let mut retired_col = column![
        text("Retired Keys (Kept for Reading Older Files)")
            .size(14)
            .color(p.text),
    ]
    .spacing(6);
    if retired.is_empty() {
        retired_col = retired_col.push(
            text("No retired keys stored. Previous keys are automatically retained during rotation so older files stay readable.")
                .size(12)
                .color(p.text_muted),
        );
    } else {
        for kid in retired {
            retired_col = retired_col.push(
                row![
                    text(format!("Key ID: {kid}")).size(12).color(p.text),
                    space::horizontal(),
                    button(text("Forget").size(11))
                        .padding([3, 8])
                        .style(theme::danger_btn(p))
                        .on_press(Message::ForgetRetiredKey(kid)),
                ]
                .align_y(Alignment::Center),
            );
        }
    }
    let retired_card = container(retired_col)
        .padding(16)
        .width(Length::Fill)
        .style(theme::card_style(p));

    let batch_card = {
        let mut bc = column![
            text("Batch Encrypt Existing Files")
                .size(14)
                .color(p.text),
            text("Re-uploads unencrypted files on the active drive with TDE1 using a resumable job queue (cifra-tarefas.json). Stops safely after 3 consecutive errors.")
                .size(12)
                .color(p.text_muted),
        ]
        .spacing(8);

        if let Some(ref job) = state.cipher_job {
            let total = job.items.len();
            let done = job
                .items
                .iter()
                .filter(|i| i.state == telefiles_core::cipher_job::CipherItemState::Done)
                .count();
            let failed = job
                .items
                .iter()
                .filter(|i| i.state == telefiles_core::cipher_job::CipherItemState::Error)
                .count();
            let frac = if total > 0 {
                done as f32 / total as f32
            } else {
                0.0
            };
            bc = bc.push(iced::widget::progress_bar(0.0..=1.0, frac));
            bc = bc.push(
                text(format!(
                    "Status: {:?} · {done}/{total} processed ({failed} failed)",
                    job.state
                ))
                .size(12)
                .color(p.text),
            );
            bc = bc.push(
                row![
                    button(
                        text(
                            if job.state == telefiles_core::cipher_job::CipherJobState::Paused {
                                "Resume"
                            } else {
                                "Pause"
                            }
                        )
                        .size(12)
                    )
                    .padding([6, 12])
                    .style(theme::secondary_btn(p))
                    .on_press(Message::BatchCipherTogglePause),
                    button(text("Cancel Job").size(12))
                        .padding([6, 12])
                        .style(theme::danger_btn(p))
                        .on_press(Message::BatchCipherCancel),
                ]
                .spacing(8),
            );
        } else {
            bc = bc.push(
                button(
                    text("Encrypt Unencrypted Files on Active Drive")
                        .size(12)
                        .color(iced::Color::WHITE),
                )
                .padding([6, 12])
                .style(theme::primary_btn(p))
                .on_press(Message::StartBatchEncrypt),
            );
        }
        container(bc)
            .padding(16)
            .width(Length::Fill)
            .style(theme::card_style(p))
    };

    scrollable(
        column![
            shared_card,
            drive_card,
            batch_card,
            recovery_card,
            retired_card
        ]
        .spacing(12)
        .padding(6),
    )
    .height(Length::Fill)
    .style(theme::clean_scroll(p))
    .into()
}
