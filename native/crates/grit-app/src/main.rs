#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod canvas;
mod export;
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

/// `grit-app --render <input|testcard> <out.png|out.svg>` renders without a window.
fn headless(input: &str, out: &str) -> Result<(), String> {
    let src = if input == "testcard" { source::test_card() } else { source::load(Path::new(input))? };
    let doc = Document::default();
    let mut r = Renderer::default();
    if out.ends_with(".svg") {
        let svg = r.svg(&src, &doc, 0.0).ok_or("the default document has no vector layer")?;
        std::fs::write(out, svg).map_err(|e| e.to_string())
    } else {
        let image = r.render(&src, 1, &doc, Default::default(), None).image;
        grit_input::save_png(Path::new(out), &image)
    }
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
            viewport: egui::ViewportBuilder::default().with_inner_size([1440.0, 900.0]).with_min_inner_size([980.0, 640.0]),
            ..Default::default()
        },
        Box::new(|cc| Ok(Box::new(ui::App::new(cc, options)))),
    )
    .map_err(|e| e.to_string())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["--render", input, out] => headless(input, out),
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
