//! Chapters embedded in `.m4b` / `.m4a` files: the Nero `chpl` box
//! (`moov/udta/chpl`), which ffmpeg, mp4chaps and most audiobook tools write.
//! QuickTime text-track chapters (Apple Books style) are NOT handled in v1; such a
//! file simply has no embedded chapters (one chapter per file).
//!
//! Layout of the `chpl` payload (after the 8-byte box header), all big-endian:
//! `version: u8`, `flags: [u8;3]`, then **if version == 1** four reserved bytes
//! (version 0 has none), `count: u8`, then `count` entries of
//! `start: u64` (units of 100 ns), `title_len: u8`, `title: [u8; title_len]` (UTF-8).
//!
//! Input is untrusted: every length is checked, nothing is allocated from a
//! claimed size, and a truncated box yields the chapters read so far.

use super::FileChapter;
use std::io::{Read, Seek, SeekFrom};

/// Ticks of the `chpl` start field per second (100 ns units).
const CHPL_TICKS_PER_SEC: u64 = 10_000_000;
/// Bytes of a plain box header (`size: u32` + `type: [u8; 4]`).
const BOX_HEADER_LEN: u64 = 8;

/// `moov` boxes larger than this are not read (16 MiB).
pub const MAX_MOOV_BYTES: u64 = 16 * 1024 * 1024;

/// Chapters of a `chpl` payload (without the box header). Titles: lossy UTF-8,
/// trimmed. `start_secs = start / 10_000_000` (integer division). Entries are
/// returned in file order, truncated payloads give the entries before the cut,
/// and a `count` larger than the data that follows is not an error.
pub fn parse_chpl(payload: &[u8]) -> Vec<FileChapter> {
    let mut out = Vec::new();
    let Some(&version) = payload.first() else {
        return out;
    };
    // version/flags (4 bytes), then 4 reserved bytes for version 1.
    let count_at = if version == 1 { 8 } else { 4 };
    let Some(&count) = payload.get(count_at) else {
        return out;
    };
    let mut rest = payload.get(count_at + 1..).unwrap_or_default();
    for _ in 0..count {
        let Some((start_bytes, after_start)) = rest.split_first_chunk::<8>() else {
            break;
        };
        let Some((&title_len, after_len)) = after_start.split_first() else {
            break;
        };
        let Some((title_bytes, after_title)) = after_len.split_at_checked(usize::from(title_len))
        else {
            break;
        };
        let start = u64::from_be_bytes(*start_bytes) / CHPL_TICKS_PER_SEC;
        out.push(FileChapter {
            title: String::from_utf8_lossy(title_bytes).trim().to_string(),
            start_secs: u32::try_from(start).unwrap_or(u32::MAX),
        });
        rest = after_title;
    }
    out
}

/// Finds the payload of the box at `path` (e.g. `[b"moov", b"udta", b"chpl"]`) inside
/// `data`, a sequence of ISO-BMFF boxes. Box header: `size: u32` (big-endian) +
/// `type: [u8;4]`; `size == 1` means a 64-bit size follows the type; `size == 0` means
/// "to the end of `data`". Boxes with a size smaller than their header or larger than
/// the remaining data end the search (`None`). The first matching box at each level wins.
pub fn find_box<'a>(data: &'a [u8], path: &[&[u8; 4]]) -> Option<&'a [u8]> {
    let (first, deeper) = path.split_first()?;
    let mut rest = data;
    loop {
        let (kind, payload, after) = split_box(rest)?;
        if kind == **first {
            return if deeper.is_empty() {
                Some(payload)
            } else {
                find_box(payload, deeper)
            };
        }
        rest = after;
    }
}

/// Splits the first box off `data`: `(type, payload, bytes after the box)`. `None` for a
/// missing/short header or a size that is smaller than the header or larger than `data`.
fn split_box(data: &[u8]) -> Option<([u8; 4], &[u8], &[u8])> {
    let (header, after_header) = data.split_first_chunk::<8>()?;
    let [s0, s1, s2, s3, k0, k1, k2, k3] = *header;
    let size32 = u32::from_be_bytes([s0, s1, s2, s3]);
    let kind = [k0, k1, k2, k3];
    let (header_len, size) = match size32 {
        0 => (8usize, data.len()),
        1 => {
            let (big, _) = after_header.split_first_chunk::<8>()?;
            (16usize, usize::try_from(u64::from_be_bytes(*big)).ok()?)
        }
        n => (8usize, usize::try_from(n).ok()?),
    };
    if size < header_len || size > data.len() {
        return None;
    }
    let payload = data.get(header_len..size)?;
    let after = data.get(size..)?;
    Some((kind, payload, after))
}

