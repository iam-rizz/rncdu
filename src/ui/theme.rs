//! Colors by role. The background of the terminal is never changed.

use ratatui::style::{Color, Modifier, Style};

#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum ThemeName {
    Dark,
    Light,
    /// No colors
    Mono,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Theme {
    pub text: Style,
    /// Labels, key hints and items that are not counted.
    pub muted: Style,
    pub accent: Style,
    pub dir: Style,
    pub warn: Style,
    /// Only for deleting.
    pub danger: Style,
    /// Painted over the selected row.
    pub selection: Style,
}

impl Theme {
    /// Without `truecolor`, only the 16 colors every terminal has are used.
    pub fn new(name: ThemeName, truecolor: bool) -> Self {
        let rgb = |hex: u32| Style::new().fg(Color::from_u32(hex));
        let ansi = |color: Color| Style::new().fg(color);
        // One solid row: single colors would turn into a patchwork when reversed.
        let reversed = Style::new()
            .fg(Color::Reset)
            .bg(Color::Reset)
            .add_modifier(Modifier::REVERSED);
        let highlight = |hex: u32| {
            Style::new()
                .bg(Color::from_u32(hex))
                .add_modifier(Modifier::BOLD)
        };
        match (name, truecolor) {
            (ThemeName::Dark, true) => Theme {
                text: rgb(0xD8DEE4),
                muted: rgb(0x98A2AD),
                accent: rgb(0x4FB3A5),
                dir: rgb(0x7FB2E5),
                warn: rgb(0xE0A84A),
                danger: rgb(0xF07F6E),
                selection: highlight(0x2A3540),
            },
            (ThemeName::Light, true) => Theme {
                text: rgb(0x24292F),
                muted: rgb(0x57606A),
                accent: rgb(0x0B6E62),
                dir: rgb(0x0A5CA8),
                warn: rgb(0x8A5300),
                danger: rgb(0xB3261E),
                selection: highlight(0xD5E6E3),
            },
            (ThemeName::Dark, false) => Theme {
                text: Style::new(),
                muted: ansi(Color::Gray),
                accent: ansi(Color::Cyan),
                dir: ansi(Color::LightBlue),
                warn: ansi(Color::Yellow),
                danger: ansi(Color::LightRed),
                selection: reversed,
            },
            (ThemeName::Light, false) => Theme {
                text: Style::new(),
                muted: ansi(Color::DarkGray),
                accent: ansi(Color::Cyan),
                dir: ansi(Color::Blue),
                warn: ansi(Color::Red),
                danger: ansi(Color::Red),
                selection: reversed,
            },
            (ThemeName::Mono, _) => Theme {
                text: Style::new(),
                muted: Style::new().add_modifier(Modifier::DIM),
                accent: Style::new().add_modifier(Modifier::BOLD),
                dir: Style::new(),
                warn: Style::new().add_modifier(Modifier::BOLD),
                danger: Style::new().add_modifier(Modifier::BOLD),
                selection: reversed,
            },
        }
    }
}
