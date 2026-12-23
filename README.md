# WebGames Store

A cross-platform (Windows + Linux) desktop store for web-based games, built with **Rust**, **Tauri v2**, and plain HTML/CSS/JS.

Games are listed in [`catalog.json`](catalog.json) in this public repository. The app fetches the catalog automatically on startup (with an offline cache), so updating the JSON updates the store listings for everyone.

## Features

- **Auto-updating catalog** fetched from `https://raw.githubusercontent.com/HKHOP/webgames-store/main/catalog.json`
- **Game store pages** with catalog-provided name, icon, description, and preview screenshot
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

Edit `catalog.json` in the repository root. Every field is provided by the catalog (nothing is scraped):

```json
{
  "schema_version": 1,
  "games": [
    {
      "id": "2048",
      "name": "2048",
      "description": "Slide and merge numbered tiles to reach the 2048 tile.",
      "url": "https://play2048.co/",
      "icon": "https://raw.githubusercontent.com/HKHOP/webgames-store/main/catalog/images/2048-icon.png",
      "preview": "https://raw.githubusercontent.com/HKHOP/webgames-store/main/catalog/images/2048-preview.png"
    }
  ]
}
```

| Field | Required | Notes |
| --- | --- | --- |
| `id` | yes | Unique slug, used by `--launch` and shortcuts |
| `name` | yes | Display name; also used for the game folder name (sanitized) |
| `description` | no | Shown on cards and the game page |
| `url` | yes | `http(s)` URL of the web game |
| `icon` | yes | `http(s)` URL of the game's icon |
| `preview` | yes | `http(s)` URL of the preview screenshot |

Sample catalog images live in [`catalog/images/`](catalog/images/).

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
