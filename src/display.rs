//! Weergave op het 320x240 LCD van de CoreMP135.
//!
//! Indeling:
//! ```text
//! +----------------------------------------------+
//! | P2000 core            ● 3 peers   10:49:51   |  kopbalk
//! | 10:49:51  AMBULANCE A2      -103.5 dBm       |  laatste bericht
//! | 1420010 1420999                              |
//! | A2 (DIA: ja) AMBU 17110 Piet Mondriaanpad    |  (groot, gewrapt)
//! | 3202EZ Spijkenisse SPIJKN bon 167467         |
//! |----------------------------------------------|
//! | 10:49:39 SPOED AMBU                          |  historie
//! | 10:49:28 afd Chir.                           |
//! | ...                                          |
//! | rssi -104 sync 150 pages 71 vbat 3.90  USB ok|  voetregel
//! +----------------------------------------------+
//! ```

use std::collections::VecDeque;

use chrono::{DateTime, Local};
use embedded_graphics::mono_font::iso_8859_1::{FONT_10X20, FONT_6X10, FONT_7X13_BOLD, FONT_9X15};
use embedded_graphics::mono_font::{MonoFont, MonoTextStyle};
use embedded_graphics::pixelcolor::Rgb565;
use embedded_graphics::prelude::*;
use embedded_graphics::primitives::{Circle, Line, PrimitiveStyle, Rectangle};
use embedded_graphics::text::{Baseline, Text};

use crate::decoder::{Alive, Prio};
use crate::Message;

const BG: Rgb565 = Rgb565::BLACK;
const HEADER_BG: Rgb565 = Rgb565::new(2, 6, 10);
const DIM: Rgb565 = Rgb565::new(16, 32, 16);
const TEXT: Rgb565 = Rgb565::WHITE;
const RED: Rgb565 = Rgb565::new(31, 10, 6);
const ORANGE: Rgb565 = Rgb565::new(31, 40, 0);
const YELLOW: Rgb565 = Rgb565::new(31, 60, 4);
const GREEN: Rgb565 = Rgb565::new(6, 50, 8);

pub fn prio_color(p: Prio) -> Rgb565 {
    match p {
        Prio::High => RED,
        Prio::Medium => ORANGE,
        Prio::Low => YELLOW,
        Prio::Unknown => TEXT,
    }
}

/// UPS-gegevens voor de UPS-regel (uit `ups/<node>/status`).
#[derive(Debug, Clone)]
pub struct UpsInfo {
    /// online / on_battery / low_battery / comm_lost
    pub state: String,
    pub charge: Option<f64>,
    pub runtime_s: Option<f64>,
    pub power_w: Option<f64>,
    pub input_voltage: Option<f64>,
    pub replace_battery: bool,
    pub received: DateTime<Local>,
}

/// Na zoveel seconden zonder update geldt de UPS-informatie als verouderd.
const UPS_STALE_S: i64 = 90;

#[derive(Default)]
pub struct State {
    pub node: String,
    pub messages: VecDeque<Message>,
    pub max_messages: usize,
    pub alive: Option<Alive>,
    pub last_rssi: Option<f32>,
    pub serial_ok: bool,
    pub peers: usize,
    /// `None` = geen UPS geconfigureerd: dan ook geen UPS-regel.
    pub ups: Option<UpsInfo>,
}

impl State {
    pub fn new(node: &str) -> Self {
        Self { node: node.into(), max_messages: 32, ..Default::default() }
    }

    /// Voegt een bericht toe; dubbelen (zelfde tekst + capcodes binnen 2 min, bijv. van een
    /// andere node of een herhaalde uitzending) worden overgeslagen. Geeft `true` als het nieuw was.
    pub fn push(&mut self, m: Message) -> bool {
        let t = parse_time(&m);
        let dup = self.messages.iter().any(|o| {
            o.page.msg == m.page.msg
                && o.page.capcodes == m.page.capcodes
                && (parse_time(o) - t).num_seconds().abs() < 120
        });
        if dup {
            return false;
        }
        self.messages.push_front(m);
        self.messages.truncate(self.max_messages);
        true
    }
}

