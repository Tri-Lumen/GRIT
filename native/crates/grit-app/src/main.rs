#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod export;
mod pipeline;
mod source;
mod ui;

use std::path::Path;
use std::process::ExitCode;

/// `grit-app --render <input|testcard> <out.png|out.svg>` renders without a window.
fn headless(input: &str, out: &str) -> Result<(), String> {
    let src = if input == "testcard" { source::test_card() } else { source::load(Path::new(input))? };
    let job = pipeline::Job::default();
    let mut r = pipeline::Renderer::default();
    if out.ends_with(".svg") {
        std::fs::write(out, r.svg(&src, &job, 0.0)).map_err(|e| e.to_string())
    } else {
        source::save_png(Path::new(out), &r.render(&src, 1, &job, 0.0, Default::default()))
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["--render", input, out] => headless(input, out),
        _ => eframe::run_native(
            "GRIT",
            eframe::NativeOptions {
                viewport: egui::ViewportBuilder::default().with_inner_size([1280.0, 820.0]),
                ..Default::default()
            },
            Box::new(|cc| Ok(Box::new(ui::App::new(cc, args.first().map(Into::into))))),
        )
        .map_err(|e| e.to_string()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("grit: {e}");
            ExitCode::FAILURE
        }
    }
}
