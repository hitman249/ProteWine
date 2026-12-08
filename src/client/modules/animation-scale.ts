/**
 * Отладочный множитель длительности анимаций интерфейса.
 *
 * `PROTEWINE_ANIM_SCALE=10` замедляет все переходы в десять раз, чтобы
 * промежуточные кадры можно было снять скриншотом. Без переменной множитель
 * равен единице и длительности совпадают с эталоном.
 */
export const ANIMATION_SCALE: number = ((): number => {
  const raw: string | undefined = core.env.get('PROTEWINE_ANIM_SCALE');
  const parsed: number = Number(raw);
  return Number.isFinite(parsed) && parsed > 0 ? parsed : 1;
})();