/// Reads the `moov` box of an MP4 stream by walking its top-level boxes (seeking over
/// `mdat`, never reading it). `Ok(None)` when there is no `moov` or it is larger than
/// [`MAX_MOOV_BYTES`]. The returned bytes are the `moov` PAYLOAD (header removed), so
/// `find_box(&payload, &[b"udta", b"chpl"])` continues from there.
pub fn read_moov<R: Read + Seek>(r: &mut R) -> std::io::Result<Option<Vec<u8>>> {
    let end = r.seek(SeekFrom::End(0))?;
    let mut pos: u64 = 0;
    loop {
        if end.saturating_sub(pos) < BOX_HEADER_LEN {
            return Ok(None);
        }
        r.seek(SeekFrom::Start(pos))?;
        let mut header = [0u8; 8];
        r.read_exact(&mut header)?;
        let [s0, s1, s2, s3, k0, k1, k2, k3] = header;
        let size32 = u32::from_be_bytes([s0, s1, s2, s3]);
        let kind = [k0, k1, k2, k3];
        let (header_len, size) = match size32 {
            0 => (BOX_HEADER_LEN, end - pos),
            1 => {
                if end - pos < 16 {
                    return Ok(None);
                }
                let mut big = [0u8; 8];
                r.read_exact(&mut big)?;
                (16, u64::from_be_bytes(big))
            }
            n => (BOX_HEADER_LEN, u64::from(n)),
        };
        if size < header_len || size > end - pos {
            return Ok(None);
        }
        if &kind == b"moov" {
            let payload_len = size - header_len;
            if payload_len > MAX_MOOV_BYTES {
                return Ok(None);
            }
            let mut buf = Vec::new();
            r.by_ref().take(payload_len).read_to_end(&mut buf)?;
            return Ok((buf.len() as u64 == payload_len).then_some(buf));
        }
        pos += size;
    }
}

