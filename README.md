# Laptop Setup

<p align="center">
  <img src="setup-tool/assets/logo/logo.png" alt="Laptop Setup logo" width="140" />
</p>

Standalone Windows utility (`~1.2 MB` single `.exe`) for inspecting installed software and running unattended setups on a fresh Windows installation, alongside personal workstation dotfiles.

## Download

**[LaptopSetup-v0.5.4-win-x64.exe](https://github.com/tientran19a5/laptop-setup/releases/download/v0.5.4/LaptopSetup-v0.5.4-win-x64.exe)**

Download and run the installer on Windows 10/11 (x64) to choose your destination folder, create Desktop & Start Menu shortcuts, and launch **Laptop Setup**. No external runtime required (if Edge WebView2 is missing on a stripped Windows 10 image, the binary offers an automatic bootstrapper prompt).

## Features

- **Sub-20ms Multi-Layer Detection**: Verifies real binaries on disk across Windows Uninstall Registry (`HKCU`/`HKLM`, 64-bit & 32-bit views), custom/standard installation directories (`C:\Installers`, `C:\Resources\Applications`, `%LOCALAPPDATA%\Programs`, `%ProgramFiles%`), and live Registry `PATH`. Extracts exact versions directly from `package.json` or PE `VS_FIXEDFILEINFO` (`version.dll`) without spawning target apps.
- **High-Density Dashboard**: Compact expandable list built for 20+ applications, with instant search (`/` or `Ctrl+F`), status filters (`All`, `Missing`, `Installed`), a global base directory setter, and a collapsible activity log.
- **Bilingual & Dual-Theme Interface**: Instant **English / Vietnamese (`EN` / `VI`)** language toggle and **Light / Dark** theme toggle (synced with the native Windows title bar and persisted in `%APPDATA%\laptop-setup\settings.json`, auto-detecting system locale and theme on first launch).
- **Sequential Batch Installation & Queue Controls**: Multi-select checkboxes open a confirmation modal showing destination folders before queueing apps one-by-one to prevent `msiexec`/`winget` lock collisions, with per-row and toolbar queue cancellation.
- **Outdated App Upgrade Detection**: Runs a read-only `winget upgrade` check on scan/rescan to flag installed apps with newer versions (`↑ vX.Y.Z`) and highlight the 1-click update button.
- **Silent Single & Batch Uninstall**: Uninstall individual installed apps or batch-uninstall checked apps sequentially through an in-app confirmation modal, trying `winget uninstall --silent` first and falling back to native AppX/MSI/Registry/EXE silent uninstallers with automatic UAC elevation when required.
- **Resilient Silent Installers**: Pins `winget` to `--source winget --force` to avoid `msstore` correlation failures, automatically cleans up empty auto-created folders if an install fails, and falls back to official vendor/GitHub mirrors with retry logic and live MB/percentage progress.
- **Tray-Aware Background Watchers**: Automatically slows background app scanning and update polling while hidden in the system tray, then refreshes immediately when reopened.
- **Verified In-Place Self-Update**: Downloads release builds from GitHub Releases with pure-Rust **SHA-256** verification against `SHA256SUMS.txt` (falling back to legacy `release/laptop-setup.exe` with Git blob SHA-1) and performs a 1-click atomic binary swap with UAC fallback.
- **Headless CLI Mode**: Pass `--check` to output current detection results as JSON.

## Supported Applications

| Application | Winget ID | Installer Type | Silent Configuration |
| :--- | :--- | :--- | :--- |
| **Visual Studio Code** | `Microsoft.VisualStudioCode` | Inno Setup (`.exe`) | Custom `/DIR`, `PATH` registration, `Open with Code` context menus |
| **Anki** | `Anki.Anki` | WiX (`.msi`) | Custom `INSTALLFOLDER`, latest `-win-x64.msi` GitHub release fallback |
| **Git** | `Git.Git` | Inno Setup (`.exe`) | Custom `/DIR`, `git config --global` (`user.name` & `user.email`) setup, latest `Git-*-64-bit.exe` GitHub release fallback |
| **Node.js (fnm)** | `fnm` | fnm-managed runtime | Prompts for a major, full, or LTS version and runs `fnm install --use <version>` |
| **fnm (Fast Node Manager)** | `Schniz.fnm` | WinGet-only portable | Installs the Node.js version manager, supports `.nvmrc` and `.node-version`, and configures the PowerShell profile |
| **pnpm** | `pnpm.pnpm` | WinGet-only portable | Installs pnpm and detects standalone installs and Corepack shims |
| **Windows Terminal** | `Microsoft.WindowsTerminal` | MSIX Bundle (`.msixbundle`) | PowerShell 7 default profile, `VSCode Dark Modern` theme, `GoogleSansCode Nerd Font`, custom starting folder (`%USERPROFILE%\dev`) |
| **PowerShell 7** | `Microsoft.PowerShell` | MSIX Bundle (`.msixbundle`) | Auto-adds Starship prompt initialization to `$PROFILE` (`Microsoft.PowerShell_profile.ps1`) |
| **Starship** | `Starship.Starship` | WiX (`.msi`) | Custom `APPLICATIONFOLDER`, latest `starship-x86_64-pc-windows-msvc.msi` GitHub release fallback |
| **Steam** | `Valve.Steam` | NSIS (`.exe`) | Custom `/S /D=<dir>`, official Steam CDN multi-mirror fallback |
| **Google Chrome** | `Google.Chrome` | WiX (`.msi`) | Official Google 64-bit Enterprise MSI silent fallback |
| **Antigravity App** | `Google.Antigravity` | NSIS (`.exe`) | Custom `/S /D=<dir>`, official Google x64 fallback |
| **Discord** | `Discord.Discord` | Vendor EXE | User-level install, official latest installer fallback |
| **Docker Desktop** | `Docker.DockerDesktop` | Vendor EXE | Quiet per-user install, official Docker installer fallback |
| **Embarcadero Dev-C++** | `Embarcadero.Dev-C++` | NSIS (`.exe`) | Custom `/S /D=<dir>`, latest GitHub release fallback |
| **NVIDIA App** | — | Vendor EXE | Official NVIDIA installer with automatic UAC elevation; requires compatible NVIDIA graphics hardware |
| **qBittorrent** | `qBittorrent.qBittorrent` | WinGet (`--location`) | Custom install folder; installs the current stable desktop client |
| **Telegram** | `Telegram.TelegramDesktop` | WinGet (`--location`) | Custom install folder; installs Telegram Desktop |
| **Zalo** | `VNGCorp.Zalo` | WinGet-only | Installs Zalo for Windows |
| **Bootstrap Studio** | — | NSIS (`.exe`) | Official installer; Bootstrap Studio license required for activation |
| **CrystalDiskInfo** | `CrystalDewWorld.CrystalDiskInfo` | WinGet (`--location`) | Custom install folder; installs CrystalDiskInfo |
| **VLC media player** | `VideoLAN.VLC` | WinGet (`--location`) | Custom install folder; installs VLC media player |
| **Google Drive** | `Google.GoogleDrive` | WinGet-only | Installs Google Drive for desktop |
| **MuMuPlayer** | — | Official interactive EXE | Opens the official MuMuPlayer setup and requests UAC when needed |
| **Foxit PDF Reader** | `Foxit.FoxitReader` | WinGet-only | Installs Foxit PDF Reader |
| **WinRAR** | `RARLab.WinRAR` | WinGet (`--location`) | Custom install folder; installs WinRAR (trial software) |
| **Obsidian** | `Obsidian.Obsidian` | NSIS (`.exe`) | Custom `/S /D=<dir>`, latest GitHub release fallback |


## CLI Usage

```powershell
.\release\laptop-setup.exe --check
```

## Repository Structure

- `release/laptop-setup.exe` — Synced Windows x64 binary for legacy raw self-update compatibility (versioned releases live on GitHub Releases).
- `setup-tool/` — Rust source (`tao` + `wry` WebView2 frontend, modular `src/{installer,ui,win32,frontend}/`).
- `.github/workflows/release.yml` — Automated Windows x64 build, SignPath signing, and GitHub Release pipeline.
- `settings.json`, `custom.css` — Personal Visual Studio Code configuration and styling.
- `LICENSE` — [MIT License](LICENSE).

## Adding Applications & Building

1. Add a new `AppSpec` entry to `APPS` in `setup-tool/src/catalog.rs`.
2. Bump `version` in `setup-tool/Cargo.toml` if publishing a new release.
3. Run tests and build the optimized binary:

```powershell
cargo clippy --manifest-path setup-tool/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path setup-tool/Cargo.toml
cargo build --release --manifest-path setup-tool/Cargo.toml
Copy-Item setup-tool\target\release\laptop-setup.exe release\laptop-setup.exe -Force
```

## Code Signing Policy & Privacy

- **Code Signing**: Free code signing for official CI releases is intended to be provided by [SignPath.io](https://signpath.io/), with certificates issued by the [SignPath Foundation](https://signpath.org/).
- **Team Roles**: Repository administration, code review, and release approval are managed by `@tientran19a5`.
- **Privacy**: This program does not collect telemetry or transfer personal data to any external server. Network requests are only performed to check for repository updates on GitHub or to download official software installers requested by the user.

## License

Licensed under the [MIT License](LICENSE).
