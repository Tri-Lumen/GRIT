//! Finds a newer release on GitHub and downloads its installer.
//!
//! Nothing is downloaded unless the release's `SHA256SUMS` is signed by the key
//! in `release-key.pub` and the installer matches its line in it. The file
//! names carry the version, so an older signed release cannot be passed off as
//! a newer one. Only the public release is read; nothing about the computer or
//! the user is sent.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use base64::Engine;
use ed25519_dalek::{Signature, VerifyingKey};
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};

const LATEST: &str = "https://api.github.com/repos/Tri-Lumen/GRIT/releases/latest";
pub const RELEASES: &str = "https://github.com/Tri-Lumen/GRIT/releases";
const DOWNLOADS: &str = "https://github.com/Tri-Lumen/GRIT/releases/download/";
const SUMS: &str = "SHA256SUMS";
const SIGNATURE: &str = "SHA256SUMS.sig";
const MAX_INSTALLER: u64 = 500 << 20;
const MAX_TEXT: u64 = 1 << 20;

/// Base64 of the 32-byte Ed25519 public key. An empty file disables downloads.
const KEY: &str = include_str!("../release-key.pub");

/// The version of this build: the release tag when packaged.
pub fn current_version() -> &'static str {
    option_env!("GRIT_VERSION").unwrap_or(env!("CARGO_PKG_VERSION"))
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    WindowsSetup,
    MacDmg,
    AppImage,
    Deb,
}

impl Kind {
    /// The installer that matches how this copy was installed, if any.
    pub fn here() -> Option<Self> {
        if cfg!(all(windows, target_arch = "x86_64")) {
            Some(Self::WindowsSetup)
        } else if cfg!(target_os = "macos") {
            Some(Self::MacDmg)
        } else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
            if std::env::var_os("APPIMAGE").is_some() {
                Some(Self::AppImage)
            } else {
                let exe = std::env::current_exe().ok()?;
                (exe == Path::new("/usr/bin/grit-app")).then_some(Self::Deb)
            }
        } else {
            None
        }
    }

    /// Must match the names the packaging scripts produce.
    fn file_name(self, v: &Version) -> String {
        match self {
            Self::WindowsSetup => format!("GRIT-{v}-windows-x64-setup.exe"),
            Self::MacDmg => format!("GRIT-{v}-macos-universal.dmg"),
            Self::AppImage => format!("GRIT-{v}-x86_64.AppImage"),
            Self::Deb => format!("grit-app_{v}_amd64.deb"),
        }
    }
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize, Clone)]
struct Asset {
    name: String,
    browser_download_url: String,
}

/// A release newer than this build.
#[derive(Clone, Debug, PartialEq)]
pub struct Update {
    pub version: String,
    /// `None` when it cannot be installed from here; the reason is in `why_not`.
    files: Option<Files>,
    pub why_not: Option<&'static str>,
}

