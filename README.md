<p align="center">
  <img src="public/icon.png" alt="Aria" width="112" height="112" />
</p>

<h1 align="center">Aria</h1>

<p align="center">
  <strong>Business calling on every device.</strong><br/>
  One softphone for macOS, Windows, Linux, iPhone and Android, by <a href="https://5060solutions.com">5060 Solutions</a>.
</p>

<p align="center">
  <a href="https://github.com/5060-Solutions/aria/releases/latest"><img src="https://img.shields.io/github/v/release/5060-Solutions/aria?style=flat-square" alt="Release" /></a>
  <a href="https://github.com/5060-Solutions/aria/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/5060-Solutions/aria/ci.yml?branch=main&style=flat-square&label=CI" alt="CI" /></a>
  <a href="https://github.com/5060-Solutions/aria/security/code-scanning"><img src="https://img.shields.io/badge/CodeQL-enabled-2ea44f?style=flat-square" alt="CodeQL" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-non--commercial-blue?style=flat-square" alt="License" /></a>
  <img src="https://img.shields.io/badge/platform-macOS%20%7C%20Windows%20%7C%20Linux%20%7C%20iOS%20%7C%20Android-lightgrey?style=flat-square" alt="Platform" />
</p>

<p align="center">
  <a href="https://apps.apple.com/app/id6840804628"><img src="https://tools.applemediaservices.com/api/badges/download-on-the-app-store/black/en-us?size=250x83" alt="Download on the App Store" height="44" /></a>
  &nbsp;
  <a href="https://play.google.com/store/apps/details?id=com.solutions5060.aria"><img src="https://play.google.com/intl/en_us/badges/static/images/badges/en_badge_web_generic.png" alt="Get it on Google Play" height="66" /></a>
</p>

<p align="center">
  <a href="https://aria-softphone.com"><strong>Download for desktop</strong></a> ·
  <a href="#install">Homebrew, winget and AUR</a> ·
  <a href="#for-businesses">For businesses</a> ·
  <a href="https://github.com/5060-Solutions/aria/releases">Releases</a> ·
  <a href="https://github.com/5060-Solutions/aria/issues/new/choose">Report a bug</a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/hero-dark.webp" />
    <img src="docs/images/hero-light.webp" alt="The same encrypted call on an Android phone, the Aria desktop app and an iPhone" width="760" />
  </picture>
</p>

## Why Aria

