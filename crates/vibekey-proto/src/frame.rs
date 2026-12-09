//! Framing for the vendor channel.
//!
//! \[CONFIRMED] Plaintext is 64 bytes; a wire report is report ID `0x55` plus the first 63 bytes of ciphertext, 64 bytes in all.
//! Replies are likewise 64 bytes with the `0x55` prefix (Linux hidraw) or 63 bytes without it (macOS IOKit callback).
//! Only the first 7 complete blocks (56 bytes) of a reply are decrypted; the last 7 bytes are undecryptable padding and never protocol fields.

use crate::Error;

/// Vendor-channel report ID.
pub const REPORT_ID: u8 = 0x55;
/// Plaintext length.
pub const PLAINTEXT_LEN: usize = 64;
/// Total wire report length (including the report ID).
pub const WIRE_LEN: usize = 64;
/// Number of ciphertext bytes in a wire report.
pub const CIPHERTEXT_ON_WIRE: usize = 63;
/// Number of decryptable bytes in a reply.
pub const DECRYPTED_LEN: usize = 56;

/// Decoded reply plaintext.
pub type Plaintext = [u8; DECRYPTED_LEN];

/// Encode request plaintext (at most 64 bytes, zero padded) into a 64-byte wire report.
pub fn encode_request(request: &[u8]) -> Result<[u8; WIRE_LEN], Error> {
    if request.len() > PLAINTEXT_LEN {
        return Err(Error::RequestTooLong);
    }
    let mut plaintext = [0u8; PLAINTEXT_LEN];
    plaintext[..request.len()].copy_from_slice(request);
    crate::tea::encrypt_in_place(&mut plaintext);
    let mut wire = [0u8; WIRE_LEN];
    wire[0] = REPORT_ID;
    wire[1..].copy_from_slice(&plaintext[..CIPHERTEXT_ON_WIRE]);
    Ok(wire)
}

/// Decode a device reply: accepts 64 bytes with the `0x55` prefix or 63 bytes without, returns the first 56 decrypted bytes.
pub fn decode_report(bytes: &[u8]) -> Result<Plaintext, Error> {
    let payload = match bytes.len() {
        WIRE_LEN if bytes[0] == REPORT_ID => &bytes[1..],
        CIPHERTEXT_ON_WIRE => bytes,
        _ => return Err(Error::InvalidFrame),
    };
    let mut plaintext = [0u8; DECRYPTED_LEN];
    plaintext.copy_from_slice(&payload[..DECRYPTED_LEN]);
    crate::tea::decrypt_in_place(&mut plaintext);
    Ok(plaintext)
}

/// Frame command number: `frame[0] & 0x1F`. `0x06` is handled by the receiver, `0x01` by the Vibe Key unit itself.
pub fn cmd(frame: &[u8]) -> Option<u8> {
    frame.first().map(|b| b & 0x1F)
}

/// Whether this is a reply: `frame[0] & 0x80` or `frame[3] & 0x10`.
pub fn is_reply(frame: &[u8]) -> bool {
    frame.first().is_some_and(|b| b & 0x80 != 0) || frame.get(3).is_some_and(|b| b & 0x10 != 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_framing_and_only_complete_blocks_decoded() {
        let request = [1, 6, 0x50, 4, 0, 1, 1, 2, 0x68];
        let report = encode_request(&request).unwrap();
        assert_eq!(report[0], REPORT_ID);
        let decoded = decode_report(&report).unwrap();
        assert_eq!(&decoded[..request.len()], &request);
        assert_eq!(decode_report(&report[1..]).unwrap(), decoded);
        assert_eq!(decode_report(&report[..62]), Err(Error::InvalidFrame));
        let mut wrong_id = report;
        wrong_id[0] = 0;
        assert_eq!(decode_report(&wrong_id), Err(Error::InvalidFrame));
        assert_eq!(encode_request(&[0; 65]), Err(Error::RequestTooLong));
        assert!(encode_request(&[0; 64]).is_ok());
    }

    #[test]
    fn header_helpers() {
        assert_eq!(cmd(&[0x81, 6, 0x50, 0x11]), Some(1));
        assert_eq!(cmd(&[0x06, 3, 0x0A, 0x11]), Some(6));
        assert_eq!(cmd(&[]), None);
        assert!(is_reply(&[0x81, 6, 0x50, 0x11]));
        assert!(is_reply(&[0x06, 3, 0x0A, 0x11]));
        assert!(!is_reply(&[0x01, 6, 0x50, 0x01]));
        assert!(!is_reply(&[]));
    }
}
