//! Local test SSH/SFTP server for UI development:
//! `cargo run -p termgate-core --example local_sshd`.
//!
//! Listens on 127.0.0.1:2222, accepts password `pw`, echoes PTY input,
//! and serves a temporary directory over SFTP.

use std::collections::{HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, UNIX_EPOCH};

use russh::server::{Auth, Msg, Server as _, Session};
use russh::{Channel, ChannelId, Pty};
use russh_sftp::protocol::{
    Attrs, Data, File, FileAttributes, FileMode, Handle, Name, OpenFlags, SftpHandle, Status,
    StatusCode, Version,
};
use tokio::sync::Mutex;

#[derive(Clone)]
struct TestServer {
    clients: Arc<Mutex<HashMap<ChannelId, Channel<Msg>>>>,
    sftp_channels: Arc<Mutex<HashSet<ChannelId>>>,
}

impl TestServer {
    fn new() -> Self {
        Self {
            clients: Arc::new(Mutex::new(HashMap::new())),
            sftp_channels: Arc::new(Mutex::new(HashSet::new())),
        }
    }
}

impl russh::server::Server for TestServer {
    type Handler = Self;

    fn new_client(&mut self, _: Option<SocketAddr>) -> Self {
        Self {
            clients: self.clients.clone(),
            sftp_channels: self.sftp_channels.clone(),
        }
    }
}

impl russh::server::Handler for TestServer {
    type Error = russh::Error;

    async fn auth_password(&mut self, _user: &str, password: &str) -> Result<Auth, Self::Error> {
        Ok(if password == "pw" {
            Auth::Accept
        } else {
            Auth::reject()
        })
    }

    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: russh::server::ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        self.clients.lock().await.insert(channel.id(), channel);
        reply.accept().await;
        Ok(())
    }

    async fn pty_request(
        &mut self,
        channel: ChannelId,
        _term: &str,
        _col_width: u32,
        _row_height: u32,
        _pix_width: u32,
        _pix_height: u32,
        _modes: &[(Pty, u32)],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let _ = session.channel_success(channel);
        Ok(())
    }

    async fn shell_request(
        &mut self,
        channel: ChannelId,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        let _ = session.channel_success(channel);
        session.data(channel, b"local-sshd$ ".to_vec())?;
        Ok(())
    }

    async fn data(
        &mut self,
        channel: ChannelId,
        data: &[u8],
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        if self.sftp_channels.lock().await.contains(&channel) {
            return Ok(());
        }
        session.data(channel, data.to_vec())?;
        Ok(())
    }

    async fn channel_open_direct_tcpip(
        &mut self,
        _channel: Channel<Msg>,
        _host_to_connect: &str,
        _port_to_connect: u32,
        _originator_address: &str,
        _originator_port: u32,
        reply: russh::server::ChannelOpenHandle,
        _session: &mut Session,
    ) -> Result<(), Self::Error> {
        reply.accept().await;
        Ok(())
    }

    async fn subsystem_request(
        &mut self,
        channel_id: ChannelId,
        name: &str,
        session: &mut Session,
    ) -> Result<(), Self::Error> {
        if name != "sftp" {
            session.channel_failure(channel_id)?;
            return Ok(());
        }
        let Some(channel) = self.clients.lock().await.remove(&channel_id) else {
            session.channel_failure(channel_id)?;
            return Ok(());
        };
        session.channel_success(channel_id)?;
        self.sftp_channels.lock().await.insert(channel_id);
        let root = std::env::temp_dir().join("termgate-sftp");
        let _ = std::fs::create_dir_all(&root);
        russh_sftp::server::run(
            channel.into_stream(),
            SftpSession {
                root,
                next: 0,
                files: HashMap::new(),
                listed: HashSet::new(),
            },
        )
        .await;
        Ok(())
    }
}

struct SftpSession {
    root: PathBuf,
    next: u64,
    files: HashMap<String, std::fs::File>,
    listed: HashSet<String>,
}

