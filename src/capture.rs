use std::{fs::File, os::fd::AsFd};

use anyhow::{Context, Result, ensure};
use rustix::fs::{MemfdFlags, ftruncate, memfd_create};
use wayland_client::{
    Connection, Dispatch, EventQueue, QueueHandle, WEnum, delegate_noop,
    globals::GlobalList,
    protocol::{
        wl_buffer::WlBuffer,
        wl_output::{Transform, WlOutput},
        wl_shm::{Format, WlShm},
        wl_shm_pool::WlShmPool,
    },
};
use wayland_protocols::ext::{
    image_capture_source::v1::client::{
        ext_image_capture_source_v1::ExtImageCaptureSourceV1,
        ext_output_image_capture_source_manager_v1::ExtOutputImageCaptureSourceManagerV1,
    },
    image_copy_capture::v1::client::{
        ext_image_copy_capture_frame_v1::{self as frame, ExtImageCopyCaptureFrameV1},
        ext_image_copy_capture_manager_v1::{ExtImageCopyCaptureManagerV1, Options},
        ext_image_copy_capture_session_v1::{self as session, ExtImageCopyCaptureSessionV1},
    },
};

use crate::App;

#[derive(Default)]
pub struct Capture {
    pub size: (u32, u32),
    pub format: Option<Format>,
    negotiated: bool,
    ready: bool,
    error: Option<String>,
    pub transform: Option<Transform>,
}

fn layout((width, height): (u32, u32)) -> Result<(i32, i32)> {
    ensure!(width > 0 && height > 0, "empty capture");
    let stride = i32::try_from(width)?
        .checked_mul(4)
        .context("stride overflow")?;
    let size = stride
        .checked_mul(height.try_into()?)
        .context("capture exceeds wl_shm limit")?;
    Ok((stride, size))
}

pub fn shm_buffer(
    shm: &WlShm,
    qh: &QueueHandle<App>,
    (width, height): (u32, u32),
    format: Format,
) -> Result<(WlBuffer, File)> {
    let (stride, size) = layout((width, height))?;
    let fd = memfd_create("woom", MemfdFlags::CLOEXEC)?;
    ftruncate(&fd, size as u64)?;
    let pool = shm.create_pool(fd.as_fd(), size, qh, ());
    let buffer = pool.create_buffer(0, width as i32, height as i32, stride, format, qh, ());
    pool.destroy();
    Ok((buffer, fd.into()))
}

impl App {
    pub fn snapshot(
        &mut self,
        globals: &GlobalList,
        queue: &mut EventQueue<Self>,
        output: &WlOutput,
        shm: &WlShm,
    ) -> Result<(WlBuffer, File)> {
        let qh = queue.handle();
        let sources: ExtOutputImageCaptureSourceManagerV1 = globals
            .bind(&qh, 1..=1, ())
            .context("output capture unavailable")?;
        let manager: ExtImageCopyCaptureManagerV1 = globals
            .bind(&qh, 1..=1, ())
            .context("ext-image-copy-capture unavailable")?;
        let source = sources.create_source(output, &qh, ());
        let session = manager.create_session(&source, Options::empty(), &qh, ());
        source.destroy();
        while !self.capture.negotiated {
            self.dispatch_capture(queue)?;
        }
        let format = self
            .capture
            .format
            .context("no supported 32-bit wl_shm capture format")?;
        let (width, height) = self.capture.size;
        let (buffer, file) = shm_buffer(shm, &qh, self.capture.size, format)?;

        let frame = session.create_frame(&qh, ());
        frame.attach_buffer(&buffer);
        frame.damage_buffer(0, 0, width as i32, height as i32);
        frame.capture();
        while !self.capture.ready {
            self.dispatch_capture(queue)?;
        }
        frame.destroy();
        session.destroy();
        Ok((buffer, file))
    }

    fn dispatch_capture(&mut self, queue: &mut EventQueue<Self>) -> Result<()> {
        queue.blocking_dispatch(self)?;
        if let Some(error) = self.capture.error.take() {
            anyhow::bail!("{error}");
        }
        Ok(())
    }
}

impl Dispatch<ExtImageCopyCaptureSessionV1, ()> for App {
    fn event(
        app: &mut Self,
        _: &ExtImageCopyCaptureSessionV1,
        event: session::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let capture = &mut app.capture;
        match event {
            session::Event::BufferSize { width, height } => capture.size = (width, height),
            session::Event::ShmFormat {
                format: WEnum::Value(format),
            } => {
                use Format::*;
                if matches!(
                    format,
                    Xrgb8888
                        | Xbgr8888
                        | Argb8888
                        | Abgr8888
                        | Xrgb2101010
                        | Xbgr2101010
                        | Argb2101010
                        | Abgr2101010
                ) {
                    capture.format.get_or_insert(format);
                }
            }
            session::Event::Done => capture.negotiated = true,
            session::Event::Stopped => capture.error = Some("capture session stopped".into()),
            _ => (),
        }
    }
}

impl Dispatch<ExtImageCopyCaptureFrameV1, ()> for App {
    fn event(
        app: &mut Self,
        _: &ExtImageCopyCaptureFrameV1,
        event: frame::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            frame::Event::Transform {
                transform: WEnum::Value(transform),
            } => app.capture.transform = Some(transform),
            frame::Event::Ready => app.capture.ready = true,
            frame::Event::Failed { reason } => {
                app.capture.error = Some(format!("capture failed: {reason:?}"))
            }
            _ => (),
        }
    }
}

delegate_noop!(App: ignore WlShm);
delegate_noop!(App: ignore WlShmPool);
delegate_noop!(App: ignore WlBuffer);
delegate_noop!(App: ignore ExtImageCaptureSourceV1);
delegate_noop!(App: ignore ExtOutputImageCaptureSourceManagerV1);
delegate_noop!(App: ignore ExtImageCopyCaptureManagerV1);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buffer_size_uses_physical_pixels_and_fits_wire_format() {
        assert_eq!(layout((2880, 1800)).unwrap(), (11520, 20736000));
        assert!(layout((0, 20)).is_err());
        assert!(layout((1920, 0)).is_err());
        assert!(layout((65536, 65536)).is_err());
        assert!(layout((u32::MAX, 1)).is_err());
    }
}
