//! One document applied to many pictures: a batch of files or a watched folder.

use crate::{project, source};
use grit_doc::{Document, Renderer};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

/// How the results are written.
#[derive(Clone, Debug, PartialEq)]
pub struct Recipe {
    pub ext: &'static str,
    pub quality: u8,
    /// Longest edge of the result; 0 keeps the rendered size.
    pub max_edge: u32,
}

impl Default for Recipe {
    fn default() -> Self {
        Self { ext: "png", quality: 90, max_edge: 0 }
    }
}

/// The result goes to `folder`, named after the input. An existing file is
/// never overwritten: a number is added instead.
pub fn render_file(r: &mut Renderer, input: &Path, folder: &Path, doc: &Document, recipe: &Recipe, id: u64) -> Result<PathBuf, String> {
    let src = source::load(input)?;
    let mut image = r.render(&src, id, doc, Default::default(), None).image;
    let longest = image.width.max(image.height);
    if recipe.max_edge > 0 && longest > recipe.max_edge {
        let k = f64::from(recipe.max_edge) / f64::from(longest);
        let side = |v: u32| ((f64::from(v) * k).round() as u32).max(1);
        image = grit_core::resize(&image, side(image.width), side(image.height));
    }
    let stem = input.file_stem().map_or_else(|| "image".into(), |s| s.to_string_lossy().into_owned());
    let out = (1..)
        .map(|n| match n {
            1 => folder.join(format!("{stem}-grit.{}", recipe.ext)),
            _ => folder.join(format!("{stem}-grit-{n}.{}", recipe.ext)),
        })
        .find(|p| !p.exists())
        .expect("some number is free");
    grit_input::save(&out, &image, &grit_input::SaveOptions { jpeg_quality: recipe.quality })?;
    Ok(out)
}

fn pictures(folder: &Path) -> Vec<(PathBuf, (u64, SystemTime))> {
    let Ok(entries) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut found: Vec<_> = entries
        .flatten()
        .filter_map(|e| {
            let path = e.path();
            let ext = path.extension()?.to_str()?.to_ascii_lowercase();
            let meta = e.metadata().ok()?;
            let ours = path.file_stem()?.to_str()?.contains("-grit");
            (meta.is_file() && !ours && ext != project::EXT && grit_input::extensions().contains(&ext.as_str()))
                .then(|| (path, (meta.len(), meta.modified().unwrap_or(SystemTime::UNIX_EPOCH))))
        })
        .collect();
    found.sort();
    found
}

/// Renders pictures as they arrive in `folder`, until cancelled. Files already
/// there are left alone. A file is taken once it has stopped growing.
pub fn watch(folder: &Path, out: &Path, doc: &Document, recipe: &Recipe, gpu: bool, cancel: &AtomicBool, mut report: impl FnMut(Result<PathBuf, String>)) {
    let mut renderer = Renderer::default();
    renderer.use_gpu = gpu;
    let mut done: HashMap<PathBuf, (u64, SystemTime)> = pictures(folder).into_iter().collect();
    let mut seen = done.clone();
    let mut id = 0;
    while !cancel.load(Ordering::Relaxed) {
        std::thread::sleep(Duration::from_millis(700));
        let now = pictures(folder);
        for (path, stamp) in &now {
            if done.get(path) != Some(stamp) && seen.get(path) == Some(stamp) && !cancel.load(Ordering::Relaxed) {
                id += 1;
                report(render_file(&mut renderer, path, out, doc, recipe, id).map_err(|e| format!("{}: {e}", path.display())));
                done.insert(path.clone(), *stamp);
            }
        }
        seen = now.into_iter().collect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn watches_a_folder_and_applies_the_recipe() {
        let dir = std::env::temp_dir().join(format!("grit-watch-{}", std::process::id()));
        let (input, out) = (dir.join("in"), dir.join("out"));
        std::fs::create_dir_all(&input).unwrap();
        std::fs::create_dir_all(&out).unwrap();
        grit_input::save_png(&input.join("old.png"), &source::test_card()).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, rx) = std::sync::mpsc::channel();
        let watcher = {
            let (input, out, cancel) = (input.clone(), out.clone(), cancel.clone());
            std::thread::spawn(move || {
                let recipe = Recipe { ext: "jpg", max_edge: 200, ..Default::default() };
                watch(&input, &out, &Document::default(), &recipe, false, &cancel, |r| tx.send(r).unwrap());
            })
        };
        std::thread::sleep(Duration::from_millis(300));
        grit_input::save_png(&input.join("new.png"), &source::test_card()).unwrap();
        let made = rx.recv_timeout(Duration::from_secs(30)).unwrap().unwrap();
        cancel.store(true, Ordering::Relaxed);
        watcher.join().unwrap();
        assert_eq!(made, out.join("new-grit.jpg"));
        let back = source::load(&made).unwrap();
        assert_eq!(back.width.max(back.height), 200);
        assert_eq!(std::fs::read_dir(&out).unwrap().count(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
