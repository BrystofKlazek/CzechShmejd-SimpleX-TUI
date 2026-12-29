# ČechŠmejd TUI

A keyboard-driven terminal client for [SimpleX Chat](https://simplex.chat), written in Rust.

It is only a frontend. The official `simplex-chat` backend does everything security-relevant:
encryption, keys, the SMP/XFTP protocols, connections, contacts, groups, the database and
file transfer. This program talks to that backend over its local WebSocket API. It never
implements cryptography and never touches the SimpleX database files directly.

```text
cechsmejd-tui  ──(WebSocket, 127.0.0.1 only)──  simplex-chat -p 5225  ──(SMP/XFTP)──  your servers
```

**Status: 0.2, early but usable.** Tested against SimpleX Chat **v7.1.5** on Linux
(Arch/CachyOS, Kitty). The "What is tested" section below lists what has been checked live.

## Requirements

- Linux, Rust (`cargo`), and the official `simplex-chat` CLI in `PATH`
- For image previews, one of: a terminal with Kitty or sixel graphics (`--inline-images`),
  Kitty itself, or any image viewer you choose with `--image-viewer`. Everything else works
  in any terminal.
- Optional: `wl-copy` (copying invitation links), Docker (local test network)

## Setup

```sh
cargo install --path . --locked
cechsmejd-tui --demo                       # offline demo, no backend needed
```

Cargo installs one executable, normally in `~/.cargo/bin`. Put that directory on `PATH`.
Install the official `simplex-chat` CLI separately for live chat.

### 1. Choose a profile

```sh
cechsmejd-tui setup
```

Choose your **existing SimpleX CLI profile**, a separate profile (default), a custom
database prefix or connect-only mode. Back up existing profiles and quit other clients
before using them. Selecting a database does not import it, copy it or create a new identity.
If you already used the separate profile with the old launcher, you can skip setup.

The separate option (`cechsmejd-tui init` for short) opens the official CLI on
`~/.local/share/cechsmejd-tui/profile/simplex`, leaving `~/.simplex` alone. Choose a
display name if asked, then add your servers. The fingerprint and password come from your
server setup; the launcher never saves them in its settings:

```text
/smp test smp://FINGERPRINT:PASSWORD@smp.example.org:5223
/smp smp://FINGERPRINT:PASSWORD@smp.example.org:5223
/xftp test xftp://FINGERPRINT:PASSWORD@xftp.example.org:443
/xftp xftp://FINGERPRINT:PASSWORD@xftp.example.org:443
/quit
```

### 2. Start the chat

```sh
cechsmejd-tui
```

The TUI starts `simplex-chat` and stops it when you quit. If the process holding the
selected database already owns the local API port, the TUI connects without taking over
its lifetime. It refuses to start a second backend on an open database or use an unrelated
listener. For a manually managed backend, including one that needs interactive prompts:

```sh
cechsmejd-tui backend            # terminal 1; Ctrl+C stops the backend
cechsmejd-tui --no-start         # terminal 2; connect only
```

`cechsmejd-tui check` runs the startup checks without starting SimpleX. For a saved
connect-only configuration it checks for a local listener instead.

### 3. Disable the preset public servers

New SimpleX profiles have the preset SimpleX Chat servers enabled. While they are
enabled, the TUI shows a red warning bar. Type `/presets off` once to use only your own
servers. `/servers` re-checks the configuration at any time.

### 4. Connect with friends

`/connect` creates a one-time invitation link (F6 copies it). Your friend types
`/connect LINK` in their client.

## Using it

| Key / command | Action |
|---|---|
| Up/Down, Ctrl+P/N | switch chat |
| Enter | send message |
| PgUp / PgDn | scroll history |
| Left/Right, Home/End, Ctrl+W, Ctrl+U | edit input |
| Ctrl+F | file picker: Enter sends or opens dir, Backspace goes up, `.` dotfiles, `~` home |
| `/file PATH` + Tab | send a file; `~`, relative paths, spaces and Unicode work; Tab completes and lists candidates |
| `/receive ID` | download a file (IDs are shown as `[file 3]`) |
| `/cancel ID` | cancel a transfer |
| `/open ID` | preview an image, or show and copy the path of another file (never executes it) |
| F7 or `/auto on\|off` | automatic download + preview of images up to 20 MB (`--auto-limit MB`) |
| F4 | preview the latest downloaded image in this chat |
| `/connect`, `/connect LINK`, `/accept @NAME` | invitations and contact requests |
| `/group NAME`, `/add #G @C`, `/join #G`, `/members #G`, `/leave #G` | groups (official CLI syntax) |
| `/presets off`, `/servers` | server safety, see above |
| F2 | activity log (errors, links, transfers) |
| F1 or `/help` | help |
| Ctrl+Q | quit |

Messages show local time and a delivery mark: `…` queued, `✓` sent to server, `✓✓`
received, `✗` failed. Contacts that are not connected yet (for example the preset
"Ask SimpleX Team" contact) are greyed out, and the TUI refuses to send to them. Sending
would start a connection through whatever servers that contact's link names.

Options: `--inline-images` shows images in a pane inside the TUI, beside the chat (above it
on a narrow terminal); Esc closes the pane. It is used only if the terminal itself reports
Kitty or sixel graphics when asked at start. Otherwise previews open in a separate window,
as without the option. The two options can be combined: the pane where it works, your
viewer where it doesn't.
`--image-viewer CMD` shows images with your own viewer instead of a Kitty window,
for example `--image-viewer imv` or `--image-viewer 'feh --scale-down'`. The image path is
added as the last argument and the program is started directly, without a shell, so the
command is split at spaces and quoting inside it is not supported.
`--port PORT` and `--files DIR` apply to both the TUI and a backend it starts. In
connect-only mode they must match the external backend. Use a private downloads directory
you own (0700). `setup` and `init` remember the profile choice, port and files directory
in `launcher.json` under `SX_TUI_HOME` (default `~/.local/share/cechsmejd-tui`). Other
commands override those choices for one run only. `--port` takes precedence over
`SX_TUI_PORT`, then the saved port, then 5225.

For the initial interactive CLI session only, `SX_TUI_SMP` and `SX_TUI_XFTP` optionally
supply your own server URIs. These may contain passwords visible in process arguments;
do not use them on a shared machine.

## Files

**Why downloads failed in the official CLI.** The backend decrypts downloads in its temp
folder (default `/tmp`) and then *renames* them into the files folder. On most modern
systems `/tmp` is tmpfs and `/home` is another filesystem or Btrfs subvolume, so rename
fails with `Invalid cross-device link`. This was reproduced on the development machine;
it is a limitation of the official backend. The Rust launcher avoids it: temp and files
folders live side by side in `~/.local/share/cechsmejd-tui/` by default, and before
starting it performs a real rename test between the configured folders. If the
test fails, it refuses to start and explains why. If the error ever appears anyway, the
TUI recognises it and shows a hint.

- Downloads are stored **unencrypted** in `~/.local/share/cechsmejd-tui/files` (mode 0700,
  files 0600). The backend picks collision-free names (`photo_1.png`); nothing is overwritten.
- Automatic downloads only happen for images, below the size limit, when auto mode is on,
  and in response to real backend events. Completion is detected by the backend's
  `rcvFileComplete` event, never by watching file sizes.
- Previews open in one separate, reusable Kitty window (`kitten icat`), or in the program
  given with `--image-viewer` (one window at a time: the next image replaces it, and it is
  closed when the TUI quits). Image decoding of files from other people is an attack
  surface, so auto preview is off by default. Turn it on only for contacts you trust.
- With `--inline-images` the TUI decodes images **itself** (Rust decoders for PNG, JPEG,
  WebP, GIF and BMP), instead of leaving that to another program. That is why the pane is
  opt-in. Decoding runs in a worker thread with limits (16384 pixels per side, 512 MiB of
  memory); a decoder that crashes is reported in the pane and the TUI keeps running.
  Animated GIFs show their first frame.
- Nothing received is ever executed. The only program a received file is handed to is the
  image viewer, and only for files with an image extension. Use a real image viewer for
  `--image-viewer`, not a generic opener such as `xdg-open`, which picks a program by itself.
- Image previews only read files inside the managed files folder (path traversal check).

## Security notes

- The WebSocket API has **no authentication**. Any local process that can connect can read
  and send as your profile. The backend binds to 127.0.0.1 only (verified), and the TUI
  refuses to connect if the port is listening on any other address. Never forward the port.
- All WebSocket clients of one backend share one event stream. Run only one client
  (one TUI) per backend, or messages will appear to go missing.
- The launcher checks `/proc` for other processes using the database before startup,
  refuses root, and uses `umask 077`.
- Backend errors are reduced to type and message text, and server passwords are stripped
  before anything is displayed. Raw backend JSON is never shown or logged, because it
  can contain keys, passwords and file descriptions.
- Message text and file names are stripped of terminal control characters.
- **Known backend issue:** when a download fails in the rename step, the decrypted file is
  left in the backend's temp folder. With the built-in launcher that folder is private (0700). The
  official CLI's default `/tmp` leaves such files readable by other local users
  (`/tmp/*_rcv.xftp/xftp.decrypted`).

### Using your existing profile

```sh
cechsmejd-tui setup --profile existing        # remember ~/.simplex/simplex_v1
cechsmejd-tui setup --database ~/backup/bob   # instead use bob_chat.db and bob_agent.db
cechsmejd-tui --profile separate              # one run with the isolated profile
```

Both database files must exist. `--database` also accepts the path to either file.
Use the same `--files DIR` as before to find earlier relative-path downloads. Only use
profiles compatible with your installed SimpleX CLI. The official backend can migrate
databases. Back up **both files** first; if a migration needs approval, use
`cechsmejd-tui backend` to review the prompt. The launcher never approves it for you.

## How the code is organised

| File | Role |
|---|---|
| `src/api.rs` | WebSocket transport, loopback check, documented command strings. The only code that talks to the backend. |
| `src/model.rs` | Typed views of backend JSON (chats, items, files), text sanitising, error summaries, paths |
| `src/app.rs` | State and logic: backend events, commands, file handling, reconnect |
| `src/ui.rs` | Drawing (ratatui), no state changes |
| `src/input.rs` | Line editor and file picker |
| `src/preview.rs` | The image preview window (Kitty, or your own viewer) |
| `src/inline.rs` | The picture pane inside the TUI and its decoding thread |
| `src/demo.rs` | Offline demo data, built from the same JSON shapes as the real backend sends |
| `src/backend.rs` | Profile setup, safety checks and startup/shutdown of the official backend |
| `dev/lab.sh` | Local test network for development |

Flow: `main` loops every 50 ms: `app.tick()` reads backend messages, then `ui::draw`, then
key handling. Every backend message that carries chat items (new messages, delivery
statuses, file progress) updates the in-memory history. Commands are matched to responses
by correlation id.

## Development

```sh
cargo test && cargo clippy --all-targets
dev/lab.sh up && dev/lab.sh connect     # local SMP+XFTP in Docker, profiles alice/bob
cargo run -- --no-start --port 5301 --files ~/.cache/cechsmejd-lab/alice/files
cargo run -- --no-start --port 5302 --files ~/.cache/cechsmejd-lab/bob/files   # second terminal
dev/lab.sh clean
```

The lab never contacts real or public servers. Its profiles are started with `-s`, so
preset servers are not used even in that session.

## What is tested

Live, against SimpleX Chat v7.1.5 with two profiles on local password-protected SMP/XFTP
servers (official Docker images):

- **Connecting:** creating and accepting invitations; the backend binding to 127.0.0.1 only;
  the TUI refusing exposed ports (unit test); reconnecting after a backend restart.
- **Messaging:** chat list with contacts, groups and unread counts; history with local
  time; Czech text; sending text and seeing delivery reach `✓✓`; groups (create, invite,
  join and messages, using the same official commands the TUI passes through, sent directly
  to the API) appearing in the sidebar with unread counts. Group chatting inside the TUI has
  not been exercised beyond the demo.
- **Files:** uploading by relative path with Tab completion through names containing spaces
  and Czech characters; upload progress and completion; manual and automatic downloads; the
  cross-device failure (reproduced) and its workaround using adjacent temp and files folders.
- **Server safety:** the preset-server warning and `/presets off`.
- **Demo:** the demo, narrow terminals (sidebar hides below 50 columns) and resizing.

The Kitty preview viewer was started inside Kitty, where it emitted the image and re-rendered
when the window was resized. Nobody has yet confirmed visually that previews look right.
`--image-viewer` is covered by unit tests with stand-in programs (the path arrives as one
argument, the old window is replaced and closed); it has not been tried with a real viewer.

The picture pane is covered by unit tests (fitting, resizing, broken and oversized files,
layout) and was run in a simulated terminal that answers the capability query like Kitty,
like a sixel terminal, like a terminal without graphics, and not at all. The first two
produced real Kitty and sixel image data; the other two fell back to the viewer. The same
holds with a misleading `TERM_PROGRAM` inherited from another terminal: the terminal's own
answer chooses the protocol. Nobody has yet looked at the pane in a real terminal.

## Not done yet / known limitations

- The picture pane shows one image at a time; images are not drawn inside the chat history.
- Terminals that support only iTerm2's image protocol and do not report sixel get the
  separate window, not the pane.
- With `--inline-images`, a terminal that never answers the capability query delays the
  start by 2 seconds and loses the first key press (a limitation of `ratatui-image`).
- Sent images arrive as file attachments, not as inline images, in official apps. Sending
  them as images needs a thumbnail.
- No replies, editing, deletion, reactions, search, notifications or TOML config yet.
- Only the last 200 messages per chat are loaded.
- A download that failed in the backend can stay in "downloading" or "queued" state
  forever (the backend does not report it on the item). Use `/cancel ID`.
- Events that happen while the TUI is not connected are not replayed. The TUI reloads chats
  and history on connect, but files offered during that time must be fetched with `/receive`.
- Linux only (uses `/proc` for safety checks).

## References

- SimpleX bot/API docs: [README](https://github.com/simplex-chat/simplex-chat/blob/stable/bots/README.md),
  [COMMANDS](https://github.com/simplex-chat/simplex-chat/blob/stable/bots/api/COMMANDS.md),
  [EVENTS](https://github.com/simplex-chat/simplex-chat/blob/stable/bots/api/EVENTS.md),
  [TYPES](https://github.com/simplex-chat/simplex-chat/blob/stable/bots/api/TYPES.md)
- [ratatui](https://ratatui.rs/), [kitten icat](https://sw.kovidgoyal.net/kitty/kittens/icat/)

Original code; not derived from other SimpleX TUIs. No license has been chosen yet.