- **Every device, one phone line.** The desktop, iPhone and Android apps are the same Aria: your extension and business number, your voicemail and your texts, wherever you are.
- **Move a call without hanging up.** Start a call at your desk and carry it out the door on your phone, or pull a call from your phone onto your computer.
- **Texts and voicemail where the calls are.** Business texting and visual voicemail with transcriptions, side by side with your calls.
- **Private by design.** Encrypted calls over TLS and SRTP, passwords in the system keychain, and transcription and summaries that run on your computer, not in someone's cloud.
- **Native and fast.** A Rust SIP and media stack in a native shell, not Electron and WebRTC: it starts instantly and stays light.
- **Free for personal use.** Businesses get [commercial licenses, branded builds and AriaRoute](#for-businesses).

## Features

Everything below is in the current releases (desktop v0.8.5, phone apps 1.0) unless it says **next release**.

### Move a live call between devices

A call on your iPhone shows up on your computer with a **Move here** button, and every call has **Move to...** for your other devices. The person on the other end stays on the line. Aria can also offer to continue a call on a device on the same network, and move the call to your phone when you lock your computer.

<table>
  <tr>
    <td align="center" width="33%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/desktop-call-move-dark.webp" />
        <img src="docs/images/desktop-call-move-light.webp" alt="The desktop dialer with a banner: a call with Marcus Chen is on another device, with a Move here button" width="240" />
      </picture>
      <br/><sub>Move a call here from your phone</sub>
    </td>
    <td align="center" width="33%">
      <img src="docs/images/iphone-move-to.webp" alt="The iPhone call screen with the Move to sheet listing a desk phone and Aria on Mac" width="200" />
      <br/><sub>Move to your desk phone or Mac</sub>
    </td>
    <td align="center" width="33%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/desktop-settings-handoff-dark.webp" />
        <img src="docs/images/desktop-settings-handoff-light.webp" alt="Settings: suggest nearby devices and move the call when this computer locks, both on" width="240" />
      </picture>
      <br/><sub>Suggestions and automatic moves</sub>
    </td>
  </tr>
</table>

- **Call from another device** (**next release**): dial on your computer and have the call placed from your desk phone or mobile.
- **Bluetooth proximity** (**next release**, off by default): your devices notice each other over Bluetooth, so the call can follow you to the device you are near.

Moving calls needs an Aria PBX, such as [AriaRoute](https://ariaroute.com).

### Business texting and visual voicemail

Texts (SMS and MMS) on the business numbers assigned to you, with shared inboxes, delivery status and pictures. Voicemail you can see: who called, the message, its transcription, and one tap to call back.

<table>
  <tr>
    <td align="center" width="33%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/desktop-messages-thread-dark.webp" />
        <img src="docs/images/desktop-messages-thread-light.webp" alt="A text thread with Marcus Chen, with sent and received messages and delivery status" width="240" />
      </picture>
      <br/><sub>Business texting</sub>
    </td>
    <td align="center" width="33%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/desktop-voicemail-message-dark.webp" />
        <img src="docs/images/desktop-voicemail-message-light.webp" alt="A voicemail from Marcus Chen with a player, the transcription, and Call back and Delete buttons" width="240" />
      </picture>
      <br/><sub>Visual voicemail, transcribed</sub>
    </td>
    <td align="center" width="33%">
      <img src="docs/images/iphone-voicemail-playing.webp" alt="The iPhone voicemail list with one message playing and its transcription" width="200" />
      <br/><sub>The same voicemail on iPhone</sub>
    </td>
  </tr>
</table>

Texting and visual voicemail need an Aria PBX, such as [AriaRoute](https://ariaroute.com). On other PBXes the voicemail button dials in as usual.

### Recordings, transcripts and summaries, on your computer

Record any call with one click, or turn on auto-record per account. Aria can transcribe recordings and summarize them into a headline and key points, entirely on your computer: you download the models in Settings when you want them, and nothing is uploaded.

<table>
  <tr>
    <td align="center" width="50%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/desktop-recordings-dark.webp" />
        <img src="docs/images/desktop-recordings-light.webp" alt="A recorded call opened, with a summary headline, three points and the transcript" width="280" />
      </picture>
      <br/><sub>A recorded call with its summary and transcript</sub>
    </td>
    <td width="50%">
      <ul>
        <li>Speaker-labeled transcripts beside each recording</li>
        <li>Summaries with a headline and the points that matter</li>
        <li>Models are downloaded on demand, never bundled or uploaded</li>
        <li><b>Live captions</b> during a call (<b>next release</b>, off by default)</li>
        <li><b>Follow-ups</b> from a summary: copy the list, add a reminder or send a follow-up text (<b>next release</b>)</li>
        <li><b>Consent tone</b> when a recording starts (<b>next release</b>, optional)</li>
      </ul>
    </td>
  </tr>
</table>

### Security you can see

Every call screen tells you the truth about encryption: the **Encrypted** badge appears only when the call audio really is encrypted (SRTP), and Aria warns you when the key would travel without TLS. Passwords live in the system keychain (macOS Keychain, Windows Credential Manager, Linux Secret Service), never in app storage.

Coming in the **next release**:

- **Require encryption**: an account set to it never connects a call in the clear; a call the far end will not encrypt is refused or ended.
- **Encryption at rest**: recordings, call history and contacts are encrypted on disk with a key kept in the system keychain.
- **App lock**: Aria locks after a period without use and opens with Touch ID or your password on macOS, Windows Hello on Windows, or polkit on Linux.
- **Caller verification**: a badge with the STIR/SHAKEN result that the Aria PBX reports for calls from outside your organization.
- **Post-quantum TLS**: SIP over TLS offers the X25519MLKEM768 key exchange.

### Built for the working day

<table>
  <tr>
    <td align="center" width="33%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/desktop-dialer-name-dark.webp" />
        <img src="docs/images/desktop-dialer-name-light.webp" alt="The dialer with the letters m-a-r typed and two matching contacts offered" width="240" />
      </picture>
      <br/><sub>Dial by name or number</sub>
    </td>
    <td align="center" width="33%">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/desktop-contacts-dark.webp" />
        <img src="docs/images/desktop-contacts-light.webp" alt="Contacts with favorites at the top and a search field" width="240" />
      </picture>
      <br/><sub>Contacts with favorites and live presence</sub>
    </td>
    <td width="33%">
      <ul>
        <li>Hold, swap and merge into a three-way conference</li>
        <li>Transfer to another number or extension</li>
        <li>Several accounts, switch in one click</li>
        <li>Click <code>tel:</code> and <code>sip:</code> links anywhere to dial</li>
        <li>Keyboard-driven: ⌘D, ⌘↵, ⌘K, ⌘M, ⌘H, ⌘R</li>
        <li>Light and dark; English, Spanish, German and French</li>
        <li>Signed builds with updates that never restart mid-call</li>
      </ul>
    </td>
  </tr>
</table>

Also in the **next release**: search across contacts, calls, texts and voicemails; answer and hang up from USB telephony headsets (Jabra, Poly, Yealink); and Do Not Disturb that follows macOS, GNOME and Windows 11 Focus.

### Diagnostics for whoever looks after your phones

A diagnostics window, docked beside the phone or floating, shows the registration, the live SIP trace with millisecond timing, per-call filtering and RTP stats, and exports text, PCAP and a report for your PBX admin.

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/desktop-diagnostics-dark.webp" />
    <img src="docs/images/desktop-diagnostics-light.webp" alt="The diagnostics window: connection status over TLS, and a SIP trace of a registration and an answered call with timings" width="420" />
  </picture>
</p>

An optional [MCP server](#assistants-mcp) lets an AI assistant on your computer read the same status and traces, so "why won't it register?" gets answered from the actual messages. It is off by default.

### Audio and calling standards

- Opus, G.711 (μ-law and A-law) and G.729
- SIP over UDP, TCP or TLS; SRTP (SDES) media encryption; DTMF via RFC 2833
- Echo cancellation, noise suppression and automatic gain control
- Choose input and output devices, with a mic and speaker test
- Guided setup, or scan a QR code to provision an account

## Install

**Phone**

<p>
  <a href="https://apps.apple.com/app/id6840804628"><img src="https://tools.applemediaservices.com/api/badges/download-on-the-app-store/black/en-us?size=250x83" alt="Download on the App Store" height="48" /></a>
  <a href="https://play.google.com/store/apps/details?id=com.solutions5060.aria"><img src="https://play.google.com/intl/en_us/badges/static/images/badges/en_badge_web_generic.png" alt="Get it on Google Play" height="72" /></a>
</p>

The phone apps sign in to an Aria PBX, such as [AriaRoute](https://ariaroute.com): your administrator gives you a setup QR code or link.

**Desktop**

| Platform | How |
| :------- | :-- |
| macOS | `brew install --cask 5060-solutions/tap/aria` |
| Windows | `winget install 5060Solutions.Aria` (pending Microsoft review of the package) |
| Arch Linux | `aria-softphone-bin` from the AUR (pending) |
| Any | [Download from aria-softphone.com](https://aria-softphone.com) or the [latest release](https://github.com/5060-Solutions/aria/releases/latest): a universal `.dmg`, an `.msi` and a setup `.exe`, a `.deb`, an `.rpm` and an `.AppImage` |

## For businesses

Aria is free for personal and other non-commercial use. For a business:

- **Commercial licenses**, per seat, for using Aria at work.
- **Branded and custom builds**: Aria with your name and logo, or integrated with your tools.
- **[AriaRoute](https://ariaroute.com)**, the hosted cloud PBX from 5060 Solutions, where Aria is at its best: moving calls between devices, business texting and visual voicemail all come with it, and the phone apps set up from a QR code.

Write to [sales@5060solutions.com](mailto:sales@5060solutions.com).

## Works with any SIP PBX

The desktop app registers with any standard SIP server or provider: Asterisk, FreeSWITCH, 3CX and others. Calling, recording, transcription, contacts and diagnostics work everywhere; moving calls, texting, visual voicemail and caller verification need an Aria PBX.

## Getting started

1. Install Aria (above).
2. On first launch, enter your **server**, **username** and **password**, or scan the setup QR code from your administrator. Leave domain blank unless your provider says otherwise. Prefer **TLS** if your provider supports it.
3. If registration fails with an authentication error on a FreeSWITCH-based PBX, open **Advanced** and set **Auth Realm** to the realm your provider gives you.

## Assistants (MCP)

Aria can run a small [MCP](https://modelcontextprotocol.io) server on your
computer so an AI assistant such as Claude Code or Claude Desktop can look at
the phone for you: which accounts are registered, which calls are up, and the
live SIP trace — enough to answer "why won't it register?" from the actual
messages rather than a guess. It is off by default, listens on `127.0.0.1`
only, and never hands out passwords: digest responses and SRTP keys are
redacted from every trace it returns.

Two switches in **Settings → Assistants (MCP)**:

- **Allow local assistants to read status and traces** turns the server on
  (default port 48060). This gives read-only tools: `get_status`,
  `list_accounts`, `list_calls`, `get_sip_trace`, `list_recordings` and
  `explain_last_failure`.
- **Allow assistants to place and control calls** adds `place_call`,
  `answer_call`, `hangup_call`, `send_dtmf`, `hold_call` and `transfer_call`.
  Even then, Aria asks you first before an assistant places a call, answers
  one, transfers one or sends keypad tones (once per call): a dialog such as
  *"An assistant wants to call 1234 from Work"*, and nothing happens unless
  you click **Allow**. Hanging up and hold happen without asking.

Every request must carry a bearer token. Aria generates one the first time
you turn the server on and keeps it in the OS keychain; the Settings section
shows it masked with **Copy** and **Regenerate** buttons. The same section
gives you the one-line setup for Claude Code, ready to copy:

```bash
claude mcp add --transport http aria http://127.0.0.1:48060/mcp --header "Authorization: Bearer <token>"
```

The switches are stored in `mcp.json` in the app's data directory
(`{ "enabled": false, "port": 48060, "allow_call_control": false }`).

## How it's built

```
React + MUI           UI
Tauri v2 IPC          bridge
Rust SipManager       registration, call control, presence
sip-5060 · rtp-engine SIP signaling · RTP/SRTP, codecs, audio I/O
```

The SIP stack is pure Rust, with no PJSIP or other C SIP library. Passwords
are stored in the OS keychain (macOS Keychain, Windows Credential Manager,
Linux Secret Service), never in app storage.

| Path | What's there |
|------|--------------|
| `src/` | React frontend: components, Zustand store, `useSip` IPC bindings |
| `src-tauri/src/commands.rs` | Every Tauri command the frontend can call |
| `src-tauri/src/sip/` | `SipManager`, transports, auth, request and response handlers |
| `src-tauri/src/ai.rs` | Optional on-device transcription (`ai` feature) |

## Development

**Prerequisites:** Node.js 20+, pnpm 9+, Rust stable, and `meson` + `ninja`
(for the echo canceller). You'll also need platform build tools:

- **macOS:** Xcode Command Line Tools
- **Windows:** Visual Studio Build Tools with the C++ workload. Build from a
  developer prompt, or meson picks up mingw's `g++` and the build fails.
- **Linux:** `build-essential`, `libwebkit2gtk-4.1-dev`, `libasound2-dev`

```bash
pnpm install
pnpm tauri:dev     # dev build
pnpm check         # eslint + tsc
cd src-tauri && cargo test --lib
```

`tauri:dev` enables the `dev-insecure` feature, which stores credentials in a
plain JSON file so you aren't prompted by the keychain on every rebuild. Never
ship a build with it enabled.

Styling and CSP behave differently in dev: `tauri dev` serves the UI from Vite,
so anything that depends on the bundled asset pipeline (for example the
Content Security Policy) only shows up in a real build. Check those with
`pnpm tauri build`.

```bash
pnpm tauri build                                  # current platform
pnpm tauri build --target universal-apple-darwin  # macOS universal
pnpm tauri build --features ai-summaries          # what releases ship (transcription + summaries)
```

The published installers are built with `ai-summaries`: transcription and
call summaries. Both stay off until you download a speech model (and, for
summaries, a summary model) in **Settings → Transcription** and turn the
switch on; the models are never part of the installer, and nothing leaves
your computer. A build made without the feature shows that section as
unavailable and points at the standard download.

Releases are built by `.github/workflows/release.yml` when a `v*` tag is pushed.

## Testing

Every push and pull request runs the same checks on macOS, Linux and Windows
(`.github/workflows/ci.yml`): `eslint`, `tsc`, the Vitest suite, `cargo clippy
-- -D warnings` and `cargo test`. CodeQL scans the Rust, TypeScript and
workflow code weekly and on every PR, and Dependabot opens grouped update PRs
on Mondays.

What the tests cover, and where to add yours:

| Layer | Where | What it proves |
|-------|-------|----------------|
| SIP and media logic | `#[test]`s beside the code in `src-tauri/src/sip/` | Parsing, SDP negotiation, auth, transactions, registration and call state machines |
| Whole calls | `src-tauri/src/sip/voip_stack_harness/` | The real `SipManager` against a fake PBX over loopback: registration, codec negotiation, hold/mute, re-INVITEs, SRTP rekeys, retransmissions |
| MCP, provisioning, menus | `src-tauri/src/mcp/`, `provision/`, `menu.rs` | Tool permissions and consent, provisioning links, menu state |
| Frontend logic | `src/**/*.test.ts` (Vitest) | Pure utilities and store logic: SIP URIs, hints, codecs, provisioning flow, locale parity |
| Live PBX | `src-tauri/src/sip/pbx_e2e.rs`, `#[ignore]`d | Real calls through a real PBX, on demand (below) |

```bash
pnpm check && pnpm test                                   # frontend
cd src-tauri && cargo clippy -- -D warnings && cargo test --lib   # Rust, ~1 min warm
```

React components have no automated tests yet; UI changes are checked by hand
and with screenshots in the PR. Logic that needs testing is kept out of
components, in `src/utils` or the stores, where Vitest can reach it.

### End-to-end test against a PBX

`src-tauri/src/sip/pbx_e2e.rs` registers two real `SipManager`s on two
extensions of a live PBX and has one call the other through it: the inbound
INVITE is answered, RTP is checked in both directions, DTMF is sent, the
callee holds and resumes, the caller hangs up and the callee sees the BYE.
Companion tests cover an outbound call to voicemail, a blind transfer and an
SDES-SRTP offer. They are `#[ignore]`d — they need the network, audio devices
and two extensions (a third for the transfer: this PBX only transfers to a
registered extension) — so they run on demand, not in CI:

```bash
# existing extensions
ARIA_E2E_PBX_DOMAIN=test.ariaroute.com ARIA_E2E_PBX_SERVER=sip.ariaroute.com \
ARIA_E2E_EXT_A=1901 ARIA_E2E_PASS_A=… ARIA_E2E_EXT_B=1902 ARIA_E2E_PASS_B=… \
scripts/pbx-e2e.sh

# or let the script create and delete throwaway extensions
ARIA_API_KEY=… ARIA_TENANT=… scripts/pbx-e2e.sh
```

The header of `scripts/pbx-e2e.sh` lists every variable. A failing test prints
both endpoints' SIP traces. Extensions can also be created with the aria-pbx
MCP server's `create_extension` tool and removed with
`call_api extensions delete <id>`.

## Contributing

Bug reports and feature requests use the [issue templates](https://github.com/5060-Solutions/aria/issues/new/choose);
questions go to [Discussions](https://github.com/5060-Solutions/aria/discussions).
[CONTRIBUTING.md](CONTRIBUTING.md) has the house rules (conventional commits,
every string in four locales, lint fixed in code), [SECURITY.md](SECURITY.md)
says how to report a vulnerability privately, and the
[code of conduct](CODE_OF_CONDUCT.md) applies everywhere the project meets.

## License

Free for non-commercial use. Commercial use requires a license. See [LICENSE](LICENSE).
