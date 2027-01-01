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
    deadline: Option<Instant>,
}

impl Channel<'_> {
    fn check(&self) -> Result<()> {
        ensure!(!self.stop.load(Ordering::Acquire) && self.deadline.is_none_or(|end| Instant::now() < end), TIMEOUT);
        Ok(())
    }
    fn transfer(&mut self, writing: bool, mut op: impl FnMut(&mut UnixStream) -> io::Result<usize>) -> Result<usize> {
        let start = Instant::now();
        loop {
            self.check()?;
            match op(&mut self.stream) {
                Ok(0) => bail!(TIMEOUT),
                Ok(n) => return Ok(n),
                Err(e) if matches!(e.kind(), io::ErrorKind::Interrupted |
                    io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock) => {
                    if writing && self.deadline.is_none() {
                        // The existing idle timeout applies only while writing
                        // without progress, not during computation.
                        ensure!(start.elapsed() < Duration::from_secs(12), TIMEOUT);
                    }
                }
                Err(e) => return Err(e).context(TIMEOUT),
            }
        }
    }
    fn read(&mut self, mut buf: &mut [u8]) -> Result<()> {
        while !buf.is_empty() {
            let count = self.transfer(false, |s| s.read(buf))?;
            buf = &mut buf[count..];
        }
        Ok(())
    }
    fn write(&mut self, mut buf: &[u8]) -> Result<()> {
        while !buf.is_empty() {
            let count = self.transfer(true, |s| s.write(buf))?;
            buf = &buf[count..];
        }
        Ok(())
    }
    fn receive(&mut self, limit: usize) -> Result<Json> {
        read_message(limit, |buf| self.read(buf))
    }
    fn send(&mut self, msg: &Json, limit: usize) -> Result<()> {
        let bytes = serde_json::to_vec(msg)?;
        ensure!(bytes.len() <= limit, "MCP メッセージが大きすぎます");
        self.write(&(bytes.len() as u32).to_le_bytes())?;
        self.write(&bytes)
    }
    fn handle(&mut self, tx: &mpsc::SyncSender<Call>, signal: &dyn Fn()) -> Result<()> {
        let payload = self.receive(REQUEST)?;
        let name = payload["name"].as_str().unwrap_or_default();
        let reply_limit = reply_capacity(name);
        let render = mme_response(name);
        let deadline = if render { None } else { self.deadline };
        let result = editor_reply(payload, tx, signal, deadline, || {
            if !render { return self.check(); }
            ensure!(!self.stop.load(Ordering::Acquire), TIMEOUT);
            // No message bytes are consumed. EOF signals cancellation.
            let mut b = 0u8;
            // SAFETY: the socket is open for this call and b has room for one byte.
            let n = unsafe { libc::recv(self.stream.as_raw_fd(),
                std::ptr::addr_of_mut!(b).cast(), 1, libc::MSG_PEEK | libc::MSG_DONTWAIT) };
            if n < 0 {
                let error = io::Error::last_os_error();
                if !matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) {
                    return Err(error).context(TIMEOUT);
                }
            }
            ensure!(n != 0, TIMEOUT);
            Ok(())
        })?;
        if render { self.deadline = None; }
        self.send(&result, reply_limit)
    }
}

pub(super) fn serve(server: Server, tx: mpsc::SyncSender<Call>,
        stop: Arc<AtomicBool>, signal: Arc<dyn Fn() + Send + Sync>) {
    while !stop.load(Ordering::Acquire) {
        match server.listener.accept() {
            Ok((stream, _)) => {
                if verify(&stream).is_ok() {
                    let mut c = Channel { stream, stop: &stop, deadline: Some(Instant::now() + Duration::from_secs(12)) };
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

fn request(name: &str, args: &Json) -> Result<UnixStream> {
    let stream = UnixStream::connect(endpoint()?).context(OFFLINE)?;
    verify(&stream)?;
    let mut c = Channel { stream, stop: &AtomicBool::new(false),
                          deadline: Some(Instant::now() + Duration::from_secs(15)) };
    c.send(&json!({"name":name, "args":args}), REQUEST)?;
    Ok(c.stream)
}

#[cfg(test)]
pub(super) fn pending_preview() -> Result<UnixStream> {
    request("preview_mme", &json!({}))
}

pub(super) fn invoke(name: &str, args: &Json) -> Result<Json> {
    let deadline = (!mme_response(name)).then(|| Instant::now() + Duration::from_secs(15));
    let mut c = Channel {stream: request(name, args)?, stop: &AtomicBool::new(false), deadline};
    let mut response = c.receive(reply_capacity(name))?;
    if let Some(msg) = response["error"].as_str() { bail!("{msg}"); }
    ensure!(response["result"].is_object(), TIMEOUT);
    Ok(response["result"].take())
}
