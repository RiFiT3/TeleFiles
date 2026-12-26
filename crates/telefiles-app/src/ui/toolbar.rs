use crate::icons;
use crate::messages::{ActiveSection, Message};
use crate::state::TeleFilesState;
use crate::theme::{self, Palette};
use iced::widget::{button, container, pick_list, row, space, text, text_input};
use iced::{Alignment, Element, Length};
use telefiles_core::config::{SortField, SortOrder, ViewMode};

pub fn view(state: &TeleFilesState, p: Palette) -> Element<'_, Message> {
    let t = state.config.language.strings();

    let title_area: Element<'_, Message> = match state.active_section {
        ActiveSection::Drive => {
            let drive_label = state
                .active_drive_entry()
                .map(|d| d.descriptor.label.clone())
                .unwrap_or_else(|| "Drive".into());
            let mut crumbs = row![
                button(text("←").size(14))
                    .padding([5, 9])
                    .style(theme::secondary_btn(p))
                    .on_press(Message::NavigateBack),
                button(text("↑").size(14))
                    .padding([5, 9])
                    .style(theme::secondary_btn(p))
                    .on_press(Message::NavigateUp),
                button(text(drive_label).size(13).color(p.accent))
                    .padding([5, 8])
                    .style(theme::nav_btn(p, state.current_path == "/"))
                    .on_press(Message::NavigateTo("/".into())),
            ]
            .spacing(4)
            .align_y(Alignment::Center);

            let mut acc = String::new();
            for seg in state.current_path.split('/').filter(|s| !s.is_empty()) {
                acc.push('/');
                acc.push_str(seg);
                let target = acc.clone();
                let is_last = target == state.current_path;
                crumbs = crumbs.push(text("/").size(13).color(p.text_muted));
                crumbs = crumbs.push(
                    button(text(seg.to_string()).size(13).color(if is_last {
                        p.text
                    } else {
                        p.accent
                    }))
                    .padding([5, 8])
                    .style(theme::nav_btn(p, is_last))
                    .on_press(Message::NavigateTo(target)),
                );
            }
            crumbs.into()
        }
        ActiveSection::Favorites => text(t.favorites).size(19).color(p.text).into(),
        ActiveSection::Offline => text(t.offline).size(19).color(p.text).into(),
        ActiveSection::Trash => text(t.trash).size(19).color(p.text).into(),
        ActiveSection::Transfers => text(t.transfers).size(19).color(p.text).into(),
        ActiveSection::Sync => text(t.folder_sync).size(19).color(p.text).into(),
        ActiveSection::Encryption => text(t.encryption).size(19).color(p.text).into(),
        ActiveSection::Settings => text(t.settings).size(19).color(p.text).into(),
    };

    let show_file_tools = matches!(
        state.active_section,
        ActiveSection::Drive
            | ActiveSection::Favorites
            | ActiveSection::Offline
            | ActiveSection::Trash
    );

    let compact = state.window_live_width < 940.0;
    let mut controls = row![].spacing(6).align_y(Alignment::Center);
    if show_file_tools {
        let search = text_input(t.search_placeholder, &state.search_query)
            .on_input(Message::SearchChanged)
            .padding([5, 9])
            .size(12)
            .width(Length::Fixed(if compact { 118.0 } else { 165.0 }))
            .style(theme::input_style(p));
        controls = controls.push(search);

        let sort_options = vec![
            SortOption(SortField::Name, t.name),
            SortOption(SortField::Size, t.size),
            SortOption(SortField::Modified, t.modified),
            SortOption(SortField::Kind, t.kind),
        ];
        let selected_sort = sort_options
            .iter()
            .find(|o| o.0 == state.config.sort_field)
            .copied();
        controls = controls.push(
            pick_list(sort_options, selected_sort, |opt| {
                Message::SetSortField(opt.0)
            })
            .text_size(12)
            .padding([4, 8]),
        );
        controls = controls.push(
            button(
                text(if state.config.sort_order == SortOrder::Asc {
                    "↑"
                } else {
                    "↓"
                })
                .size(12),
            )
            .padding([5, 8])
            .style(theme::secondary_btn(p))
            .on_press(Message::ToggleSortOrder),
        );

        controls = controls.push(
            row![
                view_toggle(
                    if compact { "List" } else { t.details_view },
                    state.is_view_mode(ViewMode::Details),
                    Message::SetViewMode(ViewMode::Details),
                    p
                ),
                view_toggle(
                    if compact { "Grid" } else { t.thumbnails_view },
                    state.is_view_mode(ViewMode::Thumbnails),
                    Message::SetViewMode(ViewMode::Thumbnails),
                    p
                ),
                view_toggle(
                    t.icons_view,
                    state.is_view_mode(ViewMode::Icons),
                    Message::SetViewMode(ViewMode::Icons),
                    p
                ),
            ]
            .spacing(2),
        );
    }

    let mut action_row = row![].spacing(6).align_y(Alignment::Center);
    if state.active_section == ActiveSection::Drive {
        let refresh_btn: Element<'_, Message> = if compact {
            button(icons::refresh(14.0, p.text))
                .padding([6, 8])
                .style(theme::secondary_btn(p))
                .on_press(Message::SyncCurrentDrive { full: false })
                .into()
        } else {
            button(
                row![icons::refresh(13.0, p.text), text(t.refresh).size(12)]
                    .spacing(4)
                    .align_y(Alignment::Center),
            )
            .padding([5, 9])
            .style(theme::secondary_btn(p))
            .on_press(Message::SyncCurrentDrive { full: false })
            .into()
        };
        let mkdir_btn: Element<'_, Message> = if compact {
            button(icons::folder_plus(14.0, p.text))
                .padding([6, 8])
                .style(theme::secondary_btn(p))
                .on_press(Message::OpenNewFolderModal)
                .into()
        } else {
            button(
                row![
                    icons::folder_plus(13.0, p.text),
                    text(t.new_folder).size(12)
                ]
                .spacing(4)
                .align_y(Alignment::Center),
            )
            .padding([5, 9])
            .style(theme::secondary_btn(p))
            .on_press(Message::OpenNewFolderModal)
            .into()
        };
        let upload_btn: Element<'_, Message> = if compact {
            button(icons::upload(14.0, iced::Color::WHITE))
                .padding([6, 9])
                .style(theme::primary_btn(p))
                .on_press(Message::PickUploadFiles)
                .into()
        } else {
            button(
                row![
                    icons::upload(13.0, iced::Color::WHITE),
                    text(t.upload).size(12).color(iced::Color::WHITE)
                ]
                .spacing(4)
                .align_y(Alignment::Center),
            )
            .padding([5, 11])
            .style(theme::primary_btn(p))
            .on_press(Message::PickUploadFiles)
            .into()
        };
        action_row = action_row.push(refresh_btn);
        action_row = action_row.push(mkdir_btn);
        action_row = action_row.push(upload_btn);
    }

    action_row = action_row.push(
        button(text(if p.is_dark { "Light" } else { "Dark" }).size(12))
            .padding([5, 9])
            .style(theme::secondary_btn(p))
            .on_press(Message::ToggleTheme),
    );

    if show_file_tools && !compact {
        action_row = action_row.push(
            button(
                text(if state.config.show_inspector {
                    "Panel ▸"
                } else {
                    "◂ Panel"
                })
                .size(12),
            )
            .padding([5, 9])
            .style(theme::secondary_btn(p))
            .on_press(Message::ToggleInspector),
        );
    }

    let top_row = row![title_area, space::horizontal(), action_row]
        .spacing(10)
        .align_y(Alignment::Center);

    let inner: Element<'_, Message> = if show_file_tools {
        iced::widget::column![
            top_row,
            row![controls, space::horizontal()]
                .spacing(8)
                .align_y(Alignment::Center),
        ]
        .spacing(8)
        .into()
    } else {
        top_row.into()
    };

    container(inner)
        .padding([10, 14])
        .width(Length::Fill)
        .style(theme::card_style(p))
        .into()
}

fn view_toggle<'a>(label: &'a str, active: bool, msg: Message, p: Palette) -> Element<'a, Message> {
    button(
        text(label)
            .size(11)
            .color(if active { p.accent } else { p.text_muted }),
    )
    .padding([5, 8])
    .style(theme::nav_btn(p, active))
    .on_press(msg)
    .into()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct SortOption(SortField, &'static str);

impl std::fmt::Display for SortOption {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self.1)
    }
}
