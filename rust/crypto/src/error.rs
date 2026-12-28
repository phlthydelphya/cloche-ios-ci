use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// A CNG call returned a failing NTSTATUS.
    Cng { op: &'static str, status: i32 },
    /// AEAD tag did not verify. Callers must drop the data.
    AuthFailed,
    /// Bad length or encoding from the caller.
    InvalidInput(&'static str),
    /// A key reached its encryption limit and must be replaced.
    KeyExhausted,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Cng { op, status } => {
                write!(f, "{op} failed: NTSTATUS 0x{:08X}", *status as u32)
            }
            Error::AuthFailed => f.write_str("authentication failed"),
            Error::InvalidInput(why) => write!(f, "invalid input: {why}"),
            Error::KeyExhausted => f.write_str("key reached its encryption limit; rekey"),
        }
    }
}

impl std::error::Error for Error {}

pub type Result<T> = std::result::Result<T, Error>;
