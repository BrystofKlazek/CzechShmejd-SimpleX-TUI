//! ČechŠmejd TUI: a terminal frontend for the official SimpleX Chat backend.
//!
//! Module overview:
//! - `api`     WebSocket transport + command strings (the only code talking to the backend)
//! - `model`   typed views of backend JSON, text sanitizing, paths
//! - `app`     state and logic (events, commands, files)
//! - `ui`      drawing with ratatui
//! - `input`   line editor and file picker
//! - `preview` separate Kitty window for images
//! - `demo`    offline demo data
mod api;
mod app;
mod demo;
mod input;
mod model;
mod preview;
mod ui;

use anyhow::{bail, Context, Result};
use app::{App, Options};
use crossterm::{
    event::{self, DisableBracketedPaste, EnableBracketedPaste, Event},
    execute,
    terminal::{disable_raw_mode, enable_raw_mode, EnterAlternateScreen, LeaveAlternateScreen},
};
use ratatui::{backend::CrosstermBackend, Terminal};
use std::{
    env, fs, io,
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    time::Duration,
};

const USAGE: &str = "\
Usage: cechsmejd-tui [OPTIONS]

  --port PORT         local backend port (default 5225, must match backend.sh)
  --files DIR         backend's --files-folder (default ~/.local/share/cechsmejd-tui/files)
  --auto-images       start with automatic image download + preview enabled (F7 toggles)
  --auto-limit MB     max size of automatically downloaded images (default 20)
  --demo              offline demo, no backend needed
  --help              this text";

fn restore_terminal() {
    let _ = disable_raw_mode();
    let _ = execute!(io::stdout(), DisableBracketedPaste, LeaveAlternateScreen);
}

fn main() -> Result<()> {
    let args: Vec<String> = env::args().skip(1).collect();
    if args.first().map(String::as_str) == Some("--viewer") {
        return preview::worker(Path::new(args.get(1).context("missing viewer directory")?));
    }
    if fs::metadata("/proc/self")
        .map(|m| m.uid() == 0)
        .unwrap_or(false)
    {
        bail!("refusing to run as root");
    }
    let home = PathBuf::from(env::var_os("HOME").context("HOME is not set")?);
    let mut opts = Options {
        port: 5225,
        files: home.join(".local/share/cechsmejd-tui/files"),
        cwd: env::current_dir().unwrap_or_else(|_| home.clone()),
        home,
        auto_images: false,
        auto_limit: 20_000_000,
        demo: false,
    };
    let mut it = args.iter();
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "--demo" => opts.demo = true,
            "--auto-images" => opts.auto_images = true,
            "--port" => opts.port = it.next().context("--port needs a value")?.parse()?,
            "--files" => opts.files = PathBuf::from(it.next().context("--files needs a value")?),
            "--auto-limit" => {
                let mb: u64 = it.next().context("--auto-limit needs a value")?.parse()?;
                opts.auto_limit = mb * 1_000_000;
            }
            "--help" | "-h" => {
                println!("{USAGE}");
                return Ok(());
            }
            s => bail!("unknown argument {s}\n\n{USAGE}"),
        }
    }
    if !opts.demo {
        fs::create_dir_all(&opts.files)
            .with_context(|| format!("cannot create {}", opts.files.display()))?;
        fs::set_permissions(&opts.files, fs::Permissions::from_mode(0o700))?;
        opts.files = opts.files.canonicalize()?;
    }

    let mut app = App::new(opts)?;

    // Restore the terminal even if we panic, otherwise the shell is left in raw mode.
    let default_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        restore_terminal();
        default_hook(info);
    }));
    enable_raw_mode()?;
    execute!(io::stdout(), EnterAlternateScreen, EnableBracketedPaste)?;
    let result = run(&mut app);
    restore_terminal();
    result
}

fn run(app: &mut App) -> Result<()> {
    let mut terminal = Terminal::new(CrosstermBackend::new(io::stdout()))?;
    while !app.quit {
        app.tick();
        terminal.draw(|f| ui::draw(f, app))?;
        if event::poll(Duration::from_millis(50))? {
            match event::read()? {
                Event::Key(k) => app.key(k),
                Event::Paste(s) => app.paste(&s),
                _ => {} // resize: redrawn on the next iteration
            }
        }
    }
    Ok(())
}
