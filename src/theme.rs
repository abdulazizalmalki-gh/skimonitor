//! Color schemes: every color the dashboard draws comes from a `Theme`.
//!
//! Ten schemes in four families — dark, light, pastel, high contrast. The
//! default (`midnight`) is byte-for-byte the historical look: ANSI colors left
//! to the terminal palette, exactly as before themes existed. Every other
//! scheme pins concrete RGB values so it renders identically in any terminal
//! and in the browser front end.
//!
//! Switching: `t` / `T` cycle (both front ends), `--theme NAME` pins one at
//! startup, and the choice persists in `~/.config/skimonitor/theme`.

use ratatui::style::Color;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Theme {
    pub name: &'static str,
    /// family: dark | light | pastel | contrast
    pub kind: &'static str,
    /// screen background; Reset = leave it to the terminal / page default
    pub bg: Color,
    /// body text
    pub text: Color,
    /// labels, hints, secondary readouts
    pub muted: Color,
    /// section headers, active border, header chip background
    pub accent: Color,
    /// text drawn ON the accent background (active header chip)
    pub on_accent: Color,
    /// inactive card title
    pub title: Color,
    /// load heat: low / medium / high (also ok/warn/error states)
    pub heat_lo: Color,
    pub heat_mid: Color,
    pub heat_hi: Color,
    /// bright heat: GPU bar fills, live rate readouts
    pub bright_lo: Color,
    pub bright_mid: Color,
    pub bright_hi: Color,
    /// memory bar: cache segment, free segment, free legend text
    pub mem_cache: Color,
    pub mem_free: Color,
    pub mem_free_lbl: Color,
    /// swap + network rates/sparklines
    pub info: Color,
    /// GPU VRAM bar fill
    pub vram: Color,
    /// GPU process memory readout
    pub proc_mem: Color,
    /// GPU bar empty track (background)
    pub bar_track: Color,
    /// trend dots over the filled part of a GPU bar
    pub dot_fill: Color,
    /// trend dots over the empty track of a GPU bar
    pub dot_track: Color,
    /// gauge ░ track
    pub gauge_track: Color,
    /// add-host input buffer text
    pub input: Color,
}

impl Theme {
    /// heat color for a 0..100 percentage (util-like)
    pub fn heat(&self, pct: f64) -> Color {
        if pct >= 85.0 {
            self.heat_hi
        } else if pct >= 60.0 {
            self.heat_mid
        } else {
            self.heat_lo
        }
    }

    /// bright heat — for GPU bar fills and segments that must pop
    pub fn heat_bright(&self, pct: f64) -> Color {
        if pct >= 85.0 {
            self.bright_hi
        } else if pct >= 60.0 {
            self.bright_mid
        } else {
            self.bright_lo
        }
    }

    /// heat color for temperature in °C
    pub fn heat_temp(&self, t: f64) -> Color {
        if t >= 85.0 {
            self.heat_hi
        } else if t >= 65.0 {
            self.heat_mid
        } else {
            self.heat_lo
        }
    }
}

