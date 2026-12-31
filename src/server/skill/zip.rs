//! A minimal, deterministic ZIP writer: STORE only (no compression), files only, UTF-8 names,
//! one fixed timestamp. Enough for the skill bundle (a few hundred KiB of Markdown) without a
//! dependency — the `zip` crate would pull in a compression stack this one archive does not need.
//!
//! Deterministic by construction: the caller hands a `BTreeMap` (entries sorted by name), every
//! entry carries the same DOS time (1980-01-01 00:00, the format's epoch), and nothing else
//! varies — the same input is the same bytes.

use std::collections::BTreeMap;

use anyhow::{Context, Result};

const LOCAL_HEADER: u32 = 0x0403_4b50;
const CENTRAL_HEADER: u32 = 0x0201_4b50;
const END_OF_CENTRAL_DIR: u32 = 0x0605_4b50;
/// 2.0: the version every unzip reads.
const VERSION_NEEDED: u16 = 20;
/// Made by Unix (3) with spec 2.0, so the external attributes below are Unix modes.
const VERSION_MADE_BY: u16 = (3 << 8) | 20;
/// General purpose bit 11: the name is UTF-8.
const FLAG_UTF8: u16 = 1 << 11;
const METHOD_STORE: u16 = 0;
const DOS_TIME: u16 = 0;
/// 1980-01-01: year 0 (since 1980) << 9 | month 1 << 5 | day 1.
const DOS_DATE: u16 = (1 << 5) | 1;
/// A regular file, `rw-r--r--`, in the high half of the external attributes.
const UNIX_FILE_MODE: u32 = 0o100_644 << 16;

/// CRC-32 (IEEE 802.3, reflected, polynomial `0xEDB88320`), as ZIP stores it.
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in data {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// The archive of `entries` (name → content), in name order.
pub fn write(entries: &BTreeMap<String, Vec<u8>>) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in entries {
        let offset = u32::try_from(out.len()).context("zip archive over 4 GiB")?;
        let name_len = u16::try_from(name.len()).context("zip entry name too long")?;
        let size = u32::try_from(data.len()).context("zip entry over 4 GiB")?;
        let crc = crc32(data);

        put32(&mut out, LOCAL_HEADER);
        put16(&mut out, VERSION_NEEDED);
        common_fields(&mut out, crc, size, name_len);
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);

        put32(&mut central, CENTRAL_HEADER);
        put16(&mut central, VERSION_MADE_BY);
        put16(&mut central, VERSION_NEEDED);
        common_fields(&mut central, crc, size, name_len);
        put16(&mut central, 0); // file comment length
        put16(&mut central, 0); // disk number start
        put16(&mut central, 0); // internal attributes
        put32(&mut central, UNIX_FILE_MODE);
        put32(&mut central, offset);
        central.extend_from_slice(name.as_bytes());
    }
    let count = u16::try_from(entries.len()).context("too many zip entries")?;
    let central_offset = u32::try_from(out.len()).context("zip archive over 4 GiB")?;
    let central_size = u32::try_from(central.len()).context("zip central directory too large")?;
    out.extend_from_slice(&central);

    put32(&mut out, END_OF_CENTRAL_DIR);
    put16(&mut out, 0); // this disk
    put16(&mut out, 0); // disk with the central directory
    put16(&mut out, count);
    put16(&mut out, count);
    put32(&mut out, central_size);
    put32(&mut out, central_offset);
    put16(&mut out, 0); // comment length
    Ok(out)
}

/// The fields a local and a central header share, from the flags to the extra-field length.
fn common_fields(out: &mut Vec<u8>, crc: u32, size: u32, name_len: u16) {
    put16(out, FLAG_UTF8);
    put16(out, METHOD_STORE);
    put16(out, DOS_TIME);
    put16(out, DOS_DATE);
    put32(out, crc);
    put32(out, size); // compressed size: stored
    put32(out, size);
    put16(out, name_len);
    put16(out, 0); // extra field length
}

fn put16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

/// Reads a STORE-only archive back through its central directory, checking every entry's CRC
/// against its data. Only the tests read archives (this module's and the skill route's
/// integration test); it is public for the latter.
pub fn read(zip: &[u8]) -> Result<BTreeMap<String, Vec<u8>>> {
    use anyhow::ensure;

    let u16_at = |at: usize| -> Result<u16> {
        let b = zip.get(at..at + 2).context("truncated")?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    };
    let u32_at = |at: usize| -> Result<u32> {
        let b = zip.get(at..at + 4).context("truncated")?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    let eocd = zip.len().checked_sub(22).context("no end record")?;
    ensure!(u32_at(eocd)? == END_OF_CENTRAL_DIR, "no end record");
    let count = usize::from(u16_at(eocd + 10)?);
    let mut at = u32_at(eocd + 16)? as usize;
    let mut out = BTreeMap::new();
    for _ in 0..count {
        ensure!(u32_at(at)? == CENTRAL_HEADER, "bad central header");
        ensure!(u16_at(at + 10)? == METHOD_STORE, "not stored");
        let crc = u32_at(at + 16)?;
        let size = u32_at(at + 24)? as usize;
        let name_len = usize::from(u16_at(at + 28)?);
        let local = u32_at(at + 42)? as usize;
        let name = std::str::from_utf8(zip.get(at + 46..at + 46 + name_len).context("name")?)?;
        ensure!(u32_at(local)? == LOCAL_HEADER, "bad local header");
        ensure!(u32_at(local + 14)? == crc, "local and central CRC differ");
        let start =
            local + 30 + usize::from(u16_at(local + 26)?) + usize::from(u16_at(local + 28)?);
        let data = zip.get(start..start + size).context("data")?;
        ensure!(crc32(data) == crc, "{name}: CRC mismatch");
        out.insert(name.to_owned(), data.to_vec());
        at += 46 + name_len;
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc32_matches_the_standard_check_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
    }

    #[test]
    fn an_archive_reads_back_and_is_byte_stable() -> Result<()> {
        let entries: BTreeMap<String, Vec<u8>> = [
            ("b/second.md".to_owned(), "zweite — ž".as_bytes().to_vec()),
            ("a/first.md".to_owned(), b"first".to_vec()),
            ("empty".to_owned(), Vec::new()),
        ]
        .into_iter()
        .collect();
        let zip = write(&entries)?;
        assert_eq!(read(&zip)?, entries);
        assert_eq!(write(&entries)?, zip);
        // Entries are laid out in name order.
        assert_eq!(&zip[30..40], b"a/first.md");
        Ok(())
    }

    #[test]
    fn an_empty_archive_is_just_the_end_record() -> Result<()> {
        let zip = write(&BTreeMap::new())?;
        assert_eq!(zip.len(), 22);
        assert!(read(&zip)?.is_empty());
        Ok(())
    }
}
