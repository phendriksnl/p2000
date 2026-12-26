//! p2000coremp135 — leest de P2000 T-Echo decoder (USB-CDC/UART, JSON + `#`-debug),
//! publiceert alles via Zenoh (peer-to-peer) en toont de berichten op het LCD.
//!
//! Zenoh key expressions (prefix standaard `p2000`, `<node>` standaard de hostname):
//!   <prefix>/<node>/msg                 verrijkt bericht (JSON)
//!   <prefix>/<node>/capcode/<capcode>   zelfde bericht, per capcode
//!   <prefix>/<node>/raw                 JSON-regel exact zoals van de decoder
//!   <prefix>/<node>/debug               `#`-regels (tekst, zonder `#`)
//!   <prefix>/<node>/status              status van decoder + service (JSON)
//!   <prefix>/<node>/history             queryable: laatste N berichten (JSON-array)
//!   <prefix>/<node>                     liveliness-token zolang de service draait
//!   homeassistant/<component>/p2000_<node>/<object>/config   HA MQTT-discovery
//!   ups/<node>/status, ups/<node>/event  UPS via NUT (optioneel, zie src/ups.rs)

mod decoder;
mod display;
mod fb;
mod homeassistant;
mod sysstatus;
mod touch;
mod ups;

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, ErrorKind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{anyhow, Result};
use chrono::Local;
use clap::Parser;
use serde::Serialize;
use tokio::sync::mpsc;
use tracing::{debug, info, warn};
use zenoh::bytes::Encoding;

use decoder::{Alive, Line, Sync};

#[derive(Parser, Debug, Clone)]
#[command(version, about)]
struct Args {
    /// Seriële poort van de decoder. Standaard: /dev/p2000 (udev-symlink), anders
    /// /dev/serial/by-id/*T-Echo*, anders /dev/ttyACM0.
    #[arg(long, env = "P2000_SERIAL")]
    serial: Option<PathBuf>,

    #[arg(long, env = "P2000_BAUD", default_value_t = 115200)]
    baud: u32,

    /// Naam van deze node in de key expressions (standaard: hostname).
    #[arg(long, env = "P2000_NODE")]
    node: Option<String>,

    #[arg(long, env = "P2000_PREFIX", default_value = "p2000")]
    prefix: String,

    /// Zenoh-modus: `peer` (mesh, ook zonder router) of `client` (alleen via de router uit
    /// --connect; nodig als de router een ACL afdwingt, anders verbinden peers buiten de router om).
    #[arg(long, env = "P2000_ZENOH_MODE", default_value = "peer", value_parser = ["peer", "client"])]
    zenoh_mode: String,

    /// Optioneel Zenoh-configbestand (json5). Zonder: peer-modus met multicast-scouting.
    #[arg(long, env = "P2000_ZENOH_CONFIG")]
    zenoh_config: Option<PathBuf>,

    /// Extra listen-endpoints, bijv. tcp/0.0.0.0:7447 (komma-gescheiden).
    #[arg(long, env = "P2000_LISTEN", value_delimiter = ',')]
    listen: Vec<String>,

    /// Peers om actief mee te verbinden, bijv. tcp/192.0.2.10:7447 (komma-gescheiden).
    /// Nodig over ZeroTier, waar multicast-scouting meestal niet werkt.
    #[arg(long, env = "P2000_CONNECT", value_delimiter = ',')]
    connect: Vec<String>,

    /// Framebuffer voor het LCD, of `none` om de display uit te zetten.
    #[arg(long, env = "P2000_FB", default_value = "/dev/fb1")]
    fb: String,

    /// Toon ook berichten van andere nodes (via Zenoh) op het display.
    #[arg(long, env = "P2000_SHOW_REMOTE", default_value_t = true, action = clap::ArgAction::Set)]
    show_remote: bool,