fn parse_time(m: &Message) -> DateTime<Local> {
    m.page
        .ts
        .as_deref()
        .or(Some(m.received_at.as_str()))
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|t| t.with_timezone(&Local))
        .unwrap_or_else(Local::now)
}

/// Breekt tekst af op woordgrenzen; te lange woorden worden hard afgebroken.
pub fn wrap(text: &str, cols: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut cur = String::new();
    for word in text.split_whitespace() {
        let mut word: Vec<char> = word.chars().collect();
        while word.len() > cols {
            if !cur.is_empty() {
                lines.push(std::mem::take(&mut cur));
            }
            lines.push(word.drain(..cols).collect());
        }
        let word: String = word.into_iter().collect();
        let need = cur.chars().count() + usize::from(!cur.is_empty()) + word.chars().count();
        if need > cols && !cur.is_empty() {
            lines.push(std::mem::take(&mut cur));
        }
        if !cur.is_empty() {
            cur.push(' ');
        }
        cur.push_str(&word);
    }
    if !cur.is_empty() {
        lines.push(cur);
    }
    lines
}

fn truncate(s: &str, cols: usize) -> String {
    if s.chars().count() <= cols {
        s.to_string()
    } else {
        let mut t: String = s.chars().take(cols.saturating_sub(1)).collect();
        t.push('~');
        t
    }
}

fn text<D: DrawTarget<Color = Rgb565>>(d: &mut D, s: &str, x: i32, y: i32, font: &MonoFont, c: Rgb565) {
    let _ = Text::with_baseline(s, Point::new(x, y), MonoTextStyle::new(font, c), Baseline::Top).draw(d);
}

fn text_right<D: DrawTarget<Color = Rgb565>>(d: &mut D, s: &str, right: i32, y: i32, font: &MonoFont, c: Rgb565) {
    let w = s.chars().count() as i32 * font.character_size.width as i32;
    text(d, s, right - w, y, font, c);
}

fn fill<D: DrawTarget<Color = Rgb565>>(d: &mut D, x: i32, y: i32, w: u32, h: u32, c: Rgb565) {
    let _ = Rectangle::new(Point::new(x, y), Size::new(w, h))
        .into_styled(PrimitiveStyle::with_fill(c))
        .draw(d);
}

