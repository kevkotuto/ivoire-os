//! Fixed-size provisioning format shared by the firmware reader and its host tests.
pub const SIZE: usize = 320;

pub fn valid(blob: &[u8; SIZE]) -> bool {
    if zero(&blob[..32]) {
        return false;
    }
    let mut occupied = false;
    for entry in blob[32..].chunks_exact(72) {
        if zero(entry) {
            continue;
        }
        let name = &entry[..32];
        let Some(end) = name.iter().position(|&byte| byte == 0) else {
            return false;
        };
        if end == 0 || !zero(&name[end..]) || !name[..end].iter().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.')
        }) || zero(&entry[32..64]) || !zero(&entry[64..]) {
            return false;
        }
        occupied = true;
    }
    occupied
}

fn zero(bytes: &[u8]) -> bool {
    bytes.iter().all(|&byte| byte == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Synthetic bytes exercise framing only. The daemon checks the Ed25519 keys before listening.
    fn example() -> [u8; SIZE] {
        let mut blob = [0; SIZE];
        blob[0] = 1;
        blob[32..37].copy_from_slice(b"admin");
        blob[64] = 2;
        blob
    }

    #[test]
    fn accepts_one_or_more_entries_with_unused_slots() {
        let mut blob = example();
        assert!(valid(&blob));
        blob.copy_within(32..104, 248);
        blob[280] = 3; // another key for the same account
        assert!(valid(&blob));
    }

    #[test]
    fn rejects_empty_seed_user_and_key() {
        assert!(!valid(&[0; SIZE]));
        for at in [0, 64] {
            let mut blob = example();
            blob[at] = 0;
            assert!(!valid(&blob));
        }
        let mut blob = example();
        blob[32..].fill(0);
        assert!(!valid(&blob));
    }

    #[test]
    fn rejects_unterminated_names_bad_padding_and_partial_empty_slots() {
        let mut blob = example();
        blob[32..64].fill(b'a');
        assert!(!valid(&blob));
        for (at, byte) in [(32, b'/'), (38, b'j'), (96, 1), (136, 1)] {
            let mut blob = example();
            blob[at] = byte;
            assert!(!valid(&blob));
        }
    }
}
