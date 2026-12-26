use crate::icons;
use crate::messages::{ActiveSection, Message, SettingsTab};
use crate::state::{TeleFilesState, ThumbHandle, format_duration_ms};
use crate::theme::{self, Palette};
use iced::widget::{
    Row, button, column, container, image, row, rule, scrollable, space, stack, svg, text,
};
use iced::{Alignment, Border, Color, ContentFit, Element, Length};
use telefiles_core::config::ViewMode;
use telefiles_core::index::{IndexNode, NodeKind};
use telefiles_core::{format_bytes, format_timestamp_ms};
use telefiles_platform::{ext_of, is_video_file};
use telefiles_providers::ProviderState;

pub fn view(state: &TeleFilesState, p: Palette) -> Element<'_, Message> {
    let t = state.config.language.strings();
    let items = state.visible_node_refs();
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
                button(text(btn_lbl).size(13).color(Color::WHITE))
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
        ViewMode::Thumbnails => grid_view(state, &items, 206.0, 174.0, 186.0, 114.0, true, p),
        ViewMode::Icons => grid_view(state, &items, 148.0, 134.0, 128.0, 78.0, false, p),
    };

    container(content)
        .width(Length::Fill)
        .height(Length::Fill)
        .style(theme::card_style(p))
        .into()
}

const DETAILS_ROW_H: f32 = 44.0;
const DETAILS_ROW_GAP: f32 = 2.0;
const DETAILS_ROW_STRIDE: f32 = DETAILS_ROW_H + DETAILS_ROW_GAP;
const SCROLL_OVERSCAN_ROWS: usize = 8;

fn visible_row_window(total: usize, stride: f32, scroll_y: f32, viewport_h: f32) -> (usize, usize) {
    if total == 0 {
        return (0, 0);
    }
    let first_visible = (scroll_y.max(0.0) / stride).floor() as usize;
    let visible_count = (viewport_h.max(120.0) / stride).ceil() as usize;
    let start = first_visible.saturating_sub(SCROLL_OVERSCAN_ROWS);
    let end = (first_visible + visible_count + SCROLL_OVERSCAN_ROWS).min(total);
    (start.min(end), end)
}

