use iced::widget::{button, container, scrollable, text_input};
use iced::{Border, Color, Shadow, Theme};

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub is_dark: bool,
    pub bg: Color,
    pub sidebar: Color,
    pub surface: Color,
    pub surface_alt: Color,
    pub border: Color,
    pub text: Color,
    pub text_muted: Color,
    pub accent: Color,
    pub accent_hover: Color,
    pub accent_soft: Color,
    pub orange: Color,
    pub orange_soft: Color,
    pub success: Color,
    pub success_soft: Color,
    pub warning: Color,
    pub danger: Color,
    pub danger_soft: Color,
}

impl Palette {
    pub const LIGHT: Palette = Palette {
        is_dark: false,
        bg: Color::from_rgb(0.957, 0.969, 0.984), // #F4F7FB
        sidebar: Color::WHITE,                    // #FFFFFF
        surface: Color::WHITE,                    // #FFFFFF
        surface_alt: Color::from_rgb(0.933, 0.953, 0.980), // #EEF3FA
        border: Color::from_rgb(0.875, 0.906, 0.945), // #DFE7F1
        text: Color::from_rgb(0.086, 0.125, 0.196), // #162032
        text_muted: Color::from_rgb(0.329, 0.396, 0.494), // #54657E
        accent: Color::from_rgb(0.106, 0.431, 0.953), // #1B6EF3
        accent_hover: Color::from_rgb(0.078, 0.349, 0.800), // #1459CC
        accent_soft: Color::from_rgb(0.914, 0.949, 1.0), // #E9F2FF
        orange: Color::from_rgb(0.851, 0.345, 0.149), // #D95826
        orange_soft: Color::from_rgb(1.0, 0.941, 0.914), // #FFF0E9
        success: Color::from_rgb(0.086, 0.541, 0.333), // #168A55
        success_soft: Color::from_rgb(0.902, 0.969, 0.933), // #E6F7EE
        warning: Color::from_rgb(0.718, 0.431, 0.0), // #B76E00
        danger: Color::from_rgb(0.788, 0.165, 0.165), // #C92A2A
        danger_soft: Color::from_rgb(1.0, 0.922, 0.922), // #FFEBEB
    };

    pub const DARK: Palette = Palette {
        is_dark: true,
        bg: Color::from_rgb(0.059, 0.086, 0.137), // #0F1623
        sidebar: Color::from_rgb(0.078, 0.114, 0.180), // #141D2E
        surface: Color::from_rgb(0.094, 0.133, 0.208), // #182235
        surface_alt: Color::from_rgb(0.118, 0.165, 0.255), // #1E2A41
        border: Color::from_rgb(0.145, 0.200, 0.298), // #25334C
        text: Color::from_rgb(0.922, 0.945, 0.980), // #EBF1FA
        text_muted: Color::from_rgb(0.588, 0.655, 0.761), // #96A7C2
        accent: Color::from_rgb(0.294, 0.569, 1.0), // #4B91FF
        accent_hover: Color::from_rgb(0.412, 0.647, 1.0), // #69A5FF
        accent_soft: Color::from_rgb(0.114, 0.184, 0.302), // #1D2F4D
        orange: Color::from_rgb(0.941, 0.486, 0.255), // #F07C41
        orange_soft: Color::from_rgb(0.243, 0.141, 0.106), // #3E241B
        success: Color::from_rgb(0.251, 0.753, 0.525), // #40C086
        success_soft: Color::from_rgb(0.086, 0.212, 0.161), // #163629
        warning: Color::from_rgb(0.957, 0.698, 0.220), // #F4B238
        danger: Color::from_rgb(0.941, 0.369, 0.369), // #F05E5E
        danger_soft: Color::from_rgb(0.255, 0.114, 0.129), // #411D21
    };

    pub fn from_dark(dark: bool) -> Self {
        if dark { Self::DARK } else { Self::LIGHT }
    }

    pub fn iced_theme(self) -> Theme {
        if self.is_dark {
            Theme::Dark
        } else {
            Theme::Light
        }
    }
}

pub fn app_bg(p: Palette) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(p.bg.into()),
        text_color: Some(p.text),
        ..Default::default()
    }
}

pub fn sidebar_style(p: Palette) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(p.sidebar.into()),
        border: Border {
            color: p.border,
            width: 1.0,
            radius: 0.0.into(),
        },
        text_color: Some(p.text),
        ..Default::default()
    }
}

pub fn card_style(p: Palette) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(p.surface.into()),
        border: Border {
            color: p.border,
            width: 1.0,
            radius: 12.0.into(),
        },
        text_color: Some(p.text),
        shadow: Shadow::default(),
        ..Default::default()
    }
}

