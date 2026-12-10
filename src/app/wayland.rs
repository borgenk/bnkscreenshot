//! Object ids, the registry and the dispatch chain that hands each incoming
//! message to the part of the app that owns its object.

use crate::app::output::Output;
use crate::app::{RunPhase, State};
use crate::platform::conn::{Connection, protocol_error};
use crate::platform::error::{Error, Result};
use crate::platform::protocol::{
    self, wl_buffer, wl_callback, wl_display, wl_registry, wl_shm, wl_shm_pool,
    zxdg_output_manager_v1,
};
use crate::platform::shm::ShmFile;
use crate::platform::wire::{Arg, Message, Reader};
use crate::session::Outcome;

/// Ids from here up are the compositor's (wl_data_offer).
const SERVER_ID_BASE: u32 = 0xff00_0000;

/// Client object ids. An id is reused only after the compositor's
/// wl_display.delete_id says it has forgotten it.
pub struct Ids {
    next: u32,
    free: Vec<u32>,
}

impl Ids {
    pub fn new() -> Self {
        // Id 1 is the wl_display.
        Self {
            next: 2,
            free: Vec::new(),
        }
    }

    pub fn alloc(&mut self) -> u32 {
        self.free.pop().unwrap_or_else(|| {
            let id = self.next;
            self.next = self.next.saturating_add(1);
            id
        })
    }

    fn release(&mut self, id: u32) {
        if id < SERVER_ID_BASE {
            self.free.push(id);
        }
    }
}

/// A wl_shm pool over one shm file and the wl_buffer that spans all of it.
pub struct ShmBuffer {
    pub pool: u32,
    /// The wl_buffer.
    pub id: u32,
}

impl ShmBuffer {
    /// A zeroed width x height file, shared with the compositor as one buffer
    /// of the given wl_shm format.
    pub fn create(
        conn: &mut Connection,
        ids: &mut Ids,
        shm_global: u32,
        width: u32,
        height: u32,
        format: u32,
    ) -> Result<(ShmFile, ShmBuffer)> {
        let shm = ShmFile::new(width, height)?;
        let pool = ids.alloc();
        conn.request_with_fd(
            shm_global,
            wl_shm::CREATE_POOL,
            &[Arg::NewId(pool), Arg::Int(shm.size() as i32)],
            shm.fd(),
        )?;
        let id = ids.alloc();
        conn.request(
            pool,
            wl_shm_pool::CREATE_BUFFER,
            &[
                Arg::NewId(id),
                Arg::Int(0),
                Arg::Int(width as i32),
                Arg::Int(height as i32),
                Arg::Int(shm.stride() as i32),
                Arg::Uint(format),
            ],
        );
        Ok((shm, ShmBuffer { pool, id }))
    }

    /// Destroy the buffer, then its pool. The file's mapping stays valid.
    pub fn destroy(self, conn: &mut Connection) {
        conn.request(self.id, wl_buffer::DESTROY, &[]);
        conn.request(self.pool, wl_shm_pool::DESTROY, &[]);
    }
}

/// The bound globals. Each is None until the registry announces it.
#[derive(Default)]
pub struct Globals {
    pub registry: u32,
    pub compositor: Option<u32>,
    pub shm: Option<u32>,
    pub seat: Option<(u32, u32)>,
    pub data_device_manager: Option<u32>,
    pub layer_shell: Option<u32>,
    pub xdg_output_manager: Option<u32>,
    pub viewporter: Option<u32>,
    pub cursor_shape_manager: Option<u32>,
    pub source_manager: Option<u32>,
    pub capture_manager: Option<u32>,
    pub window_list: Option<u32>,
}

impl Globals {
    /// The required globals, or the startup error naming the first missing.
    pub fn require(&self) -> Result<Required> {
        let need = |id: Option<u32>, name: &str| {
            id.ok_or_else(|| Error::msg(format!("the compositor does not support {name}")))
        };
        let compositor = need(self.compositor, protocol::IFACE_COMPOSITOR)?;
        let shm = need(self.shm, protocol::IFACE_SHM)?;
        need(self.seat.map(|s| s.0), protocol::IFACE_SEAT)?;
        need(
            self.data_device_manager,
            protocol::IFACE_DATA_DEVICE_MANAGER,
        )?;
        Ok(Required {
            compositor,
            shm,
            layer_shell: need(self.layer_shell, protocol::IFACE_LAYER_SHELL)?,
            source_manager: need(
                self.source_manager,
                protocol::IFACE_OUTPUT_CAPTURE_SOURCE_MANAGER,
            )?,
            capture_manager: need(
                self.capture_manager,
                protocol::IFACE_IMAGE_COPY_CAPTURE_MANAGER,
            )?,
        })
    }
}

