import { useEffect, useState } from "react";
import { Box, Switch, Typography } from "@mui/material";
import { invoke } from "@tauri-apps/api/core";
import { useTranslation } from "react-i18next";
import { useCaptionsStore } from "../../stores/captionsStore";

interface RowProps {
  id: string;
  label: string;
  hint: string;
  checked: boolean;
  disabled?: boolean;
  onChange: (on: boolean) => void;
}

function Row({ id, label, hint, checked, disabled, onChange }: RowProps) {
  return (
    <Box sx={{ display: "flex", alignItems: "center", gap: 1.5, py: 0.75 }}>
      <Box sx={{ flex: 1, minWidth: 0 }}>
        <Typography id={`${id}-label`} variant="body2">
          {label}
        </Typography>
        <Typography id={`${id}-hint`} variant="caption" sx={{ color: "text.secondary", display: "block" }}>
          {hint}
        </Typography>
      </Box>
      <Switch
        size="small"
        checked={checked}
        disabled={disabled}
        onChange={(e) => onChange(e.target.checked)}
        slotProps={{ input: { "aria-labelledby": `${id}-label`, "aria-describedby": `${id}-hint` } }}
      />
    </Box>
  );
}

/** The live captions switches, both off by default. Shown inside the transcription section. */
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
      <Row
        id="captions-enable"
        label={t("captions.enable")}
        hint={built ? t("captions.enableHint") : t("captions.notBuiltHint")}
        checked={enabled}
        disabled={!built}
        onChange={(on) => void setEnabled(on)}
      />
      <Row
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
