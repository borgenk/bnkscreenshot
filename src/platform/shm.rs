//! A shared-memory pixel buffer: a memfd sized for one XRGB8888 image, mapped
//! shared and writable. The fd goes to the compositor through
//! wl_shm.create_pool, and both sides see the same pixels.
//!
//! A capture buffer is written by the compositor and read here; an overlay
//! buffer is painted here and read by the compositor. The mapping stays valid
//! after the fd is closed and after the pool and buffer are destroyed, so a
//! capture can outlive its Wayland objects as the frozen frame.

use std::os::fd::{AsFd, BorrowedFd, OwnedFd};

use crate::platform::error::{Error, Result};
use crate::platform::ffi::{self, SharedMapping};

/// Bytes per XRGB8888 pixel.
const BYTES_PER_PIXEL: u32 = 4;

pub struct ShmFile {
    fd: OwnedFd,
    map: SharedMapping,
    width: u32,
    height: u32,
}

impl ShmFile {
    /// A zeroed buffer of width by height pixels, rows packed with a stride of
    /// width * 4 bytes. The sizes come from the compositor, so the size math
    /// is checked; an empty or oversized buffer is an error.
    pub fn new(width: u32, height: u32) -> Result<Self> {
        let too_large = || Error::msg(format!("a {width}x{height} buffer is too large"));
        if width == 0 || height == 0 {
            return Err(Error::msg(format!("a {width}x{height} buffer is empty")));
        }
        let stride = width.checked_mul(BYTES_PER_PIXEL).ok_or_else(too_large)?;
        // The pool size and the stride go over the wire as i32.
        let size = stride
            .checked_mul(height)
            .filter(|&size| i32::try_from(size).is_ok())
            .ok_or_else(too_large)?;
        let len = usize::try_from(size).map_err(|_| too_large())?;
        let fd = ffi::memfd(len)?;
        let map = SharedMapping::new(fd.as_fd(), len)?;
        Ok(Self {
            fd,
            map,
            width,
            height,
        })
    }

    /// The memfd, for wl_shm.create_pool.
    pub fn fd(&self) -> BorrowedFd<'_> {
        self.fd.as_fd()
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    /// Bytes per row.
    pub fn stride(&self) -> u32 {
        self.width * BYTES_PER_PIXEL
    }

    /// The buffer's size in bytes, for wl_shm.create_pool.
    pub fn size(&self) -> u32 {
        self.stride() * self.height
    }

    /// The pixels, row by row, one 0xXXRRGGBB word each.
    pub fn pixels(&self) -> &[u32] {
        self.map.words()
    }

    pub fn pixels_mut(&mut self) -> &mut [u32] {
        self.map.words_mut()
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Seek};

    use crate::platform::shm::*;

    #[test]
    fn a_buffer_holds_one_word_per_pixel_and_the_file_sees_them() {
        let mut shm = ShmFile::new(3, 2).expect("a small buffer");
        assert_eq!((shm.width(), shm.height()), (3, 2));
        assert_eq!(shm.stride(), 12);
        assert_eq!(shm.size(), 24);
        assert_eq!(shm.pixels().len(), 6);
        assert!(
            shm.pixels().iter().all(|&p| p == 0),
            "a new buffer is black"
        );

        shm.pixels_mut()[4] = 0x00ff_8000;
        // Read through a duplicate of the fd, as the compositor reads through
        // its own mapping.
        let mut file = std::fs::File::from(shm.fd().try_clone_to_owned().unwrap());
        let mut bytes = Vec::new();
        file.rewind().unwrap();
        file.read_to_end(&mut bytes).unwrap();
        assert_eq!(bytes.len(), 24);
        assert_eq!(bytes[16..20], 0x00ff_8000u32.to_ne_bytes());
    }

    #[test]
    fn empty_and_oversized_buffers_are_refused() {
        assert!(ShmFile::new(0, 10).is_err());
        assert!(ShmFile::new(10, 0).is_err());
        assert!(ShmFile::new(u32::MAX, 1).is_err(), "the stride overflows");
        assert!(
            ShmFile::new(65_536, 65_536).is_err(),
            "the size overflows u32"
        );
        assert!(
            ShmFile::new(32_768, 16_385).is_err(),
            "the size does not fit the i32 the pool size travels as"
        );
    }

    #[test]
    fn a_full_size_frame_maps_and_paints_end_to_end() {
        let mut shm = ShmFile::new(4000, 2400).expect("a large frame");
        let last = shm.pixels().len() - 1;
        shm.pixels_mut()[last] = 0x0012_3456;
        assert_eq!(shm.pixels()[last], 0x0012_3456);
    }
}
