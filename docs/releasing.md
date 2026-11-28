# Releasing MagicPic

Every push to the `release` branch runs `.github/workflows/release.yml`. The workflow builds
signed installers for macOS, Windows, Linux and the web, plus a FreeBSD tarball, then creates
or updates a **draft** GitHub Release named `MagicPic v<version>`. Nobody sees a draft until a
maintainer publishes it.

> **Status for MagicPic: inherited and not yet run.** This pipeline came with the fork from
> PhotoCraft. No MagicPic release has been cut with it, and it needs its own pass first:
>
> - The workflows in `.github/workflows/` are upstream's with only the names changed: they call
>   `storytold/craft-common-actions` with inputs written for upstream and expect secrets this
>   repository does not have. The release workflow has never run here.
> - In-app updates look for releases of `vansyson1308/vansysoneditphoto`, so nothing is offered
>   until one is published. The `craft-update` library that installs an update still assumes
>   upstream's identity (bundle ids of the form `ai.storyteller.<id>`, upstream's Apple signer):
>   installing an update on macOS or as a Flatpak cannot work until that library accepts
>   MagicPic's id `io.github.vansyson1308.magicpic` and signer. It fails closed: an update it
>   cannot verify is refused, never installed.
> - The macOS disk image's background and layout were regenerated for MagicPic
>   (`packaging/macos/dmg/generate.py`) but have never been opened in Finder.
> - Signing needs the releaser's own certificates; none are configured.

User-facing names say **MagicPic**. Files, binaries and ids stay lowercase (`magicpic-<version>-<platform>-<arch>.<ext>`, `io.github.vansyson1308.magicpic`).

## Agent archives (the quick path in `agent-setup.md`)

`install.sh` and `install.ps1` download from the latest **published** release, so until one exists
they answer *no MagicPic release … (HTTP 404)* and point to the source build, which takes about 20
minutes and 3 GB. `magicpic-cli update` and doctor's `updateAvailable` read the same releases.
These archives come from `.github/workflows/agent-binaries.yml`, which runs on every `v*` tag
push. It is separate from the signed installers below.

**Cutting `v0.24.0`, the first one** (a maintainer, with push rights to `main` and tags):

1. Merge the pull requests that go into it, then the release pull request. That one bumps
   `[workspace.package] version` to `0.24.0` (`cargo xtask version set 0.24.0`, which updates
   `Cargo.toml` and `Cargo.lock`) and renames `## Unreleased` in `CHANGELOG.md` to
   `## 0.24.0 - <date>`. `magicpic-cli update` lists the `changes` between two versions from these
   headings. The CHANGELOG goes into every archive.
2. Tag the merge commit on `main` and push the tag:

   ```sh
   git fetch origin main && git checkout origin/main
   ```

   ```sh
   cargo xtask version
   ```

   (it must print `0.24.0`)

   ```sh
   git tag -a v0.24.0 -m "MagicPic 0.24.0" && git push origin v0.24.0
   ```

3. Wait for **Agent binaries** on the tag (Actions tab, about 30 minutes). It builds `magicpic`
   and `magicpic-cli` for windows-x86_64, macos-aarch64, macos-x86_64 and linux-x86_64. It packs
   them with the licences, `NOTICE` and `CHANGELOG.md`, writes one `SHA256SUMS`, installs from the
   archives on Windows, macOS and Linux (`install.sh` / `install.ps1`, then `mcp status` and
   `doctor`), and attaches the archives, `SHA256SUMS`, `install.sh` and `install.ps1` to the
   tag's release. The release is a **draft** when the tag has none.
4. Check the draft on the Releases page:
   - it lists `magicpic-windows-x86_64.zip`, `magicpic-macos-aarch64.tar.gz`,
     `magicpic-macos-x86_64.tar.gz`, `magicpic-linux-x86_64.tar.gz`, `SHA256SUMS`,
     `install.sh` and `install.ps1`;
   - `sha256sum -c SHA256SUMS` passes after downloading them;
   - the notes say what changed, with the `## 0.24.0` section of `CHANGELOG.md` and that the
     binaries are not code-signed yet.
5. **Publish** it. `releases/latest/download/…` serves it at once, so the one-line installers in
   `agent-setup.md` work, and `magicpic-cli update` and `doctor` see it.
6. Check from a machine without MagicPic: run the Windows one-liner in `agent-setup.md` (or
   `install.sh`) and expect `"ok": true`. Then run `magicpic-cli doctor` and expect
   `"updateAvailable": null`.

