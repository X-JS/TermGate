//! GitHub Release update check, download, and SHA-256 verification.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;
use tokio::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;

pub const GITHUB_LATEST_RELEASE_URL: &str =
    "https://api.github.com/repos/X-JS/TermGate/releases/latest";
pub const GITHUB_RELEASES_LIST_URL: &str =
    "https://api.github.com/repos/X-JS/TermGate/releases?per_page=100";
pub const CHECKSUMS_ASSET_NAME: &str = "SHA256SUMS.txt";
const DOWNLOAD_IDLE_TIMEOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateAsset {
    pub name: String,
    pub url: String,
    pub size: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateRelease {
    pub version: String,
    pub tag: String,
    pub html_url: String,
    pub notes: String,
    pub published_at: Option<String>,
    pub asset: Option<UpdateAsset>,
    pub checksums_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateCheckOutcome {
    Available(UpdateRelease),
    UpToDate { current: String, latest: String },
}

#[derive(Debug, Error)]
pub enum UpdateError {
    #[error("更新请求失败: {0}")]
    Http(String),
    #[error("解析更新信息失败: {0}")]
    Parse(String),
    #[error("无法解析版本号: {0}")]
    Version(String),
    #[error("当前平台没有可用的安装包")]
    NoAsset,
    #[error("校验文件缺失或不包含 {0} 的校验值")]
    MissingChecksum(String),
    #[error("SHA-256 校验失败")]
    ChecksumMismatch,
    #[error("更新地址必须使用 HTTPS")]
    InsecureUrl,
    #[error("更新操作已取消")]
    Cancelled,
    #[error("文件操作失败: {0}")]
    Io(#[from] std::io::Error),
}

fn error_chain(error: &(dyn std::error::Error + 'static)) -> String {
    let mut message = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        let detail = cause.to_string();
        if !message.contains(&detail) {
            message.push_str(": ");
            message.push_str(&detail);
        }
        source = cause.source();
    }
    message
}

impl From<reqwest::Error> for UpdateError {
    fn from(error: reqwest::Error) -> Self {
        Self::Http(error_chain(&error))
    }
}

#[derive(Deserialize)]
struct ReleaseJson {
    tag_name: String,
    #[serde(default)]
    html_url: Option<String>,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    assets: Vec<AssetJson>,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    draft: bool,
}

#[derive(Deserialize)]
struct AssetJson {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: Option<u64>,
}

#[cfg(windows)]
fn add_windows_machine_roots(mut builder: reqwest::ClientBuilder) -> reqwest::ClientBuilder {
    use schannel::cert_store::CertStore;

    let Ok(store) = CertStore::open_local_machine("ROOT") else {
        return builder;
    };
    // rustls-native-certs only reads the CurrentUser ROOT store on Windows,
    // missing machine-wide roots (Windows' own roots and corporate/proxy CAs
    // installed for all users), which shows up as "UnknownIssuer".
    let mut validated = rustls::RootCertStore::empty();
    for cert in store.certs() {
        let der = cert.to_der();
        if validated.add(der.to_vec().into()).is_err() {
            continue;
        }
        if let Ok(cert) = reqwest::Certificate::from_der(der) {
            builder = builder.add_root_certificate(cert);
        }
    }
    builder
}

fn http_client() -> Result<reqwest::Client, UpdateError> {
    let builder = reqwest::Client::builder()
        .user_agent(format!("TermGate/{}", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15));
    #[cfg(windows)]
    let builder = add_windows_machine_roots(builder);
    builder.build().map_err(UpdateError::from)
}

fn tag_version(tag: &str) -> &str {
    tag.trim().strip_prefix('v').unwrap_or(tag.trim())
}

/// Update channel derived from the current version: stable releases never see
/// prereleases/betas, and beta builds only ever see prereleases/betas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UpdateChannel {
    Stable,
    Beta,
}

fn channel_of_version(version: &semver::Version) -> UpdateChannel {
    if version.pre.is_empty() {
        UpdateChannel::Stable
    } else {
        UpdateChannel::Beta
    }
}

/// A candidate is eligible for a channel only if it belongs to that channel:
/// stable requires no prerelease suffix, beta requires a `beta.*` prerelease.
fn version_matches_channel(version: &semver::Version, channel: UpdateChannel) -> bool {
    match channel {
        UpdateChannel::Stable => version.pre.is_empty(),
        UpdateChannel::Beta => version.pre.as_str().split('.').next() == Some("beta"),
    }
}

pub fn channel_for_version(version: &str) -> Option<UpdateChannel> {
    semver::Version::parse(tag_version(version))
        .ok()
        .map(|version| channel_of_version(&version))
}

/// Whether `candidate` is a newer semver version on the same update channel
/// as `current`. Cross-channel upgrades (stable <-> beta) are never allowed.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (
        semver::Version::parse(tag_version(candidate)),
        semver::Version::parse(tag_version(current)),
    ) {
        (Ok(candidate), Ok(current)) => {
            version_matches_channel(&candidate, channel_of_version(&current)) && candidate > current
        }
        _ => false,
    }
}