pub fn render<D: DrawTarget<Color = Rgb565>>(d: &mut D, st: &State, now: DateTime<Local>) {
    let size = d.bounding_box().size;
    let (w, h) = (size.width as i32, size.height as i32);
    let _ = d.clear(BG);

    // Kopbalk
    fill(d, 0, 0, w as u32, 18, HEADER_BG);
    text(d, &format!("P2000 {}", st.node), 4, 3, &FONT_7X13_BOLD, TEXT);
    text_right(d, &now.format("%H:%M:%S").to_string(), w - 4, 3, &FONT_7X13_BOLD, TEXT);
    let peers = format!("{} peer{}", st.peers, if st.peers == 1 { "" } else { "s" });
    let pc = if st.peers > 0 { GREEN } else { DIM };
    text_right(d, &peers, w - 4 - 9 * 7 - 6, 5, &FONT_6X10, pc);

    let footer_y = h - 12;
    // Extra regel boven de voetregel als er een UPS is
    let ups_y = footer_y - 12;
    let hist_end = if st.ups.is_some() { ups_y } else { footer_y };
    let mut y = 22;

    if let Some(m) = st.messages.front() {
        let col = prio_color(m.prio);
        let t = parse_time(m);
        let age = (now - t).num_seconds();

        // Regel 1: tijd, discipline-label, rssi, bron-node
        text(d, &t.format("%H:%M:%S").to_string(), 4, y, &FONT_7X13_BOLD, TEXT);
        let label = m.discipline.to_uppercase();
        let lw = label.len() as u32 * 7 + 6;
        // Label krijgt prio-kleur zolang het bericht vers is (< 5 min)
        let (lbg, lfg) = if age < 300 { (col, BG) } else { (DIM, BG) };
        fill(d, 70, y - 1, lw, 15, lbg);
        text(d, &label, 73, y, &FONT_7X13_BOLD, lfg);
        let mut right = String::new();
        if let Some(r) = m.page.rssi {
            right.push_str(&format!("{r:.0}dBm"));
        }
        if m.node != st.node {
            right.push_str(&format!(" @{}", m.node));
        }
        text_right(d, &right, w - 4, y + 2, &FONT_6X10, DIM);
        y += 16;

        // Regel 2: capcodes
        let caps: Vec<String> = m.page.capcodes.iter().map(|c| format!("{c:07}")).collect();
        text(d, &truncate(&caps.join(" "), 40), 4, y, &FONT_6X10, DIM);
        // Decoder markeert berichten met onherstelbare bitfouten als `damaged`
        if m.page.extra.get("damaged").and_then(|v| v.as_bool()) == Some(true) {
            text_right(d, "beschadigd", w - 4, y, &FONT_6X10, ORANGE);
        }
        y += 12;

        // Berichttekst: groot als het past, anders kleiner
        let area = 148 - y;
        let candidates: [&MonoFont; 3] = [&FONT_10X20, &FONT_9X15, &FONT_6X10];
        let mut chosen = (candidates[2], wrap(&m.page.msg, 52));
        for f in candidates {
            let cols = ((w - 8) / f.character_size.width as i32) as usize;
            let lines = wrap(&m.page.msg, cols);
            if lines.len() as i32 * f.character_size.height as i32 <= area {
                chosen = (f, lines);
                break;
            }
        }
        let (font, lines) = chosen;
        for l in lines {
            if y + font.character_size.height as i32 > 150 {
                break;
            }
            text(d, &l, 4, y, font, col);
            y += font.character_size.height as i32;
        }
    } else {
        text(d, "Wachten op berichten...", 4, 60, &FONT_10X20, DIM);
        let s = if st.serial_ok { "decoder verbonden" } else { "decoder NIET verbonden" };
        text(d, s, 4, 90, &FONT_9X15, if st.serial_ok { GREEN } else { RED });
    }

    // Historie
    let hy = 152;
    let _ = Line::new(Point::new(0, hy), Point::new(w, hy))
        .into_styled(PrimitiveStyle::with_stroke(DIM, 1))
        .draw(d);
    let mut y = hy + 3;
    for m in st.messages.iter().skip(1) {
        if y + 10 > hist_end - 1 {
            break;
        }
        let t = parse_time(m).format("%H:%M").to_string();
        text(d, &t, 4, y, &FONT_6X10, DIM);
        text(d, &truncate(&m.page.msg, 44), 4 + 6 * 6, y, &FONT_6X10, prio_color(m.prio));
        y += 10;
    }

    if let Some(u) = &st.ups {
        render_ups(d, u, now, ups_y, w);
    }

    // Voetregel met decoderstatus
    fill(d, 0, footer_y, w as u32, 12, HEADER_BG);
    let mut f = String::new();
    if let Some(r) = st.last_rssi {
        f.push_str(&format!("rssi {r:.0} "));
    }
    if let Some(a) = &st.alive {
        if let Some(s) = a.syncs {
            f.push_str(&format!("sync {s} "));
        }
        if let Some(p) = a.pages {
            f.push_str(&format!("pages {p} "));
        }
        if let Some(v) = a.vbat {
            f.push_str(&format!("vbat {v:.2}"));
        }
    }
    text(d, &f, 4, footer_y + 1, &FONT_6X10, TEXT);
    let (s, c) = if st.serial_ok { ("USB ok", GREEN) } else { ("USB --", RED) };
    text_right(d, s, w - 4, footer_y + 1, &FONT_6X10, c);
}

fn dot<D: DrawTarget<Color = Rgb565>>(d: &mut D, x: i32, y: i32, ok: bool) {
    let _ = Circle::new(Point::new(x, y + 1), 7)
        .into_styled(PrimitiveStyle::with_fill(if ok { GREEN } else { RED }))
        .draw(d);
}

fn section<D: DrawTarget<Color = Rgb565>>(d: &mut D, title: &str, y: i32, w: i32) {
    text(d, title, 4, y, &FONT_6X10, DIM);
    let x0 = 4 + title.len() as i32 * 6 + 4;
    let _ = Line::new(Point::new(x0, y + 5), Point::new(w - 4, y + 5))
        .into_styled(PrimitiveStyle::with_stroke(HEADER_BG, 1))
        .draw(d);
}

