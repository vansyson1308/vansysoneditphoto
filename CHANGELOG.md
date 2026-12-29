# Changelog

Notable changes to MagicPic. Releases are cut as described in [`docs/releasing.md`](docs/releasing.md).

## Unreleased

- MyPaint brushes. A new MyPaint group in the Brushes panel holds 16 of them (watercolour, oil,
  acrylic, chalk, charcoal, pastel, smudge and more): they pick colour up from the canvas, vary it
  from dab to dab, and react to pressure, tilt and speed. Import Brushes… and File › Open take any
  other `.myb` file, and `brush.presets.importMyb` does the same for a connected agent.
- A click in the Type options bar, or below a variable font's sliders in the Character panel, is no
  longer lost when the scan of the installed fonts finishes between its press and its release.
- A brush stroke drawn through the control channel (`ui.pointer`) shows up to its last point while
  the button is held, even when the brush is slow. The committed stroke was always complete.

## 0.24.1 - 2026-12-23

- MCP: `doc_save` and `doc_export` no longer replace a file that this session did not write, in
  both modes: with one folder for reading and writing, the default, an export under a photograph's
  own name destroyed the original. `overwrite: true` replaces it when the person asked for that.
  A file the session wrote, and a document's own layered file, are saved over as before.
  `app.save` takes `overwrite: false` for the same check; `control_call` sends it.

## 0.24.0 - 2026-12-22

Faster installs and easier driving by AI agents, from an agent's report of setting MagicPic up
on a Windows 10 laptop and editing four photos with it.

### Photographs from one sentence

- `photo.*`: 18 commands with which a connected agent develops a photograph as a careful
  photographer would. A brief in the person's words (`photo.begin`), what was seen and what must be
  protected (`photo.annotate`), measurements (`photo.measure`), readings side by side
  (`photo.explore`, `photo.frames`), named operations rehearsed on a copy (`photo.plan`), real
  layers in one undo step (`photo.apply`), measured reasons to look again (`photo.review`), changes
  to only the named operation (`photo.revise`), and a check of the exported file (`photo.check`).
  The record stays in the `.pcraft`. No scores, no ranking, no model, no network.
- Masks as expressions of places, tones, colours and recorded elements (`photo.mask`).
- MCP: `photos_sheet` and `photos_select` for choosing among many files; `metadata` on `doc_save`
  and `doc_export` to leave out the place or all camera data; prompts and resources for the
  workflow; the server instructions name it.
- `docs/photographic-intelligence.md`, a user guide in Vietnamese
  (`docs/vi/chinh-anh-bang-loi-noi.md`) and a method for evaluating results with people
  (`docs/photographic-intelligence-evaluation.md`).

### Installing

- Prebuilt archives: the `agent-binaries` workflow builds `magicpic` and `magicpic-cli` for
  windows-x86_64, macos-aarch64, macos-x86_64 and linux-x86_64 on version tags, with a
  `SHA256SUMS` file, tests installing from them on Windows, macOS and Linux, and attaches them
  with `install.sh` and `install.ps1` to the release (a draft when the tag has none). The
  binaries are not code-signed yet.
- `install.sh` / `install.ps1`: download the latest (or a given) release, refuse an archive whose
  checksum does not match, install both programs into `~/.magicpic/bin`, run `magicpic-cli setup`
  and print its JSON. `install.ps1` runs in Windows PowerShell 5.1 in Constrained Language Mode.
- `magicpic-cli setup`: creates the photo folder, `~/.magicpic/config.json`, the launcher and,
  with `--desktop-shortcut`, a desktop shortcut; prints every absolute path as JSON.
  `magicpic-cli launch` starts the app with its control channel, detached, and waits for it.
- `magicpic-cli mcp register | unregister | status --client claude-desktop|claude-code|codex`:
  merges only the `magicpic` and `magicpic-app` entries into the client's own config, after a
  backup, as UTF-8 without a byte order mark. Claude Desktop is refused while it runs unless
  `--restart`, which waits for it to quit, writes, and opens it again (the Store build through its
  app id). `status` checks that every registered path still exists.
- `magicpic-cli doctor`: a JSON health report (versions, the control port and token file, each
  MCP server's `initialize` + `tools/list`, the photo folder, registered clients) with a fix for
  every problem. It never prints the token.
- `docs/agent-setup.md` is now the quick path (release, `setup`, `mcp register`, `doctor`) with
  the expected output of every step; building from source moved to `docs/agent-setup-source.md`
  (shallow clone, one build for both programs, copied out of `target/`), and problems to
  `docs/agent-troubleshooting.md`.

### MCP

- The stdio reader drops a leading UTF-8 byte order mark (Windows PowerShell 5.1 pipes one).
- Bridge mode (`magicpic-app`) reads the token file on its first call and again after the app
  restarts, so it may start before the app; until then calls say "MagicPic app is not running"
  and how to start it. `--start-app-if-needed` starts it.
- `document` (a tab index or `{"id": n}`) on `command_run`, `command_batch`, `doc_inspect`,
  `doc_save`, `doc_export`, the previews and `doc_histogram`; in the app its tab comes to the
  front first. `doc_select` works in bridge mode; `doc_open` returns `index` and `id`.
- `command_run` adds a second text block naming the document it left active and its revision;
  batch replies carry `document`, `index` and `revision`.
- Bridge `doc_save` / `doc_export` take `quality` (1–100), `tiffLayers` and `pcraftFullComposite`
  for that save only (`app.save` `exportQuality`); preferences are not changed.
- `render_preview` / `doc_render_preview` take `layer` and `solo`: one layer alone, or with the
  layers below, without changing its visibility, blend mode or history (`seeing.view`).
- `doc_histogram` (engine `document.histogram`): full-resolution 256-bin histograms with min,
  max, mean, standard deviation, median and p50/p90/p99/p99.9, of the composite, a layer or a
  region.
- `session_list` is compact unless `verbose: true`; `command_list` takes `brief`, `offset` and
  `limit`.
- `files_list` returns the ordinary Windows spelling in `absolutePath` (`extendedPath` keeps the
  `\\?\` form when it differs).
- `actions_play`: a saved Action or inline steps applied to several documents in one call, with
  per-document overrides; each document is one transaction by default.
- The server instructions cover document targeting, `layer.select`, `edit.undo`, histograms and
  solo views.

### Filters and looks

- `filter.render.starfield`, `filter.render.starburst` (rays that narrow and fade instead of a
  hard plus sign) and `filter.render.bokeh`: seeded, on a new Screen layer by default, one undo
  step.
- `filter.render.lensFlare` takes `ghosts: false` for the core alone, without the reflection rings
  across the frame.
- Color Lookup has a `dreamy` look: violet shadows, pink highlights, lifted blacks.
