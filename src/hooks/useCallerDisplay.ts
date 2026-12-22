import type { CountryCode } from "libphonenumber-js";
import { useTranslation } from "react-i18next";
import { useAppStore } from "../stores/appStore";
import type { ActiveCall } from "../types/sip";
import { callerDisplay } from "../utils/callerDisplay";
import { useDirectoryPeople } from "./useDirectory";

/** Ringing, connected and video requests should agree about who's calling. */
export function useCallerDisplay(call: ActiveCall | null) {
  const { t } = useTranslation();
  const contacts = useAppStore((s) => s.contacts);
  const country = useAppStore((s) => s.defaultCountry) as CountryCode;
  const domain = useAppStore((s) => s.accounts.find((a) => a.id === call?.accountId)?.domain);
  const people = useDirectoryPeople(call?.accountId);
  return call ? callerDisplay(call, contacts, country, t("history.unknownCaller"), people, domain) : null;
}
