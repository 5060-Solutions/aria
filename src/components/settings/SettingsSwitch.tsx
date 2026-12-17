import { Box, Switch, Typography } from "@mui/material";

interface RowProps {
  id: string;
  label: string;
  hint: string;
  checked: boolean;
  disabled?: boolean;
  onChange: (on: boolean) => void;
}

export function SettingsSwitch({ id, label, hint, checked, disabled, onChange }: RowProps) {
  return (
    <Box sx={{ display: "flex", alignItems: "flex-start", gap: 1.5, py: 1 }}>
      <Box sx={{ flex: 1, minWidth: 0 }}>
        <Typography component="label" htmlFor={id} id={`${id}-label`} variant="body2" sx={{ fontWeight: 550 }}>
          {label}
        </Typography>
        <Typography id={`${id}-hint`} variant="caption" sx={{ color: "text.secondary", display: "block", mt: 0.5, lineHeight: 1.45 }}>
          {hint}
        </Typography>
      </Box>
      <Switch
        size="small"
        checked={checked}
        disabled={disabled}
        onChange={(e) => onChange(e.target.checked)}
        slotProps={{ input: { id, "aria-labelledby": `${id}-label`, "aria-describedby": `${id}-hint` } }}
      />
    </Box>
  );
}
