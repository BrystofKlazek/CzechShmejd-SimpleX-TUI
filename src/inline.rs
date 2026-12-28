//! Picture pane: images drawn inside the TUI, next to the chat (`--inline-images`).
//!
//! Decoding files from other people is the risky part of showing images, so it is opt-in
//! and kept away from the main loop. A worker thread decodes and scales, with limits on the
//! picture's size and memory, and hands back something the terminal can draw. A decoder
//! that crashes ends that one picture, not the program.
use crate::model::one_line;
use anyhow::{anyhow, Context, Result};
use image::{imageops::FilterType, DynamicImage};
use ratatui::layout::Rect;
use ratatui_image::{
    picker::{Capability, Picker, ProtocolType},
    protocol::Protocol,
    Resize,
};
use std::{
    cell::Cell,
    panic::{self, AssertUnwindSafe},
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, Sender},
    thread,
};

/// Name of the worker thread. The panic hook in `main` uses it to leave the terminal alone
/// when a decoder crashes.
pub const WORKER: &str = "images";
/// Larger pictures are refused instead of decoded.
const MAX_SIDE: u32 = 16_384;
const MAX_MEMORY: u64 = 512 * 1024 * 1024;
/// Decoded pictures are kept at most this large; a terminal pane cannot show more.
const KEEP_SIDE: u32 = 2_560;

/// Columns and rows.
type Size = (u16, u16);

struct Job {
    path: PathBuf,
    size: Size,
}

struct Done {
    path: PathBuf,
    size: Size,
    result: Result<Protocol, String>,
}