    /// Aantal berichten dat via de history-queryable beschikbaar is.
    #[arg(long, env = "P2000_HISTORY", default_value_t = 100)]
    history: usize,

    /// Home Assistant MQTT-discovery publiceren (via de MQTT-plugin van zenohd).
    #[arg(long, env = "P2000_HA_DISCOVERY", default_value_t = true, action = clap::ArgAction::Set)]
    ha_discovery: bool,

    /// Discovery-prefix van Home Assistant.
    #[arg(long, env = "P2000_HA_PREFIX", default_value = "homeassistant")]
    ha_prefix: String,

    /// UPS via NUT uitlezen en publiceren, als `naam@host:poort` (bijv. apc@127.0.0.1:3493).
    #[arg(long, env = "P2000_UPS")]
    ups: Option<ups::Spec>,

    /// Prefix voor de UPS-keys: <ups-prefix>/<node>/{status,event}.
    #[arg(long, env = "P2000_UPS_PREFIX", default_value = "ups")]
    ups_prefix: String,
}

pub use p2000_model::Message;

#[derive(Debug, Clone, Serialize)]
struct Status {
    node: String,
    service_version: &'static str,
    serial_port: Option<String>,
    serial_connected: bool,
    decoder: Option<Alive>,
    last_sync: Option<Sync>,
    messages_total: u64,
    display_dropped: u64,
    zenoh_peers: usize,
    updated_at: String,
}

enum SerialEvent {
    Connected(String),
    Disconnected,
    Line(String),
    /// Geen serieel event: timer voor de periodieke statuspublicatie.
    StatusTick,
}

pub enum DisplayEvent {
    Message(Message),
    Alive(Alive),
    Rssi(f32),
    Serial(bool),
    Peers(usize),
    Ups(display::UpsInfo),
    /// Tik op het touchscreen: wisselt tussen P2000- en statuspagina.
    Tap,
    SysStatus(Box<sysstatus::SysStatus>),
}

/// Na zoveel tijd zonder tik springt de statuspagina terug naar de P2000-weergave.
const STATUS_PAGE_TIMEOUT: Duration = Duration::from_secs(120);

fn hostname_node() -> String {
    std::fs::read_to_string("/proc/sys/kernel/hostname")
        .unwrap_or_else(|_| "node".into())
        .trim()
        .to_lowercase()
}

/// Key-expression-veilige naam: geen `/ * $ # ?` en geen spaties.
fn sanitize(s: &str) -> String {
    s.chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' { c } else { '_' })
        .collect()
}

fn find_port(explicit: &Option<PathBuf>) -> Option<PathBuf> {
    if let Some(p) = explicit {
        return Some(p.clone());
    }
    let link = Path::new("/dev/p2000");
    if link.exists() {
        return Some(link.into());
    }
    if let Ok(rd) = std::fs::read_dir("/dev/serial/by-id") {
        for e in rd.flatten() {
            if e.file_name().to_string_lossy().contains("T-Echo") {
                return Some(e.path());
            }
        }
    }
    let acm = Path::new("/dev/ttyACM0");
    acm.exists().then(|| acm.into())
}

