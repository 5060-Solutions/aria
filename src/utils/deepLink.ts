import { pastedNumber, sipAddress } from "./dialTarget";

/** Prefill a single dialable destination. Opening a link never places a call. */
export function deepLinkTarget(url: string): string | null {
  const scheme = url.match(/^(tel|sips?):/i)?.[0].toLowerCase();
  if (!scheme) return null;
  const raw = url.slice(scheme.length);
  if (scheme !== "tel:") {
    // Decode a link-escaped separator, leaving escapes in the SIP user intact.
    const address = sipAddress(scheme + (raw.includes("@") ? raw : raw.replace(/%40/i, "@")));
    if (address) return address.replace(/^sip:/, "");
    if (scheme === "sips:") return null;
  }
  try {
    const number = decodeURIComponent(raw);
    if (/[@:\r\n]/.test(number)) return null;
    return pastedNumber(number);
  } catch {
    return null;
  }
}
