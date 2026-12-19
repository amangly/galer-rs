use crate::now_ms;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::cmp::Ordering;
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Default GitHub repository queried for official GALER desktop releases.
pub const DEFAULT_RELEASE_REPO: &str = "amangly/galer-rs";

/// Metadata for an available newer GitHub Release.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AvailableRelease {
    pub current_version: String,
    pub latest_version: String,
    pub release_name: String,
    pub release_notes: String,
    pub release_url: String,
    pub installer_url: String,
    pub installer_name: String,
    pub installer_sha256: Option<String>,
    pub portable_url: Option<String>,
    pub published_at: String,
}

/// Lifecycle state for the T3-style desktop auto-updater.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    UpToDate {
        current_version: String,
        checked_at_ms: i64,
    },
    Available(AvailableRelease),
    Downloading {
        latest_version: String,
        downloaded_bytes: u64,
        total_bytes: Option<u64>,
    },
    ReadyToInstall {
        latest_version: String,
        installer_path: PathBuf,
        sha256_verified: bool,
    },
    Error(String),
}

// ---------------------------------------------------------------------------
// Pure-Rust FIPS 180-4 SHA-256 (zero external deps, #![forbid(unsafe_code)])
// ---------------------------------------------------------------------------

const SHA256_K: [u32; 64] = [
    0x428a_2f98, 0x7137_4491, 0xb5c0_fbcf, 0xe9b5_dba5, 0x3956_c25b, 0x59f1_11f1, 0x923f_82a4,
    0xab1c_5ed5, 0xd807_aa98, 0x1283_5b01, 0x2431_85be, 0x550c_7dc3, 0x72be_5d74, 0x80de_b1fe,
    0x9bdc_06a7, 0xc19b_f174, 0xe49b_69c1, 0xefbe_4786, 0x0fc1_9dc6, 0x240c_a1cc, 0x2de9_2c6f,
    0x4a74_84aa, 0x5cb0_a9dc, 0x76f9_88da, 0x983e_5152, 0xa831_c66d, 0xb003_27c8, 0xbf59_7fc7,
    0xc6e0_0bf3, 0xd5a7_9147, 0x06ca_6351, 0x1429_2967, 0x27b7_0a85, 0x2e1b_2138, 0x4d2c_6dfc,
    0x5338_0d13, 0x650a_7354, 0x766a_0abb, 0x81c2_c92e, 0x9272_2c85, 0xa2bf_e8a1, 0xa81a_664b,
    0xc24b_8b70, 0xc76c_51a3, 0xd192_e819, 0xd699_0624, 0xf40e_3585, 0x106a_a070, 0x19a4_c116,
    0x1e37_6c08, 0x2748_774c, 0x34b0_bcb5, 0x391c_0cb3, 0x4ed8_aa4a, 0x5b9c_ca4f, 0x682e_6ff3,
    0x748f_82ee, 0x78a5_636f, 0x84c8_7814, 0x8cc7_0208, 0x90be_fffa, 0xa450_6ceb, 0xbef9_a3f7,
    0xc671_78f2,
];

/// Streaming pure-Rust SHA-256 hasher (FIPS 180-4).
#[derive(Debug, Clone)]
pub struct Sha256Hasher {
    state: [u32; 8],
    buffer: [u8; 64],
    buf_len: usize,
    total_bits: u64,
}

impl Default for Sha256Hasher {
    fn default() -> Self {
        Self::new()
    }
}

impl Sha256Hasher {
    pub fn new() -> Self {
        Self {
            state: [
                0x6a09_e667,
                0xbb67_ae85,
                0x3c6e_f372,
                0xa54f_f53a,
                0x510e_527f,
                0x9b05_688c,
                0x1f83_d9ab,
                0x5be0_cd19,
            ],
            buffer: [0_u8; 64],
            buf_len: 0,
            total_bits: 0,
        }
    }

    pub fn update(&mut self, data: &[u8]) {
        for &byte in data {
            if let Some(slot) = self.buffer.get_mut(self.buf_len) {
                *slot = byte;
            }
            self.buf_len = self.buf_len.saturating_add(1);
            self.total_bits = self.total_bits.wrapping_add(8);
            if self.buf_len == 64 {
                let block = self.buffer;
                self.compress(&block);
                self.buf_len = 0;
            }
        }
    }

