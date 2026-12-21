<a href="../README.md">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="../docs/img/hover-dark.svg">
    <img src="../docs/img/hover-light.svg" width="126" alt="Hover home">
  </picture>
</a>

# Hover+ on Linux

Hover+ is a fork of [Hover](https://github.com/promptadvisers/hover) by Prompt Advisers (MIT licensed). Upstream Hover on Linux is a preview: the app builds and the interface starts, but it cannot read or control other windows, and it cannot save keys in the app.

Hover+ exists to close that gap on one target first: **Kubuntu 26.04, KDE Plasma on Wayland, x86_64**, installed from a `.deb`. The plus is:

- Linux desktop control through the KDE Wayland portal (RemoteDesktop and ScreenCast) plus the AT-SPI accessibility tree. This is being added in Hover+ and still owes a live test on a real Kubuntu machine, so treat it as unproven until that test is recorded.
- Kilo built in, free-first: the default model choices are Kilo free models, and a paid model is only used if you pick one yourself.
- Wallet-optional keys: KDE Wallet is used when it is available and unlocked, but it is never required. Without it, a key you enter is held for the session only, and `~/.env` still works.
- A `.deb` package as the supported install. No FUSE and no AppImage.
- Text-only use as the recommended default on Linux. Voice options stay available, but voice on Linux is not verified (see [Voice](#voice-text-only-first)).

Everything else, including the safety gate, approval cards, chat, memory, research and the MCP bridge, is upstream Hover. The binary keeps its upstream name, `reflexdesk`, so existing data, settings and shortcuts keep working. The package name is `hover-plus`.

## Status, honestly

| Area | Hover+ on Linux | Evidence |
| --- | --- | --- |
| Build from source, unit and integration tests | Yes | Upstream Ubuntu 24.04 container and CI runner |
| The interface starts and reports ready | Yes, under a virtual display | Upstream launch check, see [VERIFICATION.md](VERIFICATION.md) |
| Chat, memory, research, Studio, Code, the local MCP bridge | Expected to work, not exercised on a Linux desktop | Shared code, not verified on Linux |
| Reading windows, clicking, typing | Being added: KDE Wayland portal plus AT-SPI | Live test on Kubuntu 26.04 still owed |
| Takeover pause and double Escape | Limited on Wayland, see below | No portable way to observe global input on Wayland |
| Voice | Depends on your WebKitGTK build's microphone and WebRTC support | Not verified on Linux. Text only is the recommended default |
| Saving keys in the app | Wallet-optional session keys in Hover+, or environment and `~/.env` | KDE Wallet never required |
| Global shortcut | X11 only (Ctrl+Alt+Space). On Wayland, bind a command in KDE settings | Not verified |

Run `reflexdesk doctor` to check the display session and what Hover can see. The Linux report labels the session `hyprland`, `sway`, `wayland`, `x11` or `none` from environment hints. The label does not prove a connection or grant input or capture access. The JSON field is `display_session`.

## Install the .deb (Kubuntu 26.04)

The `.deb` is the supported package. It installs the binary to `/usr/bin/reflexdesk`, a desktop entry (`Terminal=false`, so launching from the KDE menu opens no terminal), the icon, and this guide under `/usr/share/doc/hover-plus/`. Maintainer scripts only refresh the system desktop and icon caches. They write nothing in your home directory, and a locked or missing KDE Wallet does not affect installation.

Download `hover-plus_0.8.10+hoverplus1_amd64.deb` and `SHA256SUMS` from
the [Hover+ releases](https://github.com/papabrosio/hover-plus/releases),
then:

```sh
cd ~/Downloads
sha256sum -c SHA256SUMS
sudo apt install ./hover-plus_0.8.10+hoverplus1_amd64.deb
```

Run the checksum check first, in the folder that holds both files. The package depends on the WebKitGTK and GTK runtime libraries, the tray indicator library, `at-spi2-core`, PipeWire, `xdg-desktop-portal` and `xdg-utils`, and recommends `xdg-desktop-portal-kde`, the KDE portal backend that desktop control needs. On Kubuntu those are either present or pulled in by apt.

To remove it: `sudo apt remove hover-plus`. Your data and `~/.env` are left alone.

## First run and portal consent

Desktop control on Wayland is consent-based. Hover+ cannot read your screen or send input until KDE asks you and you approve.

1. Launch **Hover+** from the KDE application menu, or run `reflexdesk`.
2. Pick a model first (see [Kilo, free-first](#kilo-free-first)) and send a text message. Chat works with no desktop permission at all.
3. When you ask for something that needs the desktop, or when you open **Desktop setup**, KDE shows a portal prompt. Approve screen sharing and remote control for Hover+, and pick the screen or window to share if KDE asks.
4. If you deny the prompt, desktop control stays off and text chat keeps working. Nothing is stuck. Ask again from Desktop setup when you are ready, and check KDE System Settings for portal or privacy permissions if KDE remembers a denial and stops asking.
5. Reading controls uses the AT-SPI accessibility tree. GTK and Qt apps usually expose it. Some Chromium and Electron apps only expose their tree when launched with `--force-renderer-accessibility`. If Hover+ cannot see an app's controls, that is the first thing to check.

Approval cards still apply. Before a sensitive action (sending, buying, deleting, changing access), Safety mode shows a card and waits for you, exactly as on macOS.

### Takeover detection limits on Wayland

This is the honest limit of the platform, and it is why the live test matters. On macOS, Hover notices when you move the mouse or type and pauses, and double Escape stops a task. Wayland does not let an ordinary application observe global input, so Hover+ cannot reliably detect physical takeover or a global double Escape on KDE Wayland.

What that means in practice:

- Keep Safety mode on. The approval card is your reliable checkpoint before anything sensitive.
- Use the on-screen Stop control in the widget or console to halt a task. Do not rely on grabbing the mouse to pause Hover+ the way you would on a Mac.
- Bind a KDE shortcut to `reflexdesk --toggle` (see [Wayland shortcuts](#wayland-shortcuts)) so you can always reach the command bar.
- Expect Hover+ to re-check its target before acting and to report uncertainty when it cannot confirm a result, but do not treat that as a substitute for the missing takeover signal.

Until the live Kubuntu test is recorded, desktop control in Hover+ should be treated as experimental, and Wayland desktop control in upstream Hover remains off.

## Kilo, free-first

Hover+ has Kilo built in as an execution model, with free models as the defaults.

1. Create a free Kilo account and a Kilo token (the token starts with `kilo_`).
2. In Hover+, open **Console > Connections > Execution**, choose **Kilo**, and paste the token.
3. Pick a model whose ID ends in `:free`. Free-first means the preselected choices are free. Hover+ does not silently move you to a paid model; if a free model is rate-limited, it should say so and let you choose.

Free models have rate limits and can be slower or weaker at planning than paid ones. If a task needs a stronger model, that is your choice to make in the picker, with Kilo's pricing attached.

Kilo also works through the generic compatible endpoint, which is how stock Hover connects to it, and how the `~/.env` route below works:

```sh
COMPATIBLE_BASE_URL=https://ai-gateway.kilo.ai/api/v1
COMPATIBLE_API_KEY=<your Kilo token>
```

With that pair set, choose the compatible endpoint in Connections and enter a `:free` model ID.

## Keys: wallet-optional, session keys and ~/.env

KDE Wallet is optional in Hover+. It is never required to install, launch or use the app.

- **Wallet available and unlocked:** a key you save in Connections can be stored in KDE Wallet.
- **Wallet locked, missing or declined:** the key is held in memory for the session only. It works until you quit Hover+, then you enter it again next launch. A locked wallet must never block startup or reject a valid key.
- **`~/.env`:** keys in `~/.env` (or the environment) are read at launch, as in upstream Hover. This is plaintext on disk, so keep it private: `chmod 600 ~/.env`, and never commit it.

Never paste a real key into a chat, an issue or a screenshot. If a key has been pasted somewhere public, reset it at the provider and use the new one.

## NVIDIA direct through the compatible endpoint

NVIDIA's hosted models work through Hover's OpenAI-compatible endpoint settings. This path was exercised against NVIDIA direct in stock Hover; re-check it in Hover+ on your machine before relying on it.

In **Console > Connections > Execution**, choose the compatible endpoint and set:

| Setting | Value |
| --- | --- |
| HTTPS API address | `https://integrate.api.nvidia.com/v1` |
| API key | Your NVIDIA API key |
| Model ID | A model ID from NVIDIA's catalog, copied exactly |

Or in `~/.env`:

```sh
COMPATIBLE_BASE_URL=https://integrate.api.nvidia.com/v1
COMPATIBLE_API_KEY=<your NVIDIA API key>
```

Both values are required together. Fully quit and relaunch Hover+ after editing `~/.env`, then use the Test button in Connections. NVIDIA's free tier has its own limits and terms; check your NVIDIA account for what your key allows.

## Voice: text only first

**Text only is the recommended default on Linux.** Type in the command bar or console. It needs no microphone, no voice account and no extra key, and it is the path the live test will cover first.

If you want voice, the free route is Gemini. A Google AI Studio key (`GOOGLE_API_KEY`) enables Gemini Live 1, Gemini Live Duplex 1 and Gemini 4 Live in **Console > Connections > Voice**. Free-tier quota and Google's terms apply, and connected time can count against quota or billing if billing is enabled on the key, so end the call when you finish. Gemini voice on Linux is not verified; it depends on WebKitGTK audio support, below.

Fish Audio (Live 3 and Realtime) is a paid service. It needs a `FISH_API_KEY` and a Fish account balance, and connected time is billed. It is out of scope for the free Hover+ setup. The option stays in the interface for people who already pay for Fish, but Hover+ does not require it and the free setup does not use it.

### "Audio unavailable" is a state, not a hang

Voice on Linux runs through WebKitGTK, and microphone, WebRTC and AudioWorklet support vary by build. When the audio features Hover needs are missing, Connections shows an **Audio unavailable** badge for that voice service. That is a clear state, not a freeze: switch the voice service to **Text only** and keep working, or check that your microphone is present and unmuted in KDE System Settings and PipeWire, then reopen Connections. If the badge stays, your WebKitGTK build is the limit, and text only is the answer until voice is verified on Linux.

## Build from source

Ubuntu or Debian:

```sh
sudo apt-get install -y build-essential pkg-config file curl \
  libwebkit2gtk-4.1-dev libssl-dev libayatana-appindicator3-dev librsvg2-dev libxdo-dev patchelf xdg-utils
git clone https://github.com/papabrosio/hover-plus.git && cd hover-plus
npm ci --ignore-scripts --no-audit --no-fund
npm run dev
```

Fedora: `webkit2gtk4.1-devel openssl-devel libappindicator-gtk3-devel librsvg2-devel libxdo-devel` plus the C development group. Arch: `webkit2gtk-4.1 base-devel openssl libappindicator-gtk3 librsvg xdotool`.

Node.js 24 and Rust 1.95 or newer are required, as on every platform.

To check a build without a desktop session, from the repository root on any machine with Docker:

```sh
scripts/linux-container-check.sh
```

It builds, lints and tests in an Ubuntu 24.04 container and starts the interface under a virtual display. If the window is blank on your machine, try `WEBKIT_DISABLE_COMPOSITING_MODE=1` and `WEBKIT_DISABLE_DMABUF_RENDERER=1`.

### Package the .deb

```sh
node scripts/package-linux-deb.mjs --check     # validate templates, build nothing
node scripts/package-linux-deb.mjs             # build the release binary, then package
node scripts/package-linux-deb.mjs --fixture   # fixture binary only, not a release
```

The script builds the frontend (`npm run build`, producing `dist/`), then the release binary with Tauri's `custom-protocol` feature so the frontend is embedded in the binary. The `.deb` therefore ships the binary, desktop entry, icon and docs, and nothing from `public/` directly. Output lands in `release/` with a `SHA256SUMS` file. The package version is the `package.json` version with a `+hoverplus1` suffix. The fixture mode packages a placeholder binary so the packaging can be tested without a full Tauri build; a fixture `.deb` is labelled as such and must never be distributed as Hover+.

## Wayland shortcuts

For the default profile, bind the path to your built executable with `--toggle` to show the bar or hide it when focused and idle, or `--console` to open the console. For example, if the binary is on your PATH, use `reflexdesk --toggle`. The first invocation starts Hover. An isolated profile uses its own lock and does not forward commands.

Hover skips global shortcut registration on Wayland and asks the compositor to handle dragging. The widget requests its own size without reading global coordinates. Placement and tiling remain up to your compositor. In a disposable Ubuntu 24.04 arm64 container running Weston, the widget reported ready, requested its welcome size and responded to repeated launches with `--toggle`. The console opened with `--console`. Dragging, physical displays and Hyprland placement still need testing.

## How the adapter is shaped

Upstream, `src-rust/src/platform/unsupported.rs` is the placeholder, and a real adapter implements the `DesktopDriver` trait the way `macos.rs` and `windows.rs` do. Hover+ targets KDE Wayland first:

| Capability | KDE Wayland in Hover+ |
| --- | --- |
| Accessibility tree | AT-SPI2 over D-Bus |
| Input | The RemoteDesktop portal, with a user prompt |
| Screen capture | The ScreenCast portal and PipeWire |
| Takeover detection and stop key | No portable way to observe global input. This is the hard part, see the limits above |
| Overlay and always on top | Up to the compositor |
| Global shortcut | Bind `reflexdesk --toggle` in KDE settings |

Contributions are welcome. Start from the capability table in `src-rust/src/platform/mod.rs`: turn a capability on only when its adapter and a test exist.