Later versions repeat steps 1 to 6 with the next number. Agents update with `magicpic-cli update`,
which downloads the newest release, checks it against `SHA256SUMS`, swaps the programs while they
run (refusing, with nothing changed, while the app has unsaved documents), keeps `config.json`, the
photo folder and the token, registers the clients again and runs `doctor`. For a mirror or an
offline test, `MAGICPIC_RELEASE_SOURCE=<folder>` stands in for GitHub: `<folder>/latest` holds the
newest tag and `<folder>/<tag>/` that release's files.

## In-app update checks

The native desktop app checks the public GitHub latest-release endpoint in a background
thread once at launch, with no periodic checks or automatic retries. Preferences › General › Automatically
Check for Updates disables the startup check; Help › Check for Updates runs one manually.
Checks use a 15-second timeout and a 1 MiB response limit, need no GitHub token, and send
no document or personal data. Network failures are quiet during automatic checks and visible
in the manual check window. Concurrent requests share one check.
HTTPS validates certificates and host names against the operating system's trust store.

Tags must be semantic versions (`v0.8.0` or `0.8.0`); only published stable versions newer
than the installed workspace version trigger a notice. Drafts and prereleases do not trigger it.
Flatpak builds also check for releases; repository-managed installations are updated through
their package manager. Web/headless frontends have no update transport. No release-workflow
changes are required: publishing a newer stable GitHub Release makes it discoverable.

## Cutting a release

1. **Bump the version** on `main`. The only place it lives is `[workspace.package] version`
   in the root `Cargo.toml`:

   ```sh
   cargo xtask version                 # prints the current version, e.g. 0.1.0
   cargo xtask version set 0.2.0       # or 0.2.0-rc.1; updates Cargo.toml and Cargo.lock
   ```

   Commit the change (`Cargo.toml` + `Cargo.lock`) through the normal review flow.
2. **Merge `main` into `release`** (or fast-forward it) and push. The workflow starts by itself.
3. **Wait for the draft.** After about 30 to 45 minutes (notarization is the slow part), the
   Releases page has a draft `MagicPic v0.2.0`, tagged `v0.2.0` on the pushed commit, with
   every artifact and `SHA256SUMS.txt`. The notes are generated from the merged PRs.
4. **Check it.** Download an installer or two and look at the job summaries. Any
   `::warning::` there means a signing secret was missing and that artifact is unsigned.
5. **Add the scorecard deltas** to the draft's notes: what moved in
   [`docs/scorecard.md`](scorecard.md) since the previous release. Compare the summary table
   and the performance table of both tags (`git diff v<previous> v<this> -- docs/scorecard.md`)
   and list each area's done / partial / missing change, the scenarios that newly meet their
   budget or got slower, corpus floors raised, and the change in settings that do nothing.
   Quote numbers with the baseline's machine and load average.
6. **Publish** the draft in the GitHub UI. Publishing creates the `v0.2.0` tag. Versions with a
   pre-release suffix (`-rc.1`) are marked as pre-releases.

Pushing to `release` again before you publish rebuilds the same draft and replaces its assets.
After the draft is published, the workflow refuses to touch that version again, so bump it first.

**Test runs:** *Actions → Release → Run workflow* runs the whole pipeline by hand. The optional
`version` input (such as `0.2.0-rc.1`) overrides `Cargo.toml` for that run only. The jobs apply
it with `cargo xtask version set` before building, so the binaries report it too. The run still
needs the `release` environment, which only the `release` branch can use, so pick that branch
in the dialog.

## What gets built

| Platform | Artifacts | Built on |
|---|---|---|
| macOS 11+ (universal: Apple silicon + Intel) | `magicpic-<v>-macos-universal.dmg`, `magicpic-cli-<v>-macos-universal.zip` | `macos-15` |
| Windows 10+ x64 | `magicpic-<v>-windows-x64.msi`, `magicpic-<v>-windows-x64-portable.zip`, `magicpic-<v>-windows-x64-symbols.zip` | `windows-latest` |
| Windows 10+ x86 (32-bit) | `magicpic-<v>-windows-x86.msi`, `magicpic-<v>-windows-x86-portable.zip`, `magicpic-<v>-windows-x86-symbols.zip` | `windows-latest` |
| Linux x86_64 | `magicpic-<v>-linux-x86_64.{AppImage,AppImage.zsync,deb,rpm,tar.gz,flatpak}` | `ubuntu-22.04` (Flatpak: `ubuntu-24.04`) |
| Linux aarch64 | `magicpic-<v>-linux-aarch64.{AppImage,AppImage.zsync,deb,rpm,tar.gz,flatpak}` | `ubuntu-22.04-arm` (Flatpak: `ubuntu-24.04-arm`) |
| Linux riscv64 (glibc 2.39+) | `magicpic-<v>-linux-riscv64.tar.gz` | cross-compiled on `ubuntu-24.04` (ports.ubuntu.com riscv64 libs); CLI smoke-tested under QEMU |
| FreeBSD 14 x86_64 | `magicpic-<v>-freebsd-x86_64.tar.gz` | FreeBSD 14.3 VM on `ubuntu-latest` |
| Web | `magicpic-web-<v>.zip` (static site; see [`packaging/web/README.md`](../packaging/web/README.md)) | `ubuntu-latest` |

