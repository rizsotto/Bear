// SPDX-License-Identifier: GPL-3.0-or-later

//! The wire format of an execution report, the address it goes to and the reporter that sends it.

use crate::Execution;
use std::fmt;
use std::io::{self, Write};
use std::net::{SocketAddr, TcpStream};
#[cfg(unix)]
use std::path::PathBuf;
use std::str::FromStr;
use std::time::Duration;
use thiserror::Error;

/// The wire format of an execution report. Pure byte work, no I/O.
///
/// A record is a 4-byte big-endian length followed by that many bytes of the
/// execution's JSON. A record of length zero ends a stream: no reporter sends
/// one. The reporter (`SocketReporter`, below) and the collector (in
/// `intercept-supervisor`) do the I/O around these functions.
pub struct ExecutionWireSerializer;

impl ExecutionWireSerializer {
    /// The size of a record header.
    pub const HEADER_SIZE: usize = 4;
    /// The end-of-stream record.
    pub const END_OF_STREAM: [u8; Self::HEADER_SIZE] = [0; Self::HEADER_SIZE];
    /// A record that announces more bytes than this is not from a reporter.
    const MAX_BODY: u64 = 16 * 1024 * 1024;

    /// Encodes one execution as a whole record, header and body.
    pub fn encode(execution: &Execution) -> Result<Vec<u8>, ReporterError> {
        let json = serde_json::to_vec(execution)?;
        if json.len() as u64 > Self::MAX_BODY {
            let message = format!("a record of {} bytes is too long", json.len());
            return Err(io::Error::new(io::ErrorKind::InvalidData, message).into());
        }
        let mut record = (json.len() as u32).to_be_bytes().to_vec();
        record.extend_from_slice(&json);
        Ok(record)
    }

    /// Decodes a record header. A length over the limit is an error, so the
    /// reader never allocates for it.
    pub fn decode_header(header: [u8; Self::HEADER_SIZE]) -> Result<RecordHeader, ReporterError> {
        match u64::from(u32::from_be_bytes(header)) {
            0 => Ok(RecordHeader::End),
            length if length > Self::MAX_BODY => {
                let message = format!("a record of {length} bytes is too long");
                Err(io::Error::new(io::ErrorKind::InvalidData, message).into())
            }
            length => Ok(RecordHeader::Body(length)),
        }
    }

    /// Decodes a record body.
    pub fn decode_body(body: &[u8]) -> Result<Execution, ReporterError> {
        Ok(serde_json::from_slice(body)?)
    }
}

/// What a record header announces.
#[derive(Debug, PartialEq, Eq)]
pub enum RecordHeader {
    /// The end-of-stream record.
    End,
    /// A body of this many bytes follows.
    Body(u64),
}

/// Where the collector listens: a loopback TCP address, or a UNIX domain
/// socket path.
///
/// The text form is also the JSON form. TCP is what `SocketAddr` prints
/// (`127.0.0.1:8080`, `[::1]:8080`). UNIX is `unix:` followed by an
/// absolute path (`unix:/run/user/1000/bear-1a2b3c4d/sock`).
#[derive(Clone, Debug, Eq, PartialEq, serde::Deserialize, serde::Serialize)]
#[serde(try_from = "String", into = "String")]
pub enum Address {
    Tcp(SocketAddr),
    #[cfg(unix)]
    Unix(PathBuf),
}

const UNIX_PREFIX: &str = "unix:";

impl FromStr for Address {
    type Err = AddressError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        match text.strip_prefix(UNIX_PREFIX) {
            #[cfg(unix)]
            Some(path) if path.starts_with('/') => Ok(Address::Unix(PathBuf::from(path))),
            #[cfg(unix)]
            Some(_) => Err(AddressError::RelativePath(text.to_string())),
            #[cfg(not(unix))]
            Some(_) => Err(AddressError::UnixUnsupported(text.to_string())),
            None => text.parse().map(Address::Tcp).map_err(|_| AddressError::Invalid(text.to_string())),
        }
    }
}

impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Address::Tcp(address) => write!(f, "{address}"),
            #[cfg(unix)]
            Address::Unix(path) => write!(f, "{UNIX_PREFIX}{}", path.display()),
        }
    }
}

impl TryFrom<String> for Address {
    type Error = AddressError;

    fn try_from(text: String) -> Result<Self, Self::Error> {
        text.parse()
    }
}

impl From<Address> for String {
    fn from(address: Address) -> Self {
        address.to_string()
    }
}

