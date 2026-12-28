//! What the app remembers between launches: the choices made in onboarding.

use grit_theme::Style;
use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq)]
pub struct Prefs {
    pub onboarded: bool,
    pub style: Style,
    /// `None` follows the system.
    pub dark: Option<bool>,
    pub use_gpu: bool,
    /// Subject detection offered in masks.
    pub detection: bool,
    /// Ask GitHub for a newer release at launch. Off unless chosen.
    pub update_check: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self { onboarded: false, style: Style::Ascii, dark: None, use_gpu: true, detection: true, update_check: false }
    }
}

fn style_key(s: Style) -> &'static str {
    match s {
        Style::Ascii => "ascii",
        Style::Mac => "mac",
        Style::WinUi => "win",
        Style::Material => "material",
    }
}

pub fn style_from(key: &str) -> Option<Style> {
    Style::ALL.into_iter().find(|&s| style_key(s) == key)
}

impl Prefs {
    fn to_text(&self) -> String {
        let dark = match self.dark {
            None => "system",
            Some(true) => "dark",
            Some(false) => "light",
        };
        format!(
            "onboarded={}\nstyle={}\nmode={dark}\ngpu={}\ndetection={}\nupdates={}\n",
            self.onboarded,
            style_key(self.style),
            self.use_gpu,
            self.detection,
            self.update_check
        )
    }

    /// Unknown or damaged lines keep their defaults.
    fn from_text(text: &str) -> Self {
        let mut p = Self::default();
        for (key, value) in text.lines().filter_map(|l| l.split_once('=')) {
            let flag = value.parse::<bool>().ok();
            match key {
                "onboarded" => p.onboarded = flag.unwrap_or(p.onboarded),
                "style" => p.style = style_from(value).unwrap_or(p.style),
                "mode" => p.dark = (value != "system").then_some(value == "dark"),
                "gpu" => p.use_gpu = flag.unwrap_or(p.use_gpu),
                "detection" => p.detection = flag.unwrap_or(p.detection),
                "updates" => p.update_check = flag.unwrap_or(p.update_check),
                _ => {}
            }
        }
        p
    }

    pub fn path() -> Option<PathBuf> {
        let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
        let base = if cfg!(windows) {
            var("APPDATA")?
        } else if cfg!(target_os = "macos") {
            var("HOME")?.join("Library/Application Support")
        } else {
            var("XDG_CONFIG_HOME").or_else(|| var("HOME").map(|h| h.join(".config")))?
        };
        Some(base.join("grit").join("prefs.txt"))
    }

    pub fn load() -> Self {
        Self::path().and_then(|p| std::fs::read_to_string(p).ok()).map_or_else(Self::default, |t| Self::from_text(&t))
    }

    pub fn save(&self) -> Result<(), String> {
        let path = Self::path().ok_or("no settings folder on this system")?;
        let dir = path.parent().ok_or("no settings folder")?;
        std::fs::create_dir_all(dir).and_then(|()| std::fs::write(path, self.to_text())).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_ignores_damage() {
        for style in Style::ALL {
            for dark in [None, Some(true), Some(false)] {
                let p = Prefs { onboarded: true, style, dark, use_gpu: false, detection: false, update_check: true };
                assert_eq!(Prefs::from_text(&p.to_text()), p);
            }
        }
        assert_eq!(Prefs::from_text("style=nope\njunk\nonboarded=maybe"), Prefs::default());
        assert_eq!(Prefs::default().style, Style::Ascii);
    }
}
