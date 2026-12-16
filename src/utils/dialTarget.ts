// Keep this small, dialable subset of SIP URIs in sync with the native IPC
// validator. No display names, passwords, URI headers or method overrides.
function validHost(host: string): boolean {
  if (host.startsWith("[")) {
    if (!/^\[[0-9a-f:.]+\]$/i.test(host)) return false;
    try {
      // URL's IPv6 parser accepts compressed and IPv4-mapped literals.
      return Boolean(new URL(`http://${host}`).hostname);
    } catch {
      return false;
    }
  }
  if (host.length > 253) return false;
  const parts = host.split(".");
  if (/^[0-9.]+$/.test(host)) {
    return parts.length === 4 && parts.every((n) => /^(0|[1-9]\d{0,2})$/.test(n) && Number(n) <= 255);
  }
  return parts.every((part) => /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/i.test(part));
}

/** Keep the user, host and port as supplied. Only the scheme is normalized. */
export function sipAddress(input: string): string | null {
  const value = input.trim();
  if (value.length > 2048 || !value.includes("@")) return null;
  const match = /^(sips?:)?([^@]+)@(\[[^\]]+\]|[^:;]+)(?::(\d{1,5}))?((?:;[^;]+)*)$/i.exec(value);
  if (!match) return null;
  const [, scheme = "sip:", user, host, port, params] = match;
  if (!/^(?:[a-z0-9!$&'()*+,._~=-]|%[0-9a-f]{2})+$/i.test(user) || /%(?:[01][0-9a-f]|7f)/i.test(user)) return null;
  if (!validHost(host) || (port && (port.startsWith("0") || Number(port) > 65535))) return null;

  const seen = new Set<string>();
  for (const param of params.toLowerCase().split(";").slice(1)) {
    if (!/^(?:transport=(?:udp|tcp|tls)|user=(?:phone|ip))$/.test(param)) return null;
    if (scheme.toLowerCase() === "sips:" && param === "transport=udp") return null;
    const key = param.split("=")[0];
    if (seen.has(key)) return null;
    seen.add(key);
  }
  return `${scheme.toLowerCase()}${user}@${host}${port ? ":" + port : ""}${params}`;
}

/** A partial/malformed address must never resolve to the first matching contact. */
export function dialInputKind(input: string): "empty" | "number" | "name" | "address" | "invalid" {
  const value = input.trim();
  if (!value) return "empty";
  if (/^(?:sip:)?\+?[0-9*#() .-]+$/i.test(value) && /[0-9*#]/.test(value)) return "number";
  if (/[@:]/.test(value)) return sipAddress(value) ? "address" : "invalid";
  // A lone + or other punctuation must not submit a similarly named contact.
  return /\p{L}/u.test(value) ? "name" : "empty";
}

/** Keep existing number-paste behavior, including Arabic-Indic numerals. */
export function pastedNumber(input: string): string | null {
  const value = input.trim();
  const normalized = value.replace(/[\u0660-\u0669\u06f0-\u06f9]/g, (digit) =>
    String(digit.charCodeAt(0) - (digit.charCodeAt(0) <= 0x0669 ? 0x0660 : 0x06f0)),
  );
  if (!/^(?:sip:)?\+?[0-9*#() \u00a0\u202f.-]+$/i.test(normalized)) return null;
  const number = normalized.replace(/^sip:/i, "").replace(/[() \u00a0\u202f.-]/g, "");
  return /[0-9*#]/.test(number) ? number : null;
}

/**
 * Ignore unrelated clipboard text. A rejected address must replace any
 * previous target with an empty field so Enter cannot dial the old party.
 * Never copy a rejected password, line break or header into the store.
 */
export function dialPaste(input: string): { value: string; invalidAddress: boolean } | null {
  const value = sipAddress(input) ? input.trim() : pastedNumber(input);
  if (value) return { value, invalidAddress: false };
  return /[@:]/.test(input) ? { value: "", invalidAddress: true } : null;
}

/** Catch malformed addresses before holding an active call. For automatic
 * accounts the native layer checks the transport actually selected by DNS. */
export function dialTargetError(input: string, transport?: string): "dialer.invalidSipAddress" | "dialer.sipsRequiresTls" | null {
  if (dialInputKind(input) === "invalid") return "dialer.invalidSipAddress";
  if (/^sips:/i.test(input.trim()) && (transport === "tcp" || transport === "udp")) return "dialer.sipsRequiresTls";
  return null;
}
