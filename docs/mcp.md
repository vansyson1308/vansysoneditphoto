# MCP conventions

## Install and register

The agent setup ([`agent-setup.md`](agent-setup.md)) installs a release into `~/.magicpic/bin` and
registers both servers with one command per client, without editing any file by hand:

```sh
magicpic-cli setup                                   # photo folder, launcher, ~/.magicpic/config.json
magicpic-cli mcp register --client claude-code       # or codex, or claude-desktop --restart
magicpic-cli mcp status                              # what is registered, and whether its paths exist
magicpic-cli doctor                                  # JSON health report; never prints the token
magicpic-cli update                                  # the newest release, re-registered, then doctor
```

`mcp register` merges only the `magicpic` and `magicpic-app` entries into the client's own file
(`~/.claude.json` at user scope, `~/.codex/config.toml`, or Claude Desktop's
`claude_desktop_config.json`), backs the file up as `<name>.magicpic-backup-<UTC time>`, keeps
every other entry and setting (JSON key order may change; Codex's TOML keeps its comments and
layout), and writes UTF-8 without a byte order mark. A file that is not valid JSON/TOML is left
unchanged and reported. `--config <file>` edits another file. `mcp unregister` removes the two
entries. The paths come from `setup`'s `config.json`; `--photos` and `--port` override them, and
`--no-start-app` leaves `--start-app-if-needed` off the bridge entry.

To install the CLI by hand from a checkout instead:

