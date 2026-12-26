//! cosmic-file-dialog [--folder] [--path DIRECTORY] [--title TITLE] [--filter LABEL=MIME[,MIME...]]...
//!
//! COSMIC's open dialog for programs that ask the desktop portal for it: there is no portal
//! on Redox. Prints the path that was chosen; exits with 1 if none was.

use cosmic::app::{self, Core, Settings, Task};
use cosmic::iced::{Subscription, window};
use cosmic::{Application, Element, executor, widget};
use cosmic_files::dialog::{
    Dialog, DialogFilter, DialogFilterPattern, DialogKind, DialogMessage, DialogResult,
    DialogSettings,
};
use std::io::Write;
use std::os::unix::ffi::OsStrExt;
use std::path::PathBuf;
use std::process;

/// Ends the program at once. `process::exit` runs the exit handlers of the C libraries first, and
/// with the window still open and drawing it did not come back: the caller waited for ever.
fn quit(status: i32) -> ! {
    unsafe extern "C" {
        fn _exit(status: i32) -> !;
    }
    // SAFETY: takes no pointers, and what was printed is flushed
    unsafe { _exit(status) }
}

#[derive(Clone, Debug, Default)]
struct Args {
    folder: bool,
    path: Option<PathBuf>,
    title: Option<String>,
    filters: Vec<DialogFilter>,
}

impl Args {
    fn parse(mut args: impl Iterator<Item = String>) -> Result<Self, String> {
        let mut parsed = Self::default();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--folder" => parsed.folder = true,
                "--path" => parsed.path = Some(args.next().ok_or("--path needs a directory")?.into()),
                "--title" => parsed.title = Some(args.next().ok_or("--title needs a title")?),
                "--filter" => {
                    let filter = args.next().ok_or("--filter needs LABEL=MIME")?;
                    let (label, mimes) = filter.split_once('=').ok_or("--filter needs LABEL=MIME")?;
                    parsed.filters.push(DialogFilter {
                        label: label.to_string(),
                        patterns: mimes
                            .split(',')
                            .map(|mime| DialogFilterPattern::Mime(mime.to_string()))
                            .collect(),
                    });
                }
                _ => return Err(format!("unknown argument {arg}")),
            }
        }
        Ok(parsed)
    }
}

#[derive(Clone, Debug)]
enum Message {
    Dialog(DialogMessage),
    Result(DialogResult),
}

struct App {
    core: Core,
    dialog: Dialog<Message>,
}

impl Application for App {
    type Executor = executor::Default;
    type Flags = Args;
    type Message = Message;

    const APP_ID: &'static str = "com.system76.CosmicFilesDialog";

    fn core(&self) -> &Core {
        &self.core
    }

    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }

    fn init(core: Core, args: Args) -> (Self, Task<Message>) {
        let kind = if args.folder { DialogKind::OpenFolder } else { DialogKind::OpenFile };
        let mut settings = DialogSettings::new().app_id(Self::APP_ID.to_string()).kind(kind);
        if let Some(path) = args.path {
            settings = settings.path(path);
        }
        let (mut dialog, task) = Dialog::new(settings, Message::Dialog, Message::Result);
        let mut tasks = vec![task];
        if let Some(title) = args.title {
            tasks.push(dialog.set_title(title));
        }
        if !args.filters.is_empty() {
            tasks.push(dialog.set_filters(args.filters, Some(0)));
        }
        (Self { core, dialog }, Task::batch(tasks))
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Dialog(message) => self.dialog.update(message),
            Message::Result(DialogResult::Open(paths)) if !paths.is_empty() => {
                let mut line = paths[0].as_os_str().as_bytes().to_vec();
                line.push(b'\n');
                let mut out = std::io::stdout();
                quit(match out.write_all(&line).and_then(|()| out.flush()) {
                    Ok(()) => 0,
                    Err(_) => 2,
                });
            }
            Message::Result(_) => quit(1),
        }
    }

    fn view_window(&self, id: window::Id) -> Element<'_, Message> {
        self.dialog.view(id)
    }

    // The dialog is the only window
    fn view(&self) -> Element<'_, Message> {
        widget::text::body("").into()
    }

    fn subscription(&self) -> Subscription<Message> {
        self.dialog.subscription()
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args = Args::parse(std::env::args().skip(1)).unwrap_or_else(|err| {
        eprintln!("cosmic-file-dialog: {err}");
        process::exit(2)
    });
    app::run::<App>(Settings::default().no_main_window(true), args)?;
    process::exit(1)
}
