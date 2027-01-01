# ProteWine (Rust + QuickJS + GPUI)

Один Linux-бинарь `dist/protewine`: JS + Svelte бизнес-логика исполняется в QuickJS,
GPUI-окно и тяжёлые операции живут в Rust. Runtime не требует Bun, Node API, Electron
или `.node`/N-API.

## Сборка

Требования: Rust 1.97.1, Node/esbuild только на этапе сборки, Zig и Linux x86_64.

```bash
npm install
bash scripts/build-binary.sh
```

Скрипт делает:

1. `node scripts/build-ui.mjs` — Svelte custom-renderer + esbuild → `dist/ui.js`.
2. `rust/bytecode` — `dist/ui.js` → QuickJS bytecode `dist/ui.qjs`.
3. `cargo +1.97.1 build --release -p protewine` → встраивает bytecode, шрифты и иконку.
4. `strip` и копирование в `dist/protewine`.

C/C++ и линковка идут через `scripts/zig-cc.sh` (symlink-обёртки в
`.build/zig`), цель — `x86_64-linux-gnu.2.39`, то есть glibc 2.39 (Ubuntu 24.04),
а не libc хоста. Иначе бинарь требует GLIBC_2.40+ и не запускается на 24.04.
Обёртка заменяет rust-трипл `--target=x86_64-unknown-linux-gnu` из cc-rs на
трипл Zig; `PROTEWINE_ZIG_TARGET` переопределяет цель.

Переменные сборки: `CARGO_TARGET_DIR` (по умолчанию `/tmp/pw-target`),
`LIBRARY_PATH` (по умолчанию `/tmp/syslibs`), `ZIG` (по умолчанию `zig`). Для
X11-линковки нужен `libxkbcommon-x11.so`; скрипт создаёт symlink из `.so.0`,
если его нет, и передаёт каталог линкеру через `-L native` в `RUSTFLAGS`
(Zig не читает `LIBRARY_PATH`).

Версия приложения берётся только из `package.json`: `scripts/sync-version.mjs`
переносит её в `rust/app/Cargo.toml` и `package-lock.json`, а
`rust/app/build.rs` зашивает её в `PROTEWINE_VERSION` (проверка:
`./dist/protewine --version`).

Быстрая проверка UI без Rust: `npm run build:ui`.

### AppImage: иконка на самом файле

```bash
npm run build:appimage   # bash scripts/build-appimage.sh
```

Скрипт собирает бинарь, пакует его копию `upx --best --lzma` (те же флаги,
что в `npm run upx`) и кладёт в AppDir бинарь, `packaging/protewine.desktop`,
иконку и `.DirIcon`. Результат — `dist/appimage/protewine-x86_64.AppImage`
(~10 MB): бинарь, ярлык и иконка внутри одного файла. Dolphin рисует логотип
на самом файле через KIO-плагин `appimagethumbnail` (пакет `kio-extras`).

`dist/protewine` остаётся несжатым (для запуска и отладки). Нужны `upx`,
`curl`, `sha256sum`; appimagetool 1.9.1 скачивается один раз в
`dist/appimage/tools` и сверяется по sha256; сборка только x86_64.
Проверка: `./dist/appimage/protewine-x86_64.AppImage --version`.

### Self-update из GitHub Releases

`Updates → ProteWine` появляется только когда релиз в
`https://api.github.com/repos/hitman249/ProteWine/releases` **старше** по
числовому сравнению версий, чем установленная. Версии сравниваются по
сегментам (`1.0.25 > 1.0.24`, `v1.0.24 == 1.0.24`), поэтому пока в
репозитории опубликована 1.0.24, а установлена 1.0.25, пункт обновления
не показывается: откат не предлагается. Dev-запуск (`bun`/`node`) пункт
тоже не показывает — подменять исполняемый файл рантайма нельзя.

Обновление берёт ассет релиза с именем `start` (запасной вариант —
`*.AppImage`), проверяет ELF-сигнатуру, скачивает в `<root>/data/cache/start`
и запускает отсоединённый `sh`-скрипт (`setsid`, переживает выход
приложения). Скрипт ждёт PID старого процесса, подменяет сам AppImage
(`APPIMAGE`) или собранный бинарь (`core.os.getExecPath()`), ставит `chmod +x`
и запускает новую версию; журнал пишется в `<root>/data/cache/update.log`.

При публикации релиза выкладывайте собранный AppImage под именем `start`,
как в старом проекте: тогда имя ассета не зависит от версии сборки.

## Запуск

```bash
./dist/protewine
env -u WAYLAND_DISPLAY DISPLAY=:0 ./dist/protewine   # X11
```

Внутри бинаря: `dist/ui.qjs`, QuickJS, GPUI-хост, Rust-core, DejaVu Sans/Bold,
иконка. Снаружи: wine/proton, prefix, winetricks, игры.

Иконка окна берётся из встроенных байтов (`core.assets.icon()` — base64
PNG) и попадает в `WindowOptions.icon`: на X11 — в `_NET_WM_ICON`, на
Wayland — через `xdg-toplevel-icon-v1` (KDE рисует её в титлбаре и списке
задач). Проверка X11: `xprop -f _NET_WM_ICON 32c -id <window>` → `512, 512, ...`.

## Проверки

```bash
npm run typecheck    # tsc --noEmit + svelte-check
cd rust && CARGO_TARGET_DIR=/tmp/pw-target LIBRARY_PATH=/tmp/syslibs \
  cargo +1.97.1 check --workspace
```

Проверка максимальной требуемой glibc в собранном бинаре:

```bash
objdump -T dist/protewine | grep -o 'GLIBC_[0-9.]*' | sort -uV | tail -1
# должно быть не выше GLIBC_2.39 (Ubuntu 24.04)
```

## Переменные окружения

- `PROTEWINE_ROOT` — корень переносимых данных (`bin`, `data`, `prefix`, `wine`).
- `APPIMAGE` — путь AppImage, если запуск идёт из него.
- `GPUI_WGPU_BACKENDS` — `vulkan`, `gl` или пусто (оба бэкенда; Vulkan приоритетнее).
- `PROTEWINE_ANIM_SCALE` — отладочный множитель длительности переходов
  интерфейса (фазы меню, tween списков, `motion`); `10` замедляет их в десять
  раз, чтобы промежуточные кадры можно было снять скриншотом. Пульсация
  фокуса имеет собственную фазу 1.2 s и не масштабируется. Без переменной
  множитель равен единице.
