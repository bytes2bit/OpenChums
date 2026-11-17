use super::*;
use crate::domain_test_helpers::*;
use serde_json::json;
fn req() -> GrantRequest {
    GrantRequest {
        chum_id: ChumId::new("chum_000001").unwrap(),
        tool: ToolName::new("mail.send").unwrap(),
        effect: EffectClass::ExternalIrreversible,
        account: Some(AccountRef::new("acct:mail:work").unwrap()),
        destination: Some("Boss@Example.Test".into()),
        filename: None,
        params: None,
        tainted: false,
        now: at(0),
        used_today: 0,
    }
}
#[test]
fn exact_email_destination_ignores_case() {
    assert_eq!(match_grant(&grant(), &req()), Ok(()));
}
macro_rules! refusal {
    ($name:ident,$why:ident,$mutate:expr) => {
        #[test]
        fn $name() {
            let mut g = grant();
            let mut r = req();
            ($mutate)(&mut g, &mut r);
            assert_eq!(match_grant(&g, &r), Err(GrantRefusal::$why));
        }
    };
}
refusal!(refuses_revoked, Revoked, |g: &mut Grant, _: &mut GrantRequest| {
    g.revoked_at = Some(at(0))
});
refusal!(refuses_expired, Expired, |g: &mut Grant, _: &mut GrantRequest| {
    g.expires_at = at(0)
});
refusal!(
    refuses_other_chum,
    OtherChum,
    |_: &mut Grant, r: &mut GrantRequest| r.chum_id = ChumId::new("chum_000002").unwrap()
);
refusal!(
    refuses_other_tool,
    OtherTool,
    |_: &mut Grant, r: &mut GrantRequest| r.tool = ToolName::new("mail.draft").unwrap()
);
refusal!(
    refuses_effect_above_ceiling,
    EffectAboveCeiling,
    |g: &mut Grant, _: &mut GrantRequest| g.effect_ceiling = EffectClass::ExternalReversible
);
refusal!(
    refuses_absent_granted_destinations,
    DestinationRequired,
    |g: &mut Grant, _: &mut GrantRequest| g.constraints.destinations = None
);
refusal!(
    refuses_missing_requested_destination,
    DestinationRequired,
    |_: &mut Grant, r: &mut GrantRequest| r.destination = None
);
refusal!(
    refuses_ungranted_destination,
    DestinationNotGranted,
    |_: &mut Grant, r: &mut GrantRequest| r.destination = Some("everyone@example.test".into())
);
refusal!(
    refuses_one_ungranted_recipient,
    DestinationNotGranted,
    |_: &mut Grant, r: &mut GrantRequest| r.destination =
        Some("boss@example.test,everyone@example.test".into())
);
refusal!(
    refuses_account_mismatch,
    AccountMismatch,
    |_: &mut Grant, r: &mut GrantRequest| r.account = Some(AccountRef::new("acct:mail:personal").unwrap())
);
refusal!(
    refuses_filename_mismatch,
    FilenameMismatch,
    |g: &mut Grant, r: &mut GrantRequest| {
        g.constraints.filename_pattern = Some(NonEmpty::new("report-*.xlsx").unwrap());
        r.filename = Some("secrets.txt".into());
    }
);
refusal!(
    refuses_param_mismatch,
    ParamMismatch,
    |g: &mut Grant, r: &mut GrantRequest| {
        g.constraints.params = Some(decode(json!({"priority":"normal"})));
        r.params = Some(decode(json!({"priority":"high"})));
    }
);
refusal!(
    refuses_daily_limit,
    DailyLimitReached,
    |_: &mut Grant, r: &mut GrantRequest| r.used_today = 2
);
refusal!(
    refuses_tainted_session,
    TaintedSession,
    |_: &mut Grant, r: &mut GrantRequest| r.tainted = true
);
#[test]
fn taint_opt_in_and_reversible_no_destination() {
    let mut g = grant();
    let mut r = req();
    g.allow_tainted = true;
    r.tainted = true;
    assert!(match_grant(&g, &r).is_ok());
    g.tool = ToolName::new("mail.draft").unwrap();
    g.effect_ceiling = EffectClass::ExternalReversible;
    g.constraints = decode(json!({}));
    r.tool = g.tool.clone();
    r.effect = EffectClass::ExternalReversible;
    r.destination = None;
    assert!(match_grant(&g, &r).is_ok());
}
#[test]
fn filename_and_equal_params_match() {
    let mut g = grant();
    g.constraints.filename_pattern = Some(NonEmpty::new("report-*.xlsx").unwrap());
    g.constraints.params = Some(decode(json!({"priority":"normal"})));
    let mut r = req();
    r.filename = Some("report-2026-11-17.xlsx".into());
    r.params = Some(decode(json!({"priority":"normal"})));
    assert!(match_grant(&g, &r).is_ok());
}
#[test]
fn oldest_matching_grant_retains_refusal_reasons() {
    let mut older = grant();
    older.id = GrantId::new("grant_000002").unwrap();
    older.expires_at = at(0);
    let mut newer = grant();
    newer.id = GrantId::new("grant_000003").unwrap();
    newer.created_at = at(1);
    let s = find_matching_grant(&[newer, older.clone()], &req(), |_| 0);
    assert_eq!(s.grant.unwrap().id.as_str(), "grant_000003");
    assert_eq!(s.refusals, vec![(older.id, GrantRefusal::Expired)]);
}
#[test]
fn daily_limits_reset_at_local_midnight() {
    let now = at("2026-11-17T22:30:00Z"
        .parse::<jiff::Timestamp>()
        .unwrap()
        .as_millisecond());
    let iso = |t: i64| jiff::Timestamp::from_millisecond(t).unwrap().to_string();
    assert_eq!(
        iso(local_day_start(now, "Europe/Paris").unwrap()),
        "2026-11-16T23:00:00Z"
    );
    assert_eq!(iso(local_day_start(now, "UTC").unwrap()), "2026-11-17T00:00:00Z");
    assert_eq!(iso(local_day_start(now, "+01").unwrap()), "2026-11-16T23:00:00Z");
}
#[test]
fn local_midnight_preserves_temporal_far_future_and_dst() {
    let now = at(7_000_000_000_000_000);
    let day = local_day_start(now, "UTC").unwrap();
    assert_eq!(day, 6_999_999_955_200_000);
    let now = at("2026-03-29T22:30:00Z"
        .parse::<jiff::Timestamp>()
        .unwrap()
        .as_millisecond());
    let day = local_day_start(now, "Europe/Paris").unwrap();
    assert_eq!(
        day,
        "2026-03-29T22:00:00Z"
            .parse::<jiff::Timestamp>()
            .unwrap()
            .as_millisecond()
    );
    assert!(local_day_start(at(8_640_000_000_000_001), "UTC").is_err());
}
#[test]
fn local_midnight_before_epoch_is_a_signed_sql_bound() {
    assert_eq!(
        serde_json::to_value(local_day_start(at(0), "+01:00").unwrap()).unwrap(),
        json!(-3_600_000)
    );
    assert_eq!(
        serde_json::to_value(local_day_start(at(0), "UTC").unwrap()).unwrap(),
        json!(0)
    );
    assert_eq!(
        serde_json::to_value(local_day_start(at(0), "-01:00").unwrap()).unwrap(),
        json!(-82_800_000)
    );
}
