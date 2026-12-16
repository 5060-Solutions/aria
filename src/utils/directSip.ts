import type { SipAccount } from "../types/sip";
import { sipAddress } from "./dialTarget";
import { isEmergencyNumber } from "./sipUri";

/** Eligibility for the dedicated Direct button. The normal dial action,
 * contacts, assistant, keyboard Enter and deep links never opt into it. */
export function directTarget(input: string, enabled: boolean): string | null {
  if (!enabled) return null;
  const uri = sipAddress(input);
  if (!uri || uri.includes("@[")) return null; // The RTP engine currently requires IPv4.
  try {
    const user = decodeURIComponent(uri.replace(/^sips?:/, "").split("@")[0]);
    if (/[*#]/.test(user) || isEmergencyNumber(user.replace(/[+(). -]/g, ""))) return null;
  } catch {
    return null;
  }
  return uri;
}

/** Never pass the full account, a password, registrar or trust exception
 * to the direct call command, even if the account has already registered. */
export function directIdentity(account?: SipAccount) {
  if (!account) return null;
  const { username, displayName, domain, srtpMode, codecs } = account;
  return {
    username, displayName, domain, srtpMode,
    codecs: codecs?.map(({ codec, enabled, priority }) => ({ codec, enabled, priority })),
  };
}
