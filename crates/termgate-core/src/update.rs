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

impl From<reqwest::Error> for UpdateError {
    fn from(error: reqwest::Error) -> Self {
        Self::Http(error.to_string())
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
}

#[derive(Deserialize)]
struct AssetJson {
    name: String,
    browser_download_url: String,
    #[serde(default)]
    size: Option<u64>,
}

fn http_client() -> Result<reqwest::Client, UpdateError> {
    reqwest::Client::builder()
        .user_agent(format!("TermGate/{}", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(15))
        .build()
        .map_err(UpdateError::from)
}

fn tag_version(tag: &str) -> &str {
    tag.trim().strip_prefix('v').unwrap_or(tag.trim())
}

/// Whether `candidate` is a stable semver version newer than `current`.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (
        semver::Version::parse(tag_version(candidate)),
        semver::Version::parse(tag_version(current)),
    ) {
        (Ok(candidate), Ok(current)) => candidate.pre.is_empty() && candidate > current,
        _ => false,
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
    if !latest.pre.is_empty() {
        return Ok(UpdateCheckOutcome::UpToDate {
            current: current.to_string(),
            latest: latest.to_string(),
        });
    }
    if latest <= current {
        return Ok(UpdateCheckOutcome::UpToDate {
            current: current.to_string(),
            latest: latest.to_string(),
        });
    }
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
    Ok(UpdateCheckOutcome::Available(UpdateRelease {
        version: latest.to_string(),
        tag: release.tag_name,
        html_url: release.html_url.unwrap_or_default(),
        notes: release.body.unwrap_or_default(),
        published_at: release.published_at,
        asset,
        checksums_url,
    }))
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

pub async fn check_latest(current_version: &str) -> Result<UpdateCheckOutcome, UpdateError> {
    let client = http_client()?;
    let response = client
        .get(GITHUB_LATEST_RELEASE_URL)
        .header("Accept", "application/vnd.github+json")
        .header("X-GitHub-Api-Version", "2022-11-28")
        .timeout(Duration::from_secs(30))
        .send()
        .await?;
    let status = response.status();
    if !status.is_success() {
        return Err(UpdateError::Http(format!("HTTP {}", status.as_u16())));
    }
    let text = response.text().await?;
    parse_release(
        &text,
        current_version,
        std::env::consts::OS,
        std::env::consts::ARCH,
    )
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
