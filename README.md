<p align="center">
  <img src="assets/logo_readme.png" width="220" alt="FlowPKG logo">
</p>

<h1 align="center">FlowPKG (AeroPKG) — PS4 Package Viewer</h1>

<p align="center">
  <a href="https://github.com/Ziad-Yousfi/FlowPKG/releases/latest"><img src="https://img.shields.io/github/v/release/Ziad-Yousfi/FlowPKG?label=release&color=0070d1" alt="Latest release"></a>
  <a href="https://github.com/Ziad-Yousfi/FlowPKG/actions/workflows/release.yml"><img src="https://img.shields.io/github/actions/workflow/status/Ziad-Yousfi/FlowPKG/release.yml?label=build" alt="Build status"></a>
  <img src="https://img.shields.io/badge/license-MIT-green" alt="MIT License">
  <img src="https://img.shields.io/badge/Rust-2021-orange?logo=rust&logoColor=white" alt="Rust 2021">
  <img src="https://img.shields.io/badge/platforms-Windows%20%7C%20Linux%20%7C%20macOS-blue" alt="Platforms: Windows, Linux, macOS">
</p>

**Language:** [English](#english) | [Français](#français)

---

## English

AeroPKG (also known internally as FlowPKG) is a desktop application written in **Rust** to analyze and display metadata from PlayStation 4 `.pkg` files.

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

The executable is `target/release/flowpkg`. Pass a `.pkg` file as an argument or click **Open PKG**:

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
* `src/sfo_parser.rs`: Parser for the internal SFO format (key/value metadata).
* `assets/`: Logo, icons, bundled fonts (Roboto, Apache 2.0) and Linux desktop entry.
* `packaging/`: macOS `Info.plist` and Flatpak manifest.

### 📝 License

This project is distributed under the **MIT** license. Feel free to study it, modify it, and share it. Bundled Roboto fonts are under the Apache 2.0 license (`assets/fonts/LICENSE.txt`).

---

## Français

AeroPKG (également connu sous le nom interne de FlowPKG) est une application de bureau écrite en **Rust** pour analyser et afficher les métadonnées des fichiers `.pkg` de PlayStation 4.

Elle utilise une interface sombre inspirée de l'interface PS4 et extrait les informations essentielles sans charger les fichiers volumineux en mémoire. Elle fonctionne sous Windows (Win32 natif + GDI), ainsi que sous Linux et macOS (interface portable avec polices embarquées).

### ✨ Fonctionnalités

* **Lecture optimisée (streaming)** : lectures ciblées (seek + read) pour traiter des fichiers PKG de plus de 50 Go sans saturer la RAM.
* **Extraction détaillée des métadonnées `param.sfo`** :
  * Titre du jeu (`TITLE`) et identifiant de titre (`TITLE_ID`)
  * Version de l'application et version minimale de firmware requise
  * Code de région (CUSA, etc.)
  * Catégorie et type de contenu (Jeu complet, Patch, DLC, Thème, etc.)
* **Détection FPKG** : détermine si le paquet est un PKG officiel ou un Fake PKG (FPKG).
* **Extraction d'icône** : charge et affiche l'image interne `icon0.png` du paquet.
* **Fond animé « Flow »** : dégradé, vagues et particules flottantes façon PS4.
* **Table Parameters** : liste complète des entrées `param.sfo` avec retour à la ligne et défilement.
* **Mises à jour automatiques (Windows)** : au démarrage, FlowPKG vérifie les releases GitHub. Si une version plus récente existe, elle demande à l'utilisateur puis l'installe automatiquement.
* **Ligne de commande** : passez un fichier `.pkg` en argument. Le glisser-déposer est aussi pris en charge sous Windows.
* **Intégration Windows Explorer** : fichiers `.reg` fournis pour le menu contextuel.

### 📦 Téléchargement

Récupérez la dernière version sur la [page Releases](https://github.com/Ziad-Yousfi/FlowPKG/releases/latest) :

| Système | Fichier |
| --- | --- |
| Windows (installateur) | `FlowPKG_Setup.exe` |
| Windows (portable) | `FlowPKG.exe` |
| Linux (x86_64) | `FlowPKG-linux-x86_64.tar.gz` |
| Flatpak (x86_64) | `FlowPKG-x86_64.flatpak` |
| macOS (Intel / Apple Silicon) | `FlowPKG-macOS-x86_64.zip`, `FlowPKG-macOS-arm64.zip` |

### 🛠️ Compilation depuis les sources

#### Dépendances

* Rust (toolchain stable) — https://rustup.rs
* Sous Windows, un éditeur de liens C :
  * **MSVC** : Visual Studio Build Tools avec la charge de travail « Développement Desktop en C++ » (toolchain Rust par défaut), ou
  * **MinGW-w64 (x86_64)** : utiliser la toolchain `stable-x86_64-pc-windows-gnu`.
* Sous Linux (X11) :
  ```bash
  sudo apt-get install -y libx11-dev libxkbcommon-dev libwayland-dev libxcb1-dev
  ```

Les crates Rust sont listés dans `Cargo.toml` :
* `windows-sys` (fenêtre Win32, texte GDI, DIBSection, glisser-déposer, WinHTTP) — Windows uniquement
* `minifb`, `fontdue`, `rfd` (fenêtre, rendu du texte, boîte de dialogue de fichier) — Linux, macOS et mode portable
* `png` (décodage PNG pour `icon0.png` et le logo de l'application)

#### Windows : compilation facile (MinGW-w64 portable, sans droits administrateur)

Le script fourni utilise la toolchain MSVC si la charge de travail C++ de Visual Studio est installée. Sinon, il télécharge une fois une toolchain MinGW-w64 x86_64 portable dans `%LOCALAPPDATA%\flowpkg-tools`, installe la toolchain Rust GNU si besoin, puis compile avec :

```powershell
.\build.ps1
```

Vous pouvez aussi double-cliquer sur `build.cmd`. Pour compiler puis lancer l'application en une seule étape :

```powershell
.\build.ps1 run
.\build.ps1 run chemin\vers\le\jeu.pkg
```

Tout autre argument est passé à cargo :

```powershell
.\build.ps1 check
```

L'exécutable est créé dans `target\release\flowpkg.exe`.

#### Windows : MSVC ou MinGW-w64 manuel

1. Installez Visual Studio Build Tools avec la charge de travail **Développement Desktop en C++**, puis lancez `cargo build --release`.
2. Ou installez une toolchain MinGW-w64 64 bits (par exemple w64devkit) et ajoutez son dossier `bin` au `PATH` :
   ```bash
   rustup toolchain install stable-x86_64-pc-windows-gnu
   cargo +stable-x86_64-pc-windows-gnu build --release
   ```

#### Linux et macOS

```bash
cargo build --release
```

L'exécutable est `target/release/flowpkg`. Passez un fichier `.pkg` en argument ou cliquez sur **Open PKG** :

```bash
./target/release/flowpkg chemin/vers/le/jeu.pkg
```

#### Flatpak

Le manifeste Flatpak se trouve dans `packaging/flatpak/com.flowpkg.FlowPKG.yml`. Le workflow GitHub Actions construit un bundle en un seul fichier avec `flatpak-builder`.

### 🚀 Intégration continue et releases

Le workflow `.github/workflows/release.yml` se lance sur les tags `v*` (par exemple `v1.0.0`) et manuellement. Il construit :

* Windows : `FlowPKG.exe` et `FlowPKG_Setup.exe` (Inno Setup)
* Linux : `FlowPKG-linux-x86_64.tar.gz`
* macOS : `FlowPKG-macOS-x86_64.zip` et `FlowPKG-macOS-arm64.zip` (bundle `FlowPKG.app`)
* Flatpak : `FlowPKG-x86_64.flatpak`

Tous les fichiers sont ajoutés à la release GitHub du tag. Pour publier une nouvelle version, modifiez `version` dans `Cargo.toml`, faites un commit, puis poussez un tag :

```bash
git tag v1.0.1
git push origin v1.0.1
```

### 🪟 Menu contextuel Windows (« Ouvrir avec... »)

1. Double-cliquez sur `install_context_menu.reg` (ouvrez-le d'abord dans un éditeur de texte et adaptez les chemins vers votre exécutable).
2. Pour désinstaller cette intégration, utilisez `uninstall_context_menu.reg`.

### 📂 Architecture du code

* `src/main.rs` : Point d'entrée. Choisit l'interface Windows ou l'interface portable.
* `src/win_app.rs` : Interface native Windows (fenêtre Win32, texte GDI, DIBSection, boucle d'événements).
* `src/portable.rs` : Interface portable pour Linux, macOS et la feature `portable` (fenêtre minifb, texte fontdue, dialogue de fichier rfd).
* `src/updater.rs` : Vérification des mises à jour et installation automatique via GitHub Releases (WinHTTP, Windows uniquement).
* `src/render.rs` : Rasterizer 2D logiciel ultra-léger en RAM (fond animé « Flow », panneaux verre, icônes vectorielles, décodage PNG).
* `src/pkg_parser.rs` : Parsing binaire streaming du header `.pkg`, de la table d'entrées, de `param.sfo` et de `icon0.png`.
* `src/sfo_parser.rs` : Parseur du format SFO interne (métadonnées clé/valeur).
* `assets/` : Logo, icônes, polices embarquées (Roboto, Apache 2.0) et entrée bureau Linux.
* `packaging/` : `Info.plist` macOS et manifeste Flatpak.

### 📝 Licence

Ce projet est distribué sous la licence **MIT**. N'hésitez pas à l'étudier, le modifier et le partager. Les polices Roboto embarquées sont sous licence Apache 2.0 (`assets/fonts/LICENSE.txt`).
