// Plain-language capability/status dashboard logic for Hover+.
//
// Pure functions over the settings snapshot the shell already sends
// (see engine snapshot + shell "snapshot": prefs, keys as booleans,
// sources, permissions, supports, state, mode, needs, executor,
// voice_active). No network, no DOM, no secret values: key presence is
// read as a boolean and source names are mapped through a whitelist, so
// nothing secret can leak into a row even if a caller passes more.
//
// Optional inputs the snapshot does not carry yet can be supplied via
// opts (or as same-named snapshot fields when the shell grows them):
//   portalConsent: 'granted' | 'declined' | 'not-requested'
//     (Linux doctor report calls this linux.input_session)
//   audioSupported: boolean  (webview mic/WebRTC/AudioWorklet check,
//     as connections.js computes for its "Audio unavailable" badge)
//   providerTested / testClickDone / stopKnown: booleans for setupSteps
//   stopShortcut: string label for a bound stop shortcut, if any
import { voiceOptions, audioUnavailableText } from './voice-catalog.js'

const PROVIDERS = {
  kilo: { name: 'Kilo', key: 'kilo', keyName: 'Kilo token (kilo_pat_)', free: true },
  gemini: { name: 'Gemini 4 Neon', key: 'google', keyName: 'Google AI key' },
  carbon: { name: 'Gemini 4 Carbon', key: 'google', keyName: 'Google AI key' },
  openai: { name: 'OpenAI API', key: 'openai', keyName: 'OpenAI API key' },
  anthropic: { name: 'Anthropic API', key: 'anthropic', keyName: 'Anthropic API key' },
  compatible: { name: 'Compatible API', key: 'compatible', keyName: 'Compatible API key' },
  local: { name: 'Local model', key: null },
  codex: { name: 'Codex CLI', key: null, account: true },
  claude: { name: 'Claude CLI', key: null, account: true },
}

const SOURCE_LABELS = {
  vault: 'system credential store (KDE Wallet / GNOME Keyring)',
  session: 'session only, in memory',
  home: 'home configuration file (~/.env)',
  environment: 'process environment',
}

const row = (id, title, state, label, meaning, next) => ({ id, title, state, label, meaning, next })

function consentOf(s, opts) {
  const raw = opts.portalConsent || s.portal_consent || s.linux?.input_session || ''
  if (/grant/i.test(raw)) return 'granted'
  if (/declin/i.test(raw)) return 'declined'
  return 'not-requested'
}

function audioOf(s, opts) {
  if (typeof opts.audioSupported === 'boolean') return opts.audioSupported
  if (typeof s.audio_supported === 'boolean') return s.audio_supported
  return null // unknown: never guess "unavailable" from an unprobed mic flag
}

function desktopRow(s, opts) {
  const sup = s.supports || {}
  const p = s.permissions || {}
  const linux = sup.platform === 'linux'
  if (sup.desktop_control === false)
    return row('desktop-control', 'Desktop control', 'unavailable', 'Unavailable on this system',
      'This build has no desktop-control adapter for your operating system. Chat, research and memory still work.',
      'Nothing to fix here; use Hover for chat and research, or run it on KDE Plasma (Linux), macOS or Windows.')
  if (linux) {
    if (!p.accessibility)
      return row('desktop-control', 'Desktop control', 'unavailable', 'Cannot read other windows yet',
        'Hover reads window titles and control labels through AT-SPI accessibility, which is off or unreachable.',
        'Turn on accessibility (KDE System Settings → Accessibility; Qt apps may need QT_ACCESSIBILITY=1), then log in again.')
    if (!p.monitor_allowed)
      return row('desktop-control', 'Desktop control', 'unavailable', 'Remote-desktop portal missing',
        'Clicks and keys go through the xdg-desktop-portal RemoteDesktop service, which is not answering.',
        'Install xdg-desktop-portal and xdg-desktop-portal-kde, then log in again.')
    if (!s.prefs?.screen)
      return row('desktop-control', 'Desktop control', 'attention', 'Portal ready, desktop sharing off',
        'KDE can grant control, but Hover is not allowed to read the active window yet.',
        'Enable desktop sharing (Quick setup, or Connections → Desktop access → Read the active window).')
    const consent = consentOf(s, opts)
    if (consent === 'declined')
      return row('desktop-control', 'Desktop control', 'attention', 'Portal consent declined',
        'KDE asked to share your screen and allow remote control, and the request was declined, so Hover cannot click or type.',
        'Start the task again and approve the KDE dialog (share your main display with keyboard and pointer). Nothing is shared until you approve.')
    if (consent === 'granted')
      return row('desktop-control', 'Desktop control', 'ready', 'Ready, consent granted',
        'KDE has granted screen sharing and remote control for this run. Hover can read controls and send clicks and keys.',
        'Nothing to do. You can revoke sharing any time from KDE\u2019s sharing indicator in the system tray.')
    return row('desktop-control', 'Desktop control', 'attention', 'Ready, KDE consent needed on first click',
      'Accessibility and the RemoteDesktop portal are available. Wayland requires your approval before any app can send input.',
      'Start a desktop task and approve the KDE dialog once per run. Hover cannot click or type before that.')
  }
  // macOS / Windows: accessibility + a live input monitor.
  if (p.accessibility && p.monitor)
    return row('desktop-control', 'Desktop control', 'ready', 'Ready',
      'Hover can read controls, send clicks and keys, and pause when you take over.',
      'Nothing to do.')
  if (p.accessibility && p.monitor_allowed)
    return row('desktop-control', 'Desktop control', 'attention', 'Reconnecting input monitor',
      'Access is granted but the listener that watches for your input has not attached yet.',
      'Restart Hover if this stays for more than a few seconds.')
  return row('desktop-control', 'Desktop control', 'attention', 'Permission needed',
    'Hover needs Accessibility and Input Monitoring before it can control other apps.',
    'Open Desktop setup and allow the missing permission for this copy of Hover.')
}

