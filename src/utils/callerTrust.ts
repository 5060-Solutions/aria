/**
 * How far the caller's number is vouched for, as the Aria PBX reports it in
 * `X-Aria-Caller-Verification` (src-tauri/src/sip/caller_verification.rs). The
 * backend only believes that header from the account's registrar over TLS;
 * from anywhere else the call arrives with no verification at all. This is a
 * badge, not a guarantee: the app checks no signature itself.
 */
export type CallerTrust = "verified" | "partial" | "unverified";

/**
 * The badge for the PBX's result and attestation letter:
 * passed with A is verified; passed with B or C, or with no letter, is
 * partial; failed is unverified. "none", no result, or a result this app does
 * not know shows nothing.
 */
export function callerTrustFrom(
  result: string | null | undefined,
  attest?: string | null,
): CallerTrust | undefined {
  if (result === "failed") return "unverified";
  if (result !== "passed") return undefined;
  return attest?.toUpperCase() === "A" ? "verified" : "partial";
}

const TRUST_VALUES: readonly CallerTrust[] = ["verified", "partial", "unverified"];

/** The trust value of a stored history row, or `undefined` when there is none. */
export function parseCallerTrust(value: string | null | undefined): CallerTrust | undefined {
  return TRUST_VALUES.find((t) => t === value);
}

/**
 * The trust a call may show. Caller verification is a per-account setting,
 * off by default, so no badge is shown unless the person turned it on.
 */
export function shownCallerTrust(
  result: string | null | undefined,
  attest: string | null | undefined,
  verificationEnabled: boolean,
): CallerTrust | undefined {
  return verificationEnabled ? callerTrustFrom(result, attest) : undefined;
}

/** The i18n key (under `call`) for a trust level's label. */
export function callerTrustLabelKey(trust: CallerTrust): string {
  switch (trust) {
    case "verified":
      return "call.callerVerified";
    case "partial":
      return "call.callerPartial";
    case "unverified":
      return "call.callerUnverified";
  }
}

/** The MUI palette color a trust level is shown in. */
export function callerTrustColor(trust: CallerTrust): "success" | "warning" | "default" {
  switch (trust) {
    case "verified":
      return "success";
    case "partial":
      return "warning";
    case "unverified":
      return "default";
  }
}
