<p align="center">
  <b>English (EN)</b> · <a href="docs/README_RU.md">Русский (RU)</a>
</p>

<p align="center">
  <img src="assets/icon.png" width="128" alt="ProteWine logo">
</p>

<h1 align="center">ProteWine</h1>

<p align="center">
  Run Windows games and programs on Linux — without setting up Wine by hand.<br>
  Linux x86_64 (including Steam Deck) · Rust + JavaScript/Svelte · MIT License
</p>

<p align="center">
  <a href="https://github.com/hitman249/ProteWine/releases/latest"><b>Download</b></a> ·
  <a href="https://github.com/hitman249/ProteWine/issues">Report a problem</a> ·
  <a href="https://t.me/protewine">Telegram</a> ·
  <a href="https://lolka.gg/JDIg6US9V">Lolka</a> ·
  <a href="https://t.me/StartWine">StartWine</a> ·
  <a href="https://boosty.to/protewine">Boosty</a>
</p>

## What is ProteWine?

ProteWine is a portable program that helps you run Windows games and programs on Linux.

It takes care of the boring part: downloads a Wine or Proton build, creates a separate Windows-like environment, and launches your games from one simple menu. You do not need to be a Linux expert.

- ProteWine does not include games. You add your own games and programs.
- Steam is optional. ProteWine can download Proton builds straight from Valve's CDN, use Proton builds already installed by Steam, and create Steam shortcuts, but it works without Steam too.
- The program, settings, saves, installed games and the Windows environment live together in one folder next to the program. To move ProteWine to another computer, copy the whole folder.

## Requirements

- 64-bit Linux (`x86_64`). Steam Deck is supported.
- An internet connection on the first launch: ProteWine downloads the components it needs.
- A working graphics driver. Vulkan is recommended; OpenGL also works.
- A few gigabytes of free disk space for the Windows environment and games.

ProteWine is for Linux only. It does not run on Windows or macOS.

## Size and memory use

These figures are for the Rust build of ProteWine.

| What | Approximate size or memory |
|---|---|
| Download file (`start`, AppImage) | **about 9 MB** |
| Unpacked executable inside it | about 26 MB |
| Wine runner after unpacking | about 280 MB |
| Proton runner after unpacking | 1–2 GB |
| Steam runtime (`steamrt4`), used by every Wine and Proton build | about 700 MB |
| Windows environment after first setup | about 250–300 MB |
| ProteWine in the main menu | **about 200 MB of RAM** |

A typical Wine setup takes about 1.7 GB before games. A Proton setup with the same runtime can take about 3 GB. Games, saves and downloaded installers are extra.

The memory figure is for ProteWine itself. Wine, the game and the graphics driver add their own memory. The exact figure depends on the GPU driver and the animated background: on a software-rendered test system it was about 190–205 MB. Plan for at least 250 MB of free RAM to be comfortable.

## Installation

