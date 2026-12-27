use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread::JoinHandle;

#[derive(Debug)]
pub enum Error {
    /// `ffmpeg` or `ffprobe` could not be located.
    ToolNotFound(String),
    /// A subprocess exited unsuccessfully; `stderr` holds the tail of its log.
    Ffmpeg { context: String, stderr: String },
    Io(std::io::Error),
    /// Bad arguments or unusable input.
    Invalid(String),
    Cancelled,
}

pub type Result<T> = std::result::Result<T, Error>;

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Error::ToolNotFound(m) => write!(f, "{m}"),
            Error::Ffmpeg { context, stderr } => write!(f, "{context} failed: {}", stderr.trim()),
            Error::Io(e) => write!(f, "I/O error: {e}"),
            Error::Invalid(m) => write!(f, "{m}"),
            Error::Cancelled => write!(f, "cancelled"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}

/// Locations of the two executables.
#[derive(Clone, Debug)]
pub struct Tools {
    pub ffmpeg: PathBuf,
    pub ffprobe: PathBuf,
}

impl Tools {
    /// `GRIT_FFMPEG` (path to the ffmpeg executable) wins; `ffprobe` is then
    /// taken from `GRIT_FFPROBE`, else from beside it, else from `PATH`.
    /// Without the override both are searched for on `PATH`.
    pub fn locate() -> Result<Tools> {
        Self::locate_with(
            std::env::var_os("GRIT_FFMPEG"),
            std::env::var_os("GRIT_FFPROBE"),
            std::env::var_os("PATH"),
        )
    }

    pub(crate) fn locate_with(
        ffmpeg_env: Option<OsString>,
        ffprobe_env: Option<OsString>,
        path: Option<OsString>,
    ) -> Result<Tools> {
        let explicit = |var: &str, v: OsString| {
            let p = PathBuf::from(v);
            if p.is_file() {
                Ok(p)
            } else {
                Err(Error::ToolNotFound(format!("{var} points to {}, which is not a file", p.display())))
            }
        };
        let search = |name: &str| {
            let file = format!("{name}{}", std::env::consts::EXE_SUFFIX);
            path.as_deref()
                .into_iter()
                .flat_map(std::env::split_paths)
                .map(|d| d.join(&file))
                .find(|p| p.is_file())
                .ok_or_else(|| {
                    Error::ToolNotFound(format!(
                        "{name} was not found on PATH. Install FFmpeg, or set GRIT_FFMPEG to the ffmpeg executable."
                    ))
                })
        };
        let ffmpeg_env = ffmpeg_env.filter(|v| !v.is_empty());
        let sibling = ffmpeg_env.as_deref().map(|v| {
            Path::new(v).with_file_name(format!("ffprobe{}", std::env::consts::EXE_SUFFIX))
        });
        let ffmpeg = match ffmpeg_env {
            Some(v) => explicit("GRIT_FFMPEG", v)?,
            None => search("ffmpeg")?,
        };
        let ffprobe = match (ffprobe_env.filter(|v| !v.is_empty()), sibling) {
            (Some(v), _) => explicit("GRIT_FFPROBE", v)?,
            (None, Some(s)) if s.is_file() => s,
            _ => search("ffprobe")?,
        };
        Ok(Tools { ffmpeg, ffprobe })
    }

    /// `ffmpeg` with quiet, non-interactive defaults.
    pub(crate) fn ffmpeg_cmd(&self) -> Command {
        let mut c = command(&self.ffmpeg);
        c.args(["-hide_banner", "-nostdin", "-loglevel", "error"]);
        c
    }

    pub(crate) fn ffprobe_cmd(&self) -> Command {
        command(&self.ffprobe)
    }
}

fn command(exe: &Path) -> Command {
    let mut c = Command::new(exe);
    c.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    c
}

/// A user path as an ffmpeg argument. The `file:` prefix stops names starting
/// with `-` being read as options and names containing `:` as protocols.
pub(crate) fn file_arg(path: &Path) -> OsString {
    let mut s = OsString::from("file:");
    s.push::<&OsStr>(path.as_os_str());
    s
}

/// Add an input restricted to local files, so a crafted playlist cannot reach the network.
pub(crate) fn input(cmd: &mut Command, path: &Path) -> Result<()> {
    if !path.is_file() {
        return Err(Error::Invalid(format!("no such file: {}", path.display())));
    }
    cmd.args(["-protocol_whitelist", "file,pipe", "-i"]).arg(file_arg(path));
    Ok(())
}

/// Collects the tail of a stderr stream on a thread so the child never blocks on it.
pub(crate) fn drain(stderr: Option<impl Read + Send + 'static>) -> JoinHandle<String> {
    std::thread::spawn(move || {
        const KEEP: usize = 8192;
        let mut tail = Vec::new();
        if let Some(mut r) = stderr {
            let mut buf = [0u8; 4096];
            while let Ok(n) = r.read(&mut buf) {
                if n == 0 {
                    break;
                }
                tail.extend_from_slice(&buf[..n]);
                if tail.len() > KEEP {
                    tail.drain(..tail.len() - KEEP);
                }
            }
        }
        String::from_utf8_lossy(&tail).into_owned()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_tools_give_clear_errors() {
        let e = Tools::locate_with(None, None, Some("/nonexistent".into())).unwrap_err();
        assert!(e.to_string().contains("GRIT_FFMPEG"), "{e}");
        let e = Tools::locate_with(Some("/nonexistent/ffmpeg".into()), None, None).unwrap_err();
        assert!(e.to_string().contains("not a file"), "{e}");
    }

    #[test]
    fn override_finds_sibling_ffprobe() {
        let real = Tools::locate().unwrap();
        let t = Tools::locate_with(Some(real.ffmpeg.clone().into()), None, None).unwrap();
        assert_eq!(t.ffmpeg, real.ffmpeg);
        assert_eq!(t.ffprobe.parent(), real.ffmpeg.parent());
    }

    #[test]
    fn paths_are_never_options() {
        assert_eq!(file_arg(Path::new("-y.mp4")), OsString::from("file:-y.mp4"));
    }
}