/// Blokkerende lees-lus in een eigen thread; herverbindt automatisch.
fn serial_thread(args: Args, tx: mpsc::Sender<SerialEvent>) {
    loop {
        let Some(path) = find_port(&args.serial) else {
            debug!("geen decoder gevonden, opnieuw over 2s");
            std::thread::sleep(Duration::from_secs(2));
            continue;
        };
        let path_s = path.display().to_string();
        let port = serialport::new(&path_s, args.baud)
            .timeout(Duration::from_secs(1))
            .open();
        let mut port = match port {
            Ok(p) => p,
            Err(e) => {
                warn!("openen {path_s}: {e}");
                std::thread::sleep(Duration::from_secs(2));
                continue;
            }
        };
        // TinyUSB-CDC stuurt soms pas data als DTR hoog is.
        let _ = port.write_data_terminal_ready(true);
        info!("decoder verbonden op {path_s}");
        if tx.blocking_send(SerialEvent::Connected(path_s.clone())).is_err() {
            return;
        }

        let mut reader = BufReader::new(port);
        let mut buf = Vec::with_capacity(512);
        loop {
            match reader.read_until(b'\n', &mut buf) {
                Ok(0) => {
                    warn!("{path_s}: EOF");
                    break;
                }
                Ok(_) if buf.ends_with(b"\n") => {
                    let line = String::from_utf8_lossy(&buf).trim().to_string();
                    buf.clear();
                    if !line.is_empty() && tx.blocking_send(SerialEvent::Line(line)).is_err() {
                        return;
                    }
                }
                // Gedeeltelijke regel: blijft in `buf` staan tot de rest binnenkomt.
                Ok(_) => {}
                Err(e) if e.kind() == ErrorKind::TimedOut || e.kind() == ErrorKind::Interrupted => {}
                Err(e) => {
                    warn!("{path_s}: leesfout: {e}");
                    break;
                }
            }
        }
        if tx.blocking_send(SerialEvent::Disconnected).is_err() {
            return;
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

/// Lichte zender naar de display-thread; telt weggevallen events als het kanaal vol is.
#[derive(Clone)]
pub struct DisplayTx {
    tx: std::sync::mpsc::SyncSender<DisplayEvent>,
    dropped: Arc<std::sync::atomic::AtomicU64>,
}

impl DisplayTx {
    pub fn try_send(&self, ev: DisplayEvent) {
        if let Err(std::sync::mpsc::TrySendError::Full(_)) = self.tx.try_send(ev) {
            self.dropped.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
    }

    pub fn send_blocking(&self, ev: DisplayEvent) -> bool {
        self.tx.send(ev).is_ok()
    }

    pub fn dropped(&self) -> u64 {
        self.dropped.load(std::sync::atomic::Ordering::Relaxed)
    }
}

fn display_thread(
    dev: PathBuf,
    node: String,
    rx: std::sync::mpsc::Receiver<DisplayEvent>,
    status_visible: Arc<std::sync::atomic::AtomicBool>,
) {
    use std::sync::atomic::Ordering;
    let mut fb = match fb::Framebuffer::open(&dev) {
        Ok(fb) => fb,
        Err(e) => {
            warn!("display uitgeschakeld: {e:#}");
            // Kanaal leeg blijven trekken zodat zenders niet blokkeren.
            while rx.recv().is_ok() {}
            return;
        }
    };
    let mut st = display::State::new(&node);
    let mut sys: Option<Box<sysstatus::SysStatus>> = None;
    let mut status_since: Option<std::time::Instant> = None;
    let mut last_draw = std::time::Instant::now() - Duration::from_secs(10);
    loop {
        if status_since.is_some_and(|t| t.elapsed() >= STATUS_PAGE_TIMEOUT) {
            status_since = None;
            status_visible.store(false, Ordering::Relaxed);
            last_draw = std::time::Instant::now() - Duration::from_secs(10);
        }
        let mut handle = |ev: DisplayEvent| {
            match ev {
                DisplayEvent::Message(m) => {
                    st.push(m);
                }
                DisplayEvent::Alive(a) => st.alive = Some(a),
                DisplayEvent::Rssi(r) => st.last_rssi = Some(r),
                DisplayEvent::Serial(ok) => st.serial_ok = ok,
                DisplayEvent::Peers(n) => st.peers = n,
                DisplayEvent::Ups(u) => st.ups = Some(u),
                DisplayEvent::Tap => {
                    if status_since.take().is_none() {
                        status_since = Some(std::time::Instant::now());
                        sys = None;
                    }
                    status_visible.store(status_since.is_some(), Ordering::Relaxed);
                    info!("touch: {}", if status_since.is_some() { "statuspagina" } else { "P2000-pagina" });
                }
                DisplayEvent::SysStatus(s) => sys = Some(s),
            }
        };
        // Slaap tot het volgende event of de klok-deadline (geen 20x/s pollen).
        let wait = Duration::from_millis(900).saturating_sub(last_draw.elapsed());
        let mut dirty = false;
        match rx.recv_timeout(wait) {
            Ok(ev) => {
                dirty = true;
                handle(ev);
                // Eventuele vervolgevents in dezelfde slag meepakken.
                while let Ok(ev) = rx.try_recv() {
                    handle(ev);
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
        }
        if dirty || last_draw.elapsed() >= Duration::from_millis(900) {
            if status_since.is_some() {
                display::render_status(&mut fb, sys.as_deref(), st.serial_ok, Local::now());
            } else {
                display::render(&mut fb, &st, Local::now());
            }
            if let Err(e) = fb.flush() {
                warn!("framebuffer schrijven: {e}");
            }
            last_draw = std::time::Instant::now();
        }
    }
}

async fn put_json<T: Serialize>(s: &zenoh::Session, key: &str, v: &T) {
    match serde_json::to_vec(v) {
        Ok(b) => {
            if let Err(e) = s.put(key, b).encoding(Encoding::APPLICATION_JSON).await {
                warn!("zenoh put {key}: {e}");
            }
        }
        Err(e) => warn!("serialize {key}: {e}"),
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "info,zenoh=warn,zenoh_transport=warn".into()),
        )
        .init();

    let args = Args::parse();
    let node = sanitize(&args.node.clone().unwrap_or_else(hostname_node));
    let prefix = args.prefix.trim_end_matches('/').to_string();
    let base = format!("{prefix}/{node}");
    info!("node `{node}`, keys onder `{base}/**`");

    // --- Zenoh (peer-to-peer) ---
    let mut zcfg = match &args.zenoh_config {
        Some(p) => zenoh::Config::from_file(p).map_err(|e| anyhow!("zenoh config: {e}"))?,
        None => zenoh::Config::default(),
    };
    if args.zenoh_config.is_none() {
        zcfg.insert_json5("mode", &format!("{:?}", args.zenoh_mode)).map_err(|e| anyhow!("{e}"))?;
    }
    if args.zenoh_mode == "client" && args.listen.is_empty() {
        // Client hoeft niet bereikbaar te zijn; zenoh opent anders een willekeurige poort
        zcfg.insert_json5("listen/endpoints", "[]").map_err(|e| anyhow!("{e}"))?;
    }
    if !args.listen.is_empty() {
        zcfg.insert_json5("listen/endpoints", &serde_json::to_string(&args.listen)?)
            .map_err(|e| anyhow!("{e}"))?;
    }
    if !args.connect.is_empty() {
        zcfg.insert_json5("connect/endpoints", &serde_json::to_string(&args.connect)?)
            .map_err(|e| anyhow!("{e}"))?;
    }
    let session = zenoh::open(zcfg).await.map_err(|e| anyhow!("zenoh open: {e}"))?;
    info!("zenoh sessie {}", session.zid());
    let _token = session
        .liveliness()
        .declare_token(&base)
        .await
        .map_err(|e| anyhow!("liveliness: {e}"))?;

    let history: Arc<Mutex<VecDeque<Message>>> = Arc::new(Mutex::new(VecDeque::new()));

    // --- Display ---
    let (raw_dtx, drx) = std::sync::mpsc::sync_channel::<DisplayEvent>(256);
    let dtx = DisplayTx { tx: raw_dtx, dropped: Arc::new(std::sync::atomic::AtomicU64::new(0)) };
    if args.fb != "none" {
        let dev = PathBuf::from(&args.fb);
        let n = node.clone();
        let visible = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let v = visible.clone();
        std::thread::Builder::new()
            .name("display".into())
            .spawn(move || display_thread(dev, n, drx, v))?;
        // Touchscreen (tik = statuspagina) en de verzamelaar voor die pagina
        let t = dtx.clone();
        std::thread::Builder::new().name("touch".into()).spawn(move || touch::touch_thread(t))?;
        let t = dtx.clone();
        std::thread::Builder::new()
            .name("sysstatus".into())
            .spawn(move || sysstatus::collector_thread(visible, t))?;
    } else {
        drop(drx);
    }

    // --- History-queryable ---
    {
        let q = session
            .declare_queryable(format!("{base}/history"))
            .await
            .map_err(|e| anyhow!("queryable: {e}"))?;
        let history = history.clone();
        let key = format!("{base}/history");
        tokio::spawn(async move {
            while let Ok(query) = q.recv_async().await {
                let body = {
                    let h = history.lock().unwrap();
                    serde_json::to_vec(&*h).unwrap_or_default()
                };
                if let Err(e) = query
                    .reply(&key, body)
                    .encoding(Encoding::APPLICATION_JSON)
                    .await
                {
                    warn!("history reply: {e}");
                }
            }
        });
    }

    // --- Berichten van andere nodes op het display ---
    if args.show_remote {
        let sub = session
            .declare_subscriber(format!("{prefix}/*/msg"))
            .await
            .map_err(|e| anyhow!("subscriber: {e}"))?;
        let dtx = dtx.clone();
        let own = format!("{base}/msg");
        tokio::spawn(async move {
            while let Ok(sample) = sub.recv_async().await {
                if sample.key_expr().as_str() == own {
                    continue;
                }
                match serde_json::from_slice::<Message>(&sample.payload().to_bytes()) {
                    Ok(m) => {
                        dtx.try_send(DisplayEvent::Message(m));
                    }
                    Err(e) => debug!("onleesbaar bericht op {}: {e}", sample.key_expr()),
                }
            }
        });
    }

    // --- Peer-teller ---
    let peers = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    {
        let s = session.clone();
        let dtx = dtx.clone();
        let peers = peers.clone();
        tokio::spawn(async move {
            loop {
                let n = s.info().peers_zid().await.count();
                peers.store(n, std::sync::atomic::Ordering::Relaxed);
                dtx.try_send(DisplayEvent::Peers(n));
                tokio::time::sleep(Duration::from_secs(5)).await;
            }
        });
    }

    // --- Seriële lijn ---
    let (stx, mut srx) = mpsc::channel::<SerialEvent>(256);
    {
        let a = args.clone();
        std::thread::Builder::new()
            .name("serial".into())
            .spawn(move || serial_thread(a, stx))?;
    }

    let mut status = Status {
        node: node.clone(),
        service_version: env!("CARGO_PKG_VERSION"),
        serial_port: None,
        serial_connected: false,
        decoder: None,
        last_sync: None,
        messages_total: 0,
        display_dropped: 0,
        zenoh_peers: 0,
        updated_at: String::new(),
    };

    // --- Home Assistant discovery ---
    let ha_prefix = args.ha_prefix.trim_end_matches('/').to_string();
    let (status_tx, status_rx) = tokio::sync::watch::channel::<Vec<homeassistant::State>>(Vec::new());
    // Zender bewaren zodat de (vaste) configs-watch open blijft
    let (_ha_cfg_tx, ha_cfg_rx) =
        tokio::sync::watch::channel(homeassistant::p2000_configs(&node, &base, &ha_prefix));
    if args.ha_discovery {
        tokio::spawn(homeassistant::run(session.clone(), ha_prefix.clone(), "p2000", ha_cfg_rx, status_rx));
    }

    // --- UPS (NUT) ---
    if let Some(spec) = args.ups.clone() {
        let opt = ups::Options {
            node: node.clone(),
            base: format!("{}/{node}", args.ups_prefix.trim_end_matches('/')),
            ha_prefix: args.ha_discovery.then(|| ha_prefix.clone()),
            display: dtx.clone(),
        };
        tokio::spawn(ups::run(session.clone(), spec, opt));
    }

    // Status ook periodiek, zodat afnemers (HA `expire_after`) merken als de decoder stil valt.
    let mut status_tick = tokio::time::interval(Duration::from_secs(30));
    let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    loop {
        let ev = tokio::select! {
            ev = srx.recv() => match ev { Some(ev) => ev, None => break },
            _ = status_tick.tick() => SerialEvent::StatusTick,
            _ = tokio::signal::ctrl_c() => break,
            _ = sigterm.recv() => break,
        };
        let mut publish_status = false;
        match ev {
            SerialEvent::StatusTick => publish_status = true,
            SerialEvent::Connected(p) => {
                status.serial_port = Some(p);
                status.serial_connected = true;
                publish_status = true;
                dtx.try_send(DisplayEvent::Serial(true));
            }
            SerialEvent::Disconnected => {
                status.serial_connected = false;
                publish_status = true;
                dtx.try_send(DisplayEvent::Serial(false));
            }
            SerialEvent::Line(raw) => match decoder::parse_line(&raw) {
                Line::Page(page) => {
                    let (disc, prio) = decoder::classify(&page.msg);
                    let m = Message {
                        node: node.clone(),
                        received_at: Local::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, false),
                        discipline: disc.into(),
                        prio,
                        page,
                    };
                    info!("[{}] {:?} {:?} {}", m.discipline, m.prio, m.page.capcodes, m.page.msg);
                    status.messages_total += 1;

                    if let Err(e) = session
                        .put(format!("{base}/raw"), raw.into_bytes())
                        .encoding(Encoding::APPLICATION_JSON)
                        .await
                    {
                        warn!("zenoh put raw: {e}");
                    }
                    put_json(&session, &format!("{base}/msg"), &m).await;
                    for c in &m.page.capcodes {
                        put_json(&session, &format!("{base}/capcode/{c:07}"), &m).await;
                    }
                    {
                        let mut h = history.lock().unwrap();
                        h.push_front(m.clone());
                        h.truncate(args.history);
                    }
                    dtx.try_send(DisplayEvent::Message(m));
                }
                Line::Alive(a) => {
                    dtx.try_send(DisplayEvent::Alive(a.clone()));
                    status.decoder = Some(a);
                    publish_status = true;
                    if let Err(e) = session.put(format!("{base}/debug"), raw.trim_start_matches('#').trim()).await {
                        warn!("zenoh put debug: {e}");
                    }
                }
                Line::Sync(s) => {
                    if let Some(r) = s.rssi {
                        dtx.try_send(DisplayEvent::Rssi(r));
                    }
                    status.last_sync = Some(s);
                    if let Err(e) = session.put(format!("{base}/debug"), raw.trim_start_matches('#').trim()).await {
                        warn!("zenoh put debug: {e}");
                    }
                }
                Line::Debug(d) => {
                    if let Err(e) = session.put(format!("{base}/debug"), d).await {
                        warn!("zenoh put debug: {e}");
                    }
                }
                Line::Unknown(u) => {
                    debug!("onbekende regel: {u}");
                    if let Err(e) = session.put(format!("{base}/debug"), u).await {
                        warn!("zenoh put debug: {e}");
                    }
                }
            },
        }
        if publish_status {
            status.display_dropped = dtx.dropped();
            status.zenoh_peers = peers.load(std::sync::atomic::Ordering::Relaxed);
            status.updated_at = Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false);
            put_json(&session, &format!("{base}/status"), &status).await;
            if let Ok(b) = serde_json::to_vec(&status) {
                status_tx.send_replace(vec![(format!("{base}/status"), b)]);
            }
        }
    }

    info!("stoppen");
    status.serial_connected = false;
    status.updated_at = Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false);
    put_json(&session, &format!("{base}/status"), &status).await;
    let _ = session.close().await;
    Ok(())
}
