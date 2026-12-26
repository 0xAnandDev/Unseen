const when = new Intl.DateTimeFormat(undefined, { dateStyle: "medium", timeStyle: "short" });

/** A moment in this device's time zone. */
export function Time({ at }: { at: string }) {
  return <time dateTime={at}>{when.format(new Date(at))}</time>;
}
