<p align="center">
  <img src="public/icon.png" alt="" width="104" height="104" />
</p>

<h1 align="center">Aria</h1>

<p align="center">
  <b>Business calling on every device.</b><br/>
  One softphone for your desk, your phone and your wrist: macOS, Windows, Linux, iPhone and Android,<br/>
  with your extension, your business number, your texts and your voicemail on all of them.
</p>

<p align="center">
  <a href="https://aria-softphone.com"><img src="https://img.shields.io/badge/Download_for_desktop-8b5cf6?style=for-the-badge" alt="Download for desktop: macOS, Windows and Linux" height="40" /></a>
  &nbsp;
  <a href="https://apps.apple.com/app/id6840804628"><img src="https://tools.applemediaservices.com/api/badges/download-on-the-app-store/black/en-us?size=250x83" alt="Download on the App Store" height="40" /></a>
  &nbsp;
  <a href="https://play.google.com/store/apps/details?id=com.solutions5060.aria"><img src="https://play.google.com/intl/en_us/badges/static/images/badges/en_badge_web_generic.png" alt="Get it on Google Play" height="59" align="top" /></a>
</p>

<p align="center">
  <a href="https://github.com/5060-Solutions/aria/releases/latest"><img src="https://img.shields.io/github/v/release/5060-Solutions/aria?style=flat-square&label=desktop&color=8b5cf6" alt="Latest desktop release" /></a>
  <a href="https://github.com/5060-Solutions/aria/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/5060-Solutions/aria/ci.yml?branch=main&style=flat-square&label=CI" alt="CI" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-free_for_personal_use-8b5cf6?style=flat-square" alt="License: free for personal and non-commercial use" /></a>
  <a href="#for-businesses"><img src="https://img.shields.io/badge/business_licenses-sales%405060solutions.com-6366f1?style=flat-square" alt="Business licenses: sales@5060solutions.com" /></a>
</p>

<br/>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/hero-dark.webp" />
    <img src="docs/images/hero-light.webp" alt="The same encrypted call on an Android phone, the Aria desktop app and an iPhone" width="820" />
  </picture>
</p>

<p align="center">
  <a href="#features">Features</a> &nbsp;&nbsp;
  <a href="#install">Install</a> &nbsp;&nbsp;
  <a href="#for-businesses">For businesses</a> &nbsp;&nbsp;
  <a href="#works-with-any-sip-pbx">Works with any SIP PBX</a> &nbsp;&nbsp;
  <a href="#for-developers">For developers</a>
</p>

<br/>

<table>
  <tr>
    <td width="33%" valign="top">
      <img src="docs/images/icon-devices.svg" alt="" width="36" /><br/>
      <b>Every device, one line</b><br/>
      <sub>The desktop, iPhone, Android and watch apps are the same Aria, on the same extension and business number.</sub>
    </td>
    <td width="33%" valign="top">
      <img src="docs/images/icon-move.svg" alt="" width="36" /><br/>
      <b>Move a call without hanging up</b><br/>
      <sub>Start at your desk and carry the call out the door on your phone, or pull it back to your computer.</sub>
    </td>
    <td width="33%" valign="top">
      <img src="docs/images/icon-messages.svg" alt="" width="36" /><br/>
      <b>Texts and voicemail beside your calls</b><br/>
      <sub>Business texting and visual voicemail with transcriptions, on every device.</sub>
    </td>
  </tr>
  <tr>
    <td width="33%" valign="top">
      <img src="docs/images/icon-lock.svg" alt="" width="36" /><br/>
      <b>Encryption you can see</b><br/>
      <sub>TLS and SRTP, a badge that only shows when the call really is encrypted, and passwords in the system keychain.</sub>
    </td>
    <td width="33%" valign="top">
      <img src="docs/images/icon-ondevice.svg" alt="" width="36" /><br/>
      <b>Transcripts that stay on your computer</b><br/>
      <sub>Transcription and summaries run locally. Nothing is uploaded.</sub>
    </td>
    <td width="33%" valign="top">
      <img src="docs/images/icon-native.svg" alt="" width="36" /><br/>
      <b>Native and light</b><br/>
      <sub>A Rust SIP and media stack in a native shell, not Electron and WebRTC. It starts instantly.</sub>
    </td>
  </tr>