- `PROTEWINE_BACKGROUND` — фиксирует вариант фона по имени (`breathe`,
  `5-100`, `chilly waves 2`, `menu_effect`, `noise_sculptor_shape`,
  `plasma_waves`, `sin_move`, `sinebabe`, `waving_lights`,
  `glow_sine_waves`, `cool_wave_form`, `cool_wave_shader_2`,
  `cosmic_strands`, `laser_landscape`, `neon_waves_green`,
  `signal_first_wave`, `wave_dance`, `lava_sine_and_cosine_waves`,
  `maxwell_145`, `some_sinus_waves`, `visu_737`, `waves01`). Без сохранённого
  варианта и переменной применяется `Breathe` — значение по умолчанию в
  `settings.json`. Переменная нужна на системах с поломанным Vulkan-драйвером.

Настройка `Prefix → Settings → Background` хранит вариант в
`data/configs/settings.json` и применяет выбранный шейдер сразу во время
пролистывания списка; сохранённый вариант применяется при следующем запуске.
Вариант `Random` возвращает прежнее поведение: случайный фон на каждый запуск.
Сохранённый вариант важнее `PROTEWINE_BACKGROUND`; переменная влияет только
на запуск без сохранённого варианта.

Настройка `Prefix → Settings → Info` (`info` в `settings.json`, по умолчанию
включена) показывает в правом верхнем углу карточку с CPU (модель, ядра,
потоки, текущая частота), RAM, GPU, VRAM, драйвером GPU, Vulkan, OpenGL,
DXVK, VKD3D, D7VK, GXVK и версией Wine/Proton. Данные собирает
`src/server/modules/system-info.ts` параллельно: `System.getCpuInfo()`,
`System.getRam()`, `Driver.getVulkanInfo()` (версия — из ICD-манифестов драйверов
`icd.d/*.json`, имя устройства и версия драйвера — из `vulkaninfo --summary`,
если он установлен),
`Driver.getOpenGLVersion()` (из `glxinfo`: core profile, при его отсутствии —
compatibility; на Wayland — `eglinfo`),
`Driver.getVram()` (`nvidia-smi`, `mem_info_vram_total`, затем `lspci -v`),
метаданные установленных DXVK/VKD3D/D7VK/GXVK/NVAPI/OptiScaler/dgVoodoo2 и `Kernels.getRunnerInfo()`.
DXVK ставится напрямую из релизов GitHub, а не через winetricks:
`github-dll-plugin.ts` берёт последний релиз (`/releases/latest`), распаковывает
архив и копирует DLL из `x32/` в `syswow64`, из `x64/` — в `system32`.
Перед установкой `Dxvk` читает версию Vulkan из ICD-манифестов
(`Driver.getVulkanVersion()`): при API 1.2 и ниже выбирается
`pythonlover02/dxvk-sarek`, иначе `doitsujin/dxvk`; выбранный репозиторий
пишется в метаданные `plugins.dxvk.source`, поэтому Updates переустанавливает
плагин при смене варианта, даже если номера версий совпали. Пункт DXVK
(`plugins.dxvk`) предлагает три режима: `Enable` — обычная сборка,
`Enable & Async` — async-сборки Digger1955 (при API 1.2 и ниже
`Digger1955/dxvk-sao`, при 1.3 и выше — `Digger1955/dxvk-gplall`) и
`Disable`. Режим хранится одним значением (`enable`/`enable-async`/`disable`),
поэтому UI не может включить обе версии DXVK одновременно; старые
`settings.json` с парой `plugins.dxvk`/`plugins.dxvkAsync` миграция сводит к
одному режиму. Внутри async-релиза берётся GCC-архив под наборы
инструкций CPU (`/proc/cpuinfo`): без SSE4.2 — SSE2, Intel — INTEL/SKYLAKE,
AMD и остальные — GENERIC/ZEN3. Вариант пишется в `plugins.dxvk.cpu`, версия
Vulkan — в `plugins.dxvk.vulkan`, поэтому Updates переустанавливает DLL при
смене драйвера или CPU даже с той же версией сборки.
VKD3D Proton ставится тем же механизмом из релизов
`HansKristian-Work/vkd3d-proton` (`vkd3d-proton-<версия>.tar.zst`):
`x64/` → `system32`, `x86/` → `syswow64` (в 32-битном prefix — `system32`);
`getRegistry()` повторяет `setup_vkd3d_proton.sh` — native-override для
`d3d12` и `d3d12core` в `HKEY_CURRENT_USER\Software\Wine\DllOverrides`,
`WINEDLLOVERRIDES=d3d12=n;d3d12core=n`.
Плагины D7VK (`WinterSnowfall/d7vk`) и GXVK (`CkNoSFeRaTU/gxvk`) используют
тот же механизм, версия пишется в метаданные `plugins.d7vk`/`plugins.gxvk`.
NVAPI (`jp7677/dxvk-nvapi`), OptiScaler (`optiscaler/OptiScaler`) и
dgVoodoo2 (`NostalgiaRealm/dgVoodoo-Linux-Fix`, пропатченная под Wine сборка
`2.87.8-r2`) используют тот же базовый механизм, но ставятся только в prefix:
NVAPI раскладывает DLL и Vulkan-слой Reflex, включается на AMD/Intel
`DXVK_ENABLE_NVAPI=1` и `DXVK_NVAPI_ALLOW_OTHER_DRIVERS=1`; OptiScaler кладёт
библиотеки и AMD FidelityFX/Fakenvapi в `ProgramData/OptiScaler`, сохраняет
оригинальный `dxgi.dll` как прокси и перекрывает `system32/dxgi.dll`;
dgVoodoo2 ставит обёртки в `system32`/`syswow64`, CPL и глобальный конфиг в
prefix, а исходные DLL восстанавливает `syncState()` при выключении плагина.
Proton при каждом `run` перезаписывает DXVK/VKD3D/NVAPI/draw DLL в
`setup_prefix()` и `setup_known_dlls()`, поэтому NVAPI, OptiScaler и dgVoodoo2
после установки сохраняют копии DLL и манифесты `source|destination` в
`ProgramData/ProteWine/restore/*.txt` (плюс общий `plugin-launch.vbs`).
У OptiScaler в манифест входит только прокси-DLL: `system32/OptiScaler.ini`
Proton не трогает, поэтому его правки пользователя не затираются при запуске.
`Proton.getCmd()` при наличии манифестов запускает команду через
`wscript.exe` с этой VBS-обёрткой, которая после setup Proton возвращает DLL
в `system32`/`syswow64` и только потом запускает игру; Steam-ярлык передаёт
свой файл команды через `KernelGetCmdOptions.pluginLaunchFileHost`, а
`Wine.getCmd()` обёртку игнорирует. OptiScaler собран только под x86-64 и в
32-битном prefix (`syswow64` отсутствует) пропускается.
Плагин XInput (`sanjay900/xinputemu`, архив `build.zip`) выставляет DirectInput/HID-геймпады
(DualShock 4, обычные USB) как XInput. В `getRegistry()` он пишет в HKLM
`System\CurrentControlSet\Services\WineBus` (`DisableHidraw=1`, `Enable SDL=1`,
`Map Controllers=1`; при выключении удаляет эти значения) и HKCU `DllOverrides`
(`xinput1_1`…`xinput1_4`, `xinput9_1_0` → `native,builtin`). `DisableHidraw=1` переводит
DualShock 4/DualSense и прочие геймпады с hidraw на SDL: winebus строит HID-дескриптор
SDL-контроллера в XInput-раскладке, и `winexinput.sys`/`xinput1_*` Wine отдают его как
XInput. Полезная нагрузка (x86/x64 DLL xinputemu и `hidapi.dll`, шаблон `input_config.ini`)
лежит в `drive_c/ProgramData/ProteWine/xinput/payload/<arch>`, а `state.json` и бэкапы
DLL игр — в `data/configs/xinput`, чтобы сброс prefix/смена раннера не теряли манифест
и бэкапы для файлов в папках игр. Рядом с exe игра получает не сам xinputemu, а
маленькие шимы `xinput1_1.dll`…`xinput1_4.dll`/`xinput9_1_0.dll` из `<root>/bin/xinput-shim`
(собираются `scripts/build-xinput-shim.sh`, при отсутствии скачиваются из репозитория):
шим из `DllMain` грузит `payload/<arch>\<своё имя>.dll` через
`LoadLibraryEx(..., LOAD_WITH_ALTERED_SEARCH_PATH)` и никогда не освобождает его.
`xinputemu` создаёт фоновый поток опроса, но не держит ссылку на свой модуль, поэтому
игра, вызывающая `FreeLibrary(xinputN.dll)` (например, расширение Clickteam
`XBOXGamepad.mfx` при уничтожении объекта), выгрузила бы xinputemu и уронила бы его
поток на исполнении выгруженного кода; с шимом выгружается только сам шим, а
xinputemu и его поток живут до конца процесса. При запуске игры `getEnv()`
определяет разрядность PE-заголовка exe (через `od`) и кладёт шимы нужной разрядности
рядом с exe (жёсткая ссылка из `bin/xinput-shim` или копия) с бэкапом существующих DLL;
`input_config.ini` эмулятор читает из рабочего каталога игры. Выключение плагина
(`syncState()`) возвращает исходные DLL и удаляет наши файлы (если их не заменили),
`ProgramData/ProteWine/xinput` и `data/configs/xinput`. Автослой установки называется `XInput <версия>`.
Базовые плагины DXVK, VKD3D, D7VK и GXVK наследуют `GitHubDllPlugin.getRegistry()`: DLL-оверрайды
регистрируются в `HKEY_CURRENT_USER\Software\Wine\DllOverrides`, строки
складываются в `drive_c/registry.reg` и применяются после установки плагинов
нативно в Rust (`core.registry.apply`, порт импорта regedit): операции
`.reg` пишутся прямо в `system.reg`/`user.reg`/`userdef.reg` без запуска Wine.
Если жив wineserver (он держит реестр в памяти и перезаписывает ветви при
выходе), сервер останавливается `wineserver -k` и импорт повторяется;
`regedit /S` больше не используется. Удаление (`=-`, `[-KEY]`) работает и через симлинки
вроде `CurrentControlSet → ControlSet001`: переход по ссылке выполняется до проверки
оставшегося пути. Источник значения один — `getDllOverride()`: у VKD3D
`native` без builtin-фолбэка, у DXVK/D7VK/GXVK — `native,builtin`. То же
значение уходит в `WINEDLLOVERRIDES`; реестр нужен prefix'у целиком (winecfg
и запуски мимо ProteWine). Записи пишутся только для установленного плагина,
чтобы override не ссылался на отсутствующие DLL.
Карточка красится последней, поэтому её нельзя перекрыть. Зоны занятого
пространства (`src/client/modules/overlap.svelte.ts`) — полоса корневых
пунктов меню (`top: 110`, высота 170), выехавшая панель выбора (300 px справа)
и любой попап (всё окно); при пересечении с прямоугольником карточки
(`onlayout`) она плавно гаснет через нативный `motion` и возвращается, когда
угол снова свободен.

