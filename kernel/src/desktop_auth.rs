//! The single local desktop account. The VFS record holds a salt and a verifier.
use hmac::{HmacReset, KeyInit, Mac, digest::FixedOutputReset};
use sha2::Sha256;
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

use crate::vfs::{self, DesktopAccountRecord};

pub const MAX_USERNAME_LEN: usize = 24;
pub const MIN_PASSWORD_LEN: usize = 12;
pub const MAX_PASSWORD_LEN: usize = 128;

// Version 1 fixes PBKDF2-HMAC-SHA256 with one output block, 600,000 iterations,
// a 16-byte salt and a 32-byte verifier. Change the magic if parameters change.
const MAGIC: &[u8; 8] = b"IVACCT1\0";
const ITERATIONS: u32 = 600_000;
const SALT_LEN: usize = 16;
const HASH_LEN: usize = 32;
const USERNAME_AT: usize = MAGIC.len() + 1;
const SALT_AT: usize = USERNAME_AT + MAX_USERNAME_LEN;
const VERIFIER_AT: usize = SALT_AT + SALT_LEN;
const RECORD_LEN: usize = VERIFIER_AT + HASH_LEN;

type HmacSha256 = HmacReset<Sha256>;

pub enum Status {
    Absent,
    Enrolled(Account),
    Corrupt,
    StorageUnavailable,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Error {
    InvalidUsername,
    InvalidPassword,
    EntropyUnavailable,
    StorageUnavailable,
    AlreadyEnrolled,
    Corrupt,
}

pub struct Account {
    record: [u8; RECORD_LEN],
}

impl Account {
    fn decode(record: [u8; RECORD_LEN]) -> Option<Self> {
        let len = usize::from(record[MAGIC.len()]);
        if !record.starts_with(MAGIC) || len > MAX_USERNAME_LEN {
            return None;
        }
        let end = USERNAME_AT + len;
        if !valid_username(&record[USERNAME_AT..end])
            || record[end..SALT_AT].iter().any(|&byte| byte != 0)
        {
            return None;
        }
        Some(Self { record })
    }

    pub fn username(&self) -> &str {
        let len = usize::from(self.record[MAGIC.len()]);
        core::str::from_utf8(&self.record[USERNAME_AT..USERNAME_AT + len])
            .expect("validated username")
    }

    pub fn verify(&self, password: &[u8]) -> bool {
        if !valid_password(password) {
            return false;
        }
        let mut candidate = Zeroizing::new([0; HASH_LEN]);
        derive(
            password,
            &self.record[SALT_AT..VERIFIER_AT],
            ITERATIONS,
            &mut candidate,
        );
        bool::from(candidate.as_slice().ct_eq(&self.record[VERIFIER_AT..]))
    }
}

pub fn status() -> Status {
    match vfs::desktop_account_record() {
        DesktopAccountRecord::Missing => Status::Absent,
        DesktopAccountRecord::Present(record) => {
            Account::decode(record).map_or(Status::Corrupt, Status::Enrolled)
        }
        DesktopAccountRecord::Invalid => Status::Corrupt,
        DesktopAccountRecord::Unavailable => Status::StorageUnavailable,
    }
}

pub fn enroll(username: &str, password: &[u8]) -> Result<Account, Error> {
    match status() {
        Status::Absent => (),
        Status::Enrolled(_) => return Err(Error::AlreadyEnrolled),
        Status::Corrupt => return Err(Error::Corrupt),
        Status::StorageUnavailable => return Err(Error::StorageUnavailable),
    }
    if !valid_username(username.as_bytes()) {
        return Err(Error::InvalidUsername);
    }
    if !valid_password(password) {
        return Err(Error::InvalidPassword);
    }
    let mut record = [0; RECORD_LEN];
    record[..MAGIC.len()].copy_from_slice(MAGIC);
    record[MAGIC.len()] = username.len() as u8;
    record[USERNAME_AT..USERNAME_AT + username.len()].copy_from_slice(username.as_bytes());
    let salt = random_salt()?;
    record[SALT_AT..VERIFIER_AT].copy_from_slice(&salt);
    let verifier = (&mut record[VERIFIER_AT..])
        .try_into()
        .expect("verifier size");
    derive(password, &salt, ITERATIONS, verifier);
    vfs::create_desktop_account_record(&record).map_err(|errno| match errno {
        crate::sysabi::EEXIST => Error::AlreadyEnrolled,
        _ => Error::StorageUnavailable,
    })?;
    Ok(Account { record })
}

fn valid_username(username: &[u8]) -> bool {
    (1..=MAX_USERNAME_LEN).contains(&username.len())
        && username
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(*byte, b'_' | b'-' | b'.'))
        && !matches!(username, b"." | b"..")
}

fn valid_password(password: &[u8]) -> bool {
    password.len() <= MAX_PASSWORD_LEN
        && core::str::from_utf8(password).is_ok_and(|text| {
            text.chars().count() >= MIN_PASSWORD_LEN && !text.chars().any(char::is_control)
        })
}

fn random_salt() -> Result<[u8; SALT_LEN], Error> {
    use crate::arch::timer;
    use crate::rng;

    let mut salt = [0; SALT_LEN];
    let mut filled = 0;
    let start = timer::counter();
    let budget = timer::frequency() / 2;
    while filled < salt.len() {
        match rng::read(salt.len() - filled, |bytes| {
            salt[filled..filled + bytes.len()].copy_from_slice(bytes);
            true
        }) {
            Ok(count) => filled += count,
            Err(rng::Error::Pending) if timer::counter().wrapping_sub(start) < budget => {
                if !crate::sched::sleep_ticks(1) {
                    core::hint::spin_loop();
                }
            }
            Err(_) => return Err(Error::EntropyUnavailable),
        }
    }
    Ok(salt)
}

// RFC 8018 §5.2, with dkLen equal to SHA-256's output size. Keep the HMAC
// key schedule for every round, and wipe the intermediate block on drop.
fn derive(password: &[u8], salt: &[u8], iterations: u32, output: &mut [u8; HASH_LEN]) {
    let mut mac = HmacSha256::new_from_slice(password).expect("HMAC accepts every key length");
    let mut block = Zeroizing::new([0; HASH_LEN]);
    mac.update(salt);
    mac.update(&1u32.to_be_bytes());
    mac.finalize_into_reset((&mut *block).into());
    output.copy_from_slice(&*block);
    for _ in 1..iterations {
        mac.update(block.as_slice());
        mac.finalize_into_reset((&mut *block).into());
        for (destination, source) in output.iter_mut().zip(block.iter()) {
            *destination ^= source;
        }
    }
}
