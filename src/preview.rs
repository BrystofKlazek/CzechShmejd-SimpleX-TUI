//! One separate Kitty window, updated by completed-transfer events.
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
            dir: tempfile::tempdir()?,
            child: None,
        })
    }
    pub fn show(&mut self, path: &Path) -> Result<()> {
        let data = serde_json::to_vec(&path.canonicalize()?)?;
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
            self.child = Some(
                Command::new("kitty")
                    .args(["--title", "SimpleX Images"])
                    .arg(std::env::current_exe()?)
                    .arg("--viewer")
                    .arg(self.dir.path())
                    .stdin(Stdio::null())
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .spawn()
                    .context("Could not launch Kitty image viewer")?,
            );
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
pub fn worker(dir: &Path) -> Result<()> {
    let mut previous: Option<PathBuf> = None;
    while dir.is_dir() {
        if let Ok(data) = fs::read(dir.join("image.json")) {
            if let Ok(path) = serde_json::from_slice::<PathBuf>(&data) {
                if previous.as_ref() != Some(&path) {
                    let _ = Command::new("kitten").args(["icat", "--clear"]).status();
                    print!(
                        "\x1b[2J\x1b[HImage: {}\n\n",
                        crate::model::one_line(
                            &path.file_name().unwrap_or_default().to_string_lossy()
                        )
                    );
                    io::stdout().flush()?;
                    let result = Command::new("kitten")
                        .args(["icat", "--stdin=no"])
                        .arg(&path)
                        .status();
                    match result {
                        Ok(s) if s.success() => {}
                        _ => println!("Image preview failed. Check Kitty and the downloaded file."),
                    }
                    previous = Some(path);
                }
            }
        }
        thread::sleep(Duration::from_millis(250));
    }
    Ok(())
}