</table>

## Features

Everything below is in the current releases: desktop v0.8.6 and the iPhone and Android apps. The desktop screenshots are the real app in light and dark, following your GitHub theme.

### Move a live call between devices

A call on your iPhone shows up on your computer with **Move here**, and every call has **Move to...** for your other devices. The person on the other end stays on the line. Aria can also offer to continue a call on a device on the same network, and move the call to your phone when you lock your computer.

<table>
  <tr>
    <td width="33%" align="center">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/desktop-call-move-dark.webp" />
        <img src="docs/images/desktop-call-move-light.webp" alt="The desktop dialer with a banner: a call with Marcus Chen is on another device, with a Move here button" width="210" />
      </picture>
      <br/><sub>Pull a call from your phone onto your computer</sub>
    </td>
    <td width="33%" align="center">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/desktop-move-to-dark.webp" />
        <img src="docs/images/desktop-move-to-light.webp" alt="A call with Marcus Chen and the Move to dialog listing Desk phone and iPhone" width="210" />
      </picture>
      <br/><sub>Send it to your desk phone or iPhone</sub>
    </td>
    <td width="33%" align="center">
      <img src="docs/images/iphone-move-to.webp" alt="The iPhone call screen with the Move to sheet listing a desk phone and Aria on Mac" width="176" />
      <br/><sub>The same from the iPhone</sub>
    </td>
  </tr>
</table>

<sub>Moving calls needs an Aria PBX, such as <a href="https://ariaroute.com">AriaRoute</a>.</sub>

### Call from another device

<table>
  <tr>
    <td width="44%">
      Find the number on your computer and have the call placed from your desk phone or your mobile: Aria rings that device, and when you pick up, it dials.
      <br/><br/>
      Works from the dialer, contacts and call history. Emergency numbers are always dialed on the phone itself.
      <br/><br/>
      <sub>Needs an Aria PBX.</sub>
    </td>
    <td width="56%" align="center">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/desktop-call-from-device-dark.webp" />
        <img src="docs/images/desktop-call-from-device-light.webp" alt="The dialer with (303) 555-0187 typed and a menu: Call from Desk phone, Call from iPhone" width="210" />
      </picture>
    </td>
  </tr>
</table>

### Know who is really calling

<table>
  <tr>
    <td width="56%" align="center">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/desktop-caller-verified-dark.webp" />
        <img src="docs/images/desktop-caller-verified-light.webp" alt="An incoming call from Riverside Dental with a Verified caller (A) badge" width="210" />
      </picture>
      &nbsp;
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/desktop-caller-unverified-dark.webp" />
        <img src="docs/images/desktop-caller-unverified-light.webp" alt="An incoming call from (720) 555-0199 with an Unverified caller badge" width="210" />
      </picture>
    </td>
    <td width="44%">
      Calls from outside your organization carry the STIR/SHAKEN result: <b>Verified caller</b> with the attestation letter, <b>Partially verified</b>, <b>Caller ID failed verification</b>, or <b>Unverified caller</b> when nobody vouched for the number.
      <br/><br/>
      The result comes from the Aria PBX or from a carrier that sends it, and is believed only from your registrar over TLS. It is shown in history too, and can be turned off per account.
    </td>
  </tr>
</table>

### Business texting and visual voicemail

<table>
  <tr>
    <td width="44%">
      Texts (SMS and MMS) on the business numbers assigned to you, with shared inboxes, delivery status and pictures.
      <br/><br/>
      Voicemail you can see: who called, the message, its transcription, and one click to call back.
      <br/><br/>
      <sub>Needs an Aria PBX. On other PBXes the voicemail button dials in as usual.</sub>
    </td>
    <td width="56%" align="center">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/desktop-messages-thread-dark.webp" />
        <img src="docs/images/desktop-messages-thread-light.webp" alt="A text thread with Marcus Chen, with sent and received messages and delivery status" width="210" />
      </picture>
      &nbsp;
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/desktop-voicemail-message-dark.webp" />
        <img src="docs/images/desktop-voicemail-message-light.webp" alt="A voicemail from Marcus Chen with a player, the transcription, and Call back and Delete buttons" width="210" />
      </picture>
    </td>
  </tr>
