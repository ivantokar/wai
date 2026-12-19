//! Versioned, domain-separated identity keys (docs/contract/m0.3-minimal-contract.md §1).
use sha2::{Digest, Sha256};

/// One typed component of an identity tuple.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Part<'a> {
    Null,
    Bytes(&'a [u8]),
    Int(u64),
}

impl<'a> From<&'a str> for Part<'a> {
    fn from(s: &'a str) -> Self {
        Part::Bytes(s.as_bytes())
    }
}
impl From<u64> for Part<'_> {
    fn from(n: u64) -> Self {
        Part::Int(n)
    }
}
impl<'a> From<Option<&'a str>> for Part<'a> {
    fn from(s: Option<&'a str>) -> Self {
        s.map_or(Part::Null, |s| Part::Bytes(s.as_bytes()))
    }
}

pub fn key(domain: &str, parts: &[Part<'_>]) -> String {
    let mut h = Sha256::new();
    h.update((domain.len() as u32).to_be_bytes());
    h.update(domain.as_bytes());
    for p in parts {
        match p {
            Part::Null => h.update([0u8]),
            Part::Bytes(b) => {
                h.update([1u8]);
                h.update((b.len() as u32).to_be_bytes());
                h.update(b);
            }
            Part::Int(n) => {
                h.update([2u8]);
                h.update(n.to_be_bytes());
            }
        }
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

pub const SOURCE_RECORD: &str = "wai.source_record.v1";
pub const EVENT: &str = "wai.event.v1";

pub fn source_record_key(stream_id: &str, generation: &str, ordinal: u64, locator_kind: &str) -> String {
    key(SOURCE_RECORD, &[stream_id.into(), generation.into(), ordinal.into(), locator_kind.into()])
}

pub fn event_key(record_key: &str, extraction_key: Option<&str>, revision: u64) -> String {
    key(EVENT, &[record_key.into(), extraction_key.into(), revision.into()])
}
