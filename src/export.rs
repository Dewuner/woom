use std::{
    fs::File,
    io::{Seek, Write},
    os::unix::fs::FileExt,
    process::{Command, Stdio},
};

use anyhow::{Context, Result, ensure};
use rustix::fs::{MemfdFlags, memfd_create};
use tiny_skia::{FilterQuality, Pixmap, PixmapPaint, Transform};
use wayland_client::protocol::{wl_output::Transform as Rotation, wl_shm::Format};

use crate::{App, annotations::Annotations};

// wl_surface.set_buffer_transform asks the compositor to undo the capture transform.
fn orientation(rotation: Rotation, (w, h): (u32, u32)) -> Result<Transform> {
    let (w, h) = (w as f32, h as f32);
    let row = Transform::from_row;
    Ok(match rotation {
        Rotation::Normal => Transform::identity(),
        Rotation::_90 => row(0., 1., -1., 0., h, 0.),
        Rotation::_180 => row(-1., 0., 0., -1., w, h),
        Rotation::_270 => row(0., -1., 1., 0., 0., w),
        Rotation::Flipped => row(-1., 0., 0., 1., w, 0.),
        Rotation::Flipped90 => row(0., 1., 1., 0., 0., 0.),
        Rotation::Flipped180 => row(1., 0., 0., -1., 0., h),
        Rotation::Flipped270 => row(0., -1., -1., 0., h, w),
        _ => anyhow::bail!("unsupported capture transform"),
    })
}

// Keep the same BGRA channel order as the on-screen ink until PNG encoding.
fn normalize(pixels: &mut [u8], format: Format) -> Result<()> {
    use Format::*;
    let swap = matches!(format, Xbgr8888 | Abgr8888 | Xbgr2101010 | Abgr2101010);
    let ten_bit = match format {
        Xrgb8888 | Argb8888 | Xbgr8888 | Abgr8888 => false,
        Xrgb2101010 | Argb2101010 | Xbgr2101010 | Abgr2101010 => true,
        _ => anyhow::bail!("unsupported capture format"),
    };
    for pixel in pixels.as_chunks_mut::<4>().0 {
        if ten_bit {
            let value = u32::from_le_bytes(*pixel);
            *pixel = [
                (value >> 2) as u8,
                (value >> 12) as u8,
                (value >> 22) as u8,
                255,
            ];
        }
        if swap {
            pixel.swap(0, 2);
        }
        pixel[3] = 255;
    }
    Ok(())
}

impl App {
    fn render_image(&self, file: &File, size: (u32, u32), pixels: (u32, u32)) -> Result<Pixmap> {
        let crop = self
            .selection
            .rect(pixels)
            .context("empty screenshot region")?;
        let (w, h) = self.capture.size;
        let mut source = Pixmap::new(w, h).context("invalid capture size")?;
        file.read_exact_at(source.data_mut(), 0)?;
        normalize(
            source.data_mut(),
            self.capture.format.context("missing pixel format")?,
        )?;
        let (x, y, vw, vh) = self.camera.view.source(pixels);
        let (pw, ph) = (pixels.0 as f32, pixels.1 as f32);
        let (left, top) = (crop.x() as f32, crop.y() as f32);
        let transform = orientation(self.capture.transform.context("missing transform")?, (w, h))?
            .post_translate(-x as f32, -y as f32)
            .post_scale(pw / vw as f32, ph / vh as f32)
            .post_translate(-left, -top);
        let mut result = Pixmap::new(crop.width(), crop.height()).context("invalid region size")?;
        let paint = PixmapPaint {
            quality: FilterQuality::Bilinear,
            ..PixmapPaint::default()
        };
        result.draw_pixmap(0, 0, source.as_ref(), &paint, transform, None);
        drop(source);
        let (sx, sy) = (pw / size.0 as f32, ph / size.1 as f32);
        if let Some(path) = self.annotations.path(self.camera.view, size) {
            Annotations::stroke(
                &mut result,
                &path,
                Transform::from_row(sx, 0., 0., sy, -left, -top),
            );
        }
        let mask = self.spotlight.mask(size);
        let (cx, cy) = self.spotlight.center(self.cursor);
        let (cx, cy) = (cx * f64::from(size.0), cy * f64::from(size.1));
        for (y, row) in result
            .data_mut()
            .chunks_exact_mut(crop.width() as usize * 4)
            .enumerate()
        {
            for (x, pixel) in row.as_chunks_mut::<4>().0.iter_mut().enumerate() {
                pixel.swap(0, 2);
                if let Some(mask) = mask {
                    let dx = f64::from((left + x as f32 + 0.5) / sx) - cx;
                    let dy = f64::from((top + y as f32 + 0.5) / sy) - cy;
                    let light = 255 - u16::from(mask.alpha((dx * dx + dy * dy).sqrt()));
                    for channel in &mut pixel[..3] {
                        *channel = ((u16::from(*channel) * light + 127) / 255) as u8;
                    }
                }
            }
        }
        Ok(result)
    }

