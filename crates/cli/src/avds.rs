//! Runs `adbuddy avds`. Asks neither adb nor an emulator, so it answers at once.

use adbuddy_core::avds::{self, Avd};
use adbuddy_core::host::Host;
use adbuddy_core::{Error, Result};
use serde_json::{Value, json};

use crate::lease;

pub fn run(storage: bool) -> Result<Value> {
    let host = Host::from_process();
    let list = avds::list(&host)?;
    // Not knowing who has them is no reason to hide them.
    let (marks, problem) = match marks(&host, &list.avds) {
        Ok(marks) => (marks, None),
        Err(error) => (vec![Value::Null; list.avds.len()], Some(error)),
    };
    let entries = list.avds.iter().zip(marks).map(|(avd, mark)| {
        let mut entry = json!(avd);
        entry["lease"] = mark;
        if storage {
            let known = avd.problem.is_none();
            entry["diskBytes"] = json!(known.then(|| avds::disk_bytes(&avd.path)).flatten());
        }
        entry
    });
    let mut data = json!({ "avdHome": list.avd_home, "avds": entries.collect::<Vec<_>>() });
    if let Some(Error { code, message, .. }) = problem {
        data["leaseError"] = json!({ "code": code, "message": message });
    }
    Ok(data)
}

/// What the lease records say about each of them, where there are leases.
fn marks(host: &Host, avds: &[Avd]) -> Result<Vec<Value>> {
    #[cfg(target_os = "macos")]
    if lease::is_supported() {
        let marks = lease::marks(host, avds)?;
        return Ok(marks.into_iter().map(|mark| json!(mark)).collect());
    }
    let _ = (host, lease::is_supported());
    Ok(vec![Value::Null; avds.len()])
}