## Автоматические слои

Настройка `Prefix → Settings → Auto Layers` (`autoLayers` в `settings.json`,
по умолчанию включена, подпись `Enable`/`Disable`, описание
`Automatic creation of layers`) оборачивает пользовательские запуски
Windows-программ вне `Storage → Games` и внутреннюю установку плагинов в
механику сессии Layers. Запуски установщиков `.exe`/`.msi`/`.bat`/`.cmd`
(`KernelApi.install`), в том числе выбранных из образа диска, winetricks,
`Prefix → Wine → Config` (`winecfg`) и `Prefix → Wine → Gamepad` (`control joy.cpl`)
вызывают `Tasks.kernel(..., {autoLayer: true})`. Внутренняя установка
плагинов режется на отдельные слои внутри `Plugins.install`:
`installModuleWithLayer()` оборачивает каждый `module.install()` парой
снапшотов, включая внутренние winetricks `mfc42`/`mf`/`cnc_ddraw`.
Заголовок слоя берётся из `AbstractPlugin.getLayerTitle()`; для
DXVK/VKD3D/D7VK/GXVK это `<имя> <версия>` из метаданных, для
winetricks-компонентов без версии — имя плагина. Цепочка: `Layers.create()` снимает
снапшот `before` и создаёт временный слой, затем выполняется команда,
`Layers.makeLayer({dropEmpty: true})` снимает `after` и собирает слой. Если
`core.snapshot.buildLayer` вернул `files=0` и `registry=false`, временный слой
удаляется, снапшоты очищаются и слой в Layers не попадает. Пуск игры и её
Debug из `Storage → Games` идут без `autoLayer` и слой не создают. При
активной ручной сессии автослой пропускается, чтобы не перетереть её
`snapshot/before`; при включённой настройке пункт `Layers → Add layer`
скрывается (состав колонки Layers собирается загрузчиком меню по значению
настройки). Автоцепочки установщиков и плагинов сериализуются общей
очередью. Сбой снапшота не отменяет запрошенную программу: запуск
выполняется без слоя, а незавершённая сессия очищается.

### Просмотр слоя (View)

