//! Resource inspection: size, range support, validators, filename.

use anyhow::{Result, bail};
use percent_encoding::percent_decode_str;
use reqwest::header::{CONTENT_DISPOSITION, CONTENT_RANGE, ETAG, LAST_MODIFIED, RANGE};
use reqwest::{Client, Response, StatusCode};

#[derive(Debug, Clone, PartialEq)]
pub struct Probe {
    pub size: Option<u64>,
    pub ranges: bool,
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    pub filename: String,
}

impl Probe {
    /// Validator for `If-Range`: a strong ETag, else Last-Modified.
    pub fn validator(etag: Option<&str>, last_modified: Option<&str>) -> Option<String> {
        etag.filter(|e| !e.starts_with("W/")).or(last_modified).map(str::to_owned)
    }
}

/// Probe with a one-byte range request. A `206` with a matching `Content-Range` is the only
/// thing trusted as range support; `Accept-Ranges` alone is not.
pub async fn probe(client: &Client, url: &str, headers: &reqwest::header::HeaderMap) -> Result<Probe> {
    let mut resp = client.get(url).headers(headers.clone()).header(RANGE, "bytes=0-0").send().await?;
    if resp.status() == StatusCode::RANGE_NOT_SATISFIABLE {
        // Empty resources reject every range; ask for the whole (empty) thing.
        resp = client.get(url).headers(headers.clone()).send().await?;
    }
    let (size, ranges) = match resp.status() {
        StatusCode::PARTIAL_CONTENT => match header(&resp, CONTENT_RANGE).as_deref().and_then(parse_content_range) {
            Some((0, 0, Some(total))) => (Some(total), true),
            _ => bail!("server sent a malformed Content-Range for bytes=0-0"),
        },
        s if s.is_success() => (resp.content_length(), false),
        s => bail!("server answered HTTP {s}"),
    };
    let probe = Probe {
        size,
        ranges,
        etag: header(&resp, ETAG),
        last_modified: header(&resp, LAST_MODIFIED),
        filename: filename(&resp),
    };
    if ranges {
        // Finish the 1-byte body so the warmed-up connection is reused by the first worker.
        while let Ok(Some(_)) = resp.chunk().await {}
    }
    Ok(probe)
}

pub fn header(resp: &Response, name: reqwest::header::HeaderName) -> Option<String> {
    resp.headers().get(name)?.to_str().ok().map(str::to_owned)
}

/// `bytes 0-99/1000` -> (0, 99, Some(1000)); `bytes 0-99/*` -> (0, 99, None).
pub fn parse_content_range(v: &str) -> Option<(u64, u64, Option<u64>)> {
    let (range, total) = v.trim().strip_prefix("bytes ")?.split_once('/')?;
    let (a, b) = range.split_once('-')?;
    let (a, b): (u64, u64) = (a.trim().parse().ok()?, b.trim().parse().ok()?);
    let total = if total.trim() == "*" { None } else { Some(total.trim().parse().ok()?) };
    (a <= b && total.is_none_or(|t| b < t)).then_some((a, b, total))
}

fn filename(resp: &Response) -> String {
    let from_cd = header(resp, CONTENT_DISPOSITION).and_then(|cd| {
        let star = cd.split(';').find_map(|p| p.trim().strip_prefix("filename*="));
        let plain = cd.split(';').find_map(|p| p.trim().strip_prefix("filename="));
        match (star, plain) {
            // RFC 5987: charset'lang'percent-encoded
            (Some(s), _) => s.splitn(3, '\'').nth(2).map(|v| percent_decode_str(v).decode_utf8_lossy().into_owned()),
            (None, Some(p)) => Some(p.trim_matches('"').to_owned()),
            _ => None,
        }
    });
    let from_url = || {
        let last = resp.url().path_segments()?.next_back()?;
        Some(percent_decode_str(last).decode_utf8_lossy().into_owned())
    };
    sanitize(&from_cd.or_else(from_url).unwrap_or_default())
}

/// Make a server-provided name safe as a single Windows/Unix path component.
pub fn sanitize(name: &str) -> String {
    let base = name.rsplit(['/', '\\']).next().unwrap_or("");
    let cleaned: String = base
        .chars()
        .map(|c| if c.is_control() || r#"<>:"/\|?*"#.contains(c) { '_' } else { c })
        .collect();
    let cleaned = cleaned.trim().trim_end_matches(['.', ' ']).chars().take(200).collect::<String>();
    let stem = cleaned.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.as_bytes()[3].is_ascii_digit());
    match cleaned.as_str() {
        "" | "." | ".." => "download".into(),
        _ if reserved => format!("_{cleaned}"),
        _ => cleaned,
    }
}

/// Split `size` bytes into `k` contiguous inclusive ranges covering every byte exactly once.
pub fn plan(size: u64, k: u64) -> Vec<(u64, u64)> {
    if size == 0 {
        return vec![];
    }
    let k = k.clamp(1, size);
    (0..k)
        .map(|i| {
            let at = |i: u64| (i as u128 * size as u128 / k as u128) as u64;
            (at(i), at(i + 1) - 1)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plan_covers_every_byte_once() {
        for (size, k) in [(1, 1), (1, 8), (10, 3), (1_000_003, 7), (u64::MAX / 2, 1000)] {
            let p = plan(size, k);
            assert_eq!(p[0].0, 0);
            assert_eq!(p.last().unwrap().1, size - 1);
            assert!(p.windows(2).all(|w| w[1].0 == w[0].1 + 1 && w[0].0 <= w[0].1));
        }
        assert!(plan(0, 4).is_empty());
    }

    #[test]
    fn content_range() {
        assert_eq!(parse_content_range("bytes 0-0/1234"), Some((0, 0, Some(1234))));
        assert_eq!(parse_content_range("bytes 10-19/*"), Some((10, 19, None)));
        assert_eq!(parse_content_range("bytes 5-4/10"), None);
        assert_eq!(parse_content_range("bytes 0-10/10"), None);
        assert_eq!(parse_content_range("items 0-1/2"), None);
    }

    #[test]
    fn sanitize_names() {
        assert_eq!(sanitize("../../etc/passwd"), "passwd");
        assert_eq!(sanitize(r"..\..\boot.ini"), "boot.ini");
        assert_eq!(sanitize("a<b>:c?.zip"), "a_b__c_.zip");
        assert_eq!(sanitize("CON.txt"), "_CON.txt");
        assert_eq!(sanitize("com1"), "_com1");
        assert_eq!(sanitize("file. . "), "file");
        assert_eq!(sanitize(".."), "download");
        assert_eq!(sanitize(""), "download");
    }
}
