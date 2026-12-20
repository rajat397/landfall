//! Hash-chained audit log.
//!
//! Every entry commits to the previous one, so editing or reordering a line is
//! detected by [`verify`]. It is append-only JSONL; the writer is any
//! [`Write`], so the same code writes to a file or a test buffer.
//!
//! Limit: a *truncated* tail still verifies - the chain proves what is there,
//! not that nothing was removed from the end. Anchor the last hash elsewhere
//! if that matters.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::io::{BufRead, Write};

const GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub seq: u64,
    pub ts_ms: u64,
    pub tool: String,
    pub detail: String,
    pub verdict: String,
    pub prev: String,
    pub hash: String,
}

pub struct AuditLog<W: Write> {
    writer: W,
    seq: u64,
    prev: String,
}

impl<W: Write> AuditLog<W> {
    pub fn new(writer: W) -> Self {
        Self { writer, seq: 0, prev: GENESIS.to_string() }
    }

    /// Append one entry. `detail` must already be safe to store (redact text).
    pub fn record(
        &mut self,
        ts_ms: u64,
        tool: &str,
        detail: &str,
        verdict: &str,
    ) -> std::io::Result<()> {
        let entry = Entry {
            seq: self.seq,
            ts_ms,
            tool: tool.to_string(),
            detail: detail.to_string(),
            verdict: verdict.to_string(),
            prev: self.prev.clone(),
            hash: String::new(),
        };
        let hash = hash_entry(&entry);
        let entry = Entry { hash, ..entry };
        writeln!(self.writer, "{}", serde_json::to_string(&entry).expect("entry serializes"))?;
        self.seq += 1;
        self.prev = entry.hash;
        Ok(())
    }

    /// The hash of the last entry, for anchoring outside the log.
    pub fn head(&self) -> &str {
        &self.prev
    }
}

/// Check a whole log: sequence numbers, chain, and each entry's own hash.
pub fn verify(reader: impl BufRead) -> Result<usize, String> {
    let mut prev = GENESIS.to_string();
    let mut count = 0u64;
    for (index, line) in reader.lines().enumerate() {
        let line = line.map_err(|e| e.to_string())?;
        if line.trim().is_empty() {
            continue;
        }
        let entry: Entry =
            serde_json::from_str(&line).map_err(|e| format!("line {}: {e}", index + 1))?;
        if entry.seq != count {
            return Err(format!("line {}: seq {} (expected {})", index + 1, entry.seq, count));
        }
        if entry.prev != prev {
            return Err(format!("line {}: chain broken", index + 1));
        }
        if hash_entry(&entry) != entry.hash {
            return Err(format!("line {}: hash mismatch (tampered)", index + 1));
        }
        prev = entry.hash;
        count += 1;
    }
    Ok(count as usize)
}

/// Typed text must never be stored raw by default.
pub fn redact_text(text: &str) -> String {
    format!("<redacted, {} chars>", text.chars().count())
}

fn hash_entry(entry: &Entry) -> String {
    let mut hasher = Sha256::new();
    hasher.update(entry.seq.to_le_bytes());
    hasher.update(entry.ts_ms.to_le_bytes());
    for field in [&entry.tool, &entry.detail, &entry.verdict, &entry.prev] {
        hasher.update(field.as_bytes());
        hasher.update([0u8]); // unambiguous field separation
    }
    hex(&hasher.finalize())
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn log_of(entries: &[(&str, &str, &str)]) -> String {
        let mut buffer: Vec<u8> = Vec::new();
        {
            let mut log = AuditLog::new(&mut buffer);
            for (index, (tool, detail, verdict)) in entries.iter().enumerate() {
                log.record(index as u64, tool, detail, verdict).unwrap();
            }
        }
        String::from_utf8(buffer).unwrap()
    }

    #[test]
    fn a_clean_log_verifies() {
        let text = log_of(&[("act", "click", "injected"), ("observe", "frame", "ok")]);
        assert_eq!(verify(text.as_bytes()).unwrap(), 2);
    }

    #[test]
    fn tampering_is_detected() {
        let text = log_of(&[("act", "click", "injected"), ("observe", "frame", "ok")]);
        let tampered = text.replacen("\"detail\":\"click\"", "\"detail\":\"type\"", 1);
        assert!(verify(tampered.as_bytes()).is_err());
    }

    #[test]
    fn reordering_is_detected() {
        let first = log_of(&[("a", "1", "x")]);
        let second = log_of(&[("b", "2", "y")]);
        let swapped = format!("{second}{first}");
        assert!(verify(swapped.as_bytes()).is_err());
    }

    #[test]
    fn truncation_still_verifies_known_limit() {
        let text = log_of(&[("a", "1", "x"), ("b", "2", "y")]);
        let first_line = text.lines().next().unwrap().to_string() + "\n";
        assert_eq!(verify(first_line.as_bytes()).unwrap(), 1);
    }

    #[test]
    fn typed_text_is_redacted() {
        let redacted = redact_text("hunter2");
        assert!(!redacted.contains("hunter2"));
        assert!(redacted.contains("7 chars"));
    }

    #[test]
    fn head_tracks_the_last_hash() {
        let mut buffer: Vec<u8> = Vec::new();
        let mut log = AuditLog::new(&mut buffer);
        let genesis = log.head().to_string();
        log.record(0, "a", "b", "c").unwrap();
        assert_ne!(log.head(), genesis);
    }
}