Пункт `View` в меню действий строки `Layers → Layers` открывает попап
`FILE_MANAGER` в режиме `FileManagerMode.VIEW`: корень — канонический путь
папки активного слоя (поле `folder` приезжает в строке списка), навигация
выше корня запрещена, серверные методы `Layers.getViewPath()` дополнительно
проверяют `realpath` корня по каталогу `data/layers` и `realpath` цели внутри
папки слоя. Текстовые файлы открываются общим редактором
(общий `PopupEditor` для `.env` и файлов слоя) и сохраняются в исходной
кодировке (`Utils.decodeTextBytes`/`encodeTextBytes`); архивы открываются
попапом `PopupArchive` по нативному списку записей `core.archive.list()` и
читаются построчно `core.archive.readEntry()` (zip/tar/7z, без распаковки на
диск). `View` работает и при испорченном `layer.json`: пути проверяются по
папке, а не по разобранной записи слоя.


## Источники runner

`Prefix → Runner change` собирает каталог из `src/server/modules/repositories/`:
Kron4ek, Proton GE, WE Proton, Proton Anime, Proton RTSP, Proton EM,
Proton CachyOS, DW Proton, Wineland Proton, Wine LG, Lutris,
Bottles Devs (Wine Soda), StartWine и Steam.
У каждого источника есть `name` и короткое `description` для карточки
`Runner repositories`; описание объявлено абстрактным полем
`AbstractRepository`, поэтому новый класс без подписи не скомпилируется.
Репозитории GitHub-релизов с общей логикой (Proton GE/WE/Anime/RTSP/EM/
CachyOS, Wine LG, Bottles Devs, DW Proton, Wineland Proton) наследуют
`github-releases.ts`: релиз без архивного ассета пропускается, имя берётся из
`name`/`tag_name`. `Utils.findAssetArchive` отбрасывает arch-варианты
(`arm64`/`aarch64`/`x86_64_v2..v5`) и `-symbols` архивы: у Soda символьный
архив крупнее раннера, но не содержит `bin/wine`. Bottles Devs собирает
релизы `bottlesdevs/wine` (Soda, McSoda, ProtoSoda, Vaniglia, Caffe,
Chardonnay): сохраняет порядок GitHub API (новые первыми), потому что разные
префиксы поколений нельзя сортировать по имени, и снимает кодовую приставку
` - …` из имени релиза. Установленный Soda хранит компонентный тег в
`share/soda/build.json`; `Wine.version()` читает его вместо `wine --version`
(который отдаёт только `wine-11.0`) и показывает `Soda 11.0-39-experimental`.
Soda линкует `ntdll.so` с `libunwind.so.8`, которого нет в steamrt4:
`SteamRuntime.getCmd()` монтирует `<root>/bin/lib64` через
`PRESSURE_VESSEL_FILESYSTEMS_RO` и во внутреннем `sh` дополняет
`LD_LIBRARY_PATH` контейнера, сохраняя aliases pressure-vessel. Wineland
дополнительно отбрасывает профили `-x86_64_v3` и `-x86_64_wow64`, оставляя
обычный `-x86_64.tar.xz`. Новые сборки стоят первыми: обычные списки
сортируются натурально по убыванию имён, Steam — по времени обновления ветки,
при равенстве — натурально. StartWine показывает имена без архивных расширений
и без `-amd64`; источник — четыре каталога
`https://startwine-launcher.ru/StartWine-data/`: `proton-ge-custom/`,
`proton-em/`, `wine-staging/`, `wine-steam-proton/`.

`Steam` не требует установленного клиента. `rust/core/src/steam.rs` открывает
анонимную CM-сессию Valve через `wss://host:port/cmsocket/`
(`GetCMListForConnect` + `ClientHello`, без старого TCP-порта 27017, который
Valve больше не обслуживает для анонимного входа), получает PICS для Proton
Experimental (1493710) и Proton 6.3 (1580130), скачивает манифесты и чанки с
CDN и распаковывает их в `wine/`; debug-ветки скрыты. Версия клиента для
`ClientLogon` берётся из манифеста SteamCMD на Steam CDN, а HTTP-запросы Steam
API/CDN идут через ту же прокси-политику, что и `core.net` (при блокировке —
повтор через локальный SOCKS5; WebSocket-CM тоже умеет локальный SOCKS для
443-эндпоинтов). Остальные официальные Proton-приложения Valve требуют
лицензию Steam, поэтому не входят в анонимный каталог. Установку запускает
`Repositories.installSteam()`, затем `chmodWine()` выставляет исполняемый бит,
`setWineVersion()` пишет версию, а `prepareAddons()` обновляет Mono/Gecko для
нового runner'а. Если CM/CDN недоступен, секция Steam показывает Proton, уже
установленные в библиотеке Steam.

## Steam runtime (steamrt4)

Все команды Wine и Proton выполняются внутри Steam Linux Runtime 4.0
(`steamrt4`): `Container.getCmd()` оборачивает их в
`"<runtime>/run" -- <cmd>`. Контейнер нужен Proton (вне его `proton` script
падает на `STEAM_COMPAT_CLIENT_INSTALL_PATH`, а winex11 не находит freetype),
и обязателен для обычного Wine, чтобы оба раннера работали в одном окружении.
Суит выбирается архитектурой машины (`steamrt4` для amd64,
`steamrt4-arm64` для arm64), а не `require_tool_appid` из
`wine/toolmanifest.vdf`.

`SteamRuntime` ищет контейнер в `PROTEWINE_STEAMRT`, `<root>/bin/<suite>`,
`<root>/<suite>`, `~/.local/share/ProteWine/steamrt/<suite>` и в
`SteamLinuxRuntime*` библиотеки Steam. Если контейнера нет, `App.startup()`
скачивает образ с `repo.steampowered.com` (канал `latest-public-stable`),
сверяет `SHA256SUMS` и распаковывает его в managed-каталог; прогресс идёт
заданием `Tasks.installSteamRuntime()`. Порядок старта: Steam runtime →
runner → prefix. Runtime не зависит от установленного Wine и нужен ещё до
установки раннера: `Repositories.setWineVersion()` запускает
`wine --version`, а эта команда уже оборачивается в контейнер. Без runtime
нельзя ни проверить версию нового runner'а, ни создать prefix.
Отсутствующий runtime даёт явную ошибку в `getCmd()` с
`steam://install/<appid>`, а не молчаливый запуск без библиотек runtime'а.

## Архитектура

- `rust/runtime` — QuickJS на JS-потоке; GPUI и тяжёлые операции на worker-потоках.
  UI-поток никогда не вызывает JS; события читаются в `core.gpui.tick()`.
  Будильник JS-потока — очередь событий движка: `Engine::wait_for_events()`
  возвращает из сна сразу, как только UI положил событие, и драйвер
  исполняет зарегистрированный `setFrameWakeCallback` до таймеров.
