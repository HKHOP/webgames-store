# WebGames Store

A cross-platform store for web-based games. One shared store UI (plain HTML/CSS/JS) runs inside
three native shells, and every shell talks to its backend through the same small `invoke` bridge:

| Shell | Folder | Stack | Games run in |
| --- | --- | --- | --- |
| Desktop: Linux + Windows | `desktop/` | Rust + Tauri v2 | bundled Chrome for Testing + extensions |
| Android 9+ | `android/` | Kotlin (Gradle, Android SDK 35) | system `WebView`, no extensions |
| iOS / iPadOS 15+ | `ios/` | Swift / SwiftUI | `WKWebView`, no extensions |

Games are listed in [`catalog.json`](catalog.json) in this repository. The catalog only links to game pages — no game files are bundled or rehosted. The app fetches the catalog on startup, enriches each entry with that page's own link-preview metadata (preview image, icon, description), and installs games into isolated per-game folders.

- **App id:** `com.hkhop.webgamesstore`
- **Desktop runtime data:** `~/.local/share/webgames-store` on Linux, `%LOCALAPPDATA%\WebGamesStore` on Windows
- **Mobile data:** the app's own private folder (`games/<Game>/game.json`)
- **Builds:** desktop and Android are compiled locally on the maintainer's laptop; Codemagic
  (`codemagic.yaml`) compiles the iOS app (it needs macOS + Xcode) and attaches its IPA to the release

## Features

### Store and catalog

- **Instant startup:** the cached catalog is shown immediately; the remote catalog then refreshes in the background and the list updates in place.
- **Fast refresh:** a catalog refresh only downloads and caches the JSON (all sources concurrently) and returns as soon as it is saved. Link-preview metadata is refreshed afterwards in the background when its 7-day cache expires, or on demand for a single game when its detail page opens.
- **Multiple catalog sources:** add or remove catalog links in Settings; games from every source are merged, and for duplicate ids the first entry wins.
- **Link-preview artwork:** each game page provides its preview image, icon, and description. Manual catalog `icon`/`preview` values always win; otherwise the web-app-manifest icon is preferred, then the page favicon (falling back to `/favicon.ico`). A fetched description replaces the catalog `description`; the catalog value is used when the page provides none. Non-square downloaded icons are center-cropped to square PNGs.
- **Lazy store grid:** cards render in batches as you scroll; already-loaded cards stay mounted, so scrolling never rebuilds the list or loses your position.
- **Game detail pages** with preview art, icon, description, “Made by” authors, install state, and the extensions the game uses.

### Installs and the Chromium runtime

