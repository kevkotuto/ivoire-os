//! Bounded classic ZIP writer, with per-member DEFLATE or stored data.
#[path = "deflate_fixed.rs"]
mod deflate_fixed;

#[derive(Clone, Copy, Default)]
struct Member {
    start: usize,
    end: usize,
    name_len: usize,
    size: u32,
    crc: u32,
    method: u16,
}

fn common(out: &mut [u8], member: Member, name: &[u8], packed: usize) {
    out[0..2].copy_from_slice(&20u16.to_le_bytes());
    if core::str::from_utf8(name).is_ok() {
        out[2..4].copy_from_slice(&0x800u16.to_le_bytes());
    }
    out[4..6].copy_from_slice(&member.method.to_le_bytes());
    out[8..10].copy_from_slice(&33u16.to_le_bytes()); // 1980-01-01
    out[10..14].copy_from_slice(&member.crc.to_le_bytes());
    out[14..18].copy_from_slice(&(packed as u32).to_le_bytes());
    out[18..22].copy_from_slice(&member.size.to_le_bytes());
    out[22..24].copy_from_slice(&(name.len() as u16).to_le_bytes());
}

fn append(out: &mut [u8], start: usize, name: &[u8], data: &[u8]) -> Option<Member> {
    if name.is_empty() || name.len() > u16::MAX.into() || out.len() > u32::MAX as usize {
        return None;
    }
    let body = start.checked_add(30 + name.len())?;
    let target = out.get_mut(body..)?;
    let (method, packed) = match deflate_fixed::compress(data, target) {
        Some(size) if size < data.len() => (8, size),
        _ => {
            target.get_mut(..data.len())?.copy_from_slice(data);
            (0, data.len())
        }
    };
    let member = Member {
        start,
        end: body + packed,
        name_len: name.len(),
        method,
        size: data.len().try_into().ok()?,
        crc: super::targz::crc32(data),
    };
    let header = &mut out[start..body];
    header.fill(0);
    header[..4].copy_from_slice(b"PK\x03\x04");
    common(&mut header[4..], member, name, packed);
    header[30..].copy_from_slice(name);
    Some(member)
}

/// Builds a classic ZIP in caller-owned storage. Files are published by the caller
/// only after finish returns the complete archive length.
pub struct Writer<'a> {
    out: &'a mut [u8],
    entries: [Member; 16],
    count: usize,
    offset: usize,
}

impl<'a> Writer<'a> {
    pub fn new(out: &'a mut [u8]) -> Self {
        Self {
            out,
            entries: [Member::default(); 16],
            count: 0,
            offset: 0,
        }
    }

    pub fn add(&mut self, name: &[u8], data: &[u8]) -> Result<(), &'static str> {
        if !super::zip::safe_name(name) {
            return Err("nom de fichier invalide");
        }
        if self.count == self.entries.len() {
            return Err("trop de fichiers");
        }
        for entry in &self.entries[..self.count] {
            let at = entry.start + 30;
            if &self.out[at..at + entry.name_len] == name {
                return Err("nom ZIP ambigu");
            }
        }
        let entry = append(self.out, self.offset, name, data).ok_or("archive trop grande")?;
        self.entries[self.count] = entry;
        self.count += 1;
        self.offset = entry.end;
        Ok(())
    }

    pub fn finish(self) -> Result<usize, &'static str> {
        let (local, out) = self.out.split_at_mut(self.offset);
        let mut at = 0;
        for entry in &self.entries[..self.count] {
            let start = entry.start + 30;
            let name = &local[start..start + entry.name_len];
            let header = out
                .get_mut(at..at + 46 + name.len())
                .ok_or("archive trop grande")?;
            header.fill(0);
            header[..4].copy_from_slice(b"PK\x01\x02");
            header[4..6].copy_from_slice(&20u16.to_le_bytes());
            common(
                &mut header[6..],
                *entry,
                name,
                entry.end - start - name.len(),
            );
            header[42..46].copy_from_slice(&(entry.start as u32).to_le_bytes());
            header[46..].copy_from_slice(name);
            at += header.len();
        }
        let end = out.get_mut(at..at + 22).ok_or("archive trop grande")?;
        end.fill(0);
        end[..4].copy_from_slice(b"PK\x05\x06");
        end[8..10].copy_from_slice(&(self.count as u16).to_le_bytes());
        end[10..12].copy_from_slice(&(self.count as u16).to_le_bytes());
        end[12..16].copy_from_slice(&(at as u32).to_le_bytes());
        end[16..20].copy_from_slice(&(self.offset as u32).to_le_bytes());
        Ok(self.offset + at + 22)
    }
}
