# Desktop calling

[Back to Aria](../README.md) · [Video calls](../README.md#video-calls) · [AI Voice](../README.md#ai-voice)

## Dial a SIP address

Type or paste `alice@example.org` or `sip:alice@example.org` into the dialer. **Enter** uses your active provider. An explicit address skips phone prefixes and country codes. Providers may restrict which domains they can reach. A provider call to a `sips:` address requires a TLS connection.

For a direct call, turn on **Settings → Direct SIP calling** and choose **Direct** beside the full address. **Provider** and **Enter** still use your account. Opening a SIP link or selecting a direct call in Recents fills the dialer for review. Phone numbers, emergency numbers and feature codes require a provider.

You can choose **Continue without an account** during setup. Without an account, Aria uses an anonymous SIP identity. With an active account, the peer can see your SIP identity and display name. Either way, direct calls expose your IP address to the peer. Aria keeps your provider credentials private, declines redirects and leaves it to you to try a provider call. Direct calls lack PBX transfer and move-to-device controls.

Aria honors an explicit port such as `sip:alice@example.org:5070` and uses SIP DNS service records where available. Use `sips:alice@example.org` for certificate-verified TLS signaling. Direct dialing needs a reachable IPv4 destination that accepts unauthenticated SIP calls.

## Video and network requirements

**Settings → Video calling** checks the desktop webview for compatible encoders and decoders. The camera stays off until you open a preview. The call button, Enter, contacts and redial start with audio. For a video call, choose **Video via provider** or, for a full address with direct calling enabled, **Direct video call**.

- **Camera and consent.** You can decline a request with **Keep audio only**. Putting the call on hold, losing camera access, hiding Aria or ending the call stops capture. To share again, open the preview and confirm.
- **Media.** Both endpoints need compatible audio. Video targets 640 × 360 at 24 fps. Aria prefers H.264 Constrained Baseline level 3.1 with packetization mode 1 and also supports VP8. Codec availability depends on the OS and webview. Video is one-to-one. Screen sharing, group video and video recording are unavailable.
- **Network.** Video needs a separate reachable IPv4 UDP port pair for RTP and RTCP in addition to the audio pair. Packets must arrive from the advertised address and ports, with RTCP one port above RTP. A PBX or gateway may relay media. A firewall or NAT can allow signaling while blocking audio or video. Aria currently requires separate media ports without ICE, TURN, BUNDLE or RTCP multiplexing.
- **Privacy.** The video badge shows RTP or encrypted SRTP. Encrypted calls use separate SDES keys for audio and video. TLS protects the signaling that carries those keys. Check the media and signaling indicators before sharing sensitive information.
- **Meeting invitations.** Look for the SIP video address in the invitation. A web meeting link alone cannot be dialed. Aria removes embedded passcodes and host keys from numeric meeting addresses in Recents and SIP diagnostics. Selecting a shortened address opens the dialer for review.

If video is unavailable, try an audio call. For a call with working audio and a blank picture, check codec support and the media routing at both ends. [Local video verification](../README.md#local-video-verification) exercises the codecs and media transport without a camera or account.
