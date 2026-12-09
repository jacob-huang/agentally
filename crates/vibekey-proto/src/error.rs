use core::fmt;


/// Protocol-level error. Describes only facts of the "frame is invalid" kind, never transport errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// Report length or report ID does not match the vendor-channel format.
    InvalidFrame,
    /// Request exceeds the 64-byte plaintext limit.
    RequestTooLong,
    /// Key binding entry count or layout is invalid.
    InvalidEntries,
    /// Control index is outside the writable range.
    InvalidControl,
    /// Key code is outside the range confirmed to work.
    UnsupportedKey,
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let text = match self {
            Error::InvalidFrame => "Invalid device frame".to_string(),
            Error::RequestTooLong => "Request exceeds the 64-byte plaintext limit".to_string(),
            Error::InvalidEntries => "Key table entries are incomplete or invalid".to_string(),
            Error::InvalidControl => "Control index is outside the writable range".to_string(),
            Error::UnsupportedKey => "This keycode has not been confirmed to work".to_string(),
        };
        f.write_str(&text)
    }
}

impl std::error::Error for Error {}