fn details_view<'a>(
    state: &'a TeleFilesState,
    items: &[&'a IndexNode],
    p: Palette,
) -> Element<'a, Message> {
    let t = state.config.language.strings();
    let show_modified = state.window_live_width >= 900.0;
    let show_kind = state.window_live_width >= 760.0;
    let show_size = state.window_live_width >= 600.0;
    let mut header_row = row![
        text(t.name)
            .size(12)
            .color(p.text_muted)
            .width(Length::Fill),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    if show_kind {
        header_row = header_row.push(
            text(t.kind)
                .size(12)
                .color(p.text_muted)
                .width(Length::Fixed(64.0)),
        );
    }
    if show_size {
        header_row = header_row.push(
            text(t.size)
                .size(12)
                .color(p.text_muted)
                .width(Length::Fixed(72.0)),
        );
    }
    if show_modified {
        header_row = header_row.push(
            text(t.modified)
                .size(12)
                .color(p.text_muted)
                .width(Length::Fixed(116.0)),
        );
    }
    header_row = header_row.push(
        text("Actions")
            .size(12)
            .color(p.text_muted)
            .width(Length::Fixed(122.0)),
    );
    let header = container(header_row).padding([10, 14]);

    let (start, end) = visible_row_window(
        items.len(),
        DETAILS_ROW_STRIDE,
        state.browser_scroll_y,
        state.browser_viewport_h,
    );
    let mut list = column![].spacing(DETAILS_ROW_GAP).padding([6, 8]);
    if start > 0 {
        let top_h = (start as f32 * DETAILS_ROW_STRIDE - DETAILS_ROW_GAP).max(0.0);
        list = list.push(space::vertical().height(Length::Fixed(top_h)));
    }
    let show_sub_path =
        state.active_section != ActiveSection::Drive || !state.search_query.trim().is_empty();
    for item in &items[start..end] {
        let selected = state.selected_path.as_deref() == Some(item.path.as_str());
        let is_offline = state.offline.is_marked(&item.drive_id, &item.path);

        let mut badges = row![].spacing(4).align_y(Alignment::Center);
        if item.encrypted {
            badges = badges.push(icons::lock(12.0, p.orange));
        }
        if is_offline {
            badges = badges.push(icons::pin(12.0, p.success));
        }
        if let Some(dur) = item.duration_ms {
            badges = badges.push(
                container(text(format_duration_ms(dur)).size(10).color(p.text_muted))
                    .padding([1, 5])
                    .style(theme::pill_style(p.surface_alt, p.text_muted)),
            );
        }
        if item.incomplete {
            badges = badges.push(
                container(text("incomplete").size(10).color(p.danger))
                    .padding([1, 5])
                    .style(theme::pill_style(p.danger_soft, p.danger)),
            );
        }

        let leading: Element<'_, Message> = if item.kind == NodeKind::Dir {
            icons::category_icon(item.category(), 20.0, p).into()
        } else if let Some(handle) = state.thumb_handle_for(item) {
            match handle {
                ThumbHandle::Raster(h) => container(
                    image(h.clone())
                        .width(Length::Fixed(28.0))
                        .height(Length::Fixed(24.0))
                        .content_fit(ContentFit::Cover),
                )
                .clip(true)
                .style(move |_| container::Style {
                    border: Border {
                        radius: 4.0.into(),
                        color: p.border,
                        width: 1.0,
                    },
                    ..Default::default()
                })
                .into(),
                ThumbHandle::Svg(h) => svg(h.clone())
                    .width(Length::Fixed(28.0))
                    .height(Length::Fixed(22.0))
                    .into(),
            }
        } else {
            icons::category_icon(item.category(), 20.0, p).into()
        };

        let name_cell = row![
            leading,
            column![
                row![text(item.name.clone()).size(13).color(p.text), badges]
                    .spacing(5)
                    .align_y(Alignment::Center),
                if show_sub_path {
                    text(item.path.clone()).size(10).color(p.text_muted)
                } else {
                    text("").size(1)
                },
            ]
            .spacing(1),
        ]
        .spacing(10)
        .align_y(Alignment::Center)
        .width(Length::Fill);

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
                    .on_press(Message::RestoreItem((*item).clone())),
                button(text("Delete").size(11))
                    .padding([3, 7])
                    .style(theme::danger_btn(p))
                    .on_press(Message::OpenPermanentDeleteConfirm((*item).clone())),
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
                    .on_press(Message::ToggleFavorite((*item).clone())),
                button(icons::pin(
                    14.0,
                    if is_offline { p.success } else { p.text_muted }
                ))
                .padding([3, 5])
                .style(theme::nav_btn(p, false))
                .on_press(Message::ToggleOffline((*item).clone())),
                if item.kind == NodeKind::Dir {
                    button(text("Open").size(11))
                        .padding([3, 7])
                        .style(theme::secondary_btn(p))
                        .on_press(Message::OpenItem((*item).clone()))
                } else {
                    button(icons::download(14.0, p.accent))
                        .padding([3, 5])
                        .style(theme::nav_btn(p, false))
                        .on_press(Message::DownloadSelected((*item).clone()))
                },
                button(icons::trash(14.0, p.danger))
                    .padding([3, 5])
                    .style(theme::nav_btn(p, false))
                    .on_press(Message::OpenTrashConfirm((*item).clone())),
            ]
            .spacing(2)
            .width(Length::Fixed(122.0))
            .into()
        };

        let mut row_cells = row![name_cell].spacing(8).align_y(Alignment::Center);
        if show_kind {
            row_cells = row_cells.push(
                text(kind_label)
                    .size(12)
                    .color(p.text_muted)
                    .width(Length::Fixed(64.0)),
            );
        }
        if show_size {
            row_cells = row_cells.push(
                text(size_label)
                    .size(12)
                    .color(p.text_muted)
                    .width(Length::Fixed(72.0)),
            );
        }
        if show_modified {
            row_cells = row_cells.push(
                text(format_timestamp_ms(item.mtime_ms))
                    .size(11)
                    .color(p.text_muted)
                    .width(Length::Fixed(116.0)),
            );
        }
        row_cells = row_cells.push(actions);

        let row_widget = button(row_cells)
            .width(Length::Fill)
            .height(Length::Fixed(DETAILS_ROW_H))
            .padding([6, 10])
            .style(theme::row_btn(p, selected))
            .on_press(if selected {
                if item.kind == NodeKind::Dir {
                    Message::OpenItem((*item).clone())
                } else {
                    Message::OpenPreview((*item).clone())
                }
            } else {
                Message::SelectItem(Some(item.path.clone()))
            });

        list = list.push(row_widget);
    }
    if end < items.len() {
        let rem = items.len() - end;
        let bot_h = (rem as f32 * DETAILS_ROW_STRIDE - DETAILS_ROW_GAP).max(0.0);
        list = list.push(space::vertical().height(Length::Fixed(bot_h)));
    }

    column![
        header,
        rule::horizontal(1),
        scrollable(list)
            .id("browser-scroll")
            .height(Length::Fill)
            .on_scroll(Message::BrowserScrolled)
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

fn truncate_name(name: &str, max_chars: usize) -> String {
    if name.chars().count() <= max_chars {
        name.to_string()
    } else {
        let mut s: String = name.chars().take(max_chars - 1).collect();
        s.push('…');
        s
    }
}

/// Renders a crisp Teldra-style preview frame (real photo, video frame + play button + duration,
/// album cover, text-page SVG, or color-coded document badge SVG).
pub fn preview_tile_widget<'a>(
    state: &'a TeleFilesState,
    item: &IndexNode,
    w: f32,
    h: f32,
    p: Palette,
) -> Element<'a, Message> {
    if item.kind == NodeKind::Dir {
        return container(icons::folder((h * 0.56).min(56.0), p.accent))
            .width(Length::Fixed(w))
            .height(Length::Fixed(h))
            .align_x(iced::alignment::Horizontal::Center)
            .align_y(iced::alignment::Vertical::Center)
            .style(move |_| container::Style {
                background: Some(p.accent_soft.into()),
                border: Border {
                    radius: 8.0.into(),
                    color: p.border,
                    width: 1.0,
                },
                ..Default::default()
            })
            .into();
    }

    let is_video = item.mime.starts_with("video/") || is_video_file(&item.name);
    let has_raster = matches!(state.thumb_handle_for(item), Some(ThumbHandle::Raster(_)));

    let base: Element<'a, Message> = match state.thumb_handle_for(item) {
        Some(ThumbHandle::Raster(handle)) => container(
            image(handle.clone())
                .width(Length::Fixed(w - 2.0))
                .height(Length::Fixed(h - 2.0))
                .content_fit(ContentFit::Contain),
        )
        .width(Length::Fixed(w))
        .height(Length::Fixed(h))
        .align_x(iced::alignment::Horizontal::Center)
        .align_y(iced::alignment::Vertical::Center)
        .clip(true)
        .style(move |_| container::Style {
            background: Some(
                if is_video {
                    Color::from_rgb(0.06, 0.09, 0.15)
                } else {
                    p.surface_alt
                }
                .into(),
            ),
            border: Border {
                radius: 8.0.into(),
                color: p.border,
                width: 1.0,
            },
            ..Default::default()
        })
        .into(),
        Some(ThumbHandle::Svg(handle)) => container(
            svg(handle.clone())
                .width(Length::Fixed(w))
                .height(Length::Fixed(h))
                .content_fit(ContentFit::Contain),
        )
        .width(Length::Fixed(w))
        .height(Length::Fixed(h))
        .align_x(iced::alignment::Horizontal::Center)
        .align_y(iced::alignment::Vertical::Center)
        .clip(true)
        .style(move |_| container::Style {
            background: Some(p.surface_alt.into()),
            border: Border {
                radius: 8.0.into(),
                color: p.border,
                width: 1.0,
            },
            ..Default::default()
        })
        .into(),
        None => container(icons::doc_badge(&ext_of(&item.name), w, h))
            .width(Length::Fixed(w))
            .height(Length::Fixed(h))
            .align_x(iced::alignment::Horizontal::Center)
            .align_y(iced::alignment::Vertical::Center)
            .clip(true)
            .style(move |_| container::Style {
                background: Some(p.surface_alt.into()),
                border: Border {
                    radius: 8.0.into(),
                    color: p.border,
                    width: 1.0,
                },
                ..Default::default()
            })
            .into(),
    };

    // Overlays: video play button + duration pill, lock / offline badges
    let mut overlay_col = column![].width(Length::Fixed(w)).height(Length::Fixed(h));

    // Top row: subtle status badges (encrypted / offline)
    let mut top_row = row![].padding(6).width(Length::Fill);
    if item.encrypted {
        top_row = top_row.push(
            container(icons::lock(11.0, Color::WHITE))
                .padding([3, 5])
                .style(|_| container::Style {
                    background: Some(Color::from_rgba(0.85, 0.35, 0.15, 0.90).into()),
                    border: Border {
                        radius: 6.0.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }),
        );
    }
    top_row = top_row.push(space::horizontal());
    if state.offline.is_marked(&item.drive_id, &item.path) {
        top_row = top_row.push(
            container(icons::pin(11.0, Color::WHITE))
                .padding([3, 5])
                .style(|_| container::Style {
                    background: Some(Color::from_rgba(0.09, 0.54, 0.33, 0.90).into()),
                    border: Border {
                        radius: 6.0.into(),
                        ..Default::default()
                    },
                    ..Default::default()
                }),
        );
    }
    overlay_col = overlay_col.push(top_row);

    // Center play circle on raster video thumbnails (matching Teldra's video grid)
    if is_video && has_raster {
        overlay_col = overlay_col.push(
            container(icons::play_badge(38.0))
                .width(Length::Fill)
                .height(Length::Fill)
                .center_x(Length::Fill)
                .center_y(Length::Fill),
        );
    } else {
        overlay_col = overlay_col.push(space::vertical());
    }

    // Bottom-right duration pill for videos/audio
    if let Some(dur) = item.duration_ms {
        overlay_col = overlay_col.push(
            row![
                space::horizontal(),
                container(text(format_duration_ms(dur)).size(10).color(Color::WHITE),)
                    .padding([2, 6])
                    .style(|_| container::Style {
                        background: Some(Color::from_rgba(0.04, 0.07, 0.12, 0.80).into()),
                        border: Border {
                            radius: 4.0.into(),
                            ..Default::default()
                        },
                        ..Default::default()
                    }),
            ]
            .padding(6)
            .width(Length::Fill),
        );
    }

    stack![base, overlay_col]
        .width(Length::Fixed(w))
        .height(Length::Fixed(h))
        .into()
}