fn release_into_update(
    release: ReleaseJson,
    version: semver::Version,
    os: &str,
    arch: &str,
) -> UpdateRelease {
    let assets: Vec<UpdateAsset> = release
        .assets
        .into_iter()
        .map(|asset| UpdateAsset {
            name: asset.name,
            url: asset.browser_download_url,
            size: asset.size,
        })
        .collect();
    let checksums_url = assets
        .iter()
        .find(|asset| asset.name.eq_ignore_ascii_case(CHECKSUMS_ASSET_NAME))
        .map(|asset| asset.url.clone());
    let asset = select_asset(os, arch, &assets);
    UpdateRelease {
        version: version.to_string(),
        tag: release.tag_name,
        html_url: release.html_url.unwrap_or_default(),
        notes: release.body.unwrap_or_default(),
        published_at: release.published_at,
        asset,
        checksums_url,
    }
}

/// Parse a GitHub latest-release payload, compare versions, and pick the
/// platform asset. Kept pure so it can be unit-tested without the network.
pub fn parse_release(
    json: &str,
    current_version: &str,
    os: &str,
    arch: &str,
) -> Result<UpdateCheckOutcome, UpdateError> {
    let release: ReleaseJson =
        serde_json::from_str(json).map_err(|error| UpdateError::Parse(error.to_string()))?;
    let current = semver::Version::parse(current_version)
        .map_err(|error| UpdateError::Version(error.to_string()))?;
    let latest = semver::Version::parse(tag_version(&release.tag_name))
        .map_err(|error| UpdateError::Version(error.to_string()))?;
    if !version_matches_channel(&latest, channel_of_version(&current)) || latest <= current {
        return Ok(UpdateCheckOutcome::UpToDate {
            current: current.to_string(),
            latest: latest.to_string(),
        });
    }
    Ok(UpdateCheckOutcome::Available(release_into_update(
        release, latest, os, arch,
    )))
}

/// Parse the GitHub releases-list payload for a beta build: only published,
/// prerelease entries whose version is a prerelease newer than `current_version`
/// are considered; stable releases are ignored.
pub fn parse_beta_release_list(
    json: &str,
    current_version: &str,
    os: &str,
    arch: &str,
) -> Result<UpdateCheckOutcome, UpdateError> {
    let releases: Vec<ReleaseJson> =
        serde_json::from_str(json).map_err(|error| UpdateError::Parse(error.to_string()))?;
    let current = semver::Version::parse(current_version)
        .map_err(|error| UpdateError::Version(error.to_string()))?;
    if channel_of_version(&current) != UpdateChannel::Beta {
        return Ok(UpdateCheckOutcome::UpToDate {
            current: current.to_string(),
            latest: current.to_string(),
        });
    }
    let mut best: Option<(semver::Version, ReleaseJson)> = None;
    for release in releases {
        if release.draft || !release.prerelease {
            continue;
        }
        let Ok(version) = semver::Version::parse(tag_version(&release.tag_name)) else {
            continue;
        };
        if !version_matches_channel(&version, UpdateChannel::Beta) || version <= current {
            continue;
        }
        if best
            .as_ref()
            .is_none_or(|(best_version, _)| version > *best_version)
        {
            best = Some((version, release));
        }
    }
    match best {
        Some((version, release)) => Ok(UpdateCheckOutcome::Available(release_into_update(
            release, version, os, arch,
        ))),
        None => Ok(UpdateCheckOutcome::UpToDate {
            current: current.to_string(),
            latest: current.to_string(),
        }),
    }
}

fn arch_tokens(os: &str, arch: &str) -> &'static [&'static str] {
    match (os, arch) {
        ("windows", "x86_64") => &["x64", "x86_64", "amd64"],
        ("windows", "aarch64") => &["arm64", "aarch64"],
        ("windows", "x86") => &["x86", "i686", "ia32"],
        ("macos", "x86_64") => &["x64", "x86_64", "amd64"],
        ("macos", "aarch64") => &["arm64", "aarch64", "a64"],
        ("linux", "x86_64") => &["amd64", "x86_64", "x64"],
        ("linux", "aarch64") => &["arm64", "aarch64"],
        _ => &[],
    }
}

fn has_arch(name_lower: &str, tokens: &[&str]) -> bool {
    tokens.iter().any(|token| name_lower.contains(token))
}

/// Pick the installer asset for the current OS/architecture.
/// Windows -> NSIS `.exe`; macOS -> `.dmg`; Linux -> `.deb` (fallback `.AppImage`).
pub fn select_asset(os: &str, arch: &str, assets: &[UpdateAsset]) -> Option<UpdateAsset> {
    let tokens = arch_tokens(os, arch);
    let by_ext = |exts: &[&str]| -> Vec<&UpdateAsset> {
        assets
            .iter()
            .filter(|asset| {
                let lower = asset.name.to_lowercase();
                exts.iter().any(|ext| lower.ends_with(ext))
            })
            .collect()
    };
    let pick = |candidates: Vec<&UpdateAsset>| -> Option<UpdateAsset> {
        if candidates.is_empty() {
            return None;
        }
        if let Some(found) = candidates.iter().find(|asset| {
            let lower = asset.name.to_lowercase();
            has_arch(&lower, tokens)
        }) {
            return Some((*found).clone());
        }
        if os == "windows"
            && let Some(found) = candidates.iter().find(|asset| {
                let lower = asset.name.to_lowercase();
                !has_arch(
                    &lower,
                    &["arm64", "aarch64", "arm", "x86_64", "x64", "amd64"],
                )
            })
        {
            return Some((*found).clone());
        }
        (candidates.len() == 1).then(|| candidates[0].clone())
    };
    match os {
        "windows" => pick(by_ext(&[".exe"])),
        "macos" => pick(by_ext(&[".dmg"])),
        "linux" => pick(by_ext(&[".deb"])).or_else(|| pick(by_ext(&[".appimage"]))),
        _ => None,
    }
}

