// SPDX-License-Identifier: GPL-3.0-only

//! Sound on Redox: the output volume, mute and a test sound. Upstream's page
//! (sound/mod.rs) talks to PipeWire; here audiod mixes what all programs play,
//! at the volume in /scheme/audio/volume. The volume is also kept in a file
//! that audiod reads when it starts.

use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::time::Duration;

use cosmic::iced::{Alignment, Length};
use cosmic::widget::{self, settings};
use cosmic::{Apply, Element, Task};
use cosmic_settings_page::{self as page, Section, section};
use slotmap::SlotMap;

const DEVICE: &str = "/scheme/audio";
const VOLUME: &str = "/scheme/audio/volume";
const SAVED_DIR: &str = "/etc/audiod";
const SAVED: &str = "/etc/audiod/volume";
/// How often the page reads the volume while it is open
const REFRESH: Duration = Duration::from_secs(2);
/// The volume is kept once it has not changed for this long
const SETTLED: Duration = Duration::from_millis(500);
/// What unmute sets if the volume before is not known
const DEFAULT_VOLUME: u32 = 50;

const RATE: usize = 44_100;
const CHUNK_FRAMES: usize = 512;

#[derive(Clone, Debug)]
pub enum Message {
    /// Time to read the volume again (of the visit with this number)
    Tick(u64),
    /// The volume read, and how many changes had been made by then
    Loaded(Option<u32>, u64),
    SetVolume(u32),
    ToggleMute,
    /// Keep the volume, if this is still the last change
    Save(u64),
    Saved(Option<String>),
    Test,
    Tested(Option<String>),
}

impl From<Message> for crate::pages::Message {
    fn from(message: Message) -> Self {
        crate::pages::Message::SoundRedox(message)
    }
}

#[derive(Default)]
pub struct Page {
    entity: page::Entity,
    /// `None`: there is no sound output
    volume: Option<u32>,
    volume_text: String,
    before_mute: Option<u32>,
    loaded: bool,
    visit: u64,
    changes: u64,
    testing: bool,
    error: Option<String>,
}

impl page::AutoBind<crate::pages::Message> for Page {}

impl page::Page<crate::pages::Message> for Page {
    fn set_id(&mut self, entity: page::Entity) {
        self.entity = entity;
    }

    fn info(&self) -> page::Info {
        // An icon the image has (it lacks preferences-sound-symbolic)
        page::Info::new("sound", "audio-volume-high-symbolic")
            .title(fl!("sound"))
            .description("Output volume and a test sound")
    }

    fn content(
        &self,
        sections: &mut SlotMap<section::Entity, Section<crate::pages::Message>>,
    ) -> Option<page::Content> {
        Some(vec![sections.insert(
            Section::default().view::<Page>(move |_binder, page, _section| {
                page.view().map(crate::pages::Message::SoundRedox)
            }),
        )])
    }

    fn on_enter(&mut self) -> Task<crate::pages::Message> {
        self.visit += 1;
        self.error = None;
        cosmic::task::message(crate::pages::Message::SoundRedox(Message::Tick(self.visit)))
    }

    fn on_leave(&mut self) -> Task<crate::pages::Message> {
        self.visit += 1;
        Task::none()
    }
}

impl Page {
    pub fn update(&mut self, message: Message) -> Task<crate::pages::Message> {
        match message {
            Message::Tick(visit) if visit == self.visit => {
                let changes = self.changes;
                let load = blocking(read_volume, move |volume| Message::Loaded(volume.ok(), changes));
                let again = cosmic::task::future(async move {
                    tokio::time::sleep(REFRESH).await;
                    crate::pages::Message::SoundRedox(Message::Tick(visit))
                });
                return Task::batch([load, again]);
            }
            Message::Tick(_) => {}
            Message::Loaded(volume, changes) => {
                self.loaded = true;
                // Not a volume from before the slider was moved
                if changes == self.changes {
                    self.show(volume);
                }
            }
            Message::SetVolume(volume) => return self.set(volume),
            Message::ToggleMute => {
                let volume = match self.volume {
                    Some(0) => self.before_mute.take().unwrap_or(DEFAULT_VOLUME),
                    volume => {
                        self.before_mute = volume;
                        0
                    }
                };
                return self.set(volume);
            }
            Message::Save(change) if change == self.changes => {
                if let Some(volume) = self.volume {
                    return blocking(move || save_volume(volume), |saved| Message::Saved(failure("The volume was not kept for the next start", saved)));
                }
            }
            Message::Save(_) => {}
            Message::Saved(error) => {
                if error.is_some() {
                    self.error = error;
                }
            }
            Message::Test => {
                if !self.testing {
                    self.testing = true;
                    self.error = None;
                    return blocking(play_test, |played| Message::Tested(failure("The test sound failed", played)));
                }
            }
            Message::Tested(error) => {
                self.testing = false;
                self.error = error;
            }
        }
        Task::none()
    }

