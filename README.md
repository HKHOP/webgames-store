# WebGames Store

A cross-platform (Windows + Linux) desktop store for web-based games, built with **Rust**, **Tauri v2**, and plain HTML/CSS/JS.

Games are listed in [`catalog.json`](catalog.json) in this public repository. The app fetches the catalog automatically on startup (with an offline cache), then loads each game link's own preview metadata (the Open Graph / Twitter Card image and description that chat apps like Discord and WhatsApp show for a shared link). Cover art and descriptions therefore come straight from the game page; updating the JSON updates the store listings for everyone.

## Features

- **Auto-updating catalog** fetched from `https://raw.githubusercontent.com/HKHOP/webgames-store/main/catalog.json`
- **Link-preview artwork and descriptions**: each game page is fetched to extract its preview image and description (Open Graph, Twitter Card, `meta description`, `image_src`), cached locally for 7 days. Fetched metadata is preferred; catalog `icon`, `preview`, and `description` values are only fallbacks if a page provides none. "Refresh catalog" re-fetches link previews too.
- **Game store pages** with name, fetched preview cover art, icon (catalog icon or preview image), and description
- **Per-game installs** under the user's app data folder (never system-wide):
  - Windows: `%LOCALAPPDATA%\WebGamesStore\games\<Game Name>\`
  - Linux: `~/.local/share/webgames-store/games/<Game Name>/`
- **Chrome for Testing runtime**:
  - Downloaded once into a shared cache (`.../runtime/<version>/`)
  - Each game folder gets its own hard-linked copy (`games/<Game Name>/runtime/`) so it is self-contained while sharing disk space with the cache
  - Automatically updated to the latest Stable version when a newer one is available (games are relinked and old cached versions are cleaned up)
  - Cache size can be inspected and cleaned from Settings
- **Per-game launcher** via the store executable: `webgames-store --launch <game-id>`
  - Desktop and app menu / Start Menu shortcuts are created on install and removed on uninstall
- **Isolated game data**: each game has its own `profile/` folder passed as Chromium's `--user-data-dir`
- **WebGPU + discrete GPU**:
  - Launches games with WebGPU and GPU rasterization enabled (`--enable-unsafe-webgpu`, `--ignore-gpu-blocklist`, `--enable-gpu-rasterization`, `--force-high-performance-gpu`)
  - Windows: registers a high-performance GPU preference (`GpuPreference=2`) for the store and each game's runtime executable in `HKCU\Software\Microsoft\DirectX\UserGpuPreferences`
  - Linux: uses NVIDIA PRIME render offload variables on NVIDIA systems, or `DRI_PRIME=1` for Mesa hybrid graphics; enables Vulkan on Linux
- **Store UI**: search, library, install/repair/uninstall, download progress, runtime update banner, settings with storage/runtime management

## Catalog format

Edit `catalog.json` in the repository root. Each entry needs an `id`, `name`, and the game's `url`; cover art and description are loaded from that URL's own link preview at runtime and cached locally in `link-preview-cache.json`. Optional `icon`, `preview`, and `description` fields act as fallbacks when a page does not expose preview metadata:

```json
{
  "schema_version": 1,
  "games": [
    {
      "id": "2048",
      "name": "2048",
      "url": "https://play2048.co/"
    }
  ]
}
```

| Field | Required | Notes |
| --- | --- | --- |
| `id` | yes | Unique slug, used by `--launch` and shortcuts |
| `name` | yes | Display name; also used for the game folder name (sanitized) |
| `url` | yes | `http(s)` URL of the web game; its link preview supplies cover art and description |
| `description` | no | Fallback description used only if the game page has none |
| `icon` | no | Fallback `http(s)` icon URL; defaults to the fetched preview image |
| `preview` | no | Fallback `http(s)` cover image URL; normally supplied by the game page's link preview |

## Development

Prerequisites:

- Rust (stable) and Node.js
- Linux: `webkit2gtk-4.1`, `gtk3`, and standard Tauri build dependencies
- Windows: WebView2 runtime (preinstalled on Windows 10/11)

```bash
npm install
npm run dev        # run in development
npm run build      # build release app
```

The frontend is static (`ui/`), so no frontend bundler step is needed.

## Cross-compiling Windows from Linux

The Windows executable can be built from Linux with the MinGW GNU toolchain:

```bash
rustup target add x86_64-pc-windows-gnu
# Install mingw-w64 (provides x86_64-w64-mingw32-gcc and windres)
cargo build --release --manifest-path src-tauri/Cargo.toml --target x86_64-pc-windows-gnu
```

Output: `src-tauri/target/x86_64-pc-windows-gnu/release/webgames-store.exe`

## How launching works

Shortcuts and the Play button run:

```text
webgames-store --launch <game-id>
```

The executable handles `--launch` before starting the Tauri GUI: it finds the installed game's `game.json`, launches the game's hard-linked Chromium runtime with `--app=<url>`, `--user-data-dir=<game>/profile`, and the WebGPU / discrete-GPU flags, then exits. If a launcher fails, the error is written to `<data folder>/logs/launcher.log`.

## License

MIT © HKHOP