- **Per-game installs** under the user's app data folder — never system-wide:
  - Windows: `%LOCALAPPDATA%\WebGamesStore\games\<Game Name>\`
  - Linux: `~/.local/share/webgames-store/games/<Game Name>/`
- **Shared Chrome for Testing runtime:** downloaded once into a shared cache (`<data>/runtime/<version>/`) and hard-linked into each game folder, so games are self-contained while sharing disk space.
- **Runtime updates:** the store checks for a newer stable Chromium on startup and from Settings → “Check & update”, relinks games that are behind, and removes cached versions no game uses. Cache size is shown in Settings, unused runtimes can be cleaned there, and **Clear cache** wipes the catalog cache, link-preview cache, downloaded extension archives, and downloaded update installers — all re-downloadable — without touching installed games, runtimes in use, settings, or catalog sources.
- **Background asset pre-download:** games flagged `"prefetch_assets": true` in the catalog (Unity-style loaders that download their data behind a loading screen) run once in headless Chromium after install, saving the game files into the game's profile cache so the first real launch opens straight into the game. Progress appears in Downloads (a percentage when the game's loading screen exposes one, otherwise an indeterminate “downloading” task); the headless browser closes on completion and a marker records the finished URL. While it runs, a **Skip** button on the game page and in Downloads closes the headless browser and lets the game download on its first real launch instead. A launch waits for a pending pre-download, but a failed attempt never blocks it — the game then downloads on first open, and a 7-day failure marker avoids retrying every launch. Settings → Downloads has “Play game anyway without background asset download” (off by default) to open flagged games immediately instead. Desktop only (not Android/iOS).
- **Downloads page:** a Steam-style download manager with live percentage, bytes, speed, ETA, a 30-second speed graph, and completed/failed history for game installs, background asset downloads, runtime downloads, extension downloads, and store updates.
- **Background downloads and auto-close (desktop and Android):** if the store window is closed (desktop) or sent to the background (Android) while a download is still active, the app keeps running until the last download finishes and then closes itself — unless the window is reopened first, which cancels the auto-close. On desktop the window is hidden and launching the app again brings the existing window back; on Android a foreground-service notification keeps the download alive (Back keeps the store running in the background, and tapping the notification or relaunching returns to it). Not supported on iOS.

### Extensions and ad blocking

- **uBlock Origin Lite** (MV3, GPL-3.0 — license and notices in `extensions/`): downloaded from this repository's `extensions/` folder, checksum-verified, and loaded for games unless the catalog entry sets `"block_ads": false`.
- **Ignore X-Frame-Options:** for embedded games with `"embed_ignore_x_frame": true`, adds header-stripping rules (plus COOP/COEP-compatible `Cross-Origin-Resource-Policy: cross-origin` and `Cross-Origin-Embedder-Policy: credentialless` on sub-frames) so the framed page loads inside the local wrapper.
- **Per-game extensions:** entries in a game's `extensions` list (see [Catalog format](#catalog-format)) belong only to that game, live in its own folder, and are loaded only for its profile.
- **Extension update detection:** shared store extensions resolve through the hosted [`extensions/versions.json`](extensions/versions.json) manifest; per-game extensions through their catalog URL/checksum/version pins. Settings flags pending extension updates, and install/repair/runtime-check downloads updated builds — launches themselves never download anything.

### Launching games

- **Isolated profiles:** each game runs with its own Chromium `--user-data-dir` profile (initialized headlessly once on Windows), its own runtime copy, and its own extension folders.
- **WebGPU and the discrete GPU:** games launch with `--enable-unsafe-webgpu`, `--ignore-gpu-blocklist`, `--enable-gpu-rasterization`, and `--force-high-performance-gpu`. Windows registers `GpuPreference=2` for the store and each game's runtime; Linux uses PRIME/`DRI_PRIME` offload variables and runs game windows through XWayland with Vulkan enabled, which is what makes WebGPU work on hybrid Intel/NVIDIA Wayland desktops.
- **Store-only graphics setting:** on hybrid-graphics machines, Settings → Graphics (“Use Dedicated Graphics for Rendering”, on by default) controls which GPU the *store itself* renders with. It never affects games. On Linux the PRIME-offload environment is only applied under X11: under Wayland it forces WebKitGTK through a cross-GPU copy every frame and makes the 2D store UI crawl, so the store stays on the integrated GPU there.
- **Fixed window titles:** each game window keeps its catalog name as its title while pages navigate, and its app id/class matches its desktop entry so the window shows the game's icon in the taskbar and titlebar.
- **External links:** links and popups that would open a new Chromium tab/window are intercepted and opened in the OS default browser.
- **Embed and focus modes:** games can launch inside a local `127.0.0.1` COOP/COEP iframe wrapper (`embed`), or load their own page and have a small content-script extension maximize the page's game iframe (`focus_iframe`).
- **Shortcuts and CLI:** installing creates desktop/Start Menu shortcuts that invoke the `webgames-store` command from `PATH`; uninstalling removes them. Launch any installed game with:

  ```bash
  webgames-store --launch <game-id>
  ```

- **Running-game detection:** the store scans processes for each installed game's own runtime executable/profile, so it always knows what is running — even after the store is reopened or the game was started from a shortcut. Play becomes **Close game** while running, launching the same game twice is refused, and reinstalling/uninstalling a running game is blocked.
- **Discord Rich Presence (optional):** while a game runs, Discord shows the game name and catalog artwork with the current page title as the second line, and clears the activity on exit. No Discord client, no presence — games launch normally either way.

### Updates

- **Store self-update:** Settings checks GitHub releases (also quietly on startup). On Linux the new AppImage is downloaded, the old process exits, and the new copy takes over; on Windows the NSIS installer runs silently and reopens the app.
- **Forced updates:** if a release title contains “forced” or its notes contain `[forced]`, `forced-update`, or `<!-- forced-update`, the store locks installs/repairs/runtime downloads behind an “Update now / Later” popup and a persistent banner (Play and Uninstall stay available) until the user updates. Any forced release newer than the installed version keeps the update forced even after a later non-forced release becomes the latest one, so it cannot be skipped by updating straight to that newer release. To force an update, put `<!-- forced-update -->` in that release's notes.

## Install

Prebuilt installers for the latest `v*` release are attached to [GitHub Releases](https://github.com/HKHOP/webgames-store/releases). You can also build them locally (see [Development](#development)).

### Linux (AppImage)

Download the AppImage, make it executable, and run it:

```bash
chmod +x WebGames_Store*.AppImage
./WebGames_Store*.AppImage
```

On first launch the AppImage installs itself to `~/Applications/WebGames_Store.AppImage` (running a newer AppImage later replaces that copy), registers the `webgames-store` command in `~/.local/bin` (adding it to your `PATH` if needed), and installs the application-menu entry, desktop shortcut, and icons under `~/.local/share`. The desktop entry and GTK app id are both `com.hkhop.webgamesstore`, so KDE/Wayland associates windows with the right icon. After the first run, the downloaded file can be moved or deleted.

Built locally, the AppImage lands in `desktop/target/release/bundle/appimage/`.

### Windows (NSIS installer)

Run the `WebGames Store*-setup.exe` from the release (or `desktop/target/release/bundle/nsis/` when built on Windows, `desktop/target/x86_64-pc-windows-gnu/release/bundle/nsis/` when cross-compiled). It is a per-user installer — no admin rights required — that installs to `%LOCALAPPDATA%\WebGames Store`, puts the install directory on the user `PATH`, creates desktop and Start Menu shortcuts, and removes the `PATH` entry on uninstall. The app also maintains a `webgames-store.cmd` shim in `%LOCALAPPDATA%\Microsoft\WindowsApps`, so the command keeps working even if the executable is moved.

### iOS and iPadOS

A native SwiftUI app in `ios/`. `ios/Sources/WebGamesStoreApp.swift` shows the shared `ui/` files in
a `WKWebView` and bridges the UI commands over a `WKScriptMessageHandler` named `wgs`;
`ios/Sources/StoreBackend.swift` implements the mobile commands (catalog fetch/cache, installed
games, launch). Play opens the game in a full-screen `WKWebView` over the store (top-level load, so
frame-blocking sites work), pinch zoom off, with a floating ✕. Games that need browser extensions
are refused. `ios/project.yml` is an [XcodeGen](https://github.com/yonaskolb/XcodeGen) manifest —
`xcodegen generate` in `ios/` makes the Xcode project (bundle id `com.hkhop.webgamesstore`, iOS 15
minimum). On a Mac with Xcode an unsigned IPA for SideStore/AltStore is built with
`CODE_SIGNING_ALLOWED=NO` and packed from the resulting `.app`. Swift/UIKit cannot be compiled on
Linux, so this shell is not part of the local build.

### Android

A native Kotlin app in `android/` (plain Android framework — no AndroidX, no Tauri). `MainActivity`
hosts the shared `ui/` files in a `WebView` loaded from `file:///android_asset/ui/index.html`;
`Bridge.kt` exposes `window.WGSAndroid.invoke(command, args)` to `ui/bridge.js` and forwards to
`StoreBackend.kt` (catalog fetch/cache, installed games under `filesDir/games/`, launch).
Play opens the game in a full-screen native `WebView` (`GameView.kt`): top-level load, pinch zoom
off, floating ✕ and the system Back button both return to the store. Games that need browser
extensions are refused. Build: `npm run android:build` (`scripts/build-android.sh`) runs Gradle
`assembleRelease`, which also copies `ui/` into the APK's assets. It needs a JDK 17–21, Android SDK
platform 35 + build-tools 35 and Gradle 8.10; the script defaults to the local toolchain in
`~/.local/share/wgs-tools` and `~/Android/Sdk` (override `JAVA_HOME`, `ANDROID_HOME`, `GRADLE`).

