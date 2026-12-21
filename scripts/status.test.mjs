import test from 'node:test'
import assert from 'node:assert/strict'
import { statusRows, setupSteps, providerInfo } from '../public/status.js'
import { voiceOptions, voiceCostLabel, audioUnavailableText } from '../public/voice-catalog.js'
import { desktopAccess, accessPrompt } from '../public/access.js'

const linuxSupports = {
  platform: 'linux', desktop_control: true, takeover_monitor: false,
  screen_capture: true, credential_store: false, global_shortcut: false,
}
const kde = (patch = {}) => ({
  supports: linuxSupports,
  permissions: { accessibility: true, monitor: false, monitor_allowed: true, capture: true, microphone: false },
  prefs: { vessel: 'kilo', voice: 'text', screen: true, pixels: false, onboarded: false, local_only: false },
  keys: { kilo: true, google: false, fish: false },
  sources: { kilo: 'vault' },
  executor: 'kilo-auto/free · Kilo',
  state: 'idle', mode: 'drive', needs: '',
  ...patch,
})
const byId = (rows, id) => rows.find((r) => r.id === id)

test('KDE Wayland ready: consent-on-first-click, honest takeover limit, text-only default', () => {
  const rows = statusRows(kde())
  assert.deepEqual(rows.map((r) => r.id),
    ['desktop-control', 'screen-capture', 'takeover-stop', 'credential-store', 'provider', 'voice'])
  const desktop = byId(rows, 'desktop-control')
  assert.equal(desktop.state, 'attention')
  assert.match(desktop.label, /consent needed on first click/)
  assert.match(desktop.next, /approve the KDE dialog once per run/)
  const stop = byId(rows, 'takeover-stop')
  assert.match(stop.meaning, /moving the mouse will not pause/)
  assert.match(stop.meaning, /Stop button or Esc twice/)
  assert.match(stop.meaning, /sharing indicator/)
  assert.equal(byId(rows, 'screen-capture').state, 'ready')
  assert.equal(byId(rows, 'credential-store').state, 'ready')
  assert.match(byId(rows, 'provider').label, /Kilo.*key present/)
  const voice = byId(rows, 'voice')
  assert.equal(voice.state, 'off')
  assert.match(voice.label, /Text only \(recommended default\)/)
  for (const r of rows) assert(r.label && r.meaning && r.next, r.id)
})

test('KDE consent granted and declined are distinct, actionable states', () => {
  const granted = byId(statusRows(kde(), { portalConsent: 'granted' }), 'desktop-control')
  assert.equal(granted.state, 'ready')
  const declined = byId(statusRows(kde(), { portalConsent: 'declined' }), 'desktop-control')
  assert.equal(declined.state, 'attention')
  assert.match(declined.label, /declined/)
  assert.match(declined.next, /approve the KDE dialog/)
  // doctor-report shape is accepted too
  const viaLinux = byId(statusRows(kde({ linux: { input_session: 'declined' } })), 'desktop-control')
  assert.match(viaLinux.label, /declined/)
})

test('Missing AT-SPI or portal is unavailable with the install/fix step, never a hang', () => {
  const noAx = kde({ permissions: { accessibility: false, monitor_allowed: true, capture: true } })
  assert.equal(byId(statusRows(noAx), 'desktop-control').state, 'unavailable')
  assert.match(byId(statusRows(noAx), 'desktop-control').next, /Accessibility/)
  const noPortal = kde({ permissions: { accessibility: true, monitor_allowed: false, capture: false } })
  const rows = statusRows(noPortal)
  assert.match(byId(rows, 'desktop-control').next, /xdg-desktop-portal-kde/)
  assert.equal(byId(rows, 'screen-capture').state, 'attention')
})

test('Wallet locked: session-only key is explained, wallet never required', () => {
  const rows = statusRows(kde({ sources: { kilo: 'session' } }))
  const cred = byId(rows, 'credential-store')
  assert.equal(cred.state, 'attention')
  assert.match(cred.label, /Session-only/)
  assert.match(cred.meaning, /forgotten when Hover quits/)
  assert.match(cred.meaning, /No wallet is required/)
  const env = byId(statusRows(kde({ sources: { kilo: 'home' } })), 'credential-store')
  assert.match(env.label, /\.env/)
})

test('Provider health: missing Kilo key, free note, and no secret values ever', () => {
  const missing = byId(statusRows(kde({ keys: { kilo: false }, sources: {} })), 'provider')
  assert.equal(missing.state, 'attention')
  assert.match(missing.label, /key missing/)
  assert.match(missing.meaning, /cost nothing/)
  const secret = 'kilo_pat_DO_NOT_LEAK'
  const rows = statusRows(kde({ keys: { kilo: secret }, sources: { kilo: secret } }))
  assert(!JSON.stringify(rows).includes(secret))
  assert.equal(providerInfo(kde()).key, 'kilo')
})