impl SftpSession {
    fn path(&self, remote: &str) -> PathBuf {
        let mut path = self.root.clone();
        for part in remote.trim_start_matches('/').split('/') {
            match part {
                "" | "." => {}
                ".." => {
                    path.pop();
                }
                other => path.push(other),
            }
        }
        path
    }

    fn ok(id: u32) -> Status {
        Status {
            id,
            status_code: StatusCode::Ok,
            error_message: "Ok".into(),
            language_tag: "en-US".into(),
        }
    }

    fn attrs(path: &Path) -> std::io::Result<FileAttributes> {
        let metadata = std::fs::metadata(path)?;
        let mtime = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_secs() as u32);
        let mut permissions = if metadata.is_dir() { 0o755 } else { 0o644 };
        if metadata.is_dir() {
            permissions |= FileMode::DIR.bits();
        }
        Ok(FileAttributes {
            size: Some(metadata.len()),
            permissions: Some(permissions),
            mtime,
            ..Default::default()
        })
    }
}

impl russh_sftp::server::Handler for SftpSession {
    type Error = StatusCode;

    fn unimplemented(&self) -> Self::Error {
        StatusCode::OpUnsupported
    }

    async fn init(
        &mut self,
        _version: u32,
        _extensions: HashMap<String, String>,
    ) -> Result<Version, Self::Error> {
        Ok(Version::new())
    }

    async fn open(
        &mut self,
        id: u32,
        filename: String,
        pflags: OpenFlags,
        _attrs: FileAttributes,
    ) -> Result<Handle, Self::Error> {
        let path = self.path(&filename);
        let mut options = std::fs::OpenOptions::new();
        options.read(pflags.contains(OpenFlags::READ));
        options.write(pflags.contains(OpenFlags::WRITE));
        options.create(pflags.contains(OpenFlags::CREATE));
        options.truncate(pflags.contains(OpenFlags::TRUNCATE));
        let file = options.open(&path).map_err(|error| match error.kind() {
            std::io::ErrorKind::NotFound => StatusCode::NoSuchFile,
            std::io::ErrorKind::PermissionDenied => StatusCode::PermissionDenied,
            _ => StatusCode::Failure,
        })?;
        let handle = format!("h{}", self.next);
        self.next += 1;
        self.files.insert(handle.clone(), file);
        Ok(Handle {
            id,
            handle: handle.into(),
        })
    }

    async fn close(&mut self, id: u32, handle: SftpHandle) -> Result<Status, Self::Error> {
        self.files
            .remove(&String::from_utf8_lossy(handle.as_bytes()).to_string());
        Ok(Self::ok(id))
    }

    async fn read(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        len: u32,
    ) -> Result<Data, Self::Error> {
        let key = String::from_utf8_lossy(handle.as_bytes()).to_string();
        let file = self.files.get_mut(&key).ok_or(StatusCode::Failure)?;
        file.seek(SeekFrom::Start(offset))
            .map_err(|_| StatusCode::Failure)?;
        let mut buffer = vec![0u8; len as usize];
        let read = file.read(&mut buffer).map_err(|_| StatusCode::Failure)?;
        buffer.truncate(read);
        if read == 0 {
            return Err(StatusCode::Eof);
        }
        Ok(Data { id, data: buffer })
    }

    async fn write(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        data: Vec<u8>,
    ) -> Result<Status, Self::Error> {
        let key = String::from_utf8_lossy(handle.as_bytes()).to_string();
        let file = self.files.get_mut(&key).ok_or(StatusCode::Failure)?;
        file.seek(SeekFrom::Start(offset))
            .map_err(|_| StatusCode::Failure)?;
        file.write_all(&data).map_err(|_| StatusCode::Failure)?;
        Ok(Self::ok(id))
    }

