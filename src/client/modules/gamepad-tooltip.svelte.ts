/**
 * Всплывающие подсказки о подключении/отключении геймпада в левом нижнем углу.
 * Модуль `.svelte.ts` переживает пересборку UI, как и другие runes-модули.
 */

export type GamepadNoticeKind = 'connected' | 'disconnected';

export type GamepadNotice = {
  id: number,
  text: string,
  leaving: boolean,
};

const VISIBLE_MS: number = 3000;
const LEAVE_MS: number = 220;
const MAX_NOTICES: number = 4;
const MAX_TEXT_LENGTH: number = 80;

export const gamepad_tooltip: {notices: GamepadNotice[]} = $state({notices: []});

let nextId: number = 1;

function cleanDeviceName(name: string): string {
  const trimmed: string = String(name || '').replace(/\s+/g, ' ').trim();
  if (!trimmed) {
    return 'Unknown gamepad';
  }

  return trimmed.length > MAX_TEXT_LENGTH
    ? `${trimmed.slice(0, MAX_TEXT_LENGTH - 1)}…`
    : trimmed;
}

export function push_gamepad_notice(kind: GamepadNoticeKind, name: string): void {
  const device: string = cleanDeviceName(name);
  const text: string = 'connected' === kind
    ? `Gamepad connected: ${device}`
    : `Gamepad disconnected: ${device}`;
  const id: number = nextId++;

  gamepad_tooltip.notices.push({id, text, leaving: false});

  while (gamepad_tooltip.notices.length > MAX_NOTICES) {
    gamepad_tooltip.notices.shift();
  }

  setTimeout((): void => {
    const notice: GamepadNotice | undefined = gamepad_tooltip.notices.find(
      (item: GamepadNotice): boolean => item.id === id,
    );

    if (notice) {
      notice.leaving = true;
    }

    setTimeout((): void => {
      const index: number = gamepad_tooltip.notices.findIndex(
        (item: GamepadNotice): boolean => item.id === id,
      );

      if (-1 !== index) {
        gamepad_tooltip.notices.splice(index, 1);
      }
    }, LEAVE_MS);
  }, VISIBLE_MS);
}