function captureRow(s) {
  const sup = s.supports || {}
  const p = s.permissions || {}
  const linux = sup.platform === 'linux'
  if (sup.screen_capture === false)
    return row('screen-capture', 'Screen capture', 'unavailable', 'Unavailable on this system',
      'Hover can still read window titles and control labels where accessibility allows; it just cannot take screenshots.',
      'Nothing to fix here. Tasks that need to see pixels will say so instead of guessing.')
  if (!s.prefs?.screen)
    return row('screen-capture', 'Screen capture', 'off', 'Off',
      'Your model does not see your screen. Desktop tasks need at least the active window\u2019s labels.',
      'Enable desktop sharing in Quick setup or Connections → Desktop access when you want desktop tasks.')
  if (linux && !p.capture)
    return row('screen-capture', 'Screen capture', 'attention', 'Screenshot portal not answering',
      'Window labels still work through accessibility, but screenshots through the portal are unavailable, so image-based steps may fail.',
      'Install or restart xdg-desktop-portal-kde, then log in again. Label-based control keeps working meanwhile.')
  if (!linux && !p.capture)
    return row('screen-capture', 'Screen capture', 'attention', 'Screen Recording permission off',
      'Hover reads control labels but cannot include window images, so custom controls may be missed.',
      'Allow Screen Recording for Hover in system settings if you want image-based steps.')
  return row('screen-capture', 'Screen capture', 'ready',
    s.prefs?.pixels ? 'Ready, images included' : 'Ready, labels only',
    s.prefs?.pixels
      ? 'Screenshots of the active window can be shared with your model when a step needs them.'
      : 'Your model sees window titles and control labels, not screenshots. That is the more private default.',
    s.prefs?.pixels
      ? 'Hide private content before starting a task, or turn off window images in Connections → Desktop access.'
      : 'Nothing to do. Turn on window images only if a task cannot find a control by its label.')
}

function stopRow(s, opts) {
  const sup = s.supports || {}
  const running = ['running', 'paused', 'review'].includes(s.state)
  const shortcut = opts.stopShortcut || s.stop_shortcut || s.linux?.stop_shortcut || ''
  const how = 'Press the Stop button or Esc twice while Hover is focused'
  if (sup.takeover_monitor)
    return row('takeover-stop', 'Takeover & stop', running ? 'attention' : 'ready',
      running ? 'Running: you can take over or stop now' : 'Takeover pause and stop are ready',
      'Moving your mouse or typing pauses Hover. ' + how + ' to cancel the task outright.',
      running ? 'Take over, resume, or stop whenever you like.' : 'Nothing to do.')
  // Honest Wayland limit: no physical-input observation.
  return row('takeover-stop', 'Takeover & stop', running ? 'attention' : 'info',
    running ? 'Running: stop it explicitly' : 'No mouse-move takeover on Wayland',
    'Wayland does not let Hover see your physical mouse or keyboard, so moving the mouse will not pause a run. ' +
      how + ', or revoke sharing from KDE\u2019s sharing indicator in the system tray.' +
      (shortcut ? ' Bound stop shortcut: ' + shortcut + '.' : ''),
    running
      ? 'Use Stop, Esc twice, or KDE\u2019s sharing indicator to end this run now.'
      : 'Know the stop route before your first run: Stop button, Esc twice, or KDE\u2019s sharing indicator.')
}