/// Parse `SHA256SUMS.txt` lines (`<hex>  <filename>` or `<hex> *<filename>`).
pub fn parse_sha256sums(text: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(hash) = parts.next() else {
            continue;
        };
        let Some(name) = parts.next() else {
            continue;
        };
        if hash.len() != 64 || !hash.chars().all(|ch| ch.is_ascii_hexdigit()) {
            continue;
        }
        let name = name.trim_start_matches('*');
        map.insert(name.to_lowercase(), hash.to_lowercase());
    }
    map
}

fn checksum_for(text: &str, filename: &str) -> Result<String, UpdateError> {
    parse_sha256sums(text)
        .get(&filename.to_lowercase())
        .cloned()
        .ok_or_else(|| UpdateError::MissingChecksum(filename.to_owned()))
}

fn require_https(url: &str) -> Result<(), UpdateError> {
    if url.starts_with("https://") {
        Ok(())
    } else {
        Err(UpdateError::InsecureUrl)
    }
}

fn truncate_detail(text: &str, max_chars: usize) -> String {
    let cleaned = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.chars().count() <= max_chars {
        cleaned
    } else {
        let mut truncated: String = cleaned.chars().take(max_chars).collect();
        truncated.push('…');
        truncated
    }
}

fn response_detail(body: &str) -> Option<String> {
    let trimmed = body.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(trimmed)
        && let Some(message) = value.get("message").and_then(|value| value.as_str())
    {
        let mut detail = truncate_detail(message, 300);
        if let Some(url) = value
            .get("documentation_url")
            .and_then(|value| value.as_str())
        {
            detail.push_str(&format!(" ({url})"));
        }
        return Some(detail);
    }
    Some(truncate_detail(trimmed, 300))
}

