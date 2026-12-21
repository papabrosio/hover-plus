import test from 'node:test'
import assert from 'node:assert/strict'
import { readFile } from 'node:fs/promises'
import { resolveTheme } from '../public/theme.js'

test('Fixed choices override the OS and system appearance tracks it', () => {
  assert.equal(resolveTheme('dark', false), 'dark')
  assert.equal(resolveTheme('light', true), 'light')
  assert.equal(resolveTheme('system', true), 'dark')
  assert.equal(resolveTheme('system', false), 'light')
  assert.equal(resolveTheme(undefined, true), 'dark')
})

test('OLED stays OLED regardless of the OS setting', () => {
  assert.equal(resolveTheme('oled', true), 'oled')
  assert.equal(resolveTheme('oled', false), 'oled')
})

const css = () => readFile(new URL('../public/app.css', import.meta.url), 'utf8')

test('Interface colours are drawn from the theme roles', async () => {
  const themed = (await css()).replace(
    /:root(\[data-theme='(?:dark|oled)'\])? \{[^}]*--theme-scheme[^}]*\}/g,
    '',
  )
  const fixed = /\.iris|voice-channel|voice-output|\.resting|\.rest-fold/
  const literals = []
  for (const [, selector, body] of themed.matchAll(/([^{}]+)\{([^{}]*)\}/g)) {
    if (fixed.test(selector)) continue
    for (const [decl] of body.matchAll(/[-\w]+\s*:[^;]*/g))
      if (!/^\s*(-webkit-)?mask/.test(decl) && /#[0-9a-f]{3,8}\b|\brgba?\(|(?<![-\w])(white|black)(?![-\w])/i.test(decl))
        literals.push(selector.trim() + ' ' + decl.trim())
  }
  assert.deepEqual(literals, [])
})

// scripts/contrast.mjs samples rendered pages and does not export its maths,
// so compute WCAG ratios directly from the OLED palette declared in app.css.
const luminance = (hex) =>
  [0, 2, 4]
    .map((i) => parseInt(hex.slice(i + 1, i + 3), 16) / 255)
    .map((v) => (v <= 0.04045 ? v / 12.92 : ((v + 0.055) / 1.055) ** 2.4))
    .reduce((sum, v, i) => sum + [0.2126, 0.7152, 0.0722][i] * v, 0)
const ratio = (a, b) => {
  const [x, y] = [luminance(a), luminance(b)]
  return (Math.max(x, y) + 0.05) / (Math.min(x, y) + 0.05)
}

test('OLED is true black with AAA text contrast', async () => {
  const block = (await css()).match(/:root\[data-theme='oled'\] \{([^}]*)\}/)[1]
  const vars = Object.fromEntries(
    [...block.matchAll(/(--[\w-]+):\s*(#[0-9a-f]{6})/gi)].map(([, k, v]) => [k, v]),
  )
  assert.equal(vars['--theme-background'], '#000000')
  assert.equal(vars['--night'], '#000000')
  assert.equal(vars['--panel'], '#000000')
  for (const surface of ['--theme-background', '--panel-hi', '--raised'])
    for (const text of [
      '--theme-foreground',
      '--ink',
      '--muted',
      '--dim',
      '--accent',
      '--accent-low',
      '--red',
      '--success',
      '--ice',
    ])
      assert.ok(
        ratio(vars[text], vars[surface]) >= 7,
        `${text} on ${surface} is ${ratio(vars[text], vars[surface]).toFixed(2)}:1, below 7:1`,
      )
})

test('Reduced motion and visible keyboard focus are honoured', async () => {
  const sheet = await css()
  assert.match(sheet, /@media \(prefers-reduced-motion: reduce\) \{[^}]*\*::before/)
  assert.match(sheet, /animation-iteration-count: 1 !important/)
  assert.match(sheet, /transition-duration: 0\.01ms !important/)
  assert.match(sheet, /:is\(a, summary, \[tabindex\][^{]*\):focus-visible/)
  assert.match(sheet, /:root\[data-theme='oled'\][^{]*:focus-visible/)
})
