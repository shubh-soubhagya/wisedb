//! Storage layer ka common error type.

// thiserror: `#[derive(Error)]` se Display aur std::error::Error ka boilerplate khud likh deta hai.
use thiserror::Error;

/// Storage layer ke saare errors ek hi enum mein.
///
/// Caller `match` karke dekh sakta hai ki kya galat hua: disk ka masla (`Io`)
/// ya data hi kharab mila (`Corruption`).
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum StorageError {
    /// File padhne/likhne mein OS ne error diya (disk full, permission, ...).
    ///
    /// `#[from]` se `std::io::Error` apne aap `StorageError::Io` ban jaata hai,
    /// isliye `?` operator seedha kaam karta hai.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// Disk par mila data apne format ke hisaab se sahi nahi hai (jaise beech ke
    /// WAL record ka checksum galat). Ye "crash ka adhoora aakhri record" nahi hai.
    #[error("data corruption: {0}")]
    Corruption(String),

    /// Config galat hai (TOML parse nahi hua, anjaani key, ya value ki seema se bahar).
    #[error("invalid config: {0}")]
    InvalidConfig(String),
}

/// Storage layer ka standard `Result`: har function `Result<T>` likh sakta hai, error type baar-baar nahi.
pub type Result<T> = std::result::Result<T, StorageError>;
