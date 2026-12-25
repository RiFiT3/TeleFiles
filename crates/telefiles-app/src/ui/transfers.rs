use crate::messages::{Message, TransfersTab};
use crate::state::TeleFilesState;
use crate::theme::{self, Palette};
use iced::widget::{button, column, container, progress_bar, row, rule, scrollable, space, text};
use iced::{Alignment, Element, Length};
use telefiles_core::transfers::{TransferDirection, TransferState};
use telefiles_core::{format_bytes, format_timestamp_ms};

pub fn view(state: &TeleFilesState, p: Palette) -> Element<'_, Message> {
    let t = state.config.language.strings();

    let tabs = row![
        tab_btn(
            &format!("{} ({})", t.active, state.transfers.len()),
            state.transfers_tab == TransfersTab::Active,
            Message::SetTransfersTab(TransfersTab::Active),
            p,
        ),
        tab_btn(
            &format!("{} ({})", t.history, state.history.items.len()),
            state.transfers_tab == TransfersTab::History,
            Message::SetTransfersTab(TransfersTab::History),
            p,
        ),
        tab_btn(
            &format!("Pending Mounts ({})", state.pending_rclone.len()),
            state.transfers_tab == TransfersTab::PendingMounts,
            Message::SetTransfersTab(TransfersTab::PendingMounts),
            p,
        ),
    ]
    .spacing(6);

    let body: Element<'_, Message> = match state.transfers_tab {
        TransfersTab::Active => active_view(state, p),
        TransfersTab::History => history_view(state, p),
        TransfersTab::PendingMounts => pending_view(state, p),
    };

    container(
        column![tabs, rule::horizontal(1), body,]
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
            .size(13)
            .color(if active { p.accent } else { p.text_muted }),
    )
    .padding([7, 14])
    .style(theme::nav_btn(p, active))
    .on_press(msg)
    .into()
}

fn active_view<'a>(state: &'a TeleFilesState, p: Palette) -> Element<'a, Message> {
    let t = state.config.language.strings();
    if state.transfers.is_empty() {
        return container(
            column![
                text("No active transfers").size(16).color(p.text),
                text("Uploads and downloads run in bounded background queues with progress and cancellation.")
                    .size(12)
                    .color(p.text_muted),
            ]
            .spacing(6)
            .align_x(Alignment::Center),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .into();
    }

    let mut list = column![].spacing(8);
    for item in &state.transfers {
        let dir = if item.direction == TransferDirection::Upload {
            "Upload"
        } else {
            "Download"
        };
        let status_label = match item.state {
            TransferState::Queued => "Queued",
            TransferState::Running => "Running",
            TransferState::Completed => "Completed",
            TransferState::Failed => "Failed",
            TransferState::Cancelled => "Cancelled",
        };
        let eta = item
            .eta_seconds()
            .map(|s| format!(" · ETA {s}s"))
            .unwrap_or_default();

        let action: Element<'_, Message> = match item.state {
            TransferState::Running | TransferState::Queued => button(text(t.cancel).size(11))
                .padding([4, 10])
                .style(theme::danger_btn(p))
                .on_press(Message::CancelTransfer(item.id.clone()))
                .into(),
            TransferState::Failed | TransferState::Cancelled => button(text(t.retry).size(11))
                .padding([4, 10])
                .style(theme::secondary_btn(p))
                .on_press(Message::RetryTransfer(item.id.clone()))
                .into(),
            TransferState::Completed => text("Done").size(11).color(p.success).into(),
        };

        let mut card_col = column![
            row![
                text(format!("{dir} · {}", item.name))
                    .size(13)
                    .color(p.text)
                    .width(Length::Fill),
                text(status_label).size(11).color(p.text_muted),
                action,
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            progress_bar(0.0..=1.0, item.progress_fraction()),
            text(format!(
                "{} / {}{}",
                format_bytes(item.bytes_done),
                format_bytes(item.bytes_total),
                eta
            ))
            .size(11)
            .color(p.text_muted),
        ]
        .spacing(6);

        if let Some(ref err) = item.error {
            card_col = card_col.push(text(err.clone()).size(11).color(p.danger));
        }

        list = list.push(
            container(card_col)
                .padding(12)
                .width(Length::Fill)
                .style(theme::card_style(p)),
        );
    }

    scrollable(list)
        .height(Length::Fill)
        .style(theme::clean_scroll(p))
        .into()
}