#[allow(clippy::too_many_arguments)]
fn grid_view<'a>(
    state: &'a TeleFilesState,
    items: &[&'a IndexNode],
    card_w: f32,
    card_h: f32,
    thumb_w: f32,
    thumb_h: f32,
    show_meta: bool,
    p: Palette,
) -> Element<'a, Message> {
    const GRID_GAP: f32 = 12.0;
    let sidebar_w = if state.window_live_width < 820.0 {
        174.0
    } else {
        238.0
    };
    let inspector_w = if state.config.show_inspector && state.window_live_width >= 940.0 {
        294.0
    } else {
        0.0
    };
    let avail_w = (state.window_live_width - sidebar_w - inspector_w - 64.0).max(card_w);
    let per_row = ((avail_w + GRID_GAP) / (card_w + GRID_GAP))
        .floor()
        .clamp(1.0, 8.0) as usize;
    let max_name = if show_meta { 24 } else { 17 };
    let total_rows = items.len().div_ceil(per_row);
    let stride = card_h + GRID_GAP;
    let (start_row, end_row) = visible_row_window(
        total_rows,
        stride,
        state.browser_scroll_y,
        state.browser_viewport_h,
    );

    let mut rows_col = column![].spacing(GRID_GAP).padding(14);
    if start_row > 0 {
        let top_h = (start_row as f32 * stride - GRID_GAP).max(0.0);
        rows_col = rows_col.push(space::vertical().height(Length::Fixed(top_h)));
    }
    for row_idx in start_row..end_row {
        let from = row_idx * per_row;
        let to = (from + per_row).min(items.len());
        let mut r = Row::new().spacing(GRID_GAP);
        for item in &items[from..to] {
            let selected = state.selected_path.as_deref() == Some(item.path.as_str());
            let sub_line = if item.kind == NodeKind::Dir {
                "Folder".to_string()
            } else if show_meta {
                match (item.width, item.height) {
                    (Some(w), Some(h)) => format!("{} · {w}×{h}", format_bytes(item.size)),
                    _ => format!("{} · {}", short_kind_label(item), format_bytes(item.size)),
                }
            } else {
                format_bytes(item.size)
            };

            let tile = button(
                column![
                    preview_tile_widget(state, item, thumb_w, thumb_h, p),
                    text(truncate_name(&item.name, max_name))
                        .size(12)
                        .color(p.text),
                    text(sub_line).size(10).color(p.text_muted),
                ]
                .spacing(5)
                .align_x(Alignment::Center)
                .width(Length::Fill),
            )
            .width(Length::Fixed(card_w))
            .height(Length::Fixed(card_h))
            .padding(9)
            .style(theme::row_btn(p, selected))
            .on_press(if selected {
                if item.kind == NodeKind::Dir {
                    Message::OpenItem((*item).clone())
                } else {
                    Message::OpenPreview((*item).clone())
                }
            } else {
                Message::SelectItem(Some(item.path.clone()))
            });
            r = r.push(tile);
        }
        rows_col = rows_col.push(r);
    }
    if end_row < total_rows {
        let rem = total_rows - end_row;
        let bot_h = (rem as f32 * stride - GRID_GAP).max(0.0);
        rows_col = rows_col.push(space::vertical().height(Length::Fixed(bot_h)));
    }
    scrollable(rows_col)
        .id("browser-scroll")
        .height(Length::Fill)
        .on_scroll(Message::BrowserScrolled)
        .style(theme::clean_scroll(p))
        .into()
}

#[cfg(test)]
mod tests {
    use super::visible_row_window;

    #[test]
    fn visible_row_window_clamps_and_applies_overscan() {
        assert_eq!(visible_row_window(0, 46.0, 0.0, 600.0), (0, 0));
        assert_eq!(visible_row_window(5, 46.0, 0.0, 600.0), (0, 5));
        let (start, end) = visible_row_window(1000, 46.0, 4600.0, 460.0);
        assert_eq!(start, 92);
        assert_eq!(end, 118);
        let (end_start, end_end) = visible_row_window(100, 46.0, 99999.0, 460.0);
        assert!(end_start <= end_end);
        assert_eq!(end_end, 100);
    }
}
