# TODO

Proposed milestones, not release commitments. Fix correctness and safety issues first.
Build message selection and history navigation before adding actions on messages.

## Design constraints

- Keep the keyboard-first Rust/Ratatui frontend and the offline demo with realistic JSON.
- Leave messaging protocols, encryption, server credentials and database access to the
  official `simplex-chat` backend. Keep the unauthenticated API local to loopback.
- Keep the separate profile by default, support self-hosted servers and warn about presets.
- Keep automatic downloads and in-process image decoding opt-in. Never execute received files.
- Keep dependencies small and update the user and code guides as behavior changes.

## 0.2.1 — Correctness and safety

- [ ] **Resync after reconnect.** Confirm the active profile before showing its name.
      Refresh servers, chats and the selected chat's history even if its ID hasn't changed.
      Messages received while disconnected should appear without F5.
- [ ] **Isolate profiles.** If the backend comes back with a different profile, clear the
      previous profile's chats, history, draft, log, invitation, previews and transfer state
      before displaying new data. Chat and file IDs can overlap between profiles.
- [ ] **Make failed downloads retryable.** Track requests through completion, failure,
      cancellation, timeout and disconnect. Reconcile `accepted` with backend state so
      `/receive` works again after failure without duplicating an active transfer. Don't
      leave a failed download labelled "queued" or "downloading".
- [ ] **Restrict `/open` by transfer direction.** Allow the original absolute path only
      for our own uploads. Received files must pass `Attachment::complete_path`; test
      absolute paths outside the files folder and symlinks that lead outside it.
- [ ] **Guard `dev/lab.sh clean`.** Mark directories created by the lab. Validate the
      resolved `LAB` path and marker before stopping processes or deleting anything.
      Refuse unsafe paths, including `/`, the home directory and unrelated directories.
- [ ] **Investigate failed transfer leftovers.** `simplex-chat` can leave decrypted data
      in `~/.local/share/cechsmejd-tui/tmp/` after a failure. Check whether `simplexmq`
      expires it and how to identify resumable transfers. Only then consider removing
      abandoned `*_rcv.xftp` and `*_snd.xftp` folders at backend startup.
      Seven days is a possible minimum age, not proof that a folder is safe to remove.

## 0.3 — Internal structure and configuration

### Split `src/app.rs` incrementally

- [ ] Keep shared state and coordination in `app/mod.rs`. Move connection management,
      pending requests and resynchronization to `app/connection.rs`.
- [ ] Move backend response and event handling to `app/events.rs` and transfer lifecycle
      and preview decisions to `app/transfers.rs`.
- [ ] Separate slash commands (`app/commands.rs`) from keyboard and picker handling
      (`app/keys.rs`). Keep command help in sync with supported commands and aliases.

### Event loop and types

- [ ] Move blocking WebSocket work to a dedicated backend worker using standard Rust
      threads and channels. Keep `api.rs` as the transport boundary and the UI thread
      as the owner of application state. Keep input responsive during reconnects.
- [ ] Redraw when input, resize, backend events, timers or image results change the view,
      not every 50 ms while idle. Preserve command timeouts, retries and periodic refreshes.
- [ ] Parse transfer statuses into a `TransferStatus` enum at the API boundary. Preserve
      unknown tags so a newer backend doesn't break parsing.
- [ ] Introduce distinct chat references, message IDs and file IDs so they can't be
      accidentally interchanged. Keep wire formats such as `@7` and `#2` at the boundary.

### Persistent settings

- [ ] Load `~/.config/cechsmejd-tui/config.toml` in `src/config.rs`. Explicit CLI options
      override TOML, which overrides built-in defaults. Keep working without a config file.
- [ ] Support backend port and files folder, theme, timestamps, sidebar width, key bindings,
      history page size and notifications. Keep credentials and key material out of TOML.
- [ ] Configure inline previews, external viewer and separate automatic download rules
      and size limits for images and other files. Leave automatic downloads off by default.

## 0.4 — Message selection and history

- [ ] Select messages by stable ID, independently of the visible row and input cursor.
- [ ] Keep the viewport anchored while scrolling, resizing, receiving messages or loading
      older items. Follow new messages only when already at the bottom.
- [ ] Page back beyond the latest 200 messages. Merge older pages and live events without
      duplicates or loss of delivery and transfer updates.
- [ ] Adapt `ui::messages` to render the visible history without rebuilding the entire
      conversation on each frame. Account for wrapped text and variable-height attachments.

## 0.5 — Message actions

- [ ] Reply to a selected message and display the quotation.
- [ ] Edit sent messages and show the updated text and edited indicator.
- [ ] Delete messages with explicit confirmation and a clear deletion scope.
- [ ] Add, remove and display reactions.

## 0.6 — Search, notifications and images

- [ ] Search chat history and jump to a matching message.
- [ ] Add opt-in desktop notifications with control over message previews.
- [ ] Send images with thumbnails so official clients treat them as images, not plain files.
- [ ] Draw images inside chat history using the new viewport, with a fallback for
      terminals without graphics support.

## Installation and releases

Use Cargo directly for development and release builds. No Makefile needed.
Users installing a binary release should not need Rust, Cargo or Make.

- [ ] Package a Linux x86_64 archive with `cechsmejd-tui`, `install.sh`
      and the README. Document the minimum supported Linux runtime. Add ARM64 later.
- [ ] Install the single executable under `~/.local/bin` without root. Support
      upgrades and removal without deleting profiles or downloads.
- [x] Include the launcher in `cargo install`, detect missing `simplex-chat` and keep
      `--demo` usable without it. The official backend is still a separate dependency.
- [x] Offer first-run profile setup and start the backend automatically for single-terminal
      use. Stop only a backend the TUI started, never one the user runs separately.
- [ ] On version tags, run tests in GitHub Actions, build with `cargo build --release --locked`
      and publish archives and SHA-256 checksums to GitHub Releases. Releases stay private
      while the repository is private.
- [ ] Test installation, startup, upgrades and removal on a clean system without build tools.
- [ ] Package the prebuilt binary for Arch/CachyOS first, then Debian/Ubuntu and Fedora.

## Integration and manual testing

Automate these scenarios with the isolated Alice/Bob profiles and local SMP/XFTP servers
in `dev/lab.sh`. Use one WebSocket client per backend at a time: clients share an event queue.

- [ ] Alice sends a message and Bob receives it. Bob replies and Alice receives the reply.
- [ ] Alice sends a file. Bob downloads it and verifies the contents byte for byte.
- [ ] Bob disconnects while Alice sends messages. After reconnecting, Bob sees them
      in the same open chat without a manual refresh.
- [ ] A download fails. Bob retries it successfully without restarting the TUI.
- [ ] Manually exercise group chat inside the TUI, not just through the backend API.
- [ ] Test `cechsmejd-tui --profile existing` on a personal profile only after backing it up and closing
      every other client using it.
- [ ] Check the picture pane visually in Kitty, foot, WezTerm and Konsole, including
      resizing and fallback to a separate viewer where needed.

## Other open work and research

- [ ] Show disk usage for downloads in `files/` and offer user-controlled cleanup.
- [ ] Report the cross-device bug upstream: the backend renames from its temp folder
      into the files folder without a copy fallback ("Invalid cross-device link") and
      can leave decrypted files world-readable in `/tmp`.
- [ ] Study the projects from the brief (license, maintenance, what they do well):
      saschadaemgen/simplex-tui, floscodes/simplex-tui, a1akris/simploxide, ulyssa/iamb.
      Nothing has been borrowed from them so far.
- [x] Inline image pane with `ratatui-image` 9.0.0 (`--inline-images`).