fn header_text(headers: &reqwest::header::HeaderMap, name: &str) -> Option<String> {
    headers
        .get(name)
        .and_then(|value| value.to_str().ok())
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

fn format_http_error(
    status: reqwest::StatusCode,
    headers: &reqwest::header::HeaderMap,
    body: &str,
) -> String {
    let mut message = match status.canonical_reason() {
        Some(reason) => format!("HTTP {} {reason}", status.as_u16()),
        None => format!("HTTP {}", status.as_u16()),
    };
    if let Some(detail) = response_detail(body) {
        message.push_str(": ");
        message.push_str(&detail);
    }
    let mut meta = Vec::new();
    if let Some(remaining) = header_text(headers, "x-ratelimit-remaining") {
        meta.push(format!("x-ratelimit-remaining={remaining}"));
    }
    if let Some(reset) = header_text(headers, "x-ratelimit-reset")
        .and_then(|value| value.parse::<i64>().ok())
        .and_then(|timestamp| chrono::DateTime::from_timestamp(timestamp, 0))
    {
        meta.push(format!(
            "rate limit resets at {} UTC",
            reset.format("%Y-%m-%d %H:%M:%S")
        ));
    }
    if let Some(retry_after) = header_text(headers, "retry-after") {
        meta.push(format!("retry-after={retry_after}s"));
    }
    if !meta.is_empty() {
        message.push_str(" [");
        message.push_str(&meta.join(", "));
        message.push(']');
    }
    message
}

async fn http_response_error(response: reqwest::Response) -> UpdateError {
    let status = response.status();
    let headers = response.headers().clone();
    let body = response.text().await.unwrap_or_default();
    UpdateError::Http(format_http_error(status, &headers, &body))
}

const GITHUB_LATEST_PAGE_URL: &str = "https://github.com/X-JS/TermGate/releases/latest";
const GITHUB_RELEASES_ATOM_URL: &str = "https://github.com/X-JS/TermGate/releases.atom";
const GITHUB_RELEASES_DOWNLOAD_PREFIX: &str = "/X-JS/TermGate/releases/download/";

fn tag_from_release_url(url: &reqwest::Url) -> Option<String> {
    let segments: Vec<&str> = url.path_segments()?.collect();
    let index = segments.iter().position(|segment| *segment == "tag")?;
    let tag = segments.get(index + 1)?;
    (!tag.is_empty()).then(|| (*tag).to_owned())
}

fn parse_expanded_assets(html: &str) -> Vec<UpdateAsset> {
    let mut assets: Vec<UpdateAsset> = Vec::new();
    let mut rest = html;
    while let Some(offset) = rest.find(GITHUB_RELEASES_DOWNLOAD_PREFIX) {
        let path_start = offset;
        let after_prefix = &rest[path_start + GITHUB_RELEASES_DOWNLOAD_PREFIX.len()..];
        // Skip `<tag>/` that follows the download prefix.
        let Some(slash) = after_prefix.find('/') else {
            break;
        };
        let after_tag = &after_prefix[slash + 1..];
        let name_end = after_tag
            .find(['"', '\'', '<', '&', '?', '#'])
            .unwrap_or(after_tag.len());
        let name = &after_tag[..name_end];
        let path_end = GITHUB_RELEASES_DOWNLOAD_PREFIX.len() + slash + 1 + name_end;
        if !name.is_empty() && !assets.iter().any(|asset| asset.name == name) {
            let path = &rest[path_start..path_start + path_end];
            assets.push(UpdateAsset {
                name: name.to_owned(),
                url: format!("https://github.com{path}"),
                size: None,
            });
        }
        rest = &rest[path_start + path_end..];
    }
    assets
}

fn decode_html_entities(text: &str) -> String {
    text.replace("&nbsp;", " ")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&#x2F;", "/")
        .replace("&amp;", "&")
}

fn html_fragment_to_text(fragment: &str) -> String {
    let mut out = String::new();
    let mut pos = 0usize;
    while pos < fragment.len() {
        if fragment.as_bytes()[pos] == b'<' {
            let Some(gt) = fragment[pos..].find('>') else {
                break;
            };
            let tag = fragment[pos + 1..pos + gt].trim();
            let closing = tag.starts_with('/');
            let name = tag
                .trim_start_matches('/')
                .split(|ch: char| ch.is_whitespace() || ch == '/')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            let is_block = matches!(
                name.as_str(),
                "p" | "div" | "br" | "li" | "ul" | "ol" | "h1" | "h2" | "h3" | "h4" | "h5" | "h6"
                    | "pre" | "blockquote" | "tr"
            );
            if is_block {
                if !closing && name == "li" {
                    if !out.is_empty() && !out.ends_with('\n') {
                        out.push('\n');
                    }
                    out.push_str("- ");
                } else if !out.is_empty() && !out.ends_with('\n') {
                    out.push('\n');
                }
            }
            pos += gt + 1;
            continue;
        }
        let Some(ch) = fragment[pos..].chars().next() else {
            break;
        };
        out.push(ch);
        pos += ch.len_utf8();
    }
    let decoded = decode_html_entities(&out);
    decoded
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
        .trim()
        .to_owned()
}

/// Extract the rendered release notes from a GitHub release HTML page.
fn parse_release_notes_html(html: &str) -> String {
    const MARKER: &str = "data-test-selector=\"body-content\"";
    let Some(marker_pos) = html.find(MARKER) else {
        return String::new();
    };
    let Some(open_end) = html[marker_pos..].find('>') else {
        return String::new();
    };
    let rest = &html[marker_pos + open_end + 1..];
    let mut depth = 1usize;
    let mut pos = 0usize;
    while pos < rest.len() {
        let Some(lt) = rest[pos..].find('<') else {
            break;
        };
        let abs = pos + lt;
        let Some(gt) = rest[abs..].find('>') else {
            break;
        };
        let tag = rest[abs + 1..abs + gt].trim();
        let lower = tag.to_ascii_lowercase();
        if lower.starts_with("/div") {
            depth = depth.saturating_sub(1);
            if depth == 0 {
                return html_fragment_to_text(&rest[..abs]);
            }
        } else if lower == "div"
            || lower.starts_with("div ")
            || lower.starts_with("div\t")
            || lower.starts_with("div\n")
        {
            depth += 1;
        }
        pos = abs + gt + 1;
    }
    String::new()
}

async fn check_latest_via_web(
    client: &reqwest::Client,
    current_version: &str,
) -> Result<UpdateCheckOutcome, UpdateError> {
    let response = client
        .get(GITHUB_LATEST_PAGE_URL)
        .header("Accept", "text/html")
        .timeout(Duration::from_secs(30))
        .send()
        .await?;
    if !response.status().is_success() {
        return Err(http_response_error(response).await);
    }
    let tag = tag_from_release_url(response.url())
        .ok_or_else(|| UpdateError::Parse("无法从 GitHub 发布页解析版本标签".to_owned()))?;
    let page_html = response.text().await?;
    let current = semver::Version::parse(current_version)
        .map_err(|error| UpdateError::Version(error.to_string()))?;
    let latest = semver::Version::parse(tag_version(&tag))
        .map_err(|error| UpdateError::Version(error.to_string()))?;
    if !version_matches_channel(&latest, channel_of_version(&current)) || latest <= current {
        return Ok(UpdateCheckOutcome::UpToDate {
            current: current.to_string(),
            latest: latest.to_string(),
        });
    }

    let assets_url = format!("https://github.com/X-JS/TermGate/releases/expanded_assets/{tag}");
    let assets_response = client
        .get(&assets_url)
        .header("Accept", "text/html")
        .timeout(Duration::from_secs(30))
        .send()
        .await?;
    if !assets_response.status().is_success() {
        return Err(http_response_error(assets_response).await);
    }
    let html = assets_response.text().await?;
    let assets = parse_expanded_assets(&html);
    let checksums_url = assets
        .iter()
        .find(|asset| asset.name.eq_ignore_ascii_case(CHECKSUMS_ASSET_NAME))
        .map(|asset| asset.url.clone());
    let asset = select_asset(std::env::consts::OS, std::env::consts::ARCH, &assets);
    Ok(UpdateCheckOutcome::Available(UpdateRelease {
        version: latest.to_string(),
        tag: tag.clone(),
        html_url: format!("https://github.com/X-JS/TermGate/releases/tag/{tag}"),
        notes: parse_release_notes_html(&page_html),
        published_at: None,
        asset,
        checksums_url,
    }))
}

async fn fetch_expanded_assets(
    client: &reqwest::Client,
    tag: &str,
) -> Result<(Option<UpdateAsset>, Option<String>), UpdateError> {
    let assets_url = format!("https://github.com/X-JS/TermGate/releases/expanded_assets/{tag}");
    let assets_response = client
        .get(&assets_url)
        .header("Accept", "text/html")
        .timeout(Duration::from_secs(30))
        .send()
        .await?;
    if !assets_response.status().is_success() {
        return Err(http_response_error(assets_response).await);
    }
    let html = assets_response.text().await?;
    let assets = parse_expanded_assets(&html);
    let checksums_url = assets
        .iter()
        .find(|asset| asset.name.eq_ignore_ascii_case(CHECKSUMS_ASSET_NAME))
        .map(|asset| asset.url.clone());
    let asset = select_asset(std::env::consts::OS, std::env::consts::ARCH, &assets);
    Ok((asset, checksums_url))
}

fn xml_tag_content<'a>(text: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}");
    let start = text.find(&open)?;
    let after_open = &text[start + open.len()..];
    let gt = after_open.find('>')?;
    let content_start = start + open.len() + gt + 1;
    let close = format!("</{tag}>");
    let end = text[content_start..].find(&close)?;
    Some(&text[content_start..content_start + end])
}

