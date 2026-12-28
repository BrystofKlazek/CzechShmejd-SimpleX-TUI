//! Image preview in a separate window.
//!
//! With `--image-viewer CMD` the image is handed to that program: `CMD /path/to/image`,
//! started directly (no shell), one viewer at a time.
//!
//! Without it, one reusable Kitty window is used. The TUI writes the canonical path of the image to show into `image.json` inside a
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
    /// Program and arguments of the user's own image viewer; `None` means the Kitty window.
    viewer: Option<Vec<String>>,
}

impl Preview {
    pub fn new(viewer: Option<Vec<String>>) -> Result<Self> {
        Ok(Self {
            dir: tempfile::Builder::new()
                .prefix("cechsmejd-preview")
                .tempdir()?,
            child: None,
            viewer,
        })
    }

    pub fn show(&mut self, path: &Path) -> Result<()> {
        // Canonical paths are absolute, so the viewer can't mistake one for an option.
        let path = path.canonicalize()?;
        if let Some((program, args)) = self.viewer.as_ref().and_then(|v| v.split_first()) {
            let child = Command::new(program)
                .args(args)
                .arg(&path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .with_context(|| format!("could not start the image viewer `{program}`"))?;
            // One viewer at a time: the new image replaces the old window.
            self.stop();
            self.child = Some(child);
            return Ok(());
        }
        let data = serde_json::to_vec(&path)?;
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

    /// Closes the viewer window we started, if it is still open.
    fn stop(&mut self) {
        if let Some(mut c) = self.child.take() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

impl Drop for Preview {
    fn drop(&mut self) {
        self.stop();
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

#[cfg(test)]
mod tests {
    use super::*;

    fn image(dir: &Path) -> PathBuf {
        let p = dir.join("my fotka ěš.png");
        fs::write(&p, b"x").unwrap();
        p
    }

    #[test]
    fn own_viewer_gets_the_path_as_one_argument() {
        let d = tempfile::tempdir().unwrap();
        let out = d.path().join("out");
        fs::create_dir(&out).unwrap();
        // Stand-in for a viewer: `cp --target-directory=OUT PATH` copies what it was given.
        let viewer = vec![
            "cp".to_owned(),
            format!("--target-directory={}", out.display()),
        ];
        let mut p = Preview::new(Some(viewer)).unwrap();
        p.show(&image(d.path())).unwrap();
        assert!(p.child.as_mut().unwrap().wait().unwrap().success());
        assert!(out.join("my fotka ěš.png").is_file());
    }

    #[test]
    fn own_viewer_is_replaced_by_the_next_image_and_closed_at_the_end() {
        let d = tempfile::tempdir().unwrap();
        let img = image(d.path());
        // Stand-in for a viewer window that stays open: `tail -f PATH` never ends by itself.
        let mut p = Preview::new(Some(vec!["tail".to_owned(), "-f".to_owned()])).unwrap();
        p.show(&img).unwrap();
        let first = p.child.as_ref().unwrap().id();
        assert!(Path::new(&format!("/proc/{first}")).exists());
        p.show(&img).unwrap();
        let second = p.child.as_ref().unwrap().id();
        assert!(!Path::new(&format!("/proc/{first}")).exists());
        assert!(Path::new(&format!("/proc/{second}")).exists());
        drop(p);
        assert!(!Path::new(&format!("/proc/{second}")).exists());
    }

    #[test]
    fn missing_viewer_is_reported() {
        let d = tempfile::tempdir().unwrap();
        let mut p = Preview::new(Some(vec!["no-such-viewer-cechsmejd".to_owned()])).unwrap();
        let e = p.show(&image(d.path())).unwrap_err();
        assert!(
            format!("{e:#}").contains("no-such-viewer-cechsmejd"),
            "{e:#}"
        );
    }
}
