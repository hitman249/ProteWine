import Api from './api.ts';
import Gamepad from './gamepad.ts';
import Keyboard from './keyboard.ts';
import Popup from './popup.ts';
import Sound from './sound.ts';

/**
 * The client-side application object from the Electron build, minus
 * `window.$app` and the IPC API. It owns UI state only; every backend call goes
 * straight to the in-process server through `Api`.
 */
export default class ClientApp {
  private readonly API: Api = new Api();
  private readonly POPUP: Popup = new Popup();
  private readonly SOUND: Sound = new Sound(this.API);
  private readonly KEYBOARD: Keyboard = new Keyboard(this.SOUND);
  private readonly GAMEPAD: Gamepad = new Gamepad(this.KEYBOARD, this.API);

  public async init(): Promise<void> {
    const modules = [this.KEYBOARD, this.POPUP, this.API, this.SOUND, this.GAMEPAD];
    for await (const module of modules) {
      await module.init();
    }
  }

  /** Событие `windowState` из Rust-хоста: фокус/свёрнутость окна. */
  public handleWindowEvent(event: {eventType?: string, windowActive?: boolean, windowMinimized?: boolean}): void {
    if ('windowState' !== event?.eventType) {
      return;
    }

    this.GAMEPAD.setWindowState(Boolean(event.windowActive), Boolean(event.windowMinimized));
  }

  public getKeyboard(): Keyboard { return this.KEYBOARD; }
  public getPopup(): Popup { return this.POPUP; }
  public getApi(): Api { return this.API; }
  public getSound(): Sound { return this.SOUND; }
  public getGamepad(): Gamepad { return this.GAMEPAD; }
}

export const client: ClientApp = new ClientApp();
