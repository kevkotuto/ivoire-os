//! Exercise the SDK's HTTP wire requests with a real loopback TCP listener.
//! The shim implements the ivOS file/socket capability calls used by the SDK.
#[path = "../user/src/http.rs"]
mod http;

use std::cell::RefCell;
use std::io::{BufRead, BufReader, Write};
use std::net::{Ipv4Addr, SocketAddrV4, TcpListener, TcpStream};

pub const ENOENT: i64 = -2;
pub const EINVAL: i64 = -22;
pub const EPIPE: i64 = -32;
pub mod open {
    pub const READ: u64 = 32;
}
thread_local! {
    static RECORD: RefCell<Option<Vec<u8>>> = const { RefCell::new(None) };
    static STREAM: RefCell<Option<TcpStream>> = const { RefCell::new(None) };
}
pub fn openat(_: u64, name: &[u8], _: u64) -> i64 {
    assert_eq!(name, b"etc/http.proxy");
    RECORD.with(|r| if r.borrow().is_some() { 1 } else { ENOENT })
}
pub fn pread(_: u64, output: &mut [u8], _: u64) -> i64 {
    RECORD.with(|r| {
        let record = r.borrow();
        let bytes = record.as_ref().unwrap();
        let n = bytes.len().min(output.len());
        output[..n].copy_from_slice(&bytes[..n]);
        n as i64
    })
}
pub fn cap_close(_: u64) {}
pub fn connect(_: u64, ip: [u8; 4], port: u16) -> i64 {
    STREAM
        .with(|s| *s.borrow_mut() = Some(TcpStream::connect((Ipv4Addr::from(ip), port)).unwrap()));
    0
}
pub fn write_all(_: u64, data: &[u8]) -> bool {
    STREAM.with(|s| s.borrow_mut().as_mut().unwrap().write_all(data).is_ok())
}

#[test]
fn direct_and_proxy_wire_requests() {
    for proxy in [false, true] {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let local = SocketAddrV4::new(Ipv4Addr::LOCALHOST, listener.local_addr().unwrap().port());
        let origin = if proxy {
            "192.0.2.8:8080".parse().unwrap()
        } else {
            local
        };
        RECORD.with(|r| *r.borrow_mut() = proxy.then(|| local.to_string().into_bytes()));
        http::get_ipv4(0, 0, origin, "/a?q=1").unwrap();
        let (stream, _) = listener.accept().unwrap();
        let lines: Vec<_> = BufReader::new(stream)
            .lines()
            .map(Result::unwrap)
            .take_while(|s| !s.is_empty())
            .collect();
        let target = if proxy {
            format!("http://{origin}/a?q=1")
        } else {
            "/a?q=1".into()
        };
        assert_eq!(
            lines,
            [
                format!("GET {target} HTTP/1.1"),
                format!("Host: {origin}"),
                "Connection: close".into()
            ]
        );
    }
}

#[test]
fn invalid_proxy_fails_before_connect() {
    for value in ["127.0.0.1:0", "224.1.2.3:80", "bad proxy"] {
        RECORD.with(|r| *r.borrow_mut() = Some(value.as_bytes().to_vec()));
        assert_eq!(
            http::get_ipv4(0, 0, "192.0.2.8:80".parse().unwrap(), "/"),
            Err(EINVAL)
        );
    }
}
