//! Emulator versions known to keep every process they start in one group.
//!
//! When a launch of one of these has ended and its group is empty, nothing of it is left,
//! even if it was never seen running. Of any other launch that cannot be known. The list
//! is the one version 0.4 of `@androperator/emulator` has.

use std::sync::LazyLock;

use serde_json::Value;

use crate::records::Launch;
use crate::world::World;

static LIST: LazyLock<Value> = LazyLock::new(|| {
    serde_json::from_str(include_str!("containment-allowlist.json")).expect("the list is valid")
});

/// Whether the launch is of a listed version and options, from files that have not changed.
pub(crate) fn covers(launch: &Launch, world: &dyn World) -> bool {
    let listed = LIST["entries"].as_array().is_some_and(|entries| {
        entries.iter().any(|entry| {
            entry["arch"] == "arm64"
                && entry["launcherSha256"] == *launch.launcher.sha256
                && entry["qemuSha256"] == *launch.qemu.sha256
                && entry["launchOptions"] == Value::from(launch.options.clone())
        })
    });
    listed
        && [&launch.launcher, &launch.qemu].into_iter().all(|binary| {
            world
                .sha256(&binary.path)
                .is_ok_and(|hash| hash == binary.sha256)
        })
}
