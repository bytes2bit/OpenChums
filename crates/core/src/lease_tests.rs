use super::*;
use crate::domain_test_helpers::*;
fn task_id(n: usize) -> TaskId {
    TaskId::new(format!("task_{n:06}")).unwrap()
}
fn acquire(table: &LeaseTable, names: &[&str], holder: usize, now: i64, ttl: i64) -> AcquireResult {
    acquire_leases(
        table,
        &AcquireRequest {
            names: names.iter().map(|n| LeaseName::new(*n).unwrap()).collect(),
            holder: task_id(holder),
            now: at(now),
            ttl_ms: Some(DurationMs::new(ttl).unwrap()),
            lease_ids: names
                .iter()
                .enumerate()
                .map(|(i, _)| LeaseId::new(format!("lease_{:06}", holder * 10 + i)).unwrap())
                .collect(),
        },
    )
    .unwrap()
}
fn acquired(r: AcquireResult) -> (LeaseTable, Vec<Lease>) {
    if let AcquireResult::Acquired { table, leases } = r {
        (table, leases)
    } else {
        panic!("setup conflict")
    }
}
#[test]
fn inv_09_contender_gets_holder_and_plain_reason() {
    let (t, _) = acquired(acquire(&empty_lease_table(), &["sap:main"], 1, 0, 60000));
    let AcquireResult::Conflicts(c) = acquire(&t, &["sap:main"], 2, 1000, 60000) else {
        panic!("shared lease")
    };
    assert_eq!(
        c,
        vec![LeaseConflict {
            name: LeaseName::new("sap:main").unwrap(),
            holder_task_id: task_id(1)
        }]
    );
    assert_eq!(
        lease_held_block(&c[0], Some("the monthly export"))
            .message
            .as_str(),
        "Waiting for the SAP window; the monthly export is using it."
    );
}
#[test]
fn inv_09_acquisition_is_all_or_nothing() {
    let (t, _) = acquired(acquire(&empty_lease_table(), &["sap:main"], 1, 0, 60000));
    assert!(matches!(
        acquire(&t, &["device:laptop/desktop", "sap:main"], 2, 1000, 60000),
        AcquireResult::Conflicts(_)
    ));
    assert!(!t.contains_key(&LeaseName::new("device:laptop/desktop").unwrap()));
}
#[test]
fn heartbeat_expiry_and_takeover_boundaries() {
    let (t, _) = acquired(acquire(&empty_lease_table(), &["sap:main"], 1, 0, 10000));
    let n = heartbeat_leases(&t, &task_id(1), at(8000), Some(DurationMs::new(10000).unwrap())).unwrap();
    assert_eq!(n.values().next().unwrap().expires_at, at(18000));
    let e = heartbeat_leases(&t, &task_id(1), at(11000), None).unwrap_err();
    assert_eq!(e.code(), ErrorCode::FailedPrecondition);
    assert_eq!(e.details().unwrap()["lost"], serde_json::json!(["sap:main"]));
    let (swept, expired) = expire_leases(&t, at(10000));
    assert_eq!(expired[0].holder_task_id, task_id(1));
    assert!(matches!(
        acquire(&swept, &["sap:main"], 2, 10000, 60000),
        AcquireResult::Acquired { .. }
    ));
    assert!(matches!(
        acquire(&t, &["sap:main"], 2, 10000, 60000),
        AcquireResult::Acquired { .. }
    ));
}
#[test]
fn reacquisition_keeps_id_and_release_is_idempotent() {
    let (t, l) = acquired(acquire(&empty_lease_table(), &["sap:main"], 1, 0, 60000));
    let (_, again) = acquired(acquire(&t, &["sap:main"], 1, 5000, 60000));
    assert_eq!(again[0].lease_id, l[0].lease_id);
    assert_eq!(again[0].acquired_at, at(0));
    let released = release_leases(&t, &task_id(1), None);
    assert!(released.is_empty());
    assert!(release_leases(&released, &task_id(1), None).is_empty());
}
#[test]
fn inv_09_interleaved_24_contenders_never_hold_partial_sets() {
    let names = [
        "sap:main",
        "device:laptop/desktop",
        "report:daily",
        "file:/out/q.xlsx",
    ];
    let mut seed = 42u64;
    let mut random = |k: u64| {
        seed = ((seed as f64 * 1103515245.0 + 12345.0) % 2147483648.0) as u64;
        seed % k
    };
    let wanted: Vec<Vec<&str>> = (1..=24)
        .map(|id| {
            let mut w: Vec<_> = names.iter().copied().filter(|_| random(2) == 0).collect();
            if w.is_empty() {
                w.push(names[id % names.len()]);
            }
            w
        })
        .collect();
    let mut table = empty_lease_table();
    let mut remaining = vec![None; 24];
    let mut done = vec![];
    let mut clock = 0;
    while done.len() < 24 {
        for id in 1..=24 {
            if done.contains(&id) {
                continue;
            }
            if remaining[id - 1].is_none() {
                if let AcquireResult::Acquired { table: t, .. } =
                    acquire(&table, &wanted[id - 1], id, clock, 1000000)
                {
                    table = t;
                    remaining[id - 1] = Some(1 + random(3));
                } else {
                    assert!(!table.values().any(|l| l.holder_task_id == task_id(id)));
                    continue;
                }
            }
            for n in &wanted[id - 1] {
                assert_eq!(table[&LeaseName::new(*n).unwrap()].holder_task_id, task_id(id));
            }
            clock += 1;
            let count = remaining[id - 1].as_mut().unwrap();
            *count -= 1;
            if *count == 0 {
                table = release_leases(&table, &task_id(id), None);
                done.push(id);
            }
        }
    }
    done.sort();
    assert_eq!(done, (1..=24).collect::<Vec<_>>());
    assert!(table.is_empty());
}
#[test]
fn descriptions_subset_release_and_duplicate_names() {
    for (n, text) in [
        ("file:/out/a", "the file /out/a"),
        ("report:daily", "the report daily"),
        ("device:x/desktop", "the desktop on x"),
        ("device:x", "the device x"),
        ("other:x", "other:x"),
    ] {
        assert_eq!(describe_lease(&LeaseName::new(n).unwrap()), text);
    }
    let (t, l) = acquired(acquire(
        &empty_lease_table(),
        &["sap:main", "sap:main", "report:x"],
        1,
        0,
        60000,
    ));
    assert_eq!(l[0].lease_id, l[1].lease_id);
    assert_eq!(t.len(), 2);
    let n = release_leases(&t, &task_id(1), Some(&[LeaseName::new("sap:main").unwrap()]));
    assert_eq!(n.len(), 1);
    assert_eq!(release_leases(&n, &task_id(2), None), n);
}
#[test]
fn expiry_and_heartbeat_lost_lists_preserve_insertion_order() {
    let (t, _) = acquired(acquire(&empty_lease_table(), &["sap:z", "file:/a"], 1, 0, 10));
    let (t, _) = acquired(acquire(&t, &["sap:z"], 1, 1, 9));
    let names: Vec<_> = expire_leases(&t, at(10))
        .1
        .iter()
        .map(|l| l.name.as_str())
        .collect::<Vec<_>>()
        .into_iter()
        .map(str::to_owned)
        .collect();
    assert_eq!(names, vec!["sap:z", "file:/a"]);
    let e = heartbeat_leases(&t, &task_id(1), at(10), None).unwrap_err();
    assert_eq!(
        e.details().unwrap()["lost"],
        serde_json::json!(["sap:z", "file:/a"])
    );
}
