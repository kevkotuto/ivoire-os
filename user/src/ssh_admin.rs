//! Validation shared by the SSH launcher and the individual session process.

use libivoire::{ADMIN_SSH_CONFIG_SIZE, admin_ssh_config};
use sunset::ed25519_dalek::VerifyingKey;
use zeroize::Zeroize;

const ENTRY_SIZE: usize = 72;

pub struct Config([u8; ADMIN_SSH_CONFIG_SIZE]);

impl Config {
    pub fn read(handle: u64) -> Option<Self> {
        let mut config = Self([0; ADMIN_SSH_CONFIG_SIZE]);
        if admin_ssh_config(handle, &mut config.0) != ADMIN_SSH_CONFIG_SIZE as i64 {
            return None;
        }
        let mut populated = false;
        let admins = &config.0[32..];
        for (index, entry) in admins.chunks_exact(ENTRY_SIZE).enumerate() {
            if entry[0] == 0 {
                continue;
            }
            let key: &[u8; 32] = entry[32..64].try_into().ok()?;
            if VerifyingKey::from_bytes(key).ok()?.is_weak()
                || admins[..index * ENTRY_SIZE]
                    .chunks_exact(ENTRY_SIZE)
                    .any(|earlier| earlier[..32] == entry[..32] || earlier[32..64] == entry[32..64])
            {
                return None;
            }
            populated = true;
        }
        populated.then_some(config)
    }

    #[allow(dead_code)] // Only the session process uses the signer and the allowlist.
    pub fn signer_and_admins(&mut self) -> Option<(sunset::SignKey, &[u8])> {
        let (seed, admins) = self.0.split_at_mut(32);
        let key = sunset::ed25519_dalek::SigningKey::from_bytes((&*seed).try_into().ok()?);
        seed.zeroize();
        Some((sunset::SignKey::Ed25519(key), admins))
    }
}

impl Drop for Config {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

#[allow(dead_code)] // Only the session process checks authentication requests.
pub fn authorized(entries: &[u8], username: &[u8], key: &[u8; 32]) -> bool {
    entries.chunks_exact(ENTRY_SIZE).any(|entry| {
        let len = entry[..32].iter().position(|&byte| byte == 0).unwrap_or(32);
        len != 0 && entry[..len] == *username && entry[32..64] == key[..]
    })
}
