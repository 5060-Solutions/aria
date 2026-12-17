import { Box, Typography } from "@mui/material";
import { KEYPAD_KEYS } from "../../utils/inCallKeypad";
import { DialerButton } from "../dialer/DialerButton";

interface InCallKeypadProps {
  /** What has been sent on this call, shown above the keys. */
  digits: string;
  onDigit: (digit: string) => void;
}

/** Size all twelve keys from the actual space between the caller and
 * the call controls. Allow the parent to scroll below the minimum size. */
export function InCallKeypad({ digits, onDigit }: InCallKeypadProps) {
  return (
    <Box
      data-testid="in-call-keypad"
      sx={{
        containerType: "size",
        width: "100%",
        // Four 36px keys, three 6px gaps, a 4px gap and the digits line.
        "--digits-height": "1.5rem",
        flex: "1 0 calc(166px + var(--digits-height))",
        display: "flex",
        flexDirection: "column",
        alignItems: "center",
        justifyContent: "center",
        gap: 0.5,
      }}
    >
      <Typography
        data-testid="in-call-digits"
        variant="body1"
        aria-live="polite"
        sx={{
          flexShrink: 0,
          height: "var(--digits-height)",
          maxWidth: "100%",
          overflow: "hidden",
          whiteSpace: "nowrap",
          direction: "rtl",
          textOverflow: "clip",
          fontVariantNumeric: "tabular-nums",
          letterSpacing: "0.12em",
          color: "text.primary",
        }}
      >
        {/* rtl shows the latest digits when the string outgrows the line; the
            bidi mark keeps `*` and `#` from moving to the other end. */}
        <bdi dir="ltr">{digits}</bdi>
      </Typography>
      <Box
        sx={{
          // Use the same line height here when the system text size increases.
          "--dial-key": "36px",
          "@supports (height: 1cqh)": { "--dial-key": "clamp(36px, calc((100cqh - var(--digits-height) - 22px) / 4), 60px)" },
          display: "grid",
          gridTemplateColumns: "repeat(3, var(--dial-key))",
          gap: "6px",
          justifyContent: "center",
        }}
      >
        {KEYPAD_KEYS.map(({ digit, letters }) => (
          <DialerButton
            key={digit}
            digit={digit}
            letters={letters || undefined}
            onPress={onDigit}
          />
        ))}
      </Box>
    </Box>
  );
}
