use crate::error::{CoreError, CoreResult};
use image::{DynamicImage, RgbaImage};
use std::{os::unix::ffi::OsStrExt, path::Path};

#[repr(C)]
#[derive(Default)]
struct Size {
    width: u32,
    height: u32,
    source_width: u32,
    source_height: u32,
}

unsafe extern "C" {
    fn magnet_macos_thumbnail(
        path: *const u8,
        length: usize,
        video: i32,
        pixels: *mut u8,
        size: *mut Size,
    ) -> i32;
}

pub(super) fn extract(path: &Path, video: bool) -> CoreResult<(DynamicImage, u32, u32)> {
    let path = path.as_os_str().as_bytes();
    let mut pixels = vec![0; 256 * 256 * 4];
    let mut size = Size::default();
    // The native backend writes at most 256 x 256 RGBA pixels.
    let success = unsafe {
        magnet_macos_thumbnail(path.as_ptr(), path.len(), video as i32, pixels.as_mut_ptr(), &mut size)
    };
    if success < 0 { return Err(CoreError::ThumbnailTimeout); }
    if success == 0 || size.width > 256 || size.height > 256 {
        return Err(CoreError::OperationBlocked("Could not decode media thumbnail".into()));
    }
    pixels.truncate(size.width as usize * size.height as usize * 4);
    let image = RgbaImage::from_raw(size.width, size.height, pixels)
        .ok_or_else(|| CoreError::OperationBlocked("Invalid thumbnail dimensions".into()))?;
    Ok((DynamicImage::ImageRgba8(image), size.source_width, size.source_height))
}