    fn show(&mut self, volume: Option<u32>) {
        self.volume = volume;
        self.volume_text = volume.map(|v| v.to_string()).unwrap_or_default();
    }

    /// Sets the volume at once, and has it kept when it settles
    fn set(&mut self, volume: u32) -> Task<crate::pages::Message> {
        let volume = volume.min(100);
        self.error = failure("The volume could not be set", write_volume(volume));
        if self.error.is_some() {
            return Task::none();
        }
        self.show(Some(volume));
        self.changes += 1;
        let change = self.changes;
        cosmic::task::future(async move {
            tokio::time::sleep(SETTLED).await;
            crate::pages::Message::SoundRedox(Message::Save(change))
        })
    }

    fn view(&self) -> Element<'_, Message> {
        let spacing = cosmic::theme::spacing();
        let Some(volume) = self.volume else {
            let text = if self.loaded {
                "No sound output: no sound card was found, or its driver is not running."
            } else {
                ""
            };
            return widget::text::body(text)
                .apply(widget::container)
                .center_x(Length::Fill)
                .into();
        };
        let slider = widget::slider(0..=100, volume, Message::SetVolume)
            .width(Length::Fill)
            .apply(widget::container)
            .max_width(250.);
        let control = widget::row::with_capacity(3)
            .align_y(Alignment::Center)
            .spacing(spacing.space_xxs)
            .push(
                widget::button::icon(widget::icon::from_name(if volume == 0 {
                    "audio-volume-muted-symbolic"
                } else {
                    "audio-volume-high-symbolic"
                }))
                .on_press(Message::ToggleMute),
            )
            .push(
                widget::text::body(self.volume_text.as_str())
                    .width(Length::Fixed(28.0))
                    .align_x(Alignment::Center),
            )
            .push(slider);
        let test = widget::button::standard(if self.testing { "Playing…" } else { "Play" })
            .on_press_maybe((!self.testing).then_some(Message::Test));
        let section = settings::section()
            .title(fl!("sound-output"))
            .add(settings::item::builder(fl!("sound-output", "volume")).control(control))
            .add(settings::item::builder("Test sound").control(test));
        let mut view = widget::column::with_capacity(2).spacing(spacing.space_l);
        if let Some(error) = &self.error {
            view = view.push(widget::warning(error.as_str()));
        }
        view.push(section).into()
    }
}

/// Runs `work`, which may wait, on a thread of its own
fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> io::Result<T> + Send + 'static,
    done: impl FnOnce(io::Result<T>) -> Message + Send + 'static,
) -> Task<crate::pages::Message> {
    cosmic::task::future(async move {
        let result = tokio::task::spawn_blocking(work)
            .await
            .unwrap_or_else(|why| Err(io::Error::other(why)));
        crate::pages::Message::SoundRedox(done(result))
    })
}

fn failure<T>(what: &str, result: io::Result<T>) -> Option<String> {
    result.err().map(|why| format!("{what}: {why}"))
}

fn read_volume() -> io::Result<u32> {
    std::fs::read_to_string(VOLUME)?
        .trim()
        .parse()
        .map_err(io::Error::other)
}

fn write_volume(volume: u32) -> io::Result<()> {
    OpenOptions::new()
        .write(true)
        .open(VOLUME)?
        .write_all(volume.to_string().as_bytes())
}

fn save_volume(volume: u32) -> io::Result<()> {
    std::fs::create_dir_all(SAVED_DIR)?;
    std::fs::write(SAVED, format!("{volume}\n"))
}

/// Three notes, 16 bit stereo at 44.1 kHz
fn test_sound() -> Vec<u8> {
    let note_frames = RATE * 2 / 5;
    let mut sound = Vec::with_capacity(3 * note_frames * 4);
    for note in [523.25_f32, 659.25, 783.99] {
        for frame in 0..note_frames {
            let t = frame as f32 / RATE as f32;
            // Soft start and end, or each note clicks
            let edge = frame.min(note_frames - frame) as f32 / (RATE as f32 / 100.0);
            let sample = (t * note * std::f32::consts::TAU).sin() * edge.min(1.0) * 16_000.0;
            let bytes = (sample as i16).to_le_bytes();
            sound.extend_from_slice(&bytes);
            sound.extend_from_slice(&bytes);
        }
    }
    sound
}

fn play_test() -> io::Result<()> {
    let mut device: File = OpenOptions::new().write(true).open(DEVICE)?;
    for chunk in test_sound().chunks(CHUNK_FRAMES * 4) {
        device.write_all(chunk)?;
    }
    // Closing drops what audiod has not played yet
    std::thread::sleep(Duration::from_millis(200));
    Ok(())
}
