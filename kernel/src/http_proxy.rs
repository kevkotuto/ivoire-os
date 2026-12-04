//! Application HTTP policy, stored in /etc/http.proxy for SDK clients.
use core::net::SocketAddrV4;

#[path = "../../user/src/http_policy.rs"]
mod policy;

pub fn current() -> Option<SocketAddrV4> {
    let record = crate::vfs::network_preference(b"http.proxy").ok()?;
    policy::parse(&record).ok().flatten()
}

pub fn set(value: &str) -> Result<(), u64> {
    let value = value.trim();
    policy::parse(value.as_bytes()).map_err(|_| crate::sysabi::EINVAL)?;
    crate::vfs::set_network_preference(b"http.proxy", value.as_bytes())
}
