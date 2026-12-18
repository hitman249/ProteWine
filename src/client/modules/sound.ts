import {AbstractModule} from '../../server/modules/abstract-module';
import {DEFAULT_SOUND_VOLUME} from '../../server/modules/settings';
import type Api from './api';

export enum SoundEffect {
  ENTER = 'enter',
  SELECT = 'select',
}

/**
 * Звуковые эффекты интерфейса. Настройка `menuSounds` из `settings.json`
 * включает/выключает звук, громкость `soundVolume` (по умолчанию 50%)
 * применяется только к потоку самого приложения — системный микшер не
 * меняется.
 */
export default class Sound extends AbstractModule {
  private enabled: boolean = true;
  private volume: number = DEFAULT_SOUND_VOLUME;
  private readonly api: Api;

  constructor(api: Api) {
    super();
    this.api = api;
  }

  public async init(): Promise<void> {
    try {
      this.configure(await this.api.getSettings().get());
    } catch (error: unknown) {
      console.warn('[ProteWine] sound settings failed:', error);
    }
  }

  public configure(config: {menuSounds?: boolean, soundVolume?: number}): void {
    this.enabled = Boolean(config?.menuSounds ?? true);
    this.volume = this.normalizeVolume(config?.soundVolume ?? DEFAULT_SOUND_VOLUME);
  }

  public setEnabled(value: boolean): void {
    this.enabled = Boolean(value);
  }

  public isEnabled(): boolean {
    return this.enabled;
  }

  public setVolume(value: number): void {
    this.volume = this.normalizeVolume(value);
  }

  public getVolume(): number {
    return this.volume;
  }

  public play(effect: SoundEffect): void {
    if (!this.enabled) {
      return;
    }

    try {
      core.sound.play(effect, this.volume);
    } catch (error: unknown) {
      console.error('[ProteWine] sound playback failed:', error);
    }
  }

  public playEnter(): void {
    this.play(SoundEffect.ENTER);
  }

  public playSelect(): void {
    this.play(SoundEffect.SELECT);
  }

  private normalizeVolume(value: number): number {
    const volume: number = Number(value);

    if (!Number.isFinite(volume)) {
      return DEFAULT_SOUND_VOLUME;
    }

    return Math.min(100, Math.max(0, Math.round(volume)));
  }
}