impl Update {
    pub fn can_download(&self) -> bool {
        self.files.is_some()
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Files {
    name: String,
    installer: String,
    sums: String,
    signature: String,
}

fn newer(json: &str, current: &str, kind: Option<Kind>, signed_build: bool) -> Result<Option<Update>, String> {
    let release: Release = serde_json::from_str(json).map_err(|e| format!("unexpected answer from GitHub: {e}"))?;
    let tag = release.tag_name.strip_prefix('v').unwrap_or(&release.tag_name);
    let latest = Version::parse(tag).map_err(|_| format!("release '{}' has no version number", release.tag_name))?;
    let current = Version::parse(current).map_err(|e| e.to_string())?;
    if latest <= current {
        return Ok(None);
    }
    let url = |name: &str| {
        release
            .assets
            .iter()
            .find(|a| a.name == name && a.browser_download_url.starts_with(DOWNLOADS))
            .map(|a| a.browser_download_url.clone())
    };
    let files = match kind {
        None => Err("This copy was not installed with an installer. Download the new one from the release page."),
        Some(_) if !signed_build => Err("This build cannot verify downloads. Get the new version from the release page."),
        Some(k) => {
            let name = k.file_name(&latest);
            match (url(&name), url(SUMS), url(SIGNATURE)) {
                (Some(installer), Some(sums), Some(signature)) => Ok(Files { name, installer, sums, signature }),
                _ => Err("The signed installer is not published yet. Try again later."),
            }
        }
    };
    let why_not = files.as_ref().err().copied();
    Ok(Some(Update { version: latest.to_string(), files: files.ok(), why_not }))
}

fn get(url: &str, limit: u64) -> Result<Vec<u8>, String> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .https_only(true)
        .user_agent("GRIT")
        .tls_config(ureq::tls::TlsConfig::builder().root_certs(ureq::tls::RootCerts::PlatformVerifier).build())
        .timeout_connect(Some(Duration::from_secs(20)))
        .timeout_global(Some(Duration::from_secs(1800)))
        .build()
        .into();
    let mut response = agent.get(url).call().map_err(|e| match e {
        ureq::Error::StatusCode(404) => "no release has been published".to_string(),
        ureq::Error::StatusCode(403 | 429) => "GitHub is limiting requests; try again later".to_string(),
        e => e.to_string(),
    })?;
    let mut data = Vec::new();
    response.body_mut().as_reader().take(limit + 1).read_to_end(&mut data).map_err(|e| e.to_string())?;
    if data.len() as u64 > limit {
        return Err("the download is larger than expected".into());
    }
    Ok(data)
}

/// The newer release, or `None` when this build is up to date.
pub fn check() -> Result<Option<Update>, String> {
    let json = get(LATEST, MAX_TEXT)?;
    let json = String::from_utf8(json).map_err(|e| e.to_string())?;
    newer(&json, current_version(), Kind::here(), !KEY.trim().is_empty())
}

fn verify(key: &str, sums: &[u8], signature: &[u8], name: &str, data: &[u8]) -> Result<(), String> {
    let key = base64::engine::general_purpose::STANDARD.decode(key.trim()).ok();
    let key: [u8; 32] = key.and_then(|k| k.try_into().ok()).ok_or("this build has no valid release key")?;
    let key = VerifyingKey::from_bytes(&key).map_err(|_| "this build has no valid release key")?;
    let signature = Signature::from_slice(signature).map_err(|_| "the release signature is damaged")?;
    key.verify_strict(sums, &signature).map_err(|_| "the release is not signed by the GRIT key")?;
    let sums = std::str::from_utf8(sums).map_err(|_| "the checksum list is damaged")?;
    let expected = sums
        .lines()
        .filter_map(|l| l.split_once(char::is_whitespace))
        .find(|(_, file)| file.trim_start().trim_start_matches('*') == name)
        .map(|(hash, _)| hash.to_ascii_lowercase())
        .ok_or("the installer is not in the signed checksum list")?;
    let actual: String = Sha256::digest(data).iter().map(|b| format!("{b:02x}")).collect();
    if actual != expected {
        return Err("the installer does not match its checksum".into());
    }
    Ok(())
}

fn save(dir: &Path, name: &str, data: &[u8]) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let part = dir.join(format!("{name}.part"));
    let target = dir.join(name);
    let mut file = std::fs::File::create(&part)?;
    file.write_all(data)?;
    file.sync_all()?;
    #[cfg(unix)]
    if name.ends_with(".AppImage") {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&part, std::fs::Permissions::from_mode(0o755))?;
    }
    std::fs::rename(&part, &target)?;
    Ok(target)
}

fn downloads_dir() -> Result<PathBuf, String> {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).filter(|h| !h.is_empty());
    Ok(PathBuf::from(home.ok_or("no home folder on this system")?).join("Downloads"))
}

/// Downloads, verifies and only then writes the installer to Downloads.
pub fn download(update: &Update) -> Result<PathBuf, String> {
    let files = update.files.as_ref().ok_or("this update cannot be downloaded here")?;
    let sums = get(&files.sums, MAX_TEXT)?;
    let signature = get(&files.signature, MAX_TEXT)?;
    let data = get(&files.installer, MAX_INSTALLER)?;
    verify(KEY, &sums, &signature, &files.name, &data)?;
    save(&downloads_dir()?, &files.name, &data).map_err(|e| format!("could not save the installer: {e}"))
}

