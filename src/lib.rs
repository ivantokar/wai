//! Wai core library. Binary is the composition root (`main.rs`).
pub mod adapters;
pub mod capture;
pub mod git;
pub mod highlight;
pub mod graph;
pub mod identity;
pub mod ingest;
pub mod provenance;
pub mod redact;
pub mod render;
pub mod search;
pub mod shellwrite;
pub mod storage;
pub mod tui;
pub mod ui;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("storage: {0}")]
    Storage(#[from] rusqlite::Error),
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error("git: {0}")]
    Git(String),
    #[error("{0}")]
    Invalid(String),
}
pub type Result<T> = std::result::Result<T, Error>;
