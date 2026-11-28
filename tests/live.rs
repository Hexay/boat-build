//! Live checks against real boat; they rent two small boxes for under a minute and delete them.
//! `cargo test --test live -- --ignored` (needs a boat login; `BOAT_BIN` picks the CLI).

use boat_build::boat::cli::CliBoat;
use boat_build::boat::{Boat, BoxSpec};

#[test]
#[ignore]
fn a_fork_of_a_stopped_box_holds_its_last_write() {
    let boat = CliBoat::new(None).unwrap();
    let spec = BoxSpec { name: "boat-build-live-test".into(), box_type: "small".into(), ttl_secs: 900, from: None };
    let id = boat.create(&spec).unwrap();
    let mut boxes = vec![id.clone()];
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let sh = |b: &str, cmd: &str| {
            let mut out = String::new();
            assert_eq!(boat.exec(b, cmd, &mut |_, d| out.push_str(d)).unwrap(), 0);
            out
        };
        sh(&id, "echo before-stop | sudo tee /srv/live-test >/dev/null");
        boat.stop(&id).unwrap();
        let fork = boat.fork(&id, &spec).unwrap();
        boxes.push(fork.clone());
        assert_eq!(sh(&fork, "cat /srv/live-test").trim(), "before-stop");
    }));
    for b in boxes {
        boat.delete(&b).unwrap();
    }
    result.unwrap();
}
