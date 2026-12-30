# Changelog

Notable changes to MagicPic. Releases are cut as described in [`docs/releasing.md`](docs/releasing.md).

## Unreleased

## 0.25.0 - 2026-12-30

- MyPaint brushes. A new MyPaint group in the Brushes panel holds 16 of them (watercolour, oil,
  acrylic, chalk, charcoal, pastel, smudge and more): they pick colour up from the canvas, vary it
  from dab to dab, and react to pressure, tilt and speed. Import Brushes… and File › Open take any
  other `.myb` file, and `brush.presets.importMyb` does the same for a connected agent.
- A click in the Type options bar, or below a variable font's sliders in the Character panel, is no
  longer lost when the scan of the installed fonts finishes between its press and its release.
- A brush stroke drawn through the control channel (`ui.pointer`) shows up to its last point while
  the button is held, even when the brush is slow. The committed stroke was always complete.

### Updating and re-registering

From testing an update on Windows 10 with the Microsoft Store build of Claude Desktop.

- `mcp register --restart` (and `unregister --restart`) waits until **every** Claude Desktop
  process has quit, not just one of its Electron helpers. It reads the process list natively
  (no PowerShell). A list that can't be read counts as "still running". It checks again 3 s
  later before writing. After opening Claude again, it logs `reopened` only when a new main
  process started after the write, and otherwise `wrote, but could not confirm a restart`.
  Before, one failed or empty probe was enough to write while Claude Desktop still ran.
- The helper waits 60 minutes by default (`--wait-minutes N`; `--timeout` in seconds still
  works). When it gives up, or is ended, the registration stays pending
  (`~/.magicpic/register-pending.json`). `mcp status` and `doctor` report it with the command
  that fixes it.
- `mcp register --restart` returns at once, also when its output is captured
  (`... | Out-String`). On Windows, Rust starts processes with handle inheritance on, so the
  helper inherited the caller's output pipe and kept it open. The helper, and the app that
  `launch` and `--start-app-if-needed` start, are now started through the shell
  (`Start-Process`) and hold none of the caller's handles.
- `mcp status` and `doctor` report a registration that runs another `magicpic-cli` than this
  install (with both versions), and a `magicpic-app` entry without `--start-app-if-needed`
  (`mcp register --no-start-app` is remembered, so a deliberate choice is not flagged). `doctor`
  also lists the MagicPic MCP server processes running now (`runningServers`) and says when any
  was started from another binary.
- `magicpic-cli install --from <dir>` and `install.ps1` replace the programs while they run. They
  ask a running app to quit, and refuse, changing nothing, while it has unsaved changes. They copy
  both programs in beside the old ones, rename one still in use (`magicpic-cli.exe`, which agent
  clients keep running) to `<name>.old-<time>.exe`, and delete old copies on a later run.
  `magicpic-cli quit-app` asks the app to quit on its own.
- `setup` lists what an older guide left behind under `legacy` (`~/.cargo/bin/magicpic-cli`,
  `start-magicpic.ps1`). `setup --migrate` re-points registrations to this install and then
  removes what nothing uses any more. `doctor` reports leftovers.
- The setup commands print ASCII only: menu paths use `>`, and JSON escapes non-ASCII characters
  (`\u203a`). Windows PowerShell 5.1 no longer shows `?` in their messages and paths.
- `install.sh` and `install.ps1` say when no release is published (HTTP 404) and point to the
  source build. `docs/releasing.md` says how to cut the first release.
- The `--restart` helper shows a desktop notification when it has restarted Claude Desktop with
  the new servers, when it could not confirm the restart, and when it gives up or fails (a Windows
  toast, a macOS notification, `notify-send` elsewhere). `MAGICPIC_NO_NOTIFY=1` turns them off.

### Updating with one command

- `magicpic-cli update [--version vX]` updates an install from a release. It downloads this
  machine's archive and `SHA256SUMS` and refuses an archive whose checksum does not match. It then
  swaps both programs while they run, as `install --from` does, and refuses with nothing changed
  while the app has unsaved documents. `config.json`, the photo folder and the token are kept.
  Every client that had the servers is registered again (Claude Desktop with `--restart`), the new
  `doctor` runs, and one JSON summary has `from`, `to`, `changes` (the CHANGELOG entries between),
  `registered`, `doctor` and `next`. `--from <dir>` installs from a folder of release files,
  `--force` reinstalls, `--no-register` skips the registrations.
