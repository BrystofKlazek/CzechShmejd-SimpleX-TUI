//! Image preview in one separate, reusable Kitty window.
//!
//! The TUI writes the canonical path of the image to show into `image.json` inside a
//! private temp directory (mode 0700, created by `tempfile`). The viewer is this same
//! binary started as `cechsmejd-tui --viewer DIR` inside a new Kitty window; it polls that
//! file and renders with `kitten icat` (Kitty's own image tool, written in Go). We never
//! pass image paths through a shell. Closing the window is fine: it is reopened on demand.
use anyhow::{Context, Result};
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    thread,
    time::Duration,
};

pub struct Preview {
    dir: tempfile::TempDir,
    child: Option<Child>,
}

impl Preview {
    pub fn new() -> Result<Self> {
        Ok(Self {
            dir: tempfile::Builder::new()
                .prefix("cechsmejd-preview")
                .tempdir()?,
            child: None,
        })
    }

    pub fn show(&mut self, path: &Path) -> Result<()> {
        let data = serde_json::to_vec(&path.canonicalize()?)?;
        // Write + rename so the viewer never reads a half-written file.
        fs::write(self.dir.path().join("next"), data)?;
        fs::rename(
            self.dir.path().join("next"),
            self.dir.path().join("image.json"),
        )?;
        let alive = match self.child.as_mut() {
            Some(c) => c.try_wait()?.is_none(),
            None => false,
        };
        if !alive {
            let child = Command::new("kitty")
                .args(["--title", "ČechŠmejd images"])
                .arg(std::env::current_exe()?)
                .arg("--viewer")
                .arg(self.dir.path())
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .context("could not start a Kitty window for the preview (is `kitty` in PATH?)")?;
            self.child = Some(child);
        }
        Ok(())
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

/// Viewer loop (runs inside the Kitty window). Re-renders when a new image is requested
/// or the window is resized; exits when the TUI removes the directory.
pub fn worker(dir: &Path) -> Result<()> {
    let mut shown: Option<(PathBuf, (u16, u16))> = None;
    while dir.is_dir() {
        let size = crossterm::terminal::size().unwrap_or((0, 0));
        let wanted = fs::read(dir.join("image.json"))
            .ok()
            .and_then(|d| serde_json::from_slice::<PathBuf>(&d).ok());
        if let Some(path) = wanted {
            if shown.as_ref() != Some(&(path.clone(), size)) {
                render(&path)?;
                shown = Some((path, size));
            }
        }
        thread::sleep(Duration::from_millis(200));
    }
    Ok(())
}

fn render(path: &Path) -> Result<()> {
    let _ = Command::new("kitten").args(["icat", "--clear"]).status();
    let name = crate::model::one_line(&path.file_name().unwrap_or_default().to_string_lossy());
    print!("\x1b[2J\x1b[H{name}\n\n");
    io::stdout().flush()?;
    let ok = Command::new("kitten")
        .args(["icat", "--stdin=no", "--align=left"])
        .arg(path)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !ok {
        println!("Preview failed: not a supported image, or `kitten` is missing.");
    }
    io::stdout().flush()?;
    Ok(())
}