pub const THEMES: [Theme; 10] = [
    // ---- dark -------------------------------------------------------------
    // midnight: the historical default — ANSI colors, terminal palette.
    Theme {
        name: "midnight",
        kind: "dark",
        bg: Color::Reset,
        text: Color::Gray,
        muted: Color::DarkGray,
        accent: Color::Cyan,
        on_accent: Color::Black,
        title: Color::White,
        heat_lo: Color::Green,
        heat_mid: Color::Yellow,
        heat_hi: Color::Red,
        bright_lo: Color::LightGreen,
        bright_mid: Color::LightYellow,
        bright_hi: Color::LightRed,
        mem_cache: Color::Rgb(220, 180, 60),
        mem_free: Color::Rgb(60, 60, 60),
        mem_free_lbl: Color::Rgb(120, 120, 120),
        info: Color::Blue,
        vram: Color::LightMagenta,
        proc_mem: Color::Magenta,
        bar_track: Color::Rgb(55, 55, 55),
        dot_fill: Color::Black,
        dot_track: Color::Rgb(140, 140, 140),
        gauge_track: Color::DarkGray,
        input: Color::White,
    },
    // slate: cool blue-gray dark
    Theme {
        name: "slate",
        kind: "dark",
        bg: Color::Rgb(24, 28, 36),
        text: Color::Rgb(190, 200, 215),
        muted: Color::Rgb(115, 125, 142),
        accent: Color::Rgb(100, 170, 240),
        on_accent: Color::Rgb(10, 14, 20),
        title: Color::Rgb(225, 232, 242),
        heat_lo: Color::Rgb(90, 190, 120),
        heat_mid: Color::Rgb(225, 185, 80),
        heat_hi: Color::Rgb(235, 95, 90),
        bright_lo: Color::Rgb(120, 220, 150),
        bright_mid: Color::Rgb(250, 210, 100),
        bright_hi: Color::Rgb(255, 120, 115),
        mem_cache: Color::Rgb(220, 180, 60),
        mem_free: Color::Rgb(48, 54, 66),
        mem_free_lbl: Color::Rgb(135, 145, 160),
        info: Color::Rgb(90, 150, 235),
        vram: Color::Rgb(200, 130, 220),
        proc_mem: Color::Rgb(180, 110, 200),
        bar_track: Color::Rgb(44, 50, 62),
        dot_fill: Color::Rgb(12, 16, 22),
        dot_track: Color::Rgb(125, 135, 150),
        gauge_track: Color::Rgb(95, 105, 120),
        input: Color::Rgb(235, 240, 248),
    },
    // forest: green-tinted dark
    Theme {
        name: "forest",
        kind: "dark",
        bg: Color::Rgb(20, 28, 22),
        text: Color::Rgb(195, 210, 195),
        muted: Color::Rgb(110, 130, 112),
        accent: Color::Rgb(120, 200, 130),
        on_accent: Color::Rgb(10, 18, 12),
        title: Color::Rgb(225, 240, 225),
        heat_lo: Color::Rgb(110, 200, 120),
        heat_mid: Color::Rgb(220, 190, 90),
        heat_hi: Color::Rgb(235, 100, 90),
        bright_lo: Color::Rgb(140, 225, 150),
        bright_mid: Color::Rgb(245, 215, 110),
        bright_hi: Color::Rgb(255, 125, 115),
        mem_cache: Color::Rgb(220, 180, 60),
        mem_free: Color::Rgb(42, 54, 44),
        mem_free_lbl: Color::Rgb(130, 148, 132),
        info: Color::Rgb(110, 180, 220),
        vram: Color::Rgb(190, 140, 210),
        proc_mem: Color::Rgb(170, 120, 190),
        bar_track: Color::Rgb(38, 50, 40),
        dot_fill: Color::Rgb(10, 16, 12),
        dot_track: Color::Rgb(122, 142, 124),
        gauge_track: Color::Rgb(88, 108, 90),
        input: Color::Rgb(235, 245, 235),
    },
    // ---- light ------------------------------------------------------------
    // paper: neutral near-white
    Theme {
        name: "paper",
        kind: "light",
        bg: Color::Rgb(250, 250, 248),
        text: Color::Rgb(40, 44, 52),
        muted: Color::Rgb(105, 111, 123),
        accent: Color::Rgb(0, 95, 175),
        on_accent: Color::Rgb(255, 255, 255),
        title: Color::Rgb(20, 24, 32),
        heat_lo: Color::Rgb(0, 125, 60),
        heat_mid: Color::Rgb(175, 105, 0),
        heat_hi: Color::Rgb(190, 30, 30),
        bright_lo: Color::Rgb(30, 150, 70),
        bright_mid: Color::Rgb(200, 130, 0),
        bright_hi: Color::Rgb(210, 50, 45),
        mem_cache: Color::Rgb(225, 175, 60),
        mem_free: Color::Rgb(225, 226, 228),
        mem_free_lbl: Color::Rgb(115, 119, 127),
        info: Color::Rgb(30, 100, 200),
        vram: Color::Rgb(160, 60, 180),
        proc_mem: Color::Rgb(150, 50, 160),
        bar_track: Color::Rgb(228, 229, 231),
        dot_fill: Color::Rgb(252, 252, 252),
        dot_track: Color::Rgb(125, 129, 137),
        gauge_track: Color::Rgb(158, 162, 170),
        input: Color::Rgb(20, 24, 32),
    },
    // sand: warm cream (solarized-light flavor)
    Theme {
        name: "sand",
        kind: "light",
        bg: Color::Rgb(253, 246, 227),
        text: Color::Rgb(70, 60, 45),
        muted: Color::Rgb(135, 120, 95),
        accent: Color::Rgb(175, 95, 25),
        on_accent: Color::Rgb(255, 250, 240),
        title: Color::Rgb(50, 42, 30),
        heat_lo: Color::Rgb(105, 135, 40),
        heat_mid: Color::Rgb(185, 125, 20),
        heat_hi: Color::Rgb(200, 60, 40),
        bright_lo: Color::Rgb(125, 155, 50),
        bright_mid: Color::Rgb(205, 145, 30),
        bright_hi: Color::Rgb(215, 80, 55),
        mem_cache: Color::Rgb(220, 170, 70),
        mem_free: Color::Rgb(235, 225, 200),
        mem_free_lbl: Color::Rgb(135, 120, 95),
        info: Color::Rgb(50, 120, 180),
        vram: Color::Rgb(170, 80, 160),
        proc_mem: Color::Rgb(160, 70, 150),
        bar_track: Color::Rgb(238, 228, 205),
        dot_fill: Color::Rgb(252, 252, 252),
        dot_track: Color::Rgb(148, 133, 108),
        gauge_track: Color::Rgb(178, 163, 133),
        input: Color::Rgb(50, 42, 30),
    },
    // sky: cool blue-white
    Theme {
        name: "sky",
        kind: "light",
        bg: Color::Rgb(240, 246, 252),
        text: Color::Rgb(35, 45, 60),
        muted: Color::Rgb(100, 115, 135),
        accent: Color::Rgb(60, 110, 200),
        on_accent: Color::Rgb(255, 255, 255),
        title: Color::Rgb(20, 30, 45),
        heat_lo: Color::Rgb(20, 135, 85),
        heat_mid: Color::Rgb(185, 115, 10),
        heat_hi: Color::Rgb(200, 45, 50),
        bright_lo: Color::Rgb(45, 160, 105),
        bright_mid: Color::Rgb(210, 140, 25),
        bright_hi: Color::Rgb(220, 70, 65),
        mem_cache: Color::Rgb(225, 175, 70),
        mem_free: Color::Rgb(220, 230, 240),
        mem_free_lbl: Color::Rgb(105, 120, 140),
        info: Color::Rgb(40, 110, 210),
        vram: Color::Rgb(150, 80, 190),
        proc_mem: Color::Rgb(140, 70, 180),
        bar_track: Color::Rgb(222, 232, 242),
        dot_fill: Color::Rgb(252, 252, 252),
        dot_track: Color::Rgb(118, 133, 153),
        gauge_track: Color::Rgb(152, 167, 187),
        input: Color::Rgb(25, 35, 50),
    },
    // ---- pastel -----------------------------------------------------------
    // cotton: soft pastels on pink-white
    Theme {
        name: "cotton",
        kind: "pastel",
        bg: Color::Rgb(253, 246, 249),
        text: Color::Rgb(90, 82, 102),
        muted: Color::Rgb(150, 140, 162),
        accent: Color::Rgb(175, 135, 168),
        on_accent: Color::Rgb(42, 35, 50),
        title: Color::Rgb(106, 95, 115),
        heat_lo: Color::Rgb(100, 165, 105),
        heat_mid: Color::Rgb(195, 145, 70),
        heat_hi: Color::Rgb(200, 100, 100),
        bright_lo: Color::Rgb(95, 170, 100),
        bright_mid: Color::Rgb(200, 150, 60),
        bright_hi: Color::Rgb(205, 95, 95),
        mem_cache: Color::Rgb(225, 185, 110),
        mem_free: Color::Rgb(232, 222, 228),
        mem_free_lbl: Color::Rgb(140, 130, 152),
        info: Color::Rgb(110, 145, 195),
        vram: Color::Rgb(185, 135, 190),
        proc_mem: Color::Rgb(170, 110, 170),
        bar_track: Color::Rgb(234, 224, 230),
        dot_fill: Color::Rgb(252, 252, 252),
        dot_track: Color::Rgb(148, 138, 158),
        gauge_track: Color::Rgb(196, 184, 200),
        input: Color::Rgb(74, 68, 83),
    },
    // dusk: soft pastels on deep purple-gray
    Theme {
        name: "dusk",
        kind: "pastel",
        bg: Color::Rgb(38, 34, 48),
        text: Color::Rgb(207, 199, 220),
        muted: Color::Rgb(143, 134, 158),
        accent: Color::Rgb(166, 177, 225),
        on_accent: Color::Rgb(30, 27, 38),
        title: Color::Rgb(232, 226, 242),
        heat_lo: Color::Rgb(152, 201, 152),
        heat_mid: Color::Rgb(217, 179, 108),
        heat_hi: Color::Rgb(217, 138, 138),
        bright_lo: Color::Rgb(168, 216, 168),
        bright_mid: Color::Rgb(230, 201, 135),
        bright_hi: Color::Rgb(232, 157, 157),
        mem_cache: Color::Rgb(217, 179, 108),
        mem_free: Color::Rgb(58, 53, 71),
        mem_free_lbl: Color::Rgb(154, 145, 168),
        info: Color::Rgb(143, 168, 217),
        vram: Color::Rgb(199, 154, 209),
        proc_mem: Color::Rgb(181, 131, 201),
        bar_track: Color::Rgb(56, 51, 74),
        dot_fill: Color::Rgb(28, 25, 38),
        dot_track: Color::Rgb(143, 134, 158),
        gauge_track: Color::Rgb(111, 103, 128),
        input: Color::Rgb(239, 233, 247),
    },
    // ---- high contrast ----------------------------------------------------
    // hc-dark: pure black, maximum separation
    Theme {
        name: "hc-dark",
        kind: "contrast",
        bg: Color::Rgb(0, 0, 0),
        text: Color::Rgb(255, 255, 255),
        muted: Color::Rgb(195, 195, 195),
        accent: Color::Rgb(80, 220, 255),
        on_accent: Color::Rgb(0, 0, 0),
        title: Color::Rgb(255, 255, 255),
        heat_lo: Color::Rgb(0, 230, 80),
        heat_mid: Color::Rgb(255, 210, 0),
        heat_hi: Color::Rgb(255, 70, 70),
        bright_lo: Color::Rgb(60, 255, 120),
        bright_mid: Color::Rgb(255, 235, 60),
        bright_hi: Color::Rgb(255, 110, 110),
        mem_cache: Color::Rgb(255, 210, 0),
        mem_free: Color::Rgb(60, 60, 60),
        mem_free_lbl: Color::Rgb(205, 205, 205),
        info: Color::Rgb(100, 180, 255),
        vram: Color::Rgb(255, 120, 255),
        proc_mem: Color::Rgb(230, 100, 230),
        bar_track: Color::Rgb(45, 45, 45),
        dot_fill: Color::Rgb(0, 0, 0),
        dot_track: Color::Rgb(205, 205, 205),
        gauge_track: Color::Rgb(175, 175, 175),
        input: Color::Rgb(255, 255, 255),
    },
    // hc-light: pure white, maximum separation
    Theme {
        name: "hc-light",
        kind: "contrast",
        bg: Color::Rgb(255, 255, 255),
        text: Color::Rgb(0, 0, 0),
        muted: Color::Rgb(70, 70, 70),
        accent: Color::Rgb(0, 0, 200),
        on_accent: Color::Rgb(255, 255, 255),
        title: Color::Rgb(0, 0, 0),
        heat_lo: Color::Rgb(0, 120, 0),
        heat_mid: Color::Rgb(160, 90, 0),
        heat_hi: Color::Rgb(200, 0, 0),
        bright_lo: Color::Rgb(0, 150, 0),
        bright_mid: Color::Rgb(190, 110, 0),
        bright_hi: Color::Rgb(220, 0, 0),
        mem_cache: Color::Rgb(200, 150, 0),
        mem_free: Color::Rgb(210, 210, 210),
        mem_free_lbl: Color::Rgb(80, 80, 80),
        info: Color::Rgb(0, 0, 220),
        vram: Color::Rgb(160, 0, 160),
        proc_mem: Color::Rgb(150, 0, 150),
        bar_track: Color::Rgb(220, 220, 220),
        dot_fill: Color::Rgb(252, 252, 252),
        dot_track: Color::Rgb(90, 90, 90),
        gauge_track: Color::Rgb(120, 120, 120),
        input: Color::Rgb(0, 0, 0),
    },
];

