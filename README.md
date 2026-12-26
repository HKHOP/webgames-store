# WebGames Store

A cross-platform (Windows + Linux) desktop store for web-based games, built with **Rust**, **Tauri v2**, and a plain HTML/CSS/JS frontend (no bundler).

Games are listed in [`catalog.json`](catalog.json) in this repository. The catalog only links to game pages — no game files are bundled or rehosted. The app fetches the catalog on startup, enriches each entry with that page's own link-preview metadata (preview image, icon, description), and installs games into isolated per-game folders that share a single downloaded Chromium runtime.

- **App id:** `com.hkhop.webgamesstore`
- **Runtime data:** `~/.local/share/webgames-store` on Linux, `%LOCALAPPDATA%\WebGamesStore` on Windows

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
- **Downloads page:** a Steam-style download manager with live percentage, bytes, speed, ETA, a 30-second speed graph, and completed/failed history for game installs, runtime downloads, extension downloads, and store updates.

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
- **Forced updates:** if a release title contains “forced” or its notes contain `[forced]`, `forced-update`, or `<!-- forced-update`, the store locks installs/repairs/runtime downloads behind an “Update now / Later” popup and a persistent banner (Play and Uninstall stay available) until the user updates. To force an update, put `<!-- forced-update -->` in that release's notes.

## Install