- `rust/gpui-host` — мост над форком `vendor/gpuix-native` без N-API.
  Фон окна — процедурные WGSL-шейдеры в `vendor/zed/crates/gpui_wgpu/src/background/`
  (общий `common.wgsl` + `fs_wave` варианта), которые рисует `gpui_wgpu`
  на Vulkan или OpenGL ES; SVG-фонов больше нет. При запуске применяется
  сохранённый вариант из `settings.json` (по умолчанию `Breathe`), иначе
  явный `Random` случайно выбирает один из двадцати двух (базовые волны и
  двадцать один портированный shadertoy-фон); pipeline компилируется только
  для выбранного варианта. Настройка Background меняет вариант в рантайме без
  пересоздания окна.
  На аппаратном GPU активный фон анимирует нативный тикер `GpuixView`:
  каждые 33 ms он вызывает `Window::request_present_cached_frame`, и
  платформа повторно представляет уже собранную сцену без полного
  `GpuixView::render`, обхода retained-tree и Svelte-мутаций. `paused`
  замораживает фазу; при потере фокуса, свёрнутом окне или `reduce_motion`
  тикер не запрашивает кадры и переходит на редкий опрос раз в 250 ms, чтобы
  вернуться к 33 ms после восстановления. На программном растеризаторе
  (llvmpipe/lavapipe) анимация выключена, шейдер считается один раз в текстуру,
  дальше кадры её сэмплируют.
  Фокусные ореолы SVG-иконок и постеров галереи пульсируют тем же CSS-ease
  профилем 0→1→0 за 1.2 s в `gpui_wgpu::record_frame` (метаданные pulse у
  теней и спрайтов): отдельный 32-мс JS-таймер удалён, поэтому пульсация не
  пересобирает retained-tree и не форсирует кадры в простое. Для заголовка и
  подсветки списка выбора, которые остаются обычными Svelte-стилями, взята
  средняя неподвижная фаза свечения.
  Ошибка загрузки `img` (`ImgResourceLoader`) больше не кэшируется навсегда:
  GPUI повторяет её с экспоненциальной паузой 2→4→8→15 s, а таймер backoff
  сам инициирует следующий кадр и перерисовку view без действий пользователя;
  поэтому и повторное открытие галереи после восстановления прокси, и
  автоматический повтор получают картинки.
  Масштаб интерфейса: `GpuixView` на старте и на каждом изменении границ окна
  вычисляет `ui_scale = max(1, min(width/1280, height/720))` по сырому размеру
  окна платформы и вызывает `Window::set_ui_scale`
  (`vendor/zed/crates/gpui/src/window.rs`). Вьюпорт для раскладки делится на
  масштаб, а `scale_factor` умножается на него: при 1080p/1440p/2160p
  интерфейс рисуется в 1.5×/2×/3× физических пикселях и занимает тот же
  процент площади, что и 1280×720; layout-события и `window_size` остаются в
  базовых логических координатах. Входные координаты платформы (мышь, колесо,
  drag-and-drop) делятся на масштаб перед `dispatch_event`, а исходящие
  (IME, меню окна, resize) умножаются на него.
- `rust/core` — типизированные `core.fs/path/process/net/archive/image/hash/text/os`,
  `core.snapshot` (обход, дифф, слой) и `core.registry` (импорт стандартных
  `.reg` в файлы реестра Wine и экспорт `regedit /E` прямо из ветвей prefix).
- `rust/core/src/disk_image.rs`, `isofs.rs`, `udfs.rs`, `fuse_iso.rs` — порт
  fuseiso 20070708, чтение UDF и нативная FUSE-сессия в процессе приложения.
  `core.iso.mount` читает логические 2048-байтовые сектора из ISO9660, NRG,
  сырых BIN/IMG/MDF (2352/2336/2448) и CUE/BIN, а `fuse_iso` отдаёт через
  `fuser` Joliet, Rock Ridge, zisofs и чистый UDF (OSTA UDF 1.02/ECMA-167:
  AVDP, PD/LVD, File Set Descriptor, File Identifier с OSTA Compressed
  Unicode, File/Extended File Entry, short/long/extended/In-ICB allocation
  descriptors и sparse-экстенты). Выбор ветки идёт по Volume Recognition
  Sequence (`CD001` или `BEA01/NSR02|NSR03/TEA01`). Внешний бинарь
  `bin/fuseiso` не используется. Встроенный редактор
  (`src/server/modules/registry.ts`, `PopupRegistry.svelte`) читает ключ через
  `core.registry.query`, собирает изменение в обычный `.reg` и применяет
  `core.registry.apply`.
- `rust/http-profile` — Chrome-профиль HTTP/HTTPS для `core.net` и GPUI
  `native_http`: браузерный UA, `Sec-CH-UA`/`Sec-Fetch-*`, порядок cipher
  suite/key share групп Chrome, ALPN `http/1.1`, IPv4-first резолвер.
- `src/server/modules/games/launch-log.ts` и `Games.runById()` — журнал каждого
  запуска игры из меню (`Play`, `Play & FPS`, `Debug`) в
  `data/logs/<игра>_launch.log`; новый запуск перезаписывает журнал этой игры.
  Заголовок содержит дату, режим, игру, путь, аргументы и команду; затем
  пишутся разрешённая команда ядра, весь stdout/stderr процесса без лимита
  строк, ошибки запуска, код выхода и итог. Записи батчатся (`appendFile` по
  порогу 64 KB или раз в 1 s, в полёте одна запись) — сбой журнала не обрывает
  запуск. `Play & FPS` дополнительно отмечает шаг MangoHud; `Debug` идёт с
  `WINEDEBUG=fixme-all`.

### Прокси и обход провайдерских блокировок

`rust/core/src/proxy` — локальный SOCKS5 и автопоиск upstream'ов.

- При старте (`Proxy.init`, после `Settings`) поднимается SOCKS5 на
  `127.0.0.1:<proxy.port>` (по умолчанию 11088). `core.process.spawn/exec`
  добавляет в окружение процессам `ALL_PROXY`/`HTTP(S)_PROXY` =
  `socks5h://127.0.0.1:<port>`; явные прокси-переменные вызывающего не
  перетираются. Если порт занят, сервер берёт эфемерный порт, а переменные
  получают фактический адрес.