function credentialRow(s) {
  const sources = s.sources || {}
  const present = [...new Set(Object.values(sources).filter((v) => v in SOURCE_LABELS))]
  const linux = s.supports?.platform === 'linux'
  if (present.includes('vault') && present.length === 1)
    return row('credential-store', 'Credential store', 'ready', 'System credential store',
      'Your keys are saved in the ' + SOURCE_LABELS.vault + ' and survive restarts. Saved keys are never displayed.',
      'Nothing to do.')
  if (present.includes('session'))
    return row('credential-store', 'Credential store', 'attention', 'Session-only key (wallet locked or unavailable)',
      'A key is held in memory for this session only and is forgotten when Hover quits. No wallet is required to use Hover.',
      'Unlock KDE Wallet / GNOME Keyring before saving if you want the key kept, or just paste it again next launch. Either is fine.')
  if (present.length)
    return row('credential-store', 'Credential store', 'info',
      'Keys from ' + present.map((v) => SOURCE_LABELS[v]).join(' and '),
      'Hover is reading keys from your own configuration instead of a credential store. They are never displayed.',
      'Nothing to do. Keep that file private (readable only by you).')
  return row('credential-store', 'Credential store', 'info', 'No saved keys yet',
    linux
      ? 'When you save a key, Hover tries KDE Wallet / GNOME Keyring first; if the wallet is locked or absent, the key stays session-only in memory. A wallet is never required.'
      : 'When you save a key, Hover stores it in your system credential manager. Saved keys are never displayed.',
    'Add a key in Connections → API keys when a provider asks for one.')
}

export function providerInfo(snapshot = {}) {
  const vessel = snapshot.prefs?.vessel || ''
  const info = PROVIDERS[vessel] || { name: snapshot.executor || vessel || 'No model chosen', key: null }
  const keyPresent = info.key ? !!snapshot.keys?.[info.key] : null
  // Compatible API can also run on the default-endpoint OpenRouter key.
  const routerFallback = vessel === 'compatible' && !keyPresent && !!snapshot.router_key
  return { vessel, ...info, keyPresent, routerFallback }
}

function providerRow(s) {
  const info = providerInfo(s)
  const model = s.executor ? ' (' + s.executor + ')' : ''
  if (s.prefs?.local_only)
    return row('provider', 'Provider health', 'info', info.name + model + ', device only',
      'Device only is on: cloud providers are blocked and tasks run on your local model.',
      'Nothing to do. Turn Device only off in Connections → Execution if you want a cloud model.')
  if (info.account)
    return s.needs
      ? row('provider', 'Provider health', 'attention', info.name + model + ' needs setup',
          String(s.needs) + '.',
          'Finish that setup, or pick Kilo (free models) in Connections → Execution.')
      : row('provider', 'Provider health', 'ready', info.name + model + ' selected',
          'This provider uses its own CLI sign-in, so Hover holds no API key for it.',
          'Use Test in Connections → Execution if a task fails to start.')
  if (!info.key)
    return row('provider', 'Provider health', 'ready', info.name + model + ' selected',
      'This provider needs no API key in Hover.',
      'Use Test in Connections → Execution if a task fails to start.')
  if (info.keyPresent || info.routerFallback)
    return row('provider', 'Provider health', 'ready',
      info.name + model + ', key present',
      (info.free
        ? 'Your Kilo token is saved and free models are available. The key itself is never displayed. '
        : 'A ' + info.keyName + ' is saved. The key itself is never displayed. ') +
        'Presence is not proof the provider will accept it.',
      'Use Test in Connections → Execution to confirm the provider answers.')
  return row('provider', 'Provider health', 'attention',
    info.name + model + ', key missing',
    'The selected provider cannot run until a ' + info.keyName + ' is added.' +
      (info.free ? ' Kilo free models cost nothing; the token is just how Kilo identifies you.' : ''),
    'Add the key in Connections → API keys, or choose a provider you already have a key for.')
}