- APK: `android/app/build/outputs/apk/release/app-release.apk` (2 MB, minSdk 28 = Android 9)
- signed with `android-signing/webgames-store.jks` (alias `webgames`, password `webgames-store`), a
  self-signed sideload key kept with the project so successive builds install over each other.

## Catalog format

Edit `catalog.json` in the repository root. Each entry needs a unique `id`, a non-empty `name`, and an `http(s)` `url`; cover art, icons, and descriptions are loaded from that URL's own link preview at runtime and cached locally in `link-preview-cache.json`.

```json
{
  "schema_version": 1,
  "games": [
    {
      "id": "2048",
      "name": "2048",
      "authors": ["Gabriele Cirulli"],
      "url": "https://play2048.co/",
      "block_ads": true
    }
  ]
}
```

| Field | Required | Notes |
| --- | --- | --- |
| `id` | yes | Unique slug, used by `--launch` and shortcuts |
| `name` | yes | Display name; also used for the game folder name (sanitized) |
| `url` | yes | `http(s)` URL of the web game; its page supplies cover art, app icon, and description unless overridden |
| `description` | no | Used when the game page provides no description of its own |
| `icon` | no | Manual `http(s)` icon override, always used when set. Otherwise the page's PWA/manifest icon, then favicon, then `/favicon.ico` |
| `preview` | no | Manual `http(s)` cover image override, always used when set. Otherwise supplied by the game page's link preview |
| `authors` | no | Actual maker names shown as “Made by”. For ports, credit who made the port in the entry's `url` (e.g. wasm.rip's `games.json` porter per game), not the original game's developers; verify from the port's official page/listing and omit the field when the porter can't be verified |
| `block_ads` | no | Defaults to `true`; set to `false` for games that require ads or detect ad blockers |
| `embed` | no | Defaults to `false`; when `true`, launches `url` inside a full-viewport `<iframe>` served from a local `127.0.0.1` wrapper with COOP/COEP headers |
| `embed_sandbox` | no | Optional `sandbox` attribute value for embedded games |
| `embed_allow` | no | Optional `allow` permissions-policy value for embedded games |
| `embed_referrer_policy` | no | Optional `referrerpolicy` attribute value for embedded games |
| `embed_ignore_x_frame` | no | Defaults to `false`; when `true` (with `embed: true`), loads the Ignore X-Frame-Options extension described above |
| `focus_iframe` | no | Defaults to `false`; opens the game page directly and loads a small content-script extension that starts the page's game iframe and hides the rest of the site chrome so the iframe fills the window |
| `prefetch_assets` | no | Defaults to `false`; when `true` (desktop only), the store pre-downloads the game's loader assets once after install in headless Chromium so the first launch opens without a loading download |
| `extensions` | no | List of per-game Chrome extensions (`.zip`/`.crx`) belonging only to this game — see below |