    fn compress(&mut self, block: &[u8; 64]) {
        let mut w = [0_u32; 64];
        for i in 0..16_usize {
            let base = i.saturating_mul(4);
            let b0 = block.get(base).copied().unwrap_or(0);
            let b1 = block.get(base + 1).copied().unwrap_or(0);
            let b2 = block.get(base + 2).copied().unwrap_or(0);
            let b3 = block.get(base + 3).copied().unwrap_or(0);
            if let Some(slot) = w.get_mut(i) {
                *slot = u32::from_be_bytes([b0, b1, b2, b3]);
            }
        }
        for i in 16..64_usize {
            let w15 = w.get(i - 15).copied().unwrap_or(0);
            let w2 = w.get(i - 2).copied().unwrap_or(0);
            let w16 = w.get(i - 16).copied().unwrap_or(0);
            let w7 = w.get(i - 7).copied().unwrap_or(0);
            let s0 = w15.rotate_right(7) ^ w15.rotate_right(18) ^ (w15 >> 3);
            let s1 = w2.rotate_right(17) ^ w2.rotate_right(19) ^ (w2 >> 10);
            if let Some(slot) = w.get_mut(i) {
                *slot = w16
                    .wrapping_add(s0)
                    .wrapping_add(w7)
                    .wrapping_add(s1);
            }
        }

        let mut a = self.state.first().copied().unwrap_or(0);
        let mut b = self.state.get(1).copied().unwrap_or(0);
        let mut c = self.state.get(2).copied().unwrap_or(0);
        let mut d = self.state.get(3).copied().unwrap_or(0);
        let mut e = self.state.get(4).copied().unwrap_or(0);
        let mut f = self.state.get(5).copied().unwrap_or(0);
        let mut g = self.state.get(6).copied().unwrap_or(0);
        let mut h = self.state.get(7).copied().unwrap_or(0);

        for i in 0..64_usize {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let ki = SHA256_K.get(i).copied().unwrap_or(0);
            let wi = w.get(i).copied().unwrap_or(0);
            let temp1 = h
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(ki)
                .wrapping_add(wi);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let temp2 = s0.wrapping_add(maj);

            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(temp1);
            d = c;
            c = b;
            b = a;
            a = temp1.wrapping_add(temp2);
        }

        let deltas = [a, b, c, d, e, f, g, h];
        for (dst, add) in self.state.iter_mut().zip(deltas) {
            *dst = dst.wrapping_add(add);
        }
    }

    pub fn finalize(mut self) -> [u8; 32] {
        let total_bits = self.total_bits;
        self.update(&[0x80]);
        while self.buf_len != 56 {
            self.update(&[0x00]);
        }
        let len_bytes = total_bits.to_be_bytes();
        self.update(&len_bytes);

        let mut out = [0_u8; 32];
        for (idx, word) in self.state.iter().enumerate() {
            let bytes = word.to_be_bytes();
            for (j, byte) in bytes.into_iter().enumerate() {
                if let Some(slot) = out.get_mut(idx.saturating_mul(4).saturating_add(j)) {
                    *slot = byte;
                }
            }
        }
        out
    }

    pub fn finalize_hex(self) -> String {
        bytes_to_hex(&self.finalize())
    }
}

fn bytes_to_hex(bytes: &[u8]) -> String {
    const HEX: [u8; 16] = *b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len().saturating_mul(2));
    for &b in bytes {
        let hi = usize::from(b >> 4);
        let lo = usize::from(b & 0x0f);
        out.push(char::from(HEX.get(hi).copied().unwrap_or(b'0')));
        out.push(char::from(HEX.get(lo).copied().unwrap_or(b'0')));
    }
    out
}

/// Computes lowercase hex SHA-256 digest of a byte slice.
pub fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256Hasher::new();
    hasher.update(data);
    hasher.finalize_hex()
}

/// Streams a file in 64 KiB chunks and returns its lowercase hex SHA-256 digest.
pub fn sha256_file_hex(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|e| format!("open {} failed: {e}", path.display()))?;
    let mut hasher = Sha256Hasher::new();
    let mut buf = [0_u8; 65_536];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("read {} failed: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        if let Some(chunk) = buf.get(..n) {
            hasher.update(chunk);
        }
    }
    Ok(hasher.finalize_hex())
}

// ---------------------------------------------------------------------------
// SemVer 2.0.0 comparison (handles `v` prefix & pre-release identifiers)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedSemver {
    major: u64,
    minor: u64,
    patch: u64,
    prerelease: Vec<String>,
}

