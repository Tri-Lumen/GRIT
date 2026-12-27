//! The operating system's light/dark setting and accent colour.
//!
//! Each is read by running the platform's own query tool. Anything that cannot
//! be read is `None`, and the caller falls back to its default.

use std::process::Command;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct System {
    pub dark: Option<bool>,
    pub accent: Option<[u8; 3]>,
}

/// Spawns processes, so call it off the UI thread.
pub fn read() -> System {
    platform::read()
}

fn output(program: &str, args: &[&str]) -> Option<String> {
    let mut cmd = Command::new(program);
    cmd.args(args);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // no console window
    }
    let out = cmd.output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// `reg query` output ending in a `0x........` DWORD.
pub fn parse_reg_dword(s: &str) -> Option<u32> {
    let hex = s.split_whitespace().rev().find_map(|w| w.strip_prefix("0x"))?;
    u32::from_str_radix(hex, 16).ok()
}

/// Windows stores the accent as `0xAABBGGRR`.
pub fn abgr_to_rgb(v: u32) -> [u8; 3] {
    let [r, g, b, _] = v.to_le_bytes();
    [r, g, b]
}

/// macOS `AppleAccentColor` index; the key is absent for the default blue.
pub fn mac_accent(value: Option<&str>) -> [u8; 3] {
    match value.map(str::trim) {
        Some("-1") => [152, 152, 157],
        Some("0") => [255, 82, 87],
        Some("1") => [247, 130, 27],
        Some("2") => [255, 198, 0],
        Some("3") => [98, 186, 70],
        Some("5") => [165, 80, 167],
        Some("6") => [247, 79, 158],
        _ => [0, 122, 255],
    }
}

/// The portal replies like `(<<(0.2, 0.4, 0.6)>>,)`.
pub fn parse_portal_accent(s: &str) -> Option<[u8; 3]> {
    let inner = s.split('(').next_back()?.split(')').next()?;
    let v: Vec<f64> = inner.split(',').filter_map(|p| p.trim().parse().ok()).collect();
    match v[..] {
        // out-of-range values mean "no preference"
        [r, g, b] if v.iter().all(|c| (0.0..=1.0).contains(c)) => Some([r, g, b].map(|c| (c * 255.0).round() as u8)),
        _ => None,
    }
}

/// Portal `color-scheme`: 1 prefers dark, 2 prefers light, 0 no preference.
pub fn parse_portal_scheme(s: &str) -> Option<bool> {
    match s.split("uint32").nth(1)?.trim_start().chars().next()? {
        '1' => Some(true),
        '2' => Some(false),
        _ => None,
    }
}

#[cfg(windows)]
mod platform {
    use super::*;

    fn dword(key: &str, value: &str) -> Option<u32> {
        parse_reg_dword(&output("reg", &["query", key, "/v", value])?)
    }

    pub fn read() -> System {
        System {
            dark: dword(r"HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize", "AppsUseLightTheme").map(|v| v == 0),
            accent: dword(r"HKCU\Software\Microsoft\Windows\DWM", "AccentColor").map(abgr_to_rgb),
        }
    }
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;

    pub fn read() -> System {
        let get = |key| output("defaults", &["read", "-g", key]);
        System {
            // the key exists only in dark mode
            dark: Some(get("AppleInterfaceStyle").is_some_and(|s| s.trim() == "Dark")),
            accent: Some(mac_accent(get("AppleAccentColor").as_deref())),
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod platform {
    use super::*;

    fn portal(key: &str) -> Option<String> {
        output(
            "gdbus",
            &[
                "call", "--session", "--timeout", "2",
                "--dest", "org.freedesktop.portal.Desktop",
                "--object-path", "/org/freedesktop/portal/desktop",
                "--method", "org.freedesktop.portal.Settings.Read",
                "org.freedesktop.appearance", key,
            ],
        )
    }

    pub fn read() -> System {
        System {
            dark: portal("color-scheme").as_deref().and_then(parse_portal_scheme),
            accent: portal("accent-color").as_deref().and_then(parse_portal_accent),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parsers() {
        let reg = "\r\nHKEY_CURRENT_USER\\...\\DWM\r\n    AccentColor    REG_DWORD    0xffd47800\r\n";
        assert_eq!(parse_reg_dword(reg).map(abgr_to_rgb), Some([0, 0x78, 0xd4]));
        assert_eq!(parse_portal_accent("(<<(1.0, 0.5, 0.0)>>,)\n"), Some([255, 128, 0]));
        assert_eq!(parse_portal_accent("(<<(-1.0, -1.0, -1.0)>>,)"), None);
        assert_eq!(parse_portal_scheme("(<<uint32 1>>,)"), Some(true));
        assert_eq!(parse_portal_scheme("(<<uint32 0>>,)"), None);
        assert_eq!(mac_accent(None), [0, 122, 255]);
        assert_eq!(mac_accent(Some("0\n")), [255, 82, 87]);
    }
}
