import { SettingsSwitch } from "./SettingsSwitch";
import { useTranslation } from "react-i18next";
import { useErgonomicsStore } from "../../stores/ergonomicsStore";

/** Hardware and OS settings: headset buttons, OS Focus to Do Not Disturb. Off by default. */
export function Ergonomics() {
  const { t } = useTranslation();
  const headsetControl = useErgonomicsStore((s) => s.headsetControl);
  const focusDnd = useErgonomicsStore((s) => s.focusDnd);
  const setHeadsetControl = useErgonomicsStore((s) => s.setHeadsetControl);
  const setFocusDnd = useErgonomicsStore((s) => s.setFocusDnd);

  return (
    <>
      <SettingsSwitch
        id="ergonomics-headset"
        label={t("ergonomics.headsetControl")}
        hint={t("ergonomics.headsetControlHint")}
        checked={headsetControl}
        onChange={setHeadsetControl}
      />
      <SettingsSwitch
        id="ergonomics-focus"
        label={t("ergonomics.focusDnd")}
        hint={t("ergonomics.focusDndHint")}
        checked={focusDnd}
        onChange={setFocusDnd}
      />
    </>
  );
}
