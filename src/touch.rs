//! Touchscreen van de CoreMP135 (`EP0110M09`, FT6x36-compatibel, `/dev/input/event0`).
//!
//! Alleen tikken worden herkend (aanraken + loslaten); de positie maakt niet uit, zodat er
//! geen kalibratie nodig is. Elke tik wordt als [`DisplayEvent::Tap`] naar de display-thread gestuurd.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use tokio::sync::mpsc;
use tracing::{info, warn};

use crate::DisplayEvent;

const EV_KEY: u16 = 0x01;
const BTN_TOUCH: u16 = 0x14a;

/// `struct input_event`: timeval (2 × `long`) + type u16 + code u16 + value i32.
const EVENT_SIZE: usize = 2 * std::mem::size_of::<std::os::raw::c_long>() + 8;

/// Zoekt het touch-apparaat op naam; valt terug op `/dev/input/event0`.
pub fn find_device() -> Option<PathBuf> {
    let dir = std::fs::read_dir("/sys/class/input").ok()?;
    for e in dir.flatten() {
        let name = e.file_name();
        let Some(name) = name.to_str() else { continue };
        if !name.starts_with("event") {
            continue;
        }
        let dev_name = std::fs::read_to_string(e.path().join("device/name")).unwrap_or_default();
        if dev_name.trim() == "EP0110M09" || dev_name.to_lowercase().contains("touch") {
            return Some(Path::new("/dev/input").join(name));
        }
    }
    let p = Path::new("/dev/input/event0");
    p.exists().then(|| p.into())
}

/// Leest het touch-apparaat en meldt tikken; probeert opnieuw als het apparaat (nog) niet bestaat.
pub fn touch_thread(tx: mpsc::Sender<DisplayEvent>) {
    let mut warned = false;
    loop {
        let Some(dev) = find_device() else {
            if !warned {
                warn!("geen touchscreen gevonden, opnieuw over 10 s");
                warned = true;
            }
            std::thread::sleep(Duration::from_secs(10));
            continue;
        };
        let mut f = match File::open(&dev) {
            Ok(f) => f,
            Err(e) => {
                warn!("touchscreen {}: {e}", dev.display());
                std::thread::sleep(Duration::from_secs(10));
                continue;
            }
        };
        info!("touchscreen {}", dev.display());
        let mut buf = [0u8; EVENT_SIZE];
        let mut last_tap = Instant::now() - Duration::from_secs(1);
        loop {
            if let Err(e) = f.read_exact(&mut buf) {
                warn!("touchscreen lezen: {e}");
                break;
            }
            let off = EVENT_SIZE - 8;
            let typ = u16::from_ne_bytes([buf[off], buf[off + 1]]);
            let code = u16::from_ne_bytes([buf[off + 2], buf[off + 3]]);
            let value = i32::from_ne_bytes([buf[off + 4], buf[off + 5], buf[off + 6], buf[off + 7]]);
            // Tik = loslaten van BTN_TOUCH; korte dender (<250 ms) negeren.
            if typ == EV_KEY && code == BTN_TOUCH && value == 0 && last_tap.elapsed() > Duration::from_millis(250) {
                last_tap = Instant::now();
                if tx.blocking_send(DisplayEvent::Tap).is_err() {
                    return;
                }
            }
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}