    async fn fstat(&mut self, id: u32, handle: SftpHandle) -> Result<Attrs, Self::Error> {
        let key = String::from_utf8_lossy(handle.as_bytes()).to_string();
        let file = self.files.get_mut(&key).ok_or(StatusCode::Failure)?;
        let metadata = file.metadata().map_err(|_| StatusCode::Failure)?;
        let mut permissions = 0o644;
        if metadata.is_dir() {
            permissions |= FileMode::DIR.bits();
        }
        let mtime = metadata
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_secs() as u32);
        Ok(Attrs {
            id,
            attrs: FileAttributes {
                size: Some(metadata.len()),
                permissions: Some(permissions),
                mtime,
                ..Default::default()
            },
        })
    }

    async fn stat(&mut self, id: u32, path: String) -> Result<Attrs, Self::Error> {
        let attrs = Self::attrs(&self.path(&path)).map_err(|_| StatusCode::NoSuchFile)?;
        Ok(Attrs { id, attrs })
    }

    async fn lstat(&mut self, id: u32, path: String) -> Result<Attrs, Self::Error> {
        self.stat(id, path).await
    }

    async fn opendir(&mut self, id: u32, path: String) -> Result<Handle, Self::Error> {
        Ok(Handle {
            id,
            handle: path.into(),
        })
    }

    async fn readdir(&mut self, id: u32, handle: SftpHandle) -> Result<Name, Self::Error> {
        let path = String::from_utf8_lossy(handle.as_bytes()).to_string();
        if !self.listed.insert(path.clone()) {
            return Err(StatusCode::Eof);
        }
        let dir = self.path(&path);
        let mut files = Vec::new();
        let entries = std::fs::read_dir(&dir).map_err(|_| StatusCode::NoSuchFile)?;
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let attrs = Self::attrs(&entry.path()).unwrap_or_default();
            files.push(File::new(name, attrs));
        }
        Ok(Name { id, files })
    }

    async fn remove(&mut self, id: u32, filename: String) -> Result<Status, Self::Error> {
        std::fs::remove_file(self.path(&filename)).map_err(|_| StatusCode::Failure)?;
        Ok(Self::ok(id))
    }

    async fn mkdir(
        &mut self,
        id: u32,
        path: String,
        _attrs: FileAttributes,
    ) -> Result<Status, Self::Error> {
        std::fs::create_dir_all(self.path(&path)).map_err(|_| StatusCode::Failure)?;
        Ok(Self::ok(id))
    }

    async fn rmdir(&mut self, id: u32, path: String) -> Result<Status, Self::Error> {
        std::fs::remove_dir(self.path(&path)).map_err(|_| StatusCode::Failure)?;
        Ok(Self::ok(id))
    }

    async fn rename(
        &mut self,
        id: u32,
        oldpath: String,
        newpath: String,
    ) -> Result<Status, Self::Error> {
        std::fs::rename(self.path(&oldpath), self.path(&newpath))
            .map_err(|_| StatusCode::Failure)?;
        Ok(Self::ok(id))
    }

    async fn realpath(&mut self, id: u32, path: String) -> Result<Name, Self::Error> {
        let attrs = Self::attrs(&self.path(&path)).unwrap_or_else(|_| FileAttributes::dummy());
        Ok(Name {
            id,
            files: vec![File::new(path, attrs)],
        })
    }
}

#[tokio::main]
async fn main() {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:2222")
        .await
        .expect("bind 127.0.0.1:2222");
    println!(
        "local test sshd on 127.0.0.1:2222 (user any, password pw); SFTP root: {}",
        std::env::temp_dir().join("termgate-sftp").display()
    );
    let config = russh::server::Config {
        inactivity_timeout: None,
        auth_rejection_time: Duration::from_millis(10),
        auth_rejection_time_initial: Some(Duration::ZERO),
        keys: vec![
            russh::keys::PrivateKey::random(&mut rand::rng(), russh::keys::Algorithm::Ed25519)
                .expect("host key"),
        ],
        ..Default::default()
    };
    let mut server = TestServer::new();
    let running = server.run_on_socket(Arc::new(config), &listener);
    let _ = running.await;
}