/// Embedded chapters of the file at `path`; empty on any error or when there are none.
/// (`read_moov` + `find_box(["udta","chpl"])` + `parse_chpl`.)
pub fn read_mp4_chapters(path: &std::path::Path) -> Vec<FileChapter> {
    let Ok(file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let mut reader = std::io::BufReader::new(file);
    let Ok(Some(moov)) = read_moov(&mut reader) else {
        return Vec::new();
    };
    find_box(&moov, &[b"udta", b"chpl"])
        .map(parse_chpl)
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn chpl_v1(entries: &[(u64, &str)]) -> Vec<u8> {
        let mut v = vec![1, 0, 0, 0, 0, 0, 0, 0, entries.len() as u8];
        for (start, title) in entries {
            v.extend_from_slice(&start.to_be_bytes());
            v.push(title.len() as u8);
            v.extend_from_slice(title.as_bytes());
        }
        v
    }

    fn mp4_box(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut v = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
        v.extend_from_slice(kind);
        v.extend_from_slice(payload);
        v
    }

    fn sample_file() -> Vec<u8> {
        let chpl = mp4_box(
            b"chpl",
            &chpl_v1(&[(0, "Intro"), (600_000_000, "Part \u{e4}")]),
        );
        let udta = mp4_box(b"udta", &chpl);
        let mvhd = mp4_box(b"mvhd", &[0u8; 20]);
        let moov = mp4_box(b"moov", &[mvhd, udta].concat());
        let ftyp = mp4_box(b"ftyp", b"M4B \0\0\0\0M4B ");
        let mdat = mp4_box(b"mdat", &vec![0xAA; 4096]);
        [ftyp, mdat, moov].concat() // moov at the end, like a non-faststart file
    }

    // ---- parse_chpl ----------------------------------------------------------

    #[test]
    fn chpl_version_1() {
        let c = parse_chpl(&chpl_v1(&[
            (0, "Intro"),
            (600_000_000, "Chapter Two"),
            (36_000_000_000, "Three"),
        ]));
        assert_eq!(
            c,
            [
                FileChapter {
                    title: "Intro".into(),
                    start_secs: 0
                },
                FileChapter {
                    title: "Chapter Two".into(),
                    start_secs: 60
                },
                FileChapter {
                    title: "Three".into(),
                    start_secs: 3600
                },
            ]
        );
    }

    #[test]
    fn chpl_version_0_has_no_reserved_bytes() {
        let mut v = vec![0, 0, 0, 0, 1];
        v.extend_from_slice(&10_000_000u64.to_be_bytes());
        v.push(2);
        v.extend_from_slice(b"Hi");
        assert_eq!(
            parse_chpl(&v),
            [FileChapter {
                title: "Hi".into(),
                start_secs: 1
            }]
        );
    }

    #[test]
    fn chpl_utf8_titles_and_trimming() {
        let c = parse_chpl(&chpl_v1(&[(0, "  Caf\u{e9} \u{65e5}\u{672c}  ")]));
        assert_eq!(c[0].title, "Caf\u{e9} \u{65e5}\u{672c}");
    }

    #[test]
    fn chpl_truncated_gives_entries_before_the_cut() {
        let full = chpl_v1(&[(0, "One"), (10_000_000, "Two"), (20_000_000, "Three")]);
        let cut = &full[..full.len() - 3]; // inside the last title
        let c = parse_chpl(cut);
        assert_eq!(c.len(), 2);
        assert_eq!(c[1].title, "Two");
    }

    #[test]
    fn chpl_count_larger_than_data_is_fine() {
        let mut v = chpl_v1(&[(0, "Only")]);
        v[8] = 200; // claims 200 chapters
        assert_eq!(parse_chpl(&v).len(), 1);
    }

    #[test]
    fn chpl_garbage_is_empty() {
        assert!(parse_chpl(&[]).is_empty());
        assert!(parse_chpl(&[1]).is_empty());
        assert!(parse_chpl(&[1, 0, 0, 0, 0, 0, 0, 0]).is_empty());
        assert!(parse_chpl(&[1, 0, 0, 0, 0, 0, 0, 0, 0]).is_empty());
        assert!(parse_chpl(&[9; 64]).len() <= 255);
    }

    #[test]
    fn chpl_invalid_utf8_is_lossy() {
        let mut v = vec![1, 0, 0, 0, 0, 0, 0, 0, 1];
        v.extend_from_slice(&0u64.to_be_bytes());
        v.push(2);
        v.extend_from_slice(&[b'A', 0xFF]);
        let c = parse_chpl(&v);
        assert_eq!(c.len(), 1);
        assert!(c[0].title.starts_with('A'));
    }

    // ---- find_box ------------------------------------------------------------

    #[test]
    fn find_nested_box() {
        let file = sample_file();
        let moov = find_box(&file, &[b"moov"]).unwrap();
        let chpl = find_box(moov, &[b"udta", b"chpl"]).unwrap();
        assert_eq!(parse_chpl(chpl).len(), 2);
        assert_eq!(find_box(&file, &[b"moov", b"udta", b"chpl"]), Some(chpl));
        assert_eq!(find_box(&file, &[b"moov", b"trak"]), None);
        assert_eq!(find_box(&file, &[b"nope"]), None);
    }

    #[test]
    fn find_box_handles_64_bit_and_zero_sizes() {
        let inner = mp4_box(b"chpl", &chpl_v1(&[(0, "A")]));
        // 64-bit size header: size=1, type, u64 size
        let mut big = 1u32.to_be_bytes().to_vec();
        big.extend_from_slice(b"udta");
        big.extend_from_slice(&((inner.len() + 16) as u64).to_be_bytes());
        big.extend_from_slice(&inner);
        assert!(find_box(&big, &[b"udta", b"chpl"]).is_some());
        // size 0 = until the end
        let mut zero = 0u32.to_be_bytes().to_vec();
        zero.extend_from_slice(b"udta");
        zero.extend_from_slice(&inner);
        assert!(find_box(&zero, &[b"udta", b"chpl"]).is_some());
    }

    #[test]
    fn find_box_rejects_bad_sizes() {
        let mut bad = 4u32.to_be_bytes().to_vec(); // smaller than its own header
        bad.extend_from_slice(b"moov");
        assert_eq!(find_box(&bad, &[b"moov"]), None);
        let mut huge = 0xFFFF_FFF0u32.to_be_bytes().to_vec(); // larger than the data
        huge.extend_from_slice(b"moov");
        assert_eq!(find_box(&huge, &[b"moov"]), None);
        assert_eq!(find_box(&[], &[b"moov"]), None);
        assert_eq!(find_box(&[1, 2, 3], &[b"moov"]), None);
    }

    // ---- read_moov / read_mp4_chapters --------------------------------------

    #[test]
    fn read_moov_skips_mdat_and_returns_payload() {
        let file = sample_file();
        let moov = read_moov(&mut Cursor::new(&file)).unwrap().unwrap();
        let chpl = find_box(&moov, &[b"udta", b"chpl"]).unwrap();
        assert_eq!(parse_chpl(chpl)[1].title, "Part \u{e4}");
    }

    #[test]
    fn read_moov_without_moov_is_none() {
        let file = [mp4_box(b"ftyp", b"M4B "), mp4_box(b"mdat", &[0; 64])].concat();
        assert_eq!(read_moov(&mut Cursor::new(&file)).unwrap(), None);
        assert_eq!(read_moov(&mut Cursor::new(Vec::<u8>::new())).unwrap(), None);
    }

    #[test]
    fn read_moov_refuses_oversized_moov() {
        let mut v = (MAX_MOOV_BYTES as u32 + 100).to_be_bytes().to_vec();
        v.extend_from_slice(b"moov");
        v.extend_from_slice(&[0; 64]); // data ends long before the claimed size
        assert_eq!(read_moov(&mut Cursor::new(&v)).unwrap(), None);
    }

    #[test]
    fn read_mp4_chapters_from_a_real_file() {
        let dir = std::env::temp_dir().join(format!("kopuz-mp4-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("book.m4b");
        std::fs::write(&path, sample_file()).unwrap();
        let c = read_mp4_chapters(&path);
        assert_eq!(c.len(), 2);
        assert_eq!(c[1].start_secs, 60);
        assert!(read_mp4_chapters(&dir.join("missing.m4b")).is_empty());
        std::fs::write(dir.join("junk.m4b"), b"not an mp4 at all").unwrap();
        assert!(read_mp4_chapters(&dir.join("junk.m4b")).is_empty());
    }
}
