//! Exercise the actual pending-run transaction at the two instants the
//! foreground owner can observe. Only the clock is controlled.
use super::delivery::{Admission, Delivery, Refused};
use super::{RunScope, Status};
use crate::{
    document,
    trigger::{clock::Clock, schedule::Schedule},
};
use anyhow::Result;
use std::{fs, path::Path, process::Command, sync::atomic::AtomicBool};

const FRIDAY: i64 = 29_979_795; // 2027-01-01 07:15 UTC
const MONDAY: i64 = FRIDAY + 3 * 1440;
const PROBE: &str = "WEAVE_SCHEDULE_FIXTURE";

#[test]
fn only_current_scheduled_minutes_commit() -> Result<()> {
    // Run the real journal in a fresh working directory without mutating
    // process-wide state under concurrent library tests.
    if std::env::var_os(PROBE).is_none() {
        let root = tempfile::tempdir()?;
        let child = Command::new(std::env::current_exe()?)
            .args([
                "--exact",
                "recovery::delivery_schedule::only_current_scheduled_minutes_commit",
            ])
            .env_clear()
            .env(PROBE, "1")
            .env("WEAVE_STATE_DIR", root.path().join("state"))
            .current_dir(root.path())
            .output()?;
        assert!(child.status.success(), "{child:?}");
        assert_eq!(fs::read_to_string(root.path().join("verified"))?, "1");
        return Ok(());
    }

    let file = Path::new("weekday.json");
    let bytes = include_bytes!("../../examples/triggers.json");
    fs::write(file, bytes)?;
    let graph = document::parse(bytes)?;
    let scope = RunScope::new(file)?;
    let stop = AtomicBool::new(false);
    let admit = |slot, observed| {
        scope.admit_at(
            &graph,
            "weekday",
            Delivery::schedule(slot),
            &stop,
            || Ok(()),
            || observed,
        )
    };

    // A delayed writer cannot backfill a missed slot, including after a
    // backward correction. Both refusals must roll back the receipt too.
    for late in [FRIDAY + 1, FRIDAY - 1] {
        assert!(matches!(
            admit(FRIDAY, late)?,
            Admission::Refused(Refused::Missed)
        ));
    }
    assert!(admit(FRIDAY + 1, FRIDAY + 1).is_err());
    assert!(scope.list(0, 4)?.is_empty());
    let mut clock = Clock::new(Schedule::parse("15 7 * * 1-5")?, FRIDAY - 1);
    let slot = clock.observe(FRIDAY).offer.unwrap();
    let Admission::Pending(pending) = admit(slot, FRIDAY)? else {
        panic!("lost the current slot")
    };
    let id = pending.id().to_owned();
    assert!(
        matches!(admit(slot, FRIDAY)?, Admission::Refused(Refused::Existing(old)) if old == id)
    );
    let next = clock.observe(MONDAY).offer.unwrap();
    assert!(matches!(
        admit(next, MONDAY)?,
        Admission::Refused(Refused::Busy)
    ));
    let saved = pending.execute(1, &stop)?;
    assert_eq!(saved.info.status, Status::Succeeded);
    assert_eq!(
        saved.info.trigger.as_ref().unwrap().unix_minute,
        Some(FRIDAY)
    );
    let value = saved.report.nodes["received"].state.output().unwrap();
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(value)?,
        serde_json::json!({
            "kind":"schedule", "trigger":"weekday", "scheduled_at":"2027-01-01 07:15 UTC",
            "unix_minute":FRIDAY
        })
    );
    assert!(saved.matches_workflow(&graph));
    assert_eq!(fs::read(file)?, bytes);
    assert_eq!(clock.observe(FRIDAY).offer, None);
    assert_eq!(clock.observe(MONDAY).offer, None); // busy is consumed
    assert_eq!(scope.list(0, 4)?.len(), 1);
    super::forget(&id, Some(saved.info.revision))?;
    assert!(
        matches!(admit(slot, FRIDAY)?, Admission::Refused(Refused::Existing(old)) if old == id)
    );
    assert!(scope.list(0, 4)?.is_empty());
    fs::write("verified", "1")?;
    Ok(())
}
