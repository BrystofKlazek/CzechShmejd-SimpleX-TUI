//! Launch the official SimpleX CLI. Only simplex-chat opens or migrates the databases.
use crate::{api, model, Cli};
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use std::{
    env,
    fs::{self, File},
    io::{self, Write},
    os::unix::{fs::MetadataExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Debug, Default, PartialEq)]
pub enum Action {
    #[default]
    Chat,
    Setup,
    Init,
    Backend,
    Check,
}

#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Profile {
    Separate,
    Existing,
    Custom(PathBuf),
    Attach,
}

/// Only `setup` and `init` persist these choices. Never store server URIs or keys.
#[derive(Serialize, Deserialize)]
struct Settings {
    profile: Profile,
    port: u16,
    files: PathBuf,
}

fn choose_profile(home: &Path) -> Result<Profile> {
    let found = home.join(".simplex/simplex_v1_chat.db").is_file();
    eprintln!(
        "Choose a SimpleX profile. Close other clients and back up existing databases first."
    );
    eprintln!(
        "1. Existing CLI profile (~/.simplex/simplex_v1, {})",
        if found { "found" } else { "not found" }
    );
    eprintln!("2. Create or configure a separate profile (default)");
    eprintln!("3. Existing database at another location");
    eprintln!("4. Connect only (use --port and --files to match a running backend)");
    match prompt("Profile [2]: ")?.as_str() {
        "1" => Ok(Profile::Existing),
        "" | "2" => Ok(Profile::Separate),
        "3" => {
            let path = prompt("Database prefix or *_chat.db path: ")?;
            ensure!(!path.is_empty(), "a database path is required");
            Ok(Profile::Custom(path.into()))
        }
        "4" => Ok(Profile::Attach),
        _ => bail!("choose a number from 1 to 4"),
    }
}

fn prompt(label: &str) -> Result<String> {
    eprint!("{label}");
    io::stderr().flush()?;
    let mut line = String::new();
    ensure!(io::stdin().read_line(&mut line)? > 0, "setup cancelled");
    Ok(line.trim().to_owned())
}

fn setting(name: &str) -> Option<std::ffi::OsString> {
    env::var_os(name).filter(|v| !v.is_empty())
}

impl Settings {
    fn resolve(cli: &mut Cli, home: &Path, base: &Path, config: &Path) -> Result<Self> {
        let saved = if matches!(cli.action, Action::Init | Action::Setup) || cli.demo {
            None
        } else {
            match fs::read(config) {
                Ok(data) => Some(serde_json::from_slice::<Settings>(&data).with_context(|| {
                    format!("invalid {}; run cechsmejd-tui setup", config.display())
                })?),
                Err(e) if e.kind() == io::ErrorKind::NotFound => None,
                Err(e) => {
                    return Err(e).with_context(|| format!("cannot read {}", config.display()))
                }
            }
        };
        let port = if let Some(port) = cli.port {
            port
        } else if let Some(value) = setting("SX_TUI_PORT").filter(|_| !cli.demo) {
            value
                .to_string_lossy()
                .parse()
                .context("invalid SX_TUI_PORT")?
        } else {
            saved.as_ref().map_or(5225, |s| s.port)
        };
        ensure!(port != 0, "port must be between 1 and 65535");
        let files = match cli.files.take() {
            Some(path) => std::path::absolute(path)?,
            None => saved
                .as_ref()
                .map(|s| s.files.clone())
                .unwrap_or_else(|| base.join("files")),
        };
        let choice = match cli.profile.take() {
            None if cli.action == Action::Setup => Some(choose_profile(home)?),
            other => other,
        };
        let profile = match choice {
            Some(Profile::Custom(path)) => {
                let s = path.to_str().context("database path must be UTF-8")?;
                let prefix = s
                    .strip_suffix("_chat.db")
                    .or_else(|| s.strip_suffix("_agent.db"))
                    .unwrap_or(s);
                ensure!(!prefix.is_empty(), "a database prefix is required");
                Profile::Custom(model::expand_path(prefix, home, &env::current_dir()?))
            }
            Some(profile) => profile,
            None => saved.map_or(Profile::Separate, |s| s.profile),
        };
        Ok(Self {
            profile,
            port,
            files,
        })
    }

    fn save(&self, path: &Path) -> Result<()> {
        let mut tmp = tempfile::NamedTempFile::new_in(path.parent().unwrap())?;
        serde_json::to_writer_pretty(&mut tmp, self)?;
        tmp.persist(path)?;
        eprintln!(
            "Saved {}. Start the chat with cechsmejd-tui.",
            path.display()
        );
        Ok(())
    }
}

