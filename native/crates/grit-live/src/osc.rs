//! OSC 1.0 over UDP. Packets are untrusted: every length is checked, and
//! nesting and message counts are bounded.

use crate::{lock, Notify};
use std::collections::VecDeque;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

const MAX_DEPTH: usize = 8;
const MAX_MESSAGES: usize = 256;
const MAX_ARGS: usize = 256;
/// Messages kept for [`OscReceiver::drain`]; the oldest are discarded beyond this.
const QUEUE: usize = 1024;

#[derive(Clone, Debug, PartialEq)]
pub enum OscArg {
    Int(i32),
    Float(f32),
    String(String),
    Blob(Vec<u8>),
    Long(i64),
    Double(f64),
    Time(u64),
    Char(char),
    /// RGBA colour or MIDI message.
    Bytes4([u8; 4]),
    Bool(bool),
    Nil,
    Impulse,
}

impl OscArg {
    /// Numeric and boolean arguments as a number, for mapping onto controls.
    pub fn as_f32(&self) -> Option<f32> {
        let v = match *self {
            OscArg::Int(v) => v as f32,
            OscArg::Float(v) => v,
            OscArg::Long(v) => v as f32,
            OscArg::Double(v) => v as f32,
            OscArg::Bool(v) => f32::from(u8::from(v)),
            _ => return None,
        };
        v.is_finite().then_some(v)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct OscMessage {
    pub address: String,
    pub args: Vec<OscArg>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OscError {
    Truncated,
    Malformed,
    UnknownType,
    TooLarge,
}

impl std::fmt::Display for OscError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            OscError::Truncated => "truncated OSC packet",
            OscError::Malformed => "malformed OSC packet",
            OscError::UnknownType => "unsupported OSC argument type",
            OscError::TooLarge => "OSC packet exceeds limits",
        })
    }
}

impl std::error::Error for OscError {}

fn take<'a>(d: &mut &'a [u8], n: usize) -> Result<&'a [u8], OscError> {
    let (head, tail) = d.split_at_checked(n).ok_or(OscError::Truncated)?;
    *d = tail;
    Ok(head)
}

fn array<const N: usize>(d: &mut &[u8]) -> Result<[u8; N], OscError> {
    take(d, N)?.try_into().map_err(|_| OscError::Truncated)
}

/// A NUL-terminated string padded to a multiple of four.
fn string(d: &mut &[u8]) -> Result<String, OscError> {
    let len = d.iter().position(|&b| b == 0).ok_or(OscError::Truncated)?;
    let raw = take(d, (len + 4) & !3)?;
    String::from_utf8(raw[..len].to_vec()).map_err(|_| OscError::Malformed)
}

/// Parse one datagram, flattening bundles in order (time tags are ignored:
/// everything applies on arrival). Any error rejects the whole packet.
pub fn parse(packet: &[u8]) -> Result<Vec<OscMessage>, OscError> {
    let mut out = Vec::new();
    element(packet, 0, &mut out)?;
    Ok(out)
}

fn element(mut d: &[u8], depth: usize, out: &mut Vec<OscMessage>) -> Result<(), OscError> {
    if let Some(rest) = d.strip_prefix(b"#bundle\0") {
        if depth >= MAX_DEPTH {
            return Err(OscError::TooLarge);
        }
        d = rest;
        take(&mut d, 8)?;
        while !d.is_empty() {
            let size = u32::from_be_bytes(array(&mut d)?) as usize;
            if !size.is_multiple_of(4) {
                return Err(OscError::Malformed);
            }
            element(take(&mut d, size)?, depth + 1, out)?;
        }
        return Ok(());
    }
    if out.len() >= MAX_MESSAGES {
        return Err(OscError::TooLarge);
    }
    let address = string(&mut d)?;
    if !address.starts_with('/') {
        return Err(OscError::Malformed);
    }
    let mut args = Vec::new();
    // Very old senders omit the type tag string altogether.
    if !d.is_empty() {
        let tags = string(&mut d)?;
        let tags = tags.strip_prefix(',').ok_or(OscError::Malformed)?;
        for tag in tags.chars() {
            if args.len() >= MAX_ARGS {
                return Err(OscError::TooLarge);
            }
            args.push(match tag {
                'i' => OscArg::Int(i32::from_be_bytes(array(&mut d)?)),
                'f' => OscArg::Float(f32::from_be_bytes(array(&mut d)?)),
                's' | 'S' => OscArg::String(string(&mut d)?),
                'b' => {
                    let n = u32::from_be_bytes(array(&mut d)?) as usize;
                    if n > d.len() {
                        return Err(OscError::Truncated);
                    }
                    let raw = take(&mut d, n.next_multiple_of(4))?;
                    OscArg::Blob(raw[..n].to_vec())
                }
                'h' => OscArg::Long(i64::from_be_bytes(array(&mut d)?)),
                'd' => OscArg::Double(f64::from_be_bytes(array(&mut d)?)),
                't' => OscArg::Time(u64::from_be_bytes(array(&mut d)?)),
                'c' => OscArg::Char(
                    char::from_u32(u32::from_be_bytes(array(&mut d)?)).ok_or(OscError::Malformed)?,
                ),
                'r' | 'm' => OscArg::Bytes4(array(&mut d)?),
                'T' => OscArg::Bool(true),
                'F' => OscArg::Bool(false),
                'N' => OscArg::Nil,
                'I' => OscArg::Impulse,
                '[' | ']' => continue, // array grouping is flattened
                _ => return Err(OscError::UnknownType),
            });
        }
    }
    if !d.is_empty() {
        return Err(OscError::Malformed);
    }
    out.push(OscMessage { address, args });
    Ok(())
}

