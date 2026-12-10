/**
 * How far the caller's number is vouched for. The backend reports one result
 * per incoming call (src-tauri/src/sip/caller_verification.rs): the Aria PBX's
 * `X-Aria-Caller-Verification` header, or else a carrier's STIR/SHAKEN
 * `verstat` parameter. Either is believed only from the account's registrar
 * over TLS; from anywhere else the call arrives with no verification at all.
 * This is a badge, not a guarantee: the app checks no signature itself.
 *
 * - verified: passed with attestation A
 * - partial: passed with B or C, or with no letter (a carrier's `verstat`)
 * - failed: the number failed verification
 * - unvalidated: an outside call nobody vouched for ("Unverified caller")
 *
 * An internal call carries no result and shows nothing.
 */
export type CallerTrust = "verified" | "partial" | "failed" | "unvalidated";

/** Whether a new account shows caller verification. Existing accounts keep their saved value. */
export const DEFAULT_SHOW_CALLER_VERIFICATION = true;

/**
 * The badge for a result and attestation letter. No result, or a result this
 * app does not know, shows nothing.
 */
export function callerTrustFrom(
  result: string | null | undefined,
  attest?: string | null,
): CallerTrust | undefined {
  switch (result) {
    case "passed":
      return attest?.toUpperCase() === "A" ? "verified" : "partial";
    case "failed":
      return "failed";
    case "none":
      return "unvalidated";
    default:
      return undefined;
  }
}

const TRUST_VALUES: readonly CallerTrust[] = ["verified", "partial", "failed", "unvalidated"];

/**
 * The trust value of a stored history row, or `undefined` when there is none.
 * Rows saved before "failed" and "unvalidated" existed stored a failure as
 * "unverified".
 */
export function parseCallerTrust(value: string | null | undefined): CallerTrust | undefined {
  if (value === "unverified") return "failed";
  return TRUST_VALUES.find((t) => t === value);
}

/**
 * The trust a call may show. Caller verification is a per-account setting, so
 * no badge is shown when the person turned it off.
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
    case "failed":
      return "call.callerFailed";
    case "unvalidated":
      return "call.callerUnverified";
  }
}

/** The MUI palette color a trust level is shown in. */
export function callerTrustColor(trust: CallerTrust): "success" | "warning" | "default" {
  switch (trust) {
    case "verified":
      return "success";
    case "partial":
    case "failed":
      return "warning";
    case "unvalidated":
      return "default";
  }
}

/** The chip variant: a failure is filled, so it reads apart from a partial pass. */
export function callerTrustVariant(trust: CallerTrust): "filled" | "outlined" {
  return trust === "failed" ? "filled" : "outlined";
}
