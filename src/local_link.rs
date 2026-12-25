//! The local connection between Molly and the tools it runs for agents (the browser MCP
//! server, the `molly terminal` CLI): a Unix socket on macOS and Linux, kept 0600, and
//! loopback TCP on Windows, where the chosen port and a word are kept in the same file.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

/// One end of a stream, per platform.
enum Stream {
    #[cfg(unix)]
    Unix(std::os::unix::net::UnixStream),
    #[cfg(windows)]
    Tcp(std::net::TcpStream),
}

impl Stream {
    fn try_clone(&self) -> std::io::Result<Stream> {
        match self {
            #[cfg(unix)]
            Stream::Unix(s) => Ok(Stream::Unix(s.try_clone()?)),
            #[cfg(windows)]
            Stream::Tcp(s) => Ok(Stream::Tcp(s.try_clone()?)),
        }
    }
}

impl std::io::Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            #[cfg(unix)]
            Stream::Unix(s) => std::io::Read::read(s, buf),
            #[cfg(windows)]
            Stream::Tcp(s) => std::io::Read::read(s, buf),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            #[cfg(unix)]
            Stream::Unix(s) => Write::write(s, buf),
            #[cfg(windows)]
            Stream::Tcp(s) => Write::write(s, buf),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            #[cfg(unix)]
            Stream::Unix(s) => Write::flush(s),
            #[cfg(windows)]
            Stream::Tcp(s) => Write::flush(s),
        }
    }
}

/// One tool's connection: it writes a request line and reads an answer line.
pub struct Conn {
    reader: BufReader<Stream>,
    writer: Stream,
    /// The word the other end begins with, until it has.
    #[cfg(windows)]
    word: Option<String>,
}

impl Conn {
    fn new(stream: Stream) -> std::io::Result<Conn> {
        let writer = stream.try_clone()?;
        Ok(Conn {
            reader: BufReader::new(stream),
            writer,
            #[cfg(windows)]
            word: None,
        })
    }

    /// Reads the word before anything else.
    #[cfg(windows)]
    fn begin(&mut self) -> std::io::Result<()> {
        use std::io::Read;
        let Some(word) = &self.word else { return Ok(()) };
        let mut said = String::new();
        self.reader.by_ref().take(word.len() as u64 + 1).read_line(&mut said)?;
        if said.strip_suffix('\n') != Some(word) {
            let Stream::Tcp(s) = &self.writer;
            let _ = s.shutdown(std::net::Shutdown::Both);
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        self.word = None;
        Ok(())
    }

    pub fn set_read_timeout(&self, timeout: std::time::Duration) -> std::io::Result<()> {
        match self.reader.get_ref() {
            #[cfg(unix)]
            Stream::Unix(s) => s.set_read_timeout(Some(timeout)),
            #[cfg(windows)]
            Stream::Tcp(s) => s.set_read_timeout(Some(timeout)),
        }
    }

    pub fn read_bounded(&mut self, limit: u64) -> std::io::Result<String> {
        use std::io::Read;
        #[cfg(windows)]
        self.begin()?;
        let mut line = String::new();
        self.reader.by_ref().take(limit).read_line(&mut line)?;
        if !line.ends_with('\n') {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "Incomplete or oversized host message."));
        }
        Ok(line)
    }

    /// One line from the other end (empty when it closed).
    pub fn read_line(&mut self) -> std::io::Result<String> {
        #[cfg(windows)]
        self.begin()?;
        let mut line = String::new();
        self.reader.read_line(&mut line)?;
        Ok(line)
    }

    /// One line back.
    pub fn reply(&mut self, line: &str) -> std::io::Result<()> {
        #[cfg(windows)]
        if self.word.is_some() {
            return Err(std::io::ErrorKind::PermissionDenied.into());
        }
        writeln!(self.writer, "{line}")?;
        self.writer.flush()
    }
}

/// The app's end: listening for tools.
pub struct Listener {
    #[cfg(unix)]
    inner: std::os::unix::net::UnixListener,
    #[cfg(windows)]
    inner: std::net::TcpListener,
    #[cfg(windows)]
    word: Option<String>,
    path: PathBuf,
}

