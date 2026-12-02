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
    path::PathBuf,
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

/// Everything that can be set on the command line, before defaults that need the
/// environment (like `$HOME`) are filled in.
#[derive(Debug, PartialEq)]
struct Cli {
    /// Internal: set by the TUI when it starts the preview window. Not in `USAGE`.
    viewer: Option<PathBuf>,
    port: u16,
    files: Option<PathBuf>,
    auto_images: bool,
    auto_limit_mb: u64,
    demo: bool,
    help: bool,
}

impl Default for Cli {
    fn default() -> Self {
        Cli {
            viewer: None,
            port: 5225,
            files: None,
            auto_images: false,
            auto_limit_mb: 20,
            demo: false,
            help: false,
        }
    }
}

/// Parses the arguments (without the program name). Options may come in any order; an
/// option that takes a value consumes the next word. To add an option, add a field to
/// `Cli` and one line here.
fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Cli> {
    let mut cli = Cli::default();
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        // The value of an option like `--port 5301` is simply the next word.
        let mut value = || args.next().with_context(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--viewer" => cli.viewer = Some(value()?.into()),
            "--port" => cli.port = value()?.parse().context("--port must be a number")?,
            "--files" => cli.files = Some(value()?.into()),
            "--auto-images" => cli.auto_images = true,
            "--auto-limit" => {
                cli.auto_limit_mb = value()?.parse().context("--auto-limit must be a number")?
            }
            "--demo" => cli.demo = true,
            "--help" | "-h" => cli.help = true,
            _ => bail!("unknown argument {arg}\n\n{USAGE}"),
        }
    }
    Ok(cli)
}

fn main() -> Result<()> {
    if fs::metadata("/proc/self")
        .map(|m| m.uid() == 0)
        .unwrap_or(false)
    {
        bail!("refusing to run as root");
    }
    // Word 0 is the program's own path, not an argument.
    let cli = parse_args(env::args().skip(1))?;
    if cli.help {
        println!("{USAGE}");
        return Ok(());
    }
    if let Some(dir) = &cli.viewer {
        return preview::worker(dir);
    }

    let home = PathBuf::from(env::var_os("HOME").context("HOME is not set")?);
    let mut opts = Options {
        port: cli.port,
        files: cli
            .files
            .unwrap_or_else(|| home.join(".local/share/cechsmejd-tui/files")),
        cwd: env::current_dir().unwrap_or_else(|_| home.clone()),
        home,
        auto_images: cli.auto_images,
        auto_limit: cli.auto_limit_mb.saturating_mul(1_000_000),
        demo: cli.demo,
    };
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

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> Result<Cli> {
        parse_args(s.split_whitespace().map(String::from))
    }

    #[test]
    fn defaults_and_any_order() {
        assert_eq!(parse("").unwrap(), Cli::default());
        let a = parse("--port 5301 --demo --auto-limit 5").unwrap();
        let b = parse("--auto-limit 5 --demo --port 5301").unwrap();
        assert_eq!(a, b);
        assert_eq!((a.port, a.demo, a.auto_limit_mb), (5301, true, 5));
    }

    #[test]
    fn viewer_is_an_ordinary_option() {
        let c = parse("--port 5301 --viewer /tmp/x").unwrap();
        assert_eq!(c.viewer, Some(PathBuf::from("/tmp/x")));
        assert_eq!(c.port, 5301);
    }

    #[test]
    fn bad_input_is_an_error() {
        assert!(parse("--viewer").is_err()); // missing value
        assert!(parse("--port").is_err());
        assert!(parse("--port abc").is_err());
        assert!(parse("--prot 5301").is_err()); // typo
        assert!(parse("--viewer /tmp/x extra").is_err()); // stray word
    }
}
