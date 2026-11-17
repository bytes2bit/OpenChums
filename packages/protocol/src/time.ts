import { z } from "zod";

/** An instant as integer milliseconds since the Unix epoch (UTC). Stored and compared as a number. */
export const EpochMs = z.number().int().nonnegative().brand<"EpochMs">();
export type EpochMs = z.infer<typeof EpochMs>;

export const epochMs = (n: number): EpochMs => EpochMs.parse(n);

/** A duration in milliseconds. */
export const DurationMs = z.number().int().nonnegative();
export type DurationMs = z.infer<typeof DurationMs>;

function isIanaTimeZone(tz: string): boolean {
  try {
    new Intl.DateTimeFormat("en-US", { timeZone: tz });
    return tz.length > 0;
  } catch {
    return false;
  }
}

/** An IANA time zone name such as `Europe/Paris`. Schedules evaluate in the Chum's zone (§5). */
export const TimeZone = z.string().refine(isIanaTimeZone, "expected an IANA time zone").brand<"TimeZone">();
export type TimeZone = z.infer<typeof TimeZone>;

/** A BCP 47 locale tag such as `fr-FR`. */
export const Locale = z.string().refine((l) => {
  try {
    return Intl.getCanonicalLocales(l).length === 1;
  } catch {
    return false;
  }
}, "expected a BCP 47 locale");
export type Locale = z.infer<typeof Locale>;
