//! Live checks against real boat; they rent a small box for under a minute and delete it.
//! `cargo test --test live -- --ignored` (needs a boat login; `BOAT_BIN` picks the CLI).

use boat_build::boat::cli::CliBoat;
use boat_build::boat::{Boat, BoxSpec};

#[test]
#[ignore]
fn stop_waits_for_completion_and_resume_is_warm() {
    let boat = CliBoat::new(None).unwrap();
    let spec = BoxSpec { name: "boat-build-live-test".into(), box_type: "small".into(), ttl_secs: 900, from: None };
    let id = boat.create(&spec).unwrap();
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let boot = |b: &CliBoat| {
            let mut out = String::new();
            assert_eq!(b.exec(&id, "uptime -s", &mut |_, d| out.push_str(d)).unwrap(), 0);
            out
        };
        let before = boot(&boat);
        boat.stop(&id).unwrap();
        boat.resume(&id).unwrap();
        assert_eq!(boot(&boat), before, "a resume right after a stop keeps the machine");
    }));
    boat.delete(&id).unwrap();
    result.unwrap();
}
