//! A small, blocking SFTP version 3 client (draft-ietf-secsh-filexfer-02) over any byte
//! stream: in Meninx the stdin / stdout of `ssh -s <host> sftp` (`docs/ssh-workspace.md`).
//! One request at a time (the caller holds the connection's lock); only what the remote
//! file tools need: realpath, stat / lstat, list, read, write, mkdir, rename, remove.

use std::io::{Read, Write};

const INIT: u8 = 1;
const VERSION: u8 = 2;
const OPEN: u8 = 3;
const CLOSE: u8 = 4;
const READ: u8 = 5;
const WRITE: u8 = 6;
const LSTAT: u8 = 7;
const OPENDIR: u8 = 11;
const READDIR: u8 = 12;
const REMOVE: u8 = 13;
const MKDIR: u8 = 14;
const RMDIR: u8 = 15;
const REALPATH: u8 = 16;
const STAT: u8 = 17;
const RENAME: u8 = 18;
const EXTENDED: u8 = 200;
const STATUS: u8 = 101;
const HANDLE: u8 = 102;
const DATA: u8 = 103;
const NAME: u8 = 104;
const ATTRS: u8 = 105;

const ATTR_SIZE: u32 = 0x1;
const ATTR_UIDGID: u32 = 0x2;
const ATTR_PERMISSIONS: u32 = 0x4;
const ATTR_ACMODTIME: u32 = 0x8;
const ATTR_EXTENDED: u32 = 0x8000_0000;

/// `SSH_FXF_*` open flags.
pub const FXF_READ: u32 = 0x1;
pub const FXF_WRITE: u32 = 0x2;
pub const FXF_CREAT: u32 = 0x8;
pub const FXF_TRUNC: u32 = 0x10;
pub const FXF_EXCL: u32 = 0x20;

/// Status codes (`SSH_FX_*`).
pub const FX_EOF: u32 = 1;
pub const FX_NO_SUCH_FILE: u32 = 2;
pub const FX_PERMISSION_DENIED: u32 = 3;
pub const FX_FAILURE: u32 = 4;

/// Read / write piece (OpenSSH serves up to 255 KiB per read).
const CHUNK: usize = 64 * 1024;
/// Largest packet accepted from the server.
const MAX_PACKET: usize = 1024 * 1024;

/// What went wrong.
#[derive(Debug)]
pub enum SftpError {
    /// The stream failed or the server spoke nonsense: the connection is unusable.
    Io(std::io::Error),
    /// The server answered a request with a status other than OK.
    Status { code: u32, message: String },
}

impl std::fmt::Display for SftpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SftpError::Io(e) => write!(f, "sftp connection: {e}"),
            SftpError::Status { code, message } => write!(f, "sftp status {code}: {message}"),
        }
    }
}

impl From<std::io::Error> for SftpError {
    fn from(e: std::io::Error) -> Self {
        SftpError::Io(e)
    }
}

fn bad(what: &str) -> SftpError {
    SftpError::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, what.to_owned()))
}

pub type Result<T> = std::result::Result<T, SftpError>;

/// File attributes (the fields Meninx uses).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Attrs {
    pub size: Option<u64>,
    /// POSIX mode bits (type and permissions).
    pub perm: Option<u32>,
    /// Owner and group ids (a refused folder says whose it is).
    pub uid: Option<u32>,
    pub gid: Option<u32>,
    /// Modification time, Unix seconds.
    pub mtime: Option<u32>,
}

impl Attrs {
    fn kind_bits(&self) -> u32 {
        self.perm.unwrap_or(0) & 0o170_000
    }
    pub fn is_dir(&self) -> bool {
        self.kind_bits() == 0o040_000
    }
    pub fn is_link(&self) -> bool {
        self.kind_bits() == 0o120_000
    }
    pub fn is_file(&self) -> bool {
        self.kind_bits() == 0o100_000
    }
    /// No write bit for anyone.
    pub fn readonly(&self) -> bool {
        self.perm.is_some_and(|p| p & 0o222 == 0)
    }
}

/// One directory entry.
#[derive(Debug, Clone)]
pub struct DirEntry {
    pub name: String,
    pub attrs: Attrs,
}

/// Packet writer.
#[derive(Default)]
struct Buf(Vec<u8>);

