//! On-disk syntax shared by the native Settings app and HTTP clients.
use core::net::SocketAddrV4;

pub fn parse(bytes: &[u8]) -> Result<Option<SocketAddrV4>, ()> {
    let text = core::str::from_utf8(bytes).map_err(|_| ())?.trim();
    if text.is_empty() {
        return Ok(None);
    }
    let proxy: SocketAddrV4 = text.parse().map_err(|_| ())?;
    let ip = proxy.ip();
    if proxy.port() == 0 || ip.is_unspecified() || ip.is_multicast() || ip.is_broadcast() {
        return Err(());
    }
    Ok(Some(proxy))
}