fn parse_semver(raw: &str) -> Option<ParsedSemver> {
    let trimmed = raw.trim();
    let no_v = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    let no_build = no_v.split('+').next().unwrap_or(no_v);
    let (core, pre_opt) = match no_build.split_once('-') {
        Some((c, p)) => (c, Some(p)),
        None => (no_build, None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u64>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u64>().ok()?;
    let prerelease = match pre_opt {
        Some(p) if !p.trim().is_empty() => p.split('.').map(str::to_owned).collect(),
        _ => Vec::new(),
    };
    Some(ParsedSemver {
        major,
        minor,
        patch,
        prerelease,
    })
}

fn compare_semver(a: &ParsedSemver, b: &ParsedSemver) -> Ordering {
    match a
        .major
        .cmp(&b.major)
        .then_with(|| a.minor.cmp(&b.minor))
        .then_with(|| a.patch.cmp(&b.patch))
    {
        Ordering::Equal => match (a.prerelease.is_empty(), b.prerelease.is_empty()) {
            (true, true) => Ordering::Equal,
            (true, false) => Ordering::Greater,
            (false, true) => Ordering::Less,
            (false, false) => {
                let len = a.prerelease.len().max(b.prerelease.len());
                for idx in 0..len {
                    match (a.prerelease.get(idx), b.prerelease.get(idx)) {
                        (None, Some(_)) => return Ordering::Less,
                        (Some(_), None) => return Ordering::Greater,
                        (Some(pa), Some(pb)) => {
                            let ord = match (pa.parse::<u64>(), pb.parse::<u64>()) {
                                (Ok(na), Ok(nb)) => na.cmp(&nb),
                                (Ok(_), Err(_)) => Ordering::Less,
                                (Err(_), Ok(_)) => Ordering::Greater,
                                (Err(_), Err(_)) => pa.cmp(pb),
                            };
                            if ord != Ordering::Equal {
                                return ord;
                            }
                        }
                        (None, None) => break,
                    }
                }
                Ordering::Equal
            }
        },
        other => other,
    }
}

/// Returns `true` strictly when `latest` is a higher SemVer 2.0.0 version than `current`.
pub fn is_version_newer(latest: &str, current: &str) -> bool {
    match (parse_semver(latest), parse_semver(current)) {
        (Some(l), Some(c)) => compare_semver(&l, &c) == Ordering::Greater,
        _ => false,
    }
}

// ---------------------------------------------------------------------------
// GitHub Release & SHA256SUMS.txt Parsing
// ---------------------------------------------------------------------------

/// Parses a standard `SHA256SUMS.txt` file and extracts the 64-char hex digest matching
/// `target_filename` (ignoring leading `./`, path prefixes, or `*` binary-mode prefix).
pub fn parse_sha256sums(contents: &str, target_filename: &str) -> Option<String> {
    let needle = target_filename.trim();
    if needle.is_empty() {
        return None;
    }
    for line in contents.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut parts = trimmed.splitn(2, char::is_whitespace);
        let hash = parts.next()?.trim();
        let raw_name = parts.next()?.trim().trim_start_matches('*').trim();
        if hash.len() != 64 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            continue;
        }
        let basename = Path::new(raw_name)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(raw_name);
        if basename.eq_ignore_ascii_case(needle) || raw_name.eq_ignore_ascii_case(needle) {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

fn find_sha256sums_url_for_target(payload: &Value, target_os: &str) -> Option<String> {
    let assets = payload.get("assets")?.as_array()?;
    let mut generic_url: Option<String> = None;
    for asset in assets {
        let name = asset.get("name").and_then(Value::as_str).unwrap_or("");
        let Some(url) = asset
            .get("browser_download_url")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
        else {
            continue;
        };
        if target_os == "macos" && name.eq_ignore_ascii_case("SHA256SUMS-macos.txt") {
            return Some(url.to_owned());
        }
        if name.eq_ignore_ascii_case("SHA256SUMS.txt") || name.eq_ignore_ascii_case("SHA256SUMS") {
            generic_url = Some(url.to_owned());
        }
    }
    generic_url
}

fn find_sha256sums_url(payload: &Value) -> Option<String> {
    find_sha256sums_url_for_target(payload, std::env::consts::OS)
}

fn is_preferred_windows_installer(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.starts_with("galer-setup-") && lower.ends_with("-x64.exe")
}

fn macos_dmg_priority(name: &str, target_arch: &str) -> Option<u8> {
    let lower = name.to_ascii_lowercase();
    if !lower.ends_with(".dmg") {
        return None;
    }
    if target_arch == "aarch64"
        && (lower.contains("macos-arm64") || lower.contains("macos-aarch64"))
    {
        return Some(3);
    }
    if target_arch == "x86_64"
        && (lower.contains("macos-x64") || lower.contains("macos-x86_64"))
    {
        return Some(3);
    }
    if lower.contains("macos-universal") {
        return Some(2);
    }
    Some(1)
}

/// Platform-parameterized parser for a GitHub `/releases/latest` JSON payload.
/// On Windows selects `GALER-Setup-*-x64.exe` (with `.exe` fallback); on macOS selects
/// `GALER-*-macos-<arch>.dmg`, `GALER-*-macos-universal.dmg`, or fallback `.dmg`.
pub fn parse_github_release_json_for_target(
    payload: &Value,
    current_version: &str,
    sha256sums_text: Option<&str>,
    target_os: &str,
    target_arch: &str,
) -> Result<Option<AvailableRelease>, String> {
    let tag_name = payload
        .get("tag_name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "GitHub release payload missing tag_name".to_owned())?;
    let latest_version = tag_name
        .strip_prefix('v')
        .or_else(|| tag_name.strip_prefix('V'))
        .unwrap_or(tag_name)
        .to_owned();
    let clean_current = current_version
        .trim()
        .strip_prefix('v')
        .or_else(|| current_version.trim().strip_prefix('V'))
        .unwrap_or(current_version.trim())
        .to_owned();

    if !is_version_newer(&latest_version, &clean_current) {
        return Ok(None);
    }

    let release_name = payload
        .get("name")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(tag_name)
        .to_owned();
    let release_notes = payload
        .get("body")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned();
    let release_url = payload
        .get("html_url")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned();
    let published_at = payload
        .get("published_at")
        .and_then(Value::as_str)
        .unwrap_or("")
        .trim()
        .to_owned();

    let assets = payload
        .get("assets")
        .and_then(Value::as_array)
        .ok_or_else(|| "GitHub release payload missing assets array".to_owned())?;

    let (installer_name, installer_url, portable_url) = if target_os == "macos" {
        let mut best_dmg: Option<(u8, String, String)> = None;
        let mut fallback_zip: Option<String> = None;
        for asset in assets {
            let Some(name) = asset
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let Some(url) = asset
                .get("browser_download_url")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            if let Some(prio) = macos_dmg_priority(name, target_arch) {
                if best_dmg.as_ref().is_none_or(|(best_p, _, _)| prio > *best_p) {
                    best_dmg = Some((prio, name.to_owned(), url.to_owned()));
                }
            } else if name.to_ascii_lowercase().contains("macos")
                && name.to_ascii_lowercase().ends_with(".zip")
                && fallback_zip.is_none()
            {
                fallback_zip = Some(url.to_owned());
            }
        }
        let (_, name, url) = best_dmg.ok_or_else(|| {
            format!(
                "Release v{latest_version} does not contain a macOS disk image asset (GALER-*-macos-*.dmg)"
            )
        })?;
        (name, url, fallback_zip)
    } else {
        let mut preferred_installer: Option<(String, String)> = None;
        let mut fallback_exe: Option<(String, String)> = None;
        let mut portable: Option<String> = None;

        for asset in assets {
            let Some(name) = asset
                .get("name")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            let Some(url) = asset
                .get("browser_download_url")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            else {
                continue;
            };
            if is_preferred_windows_installer(name) {
                preferred_installer = Some((name.to_owned(), url.to_owned()));
            } else if name.to_ascii_lowercase().ends_with(".exe") && fallback_exe.is_none() {
                fallback_exe = Some((name.to_owned(), url.to_owned()));
            } else if name.to_ascii_lowercase().ends_with(".zip") && portable.is_none() {
                portable = Some(url.to_owned());
            }
        }

        let (name, url) = preferred_installer
            .or(fallback_exe)
            .ok_or_else(|| {
                format!(
                    "Release v{latest_version} does not contain a Windows installer asset (GALER-Setup-*-x64.exe)"
                )
            })?;
        (name, url, portable)
    };

    let installer_sha256 =
        sha256sums_text.and_then(|sums| parse_sha256sums(sums, &installer_name));

    Ok(Some(AvailableRelease {
        current_version: clean_current,
        latest_version,
        release_name,
        release_notes,
        release_url,
        installer_url,
        installer_name,
        installer_sha256,
        portable_url,
        published_at,
    }))
}

/// Pure parser for a GitHub `/releases/latest` JSON payload for the current OS & architecture.
/// Returns `Ok(Some(AvailableRelease))` if newer than `current_version`, `Ok(None)` if up to date.
pub fn parse_github_release_json(
    payload: &Value,
    current_version: &str,
    sha256sums_text: Option<&str>,
) -> Result<Option<AvailableRelease>, String> {
    parse_github_release_json_for_target(
        payload,
        current_version,
        sha256sums_text,
        std::env::consts::OS,
        std::env::consts::ARCH,
    )
}

/// Returns the default persistent updates cache directory:
/// - Windows: `%APPDATA%\GALER\updates`
/// - macOS: `~/Library/Application Support/GALER/updates`
/// - Linux/other Unix: `$XDG_DATA_HOME/galer/updates` (or `~/.local/share/galer/updates`)
pub fn default_updates_dir() -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        if let Ok(appdata) = std::env::var("APPDATA")
            && !appdata.trim().is_empty()
        {
            return PathBuf::from(appdata.trim()).join("GALER").join("updates");
        }
        if let Ok(local) = std::env::var("LOCALAPPDATA")
            && !local.trim().is_empty()
        {
            return PathBuf::from(local.trim()).join("GALER").join("updates");
        }
        std::env::temp_dir().join("GALER").join("updates")
    }
    #[cfg(target_os = "macos")]
    {
        if let Ok(home) = std::env::var("HOME")
            && !home.trim().is_empty()
        {
            return PathBuf::from(home.trim())
                .join("Library")
                .join("Application Support")
                .join("GALER")
                .join("updates");
        }
        std::env::temp_dir().join("GALER").join("updates")
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        if let Ok(xdg) = std::env::var("XDG_DATA_HOME")
            && !xdg.trim().is_empty()
        {
            return PathBuf::from(xdg.trim()).join("galer").join("updates");
        }
        if let Ok(home) = std::env::var("HOME")
            && !home.trim().is_empty()
        {
            return PathBuf::from(home.trim())
                .join(".local")
                .join("share")
                .join("galer")
                .join("updates");
        }
        std::env::temp_dir().join("galer").join("updates")
    }
}

fn updater_http_agent(current_version: &str, timeout_secs: u64) -> ureq::Agent {
    let dur = Duration::from_secs(timeout_secs.max(1));
    ureq::AgentBuilder::new()
        .timeout_connect(dur)
        .timeout_read(dur)
        .user_agent(&format!("GALER/{current_version}"))
        .build()
}

/// Extracts a valid release tag (e.g. `"v0.1.3"`) from a GitHub `/releases/tag/<tag>`
/// redirect URL, ignoring query parameters, fragments, and trailing slashes.
pub fn parse_redirect_release_tag(final_url: &str) -> Option<String> {
    let stripped = final_url
        .trim()
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .trim_end_matches('/');
    let marker = "/releases/tag/";
    let idx = stripped.find(marker)?;
    let tail = stripped.get(idx.saturating_add(marker.len())..)?;
    let tag = tail.split('/').next()?.trim();
    if tag.is_empty() || tag.contains("..") || parse_semver(tag).is_none() {
        return None;
    }
    Some(tag.to_owned())
}

/// Builds a fallback [`AvailableRelease`] directly from a GitHub release tag when
/// `api.github.com` returns HTTP 403/429 rate-limit responses.
fn build_fallback_release_for_target(
    repo_clean: &str,
    tag_name: &str,
    clean_current: &str,
    sha256sums_text: Option<&str>,
    target_os: &str,
    target_arch: &str,
) -> Option<AvailableRelease> {
    let latest_version = tag_name
        .strip_prefix('v')
        .or_else(|| tag_name.strip_prefix('V'))
        .unwrap_or(tag_name)
        .to_owned();
    if !is_version_newer(&latest_version, clean_current) {
        return None;
    }

    let dl_base = format!("https://github.com/{repo_clean}/releases/download/{tag_name}");
    let release_url = format!("https://github.com/{repo_clean}/releases/tag/{tag_name}");

    let (installer_name, installer_url, portable_url) = if target_os == "macos" {
        let arch_label = match target_arch {
            "aarch64" => "arm64",
            "x86_64" => "x64",
            _ => "universal",
        };
        let arch_name = format!("GALER-{latest_version}-macos-{arch_label}.dmg");
        let universal_name = format!("GALER-{latest_version}-macos-universal.dmg");
        let chosen_name = match sha256sums_text {
            Some(sums)
                if parse_sha256sums(sums, &arch_name).is_none()
                    && parse_sha256sums(sums, &universal_name).is_some() =>
            {
                universal_name
            }
            _ => arch_name,
        };
        let url = format!("{dl_base}/{chosen_name}");
        (chosen_name, url, None)
    } else {
        let name = format!("GALER-Setup-{latest_version}-x64.exe");
        let url = format!("{dl_base}/{name}");
        let portable = Some(format!(
            "{dl_base}/GALER-{latest_version}-windows-x64-portable.zip"
        ));
        (name, url, portable)
    };

    let installer_sha256 =
        sha256sums_text.and_then(|sums| parse_sha256sums(sums, &installer_name));

    Some(AvailableRelease {
        current_version: clean_current.to_owned(),
        latest_version: latest_version.clone(),
        release_name: format!("GALER v{latest_version}"),
        release_notes: format!(
            "GALER v{latest_version} is available on GitHub Releases (discovered via direct release redirect)."
        ),
        release_url,
        installer_url,
        installer_name,
        installer_sha256,
        portable_url,
        published_at: String::new(),
    })
}

fn check_github_release_via_redirect_fallback(
    agent: &ureq::Agent,
    repo_clean: &str,
    clean_current: &str,
) -> UpdateStatus {
    let web_latest = format!("https://github.com/{repo_clean}/releases/latest");
    let resp = match agent.get(&web_latest).call() {
        Ok(r) => r,
        Err(ureq::Error::Status(404, _)) => {
            return UpdateStatus::UpToDate {
                current_version: clean_current.to_owned(),
                checked_at_ms: now_ms(),
            };
        }
        Err(err) => {
            return UpdateStatus::Error(format!("Update check fallback failed: {err}"));
        }
    };

    let final_url = resp.get_url().to_owned();
    let Some(tag_name) = parse_redirect_release_tag(&final_url) else {
        return UpdateStatus::UpToDate {
            current_version: clean_current.to_owned(),
            checked_at_ms: now_ms(),
        };
    };

    let latest_version = tag_name
        .strip_prefix('v')
        .or_else(|| tag_name.strip_prefix('V'))
        .unwrap_or(&tag_name);
    if !is_version_newer(latest_version, clean_current) {
        return UpdateStatus::UpToDate {
            current_version: clean_current.to_owned(),
            checked_at_ms: now_ms(),
        };
    }

    let dl_base = format!("https://github.com/{repo_clean}/releases/download/{tag_name}");
    let sums_candidates: [&str; 2] = if std::env::consts::OS == "macos" {
        ["SHA256SUMS-macos.txt", "SHA256SUMS.txt"]
    } else {
        ["SHA256SUMS.txt", "SHA256SUMS-macos.txt"]
    };
    let sums_text = sums_candidates.iter().find_map(|fname| {
        let sums_url = format!("{dl_base}/{fname}");
        agent
            .get(&sums_url)
            .call()
            .ok()
            .and_then(|r| r.into_string().ok())
    });

    match build_fallback_release_for_target(
        repo_clean,
        &tag_name,
        clean_current,
        sums_text.as_deref(),
        std::env::consts::OS,
        std::env::consts::ARCH,
    ) {
        Some(release) => UpdateStatus::Available(release),
        None => UpdateStatus::UpToDate {
            current_version: clean_current.to_owned(),
            checked_at_ms: now_ms(),
        },
    }
}

/// Checks GitHub Releases (`https://api.github.com/repos/{repo}/releases/latest`) for an update
/// newer than `current_version`. Automatically fetches `SHA256SUMS.txt` when attached, and falls
/// back cleanly to `https://github.com/{repo}/releases/latest` redirect parsing on HTTP 403/429
/// API rate-limit responses.
pub fn check_github_release(repo: &str, current_version: &str) -> UpdateStatus {
    let repo_clean = repo.trim().trim_matches('/');
    if repo_clean.is_empty() {
        return UpdateStatus::Error("release repository cannot be empty".to_owned());
    }
    let clean_current = current_version
        .trim()
        .strip_prefix('v')
        .or_else(|| current_version.trim().strip_prefix('V'))
        .unwrap_or(current_version.trim())
        .to_owned();
    let agent = updater_http_agent(&clean_current, 10);
    let url = format!("https://api.github.com/repos/{repo_clean}/releases/latest");
    let resp = match agent
        .get(&url)
        .set("Accept", "application/vnd.github+json")
        .call()
    {
        Ok(r) => r,
        Err(ureq::Error::Status(404, _)) => {
            return UpdateStatus::UpToDate {
                current_version: clean_current,
                checked_at_ms: now_ms(),
            };
        }
        Err(ureq::Error::Status(403 | 429, _)) => {
            return check_github_release_via_redirect_fallback(&agent, repo_clean, &clean_current);
        }
        Err(err) => {
            return UpdateStatus::Error(format!("Update check failed: {err}"));
        }
    };
    let payload = match resp.into_json::<Value>() {
        Ok(v) => v,
        Err(err) => {
            return UpdateStatus::Error(format!("Invalid GitHub release JSON: {err}"));
        }
    };

    let sums_text = find_sha256sums_url(&payload).and_then(|sums_url| {
        agent
            .get(&sums_url)
            .call()
            .ok()
            .and_then(|r| r.into_string().ok())
    });

    match parse_github_release_json(&payload, &clean_current, sums_text.as_deref()) {
        Ok(Some(release)) => UpdateStatus::Available(release),
        Ok(None) => UpdateStatus::UpToDate {
            current_version: clean_current,
            checked_at_ms: now_ms(),
        },
        Err(err) => UpdateStatus::Error(err),
    }
}

/// Downloads the installer asset for `release` into `dest_dir` atomically (`.part` -> rename),
/// reports live byte progress via `on_progress(downloaded, total_bytes)`, and verifies SHA-256
/// strictly against `release.installer_sha256` when present (failing hard on mismatch).
pub fn download_and_verify_update(
    release: &AvailableRelease,
    dest_dir: &Path,
    on_progress: impl Fn(u64, Option<u64>),
) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dest_dir)
        .map_err(|e| format!("create updates dir {} failed: {e}", dest_dir.display()))?;

    let safe_name = Path::new(&release.installer_name)
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.trim().is_empty())
        .ok_or_else(|| format!("invalid installer filename: {}", release.installer_name))?;
    let final_path = dest_dir.join(safe_name);
    let part_path = dest_dir.join(format!("{safe_name}.part"));

    let agent = updater_http_agent(&release.current_version, 60);
    let resp = agent
        .get(&release.installer_url)
        .set("Accept", "application/octet-stream")
        .call()
        .map_err(|e| format!("download failed: {e}"))?;

    let total_bytes = resp
        .header("Content-Length")
        .and_then(|h| h.trim().parse::<u64>().ok());

    let mut reader = resp.into_reader();
    let mut out_file = File::create(&part_path)
        .map_err(|e| format!("create {} failed: {e}", part_path.display()))?;
    let mut hasher = Sha256Hasher::new();
    let mut buf = [0_u8; 16_384];
    let mut downloaded = 0_u64;

    on_progress(0, total_bytes);
    loop {
        let n = reader.read(&mut buf).map_err(|e| {
            let _ = std::fs::remove_file(&part_path);
            format!("download read error: {e}")
        })?;
        if n == 0 {
            break;
        }
        let Some(chunk) = buf.get(..n) else {
            break;
        };
        if let Err(err) = out_file.write_all(chunk) {
            let _ = std::fs::remove_file(&part_path);
            return Err(format!("write update file failed: {err}"));
        }
        hasher.update(chunk);
        downloaded = downloaded.saturating_add(n as u64);
        on_progress(downloaded, total_bytes);
    }
    if let Err(err) = out_file.flush() {
        let _ = std::fs::remove_file(&part_path);
        return Err(format!("flush update file failed: {err}"));
    }
    drop(out_file);

    let computed_sha = hasher.finalize_hex();
    if let Some(ref expected_sha) = release.installer_sha256
        && !computed_sha.eq_ignore_ascii_case(expected_sha.trim())
    {
        let _ = std::fs::remove_file(&part_path);
        return Err(format!(
            "SHA-256 verification failed for {safe_name}: expected {}, got {computed_sha}",
            expected_sha.trim()
        ));
    }

    if final_path.exists() {
        let _ = std::fs::remove_file(&final_path);
    }
    std::fs::rename(&part_path, &final_path).map_err(|e| {
        let _ = std::fs::remove_file(&part_path);
        format!("finalize update file {} failed: {e}", final_path.display())
    })?;
    Ok(final_path)
}

