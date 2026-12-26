//! Frames: a kind byte, the payload length (u32, little endian), the payload.

use std::io::{self, Read, Write};

use anyhow::{Context, Result, bail};
use serde::Serialize;
use serde::de::DeserializeOwned;

use crate::Size;

#[cfg(unix)]
pub use std::os::unix::net::{UnixListener, UnixStream};
#[cfg(windows)]
pub use uds_windows::{UnixListener, UnixStream};

/// More than any real message; a bigger length is a broken peer.
const MAX_FRAME: usize = 64 << 20;

#[derive(Clone, Debug, PartialEq)]
pub enum Frame {
    /// A JSON message.
    Message(Vec<u8>),
    /// Bytes typed by the user.
    Input(Vec<u8>),
    /// Bytes printed by the program.
    Output(Vec<u8>),
    /// Bytes that draw the whole screen on a terminal that was just reset:
    /// sent first, and again to a client that fell behind.
    Screen(Vec<u8>),
    /// From a client: its size. From the core: the size that the output after
    /// this is for (another client may have set it).
    Size(Size),
    /// The process ended; nothing follows.
    Exit(u32),
}

impl Frame {
    pub fn message(value: &impl Serialize) -> Self {
        Self::Message(serde_json::to_vec(value).expect("messages always serialize"))
    }

    pub fn write(&self, w: &mut impl Write) -> io::Result<()> {
        let json;
        let code;
        let (kind, payload): (u8, &[u8]) = match self {
            Self::Message(b) => (0, b),
            Self::Input(b) => (1, b),
            Self::Output(b) => (2, b),
            Self::Screen(b) => (3, b),
            Self::Size(size) => {
                json = serde_json::to_vec(size)?;
                (4, &json)
            }
            Self::Exit(c) => {
                code = c.to_le_bytes();
                (5, &code)
            }
        };
        let mut head = [kind, 0, 0, 0, 0];
        head[1..].copy_from_slice(&(payload.len() as u32).to_le_bytes());
        w.write_all(&head)?;
        w.write_all(payload)?;
        w.flush()
    }

    /// The next frame, or `None` if the peer closed the connection.
    pub fn read(r: &mut impl Read) -> Result<Option<Self>> {
        let mut head = [0; 5];
        match r.read_exact(&mut head[..1]) {
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(None),
            other => other?,
        }
        r.read_exact(&mut head[1..])?;
        let len = u32::from_le_bytes(head[1..].try_into()?) as usize;
        if len > MAX_FRAME {
            bail!("frame of {len} bytes");
        }
        let mut payload = vec![0; len];
        r.read_exact(&mut payload)?;
        Ok(Some(match head[0] {
            0 => Self::Message(payload),
            1 => Self::Input(payload),
            2 => Self::Output(payload),
            3 => Self::Screen(payload),
            4 => Self::Size(serde_json::from_slice(&payload)?),
            5 => Self::Exit(u32::from_le_bytes(payload[..].try_into().context("exit frame")?)),
            kind => bail!("unknown frame {kind}"),
        }))
    }
}

pub fn send(w: &mut impl Write, message: &impl Serialize) -> io::Result<()> {
    Frame::message(message).write(w)
}

/// Reads a JSON message; `None` if the peer closed the connection.
pub fn receive<T: DeserializeOwned>(r: &mut impl Read) -> Result<Option<T>> {
    match Frame::read(r)? {
        None => Ok(None),
        Some(Frame::Message(json)) => Ok(Some(serde_json::from_slice(&json).context("unexpected message")?)),
        Some(_) => bail!("unexpected frame"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Place, Reply, Request, SessionKind, StartSession};

    #[test]
    fn frames_round_trip() {
        let frames = [
            Frame::Message(b"{}".to_vec()),
            Frame::Input(vec![]),
            Frame::Output(vec![0, 255]),
            Frame::Screen(b"x".to_vec()),
            Frame::Size(Size { cols: 80, rows: 24, cell_width: 8, cell_height: 16 }),
            Frame::Exit(130),
        ];
        let mut bytes = Vec::new();
        for f in &frames {
            f.write(&mut bytes).unwrap();
        }
        let mut r = &bytes[..];
        for f in frames {
            assert_eq!(Frame::read(&mut r).unwrap(), Some(f));
        }
        assert_eq!(Frame::read(&mut r).unwrap(), None);
    }

    #[test]
    fn a_cut_frame_is_an_error() {
        assert!(Frame::read(&mut &[2u8, 9, 0, 0, 0, 1][..]).is_err());
        assert!(Frame::read(&mut &[2u8, 255, 255, 255, 255][..]).is_err());
    }

    #[test]
    fn messages_round_trip() {
        let request = Request::StartSession(StartSession {
            place: Place::Directory("/tmp".into()),
            kind: SessionKind::Shell,
            name: None,
            args: vec!["cat".into()],
            size: Size::default(),
            beside: None,
        });
        for message in [serde_json::to_value(&request).unwrap(), serde_json::to_value(Reply::Ok).unwrap()] {
            let mut bytes = Vec::new();
            send(&mut bytes, &message).unwrap();
            assert_eq!(receive::<serde_json::Value>(&mut &bytes[..]).unwrap(), Some(message));
        }
        let json = serde_json::to_string(&request).unwrap();
        assert!(matches!(serde_json::from_str(&json).unwrap(), Request::StartSession(_)), "{json}");
    }

    #[test]
    fn start_session_beside_is_optional_and_not_sent_when_none() {
        let start = |beside| {
            Request::StartSession(StartSession {
                place: Place::Directory("/tmp".into()),
                kind: SessionKind::Shell,
                name: None,
                args: vec![],
                size: Size::default(),
                beside,
            })
        };
        // An old client sends no `beside`, and a new core reads it as None.
        let json = serde_json::to_string(&start(None)).unwrap();
        assert!(!json.contains("beside"), "{json}");
        let Request::StartSession(old) = serde_json::from_str(&json).unwrap() else { panic!() };
        assert_eq!(old.beside, None);
        // And a request that names a session keeps it.
        let json = serde_json::to_string(&start(Some("ab12".into()))).unwrap();
        let Request::StartSession(new) = serde_json::from_str(&json).unwrap() else { panic!() };
        assert_eq!(new.beside.as_deref(), Some("ab12"));
    }
}
