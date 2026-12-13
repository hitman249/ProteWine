import {Backgrounds, BiasModes, DxvkModes, FsrModes, FsrSharpening, MouseOverrideAcceleration} from '../../server/modules/plugins/types';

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
}

export enum ValueTypes {
  SELECT = 'select',
  BOOLEAN = 'boolean',
}

export enum GameAction {
  RUN = 'run',
  DEBUG = 'debug',
  INFO = 'info',
}

export enum ManageAction {
  SETTINGS = 'settings',
  CHANGE_POSTER = 'change-poster',
  CHANGE_ICON = 'change-icon',
  CHANGE_EXE = 'change-exe',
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
    [ValueLabels.GAME]: [
      {value: GameAction.RUN, title: 'Play'},
      {value: GameAction.DEBUG, title: 'Debug'},
      {value: GameAction.INFO, title: 'Info'},
    ],
    [ValueLabels.MANAGE]: [
      {value: ManageAction.SETTINGS, title: 'Settings'},
      {value: ManageAction.CHANGE_POSTER, title: 'Change poster'},
      {value: ManageAction.CHANGE_ICON, title: 'Change icon'},
      {value: ManageAction.CHANGE_EXE, title: 'Change exe'},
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
