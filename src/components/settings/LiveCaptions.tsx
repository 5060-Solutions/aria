import { invoke } from "@tauri-apps/api/core";
import { useEffect, useState } from "react";
import { Box } from "@mui/material";
import { SettingsSwitch } from "./SettingsSwitch";
import { useTranslation } from "react-i18next";
import { useCaptionsStore } from "../../stores/captionsStore";

/** The live captions switches, both off by default. Shown alongside the recording settings. */
export function LiveCaptions() {
  const { t } = useTranslation();
  const enabled = useCaptionsStore((s) => s.enabled);
  const includeMine = useCaptionsStore((s) => s.includeMine);
  const setEnabled = useCaptionsStore((s) => s.setEnabled);
  const setIncludeMine = useCaptionsStore((s) => s.setIncludeMine);
  const [built, setBuilt] = useState(true);

  useEffect(() => {
    void useCaptionsStore.getState().load();
    invoke<boolean>("ai_available")
      .then(setBuilt)
      .catch(() => setBuilt(false));
  }, []);

  return (
    <Box sx={{ mt: 1 }}>
      <SettingsSwitch
        id="captions-enable"
        label={t("captions.enable")}
        hint={built ? t("captions.enableHint") : t("captions.notBuiltHint")}
        checked={enabled}
        disabled={!built}
        onChange={(on) => void setEnabled(on)}
      />
      <SettingsSwitch
        id="captions-mine"
        label={t("captions.includeMine")}
        hint={t("captions.includeMineHint")}
        checked={includeMine}
        disabled={!built || !enabled}
        onChange={(on) => void setIncludeMine(on)}
      />
    </Box>
  );
}