/// The globals bring-up cannot do without.
#[derive(Clone, Copy)]
pub struct Required {
    pub compositor: u32,
    pub shm: u32,
    pub layer_shell: u32,
    pub source_manager: u32,
    pub capture_manager: u32,
}

impl State {
    fn bind(&mut self, name: u32, interface: &str, version: u32, cap: u32) -> u32 {
        let id = self.ids.alloc();
        self.conn.request(
            self.globals.registry,
            wl_registry::BIND,
            &[
                Arg::Uint(name),
                Arg::Bind {
                    interface,
                    version: version.min(cap),
                    new_id: id,
                },
            ],
        );
        id
    }

    fn on_global(&mut self, r: &mut Reader) -> Result<()> {
        let name = r.u32()?;
        let interface = r.string()?;
        let version = r.u32()?;
        // Outputs and seats that appear once the overlay is up are not used.
        if self.run_phase != RunPhase::BringUp {
            return Ok(());
        }
        let g = &self.globals;
        match interface {
            // Below version 4 there is no damage_buffer; bring-up then
            // reports the compositor as missing.
            protocol::IFACE_COMPOSITOR
                if version >= protocol::VERSION_COMPOSITOR && g.compositor.is_none() =>
            {
                let id = self.bind(name, interface, version, protocol::VERSION_COMPOSITOR);
                self.globals.compositor = Some(id);
            }
            protocol::IFACE_SHM if g.shm.is_none() => {
                let id = self.bind(name, interface, version, protocol::VERSION_SHM);
                self.globals.shm = Some(id);
            }
            protocol::IFACE_SEAT if g.seat.is_none() => {
                let id = self.bind(name, interface, version, protocol::VERSION_SEAT);
                self.globals.seat = Some((id, version.min(protocol::VERSION_SEAT)));
            }
            protocol::IFACE_DATA_DEVICE_MANAGER if g.data_device_manager.is_none() => {
                let id = self.bind(
                    name,
                    interface,
                    version,
                    protocol::VERSION_DATA_DEVICE_MANAGER,
                );
                self.globals.data_device_manager = Some(id);
            }
            protocol::IFACE_LAYER_SHELL if g.layer_shell.is_none() => {
                let id = self.bind(name, interface, version, protocol::VERSION_LAYER_SHELL);
                self.globals.layer_shell = Some(id);
            }
            protocol::IFACE_XDG_OUTPUT_MANAGER if g.xdg_output_manager.is_none() => {
                let id = self.bind(
                    name,
                    interface,
                    version,
                    protocol::VERSION_XDG_OUTPUT_MANAGER,
                );
                self.globals.xdg_output_manager = Some(id);
                self.attach_xdg_outputs();
            }
            protocol::IFACE_VIEWPORTER if g.viewporter.is_none() => {
                let id = self.bind(name, interface, version, protocol::VERSION_VIEWPORTER);
                self.globals.viewporter = Some(id);
            }
            protocol::IFACE_CURSOR_SHAPE_MANAGER if g.cursor_shape_manager.is_none() => {
                let id = self.bind(
                    name,
                    interface,
                    version,
                    protocol::VERSION_CURSOR_SHAPE_MANAGER,
                );
                self.globals.cursor_shape_manager = Some(id);
            }
            protocol::IFACE_OUTPUT_CAPTURE_SOURCE_MANAGER if g.source_manager.is_none() => {
                let id = self.bind(
                    name,
                    interface,
                    version,
                    protocol::VERSION_OUTPUT_CAPTURE_SOURCE_MANAGER,
                );
                self.globals.source_manager = Some(id);
            }
            protocol::IFACE_IMAGE_COPY_CAPTURE_MANAGER if g.capture_manager.is_none() => {
                let id = self.bind(
                    name,
                    interface,
                    version,
                    protocol::VERSION_IMAGE_COPY_CAPTURE_MANAGER,
                );
                self.globals.capture_manager = Some(id);
            }
            protocol::IFACE_WINDOW_LIST if g.window_list.is_none() => {
                let id = self.bind(name, interface, version, protocol::VERSION_WINDOW_LIST);
                self.globals.window_list = Some(id);
            }
            protocol::IFACE_OUTPUT => {
                let id = self.bind(name, interface, version, protocol::VERSION_OUTPUT);
                self.outputs.push(Output::new(name, id));
                self.attach_xdg_outputs();
            }
            _ => {}
        }
        Ok(())
    }

