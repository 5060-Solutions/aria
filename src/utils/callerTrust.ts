/**
 * How far the caller's STIR/SHAKEN evidence goes, as the backend assessed it
 * (src-tauri/src/sip/attestation.rs). The backend only believes the evidence
 * from the account's registrar over TLS; anything else arrives as
 * "unverified". This is a badge, not a guarantee: no signature is checked here.
 */
export type CallerTrust = "verified" | "partial" | "unverified";

const TRUST_VALUES: readonly CallerTrust[] = ["verified", "partial", "unverified"];

/** The trust value of an event or history row, or `undefined` when there is none. */
export function parseCallerTrust(value: string | null | undefined): CallerTrust | undefined {
  return TRUST_VALUES.find((t) => t === value);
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

/** The MUI palette colour a trust level is shown in. */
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
