//! `.grit` files: a layer stack and, optionally, the picture it was made on.
//! The last session is kept the same way, beside the preferences.

use grit_anim::Timeline;
use grit_doc::Document;
use std::path::{Path, PathBuf};

pub const EXT: &str = "grit";
/// Brush strokes make documents large, but never this large.
const MAX_BYTES: u64 = 64 << 20;

/// A named version of the layer stack kept with the document.
pub type Snapshot = (String, Document);

const MAX_SNAPSHOTS: usize = 40;

pub struct Project {
    pub doc: Document,
    pub snapshots: Vec<Snapshot>,
    pub source: Option<PathBuf>,
    pub timeline: Timeline,
}

pub fn to_text(doc: &Document, source: Option<&Path>, snapshots: &[Snapshot], timeline: &Timeline) -> String {
    let mut value: serde_json::Value = serde_json::from_str(&grit_doc::to_json(doc)).expect("just written");
    if let Some(path) = source.and_then(Path::to_str) {
        value["source"] = path.into();
    }
    if *timeline != Timeline::default() {
        value["timeline"] = serde_json::from_str(&timeline.to_json()).expect("just written");
    }
    if !snapshots.is_empty() {
        value["snapshots"] = snapshots
            .iter()
            .map(|(name, doc)| {
                let mut v: serde_json::Value = serde_json::from_str(&grit_doc::to_json(doc)).expect("just written");
                v["name"] = name.as_str().into();
                v
            })
            .collect();
    }
    serde_json::to_string_pretty(&value).expect("valid")
}

pub fn from_text(text: &str) -> Result<Project, String> {
    let doc = grit_doc::from_json(text)?;
    let value: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let source = value.get("source").and_then(|s| s.as_str()).map(PathBuf::from);
    // a damaged snapshot is dropped; it must not stop the document opening
    let snapshots = value
        .get("snapshots")
        .and_then(|s| s.as_array())
        .into_iter()
        .flatten()
        .take(MAX_SNAPSHOTS)
        .filter_map(|v| {
            let name = v.get("name")?.as_str()?.chars().take(80).collect();
            Some((name, grit_doc::from_json(&v.to_string()).ok()?))
        })
        .collect();
    let timeline = value.get("timeline").and_then(|t| Timeline::from_json(&t.to_string()).ok()).unwrap_or_default();
    Ok(Project { doc, snapshots, source, timeline })
}

/// Written beside the target first, so a crash cannot leave half a file.
pub fn save(path: &Path, text: &str) -> Result<(), String> {
    let mut temp = path.as_os_str().to_owned();
    temp.push(".part");
    let temp = PathBuf::from(temp);
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    std::fs::write(&temp, text)
        .and_then(|()| std::fs::rename(&temp, path))
        .map_err(|e| {
            let _ = std::fs::remove_file(&temp);
            e.to_string()
        })
}

pub fn load(path: &Path) -> Result<Project, String> {
    let size = std::fs::metadata(path).map_err(|e| e.to_string())?.len();
    if size > MAX_BYTES {
        return Err("the file is too large to be a GRIT document".into());
    }
    from_text(&std::fs::read_to_string(path).map_err(|e| e.to_string())?)
}

pub fn session_path() -> Option<PathBuf> {
    Some(crate::prefs::Prefs::path()?.with_file_name("session.grit"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn saves_and_loads_with_the_picture() {
        let dir = std::env::temp_dir().join(format!("grit-project-{}", std::process::id()));
        let path = dir.join("a.grit");
        let doc = Document::default();
        let mut timeline = Timeline::default();
        timeline.set_key("layers.0.opacity", grit_anim::Key::default());
        let shots = vec![("Warm".to_owned(), Document { layers: Vec::new() })];
        save(&path, &to_text(&doc, Some(Path::new("/pictures/cat.png")), &shots, &timeline)).unwrap();
        save(&path, &to_text(&doc, Some(Path::new("/pictures/cat.png")), &shots, &timeline)).unwrap();
        let back = load(&path).unwrap();
        assert_eq!(back.doc, doc);
        assert_eq!(back.snapshots, shots);
        assert_eq!(back.timeline, timeline);
        assert_eq!(back.source.as_deref(), Some(Path::new("/pictures/cat.png")));
        assert!(from_text(&to_text(&doc, None, &[], &Timeline::default())).unwrap().source.is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }
}
