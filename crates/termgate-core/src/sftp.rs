//! SFTP operations used by the GUI: listing, remote mutations, upload/download.

use std::path::{Path, PathBuf};

use chrono::{DateTime, Local};
use russh_sftp::client::SftpSession;
use thiserror::Error;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use walkdir::WalkDir;

use crate::ssh::SshError;

#[derive(Debug, Error)]
pub enum SftpError {
    #[error("{0}")]
    Ssh(#[from] SshError),
    #[error("SFTP 错误: {0}")]
    Sftp(String),
    #[error("本地文件错误: {0}")]
    Io(#[from] std::io::Error),
    #[error("远端路径必须是绝对路径")]
    RelativePath,
    #[error("文件不是文本，无法预览")]
    NotText,
    #[error("传输已取消")]
    Cancelled,
}

/// Maximum number of bytes read for an SFTP text preview.
pub const PREVIEW_MAX_BYTES: u64 = 256 * 1024;

impl From<russh_sftp::client::error::Error> for SftpError {
    fn from(error: russh_sftp::client::error::Error) -> Self {
        Self::Sftp(error.to_string())
    }
}

#[derive(Clone, Debug)]
pub struct RemoteEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub mode: String,
    pub mtime: String,
}

#[derive(Clone, Debug)]
pub struct TextPreview {
    pub content: String,
    pub truncated: bool,
    pub size: u64,
}

#[derive(Clone, Debug)]
pub struct TransferProgress {
    pub file: String,
    pub transferred: u64,
    pub total: u64,
}

#[derive(Clone, Debug, Default)]
pub struct TransferSummary {
    pub bytes: u64,
    pub files: usize,
    pub skipped: usize,
    pub failed: Vec<String>,
}

pub async fn list(sftp: &SftpSession, path: &str) -> Result<Vec<RemoteEntry>, SftpError> {
    let path = normalize_remote_path(path)?;
    let entries = sftp.read_dir(&path).await?;
    let mut result = Vec::new();
    for entry in entries {
        let metadata = entry.metadata();
        let name = entry.file_name().to_string();
        if name == "." || name == ".." {
            continue;
        }
        let is_dir = entry.file_type().is_dir();
        let entry_path = join_remote_path(&path, &name);
        let mode = format!(
            "{}{}",
            if is_dir { "d" } else { "-" },
            metadata.permissions()
        );
        let mtime = metadata
            .modified()
            .ok()
            .map(|time| {
                let local: DateTime<Local> = time.into();
                local.format("%m-%d %H:%M").to_string()
            })
            .unwrap_or_else(|| "—".into());
        result.push(RemoteEntry {
            name,
            path: entry_path,
            is_dir,
            size: metadata.len(),
            mode,
            mtime,
        });
    }
    result.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(result)
}

pub async fn create_dir(sftp: &SftpSession, path: &str) -> Result<(), SftpError> {
    sftp.create_dir(normalize_remote_path(path)?).await?;
    Ok(())
}

pub async fn remove(sftp: &SftpSession, path: &str, is_dir: bool) -> Result<(), SftpError> {
    let path = normalize_remote_path(path)?;
    if is_dir {
        sftp.remove_dir(&path).await?;
    } else {
        sftp.remove_file(&path).await?;
    }
    Ok(())
}

pub async fn rename(sftp: &SftpSession, old: &str, new: &str) -> Result<(), SftpError> {
    let old = normalize_remote_path(old)?;
    let new = normalize_remote_path(new)?;
    sftp.rename(old, new).await?;
    Ok(())
}

/// Read up to `max_bytes` from a remote file and decode the bytes as UTF-8
/// text. `truncated` is set when the file contains more bytes than were read.
pub async fn read_text(
    sftp: &SftpSession,
    path: &str,
    max_bytes: u64,
) -> Result<TextPreview, SftpError> {
    let path = normalize_remote_path(path)?;
    let metadata = sftp.metadata(&path).await?;
    if metadata.file_type().is_dir() {
        return Err(SftpError::Sftp("不能预览目录".into()));
    }
    let mut file = sftp.open(&path).await?;
    let limit = max_bytes.max(1) as usize;
    let mut bytes = Vec::new();
    let mut chunk = vec![0u8; 64 * 1024];
    let mut truncated = false;
    loop {
        let remaining = limit.saturating_sub(bytes.len());
        if remaining == 0 {
            truncated = file.read(&mut chunk[..1]).await? > 0;
            break;
        }
        let want = remaining.min(chunk.len());
        let read = file.read(&mut chunk[..want]).await?;
        if read == 0 {
            break;
        }
        bytes.extend_from_slice(&chunk[..read]);
    }
    if bytes.contains(&0) {
        return Err(SftpError::NotText);
    }
    let content = decode_text(&bytes);
    let size = metadata.len().max(bytes.len() as u64);
    Ok(TextPreview {
        content,
        truncated,
        size,
    })
}

fn decode_text(bytes: &[u8]) -> String {
    match std::str::from_utf8(bytes) {
        Ok(text) => text.to_owned(),
        Err(error) if error.error_len().is_none() => {
            String::from_utf8_lossy(&bytes[..error.valid_up_to()]).into_owned()
        }
        Err(_) => String::from_utf8_lossy(bytes).into_owned(),
    }
}

pub async fn upload(
    sftp: &SftpSession,
    local: PathBuf,
    remote: &str,
    progress: mpsc::UnboundedSender<TransferProgress>,
    cancel: CancellationToken,
) -> Result<TransferSummary, SftpError> {
    let remote_root = normalize_remote_path(remote)?;
    let mut summary = TransferSummary::default();

    if local.is_dir() {
        for entry in WalkDir::new(&local).into_iter().filter_map(Result::ok) {
            if cancel.is_cancelled() {
                return Err(SftpError::Cancelled);
            }
            let relative = entry
                .path()
                .strip_prefix(&local)
                .map_err(|error| SftpError::Sftp(error.to_string()))?;
            if relative.as_os_str().is_empty() {
                continue;
            }
            let remote_path = format!(
                "{}/{}",
                remote_root.trim_end_matches('/'),
                relative.to_string_lossy().replace('\\', "/")
            );
            if entry.file_type().is_dir() {
                ensure_remote_dir(sftp, &remote_path).await?;
            } else if entry.file_type().is_file() {
                if let Some(parent) = Path::new(&remote_path).parent() {
                    ensure_remote_dir(sftp, &parent.to_string_lossy()).await?;
                }
                summary.bytes +=
                    upload_file(sftp, entry.path(), &remote_path, &progress, &cancel).await?;
                summary.files += 1;
            }
        }
    } else {
        summary.bytes += upload_file(sftp, &local, &remote_root, &progress, &cancel).await?;
        summary.files += 1;
    }
    Ok(summary)
}

pub async fn download(
    sftp: &SftpSession,
    remote: &str,
    local: PathBuf,
    progress: mpsc::UnboundedSender<TransferProgress>,
    cancel: CancellationToken,
) -> Result<TransferSummary, SftpError> {
    let remote = normalize_remote_path(remote)?;
    let metadata = sftp.symlink_metadata(&remote).await?;
    if metadata.file_type().is_symlink() {
        return Err(SftpError::Sftp("不跟随符号链接".into()));
    }
    if !metadata.file_type().is_dir() {
        if tokio::fs::try_exists(&local).await.unwrap_or(false) {
            return Ok(TransferSummary {
                skipped: 1,
                ..TransferSummary::default()
            });
        }
        if let Some(parent) = local.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let bytes = download_file(sftp, &remote, &local, &progress, &cancel).await?;
        return Ok(TransferSummary {
            bytes,
            files: 1,
            skipped: 0,
            failed: Vec::new(),
        });
    }

    tokio::fs::create_dir_all(&local).await?;
    let mut summary = TransferSummary::default();
    let mut stack = vec![(remote, local)];
    while let Some((remote_dir, local_dir)) = stack.pop() {
        if cancel.is_cancelled() {
            return Err(SftpError::Cancelled);
        }
        let entries = match sftp.read_dir(&remote_dir).await {
            Ok(entries) => entries,
            Err(error) => {
                summary.failed.push(format!("{remote_dir}: {error}"));
                continue;
            }
        };
        for entry in entries {
            if cancel.is_cancelled() {
                return Err(SftpError::Cancelled);
            }
            let name = entry.file_name().to_string();
            if name == "." || name == ".." {
                continue;
            }
            let remote_path = join_remote_path(&remote_dir, &name);
            let local_path = local_dir.join(&name);
            if entry.file_type().is_symlink() {
                summary.skipped += 1;
                continue;
            }
            if entry.file_type().is_dir() {
                if let Err(error) = tokio::fs::create_dir_all(&local_path).await {
                    summary.failed.push(format!("{remote_path}: {error}"));
                    continue;
                }
                stack.push((remote_path, local_path));
            } else if entry.file_type().is_file() {
                match tokio::fs::try_exists(&local_path).await {
                    Ok(true) => {
                        summary.skipped += 1;
                        continue;
                    }
                    Err(error) => {
                        summary.failed.push(format!("{remote_path}: {error}"));
                        continue;
                    }
                    Ok(false) => {}
                }
                match download_file(sftp, &remote_path, &local_path, &progress, &cancel).await {
                    Ok(bytes) => {
                        summary.bytes += bytes;
                        summary.files += 1;
                    }
                    Err(SftpError::Cancelled) => return Err(SftpError::Cancelled),
                    Err(error) => summary.failed.push(format!("{remote_path}: {error}")),
                }
            } else {
                summary.skipped += 1;
            }
        }
    }
    Ok(summary)
}

async fn download_file(
    sftp: &SftpSession,
    remote: &str,
    local: &Path,
    progress: &mpsc::UnboundedSender<TransferProgress>,
    cancel: &CancellationToken,
) -> Result<u64, SftpError> {
    let mut remote_file = sftp.open(remote).await?;
    let metadata = remote_file.metadata().await?;
    let total = metadata.len();
    if let Some(parent) = local.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let temp = temp_path(local);
    let mut local_file = match tokio::fs::File::create(&temp).await {
        Ok(file) => file,
        Err(error) => return Err(error.into()),
    };
    let mut buffer = vec![0u8; 64 * 1024];
    let mut transferred = 0;
    loop {
        if cancel.is_cancelled() {
            drop(local_file);
            let _ = tokio::fs::remove_file(&temp).await;
            return Err(SftpError::Cancelled);
        }
        let read = match remote_file.read(&mut buffer).await {
            Ok(read) => read,
            Err(error) => {
                drop(local_file);
                let _ = tokio::fs::remove_file(&temp).await;
                return Err(error.into());
            }
        };
        if read == 0 {
            break;
        }
        if let Err(error) = local_file.write_all(&buffer[..read]).await {
            drop(local_file);
            let _ = tokio::fs::remove_file(&temp).await;
            return Err(error.into());
        }
        transferred += read as u64;
        let _ = progress.send(TransferProgress {
            file: remote.to_owned(),
            transferred,
            total,
        });
    }
    if let Err(error) = local_file.flush().await {
        drop(local_file);
        let _ = tokio::fs::remove_file(&temp).await;
        return Err(error.into());
    }
    drop(local_file);
    if let Err(error) = tokio::fs::rename(&temp, local).await {
        let _ = tokio::fs::remove_file(&temp).await;
        return Err(error.into());
    }
    Ok(transferred)
}

fn temp_path(local: &Path) -> PathBuf {
    match local.file_name() {
        Some(name) => {
            let mut temp_name = name.to_os_string();
            temp_name.push(".termgate-part");
            local.with_file_name(temp_name)
        }
        None => local.with_extension("termgate-part"),
    }
}

async fn upload_file(
    sftp: &SftpSession,
    local: &Path,
    remote: &str,
    progress: &mpsc::UnboundedSender<TransferProgress>,
    cancel: &CancellationToken,
) -> Result<u64, SftpError> {
    let total = tokio::fs::metadata(local).await?.len();
    let mut local_file = tokio::fs::File::open(local).await?;
    let mut remote_file = sftp.create(remote).await?;
    let mut buffer = vec![0u8; 64 * 1024];
    let mut transferred = 0;
    loop {
        if cancel.is_cancelled() {
            return Err(SftpError::Cancelled);
        }
        let read = local_file.read(&mut buffer).await?;
        if read == 0 {
            break;
        }
        remote_file.write_all(&buffer[..read]).await?;
        transferred += read as u64;
        let _ = progress.send(TransferProgress {
            file: local.to_string_lossy().into_owned(),
            transferred,
            total,
        });
    }
    remote_file.shutdown().await?;
    Ok(transferred)
}

async fn ensure_remote_dir(sftp: &SftpSession, path: &str) -> Result<(), SftpError> {
    let mut current = String::new();
    for part in path.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        current.push('/');
        current.push_str(part);
        if !sftp.try_exists(&current).await.unwrap_or(false) {
            let _ = sftp.create_dir(&current).await;
        }
    }
    Ok(())
}