test('Fish selected is a paid warning; Gemini free options carry their limits', () => {
  for (const id of ['fish', 'fish_realtime']) {
    const voice = byId(statusRows(kde({ prefs: { ...kde().prefs, voice: id }, keys: { fish: true } })), 'voice')
    assert.equal(voice.state, 'paid', id)
    assert.match(voice.label, /PAID/)
    assert.match(voice.next, /Text only or a free Gemini/)
  }
  const duplex = byId(statusRows(kde({
    prefs: { ...kde().prefs, voice: 'duplex' }, keys: { google: true },
  })), 'voice')
  assert.equal(duplex.state, 'ready')
  assert.match(duplex.meaning, /5 requests a day/)
  const live = byId(statusRows(kde({
    prefs: { ...kde().prefs, voice: 'gemini' }, keys: { google: false },
  })), 'voice')
  assert.equal(live.state, 'attention')
  assert.match(live.meaning, /20 requests a day/)
})

test('Audio unavailable is a clear state with a text fallback, not a hang', () => {
  const voice = byId(statusRows(kde({
    prefs: { ...kde().prefs, voice: 'gemini4' }, keys: { google: true },
  }), { audioSupported: false }), 'voice')
  assert.equal(voice.state, 'unavailable')
  assert.match(voice.meaning, /no call is running/)
  assert.match(voice.meaning, /Text only keeps working/)
  assert.match(voice.next, /Stay on Text only/)
  // Unprobed microphone flag on Linux must not be read as unavailable.
  const unknown = byId(statusRows(kde({
    prefs: { ...kde().prefs, voice: 'gemini4' }, keys: { google: true },
  })), 'voice')
  assert.equal(unknown.state, 'ready')
  assert.match(audioUnavailableText('duplex'), /Gemini Live Duplex 1 cannot start/)
})

test('Voice catalog keeps saved IDs, marks Fish paid and text recommended', () => {
  assert.deepEqual(Object.keys(voiceOptions).sort(),
    ['duplex', 'fish', 'fish_realtime', 'gemini', 'gemini4', 'text'])
  assert.equal(voiceOptions.text.recommended, true)
  assert.equal(voiceOptions.fish.cost, 'paid')
  assert.equal(voiceOptions.fish_realtime.cost, 'paid')
  for (const id of ['gemini', 'duplex', 'gemini4']) assert.equal(voiceOptions[id].cost, 'free')
  assert.match(voiceCostLabel('fish'), /\(paid\)$/)
  assert.match(voiceCostLabel('duplex'), /\(free\)$/)
})

test('First-run checklist order and done/todo derivation', () => {
  const fresh = setupSteps(kde({ keys: { kilo: false }, sources: {} }))
  assert.deepEqual(fresh.map((s) => s.id),
    ['provider-key', 'test-connection', 'desktop-consent', 'test-click', 'stop'])
  assert.deepEqual(fresh.map((s) => s.state), ['todo', 'todo', 'todo', 'todo', 'todo'])
  assert.match(fresh[0].detail, /kilo_pat_/)
  assert.match(fresh[4].detail, /cannot pause Hover when you move the mouse/)

  const mid = setupSteps(kde(), { providerTested: true })
  assert.deepEqual(mid.map((s) => s.state), ['done', 'done', 'todo', 'todo', 'todo'])
  assert.match(mid[2].next, /approve the KDE dialog/)

  const done = setupSteps(kde(), {
    providerTested: true, portalConsent: 'granted', testClickDone: true, stopKnown: true,
  })
  assert.deepEqual(done.map((s) => s.state), ['done', 'done', 'done', 'done', 'done'])

  const declined = setupSteps(kde(), { portalConsent: 'declined' })
  assert.match(declined[2].detail, /declined/)
})

test('Linux access prompt uses portal consent, not macOS reconnecting', () => {
  const s = kde()
  assert.equal(desktopAccess(s.permissions, s.supports).ready, true)
  assert.equal(desktopAccess(s.permissions, s.supports).reconnecting, false)
  const prompt = accessPrompt(s, '', true)
  assert.equal(prompt.label, '')
  assert.match(prompt.hint, /KDE will ask for consent/)
  const noPortal = kde({ permissions: { accessibility: true, monitor_allowed: false } })
  assert.deepEqual(accessPrompt(noPortal, '', true).steps, [['monitor', 'Remote-desktop portal']])
  // Without supports, legacy behaviour is unchanged.
  assert.equal(desktopAccess({ accessibility: true, monitor_allowed: true }).reconnecting, true)
})

test('Running state surfaces stop; empty snapshot never throws', () => {
  const stop = byId(statusRows(kde({ state: 'running' })), 'takeover-stop')
  assert.equal(stop.state, 'attention')
  assert.match(stop.label, /stop it explicitly/)
  assert.equal(statusRows().length, 6)
  assert.equal(setupSteps().length, 5)
  assert.equal(statusRows(null).length, 6)
})
