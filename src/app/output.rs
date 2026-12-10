//! One output: what wl_output and xdg_output say about it, and everything
//! the overlay keeps per output (capture, surface, layout, fonts).

use crate::app::capture::Capture;
use crate::app::overlay::Overlay;
use crate::layout::Layout;
use crate::platform::error::{Error, Result};
use crate::platform::geom::Rect;
use crate::platform::protocol::{wl_output, zxdg_output_v1};
use crate::platform::wire::{Message, Reader};
use crate::render::text::Text;

pub struct Output {
    /// The registry name of the wl_output global.
    pub global: u32,
    pub wl_output: u32,
    pub xdg_output: Option<u32>,
    wl_name: Option<String>,
    xdg_name: Option<String>,
    /// The current mode in device pixels.
    mode: Option<(i32, i32)>,
    /// wl_output.geometry's position and scale, for a compositor without
    /// xdg_output.
    position: (i32, i32),
    scale: i32,
    transform: u32,
    logical_position: Option<(i32, i32)>,
    logical_size: Option<(i32, i32)>,
    done: bool,
    pub capture: Option<Capture>,
    pub overlay: Option<Overlay>,
    pub layout: Option<Layout>,
    pub text: Option<Text>,
}

impl Output {
    pub fn new(global: u32, wl_output: u32) -> Self {
        Self {
            global,
            wl_output,
            xdg_output: None,
            wl_name: None,
            xdg_name: None,
            mode: None,
            position: (0, 0),
            scale: 1,
            transform: wl_output::TRANSFORM_NORMAL,
            logical_position: None,
            logical_size: None,
            done: false,
            capture: None,
            overlay: None,
            layout: None,
            text: None,
        }
    }

    /// The name the report uses: xdg_output's, else wl_output's, else
    /// output-N from its position in the list.
    pub fn name(&self, index: usize) -> String {
        self.xdg_name
            .clone()
            .or_else(|| self.wl_name.clone())
            .unwrap_or_else(|| format!("output-{}", index + 1))
    }

    /// Whether everything the overlay needs has arrived.
    pub fn complete(&self) -> bool {
        self.done && self.mode.is_some() && self.logical().is_some()
    }

    /// Position and size in the global logical space.
    pub fn logical(&self) -> Option<Rect> {
        let (x, y) = self.logical_position.unwrap_or(self.position);
        let (w, h) = match self.logical_size {
            Some(size) => size,
            None => {
                let (w, h) = self.mode?;
                (w / self.scale.max(1), h / self.scale.max(1))
            }
        };
        Some(Rect::new(x, y, w, h))
    }

    pub fn check_transform(&self) -> Result<()> {
        if self.transform != wl_output::TRANSFORM_NORMAL {
            return Err(Error::msg("rotated outputs are not supported"));
        }
        Ok(())
    }

    /// Handle a wl_output or xdg_output event if it is this output's.
    pub fn handle(&mut self, msg: &Message) -> Result<bool> {
        let r = &mut Reader::new(msg.body());
        if msg.object == self.wl_output {
            match msg.opcode {
                wl_output::EV_GEOMETRY => {
                    let (x, y) = (r.i32()?, r.i32()?);
                    let _physical = (r.i32()?, r.i32()?);
                    let _subpixel = r.i32()?;
                    let _make = r.string()?;
                    let _model = r.string()?;
                    self.position = (x, y);
                    self.transform = r.u32()?;
                }
                wl_output::EV_MODE => {
                    let flags = r.u32()?;
                    let (w, h) = (r.i32()?, r.i32()?);
                    if flags & wl_output::MODE_CURRENT != 0 {
                        self.mode = Some((w, h));
                    }
                }
                wl_output::EV_SCALE => self.scale = r.i32()?,
                wl_output::EV_NAME => self.wl_name = Some(r.string()?.to_string()),
                wl_output::EV_DONE => self.done = true,
                _ => {}
            }
            return Ok(true);
        }
        if Some(msg.object) == self.xdg_output {
            match msg.opcode {
                zxdg_output_v1::EV_LOGICAL_POSITION => {
                    self.logical_position = Some((r.i32()?, r.i32()?));
                }
                zxdg_output_v1::EV_LOGICAL_SIZE => self.logical_size = Some((r.i32()?, r.i32()?)),
                zxdg_output_v1::EV_NAME => self.xdg_name = Some(r.string()?.to_string()),
                _ => {}
            }
            return Ok(true);
        }
        Ok(false)
    }
}
