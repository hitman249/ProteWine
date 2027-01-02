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

> ProteWine is for Linux only. It does not run on Windows or macOS.

## Size and memory use

These figures are for the Rust build of ProteWine.

| What | Approximate size or memory |
|---|---|
| Download file (`start`, AppImage) | **about 10 MB** |
| Unpacked executable inside it | about 28 MB |
| Wine runner after unpacking | about 280 MB |
| Proton runner after unpacking | 1–2 GB |
| Steam runtime (`steamrt4`), used by every Wine and Proton build | about 700 MB |
| Windows environment after first setup | about 250–300 MB |
| ProteWine in the main menu | **about 200 MB of RAM** |

A typical Wine setup takes about 1.7 GB before games. A Proton setup with the same runtime can take about 3 GB. Games, saves and downloaded installers are extra.

The memory figure is for ProteWine itself. Wine, the game and the graphics driver add their own memory. The exact figure depends on the GPU driver and the animated background: on a software-rendered test system it was about 190–205 MB.

Plan for at least 250 MB of free RAM to be comfortable.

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

> On a Steam Deck, do this in Desktop Mode.

### First launch

On the first launch, ProteWine creates its folders and downloads what it needs:

- helper tools;
- a Wine build;
- the Steam runtime (`steamrt4`);
- the files for the Windows environment.

This can take several minutes, so keep the window open until the progress popup finishes.

After that, the main menu appears. Later launches are much faster and do not need to download everything again.

## How to add and run a game

1. In the main menu, open **Storage → Add game → Install file**.
2. Choose the game's installer (usually an `.exe` file).
3. When the installer asks where to install the game, choose `C:\Games`.
4. After installation, open **Storage → Add game → Import game link**. ProteWine will find the game's executable; choose it and press Enter to add the game to the list.
5. Open **Storage → Games**, select the game and press **Play**.

### Other ways to add games

- **Already have the game folder?**
  - Use **Storage → Add game → Copy / Move / Symlink to existing game folder**, then **Import game link**.
  - `Symlink` is best when you want to keep the game in its original location.
- **Installing from a disc image?**
  - Use **Install file from disk image**.
  - ProteWine supports `.iso`, `.nrg`, `.mdf`, `.img`, `.bin` and `.cue` images and mounts them with its built-in FUSE filesystem.
  - ISO9660 (Rock Ridge, Joliet, zisofs) and UDF images are read directly.
- **Game creates a Windows shortcut (`.lnk`)?**
  - Use **Import game link**: ProteWine finds shortcuts and executables automatically.
- **Need Windows components for a game?**
  - Use **Prefix → Wine → Winetricks** to install things such as Visual C++ runtimes or other libraries into the Windows environment.

## What you can do in the menu

| Section | What it is for |
|---|---|
| **Storage** | Your games: play them, manage them, add new ones, exit the program |
| **Prefix** | Change the Wine/Proton build, install plugins, change settings, open Wine tools, reset the Windows environment |
| **Layers** | Save a prepared Windows environment and reuse it for other games |
| **Streaming** | Host a game session for up to four remote players or connect to a Host by invite code |
| **Updates** | Update ProteWine itself and the graphics components DXVK (including DXVK-Sarek for Vulkan 1.2 and older and the async DXVK-SAO/DXVK-GPLALL variants), VKD3D Proton, D7VK and GXVK |

### Prefix

The `Prefix` section is where the Windows environment is configured.

#### Runner

**Runner change** lets you choose a different Wine or Proton build. ProteWine can download builds from:

- Kron4ek
- Proton GE
- WE Proton
- Proton Anime
- Proton RTSP
- Proton EM
- Proton CachyOS
- DW Proton
- Wineland Proton
- Wine LG
- Lutris
- Wine Soda (Bottles Devs)
- StartWine (Proton GE, Proton EM, Wine Staging and Steam Proton)
- Steam itself — builds are fetched directly from Valve's content servers.

#### Plugins

Plugins extend the Windows environment and cover graphics translation to Vulkan, upscaling, API emulation, compatibility fixes and Windows components.

##### DirectX and graphics compatibility