- `Policy` хранит белый (ходит напрямую) и чёрный (нужен прокси) списки
  доменов в `data/configs/proxy/domains.json`. `core.net.fetch/download`
  сначала идёт напрямую; транспортный сбой (DNS/TCP/TLS reset) или 403/451
  помечает домен проблемным и запускает поиск. Заблокированный домен всегда
  маршрутизируется в локальный SOCKS5, даже пока пул пуст: сервер сам
  запускает сканер и ждёт upstream. Успешный прямой запрос (`confirm_direct`,
  например `/api/v2` при висящем корне `www`) НЕ снимает домен с чёрного
  списка: чёрный сильнее белого, иначе блокировка осциллировала бы, а
  `SystemInfo` оставался `idle`. Через пул водятся только порты 80/443; прочие
  порты и LAN-имена (single-label, `.lan`, `.home.arpa`, `.internal`) идут
  напрямую. Пользовательский `ALL_PROXY` — исключение в локальном SOCKS:
  он ведёт все порты внешних программ.
- `service::scan` сначала перепроверяет для целевого домена точки, уже
  лежащие в пуле (включая кеш прошлой сессии), и только при недоборе порога
  читает списки. Успешный туннель аренды (`Lease::success`) записывает домен
  в точку пула, а провал перепроверки кешированной точки включает ей cooldown,
  поэтому кеш пула не простаивает и не становится вечным fallback'ом.
  После кеша фазы идут по протоколам `HTTPS → HTTP → SOCKS5 → SOCKS4`.
  `sources::load_source` читает списки GitHub потоково (lazy load), один
  источник за раз с паузой 350 ms, кеширует успешный ответ на 12 часов
  (кеш привязан к URL источника) и переживает мёртвую ссылку/HTML-ответ
  старым кешем; пустой failed-кеш (первый сбой без строк) не блокирует
  сетевую попытку в окне `FAILED_SOURCE_RETRY`. Если прямой
  `raw.githubusercontent.com` упал по транспорту или отдал HTTP
  403/407/451, домен помечается проблемным и список один раз тянется через
  локальный SOCKS5 с пулом; полный отказ транспорта на этом хосте обрывает
  остальные источники в проходе.
  При достижении порога чтение списка обрывается, огрызок
  не кешируется. `normalize::normalize_line`
  разбирает смешанные форматы: `host:port`, `scheme://`, `user:pass@`,
  `host:port:user:pass`, IPv6 в скобках, комментарии `#`/`|`, страны.
- `probe` режет кандидатов на пачки по 500 и проверяет каждую с жёстким
  дедлайном 3 s (сторож закрывает сокет; DNS тоже ограничен дедлайном).
  500 проверяющих потоков стартуют вместе; пачка всегда доводится до конца.
  Проверка — реальный туннель до целевого домена и TLS-рукопожатие с
  проверкой сертификата цели; для HTTPS-прокси TLS до самого прокси
  проверяется без сертификата (IP в списках не совпадает с именем в
  сертификате), но цель внутри проверяется обычным TLS. Для порта 443 после
  успешного TLS-рукопожатия HTTP-строка ждётся не дольше 800 ms: быстрый
  ответ 403/407/429/451 отсеивает забаненный прокси, а молчащий корень сайта
  при рабочем API не считается отказом. Проверка прямого доступа
  (`check_direct`) различает три исхода: реальный HTTP-ответ (`Direct`),
  молчание после TCP/TLS (`Inconclusive`) и DNS/TCP/TLS-сбой или 403/451
  (`Blocked`). `Inconclusive` НЕ вносит домен в `direct` (зависший корень
  `cdn2` больше не попадает в белый список) и не блокирует его: классификацию
  решает реальный запрос приложения. Ошибка/таймаут GPUI-картинки
  (`http_profile::report_asset_failure`) и обрыв докачки после серии
  малопрогрессивных Range-возобновлений (`ResumeBudget`) помечают домен
  `blocked` и запускают сканер; успешный прямой запрос возвращает `direct`.
  Версия политики 2 выбрасывает legacy-записи `direct`, сохраняя `blocked`.
- `pool` ранжирует рабочие прокси по задержке и числу активных соединений,
  держит cooldown при отвале, кеширует пул в `data/configs/proxy/proxies.json`.
  Как только для домена найдено ≥10 рабочих точек, сканер останавливается
  (текущая пачка уже в полёте не обрывается).
- `socks::relay` ведёт клиента через один upstream, распределяя соединения
  по пулу. Один TCP-туннель всё равно идёт через один прокси: балансировка
  ускоряет параллельные запросы, но один файл не разбивается на range'ы
  между прокси. Если прокси или прямое веб-соединение не отдали **первый
  байт ответа** за 7 s (DPI на TLS, зависший прокси) либо поток сброшен до
  ответа, клиентские байты (TLS ClientHello/HTTP-запрос) переигрываются
  через другой upstream без разрыва клиентского соединения. Для прямого пути
  это дополнительно помечает домен проблемным и запускает сканер. Одна
  попытка подключения к прокси ограничена 3 s, поэтому зависшая точка не
  съедает весь 12-секундный бюджет и не даёт `general SOCKS server failure`.
  Прямое TCP-подключение получает короткий бюджет (7 s), поэтому
  провайдерский DNS-timeout не съедает время, отведённое на перебор прокси;
  прокси-путь после сбоя прямого получает отдельный `ESTABLISH_TIMEOUT`.
  Для явно проксируемого домена прямого fallback нет: при исчерпании пула
  клиент получает ошибку и повторяет запрос, а не зависает на прямом TLS.
  После начала ответа восстановление произвольного TCP невозможно без знания
  протокола приложения (TLS-состояние уже сдвинуто) — такое соединение
  закрывается, а точка получает cooldown.
- Пользовательский `ALL_PROXY`/`HTTPS_PROXY` проверяется при старте и, если
  работает, становится upstream'ом; при отвале запускается авто-поиск.
  Включается ключом `proxy.enabled` в `settings.json`.

Ограничения: проблемные домены идут через сторонние бесплатные прокси —
HTTPS остаётся сквозным TLS (прокси видит адрес/SNI, но не содержимое), однако
доверять бесплатным серверам доступность нужно осознанно. Если GitHub
недоступен, а кеша списков/пула и пользовательского прокси нет, взять
списки негде: первый запуск в такой сети не сможет найти прокси.
- `rust/app` — единственный bin `protewine`.
- `vendor/gpuix-svelte` — JS-адаптер и vendored custom-renderer Svelte.
  Анимации (`src/client/modules/animate.ts`, `phases.svelte.ts`) идут не по
  `setTimeout`, а по кадровому событию: canvas `frame_events` в
  `vendor/gpuix-native/src/renderer.rs` кладёт событие `frame` при каждой
  отрисовке, а `on_animation_frame()` исполняет шаги на этом событии. В
  нормальном темпе шаг идёт по одному на кадр (при перегрузке несколько
  кадровых событий могут попасть в один тик, как и в браузере), и стили
  успевают в дерево до того, как композитор заберёт следующий кадр; без этого
  таймер обгонял отрисовку и часть промежуточных положений не появлялась на
  экране.
  Inline-стили разбираются инкрементально (`parse_inline_style` в
  `vendor/gpuix-svelte/src/style.ts`): на кадре меняется одна-две
  декларации, а не весь текст стиля.