pub fn pill_style(bg: Color, fg: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(bg.into()),
        text_color: Some(fg),
        border: Border {
            radius: 999.0.into(),
            ..Default::default()
        },
        ..Default::default()
    }
}

pub fn primary_btn(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let bg = match status {
            button::Status::Hovered | button::Status::Pressed => p.accent_hover,
            button::Status::Disabled => p.border,
            _ => p.accent,
        };
        button::Style {
            background: Some(bg.into()),
            text_color: Color::WHITE,
            border: Border {
                radius: 8.0.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

pub fn danger_btn(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let bg = match status {
            button::Status::Hovered | button::Status::Pressed => p.danger,
            _ => p.danger_soft,
        };
        let fg = match status {
            button::Status::Hovered | button::Status::Pressed => Color::WHITE,
            _ => p.danger,
        };
        button::Style {
            background: Some(bg.into()),
            text_color: fg,
            border: Border {
                color: p.danger,
                width: 1.0,
                radius: 8.0.into(),
            },
            ..Default::default()
        }
    }
}

pub fn secondary_btn(p: Palette) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let bg = match status {
            button::Status::Hovered => p.accent_soft,
            button::Status::Pressed => p.border,
            _ => p.surface,
        };
        button::Style {
            background: Some(bg.into()),
            text_color: p.text,
            border: Border {
                color: p.border,
                width: 1.0,
                radius: 8.0.into(),
            },
            ..Default::default()
        }
    }
}

pub fn nav_btn(p: Palette, active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let bg = if active {
            Some(p.accent_soft.into())
        } else if matches!(status, button::Status::Hovered) {
            Some(p.surface_alt.into())
        } else {
            None
        };
        button::Style {
            background: bg,
            text_color: if active { p.accent } else { p.text },
            border: Border {
                radius: 8.0.into(),
                ..Default::default()
            },
            ..Default::default()
        }
    }
}

pub fn row_btn(p: Palette, selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, status| {
        let bg = if selected {
            Some(p.accent_soft.into())
        } else if matches!(status, button::Status::Hovered) {
            Some(p.surface_alt.into())
        } else {
            Some(Color::TRANSPARENT.into())
        };
        button::Style {
            background: bg,
            text_color: p.text,
            border: Border {
                color: if selected {
                    p.accent
                } else {
                    Color::TRANSPARENT
                },
                width: if selected { 1.0 } else { 0.0 },
                radius: 8.0.into(),
            },
            ..Default::default()
        }
    }
}

pub fn input_style(p: Palette) -> impl Fn(&Theme, text_input::Status) -> text_input::Style {
    move |_, status| {
        let border_color = match status {
            text_input::Status::Focused { .. } => p.accent,
            _ => p.border,
        };
        text_input::Style {
            background: p.surface.into(),
            border: Border {
                color: border_color,
                width: 1.0,
                radius: 8.0.into(),
            },
            icon: p.text_muted,
            placeholder: p.text_muted,
            value: p.text,
            selection: p.accent_soft,
        }
    }
}

pub fn clean_scroll(p: Palette) -> impl Fn(&Theme, scrollable::Status) -> scrollable::Style {
    move |_, _| scrollable::Style {
        container: container::Style::default(),
        vertical_rail: scrollable::Rail {
            background: None,
            border: Border::default(),
            scroller: scrollable::Scroller {
                background: p.border.into(),
                border: Border {
                    radius: 4.0.into(),
                    ..Default::default()
                },
            },
        },
        horizontal_rail: scrollable::Rail {
            background: None,
            border: Border::default(),
            scroller: scrollable::Scroller {
                background: p.border.into(),
                border: Border {
                    radius: 4.0.into(),
                    ..Default::default()
                },
            },
        },
        gap: None,
        auto_scroll: scrollable::AutoScroll {
            background: p.surface.into(),
            border: Border::default(),
            shadow: Shadow::default(),
            icon: p.text_muted,
        },
    }
}

pub fn tooltip_style(p: Palette) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(p.surface.into()),
        text_color: Some(p.text),
        border: Border {
            color: p.border,
            width: 1.0,
            radius: 6.0.into(),
        },
        shadow: Shadow {
            color: Color::from_rgba(0.0, 0.0, 0.0, if p.is_dark { 0.35 } else { 0.12 }),
            offset: iced::Vector::new(0.0, 2.0),
            blur_radius: 6.0,
        },
        ..Default::default()
    }
}