/// The text is not a valid report address.
#[derive(Error, Debug, PartialEq, Eq)]
pub enum AddressError {
    #[error("the UNIX socket path is not absolute: {0}")]
    RelativePath(String),
    #[error("UNIX sockets are not supported on this platform: {0}")]
    UnixUnsupported(String),
    #[error("not a socket address: {0}")]
    Invalid(String),
}

/// An execution reporter that sends to a collector at an [`Address`].
pub struct SocketReporter {
    destination: Address,
}

impl SocketReporter {
    pub fn new(destination: Address) -> Self {
        Self { destination }
    }

    /// Sends an execution to the remote collector.
    ///
    /// The execution's environment is trimmed to the variables relevant for
    /// compilation database generation before serialization.
    /// The connection is opened and closed for each execution. The record is
    /// encoded before the connect, so a bad record opens no connection, and
    /// sent in one `write_all`, so the collector, which waits a short time
    /// for a silent peer, gets it at once. Never a vectored write:
    /// `write_vectored` on a UNIX socket does not suppress `SIGPIPE`.
    pub fn report(&self, execution: Execution) -> Result<(), ReporterError> {
        let execution = execution.trim();
        log::debug!("Execution report: {execution:?}");
        let record = ExecutionWireSerializer::encode(&execution)?;
        send(&self.destination, &record)?;
        Ok(())
    }
}