fn profile_prefix(profile: &Profile, home: &Path, base: &Path) -> Option<PathBuf> {
    match profile {
        Profile::Separate => Some(base.join("profile/simplex")),
        Profile::Existing => Some(home.join(".simplex/simplex_v1")),
        Profile::Custom(prefix) => Some(prefix.clone()),
        Profile::Attach => None,
    }
}

fn private_dir(path: &Path) -> Result<()> {
    fs::create_dir_all(path).with_context(|| format!("cannot create {}", path.display()))?;
    let meta = fs::symlink_metadata(path)?;
    // Never chmod an arbitrary existing directory supplied via --files or SX_TUI_HOME.
    ensure!(
        meta.is_dir()
            && meta.mode() & 0o077 == 0
            && meta.uid() == fs::metadata("/proc/self")?.uid(),
        "{} must be a private directory you own (mode 0700, not a symlink)",
        path.display()
    );
    Ok(())
}

fn probe_rename(tmp: &Path, files: &Path) -> Result<()> {
    // A real rename catches mount and Btrfs subvolume boundaries even on the same device.
    let probe = tempfile::NamedTempFile::new_in(tmp)?;
    let target = tempfile::NamedTempFile::new_in(files)?;
    fs::rename(probe.path(), target.path()).with_context(|| format!(
        "cannot rename from {} to {}; keep temp and downloads on the same filesystem and subvolume (SX_TUI_HOME)",
        tmp.display(), files.display()))?;
    Ok(())
}

fn database_files(prefix: &Path) -> [PathBuf; 2] {
    ["_chat.db", "_agent.db"].map(|suffix| {
        let mut name = prefix.as_os_str().to_owned();
        name.push(suffix);
        PathBuf::from(name)
    })
}

fn require_pair(db: &[PathBuf; 2], allow_new: bool) -> Result<()> {
    if allow_new && !db[0].try_exists()? && !db[1].try_exists()? {
        return Ok(());
    }
    for path in db {
        ensure!(
            path.is_file(),
            "missing database {}; check the prefix or run cechsmejd-tui setup",
            path.display()
        );
    }
    Ok(())
}

/// Compare device/inode pairs rather than spellings: a symlink can name the same DB.
fn database_owner(db: &[PathBuf; 2]) -> Result<Option<PathBuf>> {
    let mut ids = Vec::new();
    for file in db {
        if file.try_exists()? {
            let meta = file.metadata()?;
            ids.push((meta.dev(), meta.ino()));
        }
    }
    if ids.is_empty() {
        return Ok(None);
    }
    for process in fs::read_dir("/proc")?.flatten() {
        if process
            .file_name()
            .to_string_lossy()
            .parse::<u32>()
            .is_err()
        {
            continue;
        }
        let Ok(fds) = fs::read_dir(process.path().join("fd")) else {
            continue;
        };
        for fd in fds.flatten() {
            if let Ok(meta) = fs::metadata(fd.path()) {
                if ids.contains(&(meta.dev(), meta.ino())) {
                    return Ok(Some(process.path()));
                }
            }
        }
    }
    Ok(None)
}

fn owns_socket(process: &Path, inode: u64) -> Result<bool> {
    let target = PathBuf::from(format!("socket:[{inode}]"));
    Ok(fs::read_dir(process.join("fd"))?
        .flatten()
        .any(|fd| fs::read_link(fd.path()).is_ok_and(|p| p == target)))
}

fn command() -> Result<Command> {
    let path = env::split_paths(&env::var_os("PATH").unwrap_or_default())
        .map(|dir| dir.join("simplex-chat"))
        .find(|path| {
            path.metadata()
                .is_ok_and(|m| m.is_file() && m.mode() & 0o111 != 0)
        })
        .context(
            "simplex-chat not found in PATH; install the official SimpleX Chat CLI or use --demo",
        )?;
    let mut cmd = Command::new(path);
    cmd.env_remove("SX_TUI_SMP").env_remove("SX_TUI_XFTP");
    Ok(cmd)
}

