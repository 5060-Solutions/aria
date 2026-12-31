import type { CallFailure, SipAccount } from "../types/sip";

export type { CallFailure };

/** An i18n key and its values: what the person is told about a refused call. */
export interface CallFailureMessage {
  key: string;
  values?: Record<string, string | number>;
}

/**
 * Whether a final status on an outgoing call is a failure worth telling the
 * person about. 487 is the answer to this app's own CANCEL (the person hung
 * up while it rang), so it says nothing.
 */
export function isReportableFailure(status: number | undefined | null): status is number {
  return typeof status === "number" && status >= 300 && status !== 487;
}

/** The host of a `sip:`/`sips:` URI or a configured `host[:port]`, lower case, or null. */
export function sipHost(value: string | undefined | null): string | null {
  if (!value) return null;
  let rest = value.trim().replace(/^<|>$/g, "");
  const scheme = /^(sips?):/i.exec(rest);
  if (scheme) {
    rest = rest.slice(scheme[0].length);
    const at = rest.lastIndexOf("@");
    if (at < 0) return null;
    rest = rest.slice(at + 1);
  } else if (/^[a-z][a-z0-9+.-]*:(?!\d)/i.test(rest)) {
    // tel: and other schemes carry no host.
    return null;
  }
  rest = rest.split(/[;?>]/)[0];
  const host = rest.startsWith("[") ? rest.slice(1, rest.indexOf("]")) : rest.replace(/:\d*$/, "");
  const clean = host.replace(/\.$/, "").toLowerCase();
  return clean || null;
}

/**
 * Whether the dialed URI names a host other than the account's own: its
 * domain, registrar or outbound proxy. A bare number is dialed at the
 * account's domain, so it is never foreign.
 */
export function isForeignSipAddress(
  remoteUri: string,
  account: Pick<SipAccount, "domain" | "registrar" | "outboundProxy"> | undefined,
): boolean {
  if (!account) return false;
  const host = sipHost(remoteUri);
  if (!host) return false;
  const own = [account.domain, account.registrar, account.outboundProxy]
    .map(sipHost)
    .filter((h): h is string => h !== null);
  return own.length > 0 && !own.includes(host);
}

/**
 * What to say for an outgoing call the phone system refused with `failure`.
 * `foreign` says the person dialed a SIP address at another domain, which
 * is what a 484 from the PBX almost always means.
 */
export function callFailureMessage(failure: CallFailure, foreign: boolean): CallFailureMessage {
  switch (failure.status) {
    case 484:
      return { key: foreign ? "callFailure.addressIncompleteForeign" : "callFailure.addressIncomplete" };
    case 404:
      return { key: "callFailure.notFound" };
    case 480:
      return { key: "callFailure.unavailable" };
    case 486:
    case 600:
      return { key: "callFailure.busy" };
    case 603:
      return { key: "callFailure.declined" };
    case 403:
      return { key: "callFailure.forbidden" };
    case 488:
    case 606:
      // The same words as a call that ended for want of a common codec.
      return { key: "call.endedUnsupportedAudio" };
    case 503:
      return { key: "callFailure.serviceUnavailable" };
    case 408:
      return { key: "callFailure.timeout" };
    default: {
      const reason = failure.reason?.trim();
      return reason
        ? { key: "callFailure.genericWithReason", values: { status: failure.status, reason } }
        : { key: "callFailure.generic", values: { status: failure.status } };
    }
  }
}

/** The words for a refused call to `remoteUri` on `account`, in the current language. */
export function callFailureText(
  failure: CallFailure,
  remoteUri: string,
  account: Pick<SipAccount, "domain" | "registrar" | "outboundProxy"> | undefined,
  t: (key: string, values?: Record<string, string | number>) => string,
): string {
  const message = callFailureMessage(failure, isForeignSipAddress(remoteUri, account));
  return t(message.key, message.values);
}
