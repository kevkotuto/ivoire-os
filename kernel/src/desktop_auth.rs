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
// Keep both records exactly 81 bytes so VFS can commit the verifier and
// initial preferences together. The eighth byte in V2 holds the flags.
const PROFILE_MAGIC: &[u8; 7] = b"IVACCT2";
const FLAGS: usize = PROFILE_MAGIC.len();
const ENGLISH: u8 = 1;
const US: u8 = 2;
const AVATAR_MASK: u8 = 0b0001_1100;
const PIN: u8 = 0b0010_0000;
const MAX_AVATAR: u8 = 5;
const MAX_PIN_LEN: usize = 12;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Profile {
    pub english: bool,
    pub us: bool,
    pub avatar: u8,
}

const ITERATIONS: u32 = 600_000;
const SALT_LEN: usize = 16;
const HASH_LEN: usize = 32;
const USERNAME_AT: usize = MAGIC.len() + 1;
const SALT_AT: usize = USERNAME_AT + MAX_USERNAME_LEN;
const VERIFIER_AT: usize = SALT_AT + SALT_LEN;
const LEGACY: usize = VERIFIER_AT + HASH_LEN;
const PIN_HASH: usize = LEGACY + SALT_LEN;
const FAILURES: usize = PIN_HASH + HASH_LEN;
const RECORD_LEN: usize = FAILURES + 1;
const CHOICE: &[u8; 7] = b"IVACCT3";
const LIMIT: u8 = 5;

#[derive(Clone, Copy, Eq, PartialEq)]
pub enum Mode {
    Password,
    Upgrade,
    Choice(u8),
    Blocked,
}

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
    InvalidPin,
    EntropyUnavailable,
    StorageUnavailable,
    AlreadyEnrolled,
    Corrupt,
}

pub struct Account {
    record: [u8; RECORD_LEN],
}

