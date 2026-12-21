// A working physical-input listener is required even after a grant. Keep
// unrelated errors out of setup and never submit work from a settings update.
//
// Linux (KDE Wayland) is different: there is no physical-input listener
// to grant. permissions.monitor is always false, monitor_allowed means
// the RemoteDesktop portal is present, and consent is granted per run
// through the KDE dialog at first input. Callers that have the snapshot
// should pass supports so Linux is not stuck on "Reconnecting input"
// forever; without supports the macOS/Windows behaviour is unchanged.
export function desktopAccess(permissions = {}, supports) {
  if (supports?.platform === 'linux') {
    const missing = []
    if (!permissions.accessibility) missing.push(['accessibility', 'Accessibility'])
    if (!permissions.monitor_allowed) missing.push(['monitor', 'Remote-desktop portal'])
    return { missing, reconnecting: false, ready: !missing.length, portalConsent: !missing.length }
  }
  const missing = []
  if (!permissions.accessibility) missing.push(['accessibility', 'Accessibility'])
  if (!permissions.monitor && !permissions.monitor_allowed) missing.push(['monitor', 'Input Monitoring'])
  const reconnecting = !permissions.monitor && !!permissions.monitor_allowed
  return { missing, reconnecting, ready: !missing.length && !reconnecting }
}

export function accessPrompt(state, issue = '', setup = false) {
  const p = state.permissions || {}
  const linux = state.supports?.platform === 'linux'
  const desktop =
    setup ||
    /screen access|screen context|active window|accessibility|input monitor|desktop (access|control|setup)|portal|remote control/i.test(
      issue,
    )
  const access = desktopAccess(p, state.supports)
  const enable = desktop && !state.prefs.screen
  const focus = /^Check (Accessibility|Input Monitoring|Screen Recording) in Desktop setup\.$/.exec(issue)?.[1]
  const steps =
    !desktop || (!setup && focus === 'Screen Recording')
      ? []
      : setup || !focus
        ? access.missing
        : access.missing.filter(([, label]) => label === focus)
  if (/Screen Recording|Screen capture/i.test(issue) && !p.capture)
    steps.push(['capture', 'Screen Recording'])
  if (/microphone|audio input|NotAllowedError/i.test(issue) && !p.microphone)
    steps.push(['microphone', 'Microphone'])
  if (enable)
    return {
      enable,
      steps: [],
      label: 'Enable desktop',
      hint: 'Share active window labels with your model to use desktop controls.',
    }
  if (steps.length) {
    const reveal = !!state.can_reveal && steps.some(([key]) => ['accessibility', 'monitor'].includes(key))
    return {
      steps,
      reveal,
      label: 'Check ' + steps[0][1],
      hint: linux
        ? steps[0][0] === 'accessibility'
          ? 'Turn on accessibility (KDE System Settings → Accessibility), then log in again.'
          : 'Install xdg-desktop-portal and xdg-desktop-portal-kde, then log in again.'
        : reveal
          ? 'Already on? Remove the old Hover entry, then add this copy.'
          : 'Allow access in system settings. Hover will check again automatically.',
    }
  }
  if (desktop && access.reconnecting && (setup || !focus || focus === 'Input Monitoring'))
    return {
      steps,
      label: 'Reconnecting input',
      hint: 'Access is on. Restart Hover if the input monitor stays offline.',
    }
  return {
    steps,
    label: '',
    hint: linux && access.ready
      ? 'Desktop control is ready. KDE will ask for consent on the first click of each run.'
      : 'Desktop control is ready.',
  }
}
