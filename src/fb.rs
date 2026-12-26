//! Minimale Linux-framebuffer-backend (RGB565) voor embedded-graphics.
//!
//! Op de CoreMP135 is `/dev/fb1` het 320x240 ILI9342C LCD (`fb_ili9342c`, 16 bpp);
//! `/dev/fb0` is de DPI/HDMI-uitgang (1280x720) waar de console op zit.

use std::fs::{File, OpenOptions};
use std::os::unix::fs::FileExt;
use std::path::Path;

use anyhow::{bail, Context, Result};
use embedded_graphics::pixelcolor::raw::RawU16;
use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::*;

pub struct Framebuffer {
    file: File,
    width: u32,
    height: u32,
    stride: usize,
    pixels: Vec<u16>,
    out: Vec<u8>,
}

fn sysfs(name: &str, attr: &str) -> Result<String> {
    let p = format!("/sys/class/graphics/{name}/{attr}");
    Ok(std::fs::read_to_string(&p).with_context(|| p.clone())?.trim().to_string())
}

impl Framebuffer {
    pub fn open(dev: &Path) -> Result<Self> {
        let name = dev
            .file_name()
            .and_then(|n| n.to_str())
            .context("ongeldig framebuffer-pad")?;
        let (w, h) = sysfs(name, "virtual_size")?
            .split_once(',')
            .map(|(w, h)| (w.parse::<u32>(), h.parse::<u32>()))
            .context("virtual_size")?;
        let (width, height) = (w?, h?);
        let bpp: u32 = sysfs(name, "bits_per_pixel")?.parse()?;
        if bpp != 16 {
            bail!("{name}: {bpp} bpp niet ondersteund (alleen RGB565)");
        }
        let stride: usize = sysfs(name, "stride")?.parse()?;
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .open(dev)
            .with_context(|| format!("open {}", dev.display()))?;
        tracing::info!("framebuffer {} ({name}): {width}x{height} {bpp}bpp stride {stride}", dev.display());
        Ok(Self {
            file,
            width,
            height,
            stride,
            pixels: vec![0; (width * height) as usize],
            out: vec![0; stride * height as usize],
        })
    }

    pub fn flush(&mut self) -> Result<()> {
        let w = self.width as usize;
        for (y, row) in self.pixels.chunks_exact(w).enumerate() {
            let line = &mut self.out[y * self.stride..y * self.stride + w * 2];
            for (dst, px) in line.as_chunks_mut::<2>().0.iter_mut().zip(row) {
                dst.copy_from_slice(&px.to_le_bytes());
            }
        }
        self.file.write_all_at(&self.out, 0)?;
        Ok(())
    }
}

impl OriginDimensions for Framebuffer {
    fn size(&self) -> Size {
        Size::new(self.width, self.height)
    }
}

impl DrawTarget for Framebuffer {
    type Color = Rgb565;
    type Error = core::convert::Infallible;

    fn draw_iter<I>(&mut self, pixels: I) -> Result<(), Self::Error>
    where
        I: IntoIterator<Item = Pixel<Self::Color>>,
    {
        let (w, h) = (self.width as i32, self.height as i32);
        for Pixel(p, c) in pixels {
            if p.x >= 0 && p.y >= 0 && p.x < w && p.y < h {
                self.pixels[(p.y * w + p.x) as usize] = RawU16::from(c).into_inner();
            }
        }
        Ok(())
    }

    fn clear(&mut self, color: Self::Color) -> Result<(), Self::Error> {
        self.pixels.fill(RawU16::from(color).into_inner());
        Ok(())
    }
}