/// Opens a downloaded installer. Returns true if GRIT should now close.
pub fn open(installer: &Path) -> Result<bool, String> {
    let kind = Kind::here().ok_or("no installer for this system")?;
    let result = match kind {
        Kind::WindowsSetup => std::process::Command::new(installer).spawn(),
        Kind::MacDmg => std::process::Command::new("open").arg(installer).spawn(),
        Kind::Deb => std::process::Command::new("xdg-open").arg(installer).spawn(),
        // nothing to install: it is the program itself
        Kind::AppImage => return Ok(false),
    };
    result.map_err(|e| format!("could not open the installer: {e}"))?;
    Ok(kind != Kind::Deb)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    fn release(tag: &str, names: &[&str]) -> String {
        let assets: Vec<_> = names
            .iter()
            .map(|n| serde_json::json!({ "name": n, "browser_download_url": format!("{DOWNLOADS}{tag}/{n}") }))
            .collect();
        serde_json::json!({ "tag_name": tag, "assets": assets }).to_string()
    }

    #[test]
    fn offers_only_newer_and_complete_releases() {
        let full = release("v0.2.0", &["GRIT-0.2.0-x86_64.AppImage", SUMS, SIGNATURE]);
        let k = Some(Kind::AppImage);
        assert!(newer(&full, "0.1.0", k, true).unwrap().unwrap().can_download());
        assert_eq!(newer(&full, "0.2.0", k, true).unwrap(), None);
        assert_eq!(newer(&full, "0.10.0", k, true).unwrap(), None);
        assert!(!newer(&full, "0.1.0", k, false).unwrap().unwrap().can_download());
        assert!(!newer(&full, "0.1.0", None, true).unwrap().unwrap().can_download());
        let unsigned = release("v0.2.0", &["GRIT-0.2.0-x86_64.AppImage", SUMS]);
        assert!(!newer(&unsigned, "0.1.0", k, true).unwrap().unwrap().can_download());
        // yesterday's installer under today's tag
        let stale = release("v0.3.0", &["GRIT-0.2.0-x86_64.AppImage", SUMS, SIGNATURE]);
        assert!(!newer(&stale, "0.1.0", k, true).unwrap().unwrap().can_download());
        assert!(newer("{}", "0.1.0", k, true).is_err());
    }

    #[test]
    fn ignores_files_hosted_elsewhere() {
        let json = release("v0.2.0", &["GRIT-0.2.0-x86_64.AppImage", SUMS, SIGNATURE]).replace("github.com/Tri-Lumen", "example.com/x");
        assert!(!newer(&json, "0.1.0", Some(Kind::AppImage), true).unwrap().unwrap().can_download());
    }

    #[test]
    #[ignore = "run with GRIT_SIGNED_DIR holding key.pub, SHA256SUMS, SHA256SUMS.sig and app.exe"]
    fn accepts_openssl_signatures() {
        let dir = PathBuf::from(std::env::var("GRIT_SIGNED_DIR").unwrap());
        let read = |n: &str| std::fs::read(dir.join(n)).unwrap();
        let key = String::from_utf8(read("key.pub")).unwrap();
        verify(&key, &read(SUMS), &read(SIGNATURE), "app.exe", &read("app.exe")).unwrap();
    }

    #[test]
    #[ignore = "needs the network"]
    fn reaches_github() {
        check().unwrap();
    }

    #[test]
    fn release_key_is_usable() {
        let raw = base64::engine::general_purpose::STANDARD.decode(KEY.trim()).unwrap();
        VerifyingKey::from_bytes(&raw.try_into().unwrap()).unwrap();
    }

    #[test]
    fn verifies_signature_and_checksum() {
        let signer = SigningKey::from_bytes(&[7; 32]);
        let key = base64::engine::general_purpose::STANDARD.encode(signer.verifying_key().to_bytes());
        let hash: String = Sha256::digest(b"program").iter().map(|b| format!("{b:02x}")).collect();
        let sums = format!("{hash}  app.exe\n");
        let sig = signer.sign(sums.as_bytes()).to_bytes();
        let check = |key: &str, sums: &str, name: &str, data: &[u8]| verify(key, sums.as_bytes(), &sig, name, data);
        assert_eq!(check(&key, &sums, "app.exe", b"program"), Ok(()));
        assert!(check(&key, &sums, "app.exe", b"tampered").is_err());
        assert!(check(&key, &sums, "other.exe", b"program").is_err());
        assert!(check(&key, &format!("{sums}\n"), "app.exe", b"program").is_err());
        assert!(check("", &sums, "app.exe", b"program").is_err());
        let other = base64::engine::general_purpose::STANDARD.encode(SigningKey::from_bytes(&[8; 32]).verifying_key().to_bytes());
        assert!(check(&other, &sums, "app.exe", b"program").is_err());
    }
}