/// What the pane should draw right now.
pub enum View<'a> {
    Loading,
    Ready(&'a Protocol),
    Failed(&'a str),
}

pub struct Inline {
    jobs: Sender<Job>,
    done: Receiver<Done>,
    /// The picture the pane shows or waits for. `None`: the pane is closed.
    path: Option<PathBuf>,
    /// What the worker was last asked for, so that it is asked only once.
    requested: Option<(PathBuf, Size)>,
    /// The worker's latest answer.
    ready: Option<Done>,
    /// Room inside the pane. Written by the renderer, read by `tick`.
    pub room: Cell<Size>,
}

impl Inline {
    /// Asks the terminal whether it can draw images and starts the pane's worker if it can.
    /// `Ok(None)` if it can't: previews are then left to the separate window. Call after
    /// entering the alternate screen and before reading keys, because the terminal's answer
    /// arrives on the same channel as key presses.
    pub fn detect() -> Result<Option<Self>> {
        let Ok(mut picker) = Picker::from_query_stdio() else {
            return Ok(None);
        };
        let Some(protocol) = reported(picker.capabilities()) else {
            return Ok(None);
        };
        picker.set_protocol_type(protocol);
        Ok(Some(Self::new(picker)?))
    }

    pub fn new(picker: Picker) -> Result<Self> {
        let (jobs, jobs_rx) = mpsc::channel();
        let (done_tx, done) = mpsc::channel();
        thread::Builder::new()
            .name(WORKER.into())
            .spawn(move || worker(picker, jobs_rx, done_tx))
            .context("could not start the image thread")?;
        Ok(Self {
            jobs,
            done,
            path: None,
            requested: None,
            ready: None,
            room: Cell::new((0, 0)),
        })
    }

    /// Opens the pane with this picture. The picture itself arrives later, through `tick`.
    pub fn show(&mut self, path: &Path) -> Result<()> {
        self.path = Some(path.canonicalize()?);
        Ok(())
    }

    pub fn close(&mut self) {
        self.path = None;
        self.requested = None;
        self.ready = None;
    }

    /// The picture in the pane, if the pane is open.
    pub fn open(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn view(&self) -> View<'_> {
        let room = self.room.get();
        match &self.ready {
            Some(d) if Some(&d.path) == self.path.as_ref() => match &d.result {
                // Prepared for a larger pane (the window just shrank): wait for the new one.
                Ok(_) if d.size.0 > room.0 || d.size.1 > room.1 => View::Loading,
                Ok(protocol) => View::Ready(protocol),
                Err(e) => View::Failed(e),
            },
            _ => View::Loading,
        }
    }

    /// Collects finished pictures and asks for a new one when the picture or the pane's size
    /// changed. Returns the error text if a picture just failed.
    pub fn tick(&mut self) -> Option<String> {
        let mut failed = None;
        while let Ok(d) = self.done.try_recv() {
            if Some(&d.path) == self.path.as_ref() {
                failed = d.result.as_ref().err().cloned();
                self.ready = Some(d);
            }
        }
        let size = self.room.get();
        if let Some(path) = &self.path {
            let wanted = (path.clone(), size);
            if size.0 > 0 && size.1 > 0 && self.requested.as_ref() != Some(&wanted) {
                let job = Job {
                    path: path.clone(),
                    size,
                };
                if self.jobs.send(job).is_ok() {
                    self.requested = Some(wanted);
                }
            }
        }
        failed
    }
}

/// The image protocol the terminal itself reported, Kitty's before sixel; `None` if neither.
/// The library would also guess from environment variables such as `TERM_PROGRAM`, which a
/// terminal started from another terminal inherits. A wrong guess leaves the pane empty, so
/// only the terminal's own answer counts.
fn reported(answers: &[Capability]) -> Option<ProtocolType> {
    let has = |wanted: fn(&Capability) -> bool| answers.iter().any(wanted);
    if has(|c| matches!(c, Capability::Kitty)) {
        Some(ProtocolType::Kitty)
    } else if has(|c| matches!(c, Capability::Sixel)) {
        Some(ProtocolType::Sixel)
    } else {
        None
    }
}

fn worker(picker: Picker, jobs: Receiver<Job>, done: Sender<Done>) {
    // The last decoded picture, so that resizing the window does not decode it again.
    let mut cache: Option<(PathBuf, DynamicImage)> = None;
    while let Ok(mut job) = jobs.recv() {
        // Only the newest request matters, e.g. while the window is being resized.
        while let Ok(newer) = jobs.try_recv() {
            job = newer;
        }
        let result = panic::catch_unwind(AssertUnwindSafe(|| encode(&picker, &mut cache, &job)))
            .unwrap_or_else(|_| Err(anyhow!("the image decoder crashed")))
            .map_err(|e| one_line(&format!("{e:#}")));
        if result.is_err() {
            cache = None;
        }
        let answer = Done {
            path: job.path,
            size: job.size,
            result,
        };
        if done.send(answer).is_err() {
            break; // the TUI is gone
        }
    }
}

/// Decodes the picture (unless it is the cached one) and prepares it for this pane size.
fn encode(
    picker: &Picker,
    cache: &mut Option<(PathBuf, DynamicImage)>,
    job: &Job,
) -> Result<Protocol> {
    let image = match cache {
        Some((path, image)) if *path == job.path => image.clone(),
        _ => {
            *cache = None; // free the old picture before loading the next
            let image = decode(&job.path)?;
            *cache = Some((job.path.clone(), image.clone()));
            image
        }
    };
    let area = Rect::new(0, 0, job.size.0, job.size.1);
    Ok(picker.new_protocol(image, area, Resize::Fit(Some(FilterType::Triangle)))?)
}

fn decode(path: &Path) -> Result<DynamicImage> {
    // The format is taken from the file's content, not from its name.
    let mut reader = image::ImageReader::open(path)?.with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(MAX_MEMORY);
    reader.limits(limits);
    let image = reader.decode().context("cannot read this image")?;
    Ok(if image.width() > KEEP_SIDE || image.height() > KEEP_SIDE {
        image.thumbnail(KEEP_SIDE, KEEP_SIDE)
    } else {
        image
    })
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// A pane that draws with coloured half blocks, which works without a real terminal.
    pub fn pane() -> Inline {
        Inline::new(Picker::halfblocks()).unwrap()
    }

    pub fn picture(dir: &Path, name: &str, width: u32, height: u32) -> PathBuf {
        let p = dir.join(name);
        image::RgbImage::from_pixel(width, height, image::Rgb([200, 30, 30]))
            .save(&p)
            .unwrap();
        p
    }

    /// Runs `tick` until the worker has answered for the current picture and size.
    pub fn wait(pane: &mut Inline) -> Option<String> {
        let start = Instant::now();
        let mut failed = None;
        loop {
            failed = pane.tick().or(failed);
            let wanted = pane.path.clone().map(|p| (p, pane.room.get()));
            let have = pane.ready.as_ref().map(|d| (d.path.clone(), d.size));
            if wanted.is_some() && wanted == have {
                return failed;
            }
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "worker timed out"
            );
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn picture_is_fitted_into_the_pane_and_refitted_after_a_resize() {
        let d = tempfile::tempdir().unwrap();
        let mut pane = pane();
        assert!(matches!(pane.view(), View::Loading));
        pane.show(&picture(d.path(), "wide ěš.png", 400, 100))
            .unwrap();
        pane.room.set((40, 20));
        assert_eq!(wait(&mut pane), None);
        let View::Ready(first) = pane.view() else {
            panic!("no picture")
        };
        let first = first.area();
        assert!(first.width > 0 && first.width <= 40 && first.height > 0 && first.height <= 20);
        pane.room.set((10, 20));
        wait(&mut pane);
        let View::Ready(second) = pane.view() else {
            panic!("no picture")
        };
        assert!(second.area().width <= 10 && second.area().width < first.width);
    }

    #[test]
    fn broken_file_is_reported_and_the_next_picture_still_works() {
        let d = tempfile::tempdir().unwrap();
        let bad = d.path().join("broken.png");
        std::fs::write(&bad, b"this is not a picture").unwrap();
        let mut pane = pane();
        pane.room.set((20, 10));
        pane.show(&bad).unwrap();
        assert!(wait(&mut pane).is_some());
        assert!(matches!(pane.view(), View::Failed(_)));
        pane.show(&picture(d.path(), "good.png", 8, 8)).unwrap();
        assert_eq!(wait(&mut pane), None);
        assert!(matches!(pane.view(), View::Ready(_)));
    }

    #[test]
    fn oversized_picture_is_refused() {
        let d = tempfile::tempdir().unwrap();
        let mut pane = pane();
        pane.room.set((20, 10));
        pane.show(&picture(d.path(), "huge.bmp", MAX_SIDE + 1, 1))
            .unwrap();
        assert!(wait(&mut pane).is_some());
        assert!(matches!(pane.view(), View::Failed(_)));
    }

    #[test]
    fn only_the_terminals_own_answer_chooses_the_protocol() {
        use Capability::*;
        let cell = CellSize(Some((10, 20)));
        assert_eq!(
            reported(&[cell.clone(), Kitty, Sixel]),
            Some(ProtocolType::Kitty)
        );
        assert_eq!(
            reported(&[Sixel, RectangularOps]),
            Some(ProtocolType::Sixel)
        );
        // No image protocol reported: the separate window is used instead.
        assert_eq!(reported(&[cell, RectangularOps]), None);
        assert_eq!(reported(&[]), None);
    }

    #[test]
    fn closing_forgets_the_picture() {
        let d = tempfile::tempdir().unwrap();
        let mut pane = pane();
        pane.room.set((20, 10));
        pane.show(&picture(d.path(), "a.png", 8, 8)).unwrap();
        wait(&mut pane);
        pane.close();
        assert!(pane.open().is_none());
        assert!(matches!(pane.view(), View::Loading));
    }
}
