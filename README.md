<p align="center">
  <img src="assets/logo_readme.png" width="220" alt="FlowPKG logo">
</p>

<h1 align="center">FlowPKG (AeroPKG) — Game File Viewer</h1>

<p align="center">
  <a href="https://github.com/Ziad-Yousfi/FlowPKG/releases/latest"><img src="https://img.shields.io/github/v/release/Ziad-Yousfi/FlowPKG?label=release&color=0070d1" alt="Latest release"></a>
  <a href="https://github.com/Ziad-Yousfi/FlowPKG/actions/workflows/release.yml"><img src="https://img.shields.io/github/actions/workflow/status/Ziad-Yousfi/FlowPKG/release.yml?label=build" alt="Build status"></a>
  <img src="https://img.shields.io/badge/license-MIT-green" alt="MIT License">
  <img src="https://img.shields.io/badge/Rust-2021-orange?logo=rust&logoColor=white" alt="Rust 2021">
  <img src="https://img.shields.io/badge/platforms-Windows%20%7C%20Linux%20%7C%20macOS-blue" alt="Platforms: Windows, Linux, macOS">
</p>

**Language:** **English** | [Français](README.fr.md)

---

## English

AeroPKG (also known internally as FlowPKG) is a desktop application written in **Rust** to analyze and display metadata from PlayStation, Nintendo, Sega Saturn and Xbox game files.

It uses a dark interface inspired by the PS4 UI and extracts key information without loading entire large files into memory. It runs on Windows (native Win32 + GDI) as well as Linux and macOS (portable framebuffer interface with bundled fonts).

### ✨ Features

* **Optimized (streaming) reading**: Uses targeted file reads (seek + read) to process PKG files over 50 GB without saturating RAM.
* **Detailed `param.sfo` metadata extraction**:
  * Game title (`TITLE`) and Title ID (`TITLE_ID`)
  * App version and minimum required firmware version
  * Region code (CUSA, etc.)
  * Category and content type (Full game, Patch, DLC, Theme, etc.)
* **FPKG detection**: Determines whether the package is an official PKG or a Fake PKG (FPKG).
* **Icon extraction**: Loads and displays the internal `icon0.png` image from the package.
* **Animated "Flow" background**: PS4-style gradient, waves and floating particles.
* **Parameters table**: Full list of `param.sfo` entries with word wrap and scrolling.
* **Automatic updates (Windows)**: At startup, FlowPKG checks GitHub Releases. If a newer version exists, it asks the user and installs it automatically.
* **Command line**: Pass a `.pkg` file as an argument. Drag & drop is also supported on Windows.
* **Windows Explorer integration**: Context menu `.reg` files are provided.

### 🎮 Supported platforms

The platform is detected from the file contents, not its extension. ROMs inside a `.zip` are read directly (256 MB maximum).

| Platform | Formats |
| --- | --- |
| PS1, PS2 | `.bin/.cue`, `.iso`, `.img`, `.chd`, `.cso`, `.pbp` |
| PS3 | `.iso`, `.pkg`, folder |
| PS4, PS5 | `.pkg`, `.ffpkg`, exFAT, zstd, folder |
| PSP | `.iso`, `.cso`, `.pbp`, `.pkg` |
| NES, SNES, N64 | `.nes`, `.fds`, `.sfc`, `.smc`, `.z64`, `.v64`, `.n64` |
| Game Boy, Color, Advance, DS | `.gb`, `.gbc`, `.gba`, `.nds` |
| GameCube, Wii | `.iso`, `.gcm`, `.wbfs`, `.rvz`, `.wia`, `.ciso`, `.wad` |
| Wii U | `.wud`, `.wux`, `.wua`, `.rpx`, folder |
| Switch | `.nsp`, `.nsz`, `.xci`, `.xcz`, `.nro` |
| Saturn | `.bin/.cue`, `.iso`, `.chd` |
| Xbox, Xbox 360 | `.iso`, `.xbe`, `.xex`, STFS packages |
| Xbox One / Series X\|S | `.xvc`, `.msixvc`, `.msix`, `.appx` |

Nothing is decrypted: for encrypted formats (Switch, Wii U, Xbox One / Series, PS3 PKG), the title often comes from the file name and the icon is not always available.

**Custom logos**: put a PNG at `logos/<id>.png` next to the executable to replace a platform's emblem and name. IDs: `ps1`, `ps2`, `ps3`, `ps4`, `ps5`, `psp`, `nes`, `snes`, `n64`, `gamecube`, `wii`, `wiiu`, `switch`, `gb`, `gbc`, `gba`, `ds`, `saturn`, `xbox`, `xbox360`, `xboxseries`.

### 📦 Download

