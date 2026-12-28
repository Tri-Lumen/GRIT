#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod update;
mod batch;
mod canvas;
mod export;
mod live;
mod motion;
mod onboarding;
mod panels;
mod prefs;
mod project;
mod source;
mod theme;
mod ui;
mod widgets;

use grit_doc::{Document, Renderer};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

fn document(path: Option<&str>) -> Result<Document, String> {
    path.map_or_else(|| Ok(Document::default()), |p| project::load(Path::new(p)).map(|p| p.doc))
}

/// `grit-app --render <input|testcard> <out.png|out.svg> [document.grit]`
/// renders without a window.
fn headless(input: &str, out: &str, doc: Option<&str>) -> Result<(), String> {
    let src = if input == "testcard" { source::test_card() } else { source::load(Path::new(input))? };
    let doc = document(doc)?;
    let mut r = Renderer::default();
    if out.ends_with(".svg") {
        let svg = r.svg(&src, &doc, 0.0).ok_or("the document has no vector layer")?;
        std::fs::write(out, svg).map_err(|e| e.to_string())
    } else {
        let image = r.render(&src, 1, &doc, Default::default(), None).image;
        grit_input::save(Path::new(out), &image, &Default::default())
    }
}

/// `grit-app --watch <in folder> <out folder> [document.grit]` renders pictures
/// as they arrive, until stopped.
fn watch(folder: &str, out: &str, doc: Option<&str>) -> Result<(), String> {
    let doc = document(doc)?;
    let (folder, out) = (Path::new(folder), Path::new(out));
    if !folder.is_dir() {
        return Err(format!("{} is not a folder", folder.display()));
    }
    std::fs::create_dir_all(out).map_err(|e| e.to_string())?;
    println!("Watching {}. Press Ctrl+C to stop.", folder.display());
    batch::watch(folder, out, &doc, &Default::default(), true, &Default::default(), |r| match r {
        Ok(p) => println!("{}", p.display()),
        Err(e) => eprintln!("grit: {e}"),
    });
    Ok(())
}

/// `grit-app [file] [--style ascii|mac|win|material] [--mode dark|light]
/// [--onboarding] [--demo] [--screenshot out.png]`
fn options(args: &[String]) -> Result<ui::Options, String> {
    let mut o = ui::Options::default();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = || it.next().ok_or(format!("{a} needs a value"));
        match a.as_str() {
            "--style" => o.style = Some(prefs::style_from(value()?).ok_or("unknown style")?),
            "--mode" => o.dark = Some(value()? == "dark"),
            "--onboarding" => o.onboarding = true,
            "--demo" => o.demo = true,
            "--screenshot" => o.screenshot = Some(PathBuf::from(value()?)),
            flag if flag.starts_with("--") => return Err(format!("unknown option {flag}")),
            path => o.open = Some(PathBuf::from(path)),
        }
    }
    Ok(o)
}

fn window(args: &[String]) -> Result<(), String> {
    let options = options(args)?;
    eframe::run_native(
        "GRIT",
        eframe::NativeOptions {
            viewport: egui::ViewportBuilder::default()
                .with_inner_size([1440.0, 900.0])
                .with_min_inner_size([980.0, 640.0])
                .with_icon(eframe::icon_data::from_png_bytes(include_bytes!("../../../packaging/icons/grit-256.png")).expect("bundled icon")),
            ..Default::default()
        },
        Box::new(|cc| Ok(Box::new(ui::App::new(cc, options)))),
    )
    .map_err(|e| e.to_string())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["--render", input, out] => headless(input, out, None),
        ["--render", input, out, doc] => headless(input, out, Some(doc)),
        ["--watch", folder, out] => watch(folder, out, None),
        ["--watch", folder, out, doc] => watch(folder, out, Some(doc)),
        _ => window(&args),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("grit: {e}");
            ExitCode::FAILURE
        }
    }
}
