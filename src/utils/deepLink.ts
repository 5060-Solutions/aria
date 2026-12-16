import { pastedNumber, sipAddress } from "./dialTarget";

/** Prefill a single dialable destination. Opening a link never places a call. */
export function deepLinkTarget(url: string): string | null {
  const scheme = url.match(/^(tel|sips?):/i)?.[0].toLowerCase();
  if (!scheme) return null;
  const raw = url.slice(scheme.length);
  if (scheme !== "tel:") {
    // A literal separator makes any %40 in the user unambiguous. Otherwise
    // accept exactly one encoded separator, never guess which one is the host.
    const parts = raw.includes("@") ? [raw] : raw.split("%40");
    if (parts.length > 2) return null;
    const address = sipAddress(scheme + parts.join("@"));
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