Prebuilt installers for the latest `v*` release are attached to [GitHub Releases](https://github.com/HKHOP/webgames-store/releases). You can also build them locally (see [Development](#development)).

### Linux (AppImage)

Download the AppImage, make it executable, and run it:

```bash
chmod +x WebGames_Store*.AppImage
./WebGames_Store*.AppImage
```

On first launch the AppImage installs itself to `~/Applications/WebGames_Store.AppImage` (running a newer AppImage later replaces that copy), registers the `webgames-store` command in `~/.local/bin` (adding it to your `PATH` if needed), and installs the application-menu entry, desktop shortcut, and icons under `~/.local/share`. The desktop entry and GTK app id are both `com.hkhop.webgamesstore`, so KDE/Wayland associates windows with the right icon. After the first run, the downloaded file can be moved or deleted.

Built locally, the AppImage lands in `src-tauri/target/release/bundle/appimage/`.

### Windows (NSIS installer)

Run the `WebGames Store*-setup.exe` from the release (or `src-tauri/target/release/bundle/nsis/` when built on Windows, `src-tauri/target/x86_64-pc-windows-gnu/release/bundle/nsis/` when cross-compiled). It is a per-user installer — no admin rights required — that installs to `%LOCALAPPDATA%\WebGames Store`, puts the install directory on the user `PATH`, creates desktop and Start Menu shortcuts, and removes the `PATH` entry on uninstall. The app also maintains a `webgames-store.cmd` shim in `%LOCALAPPDATA%\Microsoft\WindowsApps`, so the command keeps working even if the executable is moved.

### iOS and iPadOS

The iOS/iPadOS app uses the system WebKit webview and does not download Chromium or Chrome extensions. Installing a game saves its catalog entry locally; Play opens its URL in an in-app webview with a Back to store control. Games that prohibit framing with `X-Frame-Options` or CSP may not render in this view. This mobile path does not provide extension-based ad blocking, extensions, or separate game processes.

The iOS commands only exist in the macOS Tauri CLI (`tauri ios ...`), so builds are produced on the `ios-unsigned` job of `.github/workflows/build.yml` on a GitHub macOS runner. That job needs no Apple certificate or secrets: it creates the Xcode project with `tauri ios init` and builds with `tauri ios build --no-sign`, which archives without codesigning and packs an **unsigned** IPA. On tagged releases the IPA (`WebGames Store.ipa`) is attached to the GitHub release; every push/PR also uploads it as the `webgames-store-ios-unsigned-ipa` artifact.

Sideload that IPA with SideStore/AltStore (they sign it on-device with your Apple ID). Nothing is published to the App Store and no signing configuration is stored in the repository.

On a Mac with Xcode the same steps can be run locally:

```bash
npm run ios:init
npm run ios:dev
npm run ios:build
npm run ios:build:unsigned   # unsigned IPA for sideloading
```

`ios:init` creates the Tauri Xcode project under `src-tauri/gen/apple`; generated files are not checked in. The configured minimum OS version is iOS 15.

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

**Startup:** the cached catalog renders instantly (`load_cached_catalog`), then a background refresh fetches the JSON, caches it, syncs installed games' metadata, and returns — the store updates in place. Link previews for entries whose 7-day cache has expired refresh in a background pass (announced via a `catalog-enriched` event). Linux and Windows also check Chromium and extension updates; iOS/iPadOS skip that check. Opening a game whose preview/icon/description is still missing fetches just that page on demand.

**Install:** on Linux and Windows the Chromium runtime is resolved (latest stable, or the cached copy), extensions the game needs are downloaded and verified, the runtime is hard-linked into the game folder, the icon is downloaded, shortcuts are created, and the game is recorded in its folder's `game.json`. On iOS/iPadOS, installation stores only the game metadata and icon; no Chromium runtime or extensions are downloaded.

**Launch:** Linux and Windows Play/shortcuts run `webgames-store --launch <game-id>`, which starts a separate Chromium process with the game's extensions and profile. On iOS/iPadOS, Play loads the game URL in an in-app WebKit iframe, with a Back to store control; frame-blocking sites may not work there.

**Data folder layout** (under the per-OS data dir above):

| Path | Contents |
| --- | --- |
| `games/<Game>/` | `game.json`, icon; Linux/Windows also have `profile/`, hard-linked `runtime/`, and optional per-game `extensions/` |
| `runtime/<version>/` | Shared Chrome for Testing cache |
| `extensions/` | Extracted shared extensions, install markers, and the `.archives/` download cache |
| `catalog-cache.json` | Last fetched catalog (rendered instantly on startup) |
| `link-preview-cache.json` | Per-URL preview metadata cache (7-day TTL) |
| `catalog-sources.json`, `settings.json` | User configuration |
| `updates/`, `logs/` | Downloaded store installers; launcher error log |

## Development

Prerequisites: Rust (stable) and Node.js. On Linux you also need `webkit2gtk-4.1`, `gtk3`, and the usual Tauri build dependencies; on Windows, WebView2 (preinstalled on Windows 10/11).

```bash
npm install                              # install Tauri CLI
npm run dev                              # run the app in development
npm run build:appimage                   # Linux AppImage
npm run build:windows                    # Windows NSIS installer (on Windows)
npm run build:windows-cross              # Windows NSIS installer from Linux
npm run icon                             # regenerate platform icons from assets/icon.svg

cargo test --manifest-path src-tauri/Cargo.toml
node --check ui/main.js
cargo check --manifest-path src-tauri/Cargo.toml --target x86_64-pc-windows-gnu
```

The frontend is static (`ui/` — `index.html`, `main.js`, `styles.css`), so there is no frontend bundler to run. The Rust profiles are tuned for fast builds while keeping release speed: `dev` uses `opt-level = 0` with line-tables-only debug info and incremental compilation; `release` uses `opt-level = 3`, `lto = false`, `codegen-units = 16`, stripped.

To test the launcher without opening a window, run the built AppImage with `--launch __missing__` to register the `webgames-store` command, desktop entry, and icons. Launch an installed game with `webgames-store --launch <game-id>`.

### Cross-compiling Windows from Linux

The Windows executable and NSIS installer can be built from Linux with the MinGW GNU toolchain plus `makensis`:

```bash
rustup target add x86_64-pc-windows-gnu
# Install mingw-w64 (x86_64-w64-mingw32-gcc, windres) and NSIS (makensis).
# Tauri looks for `makensis` on PATH, or set NSIS_PATH to its directory and
# NSISDIR to the NSIS data directory (needed by extracted/portable NSIS builds).
npm run build:windows-cross
```

Outputs: `src-tauri/target/x86_64-pc-windows-gnu/release/webgames-store.exe` and the NSIS installer in `src-tauri/target/x86_64-pc-windows-gnu/release/bundle/nsis/`.

### Releasing

Bump the version and tag the release — the workflow builds both installers and publishes (or updates) the GitHub release for that tag, which is what the in-app updater sees:

```bash
npm run version:bump                     # updates package.json, tauri.conf.json, Cargo.toml, Cargo.lock
git tag v<version> && git push origin v<version>
```

### Project layout

- `ui/` — static frontend
- `src-tauri/src/` — Rust backend: catalog fetching/caching and link-preview enrichment (`catalog.rs`, `linkmeta.rs`), installs (`games.rs`, `runtime.rs`), launching (`launcher.rs`, `process.rs`), extensions (`extension_fetch.rs`, `game_extension.rs`, `adblock.rs`, `xframe.rs`, and the small built-in helper extensions), Discord presence (`discord.rs`), shortcuts and CLI registration (`shortcuts.rs`, `integration.rs`), the Tauri commands (`commands.rs`), and the self-updater (`updater.rs`)
- `extensions/` — repository-hosted extension archives (`versions.json` update manifest, `per-game/` archives)
- `catalog.json` — the public game catalog served from `main`
- `assets/icon.svg` — app icon source
- `.github/workflows/build.yml` — installer builds and GitHub releases

## License

MIT © HKHOP