/// Statuspagina (na een tik op het scherm): netwerk/ZeroTier, diensten en bereikbaarheid.
pub fn render_status<D: DrawTarget<Color = Rgb565>>(
    d: &mut D,
    st: Option<&crate::sysstatus::SysStatus>,
    serial_ok: bool,
    now: DateTime<Local>,
) {
    let size = d.bounding_box().size;
    let (w, h) = (size.width as i32, size.height as i32);
    let _ = d.clear(BG);
    fill(d, 0, 0, w as u32, 18, HEADER_BG);
    let host = st.map(|s| s.hostname.as_str()).unwrap_or("");
    text(d, &format!("Status {host}"), 4, 3, &FONT_7X13_BOLD, TEXT);
    text_right(d, &now.format("%H:%M:%S").to_string(), w - 4, 3, &FONT_7X13_BOLD, TEXT);

    let Some(s) = st else {
        text(d, "Status ophalen...", 4, 60, &FONT_10X20, DIM);
        return;
    };

    // Netwerk: één regel per interface, ZeroTier-netwerken met naam en status
    let mut y = 21;
    let zt = match s.zt_online {
        Some(true) => ("ZeroTier online", GREEN),
        Some(false) => ("ZeroTier OFFLINE", RED),
        None => ("ZeroTier ?", ORANGE),
    };
    section(d, "Netwerk", y, w - zt.0.len() as i32 * 6 - 8);
    text_right(d, zt.0, w - 4, y, &FONT_6X10, zt.1);
    y += 11;
    for i in &s.ifaces {
        let zt_net = s.zt_networks.iter().find(|n| n.addr == i.addr);
        let ok = zt_net.map(|n| n.status == "OK").unwrap_or(true);
        dot(d, 4, y, ok);
        text(d, &truncate(&i.label, 14), 14, y, &FONT_7X13_BOLD, TEXT);
        text(d, &i.addr, 120, y, &FONT_7X13_BOLD, TEXT);
        if let Some(n) = zt_net {
            if n.status != "OK" {
                text_right(d, &n.status, w - 4, y + 2, &FONT_6X10, RED);
            }
        }
        y += 14;
    }
    if s.ifaces.is_empty() {
        text(d, "geen IPv4-adres!", 14, y, &FONT_7X13_BOLD, RED);
        y += 14;
    }

    // Diensten: twee kolommen
    y += 2;
    section(d, "Diensten", y, w);
    y += 12;
    let col_w = (w - 8) / 2;
    for (i, (label, ok)) in s.services.iter().enumerate() {
        let x = 4 + (i as i32 % 2) * col_w;
        let yy = y + (i as i32 / 2) * 11;
        dot(d, x, yy, *ok);
        text(d, label, x + 10, yy, &FONT_6X10, if *ok { TEXT } else { RED });
    }
    y += ((s.services.len() as i32 + 1) / 2) * 11 + 2;

    // Bereikbaarheid: twee kolommen, plus decoder/DNS/HA-bridge
    section(d, "Bereikbaar", y, w);
    y += 12;
    let mut items: Vec<(String, bool)> = s.checks.clone();
    items.push(("DNS".into(), s.dns_ok));
    items.push(("HA-bridge MQTT".into(), s.ha_bridge));
    items.push(("decoder USB".into(), serial_ok));
    for (i, (label, ok)) in items.iter().enumerate() {
        let x = 4 + (i as i32 % 2) * col_w;
        let yy = y + (i as i32 / 2) * 11;
        if yy + 10 > h - 13 {
            break;
        }
        dot(d, x, yy, *ok);
        text(d, label, x + 10, yy, &FONT_6X10, if *ok { TEXT } else { RED });
    }

    // Voetregel
    let fy = h - 12;
    fill(d, 0, fy, w as u32, 12, HEADER_BG);
    let temp = s.temp_c.map(|t| format!("  {t:.0}°C")).unwrap_or_default();
    text(d, &format!("up {}  load {}{temp}", s.uptime, s.load), 4, fy + 1, &FONT_6X10, TEXT);
    let bad = s.services.iter().chain(&s.checks).filter(|(_, ok)| !ok).count()
        + usize::from(!s.dns_ok)
        + usize::from(!s.ha_bridge)
        + usize::from(!serial_ok);
    let (msg, c) = if bad == 0 { ("alles OK".to_string(), GREEN) } else { (format!("{bad} probleem"), RED) };
    text_right(d, &format!("{msg}  tik=terug"), w - 4, fy + 1, &FONT_6X10, c);
}

