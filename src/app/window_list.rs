//! The window list request. Bring-up asks once, before any capture starts, so
//! the answer describes the windows the frozen frame shows. A compositor
//! answers requests in order, so the answer is whole by the time the captures
//! are ready; one still missing then leaves the session without window data.

use crate::app::State;
use crate::platform::error::Result;
use crate::platform::protocol::bnkscreenshot_window_list_v1 as list;
use crate::platform::wire::Message;
use crate::windows::{self, MAX_WINDOWS, WindowInfo};

pub enum WindowList {
    /// No list request is out: the compositor has no window list global, or
    /// the answer has been taken.
    Idle,
    /// The windows received so far.
    Asked(Vec<WindowInfo>),
    Answered(Vec<WindowInfo>),
}

impl State {
    /// Ask the window list global, when the compositor has one, for the
    /// windows on screen.
    pub(crate) fn ask_windows(&mut self) {
        if let Some(object) = self.globals.window_list {
            self.conn.request(object, list::LIST, &[]);
            self.window_list = WindowList::Asked(Vec::new());
        }
    }

    /// The answer, if it is whole. Events that arrive after this are dropped.
    pub(crate) fn take_windows(&mut self) -> Option<Vec<WindowInfo>> {
        match std::mem::replace(&mut self.window_list, WindowList::Idle) {
            WindowList::Answered(windows) => Some(windows),
            WindowList::Idle | WindowList::Asked(_) => None,
        }
    }

    /// Handle a message on the window list object; false when it is not one.
    /// After done the object is destroyed and forgotten, so a later object
    /// that reuses its id is not taken for it.
    pub(crate) fn handle_window_list(&mut self, msg: &Message) -> Result<bool> {
        let Some(object) = self.globals.window_list.filter(|&id| id == msg.object) else {
            return Ok(false);
        };
        match msg.opcode {
            list::EV_WINDOW => {
                if let WindowList::Asked(windows) = &mut self.window_list
                    && windows.len() < MAX_WINDOWS
                {
                    windows.extend(windows::parse_window(msg.body()));
                }
            }
            list::EV_DONE => {
                if let WindowList::Asked(windows) =
                    std::mem::replace(&mut self.window_list, WindowList::Idle)
                {
                    self.window_list = WindowList::Answered(windows);
                }
                self.conn.request(object, list::DESTROY, &[]);
                self.globals.window_list = None;
            }
            _ => {}
        }
        Ok(true)
    }
}
