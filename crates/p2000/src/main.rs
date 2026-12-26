use p2000_lokaal as opslag;
mod ontvangst;
mod web;

#[path = "../../../src/decoder.rs"] mod decoder;
#[path = "../../../src/display.rs"] mod display;
#[path = "../../../src/fb.rs"] mod fb;
#[path = "../../../src/sysstatus.rs"] mod sysstatus;
#[path = "../../../src/touch.rs"] mod touch;
mod scherm;
use scherm::DisplayEvent;
use anyhow::{ensure, Result};
use p2000_model::{Message, api::{LiveEvent, NodeStatus}};
use std::{sync::{Arc, Mutex}, time::Duration, collections::BTreeMap};
use tokio::sync::{broadcast, mpsc};

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    luister: std::net::SocketAddr,
    database: String,
    bewaardagen: u32,
    #[serde(default)] rtl: bool,
    #[serde(default)] ppm: i32,
    gain_db: Option<f32>,
    serieel: Option<String>,
    lcd: Option<String>,
    ups: Option<String>,
    masten: Option<String>,
    #[serde(default)] mcp: bool,
}

struct State {
    db: Mutex<Box<dyn opslag::Opslag>>,
    archief: std::sync::mpsc::SyncSender<Message>,
    nodes: Mutex<BTreeMap<String,NodeStatus>>,
    live: broadcast::Sender<String>,
    lcd: Option<mpsc::Sender<DisplayEvent>>,
    masten: serde_json::Value,
}

impl State {
    fn stuur(&self, ev: LiveEvent) {
        if let Ok(s) = serde_json::to_string(&ev) { let _ = self.live.send(s); }
    }

    fn status(&self, node: &str, verbonden: bool, bericht: Option<&Message>) {
        let mut nodes = self.nodes.lock().unwrap();
        let s = nodes.entry(node.into()).or_insert_with(|| NodeStatus {
            node: node.into(), serial_connected: false, messages_total: 0, zenoh_peers: 0,
            updated_at: String::new(), vbat: None, rssi: None,
        });
        s.updated_at = chrono::Utc::now().to_rfc3339();
        s.serial_connected = verbonden;
        if let Some(b) = bericht {
            s.messages_total += 1;
            s.rssi = b.page.rssi;
        }
        self.stuur(LiveEvent::Node { status: s.clone() });
        if let Some(tx) = &self.lcd {
            let _ = tx.try_send(DisplayEvent::Serial(nodes.values().any(|n| n.serial_connected)));
        }
    }

    fn binnen(&self, b: Message) {
        if b.page.msg.trim().is_empty() { return; }
        self.status(&b.node, true, Some(&b));
        if let Some(tx) = &self.lcd { let _ = tx.try_send(DisplayEvent::Message(b.clone())); }
        if self.archief.send(b).is_err() { tracing::error!("archief niet bereikbaar"); }
    }
}

#[actix_web::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt::init();
    let pad = std::env::args().nth(1).unwrap_or_else(|| "p2000.toml".into());
    let cfg: Config = toml::from_str(&std::fs::read_to_string(pad)?)?;
    ensure!((1..=3650).contains(&cfg.bewaardagen), "bewaartermijn buiten bereik");
    ensure!((-200..=200).contains(&cfg.ppm), "ppm buiten bereik");
    ensure!(cfg.gain_db.is_none_or(|g| (0.0..=52.5).contains(&g)), "gain buiten bereik");
    ensure!(cfg.lcd.is_some() || cfg.ups.is_none(), "UPS-weergave vereist lcd");
    let db: Box<dyn opslag::Opslag> = Box::new(opslag::Sqlite::open(&cfg.database)?);
    db.opruimen(cfg.bewaardagen)?;
    let masten = match cfg.masten {
        Some(ref p) => serde_json::from_slice(&std::fs::read(p)?)?,
        None => serde_json::json!([]),
    };
    let (archief, berichten) = std::sync::mpsc::sync_channel(256);
    let st = Arc::new(State {
        archief,
        db: Mutex::new(db), nodes: Mutex::default(), live: broadcast::channel(256).0,
        lcd: cfg.lcd.map(|pad| scherm::start(pad, cfg.ups)), masten,
    });
    let server = web::server(st.clone(), cfg.luister, cfg.mcp)?;
    // Houd langere statistiekvragen en SD-kaartschrijfacties buiten de USB-leeslus.
    let schrijver = st.clone();
    std::thread::spawn(move || {
        for b in berichten {
            let resultaat = schrijver.db.lock().unwrap().ingest(b);
            match resultaat {
                Ok(ev) => schrijver.stuur(ev),
                Err(e) => tracing::error!("opslaan mislukt: {e}"),
            }
        }
    });
    if cfg.rtl {
        let s = st.clone();
        std::thread::spawn(move || ontvangst::herhaal(&s, "rtl", || ontvangst::rtl(&s, cfg.ppm, cfg.gain_db)));
    }
    if let Some(pad) = cfg.serieel {
        let s = st.clone();
        std::thread::spawn(move || ontvangst::herhaal(&s, "serie", || ontvangst::serie(&s, &pad)));
    }
    std::thread::spawn(move || loop {
        std::thread::sleep(Duration::from_secs(3600));
        if let Err(e) = st.db.lock().unwrap().opruimen(cfg.bewaardagen) {
            tracing::error!("opruimen mislukt: {e}");
        }
    });
    server.await?;
    Ok(())
}