Catalog `icon` and `preview` are manual overrides and always win over fetched link-preview metadata.

### Per-game extensions

A game can list several extensions. Each entry needs a filesystem-safe `id` (unique within the game), an HTTPS `url` to a `.zip`/`.crx` archive containing a `manifest.json` at its root (a single wrapping folder is also accepted), and optionally a display `name`, a pinned `sha256`, and a `version`:

```json
"extensions": [
  {
    "id": "roblox-browser-play",
    "name": "Roblox Browser Play",
    "url": "https://raw.githubusercontent.com/HKHOP/webgames-store/main/extensions/per-game/roblox-browser-play.zip",
    "sha256": "16bbeb47214facab80ceba10bf792f1cb014be911d60797cbf455be7a6dbea75",
    "version": "0.2.11"
  }
]
```

Installing or repairing the game downloads them all (SHA-256 verified when pinned, tracked in Downloads) into that game's own `extensions/<id>/` folder. Uninstalling the game deletes them with it, and removing an entry from the catalog prunes its downloaded copy on the next install/repair/update check. Changing an entry's `url`/`sha256`/`version` re-downloads it on the next install/repair or runtime-update check. Host per-game archives in this repository's `extensions/per-game/` folder. Shared store extensions live directly in `extensions/` and are updated by replacing the file plus its entry (version + SHA-256) in `extensions/versions.json`.

### Catalog sources