- **DXVK** — translates Direct3D 8/9/10/11 to Vulkan.
  - **Source and installation:** installed directly from its GitHub releases. On Vulkan 1.2 and older, ProteWine installs DXVK-Sarek from `pythonlover02/dxvk-sarek` instead.
  - **Modes:** **Enable**, **Enable & Async**, and **Disable**.
  - **Async builds:** **Enable & Async** uses async builds from `Digger1955/dxvk-sao` on Vulkan 1.2 and older or `Digger1955/dxvk-gplall` on Vulkan 1.3 and newer, picking the build variant that matches the CPU instruction sets.
  - **Mode selection:** only one mode is stored, so both DXVK variants cannot be enabled at once.
  - **Wine integration:** registers its own DLL overrides (`native,builtin`) when installed.
- **VKD3D Proton** — translates Direct3D 12 to Vulkan.
  - **Source and installation:** installed directly from `HansKristian-Work/vkd3d-proton` releases.
  - **Files:** `x64/d3d12*.dll` go to `system32`; `x86/d3d12*.dll` go to `syswow64`.
  - **Wine integration:** native overrides for `d3d12`/`d3d12core` are registered in Wine's `DllOverrides`.
- **D7VK** — translates Direct3D 3/5/6/7 to Vulkan.
  - **Wine integration:** registers its own DLL overrides (`native,builtin`) when installed.
- **GXVK** — translates 3Dfx Glide to Vulkan.
  - **Wine integration:** registers its own DLL overrides (`native,builtin`) when installed.
- **dgVoodoo2** — translates DirectDraw, Direct3D 8/9 and 3Dfx Glide to Vulkan through DXVK.
  - **Source and installation:** uses the Wine-compatible `NostalgiaRealm/dgVoodoo-Linux-Fix` build `2.87.8-r2`.
  - **Files:** fixed DirectDraw/Direct3D 8/9/Glide DLLs are installed into `system32`/`syswow64`. The control panel is placed in `ProgramData\dgVoodoo2`, and the global `dgVoodoo.conf` lives in the user's `AppData\Roaming\dgVoodoo`.
  - **Wine integration:** the original DLLs are backed up and restored when the plugin is disabled. Everything stays inside the prefix and works over Vulkan through DXVK on AMD, Intel and NVIDIA GPUs.

##### Upscaling and frame generation

- **FSR** — upscaling and sharpening.
- **OptiScaler** — upscaling and frame generation.
  - **Source and installation:** installed from `optiscaler/OptiScaler` into the prefix only.
  - **Files:** its libraries, including AMD FidelityFX and Fakenvapi files, go to `C:\ProgramData\OptiScaler`. The original `dxgi.dll` is backed up and used as a proxy in `C:\ProgramData\OptiScaler\plugins`, and `OptiScaler.dll` replaces `system32\dxgi.dll`.
  - **Configuration:** `system32\OptiScaler.ini` points `OptiDllPath` and `Plugins\Path` into the prefix, so game folders are not modified.
  - **Limitations:** OptiScaler is x86-64 only and is skipped on 32-bit prefixes.

##### NVIDIA API and additional graphics features

- **NVAPI** — installs DXVK-NVAPI from `jp7677/dxvk-nvapi`.
  - **Files:** `nvapi.dll`, `nvapi64.dll`, `nvofapi64.dll` and the Vulkan Reflex layer in `<root>/bin/dxvk-nvapi/layer`.
  - **Integration:** allowed on NVIDIA and other Vulkan drivers and registers `native,builtin` overrides.

##### Compatibility fixes and synchronization

- **Esync/Fsync/NTSync** — synchronization options.
- **Focus, mouse, sound and crash-dialog fixes** — compatibility fixes for focus, mouse, sound and crash dialogs.
- Additional compatibility fixes and plugins are available in the menu.

##### Windows components and multimedia libraries

The available components and multimedia plugins are:

- **Mono/.NET**
- **Gecko**
- **GStreamer**
- **Media Foundation**

##### Input, controllers and other fixes