fn fmt_runtime(s: f64) -> String {
    let m = (s / 60.0).round() as i64;
    if m < 60 {
        format!("{m} min")
    } else {
        format!("{}u{:02}", m / 60, m % 60)
    }
}

/// UPS-regel: groen bij netstroom, rood bij accubedrijf, grijs zonder (actuele) gegevens.
fn render_ups<D: DrawTarget<Color = Rgb565>>(d: &mut D, u: &UpsInfo, now: DateTime<Local>, y: i32, w: i32) {
    let stale = (now - u.received).num_seconds() > UPS_STALE_S;
    let charge = u.charge.map(|c| format!("{c:.0}%")).unwrap_or_default();
    let runtime = u.runtime_s.map(fmt_runtime).unwrap_or_default();
    let power = u.power_w.map(|p| format!("{p:.0} W")).unwrap_or_default();

    let (bg, fg, dot, left, right) = if stale || u.state == "comm_lost" {
        (HEADER_BG, DIM, DIM, "UPS geen gegevens".to_string(), String::new())
    } else if u.state == "low_battery" {
        (RED, TEXT, TEXT, "UPS ACCU BIJNA LEEG".into(), format!("{charge}  nog {runtime}"))
    } else if u.state == "on_battery" {
        (RED, TEXT, TEXT, "UPS OP ACCU".into(), format!("{charge}  nog {runtime}  {power}"))
    } else {
        let volt = u.input_voltage.map(|v| format!("  {v:.0} V")).unwrap_or_default();
        (HEADER_BG, TEXT, GREEN, "UPS netstroom".into(), format!("accu {charge}  {runtime}  {power}{volt}"))
    };

    fill(d, 0, y, w as u32, 12, bg);
    let _ = Line::new(Point::new(0, y), Point::new(w, y))
        .into_styled(PrimitiveStyle::with_stroke(BG, 1))
        .draw(d);
    let _ = Circle::new(Point::new(4, y + 3), 7)
        .into_styled(PrimitiveStyle::with_fill(dot))
        .draw(d);
    text(d, &left, 14, y + 1, &FONT_6X10, fg);
    // Vervangmelding gaat boven de meetwaarden, zolang er netstroom is
    if u.replace_battery && !stale && u.state == "online" {
        text_right(d, "ACCU VERVANGEN", w - 4, y + 1, &FONT_6X10, ORANGE);
    } else {
        text_right(d, &right, w - 4, y + 1, &FONT_6X10, fg);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wrapping() {
        assert_eq!(wrap("aa bb cc", 5), vec!["aa bb", "cc"]);
        assert_eq!(wrap("abcdefgh", 3), vec!["abc", "def", "gh"]);
        assert!(wrap("", 5).is_empty());
    }
}

/// Rendert een voorbeeldscherm naar `target/preview.png` (`cargo test preview`).
#[cfg(test)]
mod preview {
    use super::*;
    use crate::decoder::{parse_line, Line as L};
    use embedded_graphics::pixelcolor::raw::RawU16;

    struct Buf(Vec<u16>);
    impl OriginDimensions for Buf {
        fn size(&self) -> Size {
            Size::new(320, 240)
        }
    }
    impl DrawTarget for Buf {
        type Color = Rgb565;
        type Error = core::convert::Infallible;
        fn draw_iter<I: IntoIterator<Item = Pixel<Rgb565>>>(&mut self, it: I) -> Result<(), Self::Error> {
            for Pixel(p, c) in it {
                if (0..320).contains(&p.x) && (0..240).contains(&p.y) {
                    self.0[(p.y * 320 + p.x) as usize] = RawU16::from(c).into_inner();
                }
            }
            Ok(())
        }
    }

    #[test]
    fn preview() {
        let mut st = State::new("core");
        st.serial_ok = true;
        st.peers = 2;
        st.last_rssi = Some(-104.0);
        for l in include_str!("../docs/sample_uart.log").lines() {
            match parse_line(l) {
                L::Page(p) => {
                    let (d, prio) = crate::decoder::classify(&p.msg);
                    st.push(Message { node: "core".into(), received_at: p.ts.clone().unwrap(), discipline: d.into(), prio, page: p });
                }
                L::Alive(a) => st.alive = Some(a),
                _ => {}
            }
        }
        let now = DateTime::parse_from_rfc3339("2026-10-28T09:50:20Z").unwrap().with_timezone(&Local);
        st.ups = Some(UpsInfo {
            state: "online".into(),
            charge: Some(100.0),
            runtime_s: Some(4347.0),
            power_w: Some(31.0),
            input_voltage: Some(228.0),
            replace_battery: false,
            received: now,
        });
        write_png(&st, now, "preview.png");
        let u = st.ups.as_mut().unwrap();
        u.state = "on_battery".into();
        u.charge = Some(87.0);
        u.runtime_s = Some(2520.0);
        write_png(&st, now, "preview_on_battery.png");

        // Statuspagina
        use crate::sysstatus::{checks, Iface, SysStatus, ZtNetwork, SERVICES};
        let iface = |n: &str, l: &str, a: &str| Iface { name: n.into(), label: l.into(), addr: a.into() };
        let s = SysStatus {
            hostname: "Core".into(),
            uptime: "1d 2u05".into(),
            load: "0.21".into(),
            temp_c: Some(47.0),
            ifaces: vec![
                iface("eth1", "eth1", "192.0.2.10"),
                iface("ztvoorbeeld1", "ZeroTier", "198.51.100.10"),
                iface("ztvoorbeeld2", "vrienden", "203.0.113.10"),
            ],
            zt_online: Some(true),
            zt_networks: vec![
                ZtNetwork { name: "ZeroTier".into(), status: "OK".into(), addr: "198.51.100.10".into() },
                ZtNetwork { name: "vrienden".into(), status: "OK".into(), addr: "203.0.113.10".into() },
            ],
            services: SERVICES.iter().map(|(_, l)| (l.to_string(), *l != "p2000-web")).collect(),
            checks: checks().into_iter().map(|(l, _)| (l, true)).collect(),
            dns_ok: true,
            ha_bridge: true,
            collected: now,
        };
        let mut b = Buf(vec![0; 320 * 240]);
        render_status(&mut b, Some(&s), true, now);
        save_png(&b, "preview_status.png");
    }

    fn save_png(b: &Buf, name: &str) {
        let rgb: Vec<u8> = b.0.iter().flat_map(|&v| {
            let (r, g, bl) = ((v >> 11) & 31, (v >> 5) & 63, v & 31);
            [(r * 255 / 31) as u8, (g * 255 / 63) as u8, (bl * 255 / 31) as u8]
        }).collect();
        std::fs::create_dir_all(concat!(env!("CARGO_MANIFEST_DIR"), "/target")).unwrap();
        let f = std::fs::File::create(format!("{}/target/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap();
        let mut e = png::Encoder::new(f, 320, 240);
        e.set_color(png::ColorType::Rgb);
        e.write_header().unwrap().write_image_data(&rgb).unwrap();
    }

    fn write_png(st: &State, now: DateTime<Local>, name: &str) {
        let mut b = Buf(vec![0; 320 * 240]);
        render(&mut b, st, now);
        let rgb: Vec<u8> = b.0.iter().flat_map(|&v| {
            let (r, g, bl) = ((v >> 11) & 31, (v >> 5) & 63, v & 31);
            [(r * 255 / 31) as u8, (g * 255 / 63) as u8, (bl * 255 / 31) as u8]
        }).collect();
        std::fs::create_dir_all(concat!(env!("CARGO_MANIFEST_DIR"), "/target")).unwrap();
        let f = std::fs::File::create(format!("{}/target/{name}", env!("CARGO_MANIFEST_DIR"))).unwrap();
        let mut e = png::Encoder::new(f, 320, 240);
        e.set_color(png::ColorType::Rgb);
        e.write_header().unwrap().write_image_data(&rgb).unwrap();
    }
}