/// `None` means a non-TUI command completed. An attached session never owns a child.
pub fn launch(cli: &mut Cli, home: &Path) -> Result<Option<Session>> {
    let base = match setting("SX_TUI_HOME") {
        Some(dir) => std::path::absolute(dir)?,
        None => home.join(".local/share/cechsmejd-tui"),
    };
    let config = base.join("launcher.json");
    let mut settings = Settings::resolve(cli, home, &base, &config)?;
    if cli.demo {
        return Ok(Some(Session::new(settings)));
    }
    let port = settings.port;
    let setup = matches!(cli.action, Action::Setup | Action::Init);
    if setup {
        private_dir(&base)?;
    }
    private_dir(&settings.files)?;
    settings.files = settings.files.canonicalize()?;
    let socket = api::listening_socket(port)?;
    let Some(prefix) = profile_prefix(&settings.profile, home, &base) else {
        match cli.action {
            Action::Setup => settings.save(&config)?,
            Action::Chat => return Ok(Some(Session::new(settings))),
            Action::Check => {
                ensure!(socket.is_some(), "no backend listening on 127.0.0.1:{port}");
                println!(
                    "OK: connect only, port {port}, files {}",
                    settings.files.display()
                );
            }
            _ => bail!(
                "connect-only mode cannot launch a backend; specify --profile separate or existing"
            ),
        }
        return Ok(None);
    };
    let separate = settings.profile == Profile::Separate;
    let db = database_files(&prefix);
    let init = setup && separate;
    require_pair(&db, init || (separate && cli.action == Action::Check))?;
    if let Some(owner) = database_owner(&db)? {
        if cli.action == Action::Chat {
            if let Some(inode) = socket {
                if owns_socket(&owner, inode)? {
                    return Ok(Some(Session::new(settings)));
                }
            }
        }
        bail!(
            "database {} is already open by {}; close the other client first",
            prefix.display(),
            owner.display()
        );
    }
    ensure!(socket.is_none(), "port {port} is already in use; choose another --port or explicitly connect with --no-start");
    let mut cmd = command()?;
    private_dir(&base)?;
    if separate {
        private_dir(&base.join("profile"))?;
    } else {
        eprintln!(
            "Using existing SimpleX profile {}. Back it up before migration.",
            prefix.display()
        );
    }
    let tmp = base.join("tmp");
    private_dir(&tmp)?;
    probe_rename(&tmp, &settings.files)?;
    cmd.arg("-d")
        .arg(&prefix)
        .arg("--temp-folder")
        .arg(&tmp)
        .arg("--files-folder")
        .arg(&settings.files);
    // Serialize competing starts before SimpleX has opened its database files.
    let lock = File::open(prefix.parent().context("missing database directory")?)?;
    lock.try_lock()
        .context("another launcher is using this profile directory")?;
    if init {
        initialize(&mut cmd)?;
        require_pair(&db, false)?;
    }
    if setup {
        settings.save(&config)?;
        return Ok(None);
    }
    if cli.action == Action::Check {
        println!(
            "OK: profile {}, files {}, temp {}, port {port}",
            prefix.display(),
            settings.files.display(),
            tmp.display()
        );
        return Ok(None);
    }
    cmd.arg("-p").arg(port.to_string());
    if cli.action == Action::Backend {
        eprintln!(
            "Local API on 127.0.0.1:{port} (unauthenticated; never forward it). Ctrl+C stops it.\n\
            Connect with cechsmejd-tui --no-start --port {port} --files {:?}",
            settings.files
        );
        return Err(cmd.exec()).context("cannot start simplex-chat");
    }
    let mut session = Session::new(settings);
    session.start(cmd)?;
    Ok(Some(session))
}

fn initialize(cmd: &mut Command) -> Result<()> {
    for (var, flag) in [("SX_TUI_SMP", "-s"), ("SX_TUI_XFTP", "--xftp-server")] {
        if let Some(uri) = setting(var) {
            cmd.arg(flag).arg(uri);
        }
    }
    eprintln!(
        "Starting the official CLI. Choose a display name if prompted.
Configure your servers, for example:
  /smp test smp://FINGERPRINT:PASSWORD@smp.example.org:5223
  /smp smp://FINGERPRINT:PASSWORD@smp.example.org:5223
  /xftp test xftp://FINGERPRINT:PASSWORD@xftp.example.org:443
  /xftp xftp://FINGERPRINT:PASSWORD@xftp.example.org:443
Type /quit to finish. Use /presets off in the TUI to disable preset servers."
    );
    let status = cmd.status().context("cannot run simplex-chat")?;
    ensure!(status.success(), "simplex-chat init failed ({status})");
    Ok(())
}

pub struct Session {
    pub port: u16,
    pub files: PathBuf,
    child: Option<Child>,
    stopping: Arc<AtomicBool>,
}

impl Session {
    fn new(settings: Settings) -> Self {
        Self {
            port: settings.port,
            files: settings.files,
            child: None,
            stopping: Arc::default(),
        }
    }