impl Buf {
    fn u8(&mut self, v: u8) -> &mut Self {
        self.0.push(v);
        self
    }
    fn u32(&mut self, v: u32) -> &mut Self {
        self.0.extend_from_slice(&v.to_be_bytes());
        self
    }
    fn u64(&mut self, v: u64) -> &mut Self {
        self.0.extend_from_slice(&v.to_be_bytes());
        self
    }
    fn bytes(&mut self, b: &[u8]) -> &mut Self {
        self.u32(b.len() as u32);
        self.0.extend_from_slice(b);
        self
    }
    fn str(&mut self, s: &str) -> &mut Self {
        self.bytes(s.as_bytes())
    }
}

/// Packet reader.
struct Cur<'a>(&'a [u8]);

impl<'a> Cur<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8]> {
        if self.0.len() < n {
            return Err(bad("short packet"));
        }
        let (a, b) = self.0.split_at(n);
        self.0 = b;
        Ok(a)
    }
    fn u8(&mut self) -> Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into().expect("4")))
    }
    fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_be_bytes(self.take(8)?.try_into().expect("8")))
    }
    fn bytes(&mut self) -> Result<&'a [u8]> {
        let n = self.u32()? as usize;
        self.take(n)
    }
    fn string(&mut self) -> Result<String> {
        Ok(String::from_utf8_lossy(self.bytes()?).into_owned())
    }
    fn attrs(&mut self) -> Result<Attrs> {
        let flags = self.u32()?;
        let mut a = Attrs::default();
        if flags & ATTR_SIZE != 0 {
            a.size = Some(self.u64()?);
        }
        if flags & ATTR_UIDGID != 0 {
            a.uid = Some(self.u32()?);
            a.gid = Some(self.u32()?);
        }
        if flags & ATTR_PERMISSIONS != 0 {
            a.perm = Some(self.u32()?);
        }
        if flags & ATTR_ACMODTIME != 0 {
            self.u32()?;
            a.mtime = Some(self.u32()?);
        }
        if flags & ATTR_EXTENDED != 0 {
            for _ in 0..self.u32()? {
                self.bytes()?;
                self.bytes()?;
            }
        }
        Ok(a)
    }
}

/// An SFTP session over `r` (server -> us) and `w` (us -> server).
pub struct Sftp<R, W> {
    r: R,
    w: W,
    next_id: u32,
    /// Extensions the server announced (`posix-rename@openssh.com` ...).
    pub extensions: Vec<String>,
}

impl<R: Read, W: Write> Sftp<R, W> {
    /// Send `SSH_FXP_INIT` (version 3) and read the server's version.
    pub fn handshake(r: R, w: W) -> Result<Self> {
        let mut s = Sftp {
            r,
            w,
            next_id: 1,
            extensions: Vec::new(),
        };
        let mut b = Buf::default();
        b.u8(INIT).u32(3);
        s.send(&b.0)?;
        let pkt = s.recv()?;
        let mut c = Cur(&pkt);
        if c.u8()? != VERSION {
            return Err(bad("no SSH_FXP_VERSION"));
        }
        let v = c.u32()?;
        if v < 3 {
            return Err(bad("SFTP version below 3"));
        }
        while !c.0.is_empty() {
            let name = c.string()?;
            c.bytes()?;
            s.extensions.push(name);
        }
        Ok(s)
    }

    fn send(&mut self, payload: &[u8]) -> Result<()> {
        self.w.write_all(&(payload.len() as u32).to_be_bytes())?;
        self.w.write_all(payload)?;
        self.w.flush()?;
        Ok(())
    }

    fn recv(&mut self) -> Result<Vec<u8>> {
        let mut len = [0u8; 4];
        self.r.read_exact(&mut len)?;
        let n = u32::from_be_bytes(len) as usize;
        if n == 0 || n > MAX_PACKET {
            return Err(bad("bad packet length"));
        }
        let mut buf = vec![0u8; n];
        self.r.read_exact(&mut buf)?;
        Ok(buf)
    }

    /// Send a request of `kind` whose body is built by `body`, and return the reply's type
    /// and the rest of its payload (after the id).
    fn call(&mut self, kind: u8, body: impl FnOnce(&mut Buf)) -> Result<(u8, Vec<u8>)> {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let mut b = Buf::default();
        b.u8(kind).u32(id);
        body(&mut b);
        self.send(&b.0)?;
        let pkt = self.recv()?;
        let mut c = Cur(&pkt);
        let t = c.u8()?;
        if c.u32()? != id {
            return Err(bad("reply to another request"));
        }
        Ok((t, c.0.to_vec()))
    }