- **XInput** (`sanjay900/xinputemu`) — enables DirectInput/HID gamepads such as DualShock 4 and generic USB pads as XInput in Wine/Proton.
  - **Registry:** writes WineBus `DisableHidraw=1`, `Enable SDL=1` and `Map Controllers=1` to the prefix registry. DualShock 4 and SDL-mapped pads are exposed by Wine's SDL backend in the XInput layout.
  - **HID behavior:** `DisableHidraw=1` hides raw hidraw access from Wine, so DualShock 4 touchpad/gyro and wheels or flight sticks use SDL instead.
  - **Payload:** stores the x86/x64 emulator DLLs and `hidapi.dll` in `C:\ProgramData\ProteWine\xinput\payload` together with an `input_config.ini` template.
  - **Game launch shims:** on the first launch of each game it places small proxy shims `xinput1_1.dll`–`xinput1_4.dll` and `xinput9_1_0.dll` next to the executable (architecture is read from the PE header) with `native,builtin` overrides. The shims come from `<root>/bin/xinput-shim` (downloaded from the repository if missing).
  - **Shim behavior:** the shims load the emulator from the prefix payload and never release it, so a game that calls `FreeLibrary` on xinput (for example Clickteam's XBOXGamepad extension) unloads only the shim and does not crash the emulator's background thread.
  - **Emulator behavior:** the emulator proxies Wine's own XInput devices and handles other HID pads using the optional `input_config.ini` in the game's working directory (normally the executable's folder).
  - **Disable:** the original game DLLs are backed up and restored, and the registry values and DLLs are removed when the plugin is disabled.

##### Running plugins under Proton

- Proton's `setup_prefix`/`setup_known_dlls` rewrites system DLLs on every `run`.
- When plugin restore manifests exist, ProteWine launches the command through a prefix-only WScript wrapper (`C:\ProgramData\ProteWine\plugin-launch.vbs`).
- The wrapper copies the saved plugin DLLs from `ProgramData\ProteWine\restore\*.txt` back into `system32`/`syswow64` after Proton setup and then starts the game.
- The Wine runner launches plugins directly.

#### Settings

`Prefix → Settings` configures the Windows environment and ProteWine behavior:

- **Windows version** — sets the Windows version used by the prefix.
- **Background style** — selects the main-window background.
- **System-information card** — shows a system-information card in the top-right corner.
- **Auto Layers** — controls automatic layer creation.
- **Menu sounds** — controls in-app menu sound effects.
- **ProteWine Input** — controls gamepad button remapping in games.
- **Common fixes** — applies common compatibility fixes.

##### Auto Layers

`Prefix → Settings → Auto Layers` (**Automatic creation of layers**, enabled by default) controls automatic snapshots of the Windows environment.

- **Purpose:** automatically save Windows environment changes as layers.
- **Modes:** enabled by default; disable the setting to turn automatic layer creation off.
- **When enabled:** every launch of a Windows `.exe`, `.msi`, `.bat` or `.cmd` program outside **Storage → Games** runs in session mechanics and can automatically create a layer. The manual **Layers → Add layer** item is hidden.
- **When disabled:** no automatic layers are created, and the manual **Layers → Add layer** item is available again for manual sessions.

See [Layers](#layers) for the snapshot mechanics and plugin-layer details.

##### Menu sounds

`Prefix → Settings → Menu sounds` (**Sound effects when navigating the menu**, enabled by default) controls short UI sounds.

- **Purpose:** play short UI sound effects for Enter/OK and menu navigation.
- **Modes:** enabled by default; select **Disable** to turn the sounds off.
- **When enabled:** plays short UI sounds for Enter/OK (`enter`) and for moving through menu items (`select`), including gamepad navigation. The MP3 clips are embedded in the executable and played in ProteWine's own audio stream through PulseAudio/PipeWire (with an ALSA fallback). The default in-app volume is 50% (`soundVolume` in `settings.json`); the system volume is never changed.
- **When disabled:** menu sounds are not played.

##### ProteWine Input

`Prefix → Settings → ProteWine Input` (**Apply gamepad button remapping in games (menu control stays enabled)**, enabled by default) controls game-side gamepad remapping.

- **Purpose:** apply gamepad button remapping in games while keeping menu control enabled.
- **Modes:** **Enable** and **Disable**; enabled by default.
- **When enabled:** ProteWine passes the SDL mappings for all connected gamepads (custom bindings for remapped pads and default RetroArch layouts for unremapped ones), forces the SDL backend on Wine 11+ and updates Steam shortcuts.
- **When disabled:** gamepad remapping in games is fully turned off: no SDL mapping file environment, no forced SDL backend, and ProteWine's previous WineBus gamepad entries are removed. Gamepad control of the ProteWine menu and buttons remapping for the menu continue to work.

#### Wine tools

`Prefix → Wine` provides Wine configuration and tools:

- **Config** — opens `winecfg` to change Windows settings.
- **Registry** — opens the built-in registry editor:
  - browse HKLM/HKCU/HKCR/HKCC/HKU;
  - edit string and DWORD values;
  - create or delete subkeys and values;
  - changes are applied by ProteWine's native Rust registry importer, without launching `regedit`.
- **Gamepad** — opens `joy.cpl` to set up controllers.
- **Gamepad buttons** — opens remapping for standard controls and stick axes.
- **Winetricks** — installs Windows components such as .NET (Mono), Gecko, GStreamer, Media Foundation and Visual C++ libraries.
- **dgVoodoo2** (conditional) — when `dgVoodooCpl.exe` exists in the prefix, an additional **dgVoodoo2** item opens the dgVoodoo2 control panel.

##### Gamepad buttons

`Prefix → Wine → Gamepad buttons` opens gamepad remapping for standard controls and stick axes.

**Controller setup**

- **Remappable actions:** directions, L1/L2/L3, R1/R2/R3, A/B/X/Y, Start/Select/Guide, left/right stick clicks and Left/Right Stick X/Y tilts.
- **Assignment:** pick a gamepad and an action, then press a button or move a stick/trigger/axis to assign it.

**Applying layouts**

- Layouts come from the [libretro/retroarch-joypad-autoconfig](https://github.com/libretro/retroarch-joypad-autoconfig) project and are updated automatically.
- Any gamepad left unremapped keeps the default layout from RetroArch.
- Per-gamepad mappings are stored in `data/configs/gamepads/mapping.json`.
- ProteWine writes the resulting SDL mappings to `data/configs/gamepads/sdl_mappings.txt`: remapped gamepads get their custom bindings, and unremapped gamepads get the default RetroArch layout.

**Multiple controllers**

- Several connected gamepads can be remapped independently.
- The **Apply to all gamepads** toggle can assign one captured control to every connected gamepad that supports it.
- Any gamepad left unremapped keeps the default layout from RetroArch.
- Because unremapped gamepads also get their layout in `sdl_mappings.txt`, two-player games can use two gamepads at once.

**Menu control with a gamepad**

The main menu can also be controlled with a connected gamepad (evdev):

- D-pad/left stick moves.
- The A/Cross button (or Start) confirms.
- B/Circle (or Select) goes back.
- L/R switches columns and pages through popup lists.

**Passing remapped buttons to Wine/Proton**

- Remapped buttons and stick axes work in games launched under Wine and Proton.
- ProteWine passes `sdl_mappings.txt` via `SDL_GAMECONTROLLERCONFIG_FILE`, so Wine/Proton XInput and DirectInput receive the remapped controls.
- On Wine 11+ ProteWine forces the SDL backend for the gamepad via `Devices\<VID>/<PID>\Hidraw=0`.

**SDL compatibility and technical details**

- Legacy `WineBus\map` values are removed because Wine 10-12 crash in `sdl_bus_load_mappings` when reading registry mappings.
- Layouts are synchronized automatically from upstream RetroArch configs.
- When the window loses focus or is minimized, controllers are released; they reconnect on focus/restore.
- A tooltip in the bottom-left corner shows `Gamepad connected: <name>` / `Gamepad disconnected: <name>`.
- Debug launches minimize ProteWine like Play launches do.

#### Prefix reset

**Prefix reset** deletes and recreates the Windows environment.

- Your games in `data/games` and your saves in `data/saves` stay in place.

### Per-game settings

Each game can also have its own settings, arguments, poster, icon and title.

The **Storage → Manage** section changes these and creates desktop, menu or Steam shortcuts.

**Storage → Manage → Change work dir** selects the working directory for the game inside `data/games`. If Work Dir is not set, the directory containing the executable is used. ProteWine changes into this directory before launching the game.

Per-game **Storage → Manage → Settings** also selects the Direct3D backend:

- **Direct3D 8/9/10/11** — **DXVK** or **OpenGL**.
- **Direct3D 12** — **VKD3D Proton** or **VKD3D**.

### Layers

#### What layers are for

Layers are useful when several games need the same Windows components: a layer saves a prepared Windows environment so those components can be reused.

#### Creating and using layers

1. With Auto Layers disabled, start a manual session from **Layers → Add layer** (see below).
2. Install the required Windows components or prepare the environment while the session is active.
3. Save the session as a layer from **Layers → Add layer**.
4. Enable the layer.
5. Reset the prefix: the new Windows environment will already include the saved layer.

#### Database

**Database** keeps saved layers so you can reuse them later.

#### View

Each layer's action menu has **View**:

- It opens a file manager locked inside the layer folder.
- You can browse the layer contents.
- You can open archives to inspect their entries and read text files inside them.
- You can view or edit text files in the folder; saved changes keep the file's original encoding.

#### Automatic creation of layers

`Prefix → Settings → Auto Layers` (**Automatic creation of layers**, enabled by default) wraps every launch of a Windows `.exe`, `.msi`, `.bat` or `.cmd` program outside **Storage → Games** in the same session mechanics, including:

- installers selected for **Install file from disk image**;
- the **Winetricks** installer;
- internal plugin installation.

The mechanics are:

1. A `before` snapshot is taken.
2. The program or plugin installer runs.
3. An `after` snapshot is taken.
4. A layer is saved only when the comparison finds changes.

A launch that changes nothing leaves no layer behind, and a failed snapshot never blocks the requested program.

Launching a game from **Storage → Games** never creates a layer.

#### Automatic layers for plugins and installers

- Each plugin installed from **Prefix → Plugins** (and from **Updates**) gets its own layer.
- Versioned plugins such as DXVK, VKD3D Proton, D7VK, GXVK, NVAPI, OptiScaler, dgVoodoo2 and XInput are named `<plugin> <version>`, for example `DXVK 2.7.1`.
- Winetricks-based plugins without a stored version are named by plugin name.
- While Auto Layers is enabled, the manual **Layers → Add layer** item is hidden; disable the setting to start manual sessions again.

## What ProteWine can do

### Game installation and management

- Run Windows games and programs through Wine or Proton.
- Install games from `.exe` installers, disk images, shortcuts or existing folders.
- Find game executables automatically and add them to the game list.
- Keep separate settings for every game, including its own arguments, graphics options, poster, icon and title.

### Wine and Proton

- Use many different Wine/Proton builds and switch between them.

### Graphics and compatibility

- Translate DirectX graphics and 3Dfx Glide to Vulkan with DXVK, VKD3D Proton, D7VK, GXVK and dgVoodoo2.
- Improve speed and compatibility with FSR upscaling, OptiScaler upscaling and frame generation, NVAPI emulation, Esync/Fsync/NTSync, and fixes for focus, mouse, sound and crash dialogs.
- Install Windows components such as .NET (Mono), Gecko, GStreamer, Media Foundation and Visual C++ libraries through Winetricks.

### Gamepad and input

- Convert DirectInput/HID gamepads (DualShock 4, generic USB gamepads) into XInput in Wine and Proton with the XInput plugin.
- Control the menu with a gamepad (evdev), with RetroArch-compatible layouts and per-gamepad remapping (see [Gamepad buttons](#gamepad-buttons)).
- Apply remapped buttons and stick axes to Wine/Proton games via SDL mappings; game-side remapping can be disabled with **ProteWine Input** while menu control stays enabled.

### Configuration and customization

- Edit the Windows registry in a built-in editor without Wine's `regedit`.
- Search and page through popup lists:
  - in lists without a search field, type letters to jump to the first item whose title starts with the query, or to the first substring match if none starts with it;
  - matching is case-insensitive;
  - the dark search block hides after 3 seconds or by Esc/back;
  - Winetricks and Database keep their own case-insensitive search fields;
  - use Page Up / Page Down or gamepad L1/R1 for fast scrolling.
- Play short in-app menu sounds for Enter/OK and item navigation (configured in **Prefix → Settings → Menu sounds**).
- Choose one of 22 animated backgrounds for the main window (Breathe by default), or let ProteWine pick a random one on every launch.
- Scale the interface with the window:
  - 1280×720 is the base layout;
  - larger windows and fullscreen on 1080p, 1440p and 2160p grow every element proportionally (1.5×, 2×, 3×), so it keeps the same percentage of the screen.

### System integration

- Create desktop, application-menu and Steam shortcuts.
- Keep downloads working behind provider blocks: a local SOCKS5 + automatic proxy discovery (HTTPS → HTTP → SOCKS5 → SOCKS4) with load balancing and failover.

### Layers and data management

- Save reusable layers of a prepared Windows environment and inspect or edit their files with the built-in layer viewer.
- Keep game saves in a separate folder, so resetting the Windows environment does not delete them.

### Updates

- Update ProteWine itself and the graphics components from the `Updates` section.

### Streaming

- Host a running game for up to four remote players without OBS, Discord, FFmpeg or a cloud service (see [Streaming games](#streaming-games)).
- Capture the game window, monitor or a Wayland screen, encode H.264 on the GPU (VA-API or NVENC), decode on the client GPU (VA-API or NVDEC) and upscale with AMD FSR 1.x.
- Send each player's own gamepad over a WebRTC DataChannel as a separate virtual controller on the Host.

## Streaming games

ProteWine has a built-in streaming subsystem: one computer runs the game as the **Host**, and up to four remote players (**Clients**) join it directly. OBS, Discord, FFmpeg and cloud streaming services are not needed.

### Host: step-by-step

ProteWine accepts control/signaling connections on **TCP 8555** and uses **UDP/TCP 50000-50049** for WebRTC media. Network settings are environment variables read when `./start` starts; there are no separate command-line flags for them.

1. Install the streaming components from [System components](#system-components): GStreamer `webrtcbin`/`nice`/`srtp`, VA-API or NVENC, PipeWire/Opus and Vulkan for FSR. ProteWine loads them from the system at runtime.
2. Start ProteWine from a terminal so the environment variables below apply:
   ```bash
   cd ~/ProteWine
   ./start
   ```
3. Open **Storage → Games**, select the game and choose **Play & Stream** in its actions menu. The game starts and the Host panel opens on top of it. You can also start a capture session without a game from **Streaming → Host session**. On Wayland, confirm the screen-sharing request from the xdg-desktop-portal.
4. In the Host panel check the **Address**, port **8555**, the **invite code** and the `Forward to Host: TCP 8555 ... UDP/TCP 50000-50049 ... STUN: ...` line. Send players the invite code, port and a reachable address: the LAN address (for example `192.168.3.189`) at home, or the Host's public IP/domain over the internet. In the panel you can accept or reject requests, kick a player, assign gamepad slots 1–4, create a new invite code, open diagnostics and end the session.
5. On the Host router forward these ports to the Host's local IP address (a static DHCP lease for the Host is recommended):

   | Port | Protocol | Purpose |
   |---|---|---|
   | 8555 | TCP | Signaling and invite code — always needed |
   | 50000-50049 | UDP | WebRTC media — main path |
   | 50000-50049 | TCP | WebRTC TCP-passive fallback — recommended, optional if UDP works |

   If you change the ICE range with `PROTEWINE_ICE_PORTS`, forward that exact range instead and use the range shown in the Host panel. A single port fits only one ICE socket; the Host needs one UDP and one TCP-passive socket per connected player, so keep a range (the default 50 ports is enough for four players).
6. Allow the same ports in the Host firewall if it is enabled, for example with UFW:
   ```bash
   sudo ufw allow 8555/tcp
   sudo ufw allow 50000:50049/udp
   sudo ufw allow 50000:50049/tcp
   ```
7. Optional network variables, set **before** `./start` on the Host:

   | Variable | Default | What it does |
   |---|---|---|
   | `PROTEWINE_STUN` | `stun:stun.cloudflare.com:3478` | Public STUN server used by the Host to discover its public address; `off` disables STUN (use TURN separately if a relay is needed); `stun:host:port` overrides it |
   | `PROTEWINE_TURN` | off | Relay URL for symmetric NAT/CGNAT, for example `turn:user:pass@turn.example.org:3478` |
   | `PROTEWINE_ICE_PORTS` | `50000-50049` | Fixed ICE port range; `min-max` changes it, `off` uses random OS ports |

   ```bash
   # Defaults: public STUN and ICE 50000-50049
   ./start

   # Explicit STUN or a custom STUN server
   PROTEWINE_STUN=stun:stun.cloudflare.com:3478 ./start
   PROTEWINE_STUN=stun:stun.example.org:3478 ./start

   # Without STUN (for LAN/local runs; TURN still works if configured)
   PROTEWINE_STUN=off ./start

   # Custom range: forward the same 40000-40049 on the router
   PROTEWINE_ICE_PORTS=40000-40049 ./start

   # Relay for symmetric NAT / CGNAT
   PROTEWINE_TURN='turn:user:pass@turn.example.org:3478' ./start
   ```
   STUN and TURN are configured on the **Host only** and passed to the Client in the session welcome. UPnP is used automatically when the router supports it and libnice is built with gupnp, but manual port forwarding is more reliable. The Client needs no port forwarding and no `PROTEWINE_*` variables; it only needs outbound access to the Host.
8. Start the game capture session and send the code. On the other computer open **Streaming → Connect to Host**, enter the Host address (public IP/domain over the internet, LAN IP at home), port (8555 by default), invite code and player name, choose a quality profile, a gamepad and FSR settings, then press **Connect**. When the Host accepts, the game opens in fullscreen; Esc shows or hides the panel with quality, gamepad, FSR and diagnostics controls.
9. If the connection fails:
   - `WebRTC ICE failed: no connection to host (...)` means ICE found no working candidate pair — verify TCP 8555 and UDP/TCP 50000-50049 forwarding, the Host firewall, and the STUN server; try TURN if the network is symmetric.
   - `NAT remapped local port ...: router does not preserve source ports` in `data/logs/streaming.log` means the router rewrites source ports; forwarding the same range may not match the mapped port. Enable UPnP/TURN or use a router that preserves ports. This message also appears when Host and Client run on the same PC and reach STUN through the public address; LAN candidates still connect normally.
   - If the Host's WAN address differs from the public IP shown by an external check, the ISP may use CGNAT: incoming port forwarding will not work, use TURN or a VPN.
   - On some routers, connecting from the same network to the public IP fails because NAT reflection/hairpin is disabled; test with the LAN address or enable NAT reflection.
   - `data/logs/streaming.log` lists every local and remote ICE candidate and the ICE port range.

The Host captures the game window, the whole monitor or a Wayland screen (through the xdg-desktop-portal), encodes H.264 with a hardware encoder — VA-API for AMD and Intel, NVENC for NVIDIA — and sends video and Opus 48 kHz stereo audio over WebRTC. Capture and encoding are shared: clients with the same quality profile use one encoder stream.

### Quality profiles

| Profile | Resolution | FPS | Default bitrate | Max bitrate |
|---|---:|---:|---:|---:|
| 720p30 | 1280×720 | 30 | 3000 kbps | 4000 kbps |
| 720p60 | 1280×720 | 60 | 4000 kbps | 5500 kbps |
| 1080p30 | 1920×1080 | 30 | 6000 kbps | 8000 kbps |
| 1080p60 | 1920×1080 | 60 | 8000 kbps | 11 000 kbps |

Each client has its own WebRTC connection, quality profile and bitrate; disconnecting one player does not interrupt the others. The Quality Controller lowers the bitrate first, then steps down the quality profile (FPS/resolution) when the network degrades, and restores quality gradually with hysteresis. If the client itself is too slow (growing decode queue), only the stream FPS is lowered — the bitrate is kept to avoid a blurry picture. 30 FPS profiles are paced by a timer so frames are sent evenly (~33.3 ms) even when the capture rate is not a multiple of 30; 1080p60 needs a client where decode + FSR fit into 16.7 ms, otherwise prefer 720p60 or 1080p30.

### Remote gamepad, FSR and diagnostics

- The client gamepad is captured by the existing ProteWine gamepad subsystem (evdev and RetroArch layouts) and sent over a WebRTC DataChannel at up to 250 Hz as a full state snapshot. On the Host it becomes a separate virtual `/dev/uinput` controller (XInput/DirectInput compatible) for the assigned slot. If the connection drops, all buttons, sticks and triggers are released at once. Keyboard and mouse are not sent.
- Video is decoded by the client GPU (VA-API or NVDEC) and handed directly to the ProteWine renderer without going through JavaScript. **AMD FidelityFX FSR 1.x** (EASU + RCAS in Vulkan compute) upscales the picture to the screen resolution, is independent of the GPU vendor and accepts sharpness 0–100% and a target (auto by screen, 720p, 1080p).
- **Diagnostics** in both panels shows p50/p95 latency for capture, encode, transport, decode, FSR, render and input, plus RTT, jitter, packet loss, dropped frames and the current queue. Errors and session events are written to `data/logs/streaming.log`.

### System components

Streaming does not add media libraries to the distribution: they are loaded from the system at runtime.

- WebRTC transport: `gstreamer1.0`, `gstreamer1.0-plugins-base`, `gstreamer1.0-plugins-good` (`rtpbin`/`rtpfunnel`), `gstreamer1.0-plugins-bad` (`webrtcbin`, dtls, sctp), `gstreamer1.0-nice`, libnice and libsrtp2;
- sound: Opus (`libopus.so.0`), PipeWire (`libpipewire-0.3.so.0`) and PulseAudio or ALSA for playback;
- hardware codecs: VA-API (`libva2`) or the NVIDIA driver (`libnvidia-encode`, `libnvcuvid`);
- upscaling: Vulkan for FSR.

If a component is missing, the panel shows a clear reason and what to install instead of failing. Defaults are chosen to work on typical home networks: public STUN (`stun:stun.cloudflare.com:3478`) and a fixed local ICE port range `50000-50049` (UDP and TCP-passive candidates). See [Host: step-by-step](#host-step-by-step) for the router/firewall port table and all environment variable examples (`PROTEWINE_STUN`, `PROTEWINE_TURN`, `PROTEWINE_ICE_PORTS`). The Host panel shows the ICE port range, STUN server and signaling port, and `data/logs/streaming.log` lists every local and remote candidate, the ICE port range and NAT remapping warnings.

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
| `data/logs` | Logs that help find out why something failed; every game launch writes its own launch log here and the streaming subsystem writes `streaming.log` |
| `~/.local/share/ProteWine/layers` | Saved layers database. It lives outside the app folder |
| `~/.local/share/ProteWine/steamrt` | Steam runtime container (`steamrt4` or `steamrt4-arm64`) used to run every Wine and Proton build. It lives outside the app folder |

## Troubleshooting

### `bwrap: setting up uid map: Permission denied`

The app shows an error with `bwrap: setting up uid map: Permission denied`.

This comes from the sandbox used by the Steam runtime. Run:

```bash
sudo chmod u+s /usr/bin/bwrap
```

### The window does not open, or graphics look broken

Try forcing OpenGL instead of Vulkan:

```bash
GPUI_WGPU_BACKENDS=gl ./start
```

### A game does not start

Check `data/logs`.

Every launch from **Storage → Games** (**Play**, **Play & FPS**, **Debug**) overwrites `<game>_launch.log` there with the launch command, full standard output/error and exit code.

Per-game environment settings are in `data/configs/games/<game folder>/.env`; you can edit that file if a game needs special options.

### A self-update did not finish

Check `data/cache/update.log`.

ProteWine only offers an update when the release on GitHub is newer than the installed version.

### `Steam runtime steamrt4 не найден`

ProteWine stops with `Steam runtime steamrt4 не найден`.

Every Wine and Proton build runs inside the Steam runtime `steamrt4`; without it the Windows environment cannot be created.

Let ProteWine download the container, or place a ready one in `<app folder>/bin/steamrt4` or `~/.local/share/ProteWine/steamrt/steamrt4`.

If the automatic download failed and Steam is installed, you can also run `steam steam://install/4183110`.

## What it is written in

ProteWine uses two languages:

- **Rust** — the core: the window, rendering, files, network, archives, processes and other heavy work. It is compiled into one small executable.
- **JavaScript with Svelte** — the interface and the game-setup logic. It runs inside QuickJS, a small JavaScript engine built into the program.

The window is drawn by GPUI, a Rust UI engine. There is no Electron and no Node.js at runtime: Node.js is only used while building the interface.

That is why ProteWine is a single portable file of about 10 MB instead of a large framework installation.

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
