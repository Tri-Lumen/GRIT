//! The update controls. All network work happens off the UI thread.

use std::path::PathBuf;
use std::sync::mpsc::{channel, Receiver};

use grit_update::Update;

enum State {
    Idle,
    Checking,
    UpToDate,
    Available(Update),
    Downloading(Update),
    Ready(PathBuf),
    Failed(String),
}

enum Message {
    Checked(Result<Option<Update>, String>),
    Downloaded(Result<PathBuf, String>),
}

pub struct Updater {
    state: State,
    rx: Option<Receiver<Message>>,
}

impl Default for Updater {
    fn default() -> Self {
        Self { state: State::Idle, rx: None }
    }
}

impl Updater {
    fn start(&mut self, ctx: &egui::Context, work: impl FnOnce() -> Message + Send + 'static) {
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(work());
            ctx.request_repaint();
        });
        self.rx = Some(rx);
    }

    pub fn check(&mut self, ctx: &egui::Context) {
        if matches!(self.state, State::Checking | State::Downloading(_)) {
            return;
        }
        self.state = State::Checking;
        self.start(ctx, || Message::Checked(grit_update::check()));
    }

    pub fn poll(&mut self) {
        let Some(Ok(message)) = self.rx.as_ref().map(Receiver::try_recv) else { return };
        self.rx = None;
        self.state = match message {
            Message::Checked(Ok(Some(u))) => State::Available(u),
            Message::Checked(Ok(None)) => State::UpToDate,
            Message::Downloaded(Ok(path)) => State::Ready(path),
            Message::Checked(Err(e)) | Message::Downloaded(Err(e)) => State::Failed(e),
        };
    }

    /// The version waiting to be installed, for the top bar.
    pub fn available(&self) -> Option<&str> {
        match &self.state {
            State::Available(u) => Some(&u.version),
            _ => None,
        }
    }

    pub fn show(&mut self, ui: &mut egui::Ui, muted: egui::Color32) {
        ui.horizontal(|ui| {
            ui.colored_label(muted, format!("Version {}", grit_update::current_version()));
            if ui.button("Check for updates").clicked() {
                self.check(ui.ctx());
            }
        });
        match &self.state {
            State::Idle => {}
            State::Checking => {
                ui.label("Checking…");
            }
            State::UpToDate => {
                ui.label("This is the latest version.");
            }
            State::Available(u) => {
                let u = u.clone();
                ui.label(format!("Version {} is available.", u.version));
                if let Some(why) = u.why_not {
                    ui.colored_label(muted, why);
                }
                ui.horizontal(|ui| {
                    ui.hyperlink_to("Release page", grit_update::RELEASES);
                    if u.can_download() && ui.button("Download").clicked() {
                        self.state = State::Downloading(u.clone());
                        self.start(ui.ctx(), move || Message::Downloaded(grit_update::download(&u)));
                    }
                });
            }
            State::Downloading(u) => {
                ui.label(format!("Downloading {}…", u.version));
            }
            State::Ready(path) => {
                let path = path.clone();
                ui.label(format!("Downloaded and verified: {}", path.display()));
                if grit_update::Kind::here() == Some(grit_update::Kind::AppImage) {
                    ui.colored_label(muted, "Close GRIT and run the new file.");
                } else if ui.button("Install").clicked() {
                    match grit_update::open(&path) {
                        Ok(true) => ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close),
                        Ok(false) => {}
                        Err(e) => self.state = State::Failed(e),
                    }
                }
            }
            State::Failed(e) => {
                ui.colored_label(muted, format!("Update failed: {e}"));
                ui.hyperlink_to("Release page", grit_update::RELEASES);
            }
        }
    }
}