    fn status(rest: &[u8]) -> Result<(u32, String)> {
        let mut c = Cur(rest);
        let code = c.u32()?;
        let message = if c.0.is_empty() { String::new() } else { c.string()? };
        Ok((code, message))
    }

    /// A reply that must be a status: OK -> `()`, anything else -> its error.
    fn expect_ok(t: u8, rest: &[u8]) -> Result<()> {
        if t != STATUS {
            return Err(bad("expected a status"));
        }
        match Self::status(rest)? {
            (0, _) => Ok(()),
            (code, message) => Err(SftpError::Status { code, message }),
        }
    }

    fn fail(t: u8, rest: &[u8]) -> SftpError {
        if t == STATUS {
            match Self::status(rest) {
                Ok((code, message)) => SftpError::Status { code, message },
                Err(e) => e,
            }
        } else {
            bad("unexpected reply")
        }
    }

    /// The canonical absolute form of `path` (`.` = the login folder).
    pub fn realpath(&mut self, path: &str) -> Result<String> {
        let (t, rest) = self.call(REALPATH, |b| {
            b.str(path);
        })?;
        if t != NAME {
            return Err(Self::fail(t, &rest));
        }
        let mut c = Cur(&rest);
        if c.u32()? < 1 {
            return Err(bad("empty realpath"));
        }
        c.string()
    }

    fn attrs_call(&mut self, kind: u8, path: &str) -> Result<Attrs> {
        let (t, rest) = self.call(kind, |b| {
            b.str(path);
        })?;
        if t != ATTRS {
            return Err(Self::fail(t, &rest));
        }
        Cur(&rest).attrs()
    }

    /// Attributes, following links.
    pub fn stat(&mut self, path: &str) -> Result<Attrs> {
        self.attrs_call(STAT, path)
    }

    /// Attributes of the entry itself.
    pub fn lstat(&mut self, path: &str) -> Result<Attrs> {
        self.attrs_call(LSTAT, path)
    }

    fn handle(&mut self, kind: u8, body: impl FnOnce(&mut Buf)) -> Result<Vec<u8>> {
        let (t, rest) = self.call(kind, body)?;
        if t != HANDLE {
            return Err(Self::fail(t, &rest));
        }
        Ok(Cur(&rest).bytes()?.to_vec())
    }

    fn close(&mut self, h: &[u8]) -> Result<()> {
        let (t, rest) = self.call(CLOSE, |b| {
            b.bytes(h);
        })?;
        Self::expect_ok(t, &rest)
    }

    /// The entries of folder `path` (without `.` and `..`).
    pub fn list(&mut self, path: &str) -> Result<Vec<DirEntry>> {
        let h = self.handle(OPENDIR, |b| {
            b.str(path);
        })?;
        let mut out = Vec::new();
        let res = loop {
            let (t, rest) = match self.call(READDIR, |b| {
                b.bytes(&h);
            }) {
                Ok(r) => r,
                Err(e) => break Err(e),
            };
            if t == STATUS {
                match Self::status(&rest) {
                    Ok((FX_EOF, _)) => break Ok(()),
                    Ok((code, message)) => break Err(SftpError::Status { code, message }),
                    Err(e) => break Err(e),
                }
            }
            if t != NAME {
                break Err(bad("unexpected readdir reply"));
            }
            let parsed = (|| -> Result<()> {
                let mut c = Cur(&rest);
                for _ in 0..c.u32()? {
                    let name = c.string()?;
                    c.bytes()?; // longname
                    let attrs = c.attrs()?;
                    if name != "." && name != ".." {
                        out.push(DirEntry { name, attrs });
                    }
                }
                Ok(())
            })();
            if let Err(e) = parsed {
                break Err(e);
            }
        };
        let closed = self.close(&h);
        res?;
        closed?;
        Ok(out)
    }