pub fn names() -> Vec<&'static str> {
    THEMES.iter().map(|t| t.name).collect()
}

pub fn by_name(name: &str) -> Option<usize> {
    let name = name.trim();
    THEMES.iter().position(|t| t.name == name)
}

pub fn next(idx: usize) -> usize {
    (idx + 1) % THEMES.len()
}

pub fn prev(idx: usize) -> usize {
    (idx + THEMES.len() - 1) % THEMES.len()
}

/// `~/.config/skimonitor/theme` — one line, the scheme name.
pub fn config_path() -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(Path::new(&home).join(".config/skimonitor/theme"))
}

/// Persisted choice, or the default when absent/unreadable/unknown. A broken
/// config must never stop the monitor.
pub fn load() -> usize {
    match config_path() {
        Some(p) => load_from(&p),
        None => 0,
    }
}

pub fn load_from(path: &Path) -> usize {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|s| by_name(&s))
        .unwrap_or(0)
}

pub fn save(idx: usize) {
    if let Some(p) = config_path() {
        save_to(&p, idx);
    }
}

pub fn save_to(path: &Path, idx: usize) {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(path, THEMES[idx % THEMES.len()].name);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ten_schemes_in_four_families() {
        assert_eq!(THEMES.len(), 10);
        let mut names: Vec<&str> = THEMES.iter().map(|t| t.name).collect();
        names.sort();
        names.dedup();
        assert_eq!(names.len(), 10, "scheme names must be unique");
        let count = |k: &str| THEMES.iter().filter(|t| t.kind == k).count();
        assert_eq!(count("dark"), 3);
        assert_eq!(count("light"), 3);
        assert_eq!(count("pastel"), 2);
        assert_eq!(count("contrast"), 2);
        assert!(THEMES.iter().all(|t| matches!(t.kind, "dark" | "light" | "pastel" | "contrast")));
    }

    #[test]
    fn by_name_roundtrip_and_unknown() {
        for (i, t) in THEMES.iter().enumerate() {
            assert_eq!(by_name(t.name), Some(i));
        }
        assert_eq!(by_name("  paper  "), Some(3));
        assert_eq!(by_name("nope"), None);
        assert_eq!(by_name(""), None);
    }

    #[test]
    fn cycling_wraps_both_ways() {
        assert_eq!(next(0), 1);
        assert_eq!(next(THEMES.len() - 1), 0);
        assert_eq!(prev(0), THEMES.len() - 1);
        assert_eq!(prev(1), 0);
    }

    #[test]
    fn midnight_keeps_the_historical_heat_colors() {
        // the default scheme must render exactly as before themes existed
        let m = &THEMES[0];
        for p in [0.0, 59.9, 60.0, 84.9, 85.0, 100.0] {
            assert_eq!(m.heat(p), crate::widgets::heat(p));
            assert_eq!(m.heat_bright(p), crate::widgets::heat_bright(p));
        }
        for t in [0.0, 64.9, 65.0, 84.9, 85.0, 120.0] {
            assert_eq!(m.heat_temp(t), crate::widgets::heat_temp(t));
        }
        assert_eq!(m.bg, Color::Reset);
        assert_eq!(m.accent, Color::Cyan);
        assert_eq!(m.text, Color::Gray);
        assert_eq!(m.muted, Color::DarkGray);
    }

    #[test]
    fn persistence_roundtrip_and_bad_input_falls_back() {
        let dir = std::env::temp_dir().join(format!("skimo-theme-test-{}", std::process::id()));
        let path = dir.join("theme");
        save_to(&path, 4);
        assert_eq!(load_from(&path), 4);
        std::fs::write(&path, "not-a-scheme").unwrap();
        assert_eq!(load_from(&path), 0);
        std::fs::write(&path, "").unwrap();
        assert_eq!(load_from(&path), 0);
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(load_from(Path::new("/nonexistent/skimo/theme")), 0);
    }

    /// relative luminance of an RGB color (None for ANSI names — those are
    /// the terminal's own palette and already the accepted default look)
    fn lum(c: Color) -> Option<f64> {
        match c {
            Color::Rgb(r, g, b) => {
                let f = |v: u8| {
                    let v = v as f64 / 255.0;
                    if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
                };
                Some(0.2126 * f(r) + 0.7152 * f(g) + 0.0722 * f(b))
            }
            _ => None,
        }
    }

    #[test]
    fn every_pinned_scheme_is_readable() {
        for t in THEMES.iter() {
            let bg = match lum(t.bg) {
                Some(l) => l,
                None => continue, // midnight: terminal palette, historical look
            };
            let diff = |c: Color| (lum(c).expect("pinned scheme uses RGB") - bg).abs();
            assert!(diff(t.text) > 0.3, "{}: text vs bg", t.name);
            assert!(diff(t.muted) > 0.15, "{}: muted vs bg", t.name);
            assert!(diff(t.title) > 0.3, "{}: title vs bg", t.name);
            assert!(diff(t.input) > 0.3, "{}: input vs bg", t.name);
            // trend dots must stand out on BOTH bar backgrounds
            let track = lum(t.bar_track).unwrap();
            assert!((lum(t.dot_track).unwrap() - track).abs() > 0.1, "{}: dots on track", t.name);
            for fill in [t.bright_lo, t.bright_mid, t.bright_hi, t.vram] {
                assert!((lum(t.dot_fill).unwrap() - lum(fill).unwrap()).abs() > 0.25,
                    "{}: dots on fill {:?}", t.name, fill);
            }
            // active header chip: text on accent
            assert!((lum(t.on_accent).unwrap() - lum(t.accent).unwrap()).abs() > 0.25,
                "{}: chip text on accent", t.name);
        }
    }
}