The store merges every catalog link configured in Settings (default: this repository's `catalog.json` on `main`). For development, the `WEBGAMES_CATALOG_URL` environment variable overrides the source list with a single URL.

## How it works

**Startup:** the cached catalog renders instantly (`load_cached_catalog`), then a background refresh fetches the JSON, caches it, syncs installed games' metadata, and returns — the store updates in place. Link previews for entries whose 7-day cache has expired refresh in a background pass (announced via a `catalog-enriched` event). Only the desktop shells check Chromium and extension updates; the mobile shells skip that check. Opening a game whose preview/icon/description is still missing fetches just that page on demand.

**Install:** on Linux and Windows the Chromium runtime is resolved (latest stable, or the cached copy), extensions the game needs are downloaded and verified, the runtime is hard-linked into the game folder, the icon is downloaded, shortcuts are created, and the game is recorded in its folder's `game.json`. If the catalog entry has `prefetch_assets`, the store then runs the game once in headless Chromium against its profile in the background (tracked in Downloads, desktop only) and writes `assets-prefetched.json` when done; the Settings → Downloads toggle can turn this off. On Android and iOS/iPadOS, installation stores only the catalog entry in `games/<Game>/game.json`; no Chromium runtime or extensions are downloaded, and games that need `extensions` are refused.

**Launch:** Linux and Windows Play/shortcuts run `webgames-store --launch <game-id>`, which starts a separate Chromium process with the game's extensions and profile. A flagged game whose asset pre-download is still pending waits for it to finish first (unless “Play game anyway without background asset download” is on); a failed pre-download or one for another game never blocks the launch, and the game downloads on first open instead. On Android and iOS/iPadOS, Play opens the game URL in a native full-screen WebView (`GameView.kt` on Android, a SwiftUI `fullScreenCover` on iOS) layered over the store, with a floating ✕ and zoom disabled; because it is a top-level load, frame-blocking sites work.

**Data folder layout** (under the per-OS data dir above):

| Path | Contents |
| --- | --- |
| `games/<Game>/` | `game.json`, icon; Linux/Windows also have `profile/`, hard-linked `runtime/`, optional per-game `extensions/`, and asset pre-download marker/lock files (`assets-prefetched.json`, `assets-prefetch-failed.json`, `assets-prefetch.lock`) |
| `runtime/<version>/` | Shared Chrome for Testing cache |
| `extensions/` | Extracted shared extensions, install markers, and the `.archives/` download cache |
| `catalog-cache.json` | Last fetched catalog (rendered instantly on startup) |
| `link-preview-cache.json` | Per-URL preview metadata cache (7-day TTL) |
| `catalog-sources.json`, `settings.json` | User configuration |
| `updates/`, `logs/` | Downloaded store installers; launcher error log |

## Development

Everything except the iOS shell builds locally on the laptop (and is published from there); GitHub
only builds the iOS app.

```bash
npm install                              # Tauri CLI for the desktop shell

# Desktop (Rust) — Windows + Linux
npm run dev                              # run the app in development
npm run build:appimage                   # Linux AppImage
npm run build:windows-cross              # Windows NSIS installer from Linux (or build:windows on Windows)
cargo test --manifest-path desktop/Cargo.toml
cargo check --manifest-path desktop/Cargo.toml --target x86_64-pc-windows-gnu

# Android (Kotlin)
npm run android:build                    # -> android/app/build/outputs/apk/release/app-release.apk

# Shared UI
node --check ui/main.js && node --check ui/bridge.js
```

The frontend is static (`ui/` — `index.html`, `bridge.js`, `main.js`, `styles.css`), so there is no
frontend bundler. `bridge.js` picks the shell: Tauri's `window.__TAURI__`, iOS's
`webkit.messageHandlers.wgs`, Android's `window.WGSAndroid`, or a read-only stub in a plain browser.
The desktop Rust profiles are tuned for fast builds while keeping release speed: `dev` uses
`opt-level = 0`, `release` uses `opt-level = 3`, `lto = false`, `codegen-units = 16`, stripped.

### Cross-compiling Windows from Linux

```bash
rustup target add x86_64-pc-windows-gnu
# Install mingw-w64 (x86_64-w64-mingw32-gcc, windres) and NSIS (makensis).
# Tauri looks for `makensis` on PATH, or set NSIS_PATH to its directory and
# NSISDIR to the NSIS data directory (needed by extracted/portable NSIS builds).
npm run build:windows-cross
```

Outputs: `desktop/target/x86_64-pc-windows-gnu/release/bundle/nsis/`.

### Releasing

Desktop and Android artifacts are compiled **locally on the laptop before anything is pushed**.
Codemagic (`codemagic.yaml`) compiles the iOS app and then adds its IPA to the same release, so the
release goes public right away and nobody waits for iOS.

1. **Bump first** — `npm run version:bump` updates `package.json`, `desktop/tauri.conf.json`,
   `desktop/Cargo.toml` + `Cargo.lock`, `android/app/build.gradle.kts` (`versionName`/`versionCode`)
   and `ios/project.yml` (marketing version / build number) together.
2. Commit, push `main`, then tag and push the tag: `git tag v<version> && git push origin v<version>`.
   The tag starts the Codemagic **iOS unsigned IPA** workflow (`codemagic.yaml`): XcodeGen →
   `xcodebuild archive` with `CODE_SIGNING_ALLOWED=NO` → unsigned `WebGames.Store.ipa`.
3. `npm run release:local` (`scripts/release-local.sh`) — builds the local shells and publishes them
   to the GitHub release for that tag immediately:
   - `npm run build:appimage` → `desktop/target/release/bundle/appimage/WebGames Store_<v>_amd64.AppImage`
   - `npm run build:windows-cross` → `desktop/target/x86_64-pc-windows-gnu/release/bundle/nsis/WebGames Store_<v>_x64-setup.exe`
     (needs `mingw-w64-gcc` and `makensis`; the installer uses the native 64-bit NSIS target,
     `bundle.windows.nsis.installerTarget = "amd64-unicode"`, so the x86 stubs are not required)
   - `npm run android:build` → `android/app/build/outputs/apk/release/app-release.apk`
   - creates the release if needed (`gh release create`) and uploads all three with `--clobber`

The Codemagic job uploads `WebGames.Store.ipa` to the same release when its build finishes (if the
release does not exist yet it creates it, then the local upload adds the other files) — the release
is public in the meantime. The desktop in-app updater sees the new version from the release's
`WebGames Store*` assets.

One-time Codemagic setup (web service, nothing installed locally): sign in at
<https://codemagic.io> with GitHub, add the `HKHOP/webgames-store` repository, pick
`codemagic.yaml` as the configuration, and add an environment variable group
`github_release` with a secret `GITHUB_TOKEN` (GitHub token with `repo` scope,
for example the output of `gh auth token`) so the job can upload the IPA.

To let `npm run release:local` trigger the Codemagic build directly, copy
`.env.example` to `.env` (gitignored, project root) and set `CODEMAGIC_API_TOKEN`
to the token from Codemagic → **Teams → Integrations → Codemagic API**. The
script sources `.env` and posts to the Codemagic Builds API for the current tag.

### Project layout

- `ui/` — the shared frontend: `index.html`, `styles.css`, `main.js`, and `bridge.js` (per-shell backend bridge)
- `desktop/` — the Rust Tauri app for Windows and Linux
  - `src/` — catalog (`catalog.rs`, `linkmeta.rs`), installs (`games.rs`, `runtime.rs`), launching
    (`launcher.rs`, `process.rs`), extensions (`extension_fetch.rs`, `game_extension.rs`,
    `adblock.rs`, `xframe.rs`), Discord presence, shortcuts/CLI, Tauri commands (`commands.rs`), updater
- `android/` — the Kotlin Android app (Gradle; `MainActivity.kt`, `Bridge.kt`, `StoreBackend.kt`, `GameView.kt`)
- `ios/` — the Swift/SwiftUI iOS app (`project.yml` + `Sources/`)
- `android-signing/webgames-store.jks` — Android sideload signing key
- `extensions/` — desktop extension archives (`versions.json` update manifest, `per-game/` archives)
- `catalog.json` — the public game catalog served from `main`
- `assets/icon.svg` — app icon source
- `codemagic.yaml` — Codemagic workflow: iOS unsigned IPA build (macOS) + attaching it to the GitHub release
- `scripts/release-local.sh` — local desktop/Android build + release upload (`npm run release:local`)

## License

MIT © HKHOP
