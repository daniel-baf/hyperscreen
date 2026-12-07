//! Wayland side: binds `hyprland_ctm_control_manager_v1` and every `wl_output`.

use anyhow::{bail, Context, Result};
use std::sync::{Arc, Mutex};
use wayland_client::{
    globals::{registry_queue_init, GlobalListContents},
    protocol::{wl_output::WlOutput, wl_registry},
    Connection, Dispatch, QueueHandle,
};

#[allow(
    non_upper_case_globals,
    non_camel_case_types,
    unused_imports,
    clippy::all
)]
mod ctm {
    use wayland_client;
    use wayland_client::protocol::*;

    pub mod __interfaces {
        use wayland_client::backend as wayland_backend;
        use wayland_client::protocol::__interfaces::*;
        wayland_scanner::generate_interfaces!("protocols/hyprland-ctm-control-v1.xml");
    }
    use self::__interfaces::*;

    wayland_scanner::generate_client_code!("protocols/hyprland-ctm-control-v1.xml");
}
use ctm::hyprland_ctm_control_manager_v1::{self, HyprlandCtmControlManagerV1};

struct Shared {
    manager: HyprlandCtmControlManagerV1,
    outputs: Vec<(u32, WlOutput)>,
    blocked: bool,
}

struct State {
    shared: Arc<Mutex<Shared>>,
    notify: Box<dyn Fn() + Send>,
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for State {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } if interface == "wl_output" => {
                let output = registry.bind::<WlOutput, _, _>(name, version.min(4), qh, ());
                state.shared.lock().unwrap().outputs.push((name, output));
                (state.notify)();
            }
            wl_registry::Event::GlobalRemove { name } => {
                let mut sh = state.shared.lock().unwrap();
                let before = sh.outputs.len();
                sh.outputs.retain(|(n, _)| *n != name);
                if sh.outputs.len() != before {
                    drop(sh);
                    (state.notify)();
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<WlOutput, ()> for State {
    fn event(
        _: &mut Self,
        _: &WlOutput,
        _: <WlOutput as wayland_client::Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<HyprlandCtmControlManagerV1, ()> for State {
    fn event(
        state: &mut Self,
        _: &HyprlandCtmControlManagerV1,
        event: hyprland_ctm_control_manager_v1::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // `blocked` is the only event in the vendored protocol.
        let hyprland_ctm_control_manager_v1::Event::Blocked = event;
        state.shared.lock().unwrap().blocked = true;
    }
}

pub struct Backend {
    conn: Connection,
    shared: Arc<Mutex<Shared>>,
}

impl Backend {
    /// Connect to the compositor. `notify` is called (from the Wayland thread) whenever outputs come or go.
    pub fn connect(notify: impl Fn() + Send + 'static) -> Result<Backend> {
        let conn = Connection::connect_to_env()
            .context("cannot connect to the Wayland compositor (is WAYLAND_DISPLAY set?)")?;
        let (globals, mut queue) = registry_queue_init::<State>(&conn)?;
        let qh = queue.handle();

        let manager = globals
            .bind::<HyprlandCtmControlManagerV1, _, _>(&qh, 1..=2, ())
            .context(
                "the compositor does not offer hyprland_ctm_control_v1 (needs Hyprland >= 0.41)",
            )?;

        let outputs = globals.contents().with_list(|list| {
            list.iter()
                .filter(|g| g.interface == "wl_output")
                .map(|g| {
                    (
                        g.name,
                        globals.registry().bind::<WlOutput, _, _>(
                            g.name,
                            g.version.min(4),
                            &qh,
                            (),
                        ),
                    )
                })
                .collect::<Vec<_>>()
        });

        let shared = Arc::new(Mutex::new(Shared {
            manager,
            outputs,
            blocked: false,
        }));
        let mut state = State {
            shared: shared.clone(),
            notify: Box::new(notify),
        };
        queue.roundtrip(&mut state)?;
        if shared.lock().unwrap().blocked {
            bail!("another client already controls the colour transform (is hyprsunset or similar running? stop it first)");
        }

        std::thread::Builder::new()
            .name("wayland".into())
            .spawn(move || loop {
                if let Err(e) = queue.blocking_dispatch(&mut state) {
                    eprintln!("hyperscreen: lost the Wayland connection: {e}");
                    std::process::exit(1);
                }
            })?;

        Ok(Backend { conn, shared })
    }

    /// Apply the same row-major 3x3 matrix to every output. Outputs not set in a commit are reset
    /// by the compositor, so every output is always (re)sent together.
    pub fn apply(&self, m: [f64; 9]) {
        let sh = self.shared.lock().unwrap();
        for (_, output) in &sh.outputs {
            sh.manager
                .set_ctm_for_output(output, m[0], m[1], m[2], m[3], m[4], m[5], m[6], m[7], m[8]);
        }
        sh.manager.commit();
        drop(sh);
        let _ = self.conn.flush();
    }

    pub fn outputs(&self) -> usize {
        self.shared.lock().unwrap().outputs.len()
    }

    pub fn blocked(&self) -> bool {
        self.shared.lock().unwrap().blocked
    }
}
