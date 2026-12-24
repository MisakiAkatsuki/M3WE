//! The stdio bridge and editor use one local, same-user Unix socket.
//! A lock lets the next editor clean up its own socket after a crash.
use super::*;
use std::{
    fs::{self, File, OpenOptions}, io::Read,
    os::{fd::AsRawFd, unix::{fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt},
                            net::{UnixListener, UnixStream}}},
    path::PathBuf,
};

fn uid() -> u32 { unsafe { libc::geteuid() } }

fn endpoint() -> Result<PathBuf> {
    // /tmp keeps the socket name within Darwin's sockaddr_un.sun_path even
    // when HOME is very long or the app and stdio have different TMPDIRs.
    let dir = PathBuf::from(format!("/private/tmp/studio.m3we.editor-{}", uid()));
    if let Err(e) = fs::DirBuilder::new().mode(0o700).create(&dir)
        && e.kind() != io::ErrorKind::AlreadyExists { return Err(e.into()); }
    let info = dir.symlink_metadata()?;
    ensure!(info.is_dir() && info.uid() == uid() && info.mode() & 0o077 == 0, OFFLINE);
    #[cfg(test)]
    let name = format!("test-{}.sock", std::process::id());
    #[cfg(not(test))]
    let name = "editor.sock";
    Ok(dir.join(name))
}

fn verify(s: &UnixStream) -> Result<()> {
    let (mut user, mut group) = (u32::MAX, u32::MAX);
    // SAFETY: the stream is connected; both output locations are valid through the call.
    let rc = unsafe { libc::getpeereid(s.as_raw_fd(), &mut user, &mut group) };
    ensure!(rc == 0 && user == uid(), OFFLINE);
    s.set_read_timeout(Some(Duration::from_millis(50)))?;
    s.set_write_timeout(Some(Duration::from_millis(50)))?;
    Ok(())
}

pub(super) struct Server {
    listener: UnixListener,
    path: PathBuf,
    _lock: File,
}
impl Drop for Server {
    fn drop(&mut self) { let _ = fs::remove_file(&self.path); }
}

pub(super) fn listen() -> Result<Server> {
    let path = endpoint()?;
    let lock = OpenOptions::new().read(true).write(true).create(true).truncate(false)
        .mode(0o600).custom_flags(libc::O_NOFOLLOW).open(path.with_extension("lock"))?;
    lock.try_lock()?;
    if let Ok(meta) = path.symlink_metadata() {
        ensure!(meta.file_type().is_socket() && meta.uid() == uid(), OFFLINE);
        fs::remove_file(&path)?;
    }
    let listener = UnixListener::bind(&path)?;
    listener.set_nonblocking(true)?;
    Ok(Server { listener, path, _lock: lock })
}

struct Channel<'a> {
    stream: UnixStream,
    stop: &'a AtomicBool,
    deadline: Instant,
}

impl Channel<'_> {
    fn check(&self) -> Result<()> {
        ensure!(!self.stop.load(Ordering::Acquire) && Instant::now() < self.deadline, TIMEOUT);
        Ok(())
    }
    fn transfer(&mut self, mut op: impl FnMut(&mut UnixStream) -> io::Result<usize>) -> Result<usize> {
        loop {
            self.check()?;
            match op(&mut self.stream) {
                Ok(0) => bail!(TIMEOUT),
                Ok(n) => return Ok(n),
                Err(e) if matches!(e.kind(), io::ErrorKind::Interrupted |
                    io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock) => {}
                Err(e) => return Err(e).context(TIMEOUT),
            }
        }
    }
    fn read(&mut self, mut buf: &mut [u8]) -> Result<()> {
        while !buf.is_empty() {
            let count = self.transfer(|s| s.read(buf))?;
            buf = &mut buf[count..];
        }
        Ok(())
    }
    fn write(&mut self, mut buf: &[u8]) -> Result<()> {
        while !buf.is_empty() {
            let count = self.transfer(|s| s.write(buf))?;
            buf = &buf[count..];
        }
        Ok(())
    }
    fn receive(&mut self, limit: usize) -> Result<Json> {
        let mut header = [0; 4];
        self.read(&mut header)?;
        let len = u32::from_le_bytes(header) as usize;
        ensure!((1..=limit).contains(&len), "MCP メッセージ長が不正です");
        let mut data = vec![0; len];
        self.read(&mut data)?;
        Ok(parse(&data)?)
    }
    fn send(&mut self, msg: &Json, limit: usize) -> Result<()> {
        let bytes = serde_json::to_vec(msg)?;
        ensure!(bytes.len() <= limit, "MCP メッセージが大きすぎます");
        self.write(&(bytes.len() as u32).to_le_bytes())?;
        self.write(&bytes)
    }
    fn handle(&mut self, tx: &mpsc::SyncSender<Call>, signal: &dyn Fn()) -> Result<()> {
        let payload = self.receive(REQUEST)?;
        let (reply, rx) = mpsc::sync_channel(1);
        tx.try_send(Call { payload, deadline: self.deadline, reply })
            .map_err(|_| anyhow::anyhow!("要求を処理中です"))?;
        signal();
        loop {
            self.check()?;
            match rx.recv_timeout(Duration::from_millis(8)) {
                Ok(result) => return self.send(&result, RESPONSE),
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                Err(mpsc::RecvTimeoutError::Disconnected) => bail!(TIMEOUT),
            }
        }
    }
}

pub(super) fn serve(server: Server, tx: mpsc::SyncSender<Call>,
        stop: Arc<AtomicBool>, signal: Arc<dyn Fn() + Send + Sync>) {
    while !stop.load(Ordering::Acquire) {
        match server.listener.accept() {
            Ok((stream, _)) => {
                if verify(&stream).is_ok() {
                    let mut c = Channel { stream, stop: &stop, deadline: Instant::now() + Duration::from_secs(12) };
                    let _ = c.handle(&tx, signal.as_ref());
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => thread::sleep(Duration::from_millis(12)),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
    drop(tx);
    signal();
}

pub(super) fn invoke(name: &str, args: &Json) -> Result<Json> {
    let stream = UnixStream::connect(endpoint()?).context(OFFLINE)?;
    verify(&stream)?;
    let mut c = Channel { stream, stop: &AtomicBool::new(false),
                          deadline: Instant::now() + Duration::from_secs(15) };
    c.send(&json!({"name":name, "args":args}), REQUEST)?;
    let mut response = c.receive(RESPONSE)?;
    if let Some(msg) = response["error"].as_str() { bail!("{msg}"); }
    ensure!(response["result"].is_object(), TIMEOUT);
    Ok(response["result"].take())
}