Every binary reports its version, the commit and the build date: `magicpic --version`,
`magicpic-cli --version`, and *Help › About MagicPic*. CI sets `MAGICPIC_BUILD_SHA` and
`MAGICPIC_BUILD_DATE`, and `crates/engine/src/build_info.rs` reads them at compile time. A plain
`cargo build` doesn't set them and reports `0.2.0 (dev build)`.

Every desktop build job (macOS, Windows, Linux, FreeBSD) also checks out [craft-fonts](https://github.com/storytold/craft-fonts)
at the `craft-fonts-ref` commit in `.github/workflows/release.yml` and builds with `CRAFT_FONTS_DIR` and
`CRAFT_FONTS_REQUIRED=1`, so desktop releases embed its Japanese fonts (the web build embeds none: see
`docs/development.md` › Fonts) and fail rather than ship without them. The packages carry each font's licence as
`OFL-<family>.txt` (`copy_font_licences` in `packaging/env.sh`; the portable zip on Windows;
`Contents/Resources/Licenses` in the macOS app). Bump the pin deliberately, together with the one
in `ci.yml`. Build option: `docs/development.md` › Fonts.

### macOS

`packaging/macos/package.sh` builds `aarch64-apple-darwin` and `x86_64-apple-darwin` with
`MACOSX_DEPLOYMENT_TARGET=11.0`, joins them with `lipo`, and assembles `MagicPic.app`:

- `Info.plist` is generated from `Info.plist.in`. The bundle id is `io.github.vansyson1308.magicpic`.
  The plist sets `LSMinimumSystemVersion` 11.0, `NSHighResolutionCapable`, and document types:
  `.pcraft` (Owner), plus PSD/PSB and the image formats MagicPic reads (Alternate, so it never
  takes over Preview's defaults). The icon is `assets/app-icon/magicpic.icns`.
- **Signing** goes inside-out with the hardened runtime and a secure timestamp. The executable
  is signed first, then the bundle. There's no `--deep` on the final signature. The
  entitlements (`entitlements.plist`) are deliberately empty.
- **Notarization:** the app is zipped and sent with `xcrun notarytool submit --wait`, then the
  ticket is stapled to the app. The app goes on a DMG (`hdiutil`, with an `Applications` link
  to drag onto). The DMG is signed, notarized and stapled too. The script checks the results
  with `codesign --verify --strict`, `stapler validate` and `spctl -a -vvv`.
  Its Finder window (background, icon size and positions) comes from
  [`packaging/macos/dmg/`](../packaging/macos/dmg/README.md), and its volume is named `MagicPic`
  without the version, which the window's background needs; the DMG file name keeps the version.
- **CLI:** `MagicPic.app/Contents/MacOS/magicpic-cli` is bundled and signed so generated
  droplet scripts can run without installing the separate CLI download. The scripts prefer
  `MAGICPIC_CLI` when set, then the bundled CLI in `/Applications` or `~/Applications`, then
  `magicpic-cli` on `PATH`. Finder drag-and-drop onto droplets still requires an app wrapper.
  The universal standalone `magicpic-cli` is signed with the same Developer ID, the hardened
  runtime and a secure timestamp (identifier `io.github.vansyson1308.magicpic-cli`), zipped, and the zip
  is sent to `notarytool`. Only `.app`, `.dmg` and `.pkg` can hold a stapled ticket, not a bare
  Mach-O, so Gatekeeper looks the CLI's ticket up online the first time a downloaded
  (quarantined) copy runs. Offline, that first run can be refused until the Mac is online again.
- **Verification:** `packaging/macos/verify.sh` checks the artifacts as users download them. It
  unpacks the CLI zip and requires, for the binary inside, `codesign --verify --strict`, both
  architectures, the hardened runtime flag, a `Developer ID Application` authority from
  `APPLE_TEAM_ID`, a timestamp, and `spctl --assess --type install` reporting
  `source=Notarized Developer ID` (the same online lookup Gatekeeper does). For the DMG it runs
  `codesign --verify`, `stapler validate` and `spctl --type open`. The release workflow runs it
  as its own step after packaging. With signing secrets it fails the job on any miss; without
  them it only checks signature integrity and warns, like `package.sh`. Run it locally after a
  build: `packaging/macos/verify.sh --arch aarch64`.

Locally, without certificates, the script signs ad-hoc (`codesign -s -`) and skips notarization.
That's enough to check the bundle and the DMG on your own Mac:

```sh
packaging/macos/package.sh                    # universal; needs both rustup targets
packaging/macos/package.sh --arch aarch64     # quicker, host-only
open dist/release/magicpic-*-macos-*.dmg
```

### Windows

`packaging/windows/package.ps1 -Arch x64|x86` builds with `-C target-feature=+crt-static`.
The static C runtime means neither the MSI nor the portable zip needs the Visual C++
redistributable, which matters for a standalone installer and costs only about 100 KB. The flag
goes in `CARGO_TARGET_<TRIPLE>_RUSTFLAGS`, so host build scripts aren't affected.

- `apps/magicpic/build.rs` and `apps/magicpic-cli/build.rs` embed the icon
  (`assets/app-icon/magicpic.ico`) and VERSIONINFO with the `winresource` crate
  (build dependency `0.1`). They only do this when targeting Windows. Elsewhere each
  script is a no-op, even if `MAGICPIC_REQUIRE_WINRES` is set, and the web build
  doesn't touch that crate. Both set ProductName to MagicPic, CompanyName to
  MagicPic contributors and the same copyright line. The GUI description is
  "MagicPic image editor" (`magicpic.exe`). The CLI description is
  "MagicPic command-line interface", with OriginalFilename `magicpic-cli.exe`
  and InternalName `magicpic-cli`. Version strings are the Cargo package version,
  so a pre-release tag is kept; the numeric file and product versions are
  winresource's `major.minor.patch.0`. A missing resource compiler warns, so an
  optional cross-compile still links. `package.ps1` sets `MAGICPIC_REQUIRE_WINRES=1`.
  The CLI build script then returns an error naming `rc.exe` or `windres` and does
  not panic.
- Release builds use the GUI subsystem, so Start Menu launches don't open a console window.
  The CLI stays console subsystem 3 so its output reaches the terminal.
- `magicpic.wxs` (WiX v5) is a dual-scope package (Microsoft "Single Package Authoring"):
  it installs per-user by default, without a UAC prompt, into `%LOCALAPPDATA%\Programs\MagicPic\MagicPic`
  (Windows Installer redirects the ProgramFiles folder in a per-user install); the setup
  wizard's "Everyone on this computer" option, or `msiexec ... ALLUSERS=1`, installs per-machine into
  `Program Files\MagicPic\MagicPic` (`Program Files (x86)` for the 32-bit build). It installs an advertised Start Menu shortcut associated with the
  `MagicpicExe` file component. MagicPic
  becomes the default app for `.pcraft` and is listed under "Open with" for PSD/PSB and image
  files (in a per-user install those registrations and the `InstallDir` record live under
  HKCU instead of HKLM; the package's registry roots follow the context automatically). It also
  registers App Paths (Win+R `magicpic`). An install updates the copy registered in its own
  context; installing in the other context while a copy already exists is stopped with a
  message, not a silent duplicate (a scope change needs an explicit uninstall first).
  The MSI version is the numeric `X.Y.Z`, because MSI has no pre-release field. Same-version
  upgrades are allowed so that release candidates replace each other.
- Double-clicking the MSI opens a setup wizard (WixUI_InstallDir without the licence page; the scope page appears only for a new full-UI install, not for
  maintenance, uninstall or reduced and silent runs):
  a scope page ("Only for me" or "Everyone on this computer"), Welcome, the install folder
  (remembered for upgrades in `HKLM` or `HKCU\Software\MagicPic\InstallDir` according to context),
  Ready, a progress page, and a Finish page that says where to find the app, with a ticked "Launch
  MagicPic" box. The pages name the full version (`magicpic.en-us.wxl`). `package.ps1` draws
  the wizard's banner and side bitmaps from the app icon, so no WiX stock art ships. `msiexec /qn`
  installs a new product silently per-user unless `ALLUSERS=1` is passed. Maintenance keeps the
  existing installation context, and a major upgrade of an existing per-machine installation without
  `ALLUSERS=1` is rejected rather than installed per-user. Building needs the WiX UI
  and Util extensions: `wix extension add -g WixToolset.UI.wixext/5.0.2 WixToolset.Util.wixext/5.0.2`.
- Shortcut icon identifiers keep the executable's `.exe` extension: MSI uses the identifier
  as the cached icon filename, and an extensionless filename can render as a blank document
  icon. `packaging/windows/check-icons.ps1` checks the references and extensions in CI;
  `package.ps1` also validates the built MSI with ICE50 before signing it.
- **Portable zip:** it ships `packaging/windows/portable.txt` beside `magicpic.exe`. That
  marker (or a `MagicPic.portable` file) switches on portable mode: preferences, presets,
  recovery autosaves and the GPU startup marker go to `MagicPicData\` next to the exe instead
  of `%APPDATA%\MagicPic`. If that folder isn't writable the app warns and uses `%APPDATA%`.
  The MSI has no marker. The logic is in `apps/magicpic/src/app_dirs.rs` and works the same
  on macOS and Linux.
- **Symbols zip:** `magicpic.pdb` and `magicpic_cli.pdb` from the same release build, plus
  `packaging/windows/symbols.txt` (how to load them in a profiler). An optional download, so the
  MSI and portable zip stay their size; it lets anyone profile the released exes with function
  names (#688). Only that build's PDBs match its exes, so they can't be rebuilt later; the
  release profile has no line tables, so they carry function names, not source lines.
- **Signing:** `packaging/windows/sign.ps1` signs both `.exe` files and then the `.msi` with
  `signtool`, using SHA-256 and an RFC 3161 timestamp. It uses whichever material is present:
  1. a `.pfx` file (`WINDOWS_CERTIFICATE`, `WINDOWS_CERTIFICATE_PASSWORD`), timestamped by
     DigiCert, or
  2. Azure Trusted Signing (`AZURE_*`): the script downloads the
     `Microsoft.Trusted.Signing.Client` dlib and timestamps with Microsoft's server. The package
     is pinned to a version and SHA-256 at the top of `sign.ps1` and refused on a mismatch, so an
     upgrade is a deliberate change to both.

  The script is the single place to change when the Windows signing setup changes.

Locally on Windows: `dotnet tool install -g wix --version 5.0.2`,
`wix extension add -g WixToolset.UI.wixext/5.0.2 WixToolset.Util.wixext/5.0.2`, then
`pwsh packaging/windows/package.ps1 -Arch x64`.

### Linux

`packaging/linux/package.sh` stages one FHS tree and makes every format from it. The tree
holds both binaries, `io.github.vansyson1308.magicpic.desktop`, hicolor icons from 16 px to 512 px
plus a scalable SVG, AppStream metainfo, a shared-mime-info file for `.pcraft`, `.psb` and
`.qoi`, and `magicpic-cli`'s man pages and bash, zsh and fish completions. The
`man-and-completions` example, built with the binaries, writes those; a cross build runs it
through `EMULATOR` and leaves them out without one. The zsh completion is in
`/usr/share/zsh/site-functions`, which Fedora's and openSUSE's zsh read; the `.deb` also links it
from `/usr/share/zsh/vendor-completions`, which Debian's zsh reads instead.

Why these formats:

- **AppImage** runs on any distribution without installing anything. The
  download-and-go option and the fallback for distros the packages don't cover. It's built
  with the maintained `AppImage/appimagetool`, whose static runtime doesn't need libfuse2.
  The packaging script verifies pinned AppImageTool 1.9.1 and type2 runtime 20251108 binaries.
  For an offline build, pre-seed `$CARGO_TARGET_DIR/appimagetool-1.9.1-$ARCH.AppImage` and
  `$CARGO_TARGET_DIR/type2-runtime-20251108-$ARCH` with the matching official release assets;
  the script checks both SHA-256 digests and makes the cached AppImageTool executable after verification;
  the runtime is only read as data.
  An `APPIMAGETOOL` override must point to that same verified AppImageTool binary and already be
  executable (`chmod +x` it before packaging).
  Each AppImage embeds update information (`gh-releases-zsync|…|latest|…`, #349) and ships
  with a `.zsync` beside it, so AppImageUpdate, AppImageLauncher and similar tools can find
  the next release and download only the blocks that changed.
  Its `AppRun` (`packaging/linux/AppRun`) also integrates with the desktop on launch: on
  Wayland the dock icon comes from the compositor resolving the window's app_id against an
  *installed* `.desktop` file, which an AppImage alone never provides — without this every
  AppImage run shows the generic Wayland logo (#593). Best effort: it installs
  `~/.local/share/applications/io.github.vansyson1308.magicpic.desktop` with `Exec` rewritten to
  the AppImage's path (`TryExec` dropped, the binary isn't on the host PATH) and the
  hicolor icons beside it, rewriting only when the content changed, and any failure leaves
  the launch untouched. `MAGICPIC_NO_DESKTOP_INTEGRATION=1` opts out; to uninstall, `rm
  ~/.local/share/applications/io.github.vansyson1308.magicpic.desktop` and `find
  ~/.local/share/icons/hicolor -name 'io.github.vansyson1308.magicpic*' -delete`. The script is
  covered by `packaging/linux/apprun-test.sh` in the packaging-lint workflow.
  A leading `--cli` launches the bundled `usr/bin/magicpic-cli`, without desktop
  integration: `./magicpic-<version>-linux-x86_64.AppImage --cli mcp` serves MCP on
  stdio. A symlink named `magicpic-cli` also selects that binary via the runtime's
  `ARGV0`. Arguments and process streams pass through unchanged; the entry point
  uses `exec` so signals and exit status reach the caller directly. CLI routing is
  covered by `packaging/linux/apprun-cli-test.sh` in the same workflow.
- **.deb** covers Debian, Ubuntu, Mint, Pop!_OS and elementary. **.rpm** covers Fedora, RHEL
  and its clones, and openSUSE. Both integrate with the menu, MIME and icon caches (the
  `postinst.sh` hook) and uninstall cleanly. Both are built by
  [nfpm](https://nfpm.goreleaser.com/): one maintained, dependency-free tool and one config
  (`nfpm.yaml`). It doesn't need cargo-deb and cargo-generate-rpm metadata in our crates, and
  it can build both formats on Ubuntu.
- **.tar.gz** is for people who manage their own `/opt` or `~/.local`.
- **Flatpak bundle** (`.flatpak`) is a single file that installs into Flatpak, sandboxed and
  updatable by installing a newer bundle, for people who prefer Flatpak to AppImage.
  `packaging/linux/flatpak-bundle.sh` repackages the job's `.tar.gz` with
  `packaging/linux/flatpak/io.github.vansyson1308.magicpic.bundle.yml` on the freedesktop 26.08
  runtime. It does no Rust build and needs no network inside `flatpak-builder`, so the bundle
  holds the same binaries as the other formats. A separate `flatpak` job per architecture
  (`ubuntu-24.04` and `ubuntu-24.04-arm`, for flatpak-builder 1.4) downloads the Linux job's
  artifact, runs the script, installs the bundle and runs `magicpic-cli --version` inside the
  sandbox as a smoke test. The bundle names Flathub as its runtime repo, so users install
  it with:

  ```sh
  flatpak install --user magicpic-<v>-linux-x86_64.flatpak   # pulls org.freedesktop.Platform//26.08 from Flathub if missing
  flatpak run io.github.vansyson1308.magicpic
  ```

  Sandbox permissions (justified in the manifest): Wayland with X11 fallback, IPC (X11
  shared memory), `dri` for the GPU, the CUPS socket, Avahi and `~/.cups` (read-only) for
  printing, and read/write access to Pictures and Documents. Every
  other file goes through the file-chooser and document portals. Network access enables update
  checks and makes the optional loopback `--control` server reachable from the host. Host fonts
  are read from `/run/host/fonts` and `/run/host/user-fonts`. Locally (on Linux, with `flatpak` and
  `flatpak-builder`): `packaging/linux/package.sh --formats tar && packaging/linux/flatpak-bundle.sh`.
- **Flathub**: `packaging/linux/flatpak/io.github.vansyson1308.magicpic.yml` builds from source and
  is ready for a Flathub submission (it keeps the same runtime and `finish-args` as the bundle
  manifest, which packaging-lint checks). CI doesn't build it. A real build needs vendored crate
  sources (`cargo-sources.json` from `flatpak-cargo-generator.py`) and adds 20+ minutes per
  architecture. Build it by hand with the commands in the manifest's header.

All Linux binaries are built on Ubuntu 22.04 and need **glibc ≥ 2.35**: Ubuntu 22.04+,
Debian 12+, Fedora 36+, RHEL 10, openSUSE Tumbleweed. They link only glibc and libgcc_s. X11,
Wayland, xkbcommon, Vulkan and EGL are loaded at runtime from the system, which is also where
the GPU driver has to come from. That's why the .deb and .rpm declare them as dependencies
(the full list, and why each is there, is in `packaging/linux/nfpm.yaml`) and the AppImage
doesn't bundle them. The Flatpak gets them from the freedesktop runtime. Because the AppImage
and the tarball can't declare dependencies, `magicpic` checks for the libraries its session
(X11 or Wayland) needs before it opens a window (`apps/magicpic/src/linux_libs.rs`) and, if
one is missing, prints the package to install and exits with status 1 instead of crashing.
`MAGICPIC_SKIP_LIB_CHECK=1` skips the check.

Locally (on Linux): install [nfpm](https://nfpm.goreleaser.com/install/), then
`packaging/linux/package.sh` (or `--formats "deb tar"`).

#### Packaged automation and offline documentation

Both Flatpak manifests install `magicpic-cli`, alongside the GUI. To start the stdio MCP
server with a project in the sandbox's allowed Documents directory:

```sh
flatpak run --command=magicpic-cli io.github.vansyson1308.magicpic mcp \
  --automation-read-root "$HOME/Documents/project" \
  --automation-write-root "$HOME/Documents/project"
```

The automation roots restrict MagicPic's file access; they do not grant Flatpak access to
other host directories. For a project elsewhere, also grant that directory with Flatpak's
`--filesystem=/absolute/project` run option. Stdio MCP needs no network permission.

Linux packages include the original `mcp.md` and `control-protocol.md` for offline use:

| Format | Documentation directory |
|---|---|
| `.deb`, `.rpm` | `/usr/share/doc/magicpic/` |
| Extracted `.tar.gz` | `share/doc/magicpic/` inside the extracted release directory |
| Flatpak (source or bundle) | `/app/share/doc/magicpic/` inside the sandbox |
| Extracted AppImage | `squashfs-root/usr/share/doc/magicpic/` |

For example, read the Flatpak's MCP guide without opening the GUI:

```sh
flatpak run --command=cat io.github.vansyson1308.magicpic /app/share/doc/magicpic/mcp.md
```

To read an AppImage's guides, run `./MagicPic.AppImage --appimage-extract` in a directory
where you want its `squashfs-root` contents, using the downloaded file's actual name. Then
open either guide in `squashfs-root/usr/share/doc/magicpic/`. Extraction is an explicit user
action; launching the app does not extract documentation into the home directory. These two
Markdown files are included as written; links to other repository documents still need a
checkout or the online documentation.

`bash packaging/linux/package-docs-test.sh` checks the real Linux staging/tar commands,
AppDir retention and both Flatpak manifests' install commands with fixture binaries and
stubbed AppImage tooling. Packaging lint runs it through `extra-checks-script`; it does not
compile Rust, build a real AppImage, or run a Flatpak sandbox.

### FreeBSD

GitHub has no FreeBSD runners, so the `freebsd` job runs `packaging/freebsd/package.sh` in a
FreeBSD 14.3 VM (`vmactions/freebsd-vm`, pinned by commit), with the same packages as the
FreeBSD CI workflow (`.github/workflows/freebsd.yml`) plus `bash`. The script builds both
binaries with `CARGO_BUILD_JOBS=4` (more runs the 12 GB VM out of memory) and writes
`magicpic-<v>-freebsd-x86_64.tar.gz`. FreeBSD's `uname -m` says `amd64`; the file name uses
`x86_64` like the other artifacts. The tarball is a `/usr/local`-style tree: `bin/magicpic`,
`bin/magicpic-cli`, and under `share/` the same desktop entry, MIME type, AppStream metainfo
and hicolor icons as Linux, plus the licences, `NOTICE` and `ATTRIBUTION.md` in
`share/doc/magicpic/`, and `magicpic-cli`'s man pages (`man/man1/`) and bash, zsh and fish
completions (`share/bash-completion`, `share/zsh/site-functions`, `share/fish`), written by the
`man-and-completions` example built with the binaries. Users install it with:

```sh
pkg install libxkbcommon wayland libX11 libXcursor libXrandr libXi libxcb mesa-libs vulkan-loader gtk3 fontconfig freetype2 alsa-lib
tar -xzf magicpic-<v>-freebsd-x86_64.tar.gz --strip-components 1 -C /usr/local
```

The job signs nothing, so it runs outside the `release` environment and gets no secrets. The
version, build date and commit reach the VM through the action's `envs:` (by name, never
templated into the script), and the build happens in `/var/tmp` so only `dist/` is copied back
out of the VM. The binaries aren't signed: FreeBSD has no code-signing scheme for loose
binaries, so check the tarball against `SHA256SUMS.txt`.

The FreeBSD CI workflow runs the same script after its build and test (on pushes to `main`, and
on PRs that touch `packaging/freebsd/`, `freebsd.yml` or `release.yml`), so the release job
isn't the first place it runs. Locally, on any OS, `packaging/freebsd/package.sh --dry-run` stages the tree from stub binaries
and lists the tarball, which checks the layout without a FreeBSD machine.

### Web

`packaging/web/package.sh` runs `trunk build --release` for the app (`apps/magicpic-web`, into
`dist/web`) and for the module that starts it (`apps/magicpic-web-boot`, into `dist/web-boot`).
It gzips the app's wasm, cuts it into parts of at most 20 MiB and zips the boot module's page with
the parts, sample `_headers` and `.htaccess` files and the hosting guide. The site only uses
relative URLs, so it works under any path and in an iframe. The wasm builds with the
size-optimized `wasm-release` Cargo profile (set in `apps/magicpic-web/index.html`), and the
script fails if any file in the site exceeds 24 MiB, below Cloudflare's 25 MiB per-file limit;
the app's wasm itself may be larger, since it ships as parts.
[`packaging/web/README.md`](../packaging/web/README.md) covers MIME types, compression,
caching, the iframe snippet and the `?webgl` / `?cpu` flags.

## Secrets

All secrets live in the repository's **`release` environment** (*Settings → Environments →
release*). Restrict its deployment branches to `release`. Every job in `release.yml` that
signs or publishes declares `environment: release` (the Flatpak and FreeBSD jobs sign nothing
and don't), so only pushes to that branch, or manual runs on it, can read the secrets. Each secret is optional. If one is missing, that platform's artifacts are unsigned and
the run shows a `::warning::`.

| Secret | Used for |
|---|---|
| `APPLE_CERTIFICATE` | base64 `.p12` with the releaser's own "Developer ID Application" certificate |
| `APPLE_CERTIFICATE_PASSWORD` | password for that `.p12` |
| `KEYCHAIN_PASSWORD` | password for the temporary CI keychain (random if unset) |
| `APPLE_ID` | Apple ID used by `notarytool` |
| `APPLE_PASSWORD` | app-specific password for that Apple ID |
| `APPLE_TEAM_ID` | the Apple team id of that certificate |
| `WINDOWS_CERTIFICATE` | base64 `.pfx` code-signing certificate |
| `WINDOWS_CERTIFICATE_PASSWORD` | password for that `.pfx` |
| `AZURE_TENANT_ID`, `AZURE_CLIENT_ID`, `AZURE_CLIENT_SECRET` | service principal for Azure Trusted Signing (an alternative to the `.pfx`) |
| `AZURE_SIGNING_ENDPOINT` | e.g. `https://eus.codesigning.azure.net` |
| `AZURE_SIGNING_ACCOUNT`, `AZURE_CERT_PROFILE` | Trusted Signing account and certificate profile names |

`GITHUB_TOKEN` creates the release. Only the final job gets `contents: write`.

On macOS, `packaging/macos/import-cert.sh` decodes the `.p12` into a temporary keychain
(`security create-keychain`, then `security import`, then `set-key-partition-list` so codesign
can use the key without a prompt). It exports the identity's SHA-1 as `MACOS_SIGN_IDENTITY`.
The keychain is deleted at the end of the job.

## Icons

`assets/app-icon/magicpic.svg` is the canonical icon: a picture frame with two sparkles, written
by hand as SVG (MIT OR Apache-2.0, see `LICENSE.txt` there; palette and geometry in `README.md`). `packaging/icons.sh` regenerates the 1024 px PNG, the `.icns`, the `.ico` (packed by
`cargo xtask ico`) and the hicolor PNGs from it. It needs `resvg`, plus `iconutil` on macOS.
The outputs are committed, so packaging never needs those tools.

## Checks

`.github/workflows/packaging-lint.yml` runs in seconds on any change to `packaging/`, the
workflows or the icons. It runs actionlint, shellcheck, a PowerShell parse, xmllint,
`desktop-file-validate`, `appstreamcli validate`, and a YAML check that the two Flatpak
manifests agree on the runtime and permissions.