1. Open the [latest release](https://github.com/hitman249/ProteWine/releases/latest).
2. Download the file named `start`. This is the whole application in one file (an AppImage).
3. Put it in a new empty folder, for example `~/ProteWine`.
4. Make the file executable and run it.

```bash
chmod +x start
./start
```

`chmod +x` simply tells Linux that this file is a program.

### Quick command

```bash
mkdir -p ~/ProteWine && cd ~/ProteWine
curl -L https://github.com/hitman249/ProteWine/releases/latest/download/start -o start
chmod +x start
./start
```

On a Steam Deck, do this in Desktop Mode.

### First launch

On the first launch, ProteWine creates its folders and downloads what it needs: helper tools, a Wine build, the Steam runtime (`steamrt4`), and the files for the Windows environment. This can take several minutes, so keep the window open until the progress popup finishes.

After that, the main menu appears. Later launches are much faster and do not need to download everything again.

## How to add and run a game

1. In the main menu, open **Storage → Add game → Install file**.
2. Choose the game's installer (usually an `.exe` file).
3. When the installer asks where to install the game, choose `C:\Games`.
4. After installation, open **Storage → Add game → Import game link**. ProteWine will find the game's executable; choose it and press Enter to add the game to the list.
5. Open **Storage → Games**, select the game and press **Play**.

### Other ways to add games

- **Already have the game folder?** Use **Storage → Add game → Copy / Move / Symlink to existing game folder**, then **Import game link**. `Symlink` is best when you want to keep the game in its original location.
- **Installing from a disc image?** Use **Install file from disk image**. ProteWine supports `.iso`, `.nrg`, `.mdf`, `.img`, `.bin` and `.cue` images and mounts them with its built-in FUSE filesystem; ISO9660 (Rock Ridge, Joliet, zisofs) and UDF images are read directly.
- **Game creates a Windows shortcut (`.lnk`)?** Use **Import game link**: ProteWine finds shortcuts and executables automatically.
- **Need Windows components for a game?** Use **Prefix → Wine → Winetricks** to install things such as Visual C++ runtimes or other libraries into the Windows environment.

## What you can do in the menu

| Section | What it is for |
|---|---|
| **Storage** | Your games: play them, manage them, add new ones, exit the program |
| **Prefix** | Change the Wine/Proton build, install plugins, change settings, open Wine tools, reset the Windows environment |
| **Layers** | Save a prepared Windows environment and reuse it for other games |
| **Updates** | Update ProteWine itself and the graphics components DXVK (including DXVK-Sarek for Vulkan 1.2 and older and the async DXVK-SAO/DXVK-GPLALL variants), VKD3D Proton, D7VK and GXVK |

### Prefix

The `Prefix` section is where the Windows environment is configured:

- **Runner change** — choose a different Wine or Proton build. ProteWine can download builds from Kron4ek, Proton GE, WE Proton, Proton Anime, Proton RTSP, Proton EM, Proton CachyOS, DW Proton, Wineland Proton, Wine LG, Lutris, Wine Soda (Bottles Devs), StartWine (Proton GE, Proton EM, Wine Staging and Steam Proton) and Steam itself. Steam builds are fetched directly from Valve's content servers.
- **Plugins** — graphics translation (DXVK, VKD3D Proton, D7VK for Direct3D 3/5/6/7, GXVK for 3Dfx Glide, dgVoodoo2 for DirectDraw/Direct3D 8/9/Glide), Direct3D 8/9/10/11/12 behavior, FSR upscaling and sharpening, OptiScaler upscaling and frame generation, NVAPI, Esync/Fsync/NTSync, Mono/.NET, Gecko, GStreamer, Media Foundation, focus and mouse fixes, sound fixes and more. DXVK is installed directly from its GitHub releases; on Vulkan 1.2 and older ProteWine installs DXVK-Sarek from `pythonlover02/dxvk-sarek` instead. VKD3D Proton is also installed directly, from `HansKristian-Work/vkd3d-proton` releases: `x64/d3d12*.dll` go to `system32`, `x86/d3d12*.dll` to `syswow64`, and native overrides for `d3d12`/`d3d12core` are registered in Wine's `DllOverrides`. DXVK, D7VK and GXVK register their own DLL overrides the same way (`native,builtin`) when installed. NVAPI installs DXVK-NVAPI from `jp7677/dxvk-nvapi` (`nvapi.dll`, `nvapi64.dll`, `nvofapi64.dll` and the Vulkan Reflex layer in `<root>/bin/dxvk-nvapi/layer`); it is allowed on NVIDIA and other Vulkan drivers and registers `native,builtin` overrides. OptiScaler is installed from `optiscaler/OptiScaler` into the prefix only: its libraries, including AMD FidelityFX and Fakenvapi files, go to `C:\ProgramData\OptiScaler`, the original `dxgi.dll` is backed up and used as a proxy in `C:\ProgramData\OptiScaler\plugins`, and `OptiScaler.dll` replaces `system32\dxgi.dll` while `system32\OptiScaler.ini` points `OptiDllPath` and `Plugins\Path` into the prefix, so game folders are not modified (OptiScaler is x86-64 only and is skipped on 32-bit prefixes). dgVoodoo2 uses the Wine-compatible `NostalgiaRealm/dgVoodoo-Linux-Fix` build `2.87.8-r2`: fixed DirectDraw/Direct3D 8/9/Glide DLLs are installed into `system32`/`syswow64`, the original DLLs are backed up and restored when the plugin is disabled, the control panel is placed in `ProgramData\dgVoodoo2`, and the global `dgVoodoo.conf` lives in the user's `AppData\Roaming\dgVoodoo`; everything stays inside the prefix and works over Vulkan through DXVK on AMD, Intel and NVIDIA GPUs. Proton's `setup_prefix`/`setup_known_dlls` rewrites system DLLs on every `run`, so when plugin restore manifests exist ProteWine launches the command through a prefix-only WScript wrapper (`C:\ProgramData\ProteWine\plugin-launch.vbs`): it copies the saved plugin DLLs from `ProgramData\ProteWine\restore\*.txt` back into `system32`/`syswow64` after Proton setup and then starts the game; the Wine runner launches plugins directly. XInput (`sanjay900/xinputemu`): enables DirectInput/HID gamepads such as DualShock 4 and generic USB pads as XInput in Wine/Proton. The plugin writes WineBus `DisableHidraw=1`, `Enable SDL=1` and `Map Controllers=1` to the prefix registry (DualShock 4 and SDL-mapped pads are exposed by Wine's SDL backend in the XInput layout), and stores the x86/x64 emulator DLLs and `hidapi.dll` in `C:\ProgramData\ProteWine\xinput\payload` together with an `input_config.ini` template. On the first launch of each game it places small proxy shims `xinput1_1.dll`–`xinput1_4.dll` and `xinput9_1_0.dll` (from `<root>/bin/xinput-shim`, downloaded from the repository if missing) next to the executable (architecture is read from the PE header) with `native,builtin` overrides. The shims load the emulator from the prefix payload and never release it, so a game that calls `FreeLibrary` on xinput (for example Clickteam's XBOXGamepad extension) unloads only the shim and does not crash the emulator's background thread. The emulator proxies Wine's own XInput devices and handles other HID pads using the optional `input_config.ini` in the game's working directory (normally the executable's folder); original game DLLs are backed up and restored, and the registry values and DLLs are removed when the plugin is disabled. `DisableHidraw=1` hides raw hidraw access from Wine, so DualShock 4 touchpad/gyro and wheels or flight sticks use SDL instead. The DXVK item offers three modes: **Enable**, **Enable & Async** (async builds from `Digger1955/dxvk-sao` on Vulkan 1.2 and older or `Digger1955/dxvk-gplall` on Vulkan 1.3 and newer, picking the build variant that matches the CPU instruction sets) and **Disable**. Only one mode is stored, so both DXVK variants cannot be enabled at once.
- **Settings** — Windows version, background style, a system-information card in the top-right corner, automatic layer creation, menu navigation sounds, gamepad input remapping for games (**ProteWine Input**), and common fixes.
- **Wine** — Wine configuration and tools: **Config** opens `winecfg` to change Windows settings; **Registry** opens the built-in registry editor: browse HKLM/HKCU/HKCR/HKCC/HKU, edit string and DWORD values, create or delete subkeys and values (changes are applied by ProteWine's native Rust registry importer, without launching `regedit`); **Gamepad** opens `joy.cpl` to set up controllers; **Gamepad buttons** opens remapping for standard controls and stick axes: directions, L1/L2/L3, R1/R2/R3, A/B/X/Y, Start/Select/Guide, left/right stick clicks and Left/Right Stick X/Y tilts; pick a gamepad and an action and press a button or move a stick/trigger/axis to assign it. Several connected gamepads can be remapped independently, or the **Apply to all gamepads** toggle can assign one captured control to every connected gamepad that supports it, and any gamepad left unremapped keeps the default layout from RetroArch. The main menu can also be controlled with a connected gamepad: D-pad/left stick moves, the A/Cross button (or Start) confirms, B/Circle (or Select) goes back, L/R switches columns and pages through popup lists. Layouts come from the [libretro/retroarch-joypad-autoconfig](https://github.com/libretro/retroarch-joypad-autoconfig) project and are updated automatically. Remapped buttons and stick axes also work in games launched under Wine and Proton: ProteWine stores per-gamepad mappings in `data/configs/gamepads/mapping.json`, writes the resulting SDL mappings to `data/configs/gamepads/sdl_mappings.txt` (remapped gamepads with their custom bindings, unremapped gamepads with the default RetroArch layout, so two-player games can use two gamepads at once), passes that file via `SDL_GAMECONTROLLERCONFIG_FILE` (and on Wine 11+ forces the SDL backend for the gamepad via `Devices\<VID>/<PID>\Hidraw=0`), so Wine/Proton XInput and DirectInput receive the remapped controls. Legacy `WineBus\map` values are removed because Wine 10-12 crash in `sdl_bus_load_mappings` when reading registry mappings. Debug launches minimize ProteWine like Play launches do. When the window loses focus or is minimized, controllers are released; they reconnect on focus/restore. A tooltip in the bottom-left corner shows `Gamepad connected: <name>` / `Gamepad disconnected: <name>`. When `dgVoodooCpl.exe` exists in the prefix, an additional **dgVoodoo2** item opens the dgVoodoo2 control panel. **Winetricks** installs Windows components such as .NET (Mono), Gecko, GStreamer, Media Foundation and Visual C++ libraries.
- **Prefix reset** — deletes and recreates the Windows environment. Your games in `data/games` and your saves in `data/saves` stay in place.

Each game can also have its own settings, arguments, poster, icon and title. The **Storage → Manage** section changes these and creates desktop, menu or Steam shortcuts.

### Layers

Layers are useful when several games need the same Windows components. Install them once, save a layer, enable it, and reset the prefix: the new Windows environment will already include them. **Database** keeps saved layers so you can reuse them later. Each layer's action menu has **View**: it opens a file manager locked inside the layer folder, where you can browse the layer contents, open archives to inspect their entries and read text files inside them, and view or edit text files in the folder (saved changes keep the file's original encoding).

`Prefix → Settings → Auto Layers` (**Automatic creation of layers**, enabled by default) wraps every launch of a Windows `.exe`, `.msi`, `.bat` or `.cmd` program outside **Storage → Games**, including installers selected for **Install file from disk image**, the **Winetricks** installer and internal plugin installation in the same session mechanics: a `before` snapshot is taken, the program or plugin installer runs, an `after` snapshot is taken, and a layer is saved only when the comparison finds changes. A launch that changes nothing leaves no layer behind, and a failed snapshot never blocks the requested program. Each plugin installed from **Prefix → Plugins** (and from **Updates**) gets its own layer; versioned plugins such as DXVK, VKD3D Proton, D7VK, GXVK, NVAPI, OptiScaler, dgVoodoo2 and XInput are named `<plugin> <version>`, for example `DXVK 2.7.1`; Winetricks-based plugins without a stored version are named by plugin name. While Auto Layers is enabled, the manual **Layers → Add layer** item is hidden; disable the setting to start manual sessions again. Launching a game from **Storage → Games** never creates a layer.

`Prefix → Settings → Menu sounds` (**Sound effects when navigating the menu**, enabled by default) plays short UI sounds for Enter/OK (`enter`) and for moving through menu items (`select`), including gamepad navigation. The MP3 clips are embedded in the executable and played in ProteWine's own audio stream through PulseAudio/PipeWire (with an ALSA fallback). The default in-app volume is 50% (`soundVolume` in `settings.json`); the system volume is never changed. Set the item to **Disable** to turn the sounds off.

`Prefix → Settings → ProteWine Input` (**Apply gamepad button remapping in games (menu control stays enabled)**, enabled by default) controls game-side gamepad remapping. With **Enable**, ProteWine passes the SDL mappings for all connected gamepads (custom bindings for remapped pads and default RetroArch layouts for unremapped ones), forces the SDL backend on Wine 11+ and updates Steam shortcuts. With **Disable**, gamepad remapping in games is fully turned off: no SDL mapping file environment, no forced SDL backend and ProteWine's previous WineBus gamepad entries are removed, while gamepad control of the ProteWine menu and buttons remapping for the menu continue to work.

## What ProteWine can do

- Run Windows games and programs through Wine or Proton.
- Install games from `.exe` installers, disk images, shortcuts or existing folders.
- Find game executables automatically and add them to the game list.
- Use many different Wine/Proton builds and switch between them.
- Translate DirectX graphics and 3Dfx Glide to Vulkan with DXVK, VKD3D Proton, D7VK, GXVK and dgVoodoo2.
- Improve speed and compatibility with FSR upscaling, OptiScaler upscaling and frame generation, NVAPI emulation, Esync/Fsync/NTSync, and fixes for focus, mouse, sound and crash dialogs.
- Convert DirectInput/HID gamepads (DualShock 4, generic USB gamepads) into XInput in Wine and Proton with the XInput plugin.
- Install Windows components such as .NET (Mono), Gecko, GStreamer, Media Foundation and Visual C++ libraries through Winetricks.
- Keep separate settings for every game, including its own arguments and graphics options.
- Create desktop, application-menu and Steam shortcuts.
- Control the menu with a gamepad (evdev), with layouts compatible with RetroArch joypad-autoconfig and automatically synced from upstream; remap any standard button or stick axis to a physical button/axis independently for several gamepads, keep the default RetroArch layout for unremapped gamepads, and apply the mappings to Wine/Proton games through SDL mappings and `SDL_GAMECONTROLLERCONFIG_FILE` (game-side remapping can be disabled with **ProteWine Input** while menu control stays enabled).
- Search and page through popup lists: in lists without a search field, type letters to jump to the first item whose title starts with the query, or to the first substring match if none starts with it; matching is case-insensitive (the dark search block hides after 3 seconds or by Esc/back). Winetricks and Database keep their own case-insensitive search fields. Use Page Up / Page Down or gamepad L1/R1 for fast scrolling.
- Play short in-app menu sounds for Enter/OK and item navigation at 50% volume by default, without changing the system volume.
- Edit the Windows registry in a built-in editor without Wine's `regedit`.
- Keep downloads working behind provider blocks: a local SOCKS5 + automatic proxy discovery (HTTPS → HTTP → SOCKS5 → SOCKS4) with load balancing and failover.
- Save reusable layers of a prepared Windows environment and inspect or edit their files with the built-in layer viewer.
- Keep game saves in a separate folder, so resetting the Windows environment does not delete them.
- Update ProteWine itself and the graphics components from the `Updates` section.
- Choose one of 22 animated backgrounds for the main window (Breathe by default), or let ProteWine pick a random one on every launch.
- Scale the interface with the window: 1280×720 is the base layout, and larger windows and fullscreen on 1080p, 1440p and 2160p grow every element proportionally (1.5×, 2×, 3×) so it keeps the same percentage of the screen.

## Where your files are

Everything lives in the same folder as the program:

| Folder or file | What it is |
|---|---|
| `start` | The program itself |
| `bin` | Small helper tools used by ProteWine |
| `data/games` | Your games. Inside the Windows environment this folder looks like `C:\Games` |
| `data/configs` | App settings and per-game settings |
| `data/saves` | Game saves and the Windows user profile |
| `prefix` | The Windows environment |
| `wine` | The installed Wine or Proton build |
| `data/cache` | Temporary downloads and the update log |
| `data/logs` | Logs that help find out why something failed |
| `~/.local/share/ProteWine/layers` | Saved layers database. It lives outside the app folder |
| `~/.local/share/ProteWine/steamrt` | Steam runtime container (`steamrt4` or `steamrt4-arm64`) used to run every Wine and Proton build. It lives outside the app folder |

## Troubleshooting

**The app shows an error with `bwrap: setting up uid map: Permission denied`.**

This comes from the sandbox used by the Steam runtime. Run:

```bash
sudo chmod u+s /usr/bin/bwrap
```

**The window does not open, or graphics look broken.**

Try forcing OpenGL instead of Vulkan:

```bash
GPUI_WGPU_BACKENDS=gl ./start
```

**A game does not start.**

Check `data/logs`. Per-game environment settings are in `data/configs/games/<game folder>/.env`; you can edit that file if a game needs special options.

**A self-update did not finish.**

Check `data/cache/update.log`. ProteWine only offers an update when the release on GitHub is newer than the installed version.

**ProteWine stops with `Steam runtime steamrt4 не найден`.**

Every Wine and Proton build runs inside the Steam runtime `steamrt4`; without it the Windows environment cannot be created. Let ProteWine download the container, or place a ready one in `<app folder>/bin/steamrt4` or `~/.local/share/ProteWine/steamrt/steamrt4`. If the automatic download failed and Steam is installed, you can also run `steam steam://install/4183110`.

## What it is written in

ProteWine uses two languages:

- **Rust** — the core: the window, rendering, files, network, archives, processes and other heavy work. It is compiled into one small executable.
- **JavaScript with Svelte** — the interface and the game-setup logic. It runs inside QuickJS, a small JavaScript engine built into the program.

The window is drawn by GPUI, a Rust UI engine. There is no Electron and no Node.js at runtime: Node.js is only used while building the interface. That is why ProteWine is a single portable file of about 9 MB instead of a large framework installation.

Technical notes for developers are in [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) (currently in Russian).

## For developers

Requirements: Rust 1.97.1, Node.js/npm, Zig, and Linux `x86_64`. Node.js is only needed for the build. Zig compiles C/C++ code and links the binary against glibc 2.39 (Ubuntu 24.04), so builds do not depend on the host glibc version.

```bash
npm install
bash scripts/build-binary.sh     # builds dist/protewine
npm run build:appimage           # builds dist/appimage/protewine-x86_64.AppImage
npm run typecheck                # checks TypeScript and Svelte
```

## Community and support

- [GitHub Releases](https://github.com/hitman249/ProteWine/releases) — downloads and version history
- [GitHub Issues](https://github.com/hitman249/ProteWine/issues) — bug reports and questions
- [Telegram](https://t.me/protewine) — chat with other users
- [StartWine](https://t.me/StartWine) — community
- [Lolka](https://lolka.gg/JDIg6US9V) — community
- [Boosty](https://boosty.to/protewine) and [donations](https://boosty.to/protewine/donate) — support the project

## License

MIT License.