    /// An output going away before the copy cancels the screenshot: its
    /// overlay is gone or moved, and the frozen screen no longer matches the
    /// layout. Once the clipboard is being served, outputs no longer matter.
    fn on_global_remove(&mut self, name: u32) {
        let ours = self.outputs.iter().any(|o| o.global == name);
        if ours && self.run_phase != RunPhase::Serving && self.outcome.is_none() {
            self.outcome = Some(Outcome::Cancel);
        }
    }

    /// Give every output its xdg_output, once the manager is bound. The
    /// registry may announce outputs before or after the manager.
    fn attach_xdg_outputs(&mut self) {
        let Some(manager) = self.globals.xdg_output_manager else {
            return;
        };
        for i in 0..self.outputs.len() {
            let Some(o) = self.outputs.get(i) else {
                continue;
            };
            if o.xdg_output.is_some() {
                continue;
            }
            let wl_output = o.wl_output;
            let id = self.ids.alloc();
            self.conn.request(
                manager,
                zxdg_output_manager_v1::GET_XDG_OUTPUT,
                &[Arg::NewId(id), Arg::Object(wl_output)],
            );
            if let Some(o) = self.outputs.get_mut(i) {
                o.xdg_output = Some(id);
            }
        }
    }

    /// Ask for the registry and wait until it has been announced whole.
    pub(crate) fn get_registry(&mut self) -> Result<()> {
        let registry = self.ids.alloc();
        self.globals.registry = registry;
        self.conn.request(
            protocol::WL_DISPLAY,
            wl_display::GET_REGISTRY,
            &[Arg::NewId(registry)],
        );
        self.roundtrip()
    }

    /// Send wl_display.sync and dispatch until its callback is done, so
    /// every event the compositor sent before has been handled.
    pub(crate) fn roundtrip(&mut self) -> Result<()> {
        let callback = self.ids.alloc();
        self.conn.request(
            protocol::WL_DISPLAY,
            wl_display::SYNC,
            &[Arg::NewId(callback)],
        );
        self.pending_sync = Some(callback);
        if !self.wait_until(None, |s| s.pending_sync.is_none())? && self.closed {
            return Err(Error::msg("the compositor closed the connection"));
        }
        Ok(())
    }

    /// Hand one message to the part of the app that owns its object.
    pub(crate) fn handle(&mut self, msg: Message) -> Result<()> {
        let mut r = Reader::new(msg.body());
        if msg.object == protocol::WL_DISPLAY {
            match msg.opcode {
                wl_display::EV_ERROR => return Err(protocol_error(msg.body())),
                wl_display::EV_DELETE_ID => self.ids.release(r.u32()?),
                _ => {}
            }
            return Ok(());
        }
        if msg.object == self.globals.registry {
            match msg.opcode {
                wl_registry::EV_GLOBAL => self.on_global(&mut r)?,
                wl_registry::EV_GLOBAL_REMOVE => self.on_global_remove(r.u32()?),
                _ => {}
            }
            return Ok(());
        }
        if Some(msg.object) == self.pending_sync && msg.opcode == wl_callback::EV_DONE {
            self.pending_sync = None;
            return Ok(());
        }
        if self.handle_window_list(&msg)? {
            return Ok(());
        }
        if self.handle_output(&msg)? {
            return Ok(());
        }
        if self.handle_input(&msg)? {
            return Ok(());
        }
        self.handle_clipboard(&msg)?;
        Ok(())
    }
}
