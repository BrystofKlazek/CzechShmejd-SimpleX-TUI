# TODO

Ideas and open items, roughly by priority. Not commitments.

## Files and disk usage
- [ ] **Clean old temp leftovers.** `simplex-chat` deletes its working folders (`*_rcv.xftp`,
      `*_snd.xftp`) in `tmp/` after successful transfers, but leaves them (with decrypted
      plaintext) after failed ones. Nothing else cleans `~/.local/share/cechsmejd-tui/tmp/`
      (it is not `/tmp`). Idea: at start, `backend.sh` deletes such folders older than 7 days.
      Not everything: interrupted downloads can resume after a restart from these files.
      Check first whether `simplexmq` already expires them itself.
- [ ] Downloads in `files/` are never removed. Show disk usage and/or offer cleanup.
- [ ] Separate auto-download rules for images and other files (part of TOML config).
- [ ] Send images as real images with a thumbnail, not as plain file attachments.
- [ ] Handle downloads stuck in "downloading"/"queued" after a backend-side failure.

## Upstream (SimpleX)
- [ ] Report the cross-device bug: the backend renames from its temp folder into the files
      folder without a copy fallback ("Invalid cross-device link"), and leaves the decrypted
      file in the temp folder (world-readable in `/tmp`).

## Research
- [ ] Study the projects from the brief (license, maintenance, what they do well):
      saschadaemgen/simplex-tui, floscodes/simplex-tui, a1akris/simploxide, ulyssa/iamb.
      Nothing has been borrowed from them so far.
- [ ] Inline image pane with `ratatui-image` 9.0.0 (works with our ratatui 0.29; disable the
      default `chafa-dyn` feature so decoding stays in Rust). Upgrade to ratatui 0.30 only if needed.

## Docs
- [ ] README says inline images need ratatui 0.30; wrong, `ratatui-image` 9.0.0 supports 0.29.

## Everyday usability (Phase 5 of the brief)
- [ ] TOML config (port, files folder, auto-download rules, keys)
- [ ] Replies, editing, deletion, reactions, search, notifications
- [ ] Loading older history beyond the last 200 messages
- [ ] Test `./backend.sh run existing` (with a backup) and group chat inside the TUI