/// Spawns a downloaded Inno Setup Windows installer detached with silent restart flags
/// (`/SILENT /CLOSEAPPLICATIONS /RESTARTAPPLICATIONS`) and `CREATE_NO_WINDOW`.
pub fn launch_windows_installer(installer_path: &Path) -> Result<(), String> {
    if !installer_path.exists() {
        return Err(format!(
            "installer not found at {}",
            installer_path.display()
        ));
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::process::Command::new(installer_path)
            .args(["/SILENT", "/CLOSEAPPLICATIONS", "/RESTARTAPPLICATIONS"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| format!("failed to launch installer {}: {e}", installer_path.display()))?;
        Ok(())
    }
    #[cfg(not(target_os = "windows"))]
    {
        Err(format!(
            "Windows installer launch unsupported on this OS ({})",
            installer_path.display()
        ))
    }
}

/// Opens a downloaded macOS `.dmg` update image via `open <dmg_path>` so Finder mounts it cleanly.
pub fn launch_macos_update(dmg_path: &Path) -> Result<(), String> {
    if !dmg_path.exists() {
        return Err(format!(
            "macOS update disk image not found at {}",
            dmg_path.display()
        ));
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open")
            .arg(dmg_path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .map_err(|e| format!("failed to open macOS update {}: {e}", dmg_path.display()))?;
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        Err(format!(
            "macOS update launch unsupported on this OS ({})",
            dmg_path.display()
        ))
    }
}

/// Cross-platform launcher for a downloaded update package (`.exe` on Windows, `.dmg` on macOS).
pub fn launch_update_installer(installer_path: &Path) -> Result<(), String> {
    #[cfg(target_os = "windows")]
    {
        launch_windows_installer(installer_path)
    }
    #[cfg(target_os = "macos")]
    {
        launch_macos_update(installer_path)
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        Err(format!(
            "automatic installer launch unsupported on this OS ({})",
            installer_path.display()
        ))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn sha256_matches_nist_standard_vectors_and_file_streaming() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );

        let tmp = std::env::temp_dir().join(format!(
            "galer-updater-sha256-test-{}.bin",
            std::process::id()
        ));
        std::fs::write(&tmp, b"abc").unwrap();
        assert_eq!(
            sha256_file_hex(&tmp).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let _ = std::fs::remove_file(&tmp);
    }

    #[test]
    fn semver_comparison_handles_v_prefix_patch_minor_and_prerelease() {
        assert!(is_version_newer("v0.1.1", "0.1.0"));
        assert!(is_version_newer("0.2.0", "0.1.9"));
        assert!(is_version_newer("1.0.0", "0.9.9"));
        assert!(is_version_newer("1.0.0", "1.0.0-rc.1"));
        assert!(is_version_newer("1.0.0-beta.10", "1.0.0-beta.2"));
        assert!(!is_version_newer("0.1.0", "0.1.0"));
        assert!(!is_version_newer("v0.1.0", "0.1.0"));
        assert!(!is_version_newer("0.1.0-rc.1", "0.1.0"));
        assert!(!is_version_newer("0.0.9", "0.1.0"));
    }

    #[test]
    fn parses_github_release_json_and_sha256sums_accurately() {
        let payload = json!({
            "tag_name": "v0.2.0",
            "name": "GALER v0.2.0 — Multi-Venue WS & Pine v6",
            "body": "## Highlights\n- Live OKX, Bybit, Kraken v2 WS\n- Stacked oscillator subpanes",
            "html_url": "https://github.com/amangly/galer-rs/releases/tag/v0.2.0",
            "published_at": "2026-12-19T12:00:00Z",
            "assets": [
                {
                    "name": "GALER-Setup-0.2.0-x64.exe",
                    "browser_download_url": "https://github.com/amangly/galer-rs/releases/download/v0.2.0/GALER-Setup-0.2.0-x64.exe"
                },
                {
                    "name": "GALER-0.2.0-windows-x64-portable.zip",
                    "browser_download_url": "https://github.com/amangly/galer-rs/releases/download/v0.2.0/GALER-0.2.0-windows-x64-portable.zip"
                },
                {
                    "name": "GALER-0.2.0-macos-arm64.dmg",
                    "browser_download_url": "https://github.com/amangly/galer-rs/releases/download/v0.2.0/GALER-0.2.0-macos-arm64.dmg"
                },
                {
                    "name": "GALER-0.2.0-macos-universal.dmg",
                    "browser_download_url": "https://github.com/amangly/galer-rs/releases/download/v0.2.0/GALER-0.2.0-macos-universal.dmg"
                },
                {
                    "name": "SHA256SUMS.txt",
                    "browser_download_url": "https://github.com/amangly/galer-rs/releases/download/v0.2.0/SHA256SUMS.txt"
                },
                {
                    "name": "SHA256SUMS-macos.txt",
                    "browser_download_url": "https://github.com/amangly/galer-rs/releases/download/v0.2.0/SHA256SUMS-macos.txt"
                }
            ]
        });

        let sums = "\
ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad *GALER-Setup-0.2.0-x64.exe\n\
e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855  GALER-0.2.0-windows-x64-portable.zip\n\
248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1  GALER-0.2.0-macos-arm64.dmg\n\
248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1  GALER-0.2.0-macos-universal.dmg\n";

        assert_eq!(
            find_sha256sums_url_for_target(&payload, "windows").as_deref(),
            Some("https://github.com/amangly/galer-rs/releases/download/v0.2.0/SHA256SUMS.txt")
        );
        assert_eq!(
            find_sha256sums_url_for_target(&payload, "macos").as_deref(),
            Some("https://github.com/amangly/galer-rs/releases/download/v0.2.0/SHA256SUMS-macos.txt")
        );
        assert_eq!(
            parse_sha256sums(sums, "GALER-Setup-0.2.0-x64.exe").as_deref(),
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );

        // Windows asset selection
        let rel_win =
            parse_github_release_json_for_target(&payload, "0.1.0", Some(sums), "windows", "x86_64")
                .unwrap()
                .unwrap();
        assert_eq!(rel_win.current_version, "0.1.0");
        assert_eq!(rel_win.latest_version, "0.2.0");
        assert_eq!(rel_win.installer_name, "GALER-Setup-0.2.0-x64.exe");
        assert_eq!(
            rel_win.installer_sha256.as_deref(),
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );
        assert!(rel_win.portable_url.is_some());

        // macOS arm64 prefers arch-specific DMG; macOS x86_64 falls back to universal DMG
        let rel_mac_arm =
            parse_github_release_json_for_target(&payload, "0.1.0", Some(sums), "macos", "aarch64")
                .unwrap()
                .unwrap();
        assert_eq!(rel_mac_arm.installer_name, "GALER-0.2.0-macos-arm64.dmg");
        assert_eq!(
            rel_mac_arm.installer_sha256.as_deref(),
            Some("248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1")
        );

        let rel_mac_x64 =
            parse_github_release_json_for_target(&payload, "0.1.0", Some(sums), "macos", "x86_64")
                .unwrap()
                .unwrap();
        assert_eq!(rel_mac_x64.installer_name, "GALER-0.2.0-macos-universal.dmg");

        // Host platform parser succeeds cleanly on both Windows and macOS
        let rel_host = parse_github_release_json(&payload, "0.1.0", Some(sums))
            .unwrap()
            .unwrap();
        assert_eq!(rel_host.latest_version, "0.2.0");

        // Same version returns None (UpToDate)
        assert!(
            parse_github_release_json(&payload, "0.2.0", Some(sums))
                .unwrap()
                .is_none()
        );

        // Missing file fails cleanly without spawning a process
        assert!(launch_macos_update(Path::new("/nonexistent/GALER.dmg")).is_err());
    }

    #[test]
    fn parse_redirect_release_tag_handles_valid_and_invalid_urls() {
        assert_eq!(
            parse_redirect_release_tag("https://github.com/amangly/galer-rs/releases/tag/v0.1.3")
                .as_deref(),
            Some("v0.1.3")
        );
        assert_eq!(
            parse_redirect_release_tag(
                "https://github.com/amangly/galer-rs/releases/tag/v0.2.0-rc.1/?utm=1#notes"
            )
            .as_deref(),
            Some("v0.2.0-rc.1")
        );
        assert_eq!(
            parse_redirect_release_tag("https://github.com/amangly/galer-rs/releases/tag/1.0.0/")
                .as_deref(),
            Some("1.0.0")
        );
        assert!(
            parse_redirect_release_tag("https://github.com/amangly/galer-rs/releases").is_none()
        );
        assert!(
            parse_redirect_release_tag("https://github.com/amangly/galer-rs/releases/tag/")
                .is_none()
        );
        assert!(
            parse_redirect_release_tag(
                "https://github.com/amangly/galer-rs/releases/tag/not-a-version"
            )
            .is_none()
        );

        let sums = "\
ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad *GALER-Setup-0.2.0-x64.exe\n\
248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1  GALER-0.2.0-macos-universal.dmg\n";

        let win_rel = build_fallback_release_for_target(
            "amangly/galer-rs",
            "v0.2.0",
            "0.1.2",
            Some(sums),
            "windows",
            "x86_64",
        )
        .unwrap();
        assert_eq!(win_rel.latest_version, "0.2.0");
        assert_eq!(win_rel.installer_name, "GALER-Setup-0.2.0-x64.exe");
        assert_eq!(
            win_rel.installer_url,
            "https://github.com/amangly/galer-rs/releases/download/v0.2.0/GALER-Setup-0.2.0-x64.exe"
        );
        assert_eq!(
            win_rel.installer_sha256.as_deref(),
            Some("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
        );

        let mac_rel = build_fallback_release_for_target(
            "amangly/galer-rs",
            "v0.2.0",
            "0.1.2",
            Some(sums),
            "macos",
            "aarch64",
        )
        .unwrap();
        assert_eq!(mac_rel.installer_name, "GALER-0.2.0-macos-universal.dmg");
        assert_eq!(
            mac_rel.installer_sha256.as_deref(),
            Some("248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1")
        );

        // Same or older version yields None
        assert!(
            build_fallback_release_for_target(
                "amangly/galer-rs",
                "v0.1.2",
                "0.1.2",
                None,
                "windows",
                "x86_64"
            )
            .is_none()
        );
    }
}
