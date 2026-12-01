import { useState } from "react";
import { Box, Collapse, ListItemButton, ListItemIcon, ListItemText, Switch, Typography } from "@mui/material";
import HeadsetMicIcon from "@mui/icons-material/HeadsetMic";
import ExpandLessIcon from "@mui/icons-material/ExpandLess";
import ExpandMoreIcon from "@mui/icons-material/ExpandMore";
import { useTranslation } from "react-i18next";
import { useErgonomicsStore } from "../../stores/ergonomicsStore";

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

/** Hardware and OS settings: headset buttons, OS Focus to Do Not Disturb. Off by default. */
export function Ergonomics() {
  const { t } = useTranslation();
  const [open, setOpen] = useState(false);
  const headsetControl = useErgonomicsStore((s) => s.headsetControl);
  const focusDnd = useErgonomicsStore((s) => s.focusDnd);
  const setHeadsetControl = useErgonomicsStore((s) => s.setHeadsetControl);
  const setFocusDnd = useErgonomicsStore((s) => s.setFocusDnd);

  return (
    <>
      <ListItemButton
        onClick={() => setOpen(!open)}
        aria-expanded={open}
        sx={{ borderRadius: "16px", mb: 0.5 }}
      >
        <ListItemIcon sx={{ minWidth: 40 }}>
          <HeadsetMicIcon sx={{ fontSize: 20 }} />
        </ListItemIcon>
        <ListItemText
          primary={t("ergonomics.settingsTitle")}
          secondary={t("ergonomics.settingsIntro")}
          slotProps={{ primary: { sx: { fontSize: "0.9rem" } }, secondary: { sx: { fontSize: "0.7rem" } } }}
        />
        {open ? <ExpandLessIcon sx={{ fontSize: 20 }} /> : <ExpandMoreIcon sx={{ fontSize: 20 }} />}
      </ListItemButton>
      <Collapse in={open} mountOnEnter unmountOnExit>
        <Box sx={{ px: 2, pb: 2 }}>
          <Row
            id="ergonomics-headset"
            label={t("ergonomics.headsetControl")}
            hint={t("ergonomics.headsetControlHint")}
            checked={headsetControl}
            onChange={setHeadsetControl}
          />
          <Row
            id="ergonomics-focus"
            label={t("ergonomics.focusDnd")}
            hint={t("ergonomics.focusDndHint")}
            checked={focusDnd}
            onChange={setFocusDnd}
          />
          {/* Captions need the call's audio on the transcriber, which the media
              path does not expose yet. Shown off and unavailable, like the
              Bluetooth proximity switch, rather than a setting that does nothing. */}
          <Row
            id="ergonomics-captions"
            label={t("ergonomics.liveCaptions")}
            hint={t("ergonomics.liveCaptionsUnavailable")}
            checked={false}
            disabled
            onChange={() => {}}
          />
        </Box>
      </Collapse>
    </>
  );
}