Get the latest version from the [Releases page](https://github.com/Ziad-Yousfi/FlowPKG/releases/latest):

| Platform | File |
| --- | --- |
| Windows (installer) | `FlowPKG_Setup.exe` |
| Windows (portable) | `FlowPKG.exe` |
| Linux (x86_64) | `FlowPKG-linux-x86_64.tar.gz` |
| Flatpak (x86_64) | `FlowPKG-x86_64.flatpak` |
| macOS (Intel / Apple Silicon) | `FlowPKG-macOS-x86_64.zip`, `FlowPKG-macOS-arm64.zip` |

### 🛠️ Build from source

#### Dependencies

* Rust (stable toolchain) — https://rustup.rs
* On Windows, a C linker:
  * **MSVC**: Visual Studio Build Tools with the "Desktop development with C++" workload (default Rust toolchain), or
  * **MinGW-w64 (x86_64)**: use the `stable-x86_64-pc-windows-gnu` toolchain.
* On Linux (X11):
  ```bash
  sudo apt-get install -y libx11-dev libxkbcommon-dev libwayland-dev libxcb1-dev
  ```

Rust crates are listed in `Cargo.toml`:
* `windows-sys` (Win32 window, GDI text, DIBSection, drag & drop, WinHTTP) — Windows only
* `minifb`, `fontdue`, `rfd` (window, text rendering, file dialog) — Linux, macOS and portable mode
* `chd` (CHD images), `jpeg-decoder` (Switch icons)
* `png` (PNG decoding for `icon0.png` and the app logo)

#### Windows: easy build (portable MinGW-w64, no admin rights)

The included script uses the MSVC toolchain if the Visual Studio C++ workload is installed. Otherwise it downloads a portable MinGW-w64 x86_64 toolchain once into `%LOCALAPPDATA%\flowpkg-tools`, installs the Rust GNU toolchain if needed, and builds with it:

```powershell
.\build.ps1
```

You can also double-click `build.cmd`. To build and then launch the app in one step:

```powershell
.\build.ps1 run
.\build.ps1 run path\to\game.pkg
```

Any other argument is passed to cargo:

```powershell
.\build.ps1 check
```

The executable is written to `target\release\flowpkg.exe`.

#### Windows: MSVC or manual MinGW-w64

1. Install Visual Studio Build Tools with the **Desktop development with C++** workload, then run `cargo build --release`.
2. Or install a 64-bit MinGW-w64 toolchain (for example w64devkit) and add its `bin` folder to `PATH`:
   ```bash
   rustup toolchain install stable-x86_64-pc-windows-gnu
   cargo +stable-x86_64-pc-windows-gnu build --release
   ```

#### Linux and macOS

```bash
cargo build --release
```

The executable is `target/release/flowpkg`. Pass a `.pkg` file as an argument or click **Open game**:

```bash
./target/release/flowpkg path/to/game.pkg
```

#### Flatpak

The Flatpak manifest is in `packaging/flatpak/com.flowpkg.FlowPKG.yml`. The GitHub Actions workflow builds a single-file bundle with `flatpak-builder`.

### 🚀 Continuous integration and releases

The workflow `.github/workflows/release.yml` runs on tags `v*` (for example `v1.0.0`) and on manual dispatch. It builds:

* Windows: `FlowPKG.exe` and `FlowPKG_Setup.exe` (Inno Setup)
* Linux: `FlowPKG-linux-x86_64.tar.gz`
* macOS: `FlowPKG-macOS-x86_64.zip` and `FlowPKG-macOS-arm64.zip` (`FlowPKG.app` bundle)
* Flatpak: `FlowPKG-x86_64.flatpak`

All files are attached to the GitHub Release for the tag. To publish a new version, update `version` in `Cargo.toml`, commit, then push a tag:

```bash
git tag v1.0.1
git push origin v1.0.1
```

### 🪟 Windows context menu ("Open with...")

1. Double-click `install_context_menu.reg` (open it first in a text editor and adjust paths to your executable).
2. To remove the context menu integration, use `uninstall_context_menu.reg`.

### 📂 Code architecture

* `src/main.rs`: Entry point. Selects the Windows or portable interface.
* `src/win_app.rs`: Native Windows interface (Win32 window, GDI text, DIBSection, event loop).
* `src/portable.rs`: Portable interface for Linux, macOS and the `portable` feature (minifb window, fontdue text, rfd file dialog).
* `src/updater.rs`: Update check and automatic installation via GitHub Releases (WinHTTP, Windows only).
* `src/render.rs`: Minimal-RAM 2D software rasterizer (animated "Flow" background, glass panels, vector icons, PNG decoding).
* `src/pkg_parser.rs`: Streaming binary parsing of the `.pkg` header, entry table, `param.sfo` and `icon0.png`.
* `src/game.rs`: Detects and reads game files from every platform.
* `src/source.rs`: Disc image access (file, CSO, CHD, ISO 9660, XDVDFS).
* `src/platform.rs`: Platforms and emblems.
* `src/view.rs`: Game view shared by both interfaces.
* `src/sfo_parser.rs`: Parser for the internal SFO format (key/value metadata).
* `assets/`: Logo, icons, bundled fonts (Roboto, Apache 2.0) and Linux desktop entry.
* `packaging/`: macOS `Info.plist` and Flatpak manifest.

### 📝 License

This project is distributed under the **MIT** license. Feel free to study it, modify it, and share it. Bundled Roboto fonts are under the Apache 2.0 license (`assets/fonts/LICENSE.txt`).