    pub fn copy_image(&self, file: &File, size: (u32, u32), pixels: (u32, u32)) -> Result<()> {
        let png = self.render_image(file, size, pixels)?.encode_png()?;
        let mut copy = Command::new("wl-copy")
            .args(["--type", "image/png"])
            .stdin(Stdio::piped())
            .spawn()
            .context("cannot start wl-copy")?;
        let write = copy
            .stdin
            .take()
            .context("missing clipboard pipe")?
            .write_all(&png);
        let status = copy.wait()?;
        ensure!(status.success(), "wl-copy failed: {status}");
        write?;
        if let Err(e) = notify(&png) {
            eprintln!("Woom: screenshot copied, notification unavailable: {e}");
        }
        Ok(())
    }
}

fn notify(png: &[u8]) -> Result<()> {
    // Each action owns its PNG even after another copy or the end of the session.
    let mut image = File::from(memfd_create("woom.png", MemfdFlags::CLOEXEC)?);
    image.write_all(png)?;
    image.rewind()?;
    let mut child = Command::new("sh").args(["-c", r#"
        if command -v swappy >/dev/null; then
            action=$(timeout 12s notify-send -t 10000 -a Woom -A default=打开 -A 'edit=打开 Swappy' Woom '截图已复制到剪贴板' </dev/null)
            case "$action" in default|edit) exec swappy -f - ;; esac
        else
            notify-send -t 3000 -a Woom Woom '截图已复制到剪贴板'
        fi
    "#]).stdin(image).spawn()?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

pub fn report_error(error: &anyhow::Error) {
    eprintln!("Woom: screenshot failed: {error:#}");
    let _ = Command::new("notify-send")
        .args(["-u", "critical", "Woom", "复制失败，请检查 wl-copy 后重试"])
        .status();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::selection::Selection;

    #[test]
    fn packed_formats_produce_the_same_opaque_bgra() {
        use Format::*;
        for (format, mut bytes) in [
            (Xrgb8888, [10, 20, 30, 0]),
            (Abgr8888, [30, 20, 10, 255]),
            (
                Xrgb2101010,
                ((30_u32 << 22) | (20 << 12) | (10 << 2)).to_le_bytes(),
            ),
            (
                Abgr2101010,
                ((10_u32 << 22) | (20 << 12) | (30 << 2)).to_le_bytes(),
            ),
        ] {
            normalize(&mut bytes, format).unwrap();
            assert_eq!(bytes, [10, 20, 30, 255]);
        }
    }

    #[test]
    fn zoom_and_pan_move_pixels_and_ink_under_a_fixed_selection() {
        let mut app = App::default();
        let size = (100, 100);
        app.capture.size = size;
        app.capture.format = Some(Format::Xrgb8888);
        app.capture.transform = Some(Rotation::Normal);
        let mut data = File::from(memfd_create("test", MemfdFlags::CLOEXEC).unwrap());
        let mut row = [0; 400];
        row[..200].fill(255);
        data.write_all(&row.repeat(100)).unwrap();
        app.selection = Selection::Area((0.25, 0.25), (0.75, 0.75));
        app.annotations.begin(crate::Tool::Pen, (0.5, 0.2));
        app.annotations.extend((0.5, 0.8));
        app.annotations.finish();
        let now = std::time::Instant::now();
        app.camera.scroll((0.5, 0.5), -10., now);
        app.camera.advance(now + std::time::Duration::from_secs(1));
        app.camera.press(1);
        app.camera.drag(0.1, 0., 20);
        let image = app.render_image(&data, size, size).unwrap();
        // The white/black boundary and the red line move to x=60, or 35 in the crop.
        let sample = |x| image.pixel(x, 25).unwrap();
        assert_eq!(sample(30).green(), 255);
        assert_eq!(sample(35).red(), 255);
        assert!(sample(35).green() < 100);
        assert_eq!(sample(40).red(), 0);
    }

    #[test]
    fn export_uses_the_original_buffer_and_undoes_rotation_before_cropping() {
        let mut app = App::default();
        app.capture.size = (3, 2);
        app.capture.format = Some(Format::Xrgb8888);
        let mut data = File::from(memfd_create("test", MemfdFlags::CLOEXEC).unwrap());
        for r in 1..=6 {
            data.write_all(&[0, 0, r, 0]).unwrap();
        }
        let mut red = |rotation, size, selection| {
            app.capture.transform = Some(rotation);
            app.selection = selection;
            let image = app.render_image(&data, size, size).unwrap();
            image.pixels().iter().map(|p| p.red()).collect::<Vec<_>>()
        };
        use Rotation::*;
        for (rotation, expected) in [
            (Normal, [1, 2, 3, 4, 5, 6]),
            (_180, [6, 5, 4, 3, 2, 1]),
            (Flipped, [3, 2, 1, 6, 5, 4]),
            (Flipped180, [4, 5, 6, 1, 2, 3]),
        ] {
            assert_eq!(red(rotation, (3, 2), Selection::Full), expected);
        }
        for (rotation, expected) in [
            (_90, [4, 1, 5, 2, 6, 3]),
            (_270, [3, 6, 2, 5, 1, 4]),
            (Flipped90, [1, 4, 2, 5, 3, 6]),
            (Flipped270, [6, 3, 5, 2, 4, 1]),
        ] {
            assert_eq!(red(rotation, (2, 3), Selection::Full), expected);
        }
        assert_eq!(
            red(_90, (2, 3), Selection::Area((0.5, 0.), (1., 1.))),
            [1, 2, 3]
        );
    }
}