/// Errors that can occur while reporting events.
#[derive(Error, Debug)]
pub enum ReporterError {
    #[error("Serialization error: {0}")]
    Serialization(#[from] serde_json::Error),
    #[error("Network error: {0}")]
    Network(#[from] std::io::Error),
}

/// Connects to the address and writes the bytes in one `write_all`.
///
/// The connect retries while the collector or the host is busy, see
/// `connect_with_retry`.
pub fn send(address: &Address, bytes: &[u8]) -> io::Result<()> {
    match address {
        Address::Tcp(address) => connect_with_retry(|| TcpStream::connect(address))?.write_all(bytes),
        #[cfg(unix)]
        Address::Unix(path) => {
            connect_with_retry(|| std::os::unix::net::UnixStream::connect(path))?.write_all(bytes)
        }
    }
}

/// Calls `connect` until it succeeds, fails with an error that is not
/// `is_busy`, or the wait runs out.
///
/// macOS and the BSDs refuse a UNIX connect with `ECONNREFUSED` when the
/// listen queue is full, where TCP would have resent the SYN. Windows refuses
/// a TCP connect when the accept queue is full, and fails it with
/// `WSAENOBUFS` or `WSAEADDRINUSE` when a burst of short connections uses up
/// the local ports. A short backoff (1, 2, 4 ... 256 ms) rides out a burst.
/// On UNIX, a stale socket file gives `ECONNREFUSED` too, so the wait is
/// bounded at 511 ms. Any other error returns at once. The collector's UNIX read timeout
/// (200 ms) must stay below this budget, so a stuck peer cannot outlast the
/// reporters waiting behind it. 511 ms covers two stuck peers in a row.
fn connect_with_retry<T>(mut connect: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let mut delay = Duration::from_millis(1);
    loop {
        match connect() {
            Err(err) if is_busy(&err) && delay <= Duration::from_millis(256) => {
                std::thread::sleep(delay);
                delay *= 2;
            }
            result => return result,
        }
    }
}

/// Whether a connect error means the collector or the host is busy for now.
fn is_busy(err: &io::Error) -> bool {
    /// `WSAENOBUFS`: no buffer space or queue full, as Windows says it.
    const WSAENOBUFS: i32 = 10055;
    match err.kind() {
        io::ErrorKind::ConnectionRefused | io::ErrorKind::AddrInUse | io::ErrorKind::AddrNotAvailable => true,
        _ => cfg!(windows) && err.raw_os_error() == Some(WSAENOBUFS),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn sample_executions() -> Vec<Execution> {
        vec![
            Execution::from_strings("/usr/bin/ls", vec!["ls", "-l"], "/tmp", HashMap::new()),
            Execution::from_strings(
                "/usr/bin/cc",
                vec!["cc", "-c", "./file_a.c", "-o", "./file_a.o"],
                "/home/user",
                HashMap::from([("PATH", "/usr/bin:/bin"), ("CC", "gcc")]),
            ),
            Execution::from_strings(
                "/usr/bin/ld",
                vec!["ld", "-o", "./file_a", "./file_a.o"],
                "/opt/project",
                HashMap::from([("PATH", "/usr/bin:/bin"), ("LD_PRELOAD", "/usr/lib:/lib")]),
            ),
        ]
    }

    fn compiler_call() -> Execution {
        Execution::from_strings("/usr/bin/cc", vec!["cc", "-c", "file.c"], "/tmp", HashMap::new())
    }

    mod serializer {
        use super::*;

        fn decode(record: &[u8]) -> Execution {
            let (header, body) = record.split_at(ExecutionWireSerializer::HEADER_SIZE);
            let length = ExecutionWireSerializer::decode_header(header.try_into().unwrap()).unwrap();
            assert_eq!(length, RecordHeader::Body(body.len() as u64));
            ExecutionWireSerializer::decode_body(body).unwrap()
        }

        #[test]
        fn encode_and_decode_round_trip() {
            for execution in sample_executions() {
                let record = ExecutionWireSerializer::encode(&execution).unwrap();

                let result = decode(&record);

                assert_eq!(result, execution);
            }
        }

        #[test]
        fn decode_header_reads_the_length() {
            let max = ExecutionWireSerializer::MAX_BODY as u32;
            let cases = [
                ("end of stream", ExecutionWireSerializer::END_OF_STREAM, Some(RecordHeader::End)),
                ("a body", 10u32.to_be_bytes(), Some(RecordHeader::Body(10))),
                ("at the limit", max.to_be_bytes(), Some(RecordHeader::Body(max as u64))),
                ("over the limit", (max + 1).to_be_bytes(), None),
                ("the largest length", u32::MAX.to_be_bytes(), None),
            ];

            for (case, header, expected) in cases {
                let result = ExecutionWireSerializer::decode_header(header);

                assert_eq!(result.ok(), expected, "case: {case}");
            }
        }

        #[test]
        fn decode_body_rejects_garbage() {
            let result = ExecutionWireSerializer::decode_body(b"xxxxx");

            assert!(result.is_err(), "{result:?}");
        }
    }

    mod address {
        use super::*;

        #[test]
        fn text_round_trips() {
            let cases = [
                "127.0.0.1:8080",
                "[::1]:8080",
                #[cfg(unix)]
                "unix:/run/user/1000/bear-1a2b3c4d/sock",
            ];

            for text in cases {
                let result: Address = text.parse().unwrap();

                assert_eq!(result.to_string(), text, "case: {text}");
                let json = serde_json::to_string(&result).unwrap();
                assert_eq!(json, format!("\"{text}\""), "case: {text}");
                assert_eq!(serde_json::from_str::<Address>(&json).unwrap(), result, "case: {text}");
            }
        }

        #[test]
        fn rejects_bad_text() {
            let cases = ["", "unix:", "unix:relative/sock", "localhost", "/tmp/sock", "tcp:127.0.0.1:1"];

            for text in cases {
                let result = text.parse::<Address>();

                assert!(result.is_err(), "case: {text:?}");
            }
        }
    }

    mod reporter {
        use super::*;
        use std::io::Read;

        /// The record that the reporter sent before it closed the connection.
        fn received(connection: &mut impl Read) -> Execution {
            let mut record = Vec::new();
            connection.read_to_end(&mut record).unwrap();
            ExecutionWireSerializer::decode_body(&record[ExecutionWireSerializer::HEADER_SIZE..]).unwrap()
        }

        #[test]
        fn writes_a_readable_record_over_tcp() {
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let address = listener.local_addr().unwrap();
            let sender = std::thread::spawn(move || {
                SocketReporter::new(Address::Tcp(address)).report(compiler_call())
            });

            let (mut connection, _) = listener.accept().unwrap();
            let result = received(&mut connection);

            sender.join().unwrap().expect("report should succeed");
            assert_eq!(result, compiler_call());
        }

        #[cfg(unix)]
        #[test]
        fn writes_a_readable_record_over_a_unix_socket() {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("s");
            let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
            let sender =
                std::thread::spawn(move || SocketReporter::new(Address::Unix(path)).report(compiler_call()));

            let (mut connection, _) = listener.accept().unwrap();
            let result = received(&mut connection);

            sender.join().unwrap().expect("report should succeed");
            assert_eq!(result, compiler_call());
        }

        #[cfg(unix)]
        mod sigpipe {
            use super::*;
            use std::io::ErrorKind;
            use std::os::unix::net::{UnixListener, UnixStream};
            use std::sync::atomic::{AtomicBool, Ordering};

            static SIGPIPE_SEEN: AtomicBool = AtomicBool::new(false);

            extern "C" fn on_sigpipe(_: libc::c_int) {
                SIGPIPE_SEEN.store(true, Ordering::SeqCst);
            }

            // Guard, not a "fails first" test: with the MSRV at 1.90 std's write
            // is `send` with MSG_NOSIGNAL, so this passes from the start. It
            // catches a later switch to `write_vectored` or a raw `write`.
            //
            // Requirements: interception-report-channel
            #[test]
            fn write_to_a_vanished_collector_raises_no_sigpipe() {
                let directory = tempfile::tempdir().unwrap();
                let path = directory.path().join("s");
                let listener = UnixListener::bind(&path).unwrap();
                let mut stream = UnixStream::connect(&path).unwrap();
                drop(listener);
                let execution = Execution::from_strings("/usr/bin/cc", vec!["cc"], "/tmp", HashMap::new());
                // SAFETY: a zeroed sigaction is a valid starting value; the
                // handler only stores to an atomic. The old action is restored.
                let (result, previous) = unsafe {
                    let mut action: libc::sigaction = std::mem::zeroed();
                    action.sa_sigaction = on_sigpipe as extern "C" fn(libc::c_int) as usize;
                    let mut previous: libc::sigaction = std::mem::zeroed();
                    libc::sigaction(libc::SIGPIPE, &action, &mut previous);
                    SIGPIPE_SEEN.store(false, Ordering::SeqCst);
                    let record = ExecutionWireSerializer::encode(&execution).unwrap();
                    let written = stream.write_all(&record);
                    (written, previous)
                };
                let seen = SIGPIPE_SEEN.load(Ordering::SeqCst);
                // SAFETY: restores the action saved above.
                unsafe { libc::sigaction(libc::SIGPIPE, &previous, std::ptr::null_mut()) };

                assert!(!seen, "SIGPIPE was raised");
                match result {
                    Err(err) => assert_eq!(err.kind(), ErrorKind::BrokenPipe),
                    other => panic!("expected BrokenPipe, got {other:?}"),
                }
            }
        }
    }

    mod retry {
        use super::*;

        fn fails_then_connects(err: fn() -> io::Error) -> (io::Result<()>, usize) {
            let mut calls = 0;
            let result = connect_with_retry(|| {
                calls += 1;
                if calls < 3 { Err(err()) } else { Ok(()) }
            });
            (result, calls)
        }

        // Windows fails a connect this way when a burst uses up the local ports.
        // Requirements: interception-report-channel
        #[test]
        fn retries_while_the_host_is_out_of_ports() {
            let (result, calls) = fails_then_connects(|| io::Error::from(io::ErrorKind::AddrInUse));
            assert!(result.is_ok() && calls == 3, "{result:?} after {calls} calls");
        }

        #[cfg(windows)]
        #[test]
        fn retries_on_no_buffer_space() {
            let (result, calls) = fails_then_connects(|| io::Error::from_raw_os_error(10055));
            assert!(result.is_ok() && calls == 3, "{result:?} after {calls} calls");
        }

        #[test]
        fn fails_fast_on_other_errors() {
            let (result, calls) = fails_then_connects(|| io::Error::from(io::ErrorKind::PermissionDenied));
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
            assert_eq!(calls, 1);
        }
    }

    #[cfg(unix)]
    mod connect {
        use super::*;
        use std::io::ErrorKind;
        use std::os::unix::net::UnixListener;
        use std::time::{Duration, Instant};

        fn stale_socket(directory: &std::path::Path) -> PathBuf {
            let path = directory.join("s");
            drop(UnixListener::bind(&path).unwrap());
            path
        }

        // Requirements: interception-report-channel
        #[test]
        fn retries_while_the_connection_is_refused() {
            let directory = tempfile::tempdir().unwrap();
            let path = stale_socket(directory.path());
            let replacement = directory.path().join("r");
            let listener = UnixListener::bind(&replacement).unwrap();
            let target = path.clone();
            let swapper = std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(20));
                std::fs::rename(&replacement, &target).unwrap();
            });

            let result = connect_with_retry(|| std::os::unix::net::UnixStream::connect(&path));

            swapper.join().unwrap();
            assert!(result.is_ok(), "{result:?}");
            drop(listener);
        }

        #[test]
        fn gives_up_on_a_stale_socket() {
            let directory = tempfile::tempdir().unwrap();
            let path = stale_socket(directory.path());

            let result = connect_with_retry(|| std::os::unix::net::UnixStream::connect(&path));

            assert_eq!(result.unwrap_err().kind(), ErrorKind::ConnectionRefused);
        }

        #[test]
        fn fails_fast_on_a_missing_path() {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("missing");
            let started = Instant::now();

            let result = connect_with_retry(|| std::os::unix::net::UnixStream::connect(&path));

            assert_eq!(result.unwrap_err().kind(), ErrorKind::NotFound);
            assert!(started.elapsed() < Duration::from_millis(100));
        }
    }
}
