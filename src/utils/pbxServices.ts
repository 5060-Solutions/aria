import type { Mailbox } from "./voicemail";

/** Only an explicit false means that the current extension lacks a service. */
export interface PbxAccountInfo {
  country: string | null;
  voicemail: boolean | null;
  visualVoicemail: boolean | null;
  messaging: boolean | null;
}

export function sameMailbox(left?: Mailbox | null, right?: Mailbox | null): boolean {
  return !!left && !!right && left.accountId === right.accountId && left.apiUrl === right.apiUrl &&
    left.extension === right.extension && left.domain === right.domain;
}

/** Distinguish a disabled service from a network failure and a bad API origin.
 *  Never translate by parsing the server's prose or surface its raw response. */
export function serviceProblem(error: unknown) {
  const { kind, status } = (error ?? {}) as { kind?: string; status?: number };
  if (kind === "noMailbox") return "noMailbox";
  if (kind === "noPassword" || kind === "unauthorized" || status === 401) return "signIn";
  if (kind === "invalidUrl" || kind === "notBound" || (kind === "status" && status === 404)) return "address";
  if (status === 403 || (kind === "rejected" && status === 404)) return "unavailable";
  if (status === 429) return "busy";
  if (kind === "network") return "connection";
  return "temporary";
}