impl Listener {
    /// Listens at `path`, replacing an old one.
    pub fn bind(path: &Path) -> std::io::Result<Listener> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let _ = std::fs::remove_file(path);
        #[cfg(unix)]
        let inner = {
            let listener = std::os::unix::net::UnixListener::bind(path)?;
            // Only this user can drive the app.
            let _ = std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o600));
            listener
        };
        #[cfg(windows)]
        let (inner, word) = {
            let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
            let word = crate::host::random_id();
            // The port stands in for the socket's name; the file is how tools find it.
            std::fs::write(path, format!("{} {word}", listener.local_addr()?.port()))?;
            (listener, word)
        };
        Ok(Listener {
            inner,
            #[cfg(windows)]
            word: Some(word),
            path: path.to_path_buf(),
        })
    }

    /// [`Listener::bind`], for a host, which other computers reach through a tunnel. They
    /// know only its address.
    pub fn bind_host(path: &Path) -> std::io::Result<Listener> {
        #[allow(unused_mut)]
        let mut listener = Listener::bind(path)?;
        #[cfg(windows)]
        {
            listener.word = None;
            std::fs::write(path, listener.inner.local_addr()?.port().to_string())?;
        }
        Ok(listener)
    }

    /// Waits for the next tool to connect.
    pub fn accept(&self) -> std::io::Result<Conn> {
        #[cfg(unix)]
        {
            let (stream, _) = self.inner.accept()?;
            Conn::new(Stream::Unix(stream))
        }
        #[cfg(windows)]
        {
            let (stream, _) = self.inner.accept()?;
            let mut conn = Conn::new(Stream::Tcp(stream))?;
            conn.word = self.word.clone();
            Ok(conn)
        }
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Connects to the app listening at `path`.
pub fn connect(path: &Path) -> std::io::Result<Conn> {
    #[cfg(unix)]
    {
        Conn::new(Stream::Unix(std::os::unix::net::UnixStream::connect(path)?))
    }
    #[cfg(windows)]
    {
        let text = std::fs::read_to_string(path)?;
        let mut parts = text.split_whitespace();
        let port: u16 = parts
            .next()
            .unwrap_or_default()
            .parse()
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, "no port in Molly's socket file"))?;
        let mut conn = Conn::new(Stream::Tcp(std::net::TcpStream::connect(("127.0.0.1", port))?))?;
        // One that leads to another computer has none.
        if let Some(word) = parts.next() {
            conn.reply(word)?;
        }
        Ok(conn)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tool_and_the_app_exchange_a_line() {
        let dir = std::env::temp_dir().join(format!("molly-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("app.sock");
        let listener = Listener::bind(&path).expect("listening");
        let tool = std::thread::spawn(move || {
            let mut conn = connect(&path).expect("connected");
            conn.reply(r#"{"cmd":"list"}"#).unwrap();
            conn.read_line().unwrap()
        });
        let mut conn = listener.accept().expect("a connection");
        assert_eq!(conn.read_line().unwrap(), "{\"cmd\":\"list\"}\n");
        conn.reply(r#"{"ok":true}"#).unwrap();
        assert_eq!(tool.join().unwrap(), "{\"ok\":true}\n");
        drop(listener);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_host_is_reached_through_a_tunnel_that_knows_only_its_address() {
        let dir = std::env::temp_dir().join(format!("molly-tunnel-{}", std::process::id()));
        let path = dir.join("host.sock");
        let listener = Listener::bind_host(&path).unwrap();
        #[cfg(windows)]
        assert_eq!(std::fs::read_to_string(&path).unwrap(), listener.inner.local_addr().unwrap().port().to_string());
        let tool = std::thread::spawn(move || {
            let mut conn = connect(&path).unwrap();
            conn.reply("{}").unwrap();
            conn.read_line().unwrap()
        });
        let mut conn = listener.accept().unwrap();
        assert_eq!(conn.read_line().unwrap(), "{}\n", "nothing comes before what it asks");
        conn.reply("yes").unwrap();
        assert_eq!(tool.join().unwrap(), "yes\n");
        drop(listener);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
