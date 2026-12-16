import type { CallHistoryEntry } from "../types/sip";

/** Numeric meeting destinations may carry a passcode and host key after
 * the meeting number. Preserve only the reusable public address. A SIP
 * provider can put the same dial string back in the display name. */
export function publicAddress(uri: string): string {
  const marker = uri.lastIndexOf("@");
  if (marker < 1) return uri;
  const user = uri.slice(0, marker);
  const match = /^((?:sips?:)?(?:\d|%3\d)+)(?:[.*#]|%2[ae3])/i.exec(user);
  return match ? match[1] + uri.slice(marker) : uri;
}

export function publicHistory(entry: CallHistoryEntry): CallHistoryEntry {
  const remoteUri = publicAddress(entry.remoteUri);
  const remoteName = remoteUri === entry.remoteUri && entry.remoteName
    ? publicAddress(entry.remoteName + "@").slice(0, -1) : undefined;
  return { ...entry, remoteUri, remoteName };
}