fn put_string(out: &mut Vec<u8>, s: &str) {
    // An interior NUL would end the string early, so cut there.
    let s = s.split('\0').next().unwrap_or("");
    out.extend_from_slice(s.as_bytes());
    out.resize(out.len() + 4 - s.len() % 4, 0);
}

/// Encode a single message (for tests and for sending feedback to controllers).
pub fn encode(m: &OscMessage) -> Vec<u8> {
    let mut tags = String::from(",");
    let mut data = Vec::new();
    for a in &m.args {
        tags.push(match a {
            OscArg::Int(v) => {
                data.extend(v.to_be_bytes());
                'i'
            }
            OscArg::Float(v) => {
                data.extend(v.to_be_bytes());
                'f'
            }
            OscArg::String(v) => {
                put_string(&mut data, v);
                's'
            }
            OscArg::Blob(v) => {
                data.extend((v.len() as u32).to_be_bytes());
                data.extend(v);
                data.resize(data.len().next_multiple_of(4), 0);
                'b'
            }
            OscArg::Long(v) => {
                data.extend(v.to_be_bytes());
                'h'
            }
            OscArg::Double(v) => {
                data.extend(v.to_be_bytes());
                'd'
            }
            OscArg::Time(v) => {
                data.extend(v.to_be_bytes());
                't'
            }
            OscArg::Char(v) => {
                data.extend((*v as u32).to_be_bytes());
                'c'
            }
            OscArg::Bytes4(v) => {
                data.extend(v);
                'r'
            }
            OscArg::Bool(true) => 'T',
            OscArg::Bool(false) => 'F',
            OscArg::Nil => 'N',
            OscArg::Impulse => 'I',
        });
    }
    let mut out = Vec::new();
    put_string(&mut out, &m.address);
    put_string(&mut out, &tags);
    out.extend(data);
    out
}

/// Which interfaces to listen on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OscBind {
    /// This computer only (127.0.0.1).
    #[default]
    Loopback,
    /// Every IPv4 interface. OSC has no authentication, so anyone on the
    /// network can then send; only use this when the user has asked for it.
    Lan,
}

#[derive(Default)]
struct Shared {
    queue: Mutex<VecDeque<OscMessage>>,
    stop: AtomicBool,
    rejected: AtomicU64,
}

/// A listening socket. Dropping it closes the port.
pub struct OscReceiver {
    shared: Arc<Shared>,
    addr: SocketAddr,
    thread: Option<JoinHandle<()>>,
}

impl OscReceiver {
    /// Listen on `port` (0 picks a free one). `notify` is called after packets arrive.
    pub fn start(bind: OscBind, port: u16, notify: Option<Notify>) -> crate::Result<OscReceiver> {
        let ip = match bind {
            OscBind::Loopback => Ipv4Addr::LOCALHOST,
            OscBind::Lan => Ipv4Addr::UNSPECIFIED,
        };
        let socket = UdpSocket::bind((ip, port))?;
        socket.set_read_timeout(Some(Duration::from_millis(100)))?;
        let addr = socket.local_addr()?;
        let shared = Arc::new(Shared::default());
        let s = shared.clone();
        let thread = std::thread::Builder::new()
            .name("grit-osc".into())
            .spawn(move || receive(&socket, &s, notify))?;
        Ok(OscReceiver { shared, addr, thread: Some(thread) })
    }

    /// The bound address (`0.0.0.0` when listening on the LAN).
    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    /// Messages received since the last call, oldest first.
    pub fn drain(&self) -> Vec<OscMessage> {
        lock(&self.shared.queue).drain(..).collect()
    }

    /// Packets dropped because they could not be parsed.
    pub fn rejected(&self) -> u64 {
        self.shared.rejected.load(Ordering::Relaxed)
    }
}