fn history_view<'a>(state: &'a TeleFilesState, p: Palette) -> Element<'a, Message> {
    let controls = row![
        space::horizontal(),
        button(text("Clear Finished").size(12))
            .padding([5, 10])
            .style(theme::secondary_btn(p))
            .on_press(Message::ClearFinishedHistory),
        button(text("Clear All").size(12))
            .padding([5, 10])
            .style(theme::danger_btn(p))
            .on_press(Message::ClearAllHistory),
    ]
    .spacing(8);

    if state.history.items.is_empty() {
        return column![
            controls,
            container(
                text("Transfer history is empty.")
                    .size(14)
                    .color(p.text_muted)
            )
            .width(Length::Fill)
            .height(Length::Fill)
            .center_x(Length::Fill)
            .center_y(Length::Fill),
        ]
        .spacing(10)
        .into();
    }

    let mut list = column![].spacing(6);
    for h in &state.history.items {
        let dir = if h.direction == TransferDirection::Upload {
            "UP"
        } else {
            "DOWN"
        };
        let color = match h.state {
            TransferState::Completed => p.success,
            TransferState::Cancelled => p.warning,
            _ => p.danger,
        };
        list = list.push(
            container(
                row![
                    container(text(dir).size(10).color(p.accent))
                        .padding([2, 6])
                        .style(theme::pill_style(p.accent_soft, p.accent)),
                    column![
                        text(h.name.clone()).size(13).color(p.text),
                        text(format!(
                            "{} · {}",
                            format_bytes(h.bytes),
                            format_timestamp_ms(h.finished_ms)
                        ))
                        .size(11)
                        .color(p.text_muted),
                    ]
                    .width(Length::Fill),
                    text(format!("{:?}", h.state)).size(11).color(color),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            )
            .padding([8, 12])
            .width(Length::Fill)
            .style(theme::card_style(p)),
        );
    }

    column![
        controls,
        scrollable(list)
            .height(Length::Fill)
            .style(theme::clean_scroll(p)),
    ]
    .spacing(10)
    .into()
}

fn pending_view<'a>(state: &'a TeleFilesState, p: Palette) -> Element<'a, Message> {
    if state.pending_rclone.is_empty() {
        return container(
            text("No held rclone uploads waiting from previous sessions.")
                .size(13)
                .color(p.text_muted),
        )
        .width(Length::Fill)
        .height(Length::Fill)
        .center_x(Length::Fill)
        .center_y(Length::Fill)
        .into();
    }

    let mut list = column![
        row![
            text("These unfinished files were held back on mount so they do not re-upload unexpectedly.")
                .size(12)
                .color(p.text_muted)
                .width(Length::Fill),
            button(text("Discard All").size(12))
                .padding([5, 10])
                .style(theme::danger_btn(p))
                .on_press(Message::DiscardPendingRclone),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    ]
    .spacing(8);

    for item in &state.pending_rclone {
        list = list.push(
            container(
                row![
                    text(format!("{} ({})", item.rel_path, item.sub))
                        .size(13)
                        .color(p.text)
                        .width(Length::Fill),
                    text(format_bytes(item.bytes)).size(12).color(p.text_muted),
                ]
                .spacing(8),
            )
            .padding(10)
            .width(Length::Fill)
            .style(theme::card_style(p)),
        );
    }
    scrollable(list)
        .height(Length::Fill)
        .style(theme::clean_scroll(p))
        .into()
}
