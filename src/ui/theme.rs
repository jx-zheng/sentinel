use crate::config::ColorMode;
use ratatui::style::{Color, Modifier, Style};
use ratatui::widgets::BorderType;
use std::env;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorDepth {
    TrueColor,
    Ansi256,
    Basic,
}

#[derive(Debug, Clone)]
pub struct Theme {
    pub ascii: bool,
    pub border: Color,
    pub title: Color,
    pub text: Color,
    pub muted: Color,
    pub accent: Color,
    pub ok: Color,
    pub warn: Color,
    pub crit: Color,
}

impl Theme {
    pub fn from_config(mode: ColorMode, ascii: bool) -> Self {
        let depth = match mode {
            ColorMode::Auto => detect_color_depth(),
            ColorMode::Truecolor => ColorDepth::TrueColor,
            ColorMode::Ansi256 => ColorDepth::Ansi256,
            ColorMode::Basic => ColorDepth::Basic,
        };

        match depth {
            ColorDepth::TrueColor => Self {
                ascii,
                border: Color::Rgb(54, 66, 82),
                title: Color::Rgb(130, 178, 212),
                text: Color::Rgb(216, 224, 234),
                muted: Color::Rgb(118, 130, 148),
                accent: Color::Rgb(108, 172, 206),
                ok: Color::Rgb(104, 188, 136),
                warn: Color::Rgb(224, 176, 92),
                crit: Color::Rgb(224, 104, 104),
            },
            ColorDepth::Ansi256 => Self {
                ascii,
                border: Color::Indexed(240),
                title: Color::Indexed(110),
                text: Color::Indexed(252),
                muted: Color::Indexed(244),
                accent: Color::Indexed(74),
                ok: Color::Indexed(114),
                warn: Color::Indexed(215),
                crit: Color::Indexed(203),
            },
            ColorDepth::Basic => Self {
                ascii,
                border: Color::DarkGray,
                title: Color::Cyan,
                text: Color::White,
                muted: Color::Gray,
                accent: Color::Cyan,
                ok: Color::Green,
                warn: Color::Yellow,
                crit: Color::Red,
            },
        }
    }

    pub fn border_type(&self) -> BorderType {
        if self.ascii {
            BorderType::Plain
        } else {
            BorderType::Rounded
        }
    }

    pub fn title_style(&self) -> Style {
        Style::default().fg(self.title).add_modifier(Modifier::BOLD)
    }

    pub fn border_style(&self) -> Style {
        Style::default().fg(self.border)
    }

    pub fn text_style(&self) -> Style {
        Style::default().fg(self.text)
    }

    pub fn muted_style(&self) -> Style {
        Style::default().fg(self.muted)
    }

    pub fn threshold_color(&self, val: f32, warn: f32, crit: f32) -> Color {
        if val >= crit {
            self.crit
        } else if val >= warn {
            self.warn
        } else {
            self.ok
        }
    }

    /// For quota remaining: high percentage is healthy, low percentage is warn/crit.
    pub fn remaining_color(&self, pct_remaining: f64) -> Color {
        if pct_remaining <= 15.0 {
            self.crit
        } else if pct_remaining <= 35.0 {
            self.warn
        } else {
            self.ok
        }
    }
}

fn detect_color_depth() -> ColorDepth {
    if let Ok(ct) = env::var("COLORTERM") {
        let lower = ct.to_lowercase();
        if lower.contains("truecolor") || lower.contains("24bit") {
            return ColorDepth::TrueColor;
        }
    }
    if let Ok(term) = env::var("TERM") {
        if term.contains("256color") {
            return ColorDepth::Ansi256;
        }
        if term == "linux" || term == "vt100" || term == "dumb" {
            return ColorDepth::Basic;
        }
    }
    ColorDepth::Ansi256
}