- `src/server` — портирован с Node API на `core.*`; архивы/сеть/изображения/
  процессы/хеши/кодировки/VDF/CRC реализованы без Node.
- `src/types/core.d.ts` — глобальный контракт `core.*`.

### Геймпады (evdev + RetroArch joypad-autoconfig)

- `rust/core/src/gamepad.rs` читает `/dev/input/event*` через `evdev`:
  `EVIOCGNAME`, `EVIOCGID`, `EVIOCGBIT`, `EVIOCGABS`. Устройство принимается
  по udev-тегу `ID_INPUT_JOYSTICK=1` или capability-эвристике (кнопки
  gamepad/joystick, hats, оси), с тем же blacklist, что и `udev_joypad`
  RetroArch. Кнопки и оси нумеруются в порядке `udev_joypad.c`, поэтому
  индексы в `.cfg` совпадают с апстримом.
- Раскладки берутся из `retroarch-joypad-autoconfig`: `*.cfg` разбираются в
  Rust (`input_device`, `input_device_alt1..4`, `input_vendor_id`,
  `input_product_id`, `input_*_btn/_axis`, `h0up`, `+0/-0`), сопоставление
  идёт по имени и VID/PID. Без совпавшей раскладки работает общий fallback
  по стандартным evdev-кодам (`BTN_SOUTH/BTN_EAST`, `ABS_HAT0X/Y`,
  `ABS_X/Y`, `BTN_DPAD_*`, `BTN_TL/TR`).
- Направления RetroPad (`up/down/left/right`) и аналоговый левый стик
  переводятся в стрелки, `accept` — в Enter, `back` — в Esc (учитывается
  маркировка `input_a_btn_label`: Nintendo-раскладка меняет A/B местами),
  плечи L/R — в `PAGE_UP`/`PAGE_DOWN`: в попапах они листают списки
  страницами, а меню и однокнопочные попапы возвращают им прежние
  Left/Right по отсутствию источника события. `Gamepad` в клиенте
  отправляет всё как синтетические `KeyboardPressEvent.KEY_DOWN`, поэтому меню
  и попапы не дублируют навигацию; удержание стрелок повторяется как
  клавиатурное.
- `src/server/modules/gamepads.ts` в фоне синхронизирует снимок
  `libretro/retroarch-joypad-autoconfig` в `data/configs/gamepads/repo`:
  сверяет commit SHA `master` через GitHub API (не чаще раза в 30 минут),
  скачивает `master.tar.gz` и заменяет каталог целиком; после этого
  `core.gamepad.reloadProfiles` пересобирает привязки уже подключённых
  устройств. Проверка SHA идёт через `Network.getJSON`, архив — через
  `Network.download`, поэтому оба запроса умеют повторяться через локальный
  SOCKS5 и автопоиск прокси при блокировке GitHub; если API не ответил,
  архив всё равно пробуется, а недоступный GitHub оставляет прежний снимок.
  При первом запуске без сети работает fallback.
- Пользовательское переназначение кнопок и осей стиков (`Prefix → Wine → Gamepad buttons`,
  `PopupGamepadMapping.svelte`): `src/server/modules/gamepads.ts` хранит
  `data/configs/gamepads/mapping.json` (`{version, devices:[{key, actions,
  sdlMappings, …}]}`, ключ `vid:pid` или `name:<имя>`), передаёт его в Rust
  через `core.gamepad.setMapping()`. Несколько подключённых геймпадов можно
  переназначить независимо (попап переключает выбранный геймпад; одинаковые
  модели с одним ключом `vid:pid` делят одну раскладку, как и GUID в SDL);
  режим **Apply to all gamepads** (`Gamepads.setBindingAll`) применяет один
  захваченный код ко всем подключённым ключам — Rust игнорирует привязку там,
  где устройство не поддерживает код; в mapping.json сохраняются все
  подключённые устройства, а незаремапленные получают дефолтные
  SDL-раскладки из RetroArch-профиля. `core.gamepad.captureStart(action, deviceKey)`
  ограничивает захват выбранным геймпадом, чтобы нажатие на другом устройстве
  не переназначило чужую раскладку; режим захвата подавляет action-события
  (EV_KEY press, hat/аналоговые оси), `poll().captured` возвращает
  `{deviceId, binding}`, а `captureCancel()` снимает режим и выравнивает
  состояние без событий. `core.gamepad.describe()` отдаёт для попапа
  текущие/стандартные подписи кнопок (`input_*_label` профиля +
  evdev-алиасы вроде `R3`), per-action `overridden` и готовые SDL-раскладки
  для всех устройств (с overrides или дефолтные).
- Действия перенастройки покрывают стандартные элементы управления:
  `up/down/left/right`, `leftShoulder/leftTrigger/leftStick` (L1/L2/L3),
  `rightShoulder/rightTrigger/rightStick` (R1/R2/R3), `accept/back` (A/B),
  `x/y`, `start/select/guide` и оси стиков `leftStickX/leftStickY/
  rightStickX/rightStickY`; захват ловит EV_KEY, hat EV_ABS и отклонение
  аналоговой оси от исходного значения (`capture_candidate`).
- Для игр под Wine/Proton Rust собирает полную SDL2-раскладку из RetroArch
  профиля и текущих привязок: GUID из `EVIOCGID` (шина/VID/PID/версия; для
  устройств без VID/PID — имя в байтах GUID), поля `a/b/x/y` (физические
  A/B/X/Y по `_label`), `back/guide/start/leftstick/rightstick`,
  `leftshoulder/rightshoulder`, `dpup/dpdown/dpleft/dpright` (hat-маска
  `hN.X` или кнопка/ось), `leftx/lefty/rightx/righty` (`aN`/`aN~`) и
  триггеры; кнопки переводятся из evdev-кодов в индексы SDL
  (`sdl_buttons`/`sdl_axes`/`sdl_hats` повторяют нумерацию
  `SDL_sysjoystick.c`). Раскладки всех известных устройств (переназначенных
  с overrides, незаремапленных с RetroArch-профилем — дефолтные из профиля;
  без профиля остаётся встроенная раскладка SDL) пишутся в
  `data/configs/gamepads/sdl_mappings.txt` и передаются через
  `SDL_GAMECONTROLLERCONFIG_FILE` (SDL загружает файл сам, в том числе для
  нескольких геймпадов и шин USB/BT). Registry `WineBus\map` не
  используется: в Wine 10–12 `sdl_bus_load_mappings` падает с page fault
  при чтении любого REG_SZ из этого ключа, поэтому `Gamepads.getRegistry()`
  снимает старые значения `ProteWine<idx>_<slot>` и пишет
  `Devices\<VID>/<PID>\Hidraw=0` для всех устройств с SDL-раскладкой
  (Wine 11+ переводит конкретный геймпад на SDL-бэкенд),
  `Enable SDL=1`/`Map Controllers=1`. Сохранение из попапа применяет
  registry через `Plugins.applyExtraRegistry()`, обновляет `steam.sh` и
  пересобирает привязки уже подключённых устройств без reconnect; перед
  игрой с активной раскладкой wineserver перезапускается, чтобы winedevice
  унаследовал `SDL_GAMECONTROLLERCONFIG_FILE`. Debug-запуск сворачивает окно
  ProteWine так же, как Play.
