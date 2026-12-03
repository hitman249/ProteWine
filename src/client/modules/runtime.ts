import Api from './api.ts';
import Keyboard from './keyboard.ts';
import Popup from './popup.ts';

/**
 * The client-side application object from the Electron build, minus
 * `window.$app` and the IPC API. It owns UI state only; every backend call goes
 * straight to the in-process server through `Api`.
 */
export default class ClientApp {
  private readonly API: Api = new Api();
  private readonly POPUP: Popup = new Popup();
  private readonly KEYBOARD: Keyboard = new Keyboard();

  public async init(): Promise<void> {
    const modules = [this.KEYBOARD, this.POPUP, this.API];
    for await (const module of modules) {
      await module.init();
    }
  }

  public getKeyboard(): Keyboard { return this.KEYBOARD; }
  public getPopup(): Popup { return this.POPUP; }
  public getApi(): Api { return this.API; }
}

export const client: ClientApp = new ClientApp();
