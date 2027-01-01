//! Apple ID Plus: keep one serial per persisted installation identity.
//! Use the existing random device ID, not a hardware serial, account or OTP.
//! As in BariStore 1.7.7, use ten unambiguous characters. Deriving the value
//! avoids a second state file and keeps existing installs stable across restarts.
use sha2::{Digest, Sha256};

const ALPHABET: &[u8] = b"0123456789CDFGHJKLMNPQRTVWXY";

pub(super) fn for_device(device: &str) -> String {
    let digest = Sha256::new()
        .chain_update(b"nekodrop/appleid-plus/serial/v1\0")
        .chain_update(device.to_ascii_uppercase().as_bytes())
        .finalize();
    let mut value = u64::from_be_bytes(digest[..8].try_into().unwrap());
    let radix = ALPHABET.len() as u64;
    (0..10)
        .map(|_| {
            let digit = ALPHABET[(value % radix) as usize];
            value /= radix;
            char::from(digit)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stable_across_device_id_casing_and_distinct_between_installs() {
        let device = "00112233-4455-6677-8899-aabbccddeeff";
        let serial = for_device(device);
        assert_eq!(serial, for_device(&device.to_ascii_uppercase()));
        assert_ne!(serial, for_device("00112233-4455-6677-8899-aabbccddee00"));
        assert_eq!(serial.len(), 10);
        assert!(serial.bytes().all(|b| ALPHABET.contains(&b)));
    }
}
