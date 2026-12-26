# WebGames Store

A cross-platform (Windows + Linux) desktop store for web-based games, built with **Rust**, **Tauri v2**, and plain HTML/CSS/JS.

Games are listed in [`catalog.json`](catalog.json) in this public repository. The app fetches the catalog automatically on startup (with an offline cache), then loads each game link's own preview metadata (the Open Graph / Twitter Card image and description that chat apps like Discord and WhatsApp show for a shared link). Cover art and descriptions therefore come straight from the game page; updating the JSON updates the store listings for everyone.

## Features

- **Auto-updating catalog** fetched from `https://raw.githubusercontent.com/HKHOP/webgames-store/main/catalog.json`
  - The cached catalog is shown immediately on startup, so the store opens without waiting for the network; the list then refreshes in the background and updates in place
- **Multiple catalog sources**: add or remove catalog links in Settings; games from every link are merged (duplicate ids keep the first entry)
- **Link-preview artwork and descriptions**: each game page is fetched to extract its preview image, web app icon, and description (Open Graph, Twitter Card, `meta description`, `image_src`, `<link rel="manifest">` icons, `<link rel="icon">`), cached locally for 7 days. Catalog `icon` and `preview` values are manual overrides and always win over fetched metadata; otherwise the PWA/manifest icon is preferred, then the page favicon. Catalog `description` is a fallback if a page provides none. Catalog refresh itself only downloads `catalog.json` (concurrently from all sources) and returns as soon as it is cached — link previews are then refreshed in the background when their 7-day cache expires, or on demand for a single game when its detail page opens. Non-square icon images are center-cropped to a square so launcher and taskbar icons look right.
- **Game store pages** with name, fetched preview cover art, PWA/favicon icon, and description
- **Per-game installs** under the user's app data folder (never system-wide):
  - Windows: `%LOCALAPPDATA%\WebGamesStore\games\<Game Name>\`
  - Linux: `~/.local/share/webgames-store/games/<Game Name>/`
- **Chrome for Testing runtime**:
  - Downloaded once into a shared cache (`.../runtime/<version>/`)
  - Each game folder gets its own hard-linked copy (`games/<Game Name>/runtime/`) so it is self-contained while sharing disk space with the cache
  - Automatically updated to the latest Stable version when a newer one is available (games are relinked and old cached versions are cleaned up)
  - Cache size can be inspected and cleaned from Settings; “Clear cache” wipes the catalog cache, link-preview cache, downloaded extension archives, and downloaded update installers (all re-downloadable) without touching installed games, their runtimes, settings, or catalog sources
- **Per-game ad blocking**: catalog entries can opt out with `"block_ads": false`; games with blocking enabled load the MV3 uBlock Origin Lite extension from the app data extension folder
- **uBlock Origin Lite**: the Chromium MV3 build is downloaded from this repository's `extensions/` folder (checksum-pinned, tracked in Downloads) during install/repair and unpacked into app data. Its default enabled rulesets block common ads and trackers. The extension is GPL-3.0; its license and upstream source revisions are included under `extensions/`.
- **Discord Rich Presence**: while a game is running, the launcher shows the catalog game name and artwork, with the current page title on the second line, and clears it when the game window closes. The game window title stays fixed to the catalog game name while pages navigate. Works whenever a local Discord client is running; if Discord is closed, games launch normally without presence.
- **Per-game launcher** via the `webgames-store` command: `webgames-store --launch <game-id>`
  - Links and popups that would open a new Chromium tab or window are intercepted and opened in the system default browser instead
  - Desktop and app menu / Start Menu shortcuts are created on install and removed on uninstall, using the game page's PWA or favicon icon
  - The game window's app id/class matches its desktop entry, so the game icon is also used in the titlebar and taskbar
  - Shortcuts invoke `webgames-store` from `PATH` rather than embedding the app's location; the app/installer registers the command, so moving the app does not break shortcuts
- **Isolated game data**: each game has its own `profile/` folder passed as Chromium's `--user-data-dir`; on Windows, a new profile is initialized headlessly before its first visible game launch
- **WebGPU + discrete GPU**:
  - Launches games with WebGPU and GPU rasterization enabled (`--enable-unsafe-webgpu`, `--ignore-gpu-blocklist`, `--enable-gpu-rasterization`, `--force-high-performance-gpu`)
  - Windows: registers a high-performance GPU preference (`GpuPreference=2`) for the store and each game's runtime executable in `HKCU\Software\Microsoft\DirectX\UserGpuPreferences`
  - Linux: uses NVIDIA PRIME render offload variables on NVIDIA systems, or `DRI_PRIME=1` for Mesa hybrid graphics; game windows run through XWayland (`--ozone-platform=x11`) with Vulkan enabled so WebGPU works on hybrid Intel/NVIDIA Wayland desktops (Chrome's native Wayland Vulkan/shared-image path fails across GPUs and leaves WebGPU canvases black)
  - Settings → Graphics (hybrid-graphics machines only, on by default): “Use Dedicated Graphics for Rendering” applies the discrete-GPU preference to the **store itself** (Windows registry preference / Linux PRIME offload for the store process, picked up on next launch). It never affects games, which always use the discrete GPU.
- **Downloads page**: Steam-style download manager in the sidebar with live percentage, bytes downloaded, speed, ETA, a 30-second speed graph, queue, total speed, and recent completed/failed history (each entry can be dismissed, or cleared all at once) for game installs, Chromium runtime downloads, and store updates
- **Store UI**: search, library, install/repair/uninstall, download progress, runtime update banner, settings with storage/runtime management; the store grid is lazy-loaded in batches as you scroll (already-loaded cards stay mounted, so scrolling back up does not reload or bounce)
- **Running-game detection**: the store scans system processes for each installed game's own Chromium runtime/profile on Linux and Windows. While a game is running, its Play button becomes **Close game** (even after closing and reopening the store, or launching from a desktop/Start Menu shortcut), and launching the same game again is refused until it is closed.
- **Updater**: Settings checks GitHub releases for a newer version (and a check runs quietly on startup, showing a notification when one is available). On Linux it downloads the new AppImage, starts it, and exits so the new version takes over; on Windows it runs the NSIS installer silently and reopens the app. A release marked forced (title contains “forced”, or notes contain `[forced]` / `forced-update` / `<!-- forced-update -->`) locks the store: a popup offers **Update now** / **Later**, and until updated, installing, repairing, and runtime downloads are blocked (a banner with Update now stays up) while playing and uninstalling keep working.
- **Installers**:
  - **Linux AppImage**: single-file bundle. On launch it installs itself to `~/Applications/WebGames_Store.AppImage` (replacing the previous copy, so running a new AppImage updates the installed version), registers `~/.local/bin/webgames-store` to launch that installed copy, adds `~/.local/bin` to your PATH (if needed), and installs the app-menu entry, Desktop shortcut, and multi-size icon under `~/.local/share`. The desktop entry and GTK app id both use `com.hkhop.webgamesstore`, so KDE/Wayland associates the window with the entry and shows the icon in the taskbar.
  - **Windows NSIS installer**: lightweight per-user installer (~4 MB, no admin required) that installs to `%LOCALAPPDATA%\WebGames Store`, adds the install directory to the user `PATH`, creates desktop and Start Menu shortcuts, and cleans up the `PATH` entry on uninstall. WebView2 uses the lightweight download bootstrapper (already present on Windows 10/11). The app also maintains a `webgames-store.cmd` shim in `%LOCALAPPDATA%\Microsoft\WindowsApps` so the command works even if the executable is moved.
- **App icon**: custom SVG source in [`assets/icon.svg`](assets/icon.svg), rendered to all platform icon formats with `npm run icon`.

## Install

Prebuilt installers are attached to [GitHub Releases](https://github.com/HKHOP/webgames-store/releases) for `v*` tags. You can also build them locally.

### Linux (AppImage)

```bash
chmod +x "WebGames Store_0.1.0_amd64.AppImage"
./"WebGames Store_0.1.0_amd64.AppImage"
```

Or build it locally with `npm run build` (output in `src-tauri/target/release/bundle/appimage/`). When an AppImage is launched, it copies itself to `~/Applications/WebGames_Store.AppImage`, and `webgames-store` becomes available on `PATH` (via `~/.local/bin/webgames-store`) and in your application menu. Running a newer AppImage replaces the installed copy and refreshes the wrapper, so the downloaded/built AppImage can be moved or deleted afterwards.

### Windows (NSIS installer)

Run `WebGames Store_0.1.0_x64-setup.exe` (output in `src-tauri/target/x86_64-pc-windows-gnu/release/bundle/nsis/` when cross-compiled, or `src-tauri/target/release/bundle/nsis/` on Windows). It installs per-user, adds `webgames-store` to `PATH`, and creates shortcuts.

## Catalog format

Edit `catalog.json` in the repository root. Each entry needs an `id`, `name`, and the game's `url`; cover art, icons, and descriptions are loaded from that URL's own link preview at runtime and cached locally in `link-preview-cache.json`. Optional `icon` and `preview` fields override the page artwork with your own links, `description` acts as a fallback when a page does not expose preview metadata, and `authors` lists the game's actual creator(s)/developer(s) shown as “Made by” on the game page:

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
| `url` | yes | `http(s)` URL of the web game; its page supplies cover art, app icon, and description |
| `description` | no | Fallback description used only if the game page has none |
| `icon` | no | Manual `http(s)` icon override, always used when set. Otherwise the page's PWA icon or favicon is used |
| `preview` | no | Manual `http(s)` cover image override, always used when set. Otherwise supplied by the game page's link preview |
| `block_ads` | no | Defaults to `true`; set to `false` for games that require ads or detect ad blockers |
| `embed` | no | Defaults to `false`; when `true`, launches `url` inside a full-viewport `<iframe>` served from a local `127.0.0.1` wrapper with COOP/COEP headers |
| `embed_sandbox` | no | Optional `sandbox` attribute value for embedded games |
| `embed_allow` | no | Optional `allow` permissions policy value for embedded games |
| `embed_referrer_policy` | no | Optional `referrerpolicy` attribute value for embedded games |
| `embed_ignore_x_frame` | no | Defaults to `false`; when `true` (with `embed: true`), downloads and caches the **Ignore X-Frame-Options** extension from this repository's `extensions/` folder (checksum-pinned, tracked in Downloads) into app data and loads it for the game profile. Supplemental static rules add `Cross-Origin-Resource-Policy: cross-origin` and `Cross-Origin-Embedder-Policy: credentialless` to `sub_frame` responses so the wrapped page loads and stays cross-origin isolated inside the local COOP/COEP iframe |
| `focus_iframe` | no | Defaults to `false`; opens the game page directly and loads a small content-script extension that starts the page's game iframe and hides the rest of the site chrome so the iframe fills the window. Useful for sites whose own top-level page provides COOP/COEP isolation |
| `extensions` | no | List of per-game Chrome extensions (`.zip`/`.crx`) that belong only to this game — see below |

Per-game `extensions` — a game can list several extensions; each entry needs a filesystem-safe `id` (unique within the game), an HTTPS `url` to a `.zip`/`.crx` archive containing a `manifest.json` at its root (a single wrapping folder is also accepted), and optionally a display `name`, a pinned `sha256`, and a `version`. Installing or repairing the game downloads them all (SHA-256 verified when pinned, tracked in Downloads) into that game's own `extensions/<id>/` folder; uninstalling the game deletes them with it, and removing an entry from the catalog prunes its downloaded copy on the next install/repair/update check. They are loaded only for that game's profile, never for other games, and never downloaded at launch — changing an entry's `url`/`sha256`/`version` in the catalog re-downloads it on the next install/repair or runtime-update check. Extension update detection covers both kinds: shared store extensions (uBlock Origin Lite, Ignore X-Frame-Options) resolve through the hosted `extensions/versions.json`, per-game ones through the catalog pins, and Settings → Chromium runtime flags pending extension updates while "Check & update" downloads them. Host them in this repository's `extensions/per-game/` folder like the shared extensions:

```json
"extensions": [
  {
    "id": "hide-site-ui",
    "name": "Hide Site UI",
    "url": "https://raw.githubusercontent.com/HKHOP/webgames-store/main/extensions/per-game/hide-site-ui.zip",
    "sha256": "…" ,
    "version": "1"
  }
]
```

## Development

Prerequisites:

- Rust (stable) and Node.js
- Linux: `webkit2gtk-4.1`, `gtk3`, and standard Tauri build dependencies
- Windows: WebView2 runtime (preinstalled on Windows 10/11)

```bash
npm install
npm run dev               # run in development
npm run build             # build native installer (AppImage on Linux, NSIS on Windows)
npm run build:appimage    # Linux AppImage
npm run build:windows     # Windows NSIS installer (on Windows)
npm run build:windows-cross  # Windows NSIS installer cross-compiled from Linux
npm run icon              # regenerate platform icons from assets/icon.svg
```

The frontend is static (`ui/`), so no frontend bundler step is needed. The Rust profiles are tuned for fast builds while keeping release runtime speed:

- `dev`: `opt-level = 0`, line-tables-only debug info, incremental.
- `release`: `opt-level = 3` (fast runtime), `lto = false`, `codegen-units = 16` (fast compile/link instead of slow full LTO), `panic = "abort"`, stripped.

## Cross-compiling Windows from Linux

The Windows executable and NSIS installer can be built from Linux with the MinGW GNU toolchain plus `makensis`:

```bash
rustup target add x86_64-pc-windows-gnu
# Install mingw-w64 (x86_64-w64-mingw32-gcc, windres) and NSIS (makensis)
# Tauri looks for `makensis` on PATH, or set NSIS_PATH to its directory and
# NSISDIR to the NSIS data directory (needed by extracted/portable NSIS builds).
npm run build:windows-cross
```

Outputs:
- `src-tauri/target/x86_64-pc-windows-gnu/release/webgames-store.exe`
- `src-tauri/target/x86_64-pc-windows-gnu/release/bundle/nsis/WebGames Store_0.1.0_x64-setup.exe`

CI builds both installers on GitHub Actions (see `.github/workflows/build.yml`), uploads them as artifacts, and for `v*` tags publishes them to GitHub Releases.

## How launching works

Shortcuts and the Play button run:

```text
webgames-store --launch <game-id>
```

`webgames-store` is resolved from `PATH` (the app/installer registers it). The executable handles `--launch` before starting the Tauri GUI: it finds the installed game's `game.json`, launches the game's hard-linked Chromium runtime with `--app=<url>`, `--user-data-dir=<game>/profile`, and the WebGPU / discrete-GPU flags, then waits for the game window to exit so it can keep the local embed wrapper and Discord Rich Presence alive. Clicking Play in the Store delegates to the same detached `--launch` process, so closing the Store does not end the game or its presence. The store detects running games by matching processes whose executable lives in the game's `runtime/` folder or whose command line uses its `profile/` folder, so it works across store restarts and shortcut launches; clicking **Close game** terminates those processes. If a launcher fails, the error is written to `<data folder>/logs/launcher.log`.

## License

MIT © HKHOP