fn join_remote_path(dir: &str, name: &str) -> String {
    if dir == "/" {
        format!("/{name}")
    } else {
        format!("{}/{}", dir.trim_end_matches('/'), name)
    }
}

#[cfg(test)]
#[allow(clippy::items_after_test_module)]
mod tests {
    use super::*;

    #[test]
    fn relative_paths_are_rejected() {
        assert!(matches!(
            normalize_remote_path("tmp/file"),
            Err(SftpError::RelativePath)
        ));
    }

    #[test]
    fn dotdot_is_normalized_without_escaping_root() {
        assert_eq!(normalize_remote_path("/a/b/../c").unwrap(), "/a/c");
        assert_eq!(
            normalize_remote_path("/../etc/passwd").unwrap(),
            "/etc/passwd"
        );
        assert_eq!(normalize_remote_path("/").unwrap(), "/");
    }

    #[test]
    fn remote_child_paths_handle_root() {
        assert_eq!(join_remote_path("/", "a"), "/a");
        assert_eq!(join_remote_path("/a", "b"), "/a/b");
        assert_eq!(join_remote_path("/a/", "b"), "/a/b");
    }

    #[test]
    fn temp_download_path_is_sibling_of_target() {
        let target = PathBuf::from("/tmp/dir/file.txt");
        assert_eq!(
            temp_path(&target),
            PathBuf::from("/tmp/dir/file.txt.termgate-part")
        );
    }

    #[test]
    fn preview_text_decodes_utf8_and_drops_split_trailing_sequence() {
        assert_eq!(decode_text(b"plain text"), "plain text");
        assert_eq!(decode_text("中文".as_bytes()), "中文");
        let mut split = "中文".as_bytes().to_vec();
        split.pop();
        assert_eq!(decode_text(&split), "中");
        let invalid = [b'a', 0xff, b'b'];
        assert_eq!(decode_text(&invalid), "a\u{fffd}b");
    }
}

pub fn normalize_remote_path(path: &str) -> Result<String, SftpError> {
    if !path.starts_with('/') {
        return Err(SftpError::RelativePath);
    }
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    Ok(format!("/{}", parts.join("/")))
}