From the repository root, with the [source-build prerequisites](development.md#prerequisites)
installed, install the CLI independently of the build directory:

```sh
cargo install --path apps/magicpic-cli --locked
# POSIX shells, for Cargo's default install location:
export PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
magicpic-cli --help
magicpic-cli mcp --help
```

Cargo installs a binary, not a symlink into `target/`, so it survives `cargo clean`.
Re-run the install command after updating the checkout.
By default the executable goes in `$CARGO_HOME/bin` (`~/.cargo/bin` when unset), or
`%USERPROFILE%\.cargo\bin` on Windows. If you set `--root`, `CARGO_INSTALL_ROOT`, or
Cargo's `install.root`, use that installation root's `bin` directory instead. Add it
to the `PATH` inherited by the MCP client, not just an interactive shell, and restart
the client after changing its environment.

Register the installed command explicitly (replace `/work/project` with an existing folder):

```sh
claude mcp add magicpic -- magicpic-cli mcp --automation-read-root /work/project --automation-write-root /work/project
```

Other MCP clients can use this bare-name configuration:

```json
{"mcpServers":{"magicpic":{"command":"magicpic-cli","args":["mcp","--automation-read-root","/work/project","--automation-write-root","/work/project"]}}}
```

Linux `.deb` and `.rpm` packages already install `/usr/bin/magicpic-cli`; those users
can skip the source install. Other release locations are listed in the
[installed-release guide](../book/src/automation/mcp.md#from-an-installed-release).
Installing the CLI does not start or register an MCP server automatically.

If a client reports `ENOENT` or "Executable not found in $PATH", verify the install with
`command -v magicpic-cli` (PowerShell: `Get-Command magicpic-cli`) in the client's
environment. If that environment cannot be changed, set JSON `command` to the absolute
installed binary path, not a literal `~` or `$HOME` expression. Avoid symlinks into
`target/release`: cleaning the build directory breaks them. A source build alone does
not put the CLI on `PATH`.

## Start a session

MagicPic follows the same conventions as FilmCraft #28. Start a headless session:

```sh
magicpic-cli mcp \
  --automation-read-root /work/project \
  --automation-read-root /library/reference \
  --automation-write-root /work/project
```

Repeat `--automation-read-root` to grant ordered read directories in headless `mcp`, `serve`,
or desktop `magicpic --control`. Both `--flag <dir>` and `--flag=<dir>` work and can be mixed;
duplicate read roots are allowed. Relative file requests search the roots in launch order.
Headless reads select the first existing regular file; only a missing file tries the next root.
Directory, permission, path-escape and decoding errors stop headless requests instead of falling back.
Desktop `app.open`, including bridged `doc_open`, also supports native directory `.pcraft`
documents through the selected read capability. An earlier root's ZIP file wins over a later
root's directory; loading errors in a selected directory are terminal. Directory opens have
no implicit save target, even through the write root's capability, and need explicit layered
Save As beneath the write root.
All configured roots must be valid existing directories; an empty, missing or invalid root
fails startup rather than being dropped.

There is still only one `--automation-write-root`. Repeating it is a usage error (exit 2),
even with an identical value or mixed flag syntax. Writes are relative to that root, with no
fallback to any read root. Read and write authority are independent; a write root does not grant
reads, and omitting either kind of root denies that direction of filesystem access.
Absolute request paths must be beneath a corresponding granted root and are opened through
its directory capability, without ambient filesystem resolution of the requested path.

A document opened through a read root that does not share the write root's held directory
capability has no implicit save target. The same configured root shares that capability;
canonical filesystem identity is not inferred. Use an explicit `doc_save {path:"copy.pcraft"}`
(or another supported layered format) beneath the write root to establish one. Aliases and nested roots conservatively also
require explicit Save As; a flat export does not establish a save target. Existing restrictions
on pathless saves still apply. These grants do not enable ambient asset reads or headless
directory-bundle access; desktop directory `.pcraft` reads remain scoped to the granted capabilities.

Bridge mode uses `--bridge` and `--control-token-file` as described in
[development.md](development.md). Configure all roots on the desktop process; passing root flags
to `magicpic-cli mcp --bridge` is a usage error because the bridge cannot grant them.
UI tools require a running desktop app. The token file is read on the first call, not at startup,
and read again when the app refuses the token it held (the app restarted), so the server may start
before the app. Until the app runs, calls fail with "MagicPic app is not running on …" and nothing
is sent. `--start-app-if-needed` makes the bridge start the app with the settings
`magicpic-cli setup` recorded (`~/.magicpic/config.json`) when nothing listens, then connect. The desktop environment variable
`MAGICPIC_AUTOMATION_READ_ROOT` supplies one fallback directory only when no explicit read-root
flags are present; explicit flags replace it, preserving CLI order. Similarly, one explicit
write-root flag overrides `MAGICPIC_AUTOMATION_WRITE_ROOT`. These variables do not grant
headless CLI file access.

A client has the full rights of the roots it is given: it can read any file below the read
root, and `doc_save`, `doc_export` and the export tools can create files anywhere below the
write root. A folder in the path that is not there yet is created, with its missing ancestors,
through the write root's own directory handle: saving to `results/photo.jpg` makes `results`
inside the write root, since an agent has no tool that makes a folder. That never reaches outside
the root (`..`, absolute paths elsewhere and links leading out are refused before anything is
made), and a path component that exists but is not a folder (`notes.txt/out.png`) is an error.
A save that fails after its folder was made (an encoder error, a full disk) leaves that empty folder.
Bridge mode behaves the same: the desktop app writes through the same `AuthorizedWorkspace`.
`doc_save` and `doc_export` replace an existing file only when its extension is an
image or document format MagicPic writes (PNG, JPEG, TIFF, PSD, PSB, .pcraft, OpenRaster,
PDF, …) or its bytes are an image; anything else (`src/main.rs`, `.env`) is refused and left
untouched. Even then a file that this session did not write is refused, since the folder may hold
the only copy of a photograph: `overwrite: true` replaces it, and is for when the person asked for
that very file to be replaced. A file the session wrote, and a document's own PSD, PSB, `.pcraft`
or OpenRaster file in its own format, are saved over without it. The multi-file exports (layers, data sets) never replace a file. An agent reads
text from documents (layer names, metadata) that may try to steer it, so prefer a dedicated
output folder as the write root over a whole project.

Use absolute root paths in MCP client configurations, since a relative root is resolved from
the client's launch directory. In bridge mode, configure roots on the **desktop app**; root
flags on `magicpic-cli mcp --bridge` are rejected. Explicit `--control-token` and
`--control-token-file` flags require `--bridge` (or `MAGICPIC_CONTROL_PORT`) and are mutually
exclusive. Bridge credentials can also come from `MAGICPIC_CONTROL_TOKEN` or `MAGICPIC_CONTROL_TOKEN_FILE`.

MCP and `serve` launch options (all but `--help`/`-h`) take one non-empty value each and cannot
be repeated. Missing values, stray positional arguments and options for the wrong mode are
usage errors (exit 2), reported on stderr before the server starts; stdout stays available for
protocol messages. For `serve`, explicit credential flags require `--port` (or
`MAGICPIC_CONTROL_PORT`); stdio needs no control token.

## Tools and resources

- **Which document.** `command_run`, `command_batch`, `doc_inspect`, `render_preview`,
  `doc_render_preview`, `doc_histogram`, `doc_save`, `doc_export` and `doc_close` take
  `document`, in any of these forms: a tab index (`1`), the same as a numeric string (`"1"`, as
  some clients send numbers), `{"index": 1}`, or a document id (`{"id": 12}`), both from
  `session_list` or `doc_open`. Anything else is refused with an error that lists these forms.
  The id stays the same while the document is open; an index moves when tabs close.
  In bridge mode the tab comes to the front first, as Window › <document> does (`doc_select`
  does only that), and it stays active. `document` cannot be combined with `wait: false`.
  `doc_open` returns `index` and `id` in both modes.
- `session_list`: `{active, documents: [{index, id, name, path, width, height, dirty,
  revision}]}`. `verbose: true` returns the full state (bridge mode: `ui.inspect`, about 10k
  tokens; headless: the engine session with colours and history options).
- `command_list`: discover engine ids, parameter docs and current enabled state; accepts
  `filter` and `enabled_only`. Returns a bare JSON array of
  `{id, label, menu, shortcut, params, enabled, disabledReason, needsDocument}` objects (see
  [Command list replies](control-protocol.md#command-list-replies)). `brief: true` keeps
  `{id, label, enabled}` only; `offset` and `limit` page the rows and wrap them as
  `{total, offset, next, commands}` (`next` is the next page's offset, or null).
- `command_run`: `id`, optional `params` and `wait`. Command parameters remain engine-defined.
  The first text block is the command's result as before; a second text block names the
  document the command left active: `{document: id, index, name, revision, dirty}`.
- `command_batch`: ordered `steps`, optional `stop_on_error` (default true); stops at the first
  error unless false. Not an atomic transaction: earlier successful steps stay applied, with
  no rollback. Existing per-step results and reply budgets are preserved.
  With `atomic: true` it is a transaction (see [Guarded and atomic edits](#guarded-and-atomic-edits)).
  The reply's `document`, `index` and `revision` describe the document the batch left active.
- `actions_play`: one recipe on several documents in one call. `action` (a saved Action's name)
  or `steps` (as in `command_batch`), `documents` (1 to 64 references), and `overrides`
  `[{document, step, params}]` that replace top-level params of one step for one document (a
  star's position, a fade line). With `atomic` (default true) each document is one transaction:
  a failing step rolls that document back and the others still run (`stop_on_error` stops).
  Returns `{completed, failed, atomic, documents: [{document, index, name, revision, ok,
  result|error}]}`.
- Recipes: [`docs/recipes/fantasy.md`](recipes/fantasy.md) is a whole look (grade, starfield
  with falloff and glow, tapered stars, bokeh) as one `actions_play` call over several photos,
  with per-photo overrides.
- `doc_histogram`: read-only counts at full resolution of the composite, of one `layer` (alone,
  or with the layers below when `solo` is false) and/or a `region`: per channel (`luminosity`,
  `red`, `green`, `blue`, `alpha`; `channel` picks one) 256 `bins` on the 0–255 levels scale,
  `count`, `min`, `max`, `mean`, `stdDev`, `median` and `percentiles` `p50`, `p90`, `p99`,
  `p99.9`. Transparent pixels are left out of the colour channels. The engine command is
  `document.histogram`.
- `doc_inspect`: layer tree, history and selection; an empty session returns `document:null`.
  An adjustment layer reports `adjustment: {kind, params}`; a Color Lookup layer's params name
  its table: `lut` (a built-in look's id such as `"dreamy"`, or `"none"`), or `fileName` for a
  loaded `.cube` / `.3dl` / `.look`.
  Every layer (including groups and nested children) reports raster-only `hasMask`,
  `hasVectorMask` for vector mask presence, and `vectorMaskEnabled` (`true`/`false` when
  present, `null` when absent). A disabled vector mask still has `hasVectorMask:true`.
- `render_preview`: bounded image content; `index` and `max_side` (default 1024, maximum 2048).
  `view` shows the document as it is (`normal`) or through an observation view that changes
  nothing and is never part of the document or an export (`luminance`, `masses`, `shapes`,
  `lines`, `color`; `strength` and `levels` tune them); `region {x, y, width, height}` renders
  one rectangle at its own size (reduced only if larger than `max_side`); `format: "jpeg"`
  (with `quality`) is far smaller than PNG. `layer` (an id from `doc_inspect`) renders that layer
  alone on transparency (`solo`, the default; it is shown even when hidden, and unclipped) or
  with every layer below it (`solo: false`), without changing its visibility, its blend mode or
  the history.
  A call with any of these is the engine's `seeing.view` in both modes, with a JSON note
  beside the image (`view`, `analysisOnly`, size, `region`, the document's `id`, name, size
  and `revision`). See [Seeing](seeing.md).
- `files_list`: headless only. The files and folders directly inside a read root, or inside
  `dir` below one, newest first: `{dir, entries: [{path, absolutePath, kind, bytes,
  modifiedUnix, root}], truncated}`; `limit` (default 50, maximum 500). Hidden entries, links
  and names a read request may not use are left out. `path` is relative; when two roots hold
  the same relative path it opens the first root's file, and `absolutePath` names exactly
  the listed one. It is how a client finds the picture a person just saved into the folder.
  On Windows `absolutePath` is the ordinary `C:\…` spelling; `extendedPath` adds the `\\?\…`
  form only when it differs.
- `photos_sheet` (headless, read-only): up to 24 pictures of a folder (`dir`), a list (`paths`) or an earlier `selection`
  on one numbered image, without opening them. The note gives each a stable `id` (from the
  file's bytes), its size and measurements, and `belongTogether` groups bursts and near
  duplicates. `offset` (the last reply's `nextOffset`) pages.
- `photos_select` (headless): writes a choice (`pick`, `maybe`, `no`, `favorite`) with a reason per
  picture to a new JSON file. It never overwrites, moves, rates or deletes a photograph.
- `doc_save` / `doc_export` take `metadata`: `all` (default), `noLocation` or `none`, for a copy
  that does not say where it was taken. Such a copy needs a new name: it never replaces a file.
  A layered copy is refused while placed originals (smart objects) in it keep camera data of their
  own. Headless; in bridge mode run `photo.cleanMetadata` in a duplicate (`image.duplicate`), save
  that under a new name and close it.
- The `photo.*` commands (through `command_run`) are the workflow for improving a photograph.
  Those that make a picture (`photo.view`, `photo.explore`, `photo.frames`, `photo.series`) return
  it as image content with a JSON note. `expect_revision` and `expect_document` apply to
  `photo.apply`, `photo.revise` and `photo.cleanMetadata`. In bridge mode only pictures from the
  `photo.*` commands count as having looked, not `render_preview`. They can't run inside a transaction: `photo.apply` is one
  already. See [Working on a photograph](photographic-intelligence.md).
- Prompts: `develop_photo`, `choose_photos`, `review_photo`. Resources: this session's, and
  `magicpic://photo/{workflow,principles,decisions,masks,genres,phrases}`.
- `doc_save` / `doc_export` in bridge mode forward this save's options to the app's `app.save`:
  `quality` (1–100, JPEG and lossy WebP), the TIFF, Targa, DDS, Maximize Compatibility and
  `pcraftFullComposite` answers, and `document`. They apply to that save only; preferences are
  not changed. `format` must agree with the path's extension (the app picks the format from
  it). `dpxBits` and `pdfSpotPlates` stay headless-only and are refused before anything is sent.
- `doc_close`: closes a document (the active one, or `index` / `document`) in either mode, and
  never opens or leaves a dialog. `discard: true` closes it without saving. In bridge mode,
  without `discard`, a document with unsaved changes stays open and the call fails with
  `{"error": "unsaved changes", "document": {index, id, name}, "hint": "pass discard:true or
  doc_save first"}`; headless mode discards by default. Returns `{closed: {index, id, name},
  active, documents}`, the compact session.
- **A modal in the way.** In bridge mode a call that runs into a modal dialog (an unsaved-changes
  prompt, a filter dialog someone left open) fails with the dialog in its error: its `id`,
  `kind`, `title`, the `choices` it takes and how to answer it, for example `control_call
  ui.dialog.confirm {"dialog": "discard", "choice": "dontSave"}` or `ui.dialog.cancel`. The
  control reply also carries it as `dialog`. No `ui_inspect` is needed first.
- `ui_inspect` and `ui_screenshot`: live app state/window in bridge mode.

Existing document/session/job/UI tools remain listed, including the documented
`doc_render_preview` spelling. There are no hidden legacy aliases. Every tool has a title
and all four annotation hints. Reads (`command_list`, `doc_inspect`, `session_list`, the
previews, `ui_inspect`, `ui_screenshot`, `jobs_list`) are read-only and idempotent. `doc_new`,
`doc_open`, `doc_place`, `doc_select` and the scoped exports (`doc_export_layers`,
`doc_export_data_sets`, which refuse to overwrite) are not destructive; `doc_select` is also
idempotent. Generic command/control tools conservatively advertise writes; file saves replace an
existing image or document only as described under `overwrite` above. Hints do not grant permission.

After a failed batch, `completed` and per-step `results` report successful steps, not a
rolled-back transaction. Inspect the document and its history with `doc_inspect`; commands
do not necessarily add one history entry each. For undoable edits, use `command_run` with
`{"id":"edit.undo","params":{}}` once per undoable history entry added, inspecting history
as you recover. Undo does not roll back files written to disk. If a reply-budget error says
the current step may have completed, inspect its effects before retrying or undoing it.

## Guarded and atomic edits

An agent and a person can edit the same document, and a batch can fail halfway. Two options
cover both, in headless and bridge mode alike, through the engine command
`document.transaction` (see [Seeing › Transactions](seeing.md#transactions-documenttransaction)):

- `command_run {…, expect_document: id, expect_revision: n}` and
  `command_batch {…, atomic: true, expect_document: id, expect_revision: n}` run only if the
  active document is the one with that `id`, still at revision `n` (`doc_inspect` and
  `session_list` report both; so does the note beside a `render_preview` view). Otherwise
  nothing runs and the error says what is active and at which revision: inspect again and
  plan against what is there. Pass both: fresh documents all start at the same revision.
- `command_batch {steps, atomic: true}` applies every step or none. The reply always has
  `outcome`:
  - `applied`: `{completed, failed: 0, atomic: true, outcome, revision, document, results}`.
  - `rolled_back`: a step failed and every open document is exactly as before;
    `results[0].error` names the step.
  - `not_run`: refused before anything ran (a stale guard, a step a transaction cannot
    contain, an app that is not running).
  - `unknown`: the reply was lost or late (`completed` is `null`). The batch applied
    completely or not at all; inspect before retrying. It is never sent twice.

Limits: the steps run inside one engine command, so there is no per-step progress and no
cancellation, a guarded `command_run` does not run as a background job, `wait: false` is
refused, and steps may not open, save, close, duplicate or switch documents or change
session-wide settings. Undo and redo steps are allowed in a batch made of nothing else
(`{steps: [{id: "edit.undo"}, {id: "edit.undo"}], atomic: true, expect_document, expect_revision}`
is the guarded way to go back two steps), and a single guarded `command_run` of `edit.undo`
works the same way. Headless, other calls wait while a transaction
runs; in the app the window does not respond until it ends, and a long filter on a very
large document can outlast the bridge's 55 s reply window (`outcome: "unknown"`).

`doc_save` and `doc_export` in headless mode with a write root report `absolutePath`,
`bytes` and `verified: true` only after the written file was looked up again below the write
root and its size matched what was written; a mismatch is an error.

Before experiments, use `seeing.variant` (a copy with a stored, repeatable recipe; see
[Seeing](seeing.md)), or `command_run` with `image.duplicate` and `{}` params, or
`history.newDocument` and `{}` params (copies the current state by default). Both create a
new active document, leaving the source unchanged; run experimental edits on that copy.
The optional `state` parameter of `history.newDocument` selects a retained historical state.

Unknown tool arguments return JSON-RPC `-32602`, naming the key, before execution. Batch
step envelopes are strict too. Nested engine `params` retain their command-specific handling.
Tool execution failures return `isError:true`. A worker panic becomes a tool error and the
existing poisoned-session recovery keeps serving. Invalid JSON lines receive `-32700` with
`id:null`; the next line is still processed.

Embedded Smart Objects support `command_run` with `layer.smartObjects.editContents` and
`layer.smartObjects.convertToLayers`, optionally targeting `params.layer`. Use
`layer.smartObjects.saveContents` in an opened contents document to update its parent in memory;
save nested contents from the inside outward, then `doc_save` the parent to a scoped path.
`doc_save` on a contents document exports that document rather than updating its parent.
No filesystem root is needed for the in-memory commands. External linked sources that require
a file read remain refused. See the [control policy](control-protocol.md#engine-commands)
for the shared restrictions.

`magicpic://document` and `magicpic://commands` return live JSON matching `doc_inspect`
and `command_list`. Resource reads are uncached; tool/resource catalogs are private and cached
for ten minutes. List/read responses include the MCP 2026-07-28 result/cache fields.

## Progress and cancellation

`command_run` (and each `command_batch` step) that waits, the default, runs a job-capable
command (filters, Content-Aware Fill/Scale, Photomerge, …) as a background job and returns its
result when the job ends. Meanwhile the server serves other calls (`doc_inspect`, `jobs_list`,
…), and the running job shows in `jobs_list`. With `_meta.progressToken`, the call sends
`notifications/progress` with the job's progress (0–1, `total` 1; for a batch, finished steps
plus the current step's fraction, `total` the step count) and the job's `message`, increasing
strictly and at most ten per second. `notifications/cancelled`, or the client dropping the
request, cancels the job: the document stays unchanged and a cancelled batch runs no further
step. A job that already finished before the cancellation arrived stays applied. Commands that
are not jobs still run to the end.

Headless, the session runs the job itself (#8129). In bridge mode (#8130) the app runs it: the
server starts it with `engine.execute {wait: false}` (sent once, never resent) and polls
`jobs.list`, so a job may run past the bridge's 55s reply timeout. A command that is not a job,
a UI command id and a lost reply to the start still fail at that timeout; see
[MCP bridge](control-protocol.md#mcp-bridge) for the limits.

A direct headless `command_run` of `file.export.renderVideo` reports frame counts when
`_meta.progressToken` is present (a string or number). Notifications increase strictly,
are throttled to at most ten per second except completion, and include `total`. No token
means no progress notifications. Ping remains responsive while rendering.

```json
{"jsonrpc":"2.0","id":20,"method":"tools/call","params":{"name":"command_run","arguments":{"id":"file.export.renderVideo","params":{"dir":"frames","format":"png"}},"_meta":{"progressToken":"export-20"}}}
{"jsonrpc":"2.0","method":"notifications/cancelled","params":{"requestId":20}}
```

Create a document and timeline first (`doc_new`, then `timeline.create`). Export uses the
configured write root and creates `dir` beneath it. Filenames must be single components;
absolute paths, traversal and escaping symlinks are rejected. Existing target filenames
are refused, including symlinks, so a cancelled or failed job cannot replace an earlier export.
Only files actually created by this job are removed on cancellation, error or an escaped panic;
unrelated files and the destination directory remain. PNG sequences and animated GIF share
the engine renderer. The document and playhead are unchanged.

Cancellation suppresses the request response and stops at a frame boundary (the current
frame/encoding may finish first). Unknown request ids are ignored. Render Video stays a
synchronous command even with `wait:false`; other job-capable commands keep their existing
`jobs_list`/`jobs_cancel` behavior. Render Video as a `command_batch` step reports no
progress and cannot be cancelled. Nested engine actions and bridge Render Video remain denied by the existing
ambient-filesystem policy; the new scoped writer is available for direct headless commands.