fn receive(socket: &UdpSocket, shared: &Shared, notify: Option<Notify>) {
    let mut buf = vec![0u8; 65_536];
    while !shared.stop.load(Ordering::SeqCst) {
        let n = match socket.recv_from(&mut buf) {
            Ok((n, _)) => n,
            Err(e) => {
                use std::io::ErrorKind::{TimedOut, WouldBlock};
                if !matches!(e.kind(), TimedOut | WouldBlock) {
                    // Don't spin if the socket is persistently unhappy.
                    std::thread::sleep(Duration::from_millis(10));
                }
                continue;
            }
        };
        if shared.stop.load(Ordering::SeqCst) {
            break;
        }
        match parse(&buf[..n]) {
            Ok(messages) if !messages.is_empty() => {
                let mut q = lock(&shared.queue);
                q.extend(messages);
                let excess = q.len().saturating_sub(QUEUE);
                q.drain(..excess);
                drop(q);
                if let Some(f) = &notify {
                    f.call();
                }
            }
            Ok(_) => {}
            Err(_) => {
                shared.rejected.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

impl Drop for OscReceiver {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        // Wake the blocked receive; the read timeout covers a lost datagram.
        if let Ok(s) = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)) {
            let _ = s.send_to(&[0], (Ipv4Addr::LOCALHOST, self.addr.port()));
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    fn everything() -> OscMessage {
        OscMessage {
            address: "/grit/cell".into(),
            args: vec![
                OscArg::Int(-7),
                OscArg::Float(0.5),
                OscArg::String("abcd".into()),
                OscArg::Blob(vec![1, 2, 3, 4, 5]),
                OscArg::Long(1 << 40),
                OscArg::Double(2.5),
                OscArg::Time(1),
                OscArg::Char('g'),
                OscArg::Bytes4([1, 2, 3, 4]),
                OscArg::Bool(true),
                OscArg::Bool(false),
                OscArg::Nil,
                OscArg::Impulse,
            ],
        }
    }

    fn bundle(parts: &[Vec<u8>]) -> Vec<u8> {
        let mut b = b"#bundle\0".to_vec();
        b.extend([0; 8]);
        for p in parts {
            b.extend((p.len() as u32).to_be_bytes());
            b.extend(p);
        }
        b
    }

    #[test]
    fn known_bytes() {
        let p = b"/a\0\0,if\0\0\0\0\x05\x3f\x80\0\0";
        let m = &parse(p).unwrap()[0];
        assert_eq!(m.args, [OscArg::Int(5), OscArg::Float(1.0)]);
        assert_eq!(encode(m), p);
        assert_eq!(parse(b"/old\0\0\0\0").unwrap()[0].args, []);
    }

    #[test]
    fn round_trip_and_bundles() {
        let m = everything();
        assert_eq!(parse(&encode(&m)).unwrap(), std::slice::from_ref(&m));
        let nested = bundle(&[encode(&m), bundle(&[encode(&m)])]);
        assert_eq!(parse(&nested).unwrap(), [m.clone(), m]);
    }

    #[test]
    fn hostile_input_is_rejected_without_panicking() {
        let m = encode(&everything());
        for n in 0..m.len() {
            // Cutting just after the address leaves a legal tagless message.
            if n != 12 {
                assert!(parse(&m[..n]).is_err(), "prefix {n}");
            }
        }
        // Flip every byte to a few awkward values.
        for i in 0..m.len() {
            for v in [0, 1, 0x7f, 0xff, b',', b'#', b'b'] {
                let mut x = m.clone();
                x[i] = v;
                let _ = parse(&x);
            }
        }
        // Pseudo-random noise, bare and inside a bundle header.
        let mut seed = 0x9e37_79b9u32;
        for len in 0..3000 {
            let noise: Vec<u8> = (0..len % 97)
                .map(|_| {
                    seed ^= seed << 13;
                    seed ^= seed >> 17;
                    seed ^= seed << 5;
                    seed as u8
                })
                .collect();
            let _ = parse(&noise);
            let _ = parse(&[&bundle(&[])[..], &noise].concat());
        }
        assert_eq!(parse(b"/a\0\0,b\0\0\xff\xff\xff\xff"), Err(OscError::Truncated));
        assert_eq!(parse(&bundle(&[vec![0; 3]])), Err(OscError::Malformed));
        let mut deep = encode(&everything());
        for _ in 0..1000 {
            deep = bundle(&[deep]);
        }
        assert_eq!(parse(&deep), Err(OscError::TooLarge));
        let many = vec![b"/a\0\0".to_vec(); MAX_MESSAGES + 1];
        assert_eq!(parse(&bundle(&many)), Err(OscError::TooLarge));
        let mut wide = b"/a\0\0,".to_vec();
        wide.extend(vec![b'T'; 60_000]);
        wide.resize((wide.len() + 4) & !3, 0);
        assert_eq!(parse(&wide), Err(OscError::TooLarge));
    }

    #[test]
    fn loopback_round_trip_and_port_release() {
        let rx = OscReceiver::start(OscBind::default(), 0, None).unwrap();
        let addr = rx.local_addr();
        assert!(addr.ip().is_loopback());
        let tx = UdpSocket::bind("127.0.0.1:0").unwrap();
        tx.send_to(b"garbage", addr).unwrap();
        tx.send_to(&encode(&everything()), addr).unwrap();
        let end = Instant::now() + Duration::from_secs(5);
        let mut got = Vec::new();
        while got.is_empty() {
            assert!(Instant::now() < end);
            std::thread::sleep(Duration::from_millis(5));
            got = rx.drain();
        }
        assert_eq!(got, [everything()]);
        assert_eq!(rx.rejected(), 1);
        let t = Instant::now();
        drop(rx);
        assert!(t.elapsed() < Duration::from_millis(500));
        UdpSocket::bind(addr).expect("port released");
    }
}
