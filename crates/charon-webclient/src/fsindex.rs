//! Parser for `WebClient.fsindex.txt`.
//!
//! Format: header `rbxfsindex 1\n`, then lines of `<prefix-len>\t<suffix>\t<size>\n`.
//! Paths are front-coded: each one reuses `prefix-len` bytes of the previous path.

const HEADER: &[u8] = b"rbxfsindex 1\n";

/// One asset in the index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FsIndexEntry {
    /// Path relative to the engine base URL.
    pub path: String,
    /// Size in bytes.
    pub size: u64,
}

/// Errors from [`parse_fsindex`].
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum FsIndexError {
    #[error("unsupported header")]
    Header,
    #[error("truncated line at byte {0}")]
    Truncated(usize),
    #[error("malformed line at byte {0}")]
    Malformed(usize),
}

/// Parse the raw bytes of `WebClient.fsindex.txt`.
pub fn parse_fsindex(data: &[u8]) -> Result<Vec<FsIndexEntry>, FsIndexError> {
    let mut rest = data.strip_prefix(HEADER).ok_or(FsIndexError::Header)?;
    let mut entries = Vec::new();
    let mut prev: Vec<u8> = Vec::new();

    while !rest.is_empty() {
        let line_start = data.len() - rest.len();
        let (prefix, after) = split_once(rest, b'\t').ok_or(FsIndexError::Truncated(line_start))?;
        let (suffix, after) =
            split_once(after, b'\t').ok_or(FsIndexError::Truncated(line_start))?;
        let (size, after) = split_once(after, b'\n').ok_or(FsIndexError::Truncated(line_start))?;
        rest = after;

        let malformed = || FsIndexError::Malformed(line_start);
        let prefix = parse_number(prefix).ok_or_else(malformed)?;
        let size = parse_number(size).ok_or_else(malformed)?;
        let prefix = usize::try_from(prefix).map_err(|_| malformed())?;
        if prefix > prev.len() || suffix.contains(&b'\n') {
            return Err(malformed());
        }

        prev.truncate(prefix);
        prev.extend_from_slice(suffix);
        let path = String::from_utf8(prev.clone()).map_err(|_| malformed())?;
        entries.push(FsIndexEntry { path, size });
    }
    Ok(entries)
}

fn split_once(s: &[u8], sep: u8) -> Option<(&[u8], &[u8])> {
    let i = s.iter().position(|&b| b == sep)?;
    Some((&s[..i], &s[i + 1..]))
}

fn parse_number(s: &[u8]) -> Option<u64> {
    if s.is_empty() || !s.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(s).ok()?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_front_coded_paths() {
        let data = b"rbxfsindex 1\n0\t/a/b/one.png\t10\n5\ttwo.png\t20\n3\tc.bin\t30\n";
        let entries = parse_fsindex(data).unwrap();
        let paths: Vec<_> = entries.iter().map(|e| e.path.as_str()).collect();
        assert_eq!(paths, ["/a/b/one.png", "/a/b/two.png", "/a/c.bin"]);
        assert_eq!(entries[2].size, 30);
    }

    #[test]
    fn rejects_bad_input() {
        assert_eq!(parse_fsindex(b"nope\n"), Err(FsIndexError::Header));
        assert_eq!(
            parse_fsindex(b"rbxfsindex 1\n0\tx"),
            Err(FsIndexError::Truncated(13))
        );
        assert_eq!(
            parse_fsindex(b"rbxfsindex 1\n5\tx\t1\n"),
            Err(FsIndexError::Malformed(13))
        );
    }

    /// Front-codes `entries` the way the CDN writes `WebClient.fsindex.txt`.
    fn encode(entries: &[(String, u64)]) -> Vec<u8> {
        let mut out = HEADER.to_vec();
        let mut prev = "";
        for (path, size) in entries {
            let shared = prev
                .char_indices()
                .zip(path.chars())
                .take_while(|((_, a), b)| a == b)
                .last()
                .map_or(0, |((i, c), _)| i + c.len_utf8());
            out.extend_from_slice(format!("{shared}\t{}\t{size}\n", &path[shared..]).as_bytes());
            prev = path;
        }
        out
    }

    proptest::proptest! {
        #[test]
        fn round_trips_any_index(
            entries in proptest::collection::vec(("(/[a-zé_]{1,4}){1,4}\\.[a-z]{1,3}", proptest::num::u64::ANY), 0..30)
        ) {
            let parsed = parse_fsindex(&encode(&entries)).unwrap();
            let back: Vec<_> = parsed.into_iter().map(|e| (e.path, e.size)).collect();
            proptest::prop_assert_eq!(back, entries);
        }

        #[test]
        fn never_panics(tail in proptest::collection::vec(proptest::prelude::any::<u8>(), 0..200)) {
            let mut data = HEADER.to_vec();
            data.extend(tail);
            let _ = parse_fsindex(&data);
        }
    }
}
