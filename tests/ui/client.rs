//! The Wayland client under the rig's own connections (the input driver and
//! the backdrop): the registry, binding globals, and roundtrips. Anything the
//! compositor rejects fails the test at once, with the compositor's message.

use std::os::fd::BorrowedFd;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::platform::conn::{Connection, Fill, protocol_error};
use crate::platform::protocol::{WL_DISPLAY, wl_display, wl_registry};
use crate::platform::wire::{Arg, Message, Reader};

/// How long the compositor gets to answer one roundtrip.
const ROUNDTRIP_DEADLINE: Duration = Duration::from_secs(5);

/// How long to read before trying again to send requests the socket did not
/// take.
const RESEND_INTERVAL: Duration = Duration::from_millis(10);

struct Global {
    name: u32,
    interface: String,
    version: u32,
}

pub struct Client {
    conn: Connection,
    /// Ids are never reused: a test's client lives for one test.
    next_id: u32,
    registry: u32,
    globals: Vec<Global>,
}

impl Client {
    /// Connect to the compositor socket at socket and read its globals.
    pub fn connect(socket: &Path) -> Client {
        let conn = Connection::connect_to(socket)
            .unwrap_or_else(|e| panic!("connect to {}: {e}", socket.display()));
        let mut client = Client {
            conn,
            next_id: 2,
            registry: 0,
            globals: Vec::new(),
        };
        client.registry = client.new_id();
        client.request(
            WL_DISPLAY,
            wl_display::GET_REGISTRY,
            &[Arg::NewId(client.registry)],
        );
        for message in client.roundtrip() {
            if message.object == client.registry && message.opcode == wl_registry::EV_GLOBAL {
                let mut r = Reader::new(message.body());
                client.globals.push(Global {
                    name: r.u32().expect("global name"),
                    interface: r.string().expect("global interface").to_string(),
                    version: r.u32().expect("global version"),
                });
            }
        }
        client
    }

    pub fn new_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// Queue a request; the next roundtrip sends it.
    pub fn request(&mut self, object: u32, opcode: u16, args: &[Arg]) {
        self.conn.request(object, opcode, args);
    }

    /// Queue a request that carries fd. The connection keeps its own copy of
    /// fd until the request is sent.
    pub fn request_with_fd(&mut self, object: u32, opcode: u16, args: &[Arg], fd: BorrowedFd<'_>) {
        self.conn
            .request_with_fd(object, opcode, args, fd)
            .expect("send a request with an fd");
    }

    /// Bind the first global of interface at the lower of version and the
    /// version the compositor offers.
    pub fn bind(&mut self, interface: &str, version: u32) -> u32 {
        self.bind_each(interface, version)
            .into_iter()
            .next()
            .unwrap_or_else(|| panic!("the compositor does not offer {interface}"))
    }

    /// Bind every global of interface, as bind does: one per output for
    /// wl_output.
    pub fn bind_each(&mut self, interface: &str, version: u32) -> Vec<u32> {
        let offered: Vec<(u32, u32)> = (self.globals.iter())
            .filter(|g| g.interface == interface)
            .map(|g| (g.name, g.version.min(version)))
            .collect();
        let mut ids = Vec::new();
        for (name, version) in offered {
            let id = self.new_id();
            self.request(
                self.registry,
                wl_registry::BIND,
                &[
                    Arg::Uint(name),
                    Arg::Bind {
                        interface,
                        version,
                        new_id: id,
                    },
                ],
            );
            ids.push(id);
        }
        ids
    }

    /// Send everything queued, then read events until the compositor answers a
    /// wl_display.sync: it has handled every request sent before it. Returns
    /// the events that arrived meanwhile, in order.
    pub fn roundtrip(&mut self) -> Vec<Message> {
        let callback = self.new_id();
        self.request(WL_DISPLAY, wl_display::SYNC, &[Arg::NewId(callback)]);
        let deadline = Instant::now() + ROUNDTRIP_DEADLINE;
        let mut events = Vec::new();
        loop {
            self.conn.flush().expect("send requests to the compositor");
            while let Some(message) = self.conn.next_message().expect("read an event") {
                if message.object == callback {
                    return events;
                }
                if message.object == WL_DISPLAY {
                    if message.opcode == wl_display::EV_ERROR {
                        panic!("{}", protocol_error(message.body()));
                    }
                    // delete_id: ids are never reused, so there is nothing
                    // to free.
                    continue;
                }
                events.push(message);
            }
            let left = deadline.saturating_duration_since(Instant::now());
            assert!(
                !left.is_zero(),
                "the compositor did not answer a roundtrip in time"
            );
            let wait = if self.conn.has_pending_output() {
                left.min(RESEND_INTERVAL)
            } else {
                left
            };
            match self
                .conn
                .fill(Some(wait))
                .expect("read from the compositor")
            {
                Fill::Bytes(0) => panic!("the compositor closed the connection"),
                Fill::Bytes(_) | Fill::TimedOut => {}
            }
        }
    }
}
