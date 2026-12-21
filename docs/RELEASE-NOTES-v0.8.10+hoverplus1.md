# Hover+ v0.8.10+hoverplus1 — release notes

**Hover+ is desktop control for Linux, with free models built in.**

Hover+ is a fork of [Hover](https://github.com/promptadvisers/hover) by
Prompt Advisers, MIT licensed. Upstream Hover is built and filmed on a Mac;
on Linux it is a preview with no desktop control and no saved keys. Hover+
adds the Linux pieces, targeting **Kubuntu 26.04, KDE Plasma on Wayland,
x86_64** first. Everything else — the safety gate, approval cards, chat,
memory, research, the MCP bridge — is upstream Hover, and this fork exists
because of that work. Hover+ is not affiliated with or endorsed by Prompt
Advisers.

Version `v0.8.10+hoverplus1` tracks upstream Hover `v0.8.10`; the
`+hoverplus1` suffix is the Hover+ build on top of it. The binary keeps its
upstream name, `reflexdesk`; the package name is `hover-plus`.

## Why the plus? Hover+ vs stock Hover on Linux

| | Stock Hover on Linux | Hover+ |
| --- | --- | --- |
| Desktop control (read windows, click, type) | ❌ Preview only — cannot read or control other windows | ✅ KDE Wayland portal (RemoteDesktop + ScreenCast) plus the AT-SPI accessibility tree — consent-based, approval cards still apply |
| Default model | Bring your own; compatible-endpoint setup by hand | **Kilo built in, free-first** — free models preselected, paid only if you pick one |
| Free connection presets | Generic compatible endpoint | Presets for **Kilo, NVIDIA direct, OpenRouter free, Google AI Studio (free key), local Ollama / LM Studio**, each with free-tier limits and privacy notes |
| Saving keys in the app | ❌ No saved keys on Linux | **Wallet-optional**: KDE Wallet when available and unlocked, session-only keys when locked/absent, `~/.env` still works. Wallet is never required |
| Voice | Available in the interface, unverified on Linux | **Text-only is the default.** Free Gemini voice options shown with their limits; Fish Audio clearly marked **paid**, never default |
| Theme | System / light / dark | Adds **OLED true-black** beside system/light/dark, with reduced-motion support and high-contrast focus |
| Knowing what's working | Doctor command / logs | **Status dashboard + first-run checklist**: desktop/portal, wallet, provider and voice health in plain language, with next steps |
| Branding | Hover | **Hover+** — accent-colored `+` so you always know which build you're running |
| Install | Build from source | **`.deb` for Kubuntu** (no FUSE, no AppImage), system-wide install, SHA-256 checksums |

## What's in this release

- **KDE Wayland desktop control (AT-SPI + portal).** Hover+ reads controls
  through the AT-SPI accessibility tree and acts through the
  xdg-desktop-portal RemoteDesktop and ScreenCast interfaces. It is
  consent-based: KDE asks you before Hover+ can see the screen or send
  input, and Safety mode approval cards still gate sensitive actions
  (sending, buying, deleting, changing access). Some Chromium/Electron apps
  only expose their accessibility tree when launched with
  `--force-renderer-accessibility`.
- **Kilo built in, free-first.** Create a free Kilo account and token
  (starts with `kilo_`), paste it in **Console → Connections → Execution →
  Kilo**, and pick a model whose ID ends in `:free`. Free models are the
  preselected defaults; Hover+ never silently moves you to a paid model —
  if a free model is rate-limited, it says so and lets you choose.
- **Free connection presets.** One-click starting points in Connections for
  Kilo, NVIDIA direct, OpenRouter free models, Google AI Studio (free key;
  enables Gemini voice and Decision 2), and local models via Ollama or
  LM Studio. Each preset states its free-tier limits and privacy notes.
  Absolutely-free routes are the default path; anything paid is labelled.
- **Wallet-optional keys.** If KDE Wallet is available and unlocked, keys
  you save can live there. If it is locked, missing, or declined, the key
  is held in memory for the session only and works until you quit — a
  locked wallet never blocks startup or rejects a valid key. `~/.env`
  (plaintext; `chmod 600`, never commit it) still works as upstream.
- **Free Gemini voice options, text-only default.** Text is the recommended
  default on Linux: no microphone, no voice account, no extra key. With a
  free Google AI Studio key you can try Gemini Live Duplex 1 (free
  full-duplex, tight limits), Gemini Live 1, and Gemini 4 Live, with limits
  shown in the interface. **Fish Audio is a paid service** (account balance
  required, connected time billed); it stays available for people who
  already pay for it, is marked paid, and is not part of the free setup.
  When audio features are missing, Connections shows **Audio unavailable**
  instead of hanging, and text keeps working.
- **OLED black theme.** True-black (`#000`) theme beside system/light/dark,
  for OLED panels and dark rooms, with reduced-motion support and
  high-contrast focus indicators.
- **Status dashboard + first-run checklist.** One screen that answers "is
  it working?" — desktop/portal, wallet, provider, and voice health in
  plain language, each with the next step if something is off. First run
  walks you through model setup, portal consent, and a first text task.
- **Hover+ branding.** The accent-colored `+` in the wordmark and window
  titles, so screenshots, bug reports, and your own desktop always show
  which build is running.
- **`.deb` package.** The supported install on Kubuntu 26.04: system-wide
  (`/usr/bin/reflexdesk`, desktop entry with `Terminal=false`, icon, docs
  under `/usr/share/doc/hover-plus/`), no FUSE, no AppImage, maintainer
  scripts that only refresh desktop/icon caches and write nothing in your
  home directory. A locked or missing KDE Wallet does not affect
  installation.

## Install

Download both files from this release into the same folder (for example
`~/Downloads`), verify the checksum **before** installing, then install
with apt so dependencies are pulled in:

```sh
cd ~/Downloads
sha256sum -c SHA256SUMS
sudo apt install ./hover-plus_0.8.10+hoverplus1_amd64.deb
```

- `sha256sum -c SHA256SUMS` must print `hover-plus_..._amd64.deb: OK`.
  If it does not, do not install — re-download both files.
- Launch **Hover+** from the KDE application menu, or run `reflexdesk`.
- Pick a model first (Kilo free-first, above) and send a text message —
  chat needs no desktop permission. KDE's portal prompt appears when you
  first ask for something that needs the desktop, or open Desktop setup.
- Remove with `sudo apt remove hover-plus`. Your data and `~/.env` are left
  alone.
- Building from source instead? See the README and `docs/LINUX.md` in the
  repo (Node.js 24+, Rust 1.95+).


## Honest status — read before you rely on it

- **New, and awaiting wider live testing.** This pre-release is published
  so it can be downloaded and installed for live testing on real
  Kubuntu 26.04 / KDE Plasma Wayland machines. Linux desktop control is
  implemented and exercised against a fake portal/AT-SPI bus in automated
  tests, but it has not yet completed wider live testing on real
  hardware. Treat desktop control as experimental, not stable or
  bulletproof, and keep Safety mode on.
- **Wayland takeover limit.** On macOS, Hover pauses when you grab the
  mouse or type, and double-Escape stops a task. Wayland does not let an
  ordinary app observe global input, so Hover+ **cannot reliably detect
  physical takeover or a global double Escape** on KDE Wayland. Keep Safety
  mode on (the approval card is your reliable checkpoint), use the
  on-screen **Stop** control to halt a task, and bind a KDE shortcut to
  `reflexdesk --toggle`. Do not rely on grabbing the mouse to pause it.
- **Voice on Linux is unverified.** Gemini voice runs through WebKitGTK,
  whose microphone/WebRTC/AudioWorklet support varies by build. It may work
  on your machine; it is not verified on the target machine. Text-only is
  the default for a reason, and **Audio unavailable** is a clear state, not
  a hang.
- **Fish Audio is paid.** It is not required, not default, and not part of
  the free setup. Free routes (Kilo `:free`, NVIDIA/OpenRouter/Google free
  tiers, local models) have their own rate limits and terms — check the
  provider's page for what your key allows.
- **One target first.** Kubuntu 26.04 / KDE Plasma Wayland / x86_64 is the
  tested-first target. Other distros, compositors (Hyprland, sway), X11,
  and arm64 may work via the same portal/AT-SPI paths but are not claimed
  until tested. macOS and Windows remain upstream Hover's platforms.
- **Keys are yours to protect.** Never paste a real key into a chat, an
  issue, or a screenshot. If one leaks, reset it at the provider.

## Credit and license

Hover+ is a fork of [Hover](https://github.com/promptadvisers/hover) by
**Prompt Advisers**, used under the **MIT License** (see `LICENSE` in the
repo; upstream copyright notice retained). The safety gate, approval flow,
chat, memory, research, Studio, Code, and MCP bridge are upstream's work —
thank you. Hover+ adds the Linux desktop-control adapter, Kilo free-first
setup, free connection presets, wallet-optional keys, OLED theme, status
dashboard, and `.deb` packaging described above.

Hover+ is an independent community fork. It is **not affiliated with,
sponsored by, or endorsed by** Prompt Advisers. Bugs in the plus features
belong in this repo's issues, not upstream's.

## Feedback wanted

This is a first Linux-focused release and the most useful thing you can
send is a precise field report:

- Your distro + version, KDE Plasma version, Wayland or X11, and how you
  installed (`.deb` version string).
- What you asked Hover+ to do, what it did, and where it stopped — with
  **sample data only** in screenshots (no private windows, no real keys,
  no personal email or messages).
- Whether portal consent, AT-SPI reading, clicking/typing, wallet-optional
  keys, and the status dashboard behaved as this page describes.
- Free-model reports especially: which Kilo `:free` model, and whether
  rate limits were surfaced clearly instead of failing silently.

If desktop control misbehaves, say which app it couldn't see — the
`--force-renderer-accessibility` note above covers the common case, and
the rest helps prioritize the adapter work.
