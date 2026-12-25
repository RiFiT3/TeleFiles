use crate::messages::Message;
use crate::state::TeleFilesState;
use crate::theme::{self, Palette};
use iced::widget::{
    button, checkbox, column, container, pick_list, row, rule, scrollable, space, text, text_input,
};
use iced::{Alignment, Element, Length};
use telefiles_core::format_bytes;
use telefiles_core::sync::{SyncMode, SyncUploadReason};

pub fn view(state: &TeleFilesState, p: Palette) -> Element<'_, Message> {
    let t = state.config.language.strings();

    let mode_opts = vec![SyncMode::Update, SyncMode::Mirror];
    let add_form = container(
        column![
            text("Add Folder Sync Pair").size(15).color(p.text),
            text("TeleFiles always computes and displays a full preview before uploading or moving anything to Trash.")
                .size(12)
                .color(p.text_muted),
            row![
                text_input("Pair name (e.g. Photos Backup)", &state.sync_draft_name)
                    .on_input(Message::SyncNameChanged)
                    .padding([7, 10])
                    .style(theme::input_style(p))
                    .width(Length::FillPortion(2)),
                text_input("Local folder path", &state.sync_draft_local)
                    .on_input(|_| Message::PeriodicTick)
                    .padding([7, 10])
                    .style(theme::input_style(p))
                    .width(Length::FillPortion(3)),
                button(text("Browse…").size(12))
                    .padding([7, 12])
                    .style(theme::secondary_btn(p))
                    .on_press(Message::SyncPickLocalFolder),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            row![
                text_input("Remote path (e.g. /Backups/Photos)", &state.sync_draft_remote)
                    .on_input(Message::SyncRemoteDirChanged)
                    .padding([7, 10])
                    .style(theme::input_style(p))
                    .width(Length::FillPortion(2)),
                pick_list(mode_opts, Some(state.sync_draft_mode), Message::SyncModeSelected)
                    .padding([6, 10]),
                text_input("Exclusions (comma-separated)", &state.sync_draft_exclusions)
                    .on_input(Message::SyncExclusionsChanged)
                    .padding([7, 10])
                    .style(theme::input_style(p))
                    .width(Length::FillPortion(3)),
                button(text("Add Pair").size(12).color(iced::Color::WHITE))
                    .padding([7, 14])
                    .style(theme::primary_btn(p))
                    .on_press(Message::SyncAddPair),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
        ]
        .spacing(10),
    )
    .padding(16)
    .width(Length::Fill)
    .style(theme::card_style(p));

    let mut pairs_col = column![].spacing(8);
    if state.sync_state.pairs.is_empty() {
        pairs_col = pairs_col.push(
            container(
                text("No folder sync pairs configured yet.")
                    .size(13)
                    .color(p.text_muted),
            )
            .padding(18)
            .width(Length::Fill)
            .style(theme::card_style(p)),
        );
    } else {
        for pair in &state.sync_state.pairs {
            let mode_label = match pair.mode {
                SyncMode::Mirror => "Mirror (deletes extras -> Trash)",
                SyncMode::Update => "Update (never deletes)",
            };
            pairs_col = pairs_col.push(
                container(
                    row![
                        column![
                            text(pair.name.clone()).size(14).color(p.text),
                            text(format!(
                                "{}  ->  {} ({}) · {mode_label}",
                                pair.local_dir, pair.remote_dir, pair.drive_id
                            ))
                            .size(11)
                            .color(p.text_muted),
                        ]
                        .spacing(3)
                        .width(Length::Fill),
                        button(text(t.preview_changes).size(12))
                            .padding([6, 12])
                            .style(theme::primary_btn(p))
                            .on_press(Message::SyncPreviewPair(pair.id.clone())),
                        button(text("Remove").size(12))
                            .padding([6, 10])
                            .style(theme::danger_btn(p))
                            .on_press(Message::SyncRemovePair(pair.id.clone())),
                    ]
                    .spacing(8)
                    .align_y(Alignment::Center),
                )
                .padding(12)
                .width(Length::Fill)
                .style(theme::card_style(p)),
            );
        }
    }

    let preview_panel: Element<'_, Message> = if let Some(ref prev) = state.sync_preview {
        let s = &prev.plan.summary;
        let mut items_col = column![].spacing(4);
        for up in prev.plan.uploads.iter().take(120) {
            let tag = match up.reason {
                SyncUploadReason::New => "NEW",
                SyncUploadReason::Modified => "MOD",
                SyncUploadReason::Incomplete => "INC",
            };
            items_col = items_col.push(
                row![
                    container(text(tag).size(10).color(p.accent))
                        .padding([1, 5])
                        .style(theme::pill_style(p.accent_soft, p.accent)),
                    text(up.rel_path.clone())
                        .size(12)
                        .color(p.text)
                        .width(Length::Fill),
                    text(format_bytes(up.bytes)).size(11).color(p.text_muted),
                ]
                .spacing(8),
            );
        }
        for del in prev.plan.deletes.iter().take(80) {
            items_col = items_col.push(
                row![
                    container(text("TRASH").size(10).color(p.danger))
                        .padding([1, 5])
                        .style(theme::pill_style(p.danger_soft, p.danger)),
                    text(del.rel_path.clone())
                        .size(12)
                        .color(p.danger)
                        .width(Length::Fill),
                ]
                .spacing(8),
            );
        }
        for w in &prev.warnings {
            items_col = items_col.push(text(format!("Warning: {w}")).size(11).color(p.warning));
        }

        let mut footer = row![].spacing(10).align_y(Alignment::Center);
        if s.requires_delete_confirmation {
            footer = footer.push(
                checkbox(prev.confirm_large_delete)
                    .label("I understand more than 10% of remote files will move to Recycle Bin")
                    .on_toggle(Message::SyncToggleDeleteConfirm),
            );
        }
        footer = footer.push(space::horizontal());
        let can_run =
            !state.sync_running && (!s.requires_delete_confirmation || prev.confirm_large_delete);
        let run_btn = button(
            text(if state.sync_running {
                "Syncing…"
            } else {
                "Run Sync Plan"
            })
            .size(12)
            .color(iced::Color::WHITE),
        )
        .padding([7, 14])
        .style(theme::primary_btn(p));
        let run_btn = if can_run {
            run_btn.on_press(Message::SyncExecutePair(prev.pair_id.clone()))
        } else {
            run_btn
        };
        footer = footer.push(run_btn);

        container(
            column![
                text("Planned Sync Changes").size(15).color(p.text),
                text(format!(
                    "{} new · {} modified ({}) · {} new folder(s) · {} move to Trash · {} unchanged · {} empty skipped",
                    s.new_files,
                    s.modified_files,
                    format_bytes(s.bytes_to_upload),
                    s.new_folders,
                    s.delete_files,
                    s.unchanged,
                    s.empty_skipped
                ))
                .size(12)
                .color(p.text_muted),
                rule::horizontal(1),
                scrollable(items_col).height(Length::Fixed(210.0)).style(theme::clean_scroll(p)),
                footer,
            ]
            .spacing(10),
        )
        .padding(16)
        .width(Length::Fill)
        .style(theme::card_style(p))
        .into()
    } else {
        space::vertical().height(Length::Fixed(0.0)).into()
    };

    scrollable(
        column![add_form, pairs_col, preview_panel]
            .spacing(12)
            .padding(6),
    )
    .height(Length::Fill)
    .style(theme::clean_scroll(p))
    .into()
}
