//! Language of the native system, with per-process overrides handled by `process`.

use core::sync::atomic::{
    AtomicU8,
    Ordering::{Acquire, Release},
};

#[derive(Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum Language {
    English = 1,
    French = 2,
}

const DEFAULT: Language = if cfg!(feature = "local-input") {
    Language::French
} else {
    Language::English
};
static SYSTEM_LANGUAGE: AtomicU8 = AtomicU8::new(DEFAULT as u8);

pub(crate) fn system() -> Language {
    if SYSTEM_LANGUAGE.load(Acquire) == Language::French as u8 {
        Language::French
    } else {
        Language::English
    }
}

pub(crate) fn publish(language: Language) {
    SYSTEM_LANGUAGE.store(language as u8, Release);
}

pub(crate) fn load(record: Option<Language>) {
    publish(record.unwrap_or(DEFAULT));
}

impl Language {
    pub(crate) fn from_record(bytes: &[u8]) -> Option<Self> {
        match bytes {
            b"en" | b"en\n" => Some(Self::English),
            b"fr" | b"fr\n" => Some(Self::French),
            _ => None,
        }
    }

    pub(crate) fn record(self) -> &'static [u8; 3] {
        match self {
            Self::English => b"en\n",
            Self::French => b"fr\n",
        }
    }
}
