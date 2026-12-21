let system
let current = 'system'

export function resolveTheme(theme, systemDark = false) {
  // Fixed choices (including true-black OLED) ignore the OS setting;
  // only 'system' — and any unknown or missing value — tracks it.
  if (theme === 'light' || theme === 'dark' || theme === 'oled') return theme
  return systemDark ? 'dark' : 'light'
}

function paint() {
  const root = document.documentElement
  const next = resolveTheme(current, system.matches)
  if (root.dataset.theme === next) return
  // Change text and backgrounds together, even on controls with hover transitions.
  root.classList.add('changing-theme')
  root.dataset.theme = next
  void root.offsetWidth
  root.classList.remove('changing-theme')
}

export function applyTheme(appearance) {
  if (!appearance?.theme) return
  current = appearance.theme
  paint()
}

export function startTheme() {
  system = matchMedia('(prefers-color-scheme: dark)')
  paint()
  system.addEventListener('change', paint)
}
