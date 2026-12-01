# ČechŠmejd TUI — 0.1.0 experimental

A small Linux Rust terminal frontend for the official SimpleX Chat CLI. It does not implement SimpleX cryptography or talk directly to SMP/XFTP. It communicates with the local SimpleX core via the documented WebSocket API. No VPS changes, no passwords embedded in source, no external relay settings changed by this frontend.

**Status:** source prototype, not a production client. The authoring environment lacked `cargo`, `rustc`, the SimpleX binary and access to crates.io. The Rust code has not been compiled, and the real SimpleX integration has not been exercised. The Bash launcher passed a shell syntax check and a smoke test with a mock backend; it created the expected directories with mode 700 and passed the expected arguments. The included Rust unit tests are intended to be run locally. API commands were checked against the official stable API docs on 2026-12-01; installed CLI versions may differ.

## Build and try the offline demo

On your Linux PC (not the VPS), install Rust if needed (`rustup` or your distro's Rust package), make sure Kitty and `kitten` are installed, then:

```sh
cargo build --release
cargo test
./target/release/cechsmejd-tui --demo
```

In demo mode no network is opened and no chat database is read. Type a message and press Enter. Press Ctrl+F to browse files (demo does not upload); F2 for activity; try `/demo-image /absolute/path/to/photo.jpg` to open a separate Kitty preview. The bundled `demo.png` can be used via `/demo-image demo.png` when launching from the project directory (or use an absolute path). Ctrl+Q exits. The viewer may need Kitty installed in PATH; on non-Kitty terminals you can still use the text interface.

## Test with your own servers (isolated profile recommended)

1. In a regular terminal in the project directory, initialize a separate **test** SimpleX profile:

   ```sh
   ./backend.sh init
   ```

   Create a display name as prompted. Enter your own server settings *inside SimpleX*, using real addresses and passwords in place of the placeholders:

   ```text
   /smp smp://FINGERPRINT=:PASSWORD@smp.cechsmejd.cz:5223
   /xftp xftp://FINGERPRINT=:PASSWORD@xftp.cechsmejd.cz:8443
   ```

   The `=` is part of the actual fingerprint; do not append it if your fingerprint already ends in it. Test and save both servers before creating a contact. Use `/connect` and exchange an invitation with a friend's test profile, or make the contact from this TUI later. Verify `/smp`, `/xftp`, and `/info @contact` in the official CLI privately. Existing contacts on other profiles do not move automatically. Quit with `/quit`.

2. Start the official backend in one terminal:

   ```sh
   ./backend.sh run
   ```

   This uses the isolated database prefix `~/.local/share/cechsmejd-tui/profile/simplex` and the local API port 5225. It is not your VPS port 5223. The upstream API is unauthenticated and should bind to loopback only. Verify in another terminal with `ss -ltnp | grep 5225`; if you see `0.0.0.0` or `[::]`, stop immediately. Do not expose it on a network or forward the port. Any local process able to connect may read/send as your profile. Use on a trusted single-user machine only; keep backend running only while using this TUI. Do not use a privileged account.

3. In another Kitty terminal, run the frontend:

   ```sh
   ./target/release/cechsmejd-tui --auto-images
   ```

   Without `--auto-images` the default is manual receive/preview. F7 toggles automatic receipt of new images (max 20 MB) and automatic preview on completion. You can close the preview window and it will reopen when a new eligible image arrives. The frontend keeps only one preview window. F4 previews the most recent completed local image in the current conversation. Ctrl+Q exits the frontend; stop the backend afterward with Ctrl+C in its terminal.

## Features and keys

| Key or command | Action |
|---|---|
| Up / Down | Switch between contacts and groups |
| Type text, Enter | Send to selected conversation |
| PageUp / PageDown | Scroll through recent history (latest 100 items) |
| Ctrl+F | File browser, starting at HOME |
| Picker Up/Down / Enter | Navigate / open directory or send selected file |
| Picker Backspace / Esc | Parent directory / cancel |
| `/file ~/Pictures/photo.jpg` | Upload original file (paths with spaces supported, no shell quotes needed) |
| Tab | Complete path after `/file ` (common prefix if ambiguous) |
| `/receive 3` | Accept file ID 3; downloads as plaintext locally |
| `/cancel 3` | Cancel a transfer |
| F2 | Activity / invitations panel |
| F4 | Preview most recent completed image in current chat |
| F5 | Refresh conversations and current history |
| F6 | Copy last generated invitation using `wl-copy` (Wayland) |
| F7 | Toggle auto-images |
| `/connect` or `/connect LINK` | Generate/accept contact invitation |
| `/group NAME`, `/add GROUP CONTACT`, `/join GROUP` | Pass common group commands to official backend |
| `/help` | Quick command reference |
| Ctrl+U / Esc | Clear input |
| Ctrl+Q | Exit |

Attachments are sent as original files via SimpleX, not compressed thumbnails. The preview is a separate Kitty window rendering the downloaded bytes via `kitten icat`; it is not inline in the message stream. For received files, only completed, unencrypted-at-rest paths under the managed `files/` directory can be previewed. No arbitrary remote filenames are executed as shell commands. The viewer reacts to structured file-completion events instead of polling for file size stability. Existing files from the official client stored elsewhere are not previewed. The frontend won't automatically approve unknown external file relays. Auto-download only handles live incoming image invitations, so files arriving before the frontend connects may require `/receive ID`. Extension checking is not a guarantee of valid image data; image decoders can have bugs, so use auto-preview only with trusted contacts. You can disable it at any time.

### Why file transfers should avoid the previous error

Both the backend temporary directory and the destination directory are siblings:

```text
~/.local/share/cechsmejd-tui/
  profile/     # separate test database
  files/       # completed attachments (plaintext local files)
  tmp/         # intermediate transfers
```

`backend.sh` sets `--temp-folder` and `--files-folder`, restricts directory permissions, and checks their device numbers. No copying from `/tmp` to `/home` is required. Separate Btrfs subvolume/mount boundaries can still cause rename errors; ordinary sibling directories should avoid that. The frontend does not implement its own XFTP protocol or repair failures in the backend itself. Files are not automatically deleted, and the size cap is per image, not total disk usage. Be aware of disk usage and local file privacy.

## Existing profile (after testing)

When the test profile works, quit the TUI and stop the backend, then quit the official CLI. Back up your normal `~/.simplex/` directory with the backend stopped, preferably to encrypted storage. Then run:

```sh
./backend.sh run existing
```

and start the TUI as before. This uses the official binary's default database, not the test database. If you have a custom database prefix, adapt the script. Don't run two SimpleX processes against the same database or copy an active identity onto multiple devices. The TUI doesn't edit SQLite files directly. Normal chat operations still update the existing database; older attachment paths may not be usable from the new managed folder. Test with a separate profile first.

## Design and limitations

- `src/api.rs`: local WebSocket transport, correlation IDs, JSON command builders; legacy chat-list fallback.
- `src/model.rs`: typed subset of documented chat/attachment fields, control-character filtering, path handling and completion.
- `src/main.rs`: Ratatui interface, requests, history refresh, input, file browser and download handling.
- `src/preview.rs`: private IPC directory and one independent Kitty preview process.
- `backend.sh`: safe local paths and official backend startup.

No background automatic reconnect, pagination beyond last 100 messages, rich image thumbnails in sent messages, full message editing/deletion/replies/reactions, multi-profile switching, notifications, calls, polished invitation management, or encrypted local file preview in this version. Basic direct and ordinary group chats only; pending requests/scoped groups are not listed. Group admin commands and automatic file handling need real-device testing. The UI does not mark messages read. Backend errors are intentionally summarized to avoid showing private keys and server passwords. If a command fails, use the official CLI to diagnose. The interface treats pasted input as text until Enter is pressed; if pasted text starts with a supported slash command it is interpreted as a command on Enter.

The TUI connects only to `127.0.0.1`. You can override the port and attachment folder together:

```sh
SX_TUI_PORT=5230 ./backend.sh run
./target/release/cechsmejd-tui --port 5230 --auto-images
```

If overriding `SX_TUI_HOME`, set `--files` to the corresponding absolute `files/` path. These assignments work in Bash; recent Fish versions support inline environment assignments too.

## Upstream references

Original project code written for this prototype; not copied from iamb or other TUIs. Uses third-party crates via Cargo. SimpleX is a separate official process under its own license.

- https://github.com/simplex-chat/simplex-chat/blob/stable/bots/README.md — local WebSocket protocol and security
- https://github.com/simplex-chat/simplex-chat/blob/stable/bots/api/COMMANDS.md — API command syntax
- https://github.com/simplex-chat/simplex-chat/blob/stable/bots/api/EVENTS.md — file and message events
- https://github.com/simplex-chat/simplex-chat/blob/stable/bots/api/TYPES.md — JSON fields
- https://github.com/simplex-chat/simplex-chat/blob/stable/src/Simplex/Chat/Options.hs — launch flags
- https://ratatui.rs/ — TUI library
- https://sw.kovidgoyal.net/kitty/kittens/icat/ — image display
