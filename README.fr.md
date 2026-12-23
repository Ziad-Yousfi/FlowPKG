<p align="center">
  <img src="assets/logo_readme.png" width="220" alt="FlowPKG logo">
</p>

<h1 align="center">FlowPKG (AeroPKG) — Visionneuse de fichiers de jeu</h1>

<p align="center">
  <a href="https://github.com/Ziad-Yousfi/FlowPKG/releases/latest"><img src="https://img.shields.io/github/v/release/Ziad-Yousfi/FlowPKG?label=release&color=0070d1" alt="Dernière version"></a>
  <a href="https://github.com/Ziad-Yousfi/FlowPKG/actions/workflows/release.yml"><img src="https://img.shields.io/github/actions/workflow/status/Ziad-Yousfi/FlowPKG/release.yml?label=build" alt="État du build"></a>
  <img src="https://img.shields.io/badge/license-MIT-green" alt="Licence MIT">
  <img src="https://img.shields.io/badge/Rust-2021-orange?logo=rust&logoColor=white" alt="Rust 2021">
  <img src="https://img.shields.io/badge/platforms-Windows%20%7C%20Linux%20%7C%20macOS-blue" alt="Systèmes : Windows, Linux, macOS">
</p>

**Language:** [English](README.md) | **Français**

# AeroPKG (FlowPKG) — Visionneuse de fichiers de jeu

AeroPKG (également connu sous le nom interne de FlowPKG) est une application de bureau écrite en **Rust** pour analyser et afficher les métadonnées de fichiers de jeu PlayStation, Nintendo, Sega Saturn et Xbox.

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

### 🎮 Plateformes prises en charge

La plateforme est reconnue d'après le contenu du fichier, pas son extension. Les ROM dans un `.zip` sont lues directement (256 Mo maximum).

| Plateforme | Formats |
| --- | --- |
| PS1, PS2 | `.bin/.cue`, `.iso`, `.img`, `.chd`, `.cso`, `.pbp` |
| PS3 | `.iso`, `.pkg`, dossier |
| PS4, PS5 | `.pkg`, `.ffpkg`, exFAT, zstd, dossier |
| PSP | `.iso`, `.cso`, `.pbp`, `.pkg` |
| NES, SNES, N64 | `.nes`, `.fds`, `.sfc`, `.smc`, `.z64`, `.v64`, `.n64` |
| Game Boy, Color, Advance, DS | `.gb`, `.gbc`, `.gba`, `.nds` |
| GameCube, Wii | `.iso`, `.gcm`, `.wbfs`, `.rvz`, `.wia`, `.ciso`, `.wad` |
| Wii U | `.wud`, `.wux`, `.wua`, `.rpx`, dossier |
| Switch | `.nsp`, `.nsz`, `.xci`, `.xcz`, `.nro` |
| Saturn | `.bin/.cue`, `.iso`, `.chd` |
| Xbox, Xbox 360 | `.iso`, `.xbe`, `.xex`, paquets STFS |
| Xbox One / Series X\|S | `.xvc`, `.msixvc`, `.msix`, `.appx` |

Rien n'est déchiffré : pour les formats chiffrés (Switch, Wii U, Xbox One / Series, PKG PS3), le titre vient souvent du nom du fichier et l'icône n'est pas toujours disponible.

**Logos personnalisés** : placez une image PNG `logos/<id>.png` à côté de l'exécutable pour remplacer l'emblème et le nom d'une plateforme. Identifiants : `ps1`, `ps2`, `ps3`, `ps4`, `ps5`, `psp`, `nes`, `snes`, `n64`, `gamecube`, `wii`, `wiiu`, `switch`, `gb`, `gbc`, `gba`, `ds`, `saturn`, `xbox`, `xbox360`, `xboxseries`.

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
* `chd` (images CHD), `jpeg-decoder` (icônes Switch)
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

L'exécutable est `target/release/flowpkg`. Passez un fichier `.pkg` en argument ou cliquez sur **Open game** :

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
* `src/game.rs` : Détection et lecture des fichiers de jeu de toutes les plateformes.
* `src/source.rs` : Accès aux images disque (fichier, CSO, CHD, ISO 9660, XDVDFS).
* `src/platform.rs` : Plateformes et emblèmes.
* `src/view.rs` : Affichage d'un jeu, commun aux deux interfaces.
* `src/sfo_parser.rs` : Parseur du format SFO interne (métadonnées clé/valeur).
* `assets/` : Logo, icônes, polices embarquées (Roboto, Apache 2.0) et entrée bureau Linux.
* `packaging/` : `Info.plist` macOS et manifeste Flatpak.

### 📝 Licence

Ce projet est distribué sous la licence **MIT**. N'hésitez pas à l'étudier, le modifier et le partager. Les polices Roboto embarquées sont sous licence Apache 2.0 (`assets/fonts/LICENSE.txt`).
