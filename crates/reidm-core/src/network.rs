//! Whether the connection is metered (a phone's hotspot, a capped mobile plan), as the system
//! knows it: NetworkManager on Linux, the connection cost on Windows. macOS doesn't say, so there
//! it is never metered as far as reIDM can tell.

use std::process::Command;
use std::time::Duration;

/// Run `cmd`, giving up after a few seconds; its standard output.
fn output(mut cmd: Command) -> Option<String> {
    cmd.stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd.stdout(std::process::Stdio::piped()).spawn().ok()?;
    let start = std::time::Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() < Duration::from_secs(8) => std::thread::sleep(Duration::from_millis(50)),
            _ => {
                let _ = child.kill();
                return None;
            }
        }
    }
    let mut s = String::new();
    std::io::Read::read_to_string(&mut child.stdout.take()?, &mut s).ok()?;
    Some(s)
}

/// NetworkManager's `Metered` property: `u 1` (yes) and `u 3` (guessed yes) are metered, `u 2`
/// and `u 4` not, `u 0` unknown.
pub fn parse_networkmanager(s: &str) -> Option<bool> {
    match s.trim().strip_prefix('u')?.trim() {
        "1" | "3" => Some(true),
        "2" | "4" => Some(false),
        _ => None,
    }
}

/// Windows' `NetworkCostType`: `Unrestricted` is not metered, `Fixed` and `Variable` are.
pub fn parse_windows(s: &str) -> Option<bool> {
    match s.trim() {
        "Unrestricted" => Some(false),
        "Fixed" | "Variable" => Some(true),
        _ => None,
    }
}

/// Whether the connection is metered; `None` when the system can't say.
pub fn metered() -> Option<bool> {
    if cfg!(target_os = "linux") {
        let mut c = Command::new("busctl");
        c.args(["--system", "get-property", "org.freedesktop.NetworkManager", "/org/freedesktop/NetworkManager", "org.freedesktop.NetworkManager", "Metered"]);
        return output(c).and_then(|s| parse_networkmanager(&s));
    }
    if cfg!(windows) {
        let mut c = Command::new("powershell");
        c.args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "[Windows.Networking.Connectivity.NetworkInformation,Windows.Networking.Connectivity,ContentType=WindowsRuntime] | Out-Null; $p = [Windows.Networking.Connectivity.NetworkInformation]::GetInternetConnectionProfile(); if ($p) { $p.GetConnectionCost().NetworkCostType }",
        ]);
        return output(c).and_then(|s| parse_windows(&s));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_systems_answers_are_read() {
        assert_eq!(parse_networkmanager("u 1\n"), Some(true));
        assert_eq!(parse_networkmanager("u 3"), Some(true));
        assert_eq!(parse_networkmanager("u 4"), Some(false));
        assert_eq!(parse_networkmanager("u 0"), None);
        assert_eq!(parse_networkmanager("Failed to get property"), None);
        assert_eq!(parse_windows("Unrestricted\r\n"), Some(false));
        assert_eq!(parse_windows("Variable"), Some(true));
        assert_eq!(parse_windows(""), None);
    }
}
