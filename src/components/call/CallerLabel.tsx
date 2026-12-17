import { Fragment } from "react";

/** Prefer wrapping between SIP user and host, then between DNS labels.
 * A wbr preserves the exact address when selected, copied or read aloud. */
export function CallerLabel({ text }: { text: string }) {
  const at = text.indexOf("@");
  if (at < 0) return text;
  return (
    <>
      {text.slice(0, at + 1)}<wbr />
      {text.slice(at + 1).split(".").map((label, i) => (
        <Fragment key={i}>{i > 0 && <>.<wbr /></>}{label}</Fragment>
      ))}
    </>
  );
}
