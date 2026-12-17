import type { TFunction } from "i18next";
import { CODEC_INFO } from "../types/sip";

/** The account editor and search share the same destinations. Search can
 * select an editor section without opening an account or reading a password. */
export function accountSections(t: TFunction) {
  return [
    {
      id: "login", label: t("settings.menu.login"),
      terms: [t("wizard.server"), t("wizard.domain"), t("wizard.username"), t("wizard.password"),
        t("wizard.displayName"), t("wizard.authUsername"), t("wizard.authRealm")],
    },
    {
      id: "connection", label: t("settings.menu.connection"),
      terms: [t("wizard.transport"), t("wizard.port"), t("wizard.registrar"), t("wizard.outboundProxy"),
        t("settings.pbxApiUrl"), t("settings.srtpMode"), "SIP · TLS · SRTP · SDES · UDP · TCP"],
    },
    {
      id: "calls", label: t("settings.menu.callOptions"),
      terms: [t("settings.autoRecord"), t("settings.recordingTone"), t("settings.recordingToneRepeat"),
        t("settings.callerVerification")],
    },
    {
      id: "dialing", label: t("settings.dialingRules"),
      terms: [t("settings.autoCountryCode"), t("settings.stripPrefix"), t("settings.prependPrefix")],
    },
    {
      id: "codecs", label: t("settings.codecPriority"),
      terms: [
        t("settings.menu.codecs"),
        ...Object.entries(CODEC_INFO).map(([id, codec]) =>
          id === "pcmu" || id === "pcma" ? `${codec.name} (${id.toUpperCase()})` : codec.name),
      ],
    },
  ] as const;
}

export type AccountSection = ReturnType<typeof accountSections>[number];
