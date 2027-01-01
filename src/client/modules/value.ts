import {Backgrounds, BiasModes, DxvkModes, FpsModes, FsrModes, FsrSharpening, MouseOverrideAcceleration} from '../../server/modules/plugins/types';

type ValueData = string | boolean | number;

export type ValueParams = {
  value: ValueData,
  labels: ValueLabels,
  type: ValueTypes,
  hidden?: boolean,
};

export type ValueType = {
  value: ValueData,
  title: string,
};

export enum ValueLabels {
  BOOLEAN = 'boolean',
  DXVK_MODE = 'dxvkMode',
  INSTALL = 'install',
  WINVER = 'winver',
  YESNO = 'yesno',
  LAYERS = 'layers',
  LAYER = 'layer',
  DB_LAYERS = 'dbLayers',
  GAME = 'game',
  MANAGE = 'manage',
  OPERATION = 'operation',
  FILE_MANAGER = 'fileManager',
  FSR_MODE = 'fsrMode',
  FSR_STRENGTH = 'fsrStrength',
  BIAS_MODE = 'biasMode',
  MOUSE_OVERRIDE_ACCELERATION = 'mouseOverrideAcceleration',
  BACKGROUND = 'background',
  REGISTRY = 'registry',
  FPS_MODE = 'fpsMode',
  FPS_POSITION = 'fpsPosition',
  FPS_PRESET = 'fpsPreset',
  FPS_LIMIT = 'fpsLimit',
  FPS_FONT_SIZE = 'fpsFontSize',
  FPS_FONT_SCALE = 'fpsFontScale',
  FPS_ROUND_CORNERS = 'fpsRoundCorners',
  FPS_BACKGROUND_ALPHA = 'fpsBackgroundAlpha',
  FPS_TEXT_ALPHA = 'fpsTextAlpha',
  FPS_SAMPLING_PERIOD = 'fpsSamplingPeriod',
}

export enum ValueTypes {
  SELECT = 'select',
  BOOLEAN = 'boolean',
}

export enum GameAction {
  RUN = 'run',
  RUN_STREAM = 'run-stream',
  RUN_FPS = 'run-fps',
  DEBUG = 'debug',
  INFO = 'info',
}

export enum ManageAction {
  SETTINGS = 'settings',
  EDIT_ENV = 'edit-env',
  CHANGE_POSTER = 'change-poster',
  CHANGE_ICON = 'change-icon',
  CHANGE_EXE = 'change-exe',
  CHANGE_WORK_DIR = 'change-work-dir',
  CHANGE_ARGUMENTS = 'change-arguments',
  CHANGE_TITLE = 'change-title',
  DESKTOP_LINK = 'desktop-link',
  REMOVE_DESKTOP_LINK = 'remove-desktop-link',
  MENU_LINK = 'menu-link',
  REMOVE_MENU_LINK = 'remove-menu-link',
  STEAM_LINK = 'steam-link',
  REMOVE_STEAM_LINK = 'remove-steam-link',
  REMOVE_GAME = 'remove-game',
}

export enum LayersAction {
  CREATE = 'create',
  SAVE = 'save',
  CANCEL = 'cancel',
}

export enum LayerAction {
  VIEW = 'view',
  TITLE = 'title',
  ENABLE = 'enable',
  DISABLE = 'disable',
  ADD_DB = 'add-db',
  REMOVE_DB = 'remove-db',
  REMOVE = 'remove',
}

export enum FileManagerAction {
  MOUNT = 'mount',
  EXECUTE = 'execute',
  MOVE = 'move',
  COPY = 'copy',
  SYMLINK = 'symlink',
  IMPORT = 'import',
  SELECT = 'select',
  INSTALL = 'install',
}

export enum DbLayersAction {
  ADD_LAYERS = 'add-layers',
  REMOVE_LAYERS = 'remove-layers',
  DB_REMOVE = 'db-remove',
}

export enum RegistryAction {
  EDIT_VALUE = 'edit-value',
  DELETE_VALUE = 'delete-value',
  ADD_KEY = 'add-key',
  ADD_VALUE = 'add-value',
  ADD_DWORD = 'add-dword',
  DELETE_KEY = 'delete-key',
}

