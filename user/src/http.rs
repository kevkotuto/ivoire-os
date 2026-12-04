//! Plain HTTP/1.1 GET using the system proxy policy and caller-owned capabilities.
use core::fmt::{self, Write};
use core::net::SocketAddrV4;

#[path = "http_policy.rs"]
mod policy;

struct SocketWriter(u64);

impl Write for SocketWriter {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        if crate::write_all(self.0, text.as_bytes()) {
            Ok(())
        } else {
            Err(fmt::Error)
        }
    }
}

/// Missing or empty /etc/http.proxy selects a direct connection. Invalid or
/// unreadable configuration fails the request so it cannot bypass the proxy.
pub fn system_proxy(root: u64) -> Result<Option<SocketAddrV4>, i64> {
    let fd = crate::openat(root, b"etc/http.proxy", crate::open::READ);
    if fd == crate::ENOENT {
        return Ok(None);
    }
    if fd < 0 {
        return Err(fd);
    }
    let mut record = [0u8; 64];
    let n = crate::pread(fd as u64, &mut record, 0);
    crate::cap_close(fd as u64);
    if n < 0 {
        return Err(n);
    }
    if n as usize == record.len() {
        return Err(crate::EINVAL);
    }
    policy::parse(&record[..n as usize]).map_err(|_| crate::EINVAL)
}

/// Connect a fresh TCP socket and send one GET for an IPv4 origin. The caller
/// reads the status, headers and body from the socket and closes it on all paths.
pub fn get_ipv4(socket: u64, root: u64, origin: SocketAddrV4, path: &str) -> Result<(), i64> {
    if origin.port() == 0
        || !path.starts_with('/')
        || !path.bytes().all(|c| c.is_ascii_graphic() && c != b'#')
    {
        return Err(crate::EINVAL);
    }
    let proxy = system_proxy(root)?;
    let peer = proxy.unwrap_or(origin);
    let status = crate::connect(socket, peer.ip().octets(), peer.port());
    if status < 0 {
        return Err(status);
    }
    let mut output = SocketWriter(socket);
    if proxy.is_some() {
        write!(output, "GET http://{origin}{path} HTTP/1.1\r\n").map_err(|_| crate::EPIPE)?;
    } else {
        write!(output, "GET {path} HTTP/1.1\r\n").map_err(|_| crate::EPIPE)?;
    }
    write!(output, "Host: {origin}\r\nConnection: close\r\n\r\n").map_err(|_| crate::EPIPE)
}
