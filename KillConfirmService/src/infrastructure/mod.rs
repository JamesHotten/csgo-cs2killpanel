pub mod auth;
pub mod logging;
pub mod playback;
pub mod ports;
pub mod process;
pub mod runtime;
pub mod signal;
pub mod steam;
pub mod watchers;
pub mod cs2_local_bridge;
pub mod legacy_bridge;

// Log writes can split a UTF-8 player name across polls. Decode complete lines only.
fn append_log_lines(pending: &mut Vec<u8>, bytes: &[u8]) -> Vec<String> {
    let previous_len = pending.len();
    pending.extend_from_slice(bytes);
    let mut start = 0;
    let mut lines = Vec::new();
    for (index, &byte) in bytes.iter().enumerate() {
        if byte == b'\n' {
            let end = previous_len + index;
            let line = &pending[start..end];
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            lines.push(String::from_utf8_lossy(line).into_owned());
            start = end + 1;
        }
    }
    pending.drain(..start);
    lines
}