- `doctor` reports `updateAvailable` (the newer release's tag, or null). It looks at most once a
  day (`~/.magicpic/update-check.json`). `--no-update-check`, `MAGICPIC_NO_UPDATE_CHECK=1` or
  `"updateCheck": false` in `config.json` turn it off.
- The release archives include `CHANGELOG.md`. `docs/releasing.md` lists the maintainer's steps to
  cut and publish `v0.24.0`.
- `install.ps1` makes no method call and sets no property, so it also runs where a system lockdown
  policy refuses even `.Trim()` on a string. Its progress goes into its JSON (`install.notes`, with
  `install.languageMode`), not to `[Console]::Error`. `MAGICPIC_INSTALL_FROM` installs from a
  folder under `irm | iex`.
- Tests: on Windows, `install.ps1` (with `-From`, through `Invoke-Expression`, and with a tampered
  archive), the launcher and the documented `Start-Process` snippet run in Windows PowerShell 5.1
  in Constrained Language Mode. On a CI runner that is a real system lockdown policy. On every OS,
  a lint refuses method calls, property setters, `New-Object` and `[Console]` in `install.ps1` and
  in the PowerShell snippets of the agent docs.
- `agent-setup.md` step 3 tells an agent running inside Claude Desktop what to say before it quits
  ("Quit Claude Desktop from the tray icon now …"), and to check with `doctor` afterwards.

### Creative workflow

From the fantasy edits: round 2 needed a starfield faded toward the ground, a glow on each star,
tapered four-point stars and bokeh only in the lower half, about 70 raw steps per photo.

- `filter.render.starfield` and `filter.render.bokeh` take `falloff: {"from": [x, y], "to": [x,
  y]}`: a linear fade in pixels, full at `from` and gone at `to` and beyond ("stars fade out above
  the rooftop" is one parameter, not a gradient painted in Multiply).
- `filter.render.starfield` takes `glow` (0..1) and `glowColor`: a soft coloured halo on every
  star, in place of a duplicated, blurred and colourised glow layer.
- `filter.render.starfield` takes `avoidBright` (0..1): it dims and then leaves out stars where the
  picture below is bright, so a starfield over a bright overcast sky is not lost in the white.
  The same seed places the same stars with or without these three, and the result has `drawn`.
- A Color Lookup look `fantasyPastel`: blue shadows, violet midtones, pink highlights, with reds
  and yellows leaning toward magenta.
- `docs/recipes/fantasy.md`: the whole look with these commands, as one `actions_play` call over
  several photos with per-photo star positions. A test plays it as written.

### Bridge mode fixes

From re-testing on 28 Nov 2026 with the app open (`magicpic-app`).

- `filter.render.starfield`, `starburst` and `bokeh` run whatever layer is active (adjustment,
  fill, group, type, smart object). With an adjustment layer active, the app added the Layers
  panel's mask `target` to every filter, and these three refused it. They draw on a new layer of
  their own, so neither the app nor the engine adds a Channels or mask target to them any more,
  and a `target` a caller passes is ignored, on every path (`command_run`, `command_batch`,
  `actions_play`, headless, the menu).
- `filter.render.lensFlare` takes `halo: false`: without the big thin ring around the core. With
  `ghosts: false` too, only the core and its streaks are drawn; the core's glow and rays end
  within 1.2 x brightness flare units (1/800 of the image width) of the centre.
- `document` accepts `0`, `"0"`, `{"index": 0}` and `{"id": n}` on every tool that takes it (a
  bare number was refused with *data did not match any variant of untagged enum DocRef*), and a
  bad value gets an error that lists these forms.
- `doc_close` works in bridge mode. `discard: true` closes without saving and without a prompt;
  without it, a document with unsaved changes stays open and the error is
  `{"error": "unsaved changes", "document", "hint": "pass discard:true or doc_save first"}`. It
  honours `document` in headless mode too, and returns the compact session there as well.
- A call that runs into a modal dialog gets the dialog's `id`, `kind`, `title`, `choices` and how
  to answer it in its error (and as `dialog` in the control reply), so no `ui_inspect` is needed.
- `doc_inspect` names a Color Lookup layer's table: `lut` (for example `"dreamy"`, or `"none"`),
  or `fileName` for a loaded file.
- Starfield, Starburst and Bokeh are in the app under Filter > Render, with dialogs. Starburst
  without `points` draws one star in the middle of the selection or canvas, takes `rays` as
  `"4"` too, and `rayLength: 0` means the default (8 x the star's size).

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