/// Parse GitHub's releases Atom feed into `(tag, notes)` pairs.
fn parse_atom_release_entries(xml: &str) -> Vec<(String, String)> {
    let mut entries = Vec::new();
    let mut rest = xml;
    while let Some(start) = rest.find("<entry>") {
        let after = &rest[start + "<entry>".len()..];
        let Some(end) = after.find("</entry>") else {
            break;
        };
        let entry = &after[..end];
        if let Some(title) = xml_tag_content(entry, "title") {
            let tag = title.trim().to_owned();
            if !tag.is_empty() {
                let content_html = xml_tag_content(entry, "content").unwrap_or("");
                let notes = html_fragment_to_text(&decode_html_entities(content_html));
                entries.push((tag, notes));
            }
        }
        rest = &after[end + "</entry>".len()..];
    }
    entries
}

async fn check_beta_via_atom(
    client: &reqwest::Client,
    current_version: &str,
) -> Result<UpdateCheckOutcome, UpdateError> {
    let current = semver::Version::parse(current_version)
        .map_err(|error| UpdateError::Version(error.to_string()))?;
    if channel_of_version(&current) != UpdateChannel::Beta {
        return Ok(UpdateCheckOutcome::UpToDate {
            current: current.to_string(),
            latest: current.to_string(),
        });
    }
    let response = client
        .get(GITHUB_RELEASES_ATOM_URL)
        .header("Accept", "application/atom+xml")
        .timeout(Duration::from_secs(30))
        .send()
        .await?;
    if !response.status().is_success() {
        return Err(http_response_error(response).await);
    }
    let xml = response.text().await?;
    let mut best: Option<(semver::Version, String, String)> = None;
    for (tag, notes) in parse_atom_release_entries(&xml) {
        let Ok(version) = semver::Version::parse(tag_version(&tag)) else {
            continue;
        };
        if !version_matches_channel(&version, UpdateChannel::Beta) || version <= current {
            continue;
        }
        if best
            .as_ref()
            .is_none_or(|(best_version, _, _)| version > *best_version)
        {
            best = Some((version, tag, notes));
        }
    }
    let Some((version, tag, notes)) = best else {
        return Ok(UpdateCheckOutcome::UpToDate {
            current: current.to_string(),
            latest: current.to_string(),
        });
    };
    let (asset, checksums_url) = fetch_expanded_assets(client, &tag).await?;
    Ok(UpdateCheckOutcome::Available(UpdateRelease {
        version: version.to_string(),
        tag: tag.clone(),
        html_url: format!("https://github.com/X-JS/TermGate/releases/tag/{tag}"),
        notes,
        published_at: None,
        asset,
        checksums_url,
    }))
}

async fn check_latest_beta(current_version: &str) -> Result<UpdateCheckOutcome, UpdateError> {
    let client = http_client()?;
    let response = client
        .get(GITHUB_RELEASES_LIST_URL)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .timeout(Duration::from_secs(30))
        .send()
        .await?;
    let status = response.status();
    if status.as_u16() == 403 || status.as_u16() == 429 {
        return check_beta_via_atom(&client, current_version).await;
    }
    if !status.is_success() {
        return Err(http_response_error(response).await);
    }
    let text = response.text().await?;
    parse_beta_release_list(
        &text,
        current_version,
        std::env::consts::OS,
        std::env::consts::ARCH,
    )
}

async fn check_latest_stable(current_version: &str) -> Result<UpdateCheckOutcome, UpdateError> {
    let client = http_client()?;
    let response = client
        .get(GITHUB_LATEST_RELEASE_URL)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .timeout(Duration::from_secs(30))
        .send()
        .await?;
    let status = response.status();
    if status.as_u16() == 403 || status.as_u16() == 429 {
        return check_latest_via_web(&client, current_version).await;
    }
    if !status.is_success() {
        return Err(http_response_error(response).await);
    }
    let text = response.text().await?;
    parse_release(
        &text,
        current_version,
        std::env::consts::OS,
        std::env::consts::ARCH,
    )
}

