//! Systeemstatus voor de statuspagina op het LCD: IP-adressen (LAN, ZeroTier), diensten en bereikbaarheid.
//!
//! Wordt alleen verzameld zolang de statuspagina zichtbaar is (zie [`collector_thread`]); alle
//! controles hebben korte time-outs zodat een hangende dienst de pagina niet ophoudt.

use std::net::{SocketAddr, TcpStream};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use chrono::{DateTime, Local};
use tokio::sync::mpsc;

use crate::DisplayEvent;

/// Diensten die op de statuspagina staan: (systemd-unit, label).
pub const SERVICES: &[(&str, &str)] = &[
    ("zenohd", "zenohd"),
    ("p2000coremp135", "p2000"),
    ("p2000-web", "p2000-web"),
    ("nut-server", "NUT upsd"),
    ("nut-driver@apc", "NUT driver"),
    ("zerotier-one", "ZeroTier"),
    ("bluetooth", "Bluetooth"),
    ("p2000-friends-firewall", "firewall"),
];

/// Vaste bereikbaarheidscontroles: (label, adres). TCP-verbinding binnen 1 s = OK.
pub const CHECKS: &[(&str, &str)] = &[
    ("Zenoh 7447", "127.0.0.1:7447"),
    ("MQTT 1883", "127.0.0.1:1883"),
    ("upsd 3493", "127.0.0.1:3493"),
    ("web 8080", "127.0.0.1:8080"),
    ("internet", "1.1.1.1:443"),
];

/// Extra controles uit `P2000_STATUS_CHECKS` als `label=ip:poort`, komma-gescheiden
/// (bijv. `Home Assistant=192.0.2.30:80,router=192.0.2.1:53`). Ze komen vóór "internet".
pub fn checks() -> Vec<(String, String)> {
    let extra = std::env::var("P2000_STATUS_CHECKS").unwrap_or_default();
    let mut v: Vec<(String, String)> = CHECKS[..CHECKS.len() - 1].iter().map(|(l, a)| (l.to_string(), a.to_string())).collect();
    v.extend(extra.split(',').filter_map(|s| {
        let (l, a) = s.split_once('=')?;
        Some((l.trim().to_string(), a.trim().to_string()))
    }));
    let (l, a) = CHECKS[CHECKS.len() - 1];
    v.push((l.to_string(), a.to_string()));
    v
}

#[derive(Debug, Clone, Default)]
pub struct Iface {
    pub name: String,
    pub label: String,
    pub addr: String,
}

#[derive(Debug, Clone)]
pub struct ZtNetwork {
    pub name: String,
    pub status: String,
    pub addr: String,
}

#[derive(Debug, Clone)]
pub struct SysStatus {
    pub hostname: String,
    pub uptime: String,
    pub load: String,
    pub temp_c: Option<f64>,
    pub ifaces: Vec<Iface>,
    /// `None` = zerotier-cli niet beschikbaar.
    pub zt_online: Option<bool>,
    pub zt_networks: Vec<ZtNetwork>,
    pub services: Vec<(String, bool)>,
    pub checks: Vec<(String, bool)>,
    pub dns_ok: bool,
    /// Mosquitto-bridge van Home Assistant heeft een verbinding met onze MQTT-poort.
    pub ha_bridge: bool,
    pub collected: DateTime<Local>,
}

