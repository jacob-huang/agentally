use core::fmt;


/// 协议层错误。只描述"帧不合法"这一类事实，不包含传输错误。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    /// 报文长度或 report ID 不符合厂商通道格式。
    InvalidFrame,
    /// 请求超过 64 字节明文上限。
    RequestTooLong,
    /// 按键配置的条目数量或布局不合法。
    InvalidEntries,
    /// 控件编号超出可写范围。
    InvalidControl,
    /// 键码不在已确认可用的范围内。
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
