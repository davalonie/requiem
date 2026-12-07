// What the «Cuentas» panel says about an account (#21): what is ready and what is still pending.
export function accountStatus(a) {
  if (!a.library_id) return {text: 'Biblioteca pendiente: repite el alta con el mismo usuario y contraseña', ready: false, retry: false};
  if (a.aurral === 'pending') return {text: 'Biblioteca lista · Recomendaciones pendientes', ready: false, retry: true};
  if (a.aurral === 'off') return {text: 'Biblioteca lista · Recomendaciones no configuradas', ready: true, retry: false};
  return {text: 'Biblioteca y recomendaciones listas', ready: true, retry: false};
}