</table>

### Clean up a call with AI Voice

In the [official desktop app](https://github.com/5060-Solutions/aria/releases/latest), open **AI Voice** during a connected one-to-one call. Choose your microphone, the incoming audio, or both, then select **Enable for this call**. Each call starts with AI Voice off. Direct SIP and personal accounts can use it locally. Managed accounts need a seat with AI Voice enabled.

| Option | What happens |
| --- | --- |
| **Light** | Clean up speech immediately with the built-in filter. |
| **DFN3** | Open **Settings → AI Voice** and download the 35 MiB low-latency model from GitHub. Aria verifies the file before using it. You can remove it in the same panel. |
| **Sound labels** | Estimate which sounds were reduced, including typing, dogs and roosters. When enabled, Recents keeps counts and durations by direction. |
| **Incoming music** | Detect music, including music on hold. You can leave incoming audio unchanged. Detection never changes the call’s hold state. |

The filters and classifier process audio on this device. The download sends no call audio. If processing falls behind, try Light with just the microphone enabled and labels off.

### Transcripts, summaries and live captions, on your computer

<table>
  <tr>
    <td width="56%" align="center">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/desktop-recordings-dark.webp" />
        <img src="docs/images/desktop-recordings-light.webp" alt="A recorded call opened, with a summary headline, three points and the transcript" width="210" />
      </picture>
      &nbsp;
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/desktop-live-captions-dark.webp" />
        <img src="docs/images/desktop-live-captions-light.webp" alt="A call with Marcus Chen with live captions of both sides under the caller" width="210" />
      </picture>
    </td>
    <td width="44%">
      Record any call with one click, or turn on auto-record per account. Aria transcribes recordings with speaker labels and summarizes them into a headline and the points that matter, entirely on your computer. You download the models in Settings when you want them; nothing is uploaded.
      <br/><br/>
      <b>Live captions</b> during a call (off by default), <b>follow-ups</b> from a summary (copy the list, add a reminder or send a text), and an optional <b>consent tone</b> when a recording starts.
    </td>
  </tr>
</table>

### Security you can check

<table>
  <tr>
    <td width="44%">
      The <b>Encrypted</b> badge appears only when the call audio really is encrypted (SRTP), and Aria warns you when the key would travel without TLS. Passwords live in the system keychain, never in app storage.
      <br/><br/>
      <ul>
        <li><b>Require encryption</b>: an account set to it never connects a call in the clear. A call the far end will not encrypt is refused or ended.</li>
        <li><b>App lock</b>: Aria locks after a period without use and opens with Touch ID or your password on macOS, Windows Hello on Windows, or polkit on Linux.</li>
        <li><b>Encryption at rest</b>: recordings, call history and contacts are encrypted on disk, with the key in the system keychain.</li>
        <li><b>Post-quantum TLS</b>: SIP over TLS offers the X25519MLKEM768 key exchange.</li>
      </ul>
    </td>
    <td width="56%" align="center">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/desktop-require-encryption-dark.webp" />
        <img src="docs/images/desktop-require-encryption-light.webp" alt="Account settings with Media Encryption set to SDES, required, and the note that calls are only placed and answered encrypted" width="210" />
      </picture>
      &nbsp;
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/desktop-app-lock-dark.webp" />
        <img src="docs/images/desktop-app-lock-light.webp" alt="Aria is locked: confirm it is you to see recordings, transcripts and messages, with an Unlock button" width="210" />
      </picture>
    </td>
  </tr>
</table>

### The call follows you

<table>
  <tr>
    <td width="56%" align="center">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/desktop-handoff-dark.webp" />
        <img src="docs/images/desktop-handoff-light.webp" alt="A call with Marcus Chen with a banner offering to continue it on iPhone" width="210" />
      </picture>
      &nbsp;
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/desktop-bluetooth-dark.webp" />
        <img src="docs/images/desktop-bluetooth-light.webp" alt="Settings for moving calls between devices: suggest nearby devices, move the call when this computer locks, and Bluetooth proximity, all on" width="210" />
      </picture>
    </td>
    <td width="44%">
      With <b>Bluetooth proximity</b> on, your computer and your other devices notice each other over Bluetooth, so Aria can offer the call on the device you are near. It is off by default, asks for Bluetooth permission when you turn it on, and sends a code that changes every 15 minutes.
      <br/><br/>
      <sub>macOS, Windows and Linux. Needs an Aria PBX.</sub>
    </td>
  </tr>
</table>

### On your wrist

<table>
  <tr>
    <td width="44%">
      Aria for <b>Apple Watch</b> and <b>Wear OS</b>: a keypad, recents, messages, voicemail and call forwarding, and the choice to talk on the watch or the phone.
      <br/><br/>
      <sub>Apple Watch is in iPhone 1.1.1, out now; Wear OS arrives with Android 1.1.1 once Google approves it. One-tap watch setup comes in the next phone updates (iPhone 1.1.2 is in review).</sub>
    </td>
    <td width="56%" align="center">
      <img src="docs/images/watch-apple-home.webp" alt="Aria on Apple Watch: Keypad, Recents and Messages" width="150" />
      &nbsp;
      <img src="docs/images/watch-wear-talk-on.webp" alt="Aria on Wear OS: Talk on Watch or Pixel 9 Pro for a call from (303) 555-0142" width="160" />
    </td>
  </tr>
</table>

### Built for the working day

<table>
  <tr>
    <td width="56%" align="center">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/desktop-dialer-name-dark.webp" />
        <img src="docs/images/desktop-dialer-name-light.webp" alt="The dialer with the letters m-a-r typed and two matching contacts offered" width="210" />
      </picture>
      &nbsp;
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/desktop-contacts-dark.webp" />
        <img src="docs/images/desktop-contacts-light.webp" alt="Contacts with favorites at the top and a search field" width="210" />
      </picture>
    </td>
    <td width="44%">
      <ul>
        <li>Dial by name, number or SIP address. Type or paste <code>alice@example.org</code> or <code>sip:alice@example.org</code> and press Enter.</li>
        <li>Contacts with favorites and live presence</li>
        <li>Hold, swap and merge into a three-way conference</li>
        <li>Transfer to another number or extension</li>
        <li>Several accounts, switch in one click</li>
        <li>Open <code>tel:</code>, <code>sip:</code> and <code>sips:</code> links to fill the dialer</li>
        <li>Keyboard-driven: ⌘D, ⌘↵, ⌘K, ⌘M, ⌘H, ⌘R</li>
        <li>Light and dark; English, Spanish, German and French</li>
        <li>Signed builds with updates that never restart mid-call</li>
      </ul>
      Search across contacts, calls, texts and voicemails; answer and hang up from USB headsets (Jabra, Poly, Yealink); Do Not Disturb that follows macOS, GNOME and Windows 11 Focus.
    </td>
  </tr>
</table>

### Choose how to call a SIP address

By default, typing `alice@example.org` or `sip:alice@example.org` and pressing Enter routes the call through your active provider. Your provider may restrict which domains it can reach. An explicit address skips phone prefixes and country codes. Provider calls to `sips:` addresses require a TLS connection.

To bypass the provider for one call, enable **Settings → Direct SIP calling**. This setting is off by default. Enter a full address and choose **Direct**. **Provider** and Enter in the dial field keep using your account. Opening a link or recalling a direct call from history fills the dialer so you can choose again. Phone numbers, emergency numbers and feature codes require a provider.

Direct calls work without registration. Choose **Continue without an account** during setup if you have no provider. With an active account, the peer can see your display name and SIP identity. Without an account Aria uses an anonymous SIP identity. The peer can see your IP address in either case. Aria never sends the peer your provider credentials, follows redirects or retries through your provider.

Aria honors an explicit port such as `sip:alice@example.org:5070` or uses SIP DNS service records where available. Use `sips:alice@example.org` for certificate-verified TLS signaling. Direct calls currently need an IPv4 destination that accepts unauthenticated SIP calls. NAT and firewall rules can block signaling or cause one-way audio when the peers cannot reach each other’s media ports. Direct calls have no PBX relay, transfer or move-to-device controls.

### Make a one-to-one video call

**Settings → Video calling** is off by default. Enabling it checks the desktop webview for compatible encoders and decoders. Your camera stays off. Audio remains the default for the call button, Enter, contacts and redial.

1. Enter a number or SIP address and select **Video call**. Choose a camera in the local preview.
2. Confirm **Video via provider**, or choose **Direct video call** for a full SIP address if you enabled direct calling. The camera sends only after the other endpoint accepts video.
3. When a video call comes in, choose **Answer with audio** or **Answer with video**. During an audio call, **Add video** asks the other person to join. **Keep audio only** declines the request without ending the call.

**Camera off** stops capture independently of the microphone. Hold, losing camera access, hiding the app and ending the call also stop capture. To resume, open the preview and confirm again. Recordings, transcripts and summaries contain audio only. Aria removes embedded passcodes and host keys from numeric meeting addresses in call history and SIP diagnostics. Choosing a shortened address in Recents opens the dialer for review.

Both parties need compatible audio. If the peer rejects video or the webview lacks the required camera and WebCodecs support, use an audio call. Video currently targets 640 × 360 at 24 fps. Aria prefers H.264 Constrained Baseline level 3.1 with packetization mode 1 and also supports VP8. Availability depends on the OS and webview. Screen sharing, video conferencing and video recording are outside this feature.

Video needs its own reachable IPv4 UDP port pair for RTP and RTCP, in addition to the audio pair. A gateway or PBX may relay media even on a directly dialed call. Remote packets must come from the address and ports the peer advertised, with RTCP one port above RTP. ICE, TURN, BUNDLE and RTCP multiplexing are unavailable. Test on a reachable network first. A firewall or NAT can let a call connect while blocking pictures.

The video indicator shows RTP for unencrypted media or SRTP for encrypted media. Encrypted calls use separate SDES keys for audio and video. TLS protects the signaling that carries those keys. Confirm both the media and signaling indicators before sharing sensitive information.

[Zoom’s Cloud Room Connector](https://support.zoom.com/hc/en/article?id=zm_kb&sysparm_article=KB0060661) requires a video endpoint and suitable service access. Interoperability with Zoom has not been verified. An ordinary meeting URL does not supply a SIP address.

### Diagnostics for whoever looks after your phones

<table>
  <tr>
    <td width="44%">
      A diagnostics window, docked beside the phone or floating, shows the registration, the live SIP trace with millisecond timing, per-call filtering and RTP stats. Export text, PCAP or a report for your PBX admin.
      <br/><br/>
      An optional <a href="#for-developers">MCP server</a> lets an AI assistant on your computer read the same status and traces, so "why won't it register?" is answered from the actual messages. It is off by default.
    </td>
    <td width="56%" align="center">
      <picture>
        <source media="(prefers-color-scheme: dark)" srcset="docs/images/desktop-diagnostics-dark.webp" />
        <img src="docs/images/desktop-diagnostics-light.webp" alt="The diagnostics window: connection status over TLS, and a SIP trace of a registration and an answered call with timings" width="300" />
      </picture>
    </td>
  </tr>
</table>

### Audio and standards

Opus, G.711 (μ-law and A-law) and G.729. SIP over UDP, TCP or TLS; SRTP (SDES) media encryption; DTMF via RFC 2833. Echo cancellation, noise suppression and automatic gain control. Pick input and output devices, with a mic and speaker test. Guided setup, or scan a QR code to provision an account.

## Install

| Platform | How |
| :-- | :-- |
| **macOS** | `brew install --cask 5060-solutions/tap/aria`, or the universal `.dmg` |
| **Windows** | The `.msi` or setup `.exe`; `winget install 5060Solutions.Aria` once Microsoft finishes reviewing the package |
| **Linux** | The `.deb`, `.rpm` or `.AppImage`; `aria-softphone-bin` on the AUR (pending) |
| **iPhone, Apple Watch** | [App Store](https://apps.apple.com/app/id6840804628) |
| **Android, Wear OS** | [Google Play](https://play.google.com/store/apps/details?id=com.solutions5060.aria) |

Desktop installers are on [aria-softphone.com](https://aria-softphone.com) and the [latest release](https://github.com/5060-Solutions/aria/releases/latest). The phone apps sign in to an Aria PBX, such as [AriaRoute](https://ariaroute.com): your administrator gives you a setup QR code or link.

**First launch on desktop:** enter your **server**, **username** and **password**, or scan the setup QR code from your administrator. Leave domain blank unless your provider says otherwise, and prefer **TLS** if your provider supports it. If registration fails with an authentication error on a FreeSWITCH-based PBX, open **Advanced** and set **Auth Realm** to the realm your provider gives you.

## For businesses

> [!TIP]
> **Aria is free for personal and other non-commercial use. Using it at work needs a commercial license.**
>
> - **Commercial licenses**, per seat.
> - **Branded and custom builds**: Aria with your name and logo, or integrated with your tools.
> - **[AriaRoute](https://ariaroute.com)**, the hosted cloud PBX from 5060 Solutions, where Aria is at its best: moving calls between devices, business texting and visual voicemail come with it, and the phone apps set up from a QR code.
>
> Write to **[sales@5060solutions.com](mailto:sales@5060solutions.com)**.

## Works with any SIP PBX

The desktop app registers with any standard SIP server or provider: Asterisk, FreeSWITCH, 3CX and others. Calling, recording, transcription, contacts and diagnostics work everywhere. Moving calls, calling from another device, texting and visual voicemail need an Aria PBX; caller verification works with the Aria PBX and with carriers that send STIR/SHAKEN results.

Digest authentication returns the server's `opaque` value and retries on a stale nonce, which fixes registration with providers such as Telnyx.

## For developers

How Aria is built, how to run it from source, and how it is tested.

<details>
<summary><b>Assistants (MCP)</b></summary>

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

</details>

<details>
<summary><b>How it's built</b></summary>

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

</details>

<details>
<summary><b>Development</b></summary>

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
./scripts/test-native-macos.sh --lib    # macOS with devices blocked
(cd src-tauri && cargo test --lib)      # other hosts without audio devices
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
pnpm tauri build --features ai-summaries          # on-device transcription and summaries
```

Official installers include transcription and call summaries. Download their separate models in **Settings → Transcription** to enable them.

AI Voice uses a proprietary, statically linked component and compiled controls supplied to the official release build. A checkout of this repository builds the rest of Aria without private credentials. To use AI Voice, install the signed release through the normal desktop updater.

Releases are built by `.github/workflows/release.yml` when a `v*` tag is pushed.

</details>

<details>
<summary><b>Testing</b></summary>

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
(cd src-tauri && cargo clippy -- -D warnings)             # Rust lint
./scripts/test-native-macos.sh --lib                      # macOS with devices blocked
(cd src-tauri && cargo test --lib)                        # other hosts without audio devices
```

The SIP loopback tests use the production audio engine. Plain `cargo test` can open the default microphone and speakers even when the other party is a local fixture. The macOS runner denies camera, microphone and CoreAudio access for the test processes. It accepts the same test filters as Cargo. On other systems, use a test environment with no physical audio devices.

React components have no automated tests yet; UI changes are checked by hand
and with screenshots in the PR. Logic that needs testing is kept out of
components, in `src/utils` or the stores, where Vitest can reach it.

#### Local video verification

Run `./scripts/video-loopback.sh` with FFmpeg, ffprobe, libx264 and libvpx to check real encoded pictures. It generates a 54-frame sequence at 24 fps, sends H.264 and VP8 in both directions over plain and encrypted loopback sockets, checks timestamps and RTCP sender reports, then compares every decoded pixel. It requires no camera, account or PBX. FFmpeg is test equipment only. The normal Rust suite covers SIP consent, direct and registered routing, signaling retries, hold, source checks and teardown.

#### End-to-end test against a PBX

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

</details>

<details>
<summary><b>Contributing</b></summary>

Bug reports and feature requests use the [issue templates](https://github.com/5060-Solutions/aria/issues/new/choose);
questions go to [Discussions](https://github.com/5060-Solutions/aria/discussions).
[CONTRIBUTING.md](CONTRIBUTING.md) has the house rules (conventional commits,
every string in four locales, lint fixed in code), [SECURITY.md](SECURITY.md)
says how to report a vulnerability privately, and the
[code of conduct](CODE_OF_CONDUCT.md) applies everywhere the project meets.

</details>

## License

Free for personal and other non-commercial use; commercial use needs a license from 5060 Solutions ([sales@5060solutions.com](mailto:sales@5060solutions.com)). See [LICENSE](LICENSE).
