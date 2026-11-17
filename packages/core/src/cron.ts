/**
 * Five-field cron evaluated in an IANA time zone with explicit daylight-saving rules (§6.2, D-20).
 *
 * Fields: minute (0–59) hour (0–23) day-of-month (1–31) month (1–12 or JAN–DEC) day-of-week (0–7 or SUN–SAT;
 * 0 and 7 are Sunday). Supports `*`, numbers, ranges `a-b`, lists `a,b` and steps `*\/n`, `a-b/n`.
 * When both day-of-month and day-of-week are restricted, a day matches if either matches (classic cron).
 *
 * Daylight saving, decided here:
 * - A wall time that does not exist (spring-forward gap) fires once, shifted forward by the gap length
 *   (Temporal "compatible" disambiguation). A scheduled run is never silently skipped.
 * - A wall time that occurs twice (fall-back overlap) fires once, at its first occurrence.
 */
import {
  type EpochMs,
  type ErrorEnvelope,
  epochMs,
  err,
  errorEnvelope,
  ok,
  type Result,
} from "@openchums/protocol";

export interface CronSchedule {
  readonly source: string;
  readonly minutes: readonly number[];
  readonly hours: readonly number[];
  readonly daysOfMonth: ReadonlySet<number>;
  readonly months: ReadonlySet<number>;
  readonly daysOfWeek: ReadonlySet<number>;
  readonly domRestricted: boolean;
  readonly dowRestricted: boolean;
}

const MONTH_NAMES = ["JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC"];
const DAY_NAMES = ["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"];

function parseValue(token: string, names: readonly string[] | undefined, offset: number): number {
  const upper = token.toUpperCase();
  if (names) {
    const i = names.indexOf(upper);
    if (i >= 0) return i + offset;
  }
  if (!/^\d+$/.test(token)) return Number.NaN;
  return Number(token);
}

function parseField(
  field: string,
  min: number,
  max: number,
  names?: readonly string[],
  nameOffset = 0,
): Result<number[], string> {
  const values = new Set<number>();
  for (const part of field.split(",")) {
    const [rangePart, stepPart, extra] = part.split("/");
    if (extra !== undefined || rangePart === undefined || rangePart === "") return err(`bad term "${part}"`);
    const step = stepPart === undefined ? 1 : Number(stepPart);
    if (!Number.isInteger(step) || step < 1) return err(`bad step in "${part}"`);
    let lo: number;
    let hi: number;
    if (rangePart === "*") {
      lo = min;
      hi = max;
    } else {
      const [a, b, more] = rangePart.split("-");
      if (more !== undefined || a === undefined) return err(`bad range "${rangePart}"`);
      lo = parseValue(a, names, nameOffset);
      hi = b === undefined ? (stepPart === undefined ? lo : max) : parseValue(b, names, nameOffset);
    }
    if (!Number.isInteger(lo) || !Number.isInteger(hi) || lo < min || hi > max || lo > hi) {
      return err(`"${part}" is outside ${min}-${max}`);
    }
    for (let v = lo; v <= hi; v += step) values.add(v);
  }
  return ok([...values].sort((x, y) => x - y));
}

export function parseCron(source: string): Result<CronSchedule, ErrorEnvelope> {
  const fields = source.trim().split(/\s+/);
  if (fields.length !== 5) {
    return err(errorEnvelope("invalid_argument", `cron "${source}" must have five fields`));
  }
  const [mi, ho, dom, mo, dow] = fields as [string, string, string, string, string];
  const parsed = [
    parseField(mi, 0, 59),
    parseField(ho, 0, 23),
    parseField(dom, 1, 31),
    parseField(mo, 1, 12, MONTH_NAMES, 1),
    parseField(dow, 0, 7, DAY_NAMES, 0),
  ] as const;
  for (const [i, r] of parsed.entries()) {
    if (!r.ok) return err(errorEnvelope("invalid_argument", `cron "${source}" field ${i + 1}: ${r.error}`));
  }
  const [minutes, hours, days, months, weekdays] = parsed.map((r) => (r.ok ? r.value : [])) as [
    number[],
    number[],
    number[],
    number[],
    number[],
  ];
  return ok({
    source,
    minutes,
    hours,
    daysOfMonth: new Set(days),
    months: new Set(months),
    daysOfWeek: new Set(weekdays.map((d) => d % 7)),
    domRestricted: dom !== "*" && !dom.startsWith("*/"),
    dowRestricted: dow !== "*" && !dow.startsWith("*/"),
  });
}

function dayMatches(s: CronSchedule, date: Temporal.PlainDate): boolean {
  if (!s.months.has(date.month)) return false;
  const dom = s.daysOfMonth.has(date.day);
  const dow = s.daysOfWeek.has(date.dayOfWeek % 7); // Temporal: Monday=1 … Sunday=7
  if (s.domRestricted && s.dowRestricted) return dom || dow;
  return dom && dow;
}

/** All fire instants of one local calendar day, after DST resolution, ascending and unique. */
function fireTimesOnDay(s: CronSchedule, date: Temporal.PlainDate, timeZone: string): number[] {
  if (!dayMatches(s, date)) return [];
  const out = new Set<number>();
  for (const hour of s.hours) {
    for (const minute of s.minutes) {
      const local = date.toPlainDateTime({ hour, minute });
      out.add(local.toZonedDateTime(timeZone, { disambiguation: "compatible" }).epochMilliseconds);
    }
  }
  return [...out].sort((a, b) => a - b);
}

const MAX_SCAN_DAYS = 366 * 8;

/** Fire instants in `(after, until]`, ascending. */
export function fireTimesBetween(
  s: CronSchedule,
  timeZone: string,
  after: EpochMs,
  until: EpochMs,
): EpochMs[] {
  if (until <= after) return [];
  const startDay = Temporal.Instant.fromEpochMilliseconds(after).toZonedDateTimeISO(timeZone).toPlainDate();
  const endDay = Temporal.Instant.fromEpochMilliseconds(until).toZonedDateTimeISO(timeZone).toPlainDate();
  const out = new Set<number>();
  // A gap shift can move a time past midnight, so include the previous day too.
  for (
    let day = startDay.subtract({ days: 1 });
    Temporal.PlainDate.compare(day, endDay) <= 0;
    day = day.add({ days: 1 })
  ) {
    for (const t of fireTimesOnDay(s, day, timeZone)) if (t > after && t <= until) out.add(t);
  }
  return [...out].sort((a, b) => a - b).map(epochMs);
}

/** The first fire instant strictly after `after`, or undefined if none within eight years. */
export function nextFireTime(s: CronSchedule, timeZone: string, after: EpochMs): EpochMs | undefined {
  let day = Temporal.Instant.fromEpochMilliseconds(after)
    .toZonedDateTimeISO(timeZone)
    .toPlainDate()
    .subtract({ days: 1 });
  for (let i = 0; i < MAX_SCAN_DAYS; i++, day = day.add({ days: 1 })) {
    const t = fireTimesOnDay(s, day, timeZone).find((x) => x > after);
    if (t !== undefined) return epochMs(t);
  }
  return undefined;
}