function voiceRow(s, opts) {
  const id = s.prefs?.local_only ? 'text' : s.prefs?.voice || 'text'
  const opt = voiceOptions[id] || voiceOptions.text
  if (id === 'text')
    return row('voice', 'Voice', 'off', 'Text only (recommended default)',
      'Microphone off, no voice session, nothing billed. Type commands; dictation in the command field still works.',
      'Nothing to do. For free voice later, pick a Gemini option in Connections → Voice.')
  if (opt.cost === 'paid')
    return row('voice', 'Voice', 'paid', opt.label + ' selected: PAID',
      opt.note + ' Fish is never the free default; connected time is billed to your Fish account.',
      'Switch to Text only or a free Gemini option in Connections → Voice if you do not want to pay for voice.')
  const audio = audioOf(s, opts)
  if (audio === false)
    return row('voice', 'Voice', 'unavailable', opt.label + ': audio unavailable',
      audioUnavailableText(id),
      'Stay on Text only (fully supported), or fix the microphone/audio route and reopen Hover. No call will hang waiting.')
  if (!s.keys?.google)
    return row('voice', 'Voice', 'attention', opt.label + ' selected, Google key missing',
      opt.note,
      'Add a free Google AI key in Connections → API keys, or switch back to Text only.')
  return row('voice', 'Voice', 'ready', opt.label + ' selected: free tier',
    opt.note,
    'Nothing to do. If the free limit is hit, Hover should say so and fall back to text, not hang.')
}

/** Ordered plain-language status rows for the dashboard. */
export function statusRows(snapshot = {}, opts = {}) {
  const s = snapshot || {}
  return [
    desktopRow(s, opts),
    captureRow(s),
    stopRow(s, opts),
    credentialRow(s),
    providerRow(s),
    voiceRow(s, opts),
  ]
}

/**
 * First-run checklist: provider key -> test connection -> desktop
 * consent -> harmless test click -> know how to stop. States are
 * 'done' | 'todo', derived from the snapshot (plus opts for facts the
 * snapshot cannot know, e.g. a test the user just ran).
 */
export function setupSteps(snapshot = {}, opts = {}) {
  const s = snapshot || {}
  const info = providerInfo(s)
  const keyDone = info.account || !info.key
    ? !s.needs
    : !!(info.keyPresent || info.routerFallback)
  const tested = !!(opts.providerTested || s.provider_tested)
  const consent = consentOf(s, opts)
  const linux = s.supports?.platform === 'linux'
  const desktopReady = linux
    ? !!(s.permissions?.accessibility && s.permissions?.monitor_allowed && s.prefs?.screen)
    : !!(s.permissions?.accessibility && s.permissions?.monitor)
  const consentDone = linux ? consent === 'granted' : desktopReady
  const clickDone = !!(opts.testClickDone || s.test_click_done)
  const stopDone = !!(opts.stopKnown || s.stop_known)
  const step = (id, title, done, detail, next) =>
    ({ id, title, state: done ? 'done' : 'todo', detail, next })
  return [
    step('provider-key', 'Add a provider key', keyDone,
      info.free
        ? 'Kilo free models need a free kilo_pat_ token from Kilo. No payment method, nothing billed.'
        : info.key
          ? info.name + ' needs a ' + info.keyName + ' before it can run tasks.'
          : info.name + ' needs no API key in Hover.',
      keyDone ? 'Done. The key is never displayed.' : 'Connections → API keys, then paste the key. Wallet locked? Session-only is fine.'),
    step('test-connection', 'Test the connection', tested,
      'A saved key is not proof the provider answers. One test request settles it.',
      tested ? 'Done.' : keyDone
        ? 'Connections → Execution → Test. A reply time means you are connected.'
        : 'Add the key first, then Connections → Execution → Test.'),
    step('desktop-consent', 'Approve desktop consent', consentDone,
      linux
        ? consent === 'declined'
          ? 'The KDE sharing dialog was declined, so Hover cannot click or type yet.'
          : 'KDE asks once per run before Hover can share the screen and send input. Nothing is shared before you approve.'
        : 'Hover needs Accessibility and Input Monitoring before it can control other apps.',
      consentDone ? 'Done for this run.'
        : !desktopReady && linux
          ? 'Fix the Desktop control row above first (accessibility / portal / sharing), then approve the KDE dialog on your first task.'
          : linux
            ? 'Start any desktop task and approve the KDE dialog (main display, keyboard and pointer).'
            : 'Open Desktop setup and allow the missing permission.'),
    step('test-click', 'Try one harmless test click', clickDone,
      'Prove the whole loop on something that cannot hurt: for example, ask Hover to click a text field or open the calculator. Sensitive actions still ask first.',
      clickDone ? 'Done.' : consentDone || desktopReady
        ? 'Type a harmless request in Safety mode and approve it when asked.'
        : 'Finish the consent step first; the test click is what triggers the KDE dialog on Linux.'),
    step('stop', 'Know how to stop', stopDone,
      linux
        ? 'Wayland cannot pause Hover when you move the mouse. Stop with the Stop button, Esc twice while Hover is focused, or KDE\u2019s sharing indicator in the tray.'
        : 'Moving your mouse or typing pauses Hover. The Stop button or Esc twice cancels outright.',
      stopDone ? 'Done.' : 'Find the Stop button now, before a real task, so it is muscle memory.'),
  ]
}