export default class Value {
  private static COLLECTS: { [type in ValueLabels]: ValueType[] } = {
    [ValueLabels.BOOLEAN]: [
      {value: false, title: 'Disable'},
      {value: true, title: 'Enable'},
    ],
    [ValueLabels.DXVK_MODE]: [
      {value: DxvkModes.ENABLE, title: 'Enable'},
      {value: DxvkModes.ENABLE_ASYNC, title: 'Enable & Async'},
      {value: DxvkModes.DISABLE, title: 'Disable'},
    ],
    [ValueLabels.FPS_MODE]: [
      {value: FpsModes.VULKAN, title: 'Vulkan'},
      {value: FpsModes.OPENGL, title: 'OpenGL'},
    ],
    [ValueLabels.FPS_POSITION]: [
      {value: 'top-left', title: 'Top left'},
      {value: 'top-center', title: 'Top center'},
      {value: 'top-right', title: 'Top right'},
      {value: 'middle-left', title: 'Middle left'},
      {value: 'middle-right', title: 'Middle right'},
      {value: 'bottom-left', title: 'Bottom left'},
      {value: 'bottom-center', title: 'Bottom center'},
      {value: 'bottom-right', title: 'Bottom right'},
    ],
    [ValueLabels.FPS_PRESET]: [
      {value: -1, title: 'Default'},
      {value: 1, title: 'FPS only'},
      {value: 2, title: 'Horizontal'},
      {value: 3, title: 'Extended'},
      {value: 4, title: 'Detailed'},
    ],
    [ValueLabels.FPS_LIMIT]: [
      {value: 0, title: 'Unlimited'},
      {value: 30, title: '30 FPS'},
      {value: 60, title: '60 FPS'},
      {value: 90, title: '90 FPS'},
      {value: 120, title: '120 FPS'},
      {value: 144, title: '144 FPS'},
      {value: 165, title: '165 FPS'},
      {value: 240, title: '240 FPS'},
    ],
    [ValueLabels.FPS_FONT_SIZE]: [
      {value: 16, title: '16 px'},
      {value: 18, title: '18 px'},
      {value: 20, title: '20 px'},
      {value: 24, title: '24 px'},
      {value: 28, title: '28 px'},
      {value: 32, title: '32 px'},
    ],
    [ValueLabels.FPS_FONT_SCALE]: [
      {value: 0.75, title: '0.75x'},
      {value: 1, title: '1x'},
      {value: 1.25, title: '1.25x'},
      {value: 1.5, title: '1.5x'},
    ],
    [ValueLabels.FPS_ROUND_CORNERS]: [
      {value: 0, title: '0 px'},
      {value: 4, title: '4 px'},
      {value: 8, title: '8 px'},
      {value: 12, title: '12 px'},
      {value: 16, title: '16 px'},
    ],
    [ValueLabels.FPS_BACKGROUND_ALPHA]: [
      {value: 0.2, title: '20%'},
      {value: 0.35, title: '35%'},
      {value: 0.5, title: '50%'},
      {value: 0.65, title: '65%'},
      {value: 0.8, title: '80%'},
    ],
    [ValueLabels.FPS_TEXT_ALPHA]: [
      {value: 0.6, title: '60%'},
      {value: 0.75, title: '75%'},
      {value: 0.85, title: '85%'},
      {value: 1, title: '100%'},
    ],
    [ValueLabels.FPS_SAMPLING_PERIOD]: [
      {value: 250, title: '250 ms'},
      {value: 500, title: '500 ms'},
      {value: 1000, title: '1000 ms'},
    ],
    [ValueLabels.GAME]: [
      {value: GameAction.RUN, title: 'Play'},
      {value: GameAction.RUN_STREAM, title: 'Play & Stream'},
      {value: GameAction.RUN_FPS, title: 'Play & FPS'},
      {value: GameAction.DEBUG, title: 'Debug'},
      {value: GameAction.INFO, title: 'Info'},
    ],
    [ValueLabels.MANAGE]: [
      {value: ManageAction.SETTINGS, title: 'Settings'},
      {value: ManageAction.EDIT_ENV, title: 'Edit env'},
      {value: ManageAction.CHANGE_POSTER, title: 'Change poster'},
      {value: ManageAction.CHANGE_ICON, title: 'Change icon'},
      {value: ManageAction.CHANGE_EXE, title: 'Change exe'},
      {value: ManageAction.CHANGE_WORK_DIR, title: 'Change work dir'},
      {value: ManageAction.CHANGE_ARGUMENTS, title: 'Change arguments'},
      {value: ManageAction.CHANGE_TITLE, title: 'Change title'},
      {value: ManageAction.DESKTOP_LINK, title: 'Create desktop link'},
      {value: ManageAction.REMOVE_DESKTOP_LINK, title: 'Remove desktop link'},
      {value: ManageAction.MENU_LINK, title: 'Create menu link'},
      {value: ManageAction.REMOVE_MENU_LINK, title: 'Remove menu link'},
      {value: ManageAction.STEAM_LINK, title: 'Create Steam link'},
      {value: ManageAction.REMOVE_STEAM_LINK, title: 'Remove Steam link'},
      {value: ManageAction.REMOVE_GAME, title: 'Remove'},
    ],
    [ValueLabels.INSTALL]: [
      {value: false, title: 'Install'},
      {value: true, title: 'Uninstall'},
    ],
    [ValueLabels.WINVER]: [
      {value: 'win10', title: 'Windows 10'},
      {value: 'win7', title: 'Windows 7'},
      {value: 'winxp', title: 'Windows XP'},
    ],
    [ValueLabels.YESNO]: [
      {value: false, title: 'No'},
      {value: true, title: 'Yes'},
    ],
    [ValueLabels.LAYERS]: [
      {value: LayersAction.CREATE, title: 'Start session'},
      {value: LayersAction.SAVE, title: 'Save session'},
      {value: LayersAction.CANCEL, title: 'Cancel'},
    ],
    [ValueLabels.DB_LAYERS]: [
      {value: DbLayersAction.ADD_LAYERS, title: 'Add to layers'},
      {value: DbLayersAction.REMOVE_LAYERS, title: 'Remove from layers'},
      {value: DbLayersAction.DB_REMOVE, title: 'Remove'},
    ],
    [ValueLabels.LAYER]: [
      {value: LayerAction.VIEW, title: 'View'},
      {value: LayerAction.TITLE, title: 'Change title'},
      {value: LayerAction.ENABLE, title: 'Enable'},
      {value: LayerAction.DISABLE, title: 'Disable'},
      {value: LayerAction.ADD_DB, title: 'Add to database'},
      {value: LayerAction.REMOVE_DB, title: 'Remove from database'},
      {value: LayerAction.REMOVE, title: 'Remove'},
    ],
    [ValueLabels.FSR_MODE]: [
      {value: FsrModes.DISABLE, title: 'Disable'},
      {value: FsrModes.ULTRA, title: 'Ultra (1.3x scaling)'},
      {value: FsrModes.QUALITY, title: 'Quality (1.5x scaling)'},
      {value: FsrModes.BALANCED, title: 'Balanced (1.7x scaling)'},
      {value: FsrModes.PERFORMANCE, title: 'Performance (2x scaling)'},
    ],
    [ValueLabels.BIAS_MODE]: [
      {value: BiasModes.DISABLE, title: 'Disable'},
      {value: BiasModes.ULTRA, title: 'Ultra'},
      {value: BiasModes.QUALITY, title: 'Quality'},
      {value: BiasModes.BALANCED, title: 'Balanced'},
      {value: BiasModes.PERFORMANCE, title: 'Performance'},
    ],
    [ValueLabels.MOUSE_OVERRIDE_ACCELERATION]: [
      {value: MouseOverrideAcceleration.ENABLE, title: 'Enable (Default)'},
      {value: MouseOverrideAcceleration.DISABLE, title: 'Disable'},
      {value: MouseOverrideAcceleration.FORCE, title: 'Force'},
    ],
    [ValueLabels.BACKGROUND]: [
      {value: Backgrounds.RANDOM, title: 'Random (every launch)'},
      {value: Backgrounds.BREATHE, title: 'Breathe'},
      {value: Backgrounds.FIVE_HUNDRED, title: '5-100'},
      {value: Backgrounds.CHILLY_WAVES_2, title: 'Chilly waves 2'},
      {value: Backgrounds.MENU_EFFECT, title: 'Menu effect'},
      {value: Backgrounds.NOISE_SCULPTOR_SHAPE, title: 'Noise sculptor shape'},
      {value: Backgrounds.PLASMA_WAVES, title: 'Plasma waves'},
      {value: Backgrounds.SIN_MOVE, title: 'Sin move'},
      {value: Backgrounds.SINEBABE, title: 'Sinebabe'},
      {value: Backgrounds.WAVING_LIGHTS, title: 'Waving lights'},
      {value: Backgrounds.GLOW_SINE_WAVES, title: 'Glow sine waves'},
      {value: Backgrounds.COOL_WAVE_FORM, title: 'Cool wave form'},
      {value: Backgrounds.COOL_WAVE_SHADER_2, title: 'Cool wave shader 2'},
      {value: Backgrounds.COSMIC_STRANDS, title: 'Cosmic Strands'},
      {value: Backgrounds.LASER_LANDSCAPE, title: 'Laser Landscape'},
      {value: Backgrounds.NEON_WAVES_GREEN, title: 'Neon waves green'},
      {value: Backgrounds.SIGNAL_FIRST_WAVE, title: 'Signal - First Wave'},
      {value: Backgrounds.WAVE_DANCE, title: 'WaveDance'},
      {value: Backgrounds.LAVA_SINE_AND_COSINE_WAVES, title: 'Lava sine and cosine waves'},
      {value: Backgrounds.MAXWELL_145, title: 'Maxwell 145'},
      {value: Backgrounds.SOME_SINUS_WAVES, title: 'Some sinus waves'},
      {value: Backgrounds.VISU_737, title: 'Visu 737'},
      {value: Backgrounds.WAVES01, title: 'Waves01'},
    ],
    [ValueLabels.FSR_STRENGTH]: [
      {value: FsrSharpening.SHARP, title: 'Level 0 (Sharp)'},
      {value: FsrSharpening.LEVEL1, title: 'Level 1'},
      {value: FsrSharpening.DEFAULT, title: 'Level 2 (Default)'},
      {value: FsrSharpening.LEVEL3, title: 'Level 3'},
      {value: FsrSharpening.LEVEL4, title: 'Level 4'},
      {value: FsrSharpening.BLUR, title: 'Level 5 (Blur)'},
    ],
    [ValueLabels.FILE_MANAGER]: [
      {value: FileManagerAction.MOUNT, title: 'Mount'},
      {value: FileManagerAction.EXECUTE, title: 'Execute'},
      {value: FileManagerAction.MOVE, title: 'Move'},
      {value: FileManagerAction.COPY, title: 'Copy'},
      {value: FileManagerAction.SYMLINK, title: 'Create symlink'},
      {value: FileManagerAction.IMPORT, title: 'Import'},
      {value: FileManagerAction.SELECT, title: 'Select'},
      {value: FileManagerAction.INSTALL, title: 'Install'},
    ],
    [ValueLabels.OPERATION]: [],
    [ValueLabels.REGISTRY]: [
      {value: RegistryAction.EDIT_VALUE, title: 'Edit value'},
      {value: RegistryAction.DELETE_VALUE, title: 'Delete value'},
      {value: RegistryAction.ADD_KEY, title: 'New subkey'},
      {value: RegistryAction.ADD_VALUE, title: 'New string value'},
      {value: RegistryAction.ADD_DWORD, title: 'New DWORD value'},
      {value: RegistryAction.DELETE_KEY, title: 'Delete this key'},
    ],
  };

  private value: ValueData;
  private readonly hidden: boolean;
  private readonly type: ValueLabels;

  constructor(params: ValueParams) {
    this.type = params.labels;
    this.value = params.value;
    this.hidden = Boolean(params.hidden);
  }

  public isVisible(): boolean { return !this.hidden; }
  public getValue(): ValueData { return this.value; }

  public getValueFormatted(): string {
    const list: ValueType[] = this.getList();

    for (const value of list) {
      if (value.value === this.value) {
        return value.title;
      }
    }

    return String(this.value);
  }

  public getIndexValue(): number {
    const list: ValueType[] = this.getList();

    for (let i: number = 0, max: number = list.length; i < max; i++) {
      if (list[i].value === this.value) {
        return i;
      }
    }

    return 0;
  }

  public setValue(value: ValueData): void { this.value = value; }
  public getList(): ValueType[] { return Value.COLLECTS[this.type]; }
}