pub async fn check_latest(current_version: &str) -> Result<UpdateCheckOutcome, UpdateError> {
    match channel_for_version(current_version) {
        Some(UpdateChannel::Beta) => check_latest_beta(current_version).await,
        _ => check_latest_stable(current_version).await,
    }
}

fn safe_file_name(name: &str) -> Result<String, UpdateError> {
    let path = Path::new(name);
    let is_plain = !name.is_empty()
        && !name.contains('/')
        && !name.contains('\\')
        && path.components().count() == 1
        && path.file_name().and_then(|value| value.to_str()) == Some(name)
        && name != "."
        && name != "..";
    if is_plain {
        Ok(name.to_owned())
    } else {
        Err(UpdateError::Parse(format!("不安全的文件名: {name}")))
    }
}

/// Download the release asset to the temp directory, enforce SHA-256 against
/// `SHA256SUMS.txt`, and only then expose the verified installer path.
pub async fn download_and_verify<F>(
    release: &UpdateRelease,
    cancel: CancellationToken,
    mut on_progress: F,
) -> Result<PathBuf, UpdateError>
where
    F: FnMut(u64, u64),
{
    let asset = release.asset.as_ref().ok_or(UpdateError::NoAsset)?;
    require_https(&asset.url)?;
    let checksums_url = release
        .checksums_url
        .as_deref()
        .ok_or_else(|| UpdateError::MissingChecksum(asset.name.clone()))?;
    require_https(checksums_url)?;
    let client = http_client()?;

    if cancel.is_cancelled() {
        return Err(UpdateError::Cancelled);
    }
    let checksums_response = client
        .get(checksums_url)
        .timeout(Duration::from_secs(30))
        .send()
        .await?;
    if !checksums_response.status().is_success() {
        return Err(UpdateError::MissingChecksum(asset.name.clone()));
    }
    let checksums_text = checksums_response.text().await?;
    let expected = checksum_for(&checksums_text, &asset.name)?;

    let file_name = safe_file_name(&asset.name)?;
    let dir = std::env::temp_dir().join("termgate-updates");
    tokio::fs::create_dir_all(&dir).await?;
    let part_path = dir.join(format!("{file_name}.part"));
    let final_path = dir.join(&file_name);

    let result: Result<PathBuf, UpdateError> = async {
        let response = tokio::time::timeout(Duration::from_secs(30), client.get(&asset.url).send())
            .await
            .map_err(|_| UpdateError::Http("下载请求超时".into()))??;
        if !response.status().is_success() {
            return Err(UpdateError::Http(format!(
                "HTTP {}",
                response.status().as_u16()
            )));
        }
        let total = response.content_length().or(asset.size).unwrap_or_default();
        let mut file = tokio::fs::File::create(&part_path).await?;
        let mut hasher = Sha256::new();
        let mut downloaded = 0u64;
        let mut stream = response.bytes_stream();
        loop {
            let next = tokio::select! {
                _ = cancel.cancelled() => {
                    return Err(UpdateError::Cancelled);
                }
                next = tokio::time::timeout(DOWNLOAD_IDLE_TIMEOUT, stream.next()) => {
                    next.map_err(|_| UpdateError::Http("下载超时".into()))?
                }
            };
            let Some(chunk) = next else {
                break;
            };
            let chunk = chunk?;
            file.write_all(&chunk).await?;
            hasher.update(&chunk);
            downloaded += chunk.len() as u64;
            on_progress(downloaded, total);
        }
        file.flush().await?;
        drop(file);
        let actual = format!("{:x}", hasher.finalize());
        if actual != expected {
            return Err(UpdateError::ChecksumMismatch);
        }
        if final_path.exists() {
            let _ = tokio::fs::remove_file(&final_path).await;
        }
        tokio::fs::rename(&part_path, &final_path).await?;
        Ok(final_path)
    }
    .await;

    if result.is_err() {
        let _ = tokio::fs::remove_file(&part_path).await;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asset(name: &str) -> UpdateAsset {
        UpdateAsset {
            name: name.into(),
            url: format!("https://example.test/{name}"),
            size: Some(123),
        }
    }

    #[test]
    fn http_client_builds() {
        http_client().unwrap();
    }

    #[test]
    fn parses_web_fallback_release_url_and_assets() {
        let url =
            reqwest::Url::parse("https://github.com/X-JS/TermGate/releases/tag/v0.2.0").unwrap();
        assert_eq!(tag_from_release_url(&url).as_deref(), Some("v0.2.0"));
        let other = reqwest::Url::parse("https://github.com/X-JS/TermGate/releases").unwrap();
        assert_eq!(tag_from_release_url(&other), None);

        let html = r#"
            <a href="/X-JS/TermGate/releases/download/v0.2.0/termgate_0.2.0_x64-setup.exe" rel="nofollow">termgate_0.2.0_x64-setup.exe</a>
            <a href="/X-JS/TermGate/releases/download/v0.2.0/SHA256SUMS.txt">SHA256SUMS.txt</a>
            <a href="/X-JS/TermGate/releases/download/v0.2.0/termgate_0.2.0_x64-setup.exe">duplicate</a>
        "#;
        let assets = parse_expanded_assets(html);
        assert_eq!(assets.len(), 2);
        assert_eq!(assets[0].name, "termgate_0.2.0_x64-setup.exe");
        assert_eq!(
            assets[0].url,
            "https://github.com/X-JS/TermGate/releases/download/v0.2.0/termgate_0.2.0_x64-setup.exe"
        );
        assert_eq!(assets[1].name, "SHA256SUMS.txt");
    }

    #[test]
    fn formats_http_error_with_body_and_rate_limit_headers() {
        let mut headers = reqwest::header::HeaderMap::new();
        headers.insert("x-ratelimit-remaining", "0".parse().unwrap());
        headers.insert("x-ratelimit-reset", "1797491609".parse().unwrap());
        let body = r#"{"message":"API rate limit exceeded for 13.214.30.162.","documentation_url":"https://docs.github.com/rest"}"#;
        let message = format_http_error(reqwest::StatusCode::FORBIDDEN, &headers, body);
        assert!(message.starts_with("HTTP 403 Forbidden: API rate limit exceeded"));
        assert!(message.contains("https://docs.github.com/rest"));
        assert!(message.contains("x-ratelimit-remaining=0"));
        assert!(message.contains("rate limit resets at"));
    }

    #[test]
    fn parses_newer_stable_release_and_selects_platform_asset() {
        let json = r#"{
            "tag_name": "v0.2.0",
            "html_url": "https://github.com/X-JS/TermGate/releases/tag/v0.2.0",
            "body": "notes",
            "published_at": "2026-12-17T00:00:00Z",
            "assets": [
                {"name": "termgate_0.2.0_x64-setup.exe", "browser_download_url": "https://example.test/termgate_0.2.0_x64-setup.exe", "size": 10},
                {"name": "termgate_0.2.0_x64.dmg", "browser_download_url": "https://example.test/termgate_0.2.0_x64.dmg", "size": 11},
                {"name": "termgate_0.2.0_amd64.deb", "browser_download_url": "https://example.test/termgate_0.2.0_amd64.deb", "size": 12},
                {"name": "termgate_0.2.0_amd64.AppImage", "browser_download_url": "https://example.test/termgate_0.2.0_amd64.AppImage", "size": 13},
                {"name": "SHA256SUMS.txt", "browser_download_url": "https://example.test/SHA256SUMS.txt", "size": 200}
            ]
        }"#;
        let outcome = parse_release(json, "0.1.1", "windows", "x86_64").unwrap();
        let UpdateCheckOutcome::Available(release) = outcome else {
            panic!("expected available update");
        };
        assert_eq!(release.version, "0.2.0");
        assert_eq!(
            release.asset.as_ref().map(|asset| asset.name.as_str()),
            Some("termgate_0.2.0_x64-setup.exe")
        );
        assert_eq!(
            release.checksums_url.as_deref(),
            Some("https://example.test/SHA256SUMS.txt")
        );

        let outcome = parse_release(json, "0.1.0", "linux", "x86_64").unwrap();
        let UpdateCheckOutcome::Available(release) = outcome else {
            panic!("expected available update");
        };
        assert_eq!(
            release.asset.as_ref().map(|asset| asset.name.as_str()),
            Some("termgate_0.2.0_amd64.deb")
        );

        let outcome = parse_release(json, "0.1.0", "macos", "aarch64").unwrap();
        let UpdateCheckOutcome::Available(release) = outcome else {
            panic!("expected available update");
        };
        assert_eq!(
            release.asset.as_ref().map(|asset| asset.name.as_str()),
            Some("termgate_0.2.0_x64.dmg")
        );
    }

    #[test]
    fn same_or_older_version_is_up_to_date() {
        let json = r#"{"tag_name": "v0.1.1", "assets": []}"#;
        let outcome = parse_release(json, "0.1.1", "windows", "x86_64").unwrap();
        assert_eq!(
            outcome,
            UpdateCheckOutcome::UpToDate {
                current: "0.1.1".into(),
                latest: "0.1.1".into(),
            }
        );

        let json = r#"{"tag_name": "v0.1.0", "assets": []}"#;
        let outcome = parse_release(json, "0.1.1", "windows", "x86_64").unwrap();
        assert!(matches!(outcome, UpdateCheckOutcome::UpToDate { .. }));
        assert!(is_newer("0.2.0", "0.1.1"));
        assert!(!is_newer("0.1.1", "0.1.1"));
        assert!(!is_newer("0.1.0", "0.1.1"));
        assert!(!is_newer("0.2.0-beta.1", "0.1.1"));
    }

    #[test]
    fn linux_prefers_deb_over_appimage() {
        let assets = vec![
            asset("termgate_0.2.0_amd64.AppImage"),
            asset("termgate_0.2.0_amd64.deb"),
        ];
        assert_eq!(
            select_asset("linux", "x86_64", &assets).map(|asset| asset.name),
            Some("termgate_0.2.0_amd64.deb".into())
        );
    }

    #[test]
    fn parses_checksums_and_detects_missing_entry() {
        let hash = "a".repeat(64);
        let text = format!("{hash}  termgate_0.1.1_x64-setup.exe\n");
        assert_eq!(
            checksum_for(&text, "termgate_0.1.1_x64-setup.exe").unwrap(),
            hash
        );
        assert!(matches!(
            checksum_for(&text, "other.exe"),
            Err(UpdateError::MissingChecksum(_))
        ));
        assert!(matches!(
            checksum_for("not-a-hash  file.exe\n", "file.exe"),
            Err(UpdateError::MissingChecksum(_))
        ));
    }

    #[test]
    fn keeps_stable_and_beta_update_channels_isolated() {
        assert_eq!(channel_for_version("0.1.7"), Some(UpdateChannel::Stable));
        assert_eq!(
            channel_for_version("0.1.8-beta.42"),
            Some(UpdateChannel::Beta)
        );
        assert!(is_newer("0.2.0", "0.1.7"));
        assert!(is_newer("0.2.0-beta.2", "0.2.0-beta.1"));
        assert!(!is_newer("0.2.0", "0.2.0-beta.1"));
        assert!(!is_newer("0.2.0-beta.1", "0.2.0"));
        assert!(!is_newer("0.2.0-rc.1", "0.2.0-beta.1"));

        let stable_json = r#"{
            "tag_name": "v0.2.0",
            "prerelease": false,
            "assets": [
                {"name": "termgate_0.2.0_x64-setup.exe", "browser_download_url": "https://example.test/a.exe", "size": 10}
            ]
        }"#;
        let outcome = parse_release(stable_json, "0.2.0-beta.1", "windows", "x86_64").unwrap();
        assert!(matches!(outcome, UpdateCheckOutcome::UpToDate { .. }));

        let beta_json = r#"{
            "tag_name": "v0.2.0-beta.5",
            "prerelease": true,
            "assets": []
        }"#;
        let outcome = parse_release(beta_json, "0.1.7", "windows", "x86_64").unwrap();
        assert!(matches!(outcome, UpdateCheckOutcome::UpToDate { .. }));

        let beta_list = r#"[
            {
                "tag_name": "v0.3.0",
                "prerelease": false,
                "assets": []
            },
            {
                "tag_name": "v0.2.0-beta.3",
                "prerelease": true,
                "assets": []
            },
            {
                "tag_name": "v0.2.0-beta.5",
                "prerelease": true,
                "assets": [
                    {"name": "termgate_0.2.0-beta.5_x64-setup.exe", "browser_download_url": "https://example.test/b5.exe", "size": 10}
                ]
            },
            {
                "tag_name": "v0.2.0-beta.9",
                "prerelease": false,
                "assets": []
            },
            {
                "tag_name": "v0.2.0-rc.1",
                "prerelease": true,
                "assets": []
            }
        ]"#;
        let outcome =
            parse_beta_release_list(beta_list, "0.2.0-beta.4", "windows", "x86_64").unwrap();
        let UpdateCheckOutcome::Available(release) = outcome else {
            panic!("expected beta update");
        };
        assert_eq!(release.version, "0.2.0-beta.5");
        assert_eq!(
            release.asset.as_ref().map(|asset| asset.url.as_str()),
            Some("https://example.test/b5.exe")
        );

        let outcome =
            parse_beta_release_list(beta_list, "0.2.0-beta.5", "windows", "x86_64").unwrap();
        assert!(matches!(outcome, UpdateCheckOutcome::UpToDate { .. }));

        let outcome = parse_beta_release_list(beta_list, "0.1.7", "windows", "x86_64").unwrap();
        let UpdateCheckOutcome::UpToDate { current, latest } = outcome else {
            panic!("stable builds must not see beta releases");
        };
        assert_eq!(current, "0.1.7");
        assert_eq!(latest, "0.1.7");
    }

    #[test]
    fn parses_atom_release_entries() {
        let xml = r#"
            <feed>
              <entry>
                <title>v0.2.0-beta.5</title>
                <content type="html">&lt;p&gt;Beta notes&lt;/p&gt;</content>
              </entry>
              <entry>
                <title>v0.2.0</title>
                <content type="html">&lt;p&gt;Stable notes&lt;/p&gt;</content>
              </entry>
            </feed>
        "#;
        let entries = parse_atom_release_entries(xml);
        assert_eq!(entries.len(), 2);
        assert_eq!(entries[0].0, "v0.2.0-beta.5");
        assert_eq!(entries[0].1, "Beta notes");
        assert_eq!(entries[1].0, "v0.2.0");
        assert_eq!(entries[1].1, "Stable notes");
    }

    #[test]
    fn extracts_release_notes_from_release_page_html() {
        let html = r#"
            <div class="markdown-body">
                <div data-pjax="true" data-test-selector="body-content" data-view-component="true" class="markdown-body tmp-my-3">
                    <p>Fixed &amp; improved scrolling.</p>
                    <ul>
                        <li>First <code>item</code></li>
                        <li>Second item</li>
                    </ul>
                </div>
            </div>
        "#;
        assert_eq!(
            parse_release_notes_html(html),
            "Fixed & improved scrolling.\n- First item\n- Second item"
        );
        assert_eq!(parse_release_notes_html("<div>no notes</div>"), "");
    }

    #[test]
    fn rejects_non_https_and_unsafe_names() {
        assert!(matches!(
            require_https("http://example.test/a"),
            Err(UpdateError::InsecureUrl)
        ));
        assert!(require_https("https://example.test/a").is_ok());
        assert!(safe_file_name("termgate_0.1.1_x64-setup.exe").is_ok());
        assert!(safe_file_name("../evil.exe").is_err());
        assert!(safe_file_name("a/b.exe").is_err());
    }
}