fn run(cmd: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(cmd).args(args).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

fn tcp_ok(addr: &str) -> bool {
    let Ok(a) = addr.parse::<SocketAddr>() else { return false };
    TcpStream::connect_timeout(&a, Duration::from_secs(1)).is_ok()
}

fn uptime() -> String {
    let s: f64 = std::fs::read_to_string("/proc/uptime")
        .ok()
        .and_then(|t| t.split_whitespace().next()?.parse().ok())
        .unwrap_or(0.0);
    let m = (s / 60.0) as u64;
    let (d, h, m) = (m / 1440, (m / 60) % 24, m % 60);
    if d > 0 {
        format!("{d}d {h}u{m:02}")
    } else {
        format!("{h}u{m:02}")
    }
}

/// IPv4-adressen per interface via `ip -4 -o addr`.
fn ifaces() -> Vec<Iface> {
    let Some(out) = run("ip", &["-4", "-o", "addr", "show"]) else { return Vec::new() };
    out.lines()
        .filter_map(|l| {
            let mut it = l.split_whitespace();
            let name = it.nth(1)?.to_string();
            let addr = it.skip_while(|w| *w != "inet").nth(1)?.split('/').next()?.to_string();
            (name != "lo").then(|| Iface { label: name.clone(), name, addr })
        })
        .collect()
}

/// ZeroTier-status via `zerotier-cli -j`; koppelt netwerknamen aan de zt-interfaces.
fn zerotier(ifaces: &mut [Iface]) -> (Option<bool>, Vec<ZtNetwork>) {
    let online = run("zerotier-cli", &["-j", "info"])
        .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
        .map(|v| v["online"].as_bool().unwrap_or(false));
    let nets: Vec<ZtNetwork> = run("zerotier-cli", &["-j", "listnetworks"])
        .and_then(|s| serde_json::from_str::<Vec<serde_json::Value>>(&s).ok())
        .unwrap_or_default()
        .into_iter()
        .map(|n| {
            let dev = n["portDeviceName"].as_str().unwrap_or("").to_string();
            let name = n["name"].as_str().filter(|s| !s.is_empty()).unwrap_or("zerotier").to_string();
            let addr = n["assignedAddresses"]
                .as_array()
                .and_then(|a| a.iter().filter_map(|x| x.as_str()).find(|x| !x.contains(':')))
                .map(|x| x.split('/').next().unwrap_or(x).to_string())
                .unwrap_or_default();
            if let Some(i) = ifaces.iter_mut().find(|i| i.name == dev) {
                i.label = name.clone();
            }
            ZtNetwork { name, status: n["status"].as_str().unwrap_or("?").to_string(), addr }
        })
        .collect();
    (online, nets)
}

/// Is er een gevestigde TCP-verbinding van Home Assistant (`P2000_HA_ADDR`, IPv4) naar poort 1883?
/// Zonder `P2000_HA_ADDR` telt elke verbinding van buiten (niet 127.x).
fn ha_bridge_connected() -> bool {
    // /proc/net/tcp: local_address rem_address st, hex little-endian IPv4, st 01 = ESTABLISHED
    let ha = std::env::var("P2000_HA_ADDR").ok().and_then(|s| s.trim().parse::<std::net::Ipv4Addr>().ok());
    let ha_hex = ha.map(|ip| ip.octets().iter().rev().map(|b| format!("{b:02X}")).collect::<String>());
    const PORT_1883: &str = "075B";
    let van_ha = |rem: &str| match &ha_hex {
        Some(h) => rem.starts_with(h.as_str()),
        None => !rem.get(6..8).is_some_and(|b| b == "7F"),
    };
    std::fs::read_to_string("/proc/net/tcp")
        .unwrap_or_default()
        .lines()
        .skip(1)
        .any(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            f.len() > 3 && f[1].ends_with(&format!(":{PORT_1883}")) && van_ha(f[2]) && f[3] == "01"
        })
}

pub fn collect() -> SysStatus {
    let hostname = std::fs::read_to_string("/etc/hostname").unwrap_or_default().trim().to_string();
    let load = std::fs::read_to_string("/proc/loadavg")
        .ok()
        .and_then(|s| s.split_whitespace().next().map(str::to_string))
        .unwrap_or_default();
    let temp_c = std::fs::read_to_string("/sys/class/thermal/thermal_zone0/temp")
        .ok()
        .and_then(|s| s.trim().parse::<f64>().ok())
        .map(|t| t / 1000.0);
    let mut ifs = ifaces();
    let (zt_online, zt_networks) = zerotier(&mut ifs);
    let services = SERVICES
        .iter()
        .map(|(unit, label)| {
            let active = run("systemctl", &["is-active", unit]).map(|s| s.trim() == "active").unwrap_or(false);
            (label.to_string(), active)
        })
        .collect();
    let checks = checks().into_iter().map(|(label, addr)| (label, tcp_ok(&addr))).collect();
    // Via getent (systeem-resolver, zoals de andere diensten); de musl-resolver van dit statische
    // binary geeft met deze resolv.conf (NextDNS) foutieve negatieven.
    let dns_ok = run("timeout", &["3", "getent", "ahostsv4", "github.com"]).is_some_and(|s| !s.trim().is_empty());
    SysStatus {
        hostname,
        uptime: uptime(),
        load,
        temp_c,
        ifaces: ifs,
        zt_online,
        zt_networks,
        services,
        checks,
        dns_ok,
        ha_bridge: ha_bridge_connected(),
        collected: Local::now(),
    }
}

/// Verzamelt elke 5 s de status zolang `visible` waar is, en stuurt die naar de display-thread.
pub fn collector_thread(visible: Arc<AtomicBool>, tx: mpsc::Sender<DisplayEvent>) {
    loop {
        if visible.load(Ordering::Relaxed) {
            let st = collect();
            if tx.blocking_send(DisplayEvent::SysStatus(Box::new(st))).is_err() {
                return;
            }
            for _ in 0..25 {
                if !visible.load(Ordering::Relaxed) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(200));
            }
        } else {
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}
