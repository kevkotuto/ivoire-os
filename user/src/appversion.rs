//! Résolution exacte de `nom@version` vers le fichier d'application installé.

// Limite d'un composant dans tmpfs.
const COMPONENT_MAX: usize = 63;
const PREFIX: &[u8] = b"/apps/";
const SUFFIX: &[u8] = b"/app.ivo";
pub const PATH_MAX: usize = PREFIX.len() + 2 * COMPONENT_MAX + 1 + SUFFIX.len();

pub fn is_selector(word: &[u8]) -> bool {
    !word.contains(&b'/') && word.contains(&b'@')
}

fn canonical_number(word: &[u8]) -> bool {
    !word.is_empty() && word.iter().all(u8::is_ascii_digit) && (word.len() == 1 || word[0] != b'0')
}

fn identifiers(words: &[u8], prerelease: bool) -> bool {
    words.split(|&byte| byte == b'.').all(|word| {
        !word.is_empty()
            && word.iter().all(|&b| b.is_ascii_alphanumeric() || b == b'-')
            && (!prerelease || !word.iter().all(u8::is_ascii_digit) || canonical_number(word))
    })
}

fn valid_version(version: &[u8]) -> bool {
    let mut build = version.splitn(2, |&byte| byte == b'+');
    let Some(release) = build.next() else {
        return false;
    };
    if build.next().is_some_and(|tag| !identifiers(tag, false)) {
        return false;
    }
    let mut release = release.splitn(2, |&byte| byte == b'-');
    let Some(core) = release.next() else {
        return false;
    };
    if release.next().is_some_and(|tag| !identifiers(tag, true)) {
        return false;
    }
    let mut numbers = core.split(|&byte| byte == b'.');
    (0..3).all(|_| numbers.next().is_some_and(canonical_number)) && numbers.next().is_none()
}

pub fn resolve<'a>(word: &[u8], path: &'a mut [u8; PATH_MAX]) -> Option<&'a [u8]> {
    let separator = word.iter().position(|&byte| byte == b'@')?;
    let (name, version) = (&word[..separator], &word[separator + 1..]);
    if name.len() > COMPONENT_MAX
        || !name.first().is_some_and(u8::is_ascii_alphanumeric)
        || !name
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        || version.len() > COMPONENT_MAX
        || !valid_version(version)
    {
        return None;
    }
    let mut at = 0;
    for part in [PREFIX, name, b"/", version, SUFFIX] {
        path[at..at + part.len()].copy_from_slice(part);
        at += part.len();
    }
    Some(&path[..at])
}