    fn start(&mut self, mut cmd: Command) -> Result<()> {
        for signal in [libc::SIGHUP, libc::SIGINT, libc::SIGTERM] {
            signal_hook::flag::register(signal, self.stopping.clone())?;
        }
        let child = cmd
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
            .context("cannot start simplex-chat")?;
        let process = PathBuf::from(format!("/proc/{}", child.id()));
        self.child = Some(child);
        let start = Instant::now();
        while self.running()? {
            if let Some(inode) = api::listening_socket(self.port)? {
                ensure!(
                    owns_socket(&process, inode)?,
                    "another process took port {}",
                    self.port
                );
                return Ok(());
            }
            ensure!(start.elapsed() < Duration::from_secs(20), "simplex-chat did not start; run cechsmejd-tui backend in a terminal to see any prompts");
            thread::sleep(Duration::from_millis(100));
        }
        bail!("backend startup interrupted")
    }

    pub fn running(&mut self) -> Result<bool> {
        if let Some(child) = &mut self.child {
            if let Some(status) = child.try_wait()? {
                self.child = None;
                bail!("simplex-chat exited ({status}); run cechsmejd-tui backend in a terminal to see any errors or migration prompts");
            }
        }
        Ok(!self.stopping.load(Ordering::Relaxed))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let Some(child) = &mut self.child else { return };
        if !matches!(child.try_wait(), Ok(None)) {
            return;
        }
        // SAFETY: this is our own unreaped child; its PID cannot have been reused.
        unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGINT) };
        let start = Instant::now();
        while start.elapsed() < Duration::from_secs(5) {
            if !matches!(child.try_wait(), Ok(None)) {
                return;
            }
            thread::sleep(Duration::from_millis(50));
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{net::TcpListener, os::unix::fs::symlink};

    #[test]
    fn only_a_new_separate_profile_may_start_without_a_database_pair() {
        let home = tempfile::tempdir().unwrap();
        let base = home.path().join("tui");
        let prefix = profile_prefix(&Profile::Existing, home.path(), &base).unwrap();
        let files = database_files(&prefix);
        assert!(require_pair(&files, false).is_err());
        assert!(!home.path().join(".simplex").exists());
        fs::create_dir(home.path().join(".simplex")).unwrap();
        fs::write(home.path().join(".simplex/simplex_v1_chat.db"), b"chat").unwrap();
        assert!(require_pair(&files, true).is_err());
        fs::write(home.path().join(".simplex/simplex_v1_agent.db"), b"agent").unwrap();
        require_pair(&files, false).unwrap();
        let separate = profile_prefix(&Profile::Separate, home.path(), &base).unwrap();
        let fresh = database_files(&separate);
        require_pair(&fresh, true).unwrap();
        assert!(require_pair(&fresh, false).is_err());
    }

    #[test]
    fn saved_custom_profile_survives_one_time_overrides() {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path();
        let config = home.join("launcher.json");
        let mut cli = crate::parse_args(
            [
                "setup",
                "--database",
                "~/old chat/bob_chat.db",
                "--port",
                "5310",
            ]
            .map(String::from),
        )
        .unwrap();
        Settings::resolve(&mut cli, home, home, &config)
            .unwrap()
            .save(&config)
            .unwrap();
        let mut override_cli =
            crate::parse_args(["--no-start", "--port", "5311"].map(String::from)).unwrap();
        let once = Settings::resolve(&mut override_cli, home, home, &config).unwrap();
        assert_eq!(once.profile, Profile::Attach);
        assert_eq!(once.port, 5311);
        let mut cli = Cli {
            port: Some(5310),
            ..Cli::default()
        };
        let saved = Settings::resolve(&mut cli, home, home, &config).unwrap();
        assert_eq!(saved.profile, Profile::Custom(home.join("old chat/bob")));
    }

    #[test]
    fn detects_open_database_by_alias_and_matches_listener_owner() {
        let dir = tempfile::tempdir().unwrap();
        let db = database_files(&dir.path().join("bob"));
        let original = dir.path().join("original");
        let held = File::create(&original).unwrap();
        symlink(original, &db[1]).unwrap();
        let owner = database_owner(&db).unwrap().unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let inode = api::listening_socket(listener.local_addr().unwrap().port())
            .unwrap()
            .unwrap();
        assert!(owns_socket(&owner, inode).unwrap());
        drop(held);
        assert!(database_owner(&db).unwrap().is_none());
    }
}
