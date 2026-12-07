//! The long-running process: Wayland backend + IPC server + engine loop.

use crate::config::{config_path, load_mode, socket_path, state_path, Config};
use crate::engine::{Engine, Sink, IDLE_WAKE};
use crate::ipc::{self, Request, Response};
use crate::wayland::Backend;
use anyhow::{bail, Context, Result};
use chrono::Timelike;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

enum Msg {
    Req(Request, Sender<Response>),
    OutputsChanged,
}

impl Sink for Backend {
    fn apply(&self, matrix: [f64; 9]) {
        Backend::apply(self, matrix)
    }
    fn outputs(&self) -> usize {
        Backend::outputs(self)
    }
    fn blocked(&self) -> bool {
        Backend::blocked(self)
    }
}

fn minute_now() -> u16 {
    let t = chrono::Local::now();
    (t.hour() * 60 + t.minute()) as u16
}

fn serve(stream: UnixStream, tx: &Sender<Msg>) -> Result<()> {
    stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    let mut line = String::new();
    BufReader::new(&stream).read_line(&mut line)?;
    let resp = match serde_json::from_str::<Request>(&line) {
        Ok(req) => {
            let (rtx, rrx) = mpsc::channel();
            tx.send(Msg::Req(req, rtx))
                .context("daemon is shutting down")?;
            rrx.recv_timeout(Duration::from_secs(4))
                .unwrap_or_else(|_| Response::err("daemon did not answer in time"))
        }
        Err(e) => Response::err(format!("bad request: {e}")),
    };
    let mut stream = stream;
    writeln!(stream, "{}", serde_json::to_string(&resp)?)?;
    Ok(())
}

pub fn run() -> Result<()> {
    let sock = socket_path();
    if UnixStream::connect(&sock).is_ok() {
        bail!("hyperscreen is already running ({})", sock.display());
    }
    let _ = std::fs::remove_file(&sock); // stale socket from a crashed run

    let cfg_path = config_path();
    let cfg = Config::load(&cfg_path)?;
    let (tx, rx) = mpsc::channel::<Msg>();

    let notify_tx = tx.clone();
    let backend = Backend::connect(move || {
        let _ = notify_tx.send(Msg::OutputsChanged);
    })?;

    let listener =
        UnixListener::bind(&sock).with_context(|| format!("cannot bind {}", sock.display()))?;
    let ipc_tx = tx.clone();
    std::thread::Builder::new()
        .name("ipc".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                if let Err(e) = serve(stream, &ipc_tx) {
                    eprintln!("hyperscreen: ipc error: {e:#}");
                }
            }
        })?;
    drop(tx);

    let state = state_path();
    let mut engine = Engine::new(
        backend,
        cfg,
        cfg_path.clone(),
        state.clone(),
        load_mode(&state),
        minute_now(),
        Instant::now(),
    );
    eprintln!("hyperscreen: running (config: {})", cfg_path.display());

    let mut wake = IDLE_WAKE;
    loop {
        match rx.recv_timeout(wake) {
            Ok(Msg::Req(req, reply)) => {
                let _ = reply.send(engine.handle(req, minute_now(), Instant::now()));
            }
            Ok(Msg::OutputsChanged) => engine.reapply(),
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => break,
        }
        wake = engine.tick(minute_now(), Instant::now());
    }
    let _ = std::fs::remove_file(&sock);
    Ok(())
}

pub use ipc::call;
