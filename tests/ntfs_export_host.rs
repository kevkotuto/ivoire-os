#[path = "../user/src/formats/ntfs_export.rs"]
mod ntfs_export;

mod volume_export {
    pub trait Target {
        fn size(&self) -> u64;
        fn read(&mut self, offset: u64, buf: &mut [u8]) -> Result<(), &'static str>;
        fn write(&mut self, offset: u64, buf: &[u8]) -> Result<(), &'static str>;
        fn flush(&mut self) -> Result<(), &'static str>;
    }
}

use std::{env, fs};
use volume_export::Target;

const MFT: usize = 16_384;
const MIRROR: usize = 33_550_336;
const LOG: usize = 33_554_432;
const FILE: usize = MFT + 64 * 1024;
const CONTENT: usize = FILE + 368;
const NAME: &[u8] = b"IVOIRE.TXT";
const OLD: &[u8] = b"Lecture NTFS Ivoire OS\n";
const NEW: &[u8] = b"Ivoire ecrit sous NTFS\n";

struct Memory {
    image: Vec<u8>,
    writes: usize,
    flushes: usize,
    discard_write: bool,
    fail_flush: bool,
}

impl Memory {
    fn load() -> Self {
        Self {
            image: fs::read(env::var_os("IVOIRE_NTFS_SOURCE").unwrap()).unwrap(),
            writes: 0,
            flushes: 0,
            discard_write: false,
            fail_flush: false,
        }
    }

    fn rejects(&mut self, name: &[u8], bytes: &[u8]) {
        assert!(ntfs_export::export(self, name, bytes).is_err());
        assert_eq!((self.writes, self.flushes), (0, 0));
    }
}

impl Target for Memory {
    fn size(&self) -> u64 {
        self.image.len() as u64
    }

    fn read(&mut self, offset: u64, out: &mut [u8]) -> Result<(), &'static str> {
        let at = offset as usize;
        out.copy_from_slice(
            self.image
                .get(at..at + out.len())
                .ok_or("lecture hors image")?,
        );
        Ok(())
    }

    fn write(&mut self, offset: u64, data: &[u8]) -> Result<(), &'static str> {
        let at = offset as usize;
        assert_eq!(at % 512, 0);
        assert_eq!(data.len(), 512);
        self.writes += 1;
        if !self.discard_write {
            self.image
                .get_mut(at..at + data.len())
                .ok_or("ecriture hors image")?
                .copy_from_slice(data);
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<(), &'static str> {
        self.flushes += 1;
        if self.fail_flush {
            Err("flush echoue")
        } else {
            Ok(())
        }
    }
}

#[test]
fn modifie_seulement_les_octets_du_fichier_resident() {
    let mut image = Memory::load();
    let mut expected = image.image.clone();
    assert_eq!(&expected[CONTENT..CONTENT + OLD.len()], OLD);
    expected[CONTENT..CONTENT + NEW.len()].copy_from_slice(NEW);
    let changed = ntfs_export::export(&mut image, b"ivoire.txt", NEW);
    assert_eq!(changed, Ok(()));
    assert_eq!((image.writes, image.flushes), (1, 1));
    assert!(image.image == expected);
    ntfs_export::export(&mut image, NAME, NEW).unwrap();
    assert_eq!((image.writes, image.flushes), (1, 2));
    fs::write(env::var_os("IVOIRE_NTFS_RESULT").unwrap(), image.image).unwrap();
}

#[test]
fn refuse_taille_differente_nom_absent_et_fichiers_systeme() {
    let mut image = Memory::load();
    for (name, data) in [
        (NAME, b"trop court".as_slice()),
        (b"ABSENT.TXT", NEW),
        (b"$MFT", NEW),
        (b"chemin/fichier", NEW),
    ] {
        image.rejects(name, data);
    }
}

#[test]
fn refuse_journal_non_vierge_et_fixups_ou_miroir_divergents() {
    let mut image = Memory::load();
    for address in [LOG, MIRROR + 48, FILE + 510, 8192 + 8] {
        image.image[address] ^= 1;
        image.rejects(NAME, NEW);
        image.image[address] ^= 1;
    }
    let dirty_offset = 3 * 1024 + 434;
    image.image[MFT + dirty_offset] |= 1;
    image.image[MIRROR + dirty_offset] |= 1;
    image.rejects(NAME, NEW);
}

#[test]
fn signale_une_ecriture_non_retenue_et_une_synchronisation_echouee() {
    let mut image = Memory::load();
    image.discard_write = true;
    assert_eq!(
        ntfs_export::export(&mut image, NAME, NEW),
        Err("verification de l'ecriture NTFS echouee")
    );
    assert_eq!((image.writes, image.flushes), (1, 1));
    image.discard_write = false;
    image.fail_flush = true;
    assert_eq!(
        ntfs_export::export(&mut image, NAME, NEW),
        Err("flush echoue")
    );
    assert_eq!((image.writes, image.flushes), (2, 2));
    image.fail_flush = false;
    assert_eq!(ntfs_export::export(&mut image, NAME, NEW), Ok(()));
    assert_eq!((image.writes, image.flushes), (2, 3));
}
