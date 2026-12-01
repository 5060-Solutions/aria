import { Chip } from "@mui/material";
import { useTranslation } from "react-i18next";
import {
  callerTrustColor,
  callerTrustLabelKey,
  type CallerTrust,
} from "../../utils/callerTrust";

/**
 * How far the caller's STIR/SHAKEN evidence goes: verified, partly verified or
 * unverified, with the attestation letter when the carrier gave one.
 */
export function CallerTrustBadge({
  trust,
  attestation,
}: {
  trust: CallerTrust;
  attestation?: string;
}) {
  const { t } = useTranslation();
  const label = attestation
    ? `${t(callerTrustLabelKey(trust))} (${attestation})`
    : t(callerTrustLabelKey(trust));
  return (
    <Chip
      size="small"
      variant="outlined"
      color={callerTrustColor(trust)}
      label={label}
      sx={{ borderRadius: "8px", flexShrink: 0 }}
    />
  );
}