- Настройка `Prefix → Settings → ProteWine Input` (`protewineInput` в
  `settings.json`, по умолчанию включена, плагин `protewine-input.ts`,
  `Enable`/`Disable`, описание `Apply gamepad button remapping in games
  (menu control stays enabled)`) управляет только игровой стороной. При
  выключении `Gamepads.getEnv()` не отдаёт `SDL_GAMECONTROLLERCONFIG_FILE`,
  `writeSdlConfig()` пишет пустой файл, `getRegistry()` снимает
  `Hidraw=0` у устройств и (если XInput выключен) `Enable SDL`/`Map
  Controllers`, `hasActiveMappings()` запрещает перезапуск wineserver, а
  `steam.sh` пересобирается без SDL-env. Переключение из меню сразу
  вызывает `Gamepads.syncInputConfig()` + `applyExtraRegistry` +
  `updateSteamScripts()`. Управление геймпадом в меню ProteWine (evdev,
  RetroArch-раскладки и переназначение кнопок) остаётся активным.
- `rust/gpuix-native` / `vendor/zed` отдают в JS событие `windowState`
  (`windowActive`, `windowMinimized`) при смене фокуса и свёрнутости
  (`observe_window_activation` + новая подписка `observe_window_minimized`).
  `Gamepad.setWindowState()` при `!active || minimized` закрывает все
  evdev-дескрипторы (`core.gamepad.disconnect`), останавливает опрос и
  очищает удержания; при возврате фокуса снова вызывает
  `core.gamepad.connect(profilesDir)`. Горячее подключение/отключение ловит
  периодический rescan `/dev/input` в `poll()`.
- `GamepadTooltip.svelte` + `gamepad-tooltip.svelte.ts` показывают слева
  внизу английские подсказки `Gamepad connected: <name>` и
  `Gamepad disconnected: <name>` (очередь до 4 штук, автоскрытие 3 s).

### Поиск и постраничная прокрутка в списках попапов

- `Keyboard.press` кроме навигационных клавиш (`normalize_key`, включая
  `PAGE_UP`/`PAGE_DOWN`) отдаёт печатный символ в `KeyboardPressEvent.KEY_CHAR`:
  берётся `keyChar` с учётом раскладки/Shift, Ctrl/Alt/Cmd текст не шлют.
- `ListSearch` (`src/client/modules/list-search.svelte.ts`) накапливает
  введённые буквы и показывает полупрозрачный тёмный блок
  `PopupListSearch.svelte` с белыми буквами; блок гаснет через 3 s или по
  Esc/back геймпада, Backspace стирает символ. Списки с постоянным полем
  (Winetricks, Database) сохраняют прежнее поле поиска без второго блока и
  ищут по началу строки (`find_prefix_match`, `0 === title.indexOf(query)`
  после приведения строки и запроса к нижнему регистру). Списки без поля
  (файлы, Runner, ссылки, настройки, реестр) вводят текст сразу с клавиатуры;
  `find_prefix_or_substring_match` сначала ищет совпадение с начала строки,
  а если его нет — подстроку в середине, оба этапа независимы от регистра.
- `List.keyPageUp/keyPageDown` двигают список на видимую страницу
  (`floor(viewport / itemSize) - 1`, минимум 1 элемент); Page Up/Page Down
  и бамперы L1/R1 геймпада вызывают их во всех списках попапов, включая
  боковые панели действий и журнал выполнения.

### Звуковые эффекты меню

- `assets/sounds/enter.mp3` и `assets/sounds/select.mp3` встроены в бинарь
  через `include_bytes!` в `rust/core/src/sound.rs`; MP3 декодируется в S16
  PCM чистым Rust крейтом `mp3dec` (один проход по кадрам).
- `core.sound.play(kind, volume?)` — синхронная постановка команды в
  фоновый поток `sound-effects`, JS-поток не блокируется. Поток держит один
  аудиовыход и при новой команде обрывает предыдущий звук, поэтому быстрое
  пролистывание меню не копит очередь. Библиотеки грузятся через `dlopen`:
  сначала `libpulse-simple.so.0` (правильный текущий default sink и микшер
  KDE/PipeWire), при сбое — `libasound.so.2` (неблокирующий `snd_pcm_writei`
  + `snd_pcm_wait`/`snd_pcm_drain`; без опроса `snd_pcm_delay`, который
  у pipewire-alsa не опускается до нуля). После клипа backend закрывается,
  поэтому следующий звук заново открывает актуальное устройство; без
  устройства звук молча отключается.
- Громкость `soundVolume` из `settings.json` (по умолчанию 50, диапазон
  0..100) масштабирует семплы только собственного потока приложения;
  системный микшер не трогается.
- Клиентский `Sound` читает `menuSounds`/`soundVolume` при старте, а настройка
  `Prefix → Settings → Menu sounds` (плагин `menu-sounds.ts`, код
  `menuSounds`, подписи `Enable`/`Disable`, описание `Sound effects when
  navigating the menu`) применяет режим сразу. Enter/OK озвучивает
  `Keyboard.press`/`pressKey` (включая геймпад), фактическое перемещение по
  списку — `List.keyDown/keyUp/keyLeft/keyRight` и корневые стрелки `Menu`,
  а Enter в нативном `<input>` — путь `onsubmit`.

## Ограничения v1

- macOS исключён; целевые дистрибутивы — Linux x86_64 (SteamDeck, CachyOS, Kubuntu и др.).
- Automation-тесты не входят в первую версию.
- rar/exe-архивы требуют внешних `unrar`/`7z`; zip/tar/tar.gz/tar.bz2/tar.xz/tar.zst/7z/pol
  распаковываются нативно (7z — через `sevenz-rust2` в `rust/core`).
- Первый запуск скачивает bin-файлы в `<root>/bin`; без установленного wine приложение
  показывает меню, но runner/prefix остаются неинициализированными.
