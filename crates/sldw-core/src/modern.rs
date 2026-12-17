//! Version 4 containers have an eight-byte prefix followed by ZIP-shaped records.
//! Record signatures vary, and padding includes plausible but unused records. Locate
//! the footer by its directory extent, then follow exactly the declared entry count.

use crate::{zlb, Error};
use flate2::{bufread::DeflateDecoder, Crc};
use std::io::Read;
use std::ops::Range;

pub(crate) struct Archive {
    bytes: Vec<u8>,
    entries: Vec<Entry>,
}

struct Entry {
    path: String,
    packed: Range<usize>,
    size: usize,
    crc: u32,
}

// Fields are read only after checking the fixed length of the record.
fn short(record: &[u8], at: usize) -> usize {
    u16::from_le_bytes([record[at], record[at + 1]]) as usize
}

fn word(record: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(record[at..at + 4].try_into().unwrap())
}

fn directory(bytes: &[u8]) -> Result<(Range<usize>, usize), Error> {
    // A variable-length trailer follows the 22-byte end record.
    let start = bytes.len().saturating_sub(22 + u16::MAX as usize);
    for (i, end) in bytes[start..].windows(22).enumerate().rev() {
        let count = short(end, 10);
        if count == 0 || count != short(end, 8) || word(end, 4) != 0 {
            continue;
        }
        let size = word(end, 12) as usize;
        let offset = word(end, 16) as usize;
        if size >= count * 46 && offset.checked_add(size) == Some(start + i) {
            return Ok((offset..start + i, count));
        }
    }
    Err(Error::Damaged("missing stream directory"))
}

impl Archive {
    pub(crate) fn open(bytes: &[u8]) -> Result<Self, Error> {
        let (range, count) = directory(bytes)?;
        let local = &bytes[..range.start];
        let mut records = &bytes[range];
        let mut entries = Vec::new();
        for _ in 0..count {
            let header = records.get(..46).ok_or(Error::Damaged("short directory entry"))?;
            if short(header, 10) != 8 {
                return Err(Error::Compression("expected DEFLATE"));
            }
            let name_len = short(header, 28);
            let name = records.get(46..46 + name_len).ok_or(Error::Damaged("short stream name"))?;
            let path = String::from_utf8(name.iter().map(|b| b.rotate_left(4)).collect()).map_err(|_| Error::Damaged("invalid stream name"))?;
            let next = 46 + name_len + short(header, 30) + short(header, 32);
            records = records.get(next..).ok_or(Error::Damaged("short directory entry"))?;

            let pos = word(header, 42) as usize;
            let block = local.get(pos..).filter(|b| b.len() >= 30).ok_or(Error::Damaged("missing local header"))?;
            if block[4..30] != header[6..32] || block.get(30..30 + name_len) != Some(name) {
                return Err(Error::Damaged("local header disagrees with directory"));
            }
            let start = 30 + name_len + short(block, 28);
            let end = start.checked_add(word(header, 20) as usize).filter(|&n| n <= block.len()).ok_or(Error::Damaged("stream cut short"))?;
            entries.push(Entry { path, packed: pos + start..pos + end, size: word(header, 24) as usize, crc: word(header, 16) });
        }
        Ok(Self { bytes: local.to_vec(), entries })
    }

    pub(crate) fn streams(&self) -> impl Iterator<Item = (&str, u64)> {
        self.entries.iter().map(|e| (e.path.as_str(), e.packed.len() as u64))
    }

    fn entry(&self, path: &str) -> Result<&Entry, Error> {
        self.entries.iter().find(|e| e.path == path).ok_or_else(|| Error::MissingStream(path.into()))
    }

    pub(crate) fn raw(&self, path: &str) -> Result<Vec<u8>, Error> {
        Ok(self.bytes[self.entry(path)?.packed.clone()].to_vec())
    }

    pub(crate) fn content(&self, path: &str) -> Result<Vec<u8>, Error> {
        let entry = self.entry(path)?;
        if entry.size > zlb::MAX_CONTENT {
            return Err(Error::Compression("content too large"));
        }
        let mut out = Vec::new();
        let mut decoder = DeflateDecoder::new(&self.bytes[entry.packed.clone()]);
        decoder.by_ref().take(entry.size as u64 + 1).read_to_end(&mut out).map_err(|_| Error::Compression("invalid DEFLATE stream"))?;
        if out.len() != entry.size || decoder.total_in() != entry.packed.len() as u64 {
            return Err(Error::Compression("stream size mismatch"));
        }
        let mut crc = Crc::new();
        crc.update(&out);
        if crc.sum() != entry.crc {
            return Err(Error::Damaged("stream checksum mismatch"));
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use crate::Document;

    #[test]
    fn reads_only_indexed_streams_and_verifies_content() {
        let name = b"Contents/Test".map(|b| b.rotate_left(4));
        // A raw DEFLATE block containing "abc".
        let packed = [0x4b, 0x4c, 0x4a, 0x06, 0x00];
        let mut local = [0; 30];
        local[8] = 8;
        local[14..18].copy_from_slice(&0x352441c2u32.to_le_bytes());
        local[18] = packed.len() as u8;
        local[22] = 3;
        local[26] = name.len() as u8;

        let mut file = vec![1, 2, 3, 4, 0, 0, 0, 4];
        file.extend(local);
        file.extend(name);
        let payload = file.len();
        file.extend(packed);
        let directory = file.len();
        let mut entry = [0; 46];
        entry[6..32].copy_from_slice(&local[4..]);
        file.extend(entry);
        file.extend(name);
        file.extend(entry); // unused padding
        let mut footer = [0; 22];
        footer[8] = 1;
        footer[10] = 1;
        footer[12] = (file.len() - directory) as u8;
        footer[16] = (directory - 8) as u8;
        file.extend(footer);
        file.extend([7; 50]);

        let doc = Document::open(&file).unwrap();
        assert_eq!(doc.streams().collect::<Vec<_>>(), [("Contents/Test", 5)]);
        assert_eq!(doc.content("Contents/Test").unwrap(), b"abc");
        file[payload + 1] ^= 1;
        assert!(Document::open(&file).unwrap().content("Contents/Test").is_err());
        file[directory + 42..directory + 46].fill(0xff);
        assert!(Document::open(&file).is_err());
    }
}
