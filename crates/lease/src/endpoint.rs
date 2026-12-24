//! Which adb server to use, found the way adb finds it.

use adbuddy_core::host::Host;

use crate::error::Refusal;
use crate::{Code, Result};

/// The port of the local adb server. An emulator cannot register with any other kind.
pub fn resolve(host: &Host) -> Result<u16> {
    let var = |name: &str| {
        let value = host.vars.get(name)?.to_string_lossy().into_owned();
        (!value.is_empty()).then_some(value)
    };
    if let Some(socket) = var("ADB_SERVER_SOCKET") {
        let source = "ADB_SERVER_SOCKET";
        let refused = || {
            Refusal::new(
                Code::LeaseRemoteEndpoint,
                format!("Leases need a local TCP adb server, not {source}={socket}."),
            )
            .with("source", source)
        };
        let address = socket.strip_prefix("tcp:").ok_or_else(refused)?;
        let (name, port) = address.rsplit_once(':').unwrap_or(("localhost", address));
        // Only an address in brackets may have colons.
        if name.is_empty()
            || (name.contains(':') && !(name.starts_with('[') && name.ends_with(']')))
        {
            return Err(refused().into());
        }
        return local(name, port, source);
    }
    let address = var("ANDROID_ADB_SERVER_ADDRESS");
    let source = if address.is_some() {
        "ANDROID_ADB_SERVER_ADDRESS"
    } else {
        "ANDROID_ADB_SERVER_PORT"
    };
    local(
        address.as_deref().unwrap_or("localhost"),
        var("ANDROID_ADB_SERVER_PORT").as_deref().unwrap_or("5037"),
        source,
    )
}

/// How records name the adb server on `port`.
pub fn key(port: u16) -> String {
    format!("tcp:127.0.0.1:{port}")
}

fn local(name: &str, port: &str, source: &str) -> Result<u16> {
    let refused =
        |message: String| Refusal::new(Code::LeaseRemoteEndpoint, message).with("source", source);
    if !["localhost", "127.0.0.1", "::1", "[::1]"].contains(&name.to_lowercase().as_str()) {
        return Err(refused(format!(
            "Leases need a local adb server, but {source} names {name}."
        ))
        .with("host", name)
        .into());
    }
    port.parse()
        .ok()
        .filter(|number| *number > 0 && port.bytes().all(|byte| byte.is_ascii_digit()))
        .ok_or_else(|| refused(format!("{port} is not an adb server port.")).into())
}