    /// Up to `max` bytes of file `path` from its start, and its attributes (fstat-free: the
    /// stat before reading).
    pub fn read(&mut self, path: &str, max: u64) -> Result<Vec<u8>> {
        let h = self.handle(OPEN, |b| {
            b.str(path).u32(FXF_READ).u32(0);
        })?;
        let mut out: Vec<u8> = Vec::new();
        let res = loop {
            if out.len() as u64 >= max {
                break Ok(());
            }
            let want = CHUNK.min((max - out.len() as u64) as usize) as u32;
            let off = out.len() as u64;
            let (t, rest) = match self.call(READ, |b| {
                b.bytes(&h).u64(off).u32(want);
            }) {
                Ok(r) => r,
                Err(e) => break Err(e),
            };
            if t == DATA {
                match Cur(&rest).bytes() {
                    Ok([]) => break Ok(()),
                    Ok(d) => out.extend_from_slice(d),
                    Err(e) => break Err(e),
                }
            } else if t == STATUS && Self::status(&rest).is_ok_and(|(c, _)| c == FX_EOF) {
                break Ok(());
            } else {
                break Err(Self::fail(t, &rest));
            }
        };
        let closed = self.close(&h);
        res?;
        closed?;
        Ok(out)
    }

    /// Write `data` as the whole content of `path` (created when missing; `exclusive`: fail
    /// when it exists).
    pub fn write(&mut self, path: &str, data: &[u8], exclusive: bool) -> Result<()> {
        let flags = FXF_WRITE | FXF_CREAT | if exclusive { FXF_EXCL } else { FXF_TRUNC };
        let h = self.handle(OPEN, |b| {
            // Attributes: none (the server's umask decides the mode of a new file).
            b.str(path).u32(flags).u32(0);
        })?;
        let mut res = Ok(());
        for (i, piece) in data.chunks(CHUNK).enumerate() {
            let off = (i * CHUNK) as u64;
            let r = self
                .call(WRITE, |b| {
                    b.bytes(&h).u64(off).bytes(piece);
                })
                .and_then(|(t, rest)| Self::expect_ok(t, &rest));
            if r.is_err() {
                res = r;
                break;
            }
        }
        let closed = self.close(&h);
        res?;
        closed
    }

    pub fn mkdir(&mut self, path: &str) -> Result<()> {
        let (t, rest) = self.call(MKDIR, |b| {
            b.str(path).u32(0);
        })?;
        Self::expect_ok(t, &rest)
    }

    pub fn rmdir(&mut self, path: &str) -> Result<()> {
        let (t, rest) = self.call(RMDIR, |b| {
            b.str(path);
        })?;
        Self::expect_ok(t, &rest)
    }

    pub fn remove(&mut self, path: &str) -> Result<()> {
        let (t, rest) = self.call(REMOVE, |b| {
            b.str(path);
        })?;
        Self::expect_ok(t, &rest)
    }

    /// Rename `from` to `to`; `replace`: over an existing file (OpenSSH's
    /// `posix-rename@openssh.com`; plain SFTP v3 refuses an existing target).
    pub fn rename(&mut self, from: &str, to: &str, replace: bool) -> Result<()> {
        let posix = "posix-rename@openssh.com";
        let (t, rest) = if replace && self.extensions.iter().any(|e| e == posix) {
            self.call(EXTENDED, |b| {
                b.str(posix).str(from).str(to);
            })?
        } else {
            self.call(RENAME, |b| {
                b.str(from).str(to);
            })?
        };
        Self::expect_ok(t, &rest)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attrs_parse() {
        let mut b = Buf::default();
        b.u32(ATTR_SIZE | ATTR_UIDGID | ATTR_PERMISSIONS | ATTR_ACMODTIME | ATTR_EXTENDED)
            .u64(42)
            .u32(1000)
            .u32(1000)
            .u32(0o100_644)
            .u32(5)
            .u32(1_700_000_000)
            .u32(1)
            .str("a")
            .str("b");
        let a = Cur(&b.0).attrs().unwrap();
        assert_eq!(a.size, Some(42));
        assert_eq!((a.uid, a.gid), (Some(1000), Some(1000)));
        assert_eq!(a.mtime, Some(1_700_000_000));
        assert!(a.is_file() && !a.is_dir() && !a.readonly());
        assert!(Attrs { perm: Some(0o040_555), ..Default::default() }.readonly());
    }

    #[test]
    fn short_packets_fail() {
        assert!(Cur(&[0, 0, 0, 9, 1]).bytes().is_err());
        assert!(Cur(&[]).u32().is_err());
    }
}
