use super::*;
use jiff::Timestamp;
fn ms(s: &str) -> EpochMs {
    EpochMs::new(s.parse::<Timestamp>().unwrap().as_millisecond()).unwrap()
}
fn iso(t: EpochMs) -> String {
    Timestamp::from_millisecond(t.get()).unwrap().to_string()
}
fn cron(s: &str) -> CronSchedule {
    parse_cron(s).unwrap()
}
fn tz(s: &str) -> TimeZone {
    TimeZone::new(s).unwrap()
}
fn fires(c: &str, z: &str, a: &str, b: &str) -> Vec<String> {
    fire_times_between(&cron(c), &tz(z), ms(a), ms(b))
        .unwrap()
        .into_iter()
        .map(iso)
        .collect()
}
#[test]
fn rejects_malformed_expressions() {
    for bad in [
        "60 * * * *",
        "* * *",
        "1-2-3 * * * *",
        "*/0 * * * *",
        "* * 0 * *",
        "* * * 13 *",
        "x * * * *",
    ] {
        assert!(parse_cron(bad).is_err(), "{bad}");
    }
    let error = parse_cron("60 * * * *").unwrap_err();
    assert_eq!(error.code(), ErrorCode::InvalidArgument);
    assert_eq!(
        error.message(),
        "cron \"60 * * * *\" field 1: \"60\" is outside 0-59"
    );
}
#[test]
fn accepts_names_steps_ranges_and_lists() {
    let s = cron("*/15 8-10/2 1,15 JAN-MAR MON-FRI");
    assert_eq!(s.minutes, [0, 15, 30, 45]);
    assert_eq!(s.hours, [8, 10]);
    assert_eq!(s.months.into_iter().collect::<Vec<_>>(), [1, 2, 3]);
    assert_eq!(s.days_of_week.into_iter().collect::<Vec<_>>(), [1, 2, 3, 4, 5]);
}
#[test]
fn weekday_wall_time_across_paris_spring_forward() {
    assert_eq!(
        fires(
            "30 7 * * 1-5",
            "Europe/Paris",
            "2026-03-26T00:00:00Z",
            "2026-04-01T00:00:00Z"
        ),
        [
            "2026-03-26T06:30:00Z",
            "2026-03-27T06:30:00Z",
            "2026-03-30T05:30:00Z",
            "2026-03-31T05:30:00Z"
        ]
    );
}
#[test]
fn paris_gap_shifts_forward_once() {
    assert_eq!(
        fires(
            "30 2 * * *",
            "Europe/Paris",
            "2026-03-28T12:00:00Z",
            "2026-03-30T12:00:00Z"
        ),
        ["2026-03-29T01:30:00Z", "2026-03-30T00:30:00Z"]
    );
}
#[test]
fn paris_overlap_uses_first_occurrence_once() {
    assert_eq!(
        fires(
            "30 2 * * *",
            "Europe/Paris",
            "2026-10-24T12:00:00Z",
            "2026-10-25T12:00:00Z"
        ),
        ["2026-10-25T00:30:00Z"]
    );
}
#[test]
fn half_hour_overlap_day_has_48_unique_wall_times() {
    let f = fire_times_between(
        &cron("*/30 * * * *"),
        &tz("Europe/Paris"),
        ms("2026-10-24T21:59:00Z"),
        ms("2026-10-25T22:59:00Z"),
    )
    .unwrap();
    assert_eq!(f.len(), 48);
    let wall: BTreeSet<_> = f
        .into_iter()
        .map(|t| {
            Timestamp::from_millisecond(t.get())
                .unwrap()
                .to_zoned(tz("Europe/Paris").to_jiff())
                .time()
        })
        .collect();
    assert_eq!(wall.len(), 48);
}
#[test]
fn new_york_gap_at_two_runs_at_three() {
    assert_eq!(
        fires(
            "0 2 * * *",
            "America/New_York",
            "2026-03-08T00:00:00Z",
            "2026-03-09T00:00:00Z"
        ),
        ["2026-03-08T07:00:00Z"]
    );
}
#[test]
fn restricted_dom_and_dow_match_either_and_seven_is_sunday() {
    assert_eq!(
        fires("0 9 1 * 7", "UTC", "2026-11-01T00:00:00Z", "2026-12-02T00:00:00Z"),
        [
            "2026-11-01T09:00:00Z",
            "2026-11-08T09:00:00Z",
            "2026-11-15T09:00:00Z",
            "2026-11-22T09:00:00Z",
            "2026-11-29T09:00:00Z",
            "2026-12-01T09:00:00Z"
        ]
    );
}
#[test]
fn next_fire_finds_leap_day_and_bounds_impossible_dates() {
    assert_eq!(
        iso(
            next_fire_time(&cron("0 0 29 2 *"), &tz("UTC"), ms("2026-03-01T00:00:00Z"))
                .unwrap()
                .unwrap()
        ),
        "2028-02-29T00:00:00Z"
    );
    assert_eq!(
        next_fire_time(&cron("0 0 31 2 *"), &tz("UTC"), ms("2026-03-01T00:00:00Z")).unwrap(),
        None
    );
    assert_eq!(
        iso(
            next_fire_time(&cron("0 0 29 2 *"), &tz("UTC"), ms("2096-02-29T00:00:00Z"))
                .unwrap()
                .unwrap()
        ),
        "2104-02-29T00:00:00Z"
    );
}
#[test]
fn steps_follow_js_number_conversion_and_single_value_to_max() {
    for (expr, want) in [
        ("5/2 * * * *", (5..60).step_by(2).collect::<Vec<i8>>()),
        ("*/0x10 * * * *", vec![0, 16, 32, 48]),
        ("*/1e1 * * * *", vec![0, 10, 20, 30, 40, 50]),
        ("*/+15 * * * *", vec![0, 15, 30, 45]),
        ("*/15.0 * * * *", vec![0, 15, 30, 45]),
    ] {
        assert_eq!(cron(expr).minutes, want, "{expr}");
    }
    for expr in [
        "*/ * * * *",
        "*/Infinity * * * *",
        "*/1.5 * * * *",
        "1/2/3 * * * *",
        "1, * * * *",
        "1- * * * *",
        "+1 * * * *",
    ] {
        assert!(parse_cron(expr).is_err(), "{expr}");
    }
}
#[test]
fn star_step_restriction_is_textual_and_unrestricted_days_still_intersect() {
    let s = cron("0 9 */2 * MON");
    assert!(!s.dom_restricted);
    assert!(s.dow_restricted);
    assert_eq!(
        fires(
            "0 9 */2 * MON",
            "UTC",
            "2026-11-01T00:00:00Z",
            "2026-11-18T00:00:00Z"
        ),
        ["2026-11-09T09:00:00Z"]
    );
    assert!(!cron("0 9 */2,4 * *").dom_restricted);
}
#[test]
fn intervals_are_open_closed_and_offsets_use_protocol_conversion() {
    assert_eq!(
        fires(
            "0 9 * * *",
            "+05:30",
            "2026-11-17T03:30:00Z",
            "2026-11-18T03:30:00Z"
        ),
        ["2026-11-18T03:30:00Z"]
    );
    assert!(fires("* * * * *", "UTC", "2026-11-18T00:00:00Z", "2026-11-17T00:00:00Z").is_empty());
    assert!(fires("* * * * *", "UTC", "2026-11-17T00:00:00Z", "2026-11-17T00:00:00Z").is_empty());
}
#[test]
fn gap_shift_deduplicates_instants_and_includes_previous_day() {
    assert_eq!(
        fires(
            "30 2,3 * * *",
            "Europe/Paris",
            "2026-03-29T00:00:00Z",
            "2026-03-29T03:00:00Z"
        ),
        ["2026-03-29T01:30:00Z"]
    );
    assert_eq!(
        fires(
            "0 12 * * *",
            "Pacific/Apia",
            "2011-12-30T10:00:00Z",
            "2011-12-31T09:00:00Z"
        ),
        ["2011-12-30T22:00:00Z"]
    );
}
#[test]
fn cron_uses_js_whitespace_and_preserves_source() {
    let source = "\u{feff}0\u{a0}9 * * mon\u{2029}";
    let s = cron(source);
    assert_eq!(s.source, source);
    assert_eq!(s.days_of_week, BTreeSet::from([1]));
    assert!(parse_cron("0\u{0085}9 * * *").is_err());
}
#[test]
fn unsupported_instant_returns_error_instead_of_panicking() {
    assert!(
        next_fire_time(
            &cron("0 0 * * *"),
            &tz("UTC"),
            EpochMs::new(9_007_199_254_740_991).unwrap()
        )
        .is_err()
    );
}
#[test]
fn large_year_scheduling_matches_archived_temporal_vectors() {
    let vectors: serde_json::Value =
        serde_json::from_str(include_str!("../tests/fixtures/cron-large-year-reference.json")).unwrap();
    for v in vectors["cases"].as_array().unwrap() {
        let c = cron(v["cron"].as_str().unwrap());
        let zone = tz(v["zone"].as_str().unwrap());
        let after = EpochMs::new(v["afterMilliseconds"].as_i64().unwrap()).unwrap();
        let until = EpochMs::new(v["untilMilliseconds"].as_i64().unwrap()).unwrap();
        let want: Vec<i64> = v["fireMilliseconds"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_i64().unwrap())
            .collect();
        assert_eq!(
            fire_times_between(&c, &zone, after, until)
                .unwrap()
                .into_iter()
                .map(EpochMs::get)
                .collect::<Vec<_>>(),
            want,
            "{v}"
        );
        assert_eq!(
            next_fire_time(&c, &zone, after).unwrap().map(EpochMs::get),
            want.first().copied(),
            "{v}"
        );
    }
}
#[test]
fn temporal_upper_limit_preserves_archived_errors_and_empty_intervals() {
    let vectors: serde_json::Value = serde_json::from_str(include_str!(
        "../tests/fixtures/cron-temporal-limit-reference.json"
    ))
    .unwrap();
    for v in vectors["cases"].as_array().unwrap() {
        let c = cron(v["cron"].as_str().unwrap());
        let zone = tz(v["zone"].as_str().unwrap());
        let after = EpochMs::new(v["after"].as_i64().unwrap()).unwrap();
        let result = if v["method"] == "nextFireTime" {
            next_fire_time(&c, &zone, after).map(|t| t.into_iter().collect::<Vec<_>>())
        } else {
            fire_times_between(
                &c,
                &zone,
                after,
                EpochMs::new(v["until"].as_i64().unwrap()).unwrap(),
            )
        };
        assert_eq!(result.is_ok(), v["ok"].as_bool().unwrap(), "{v}: {result:?}");
        if v["ok"] == true {
            assert!(result.unwrap().is_empty());
        }
    }
}
