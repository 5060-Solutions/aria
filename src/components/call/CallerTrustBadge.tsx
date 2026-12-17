import { Chip } from "@mui/material";
import { useTranslation } from "react-i18next";
import {
  callerTrustColor,
  callerTrustLabelKey,
  callerTrustVariant,
  type CallerTrust,
} from "../../utils/callerTrust";

/**
 * How far the caller's number is vouched for: verified, partly verified,
 * failed verification, or an outside caller nobody vouched for, with the
 * attestation letter when there was one.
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
      variant={callerTrustVariant(trust)}
      color={callerTrustColor(trust)}
      label={label}
      sx={{
        borderRadius: "8px", maxWidth: "100%", height: "auto", minHeight: 24,
        "& .MuiChip-label": { whiteSpace: "normal", textAlign: "center", py: 0.25 },
      }}
    />
  );
}