impl Account {
    fn decode(record: [u8; RECORD_LEN], size: usize) -> Option<Self> {
        let len = usize::from(record[MAGIC.len()]);
        let flags = record[FLAGS];
        let choice = record.starts_with(CHOICE);
        if size != (if choice { RECORD_LEN } else { LEGACY })
            || (choice && (flags & PIN == 0 || record[FAILURES] > LIMIT))
        {
            return None;
        }
        let valid_profile = (choice || record.starts_with(PROFILE_MAGIC))
            && flags != 0
            && flags & !(ENGLISH | US | AVATAR_MASK | PIN) == 0
            && (flags & AVATAR_MASK) >> 2 <= MAX_AVATAR;
        if (!record.starts_with(MAGIC) && !valid_profile) || len > MAX_USERNAME_LEN {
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

    pub fn profile(&self) -> Profile {
        let flags = self.record[FLAGS];
        Profile {
            english: flags & ENGLISH != 0,
            us: flags & US != 0,
            avatar: (flags & AVATAR_MASK) >> 2,
        }
    }

    pub fn mode(&self) -> Mode {
        if self.record[FLAGS] & PIN == 0 {
            Mode::Password
        } else if !self.record.starts_with(CHOICE) {
            Mode::Upgrade
        } else if self.record[FAILURES] >= LIMIT {
            Mode::Blocked
        } else {
            Mode::Choice(LIMIT - self.record[FAILURES])
        }
    }

    pub fn authenticate(
        &mut self,
        password: &[u8],
        pin: &[u8],
        mut progress: impl FnMut(),
    ) -> Result<bool, Error> {
        let mode = self.mode();
        let by_pin = matches!(mode, Mode::Choice(_)) && password.is_empty() && !pin.is_empty();
        if !valid_pin(pin)
            || (!by_pin
                && (!valid_password(password) || (mode == Mode::Upgrade) != !pin.is_empty()))
        {
            return Ok(false);
        }
        let mut candidate = Zeroizing::new([0; HASH_LEN]);
        let mut header = [0; VERIFIER_AT];
        header.copy_from_slice(&self.record[..VERIFIER_AT]);
        let start = if by_pin {
            header[SALT_AT..].copy_from_slice(&self.record[LEGACY..PIN_HASH]);
            PIN_HASH
        } else {
            VERIFIER_AT
        };
        derive_account(&header, password, pin, &mut candidate, &mut progress);
        let ok = bool::from(
            candidate
                .as_slice()
                .ct_eq(&self.record[start..start + HASH_LEN]),
        );
        if mode == Mode::Upgrade && ok {
            let next = make_record(self.username(), password, pin, self.profile(), progress)?;
            vfs::replace_desktop_account_record(&self.record[..LEGACY], &next)
                .map_err(|_| Error::StorageUnavailable)?;
            self.record = next;
        } else if by_pin || (ok && self.record[FAILURES] != 0) {
            let mut next = self.record;
            next[FAILURES] = if ok { 0 } else { next[FAILURES] + 1 };
            if next != self.record
                && vfs::replace_desktop_account_record(&self.record, &next).is_err()
            {
                self.record[FAILURES] = LIMIT;
                if by_pin {
                    return Err(Error::StorageUnavailable);
                }
            } else {
                self.record = next;
            }
        }
        Ok(ok)
    }
}

pub fn status() -> Status {
    match vfs::desktop_account_record() {
        DesktopAccountRecord::Missing => Status::Absent,
        DesktopAccountRecord::Present(record, size) => {
            Account::decode(record, size).map_or(Status::Corrupt, Status::Enrolled)
        }
        DesktopAccountRecord::Invalid => Status::Corrupt,
        DesktopAccountRecord::Unavailable => Status::StorageUnavailable,
    }
}

pub fn enroll(
    username: &str,
    password: &[u8],
    pin: &[u8],
    profile: Profile,
    progress: impl FnMut(),
) -> Result<Account, Error> {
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
    if !valid_pin(pin) {
        return Err(Error::InvalidPin);
    }
    if profile.avatar > MAX_AVATAR {
        return Err(Error::Corrupt);
    }
    let record = make_record(username, password, pin, profile, progress)?;
    let size = if pin.is_empty() { LEGACY } else { RECORD_LEN };
    vfs::create_desktop_account_record(&record[..size]).map_err(|errno| match errno {
        crate::sysabi::EEXIST => Error::AlreadyEnrolled,
        _ => Error::StorageUnavailable,
    })?;
    Ok(Account { record })
}

fn make_record(
    username: &str,
    password: &[u8],
    pin: &[u8],
    profile: Profile,
    mut progress: impl FnMut(),
) -> Result<[u8; RECORD_LEN], Error> {
    let mut record = [0; RECORD_LEN];
    if profile == Profile::default() && pin.is_empty() {
        record[..MAGIC.len()].copy_from_slice(MAGIC);
    } else {
        record[..FLAGS].copy_from_slice(if pin.is_empty() {
            PROFILE_MAGIC
        } else {
            CHOICE
        });
        record[FLAGS] = u8::from(profile.english) * ENGLISH
            | u8::from(profile.us) * US
            | (profile.avatar << 2)
            | u8::from(!pin.is_empty()) * PIN;
    }
    record[MAGIC.len()] = username.len() as u8;
    record[USERNAME_AT..USERNAME_AT + username.len()].copy_from_slice(username.as_bytes());
    let salt = random_salt()?;
    record[SALT_AT..VERIFIER_AT].copy_from_slice(&salt);
    let mut header = [0; VERIFIER_AT];
    header.copy_from_slice(&record[..VERIFIER_AT]);
    derive_account(
        &header,
        password,
        &[],
        (&mut record[VERIFIER_AT..LEGACY]).try_into().unwrap(),
        &mut progress,
    );
    if !pin.is_empty() {
        let salt = random_salt()?;
        record[LEGACY..PIN_HASH].copy_from_slice(&salt);
        header[SALT_AT..].copy_from_slice(&salt);
        derive_account(
            &header,
            &[],
            pin,
            (&mut record[PIN_HASH..FAILURES]).try_into().unwrap(),
            progress,
        );
    }
    Ok(record)
}

// An empty PIN is permitted on enrollment only when the user opts out.
// Login additionally checks that the record matches the selected mode.
pub fn valid_pin(pin: &[u8]) -> bool {
    pin.is_empty() || ((6..=MAX_PIN_LEN).contains(&pin.len()) && pin.iter().all(u8::is_ascii_digit))
}

pub fn valid_username(username: &[u8]) -> bool {
    (1..=MAX_USERNAME_LEN).contains(&username.len())
        && username
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(*byte, b'_' | b'-' | b'.'))
        && !matches!(username, b"." | b"..")
}

pub fn valid_password(password: &[u8]) -> bool {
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

// V2 combines both secrets. V3 leaves one field empty per verifier.
// Bind the versioned header and frame both credentials
// with explicit lengths so digit suffixes cannot move between the factors.
// A NUL domain prefix also rules out a valid V1 password as the same input.
fn derive_account(
    header: &[u8],
    password: &[u8],
    pin: &[u8],
    output: &mut [u8; HASH_LEN],
    progress: impl FnMut(),
) {
    let salt = &header[SALT_AT..];
    if header.starts_with(MAGIC) {
        derive(password, salt, ITERATIONS, output, progress);
        return;
    }
    let mut key = Zeroizing::new([0u8; 3 + SALT_AT + MAX_PASSWORD_LEN + MAX_PIN_LEN]);
    key[1..1 + SALT_AT].copy_from_slice(&header[..SALT_AT]);
    key[1 + SALT_AT] = password.len() as u8;
    key[2 + SALT_AT] = pin.len() as u8;
    let split = 3 + SALT_AT + password.len();
    let end = split + pin.len();
    key[3 + SALT_AT..split].copy_from_slice(password);
    key[split..end].copy_from_slice(pin);
    derive(&key[..end], salt, ITERATIONS, output, progress);
}

// RFC 8018 §5.2, with dkLen equal to SHA-256's output size. Keep the HMAC
// key schedule for every round, and wipe the intermediate block on drop.
fn derive(
    password: &[u8],
    salt: &[u8],
    iterations: u32,
    output: &mut [u8; HASH_LEN],
    mut progress: impl FnMut(),
) {
    let mut mac = HmacSha256::new_from_slice(password).expect("HMAC accepts every key length");
    let mut block = Zeroizing::new([0; HASH_LEN]);
    mac.update(salt);
    mac.update(&1u32.to_be_bytes());
    mac.finalize_into_reset((&mut *block).into());
    output.copy_from_slice(&*block);
    for step in 1..iterations {
        if step % 2048 == 0 {
            progress();
        }
        mac.update(block.as_slice());
        mac.finalize_into_reset((&mut *block).into());
        for (destination, source) in output.iter_mut().zip(block.iter()) {
            *destination ^= source;
        }
    }
}
