//! Line-delimited JSON over a unix socket between the CLI and the daemon.

use crate::config::socket_path;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "cmd", rename_all = "snake_case")]
pub enum Request {
    Status,
    /// Fixed look; omitted fields keep their current value.
    Set {
        temperature: Option<u32>,
        brightness: Option<u8>,
    },
    /// Relative change on the current look.
    Adjust {
        temperature: i32,
        brightness: i32,
    },
    /// Follow the schedule.
    Auto,
    Off,
    Toggle,
    Reload,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Status {
    /// "auto", "manual" or "off".
    pub mode: String,
    pub temperature: u32,
    pub brightness: u8,
    /// Whether the screen is currently altered (not 6500K/100%).
    pub active: bool,
    /// The schedule slot in effect, if any (only meaningful in auto mode).
    pub slot: Option<String>,
    pub outputs: usize,
    /// Another client (e.g. hyprsunset) owns the colour transform.
    pub blocked: bool,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Response {
    pub ok: bool,
    pub error: Option<String>,
    pub status: Option<Status>,
}

impl Response {
    pub fn ok(status: Status) -> Response {
        Response {
            ok: true,
            error: None,
            status: Some(status),
        }
    }
    pub fn err(msg: impl ToString) -> Response {
        Response {
            ok: false,
            error: Some(msg.to_string()),
            status: None,
        }
    }
}

/// Send one request to the running daemon.
pub fn call(req: &Request) -> Result<Response> {
    let path = socket_path();
    let mut stream = UnixStream::connect(&path).with_context(|| {
        format!(
            "cannot reach the hyperscreen daemon at {} (is `hyperscreen daemon` running?)",
            path.display()
        )
    })?;
    stream.set_read_timeout(Some(Duration::from_secs(5)))?;
    stream.set_write_timeout(Some(Duration::from_secs(5)))?;
    writeln!(stream, "{}", serde_json::to_string(req)?)?;
    let mut line = String::new();
    BufReader::new(stream).read_line(&mut line)?;
    if line.trim().is_empty() {
        bail!("daemon closed the connection without answering");
    }
    Ok(serde_json::from_str(&line)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_wire_format_is_stable() {
        let r = Request::Set {
            temperature: Some(4000),
            brightness: None,
        };
        assert_eq!(
            serde_json::to_string(&r).unwrap(),
            r#"{"cmd":"set","temperature":4000,"brightness":null}"#
        );
        assert_eq!(
            serde_json::from_str::<Request>(r#"{"cmd":"toggle"}"#).unwrap(),
            Request::Toggle
        );
        assert!(serde_json::from_str::<Request>(r#"{"cmd":"explode"}"#).is_err());
    }
}
