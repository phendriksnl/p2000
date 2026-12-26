use crate::{display, fb, sysstatus, touch, Message};
use chrono::Local;
use std::{sync::{Arc, atomic::{AtomicBool, Ordering}}, time::{Duration, Instant}};
use tokio::sync::mpsc;

pub enum DisplayEvent {
    Message(Message),
    Serial(bool),
    Tap,
    SysStatus(Box<sysstatus::SysStatus>),
    Ups(display::UpsInfo),
}

pub fn start(pad: String, ups: Option<String>) -> mpsc::Sender<DisplayEvent> {
    let (tx, mut rx) = mpsc::channel(64);
    let zichtbaar = Arc::new(AtomicBool::new(false));
    let (v,t) = (zichtbaar.clone(),tx.clone());
    std::thread::spawn(move || sysstatus::collector_thread(v,t));
    let t = tx.clone();
    std::thread::spawn(move || touch::touch_thread(t));
    if let Some(spec) = ups {
        let t = tx.clone();
        tokio::spawn(async move {
            loop {
                if let Ok(Ok(u)) = tokio::time::timeout(Duration::from_secs(4), nut(&spec)).await {
                    if t.send(DisplayEvent::Ups(u)).await.is_err() { break; }
                }
                tokio::time::sleep(Duration::from_secs(10)).await;
            }
        });
    }
    std::thread::spawn(move || {
        let mut fb = match fb::Framebuffer::open(pad.as_ref()) {
            Ok(f) => f,
            Err(e) => { tracing::warn!("lcd uitgeschakeld: {e}"); return; }
        };
        let mut st = display::State::new("p2000");
        let mut sys = None;
        let mut tik = Instant::now();
        loop {
            while let Ok(ev) = rx.try_recv() {
                match ev {
                    DisplayEvent::Message(m) => { st.push(m); }
                    DisplayEvent::Serial(ok) => st.serial_ok = ok,
                    DisplayEvent::Ups(u) => st.ups = Some(u),
                    DisplayEvent::Tap => { zichtbaar.fetch_xor(true, Ordering::Relaxed); tik = Instant::now(); }
                    DisplayEvent::SysStatus(s) => sys = Some(s),
                }
            }
            if tik.elapsed().as_secs() >= 120 { zichtbaar.store(false,Ordering::Relaxed); }
            if zichtbaar.load(Ordering::Relaxed) {
                display::render_status(&mut fb, sys.as_deref(), st.serial_ok, Local::now());
            } else {
                display::render(&mut fb,&st,Local::now());
            }
            if let Err(e) = fb.flush() { tracing::warn!("scherm: {e}"); break; }
            std::thread::sleep(Duration::from_millis(500));
        }
    });
    tx
}

async fn nut(spec: &str) -> anyhow::Result<display::UpsInfo> {
    use tokio::io::{AsyncBufReadExt,AsyncWriteExt,BufReader};
    let (naam,adres) = spec.split_once('@').unwrap_or((spec,"127.0.0.1:3493"));
    anyhow::ensure!(!naam.contains(char::is_whitespace), "ongeldige UPS-naam");
    let mut s = tokio::net::TcpStream::connect(adres).await?;
    s.write_all(format!("LIST VAR {naam}\nLOGOUT\n").as_bytes()).await?;
    let mut regels = BufReader::new(s).lines();
    let mut vars = std::collections::BTreeMap::new();
    while let Some(l) = regels.next_line().await? {
        if l.starts_with("END LIST VAR") { break; }
        if let Some((k,v)) = l.strip_prefix(&format!("VAR {naam} ")).and_then(|r| r.split_once(' ')) {
            vars.insert(k.to_owned(), v.trim_matches('"').to_owned());
        }
    }
    let get = |k: &str| vars.get(k).and_then(|s| s.parse().ok());
    let flags = vars.get("ups.status").ok_or_else(|| anyhow::anyhow!("UPS-status ontbreekt"))?;
    let heeft = |f| flags.split_whitespace().any(|s| s == f);
    Ok(display::UpsInfo {
        state: if heeft("LB") { "low_battery" } else if heeft("OB") { "on_battery" }
            else if heeft("OL") { "online" } else { "comm_lost" }.into(),
        charge: get("battery.charge"), runtime_s: get("battery.runtime"), power_w: get("ups.realpower"),
        input_voltage: get("input.voltage"), replace_battery: heeft("RB"), received: Local::now(),
    })
}
