//! UPS-status via NUT (`upsd`) naar Zenoh/MQTT en Home Assistant.
//!
//! Key expressions (`<prefix>` standaard `ups`):
//!   <prefix>/<node>/status   JSON: afgeleide velden + alle NUT-variabelen; bij wijziging en elke 30 s
//!   <prefix>/<node>/event    JSON bij overgangen: on_battery, online, low_battery, battery_ok,
//!                            replace_battery, overload, overload_cleared, comm_lost, comm_ok

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use anyhow::{bail, Context, Result};
use chrono::Local;
use serde::Serialize;
use serde_json::{json, Map, Value};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::net::TcpStream;
use tokio::sync::{mpsc, watch};
use tracing::{info, warn};
use zenoh::bytes::Encoding;

use crate::display::UpsInfo;
use crate::homeassistant::{self, Config, State};
use crate::DisplayEvent;

const POLL: Duration = Duration::from_secs(5);
const HEARTBEAT: Duration = Duration::from_secs(30);
/// Zoveel mislukte polls achter elkaar voordat `comm_lost` gemeld wordt.
const COMM_LOST_AFTER: u32 = 3;

/// `naam@host:poort`, bijv. `apc@127.0.0.1:3493`.
#[derive(Debug, Clone)]
pub struct Spec {
    pub ups: String,
    pub addr: String,
}

impl std::str::FromStr for Spec {
    type Err = anyhow::Error;
    fn from_str(s: &str) -> Result<Self> {
        let (ups, addr) = s.split_once('@').unwrap_or((s, "127.0.0.1:3493"));
        if ups.is_empty() {
            bail!("UPS-naam ontbreekt in `{s}` (verwacht naam@host:poort)");
        }
        let addr = if addr.contains(':') { addr.to_string() } else { format!("{addr}:3493") };
        Ok(Spec { ups: ups.into(), addr })
    }
}

/// Leest alle variabelen van een UPS via het NUT-netwerkprotocol (`LIST VAR`).
pub async fn list_vars(spec: &Spec) -> Result<BTreeMap<String, String>> {
    let stream = tokio::time::timeout(Duration::from_secs(3), TcpStream::connect(&spec.addr))
        .await
        .context("timeout")?
        .with_context(|| format!("verbinden met upsd {}", spec.addr))?;
    let (r, mut w) = stream.into_split();
    w.write_all(format!("LIST VAR {}\nLOGOUT\n", spec.ups).as_bytes()).await?;
    let mut lines = BufReader::new(r).lines();
    let mut vars = BTreeMap::new();
    let read = async {
        while let Some(line) = lines.next_line().await? {
            if line.starts_with("ERR ") {
                bail!("upsd: {line}");
            }
            if line.starts_with("END LIST VAR") {
                return Ok(());
            }
            if let Some((name, value)) = parse_var(&line) {
                vars.insert(name, value);
            }
        }
        bail!("upsd verbrak de verbinding")
    };
    tokio::time::timeout(Duration::from_secs(3), read).await.context("timeout")??;
    Ok(vars)
}

/// `VAR apc battery.charge "100"` -> ("battery.charge", "100")
fn parse_var(line: &str) -> Option<(String, String)> {
    let rest = line.strip_prefix("VAR ")?;
    let (_ups, rest) = rest.split_once(' ')?;
    let (name, quoted) = rest.split_once(' ')?;
    let inner = quoted.strip_prefix('"')?.strip_suffix('"')?;
    let mut value = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(n) = chars.next() {
                value.push(n);
            }
        } else {
            value.push(c);
        }
    }
    Some((name.to_string(), value.trim().to_string()))
}

#[derive(Debug, Clone, Default, PartialEq)]
struct Flags {
    online: bool,
    on_battery: bool,
    low_battery: bool,
    replace_battery: bool,
    overload: bool,
    charging: bool,
}

impl Flags {
    fn from_status(s: &str) -> Self {
        let has = |f: &str| s.split_whitespace().any(|t| t == f);
        Flags {
            online: has("OL"),
            on_battery: has("OB"),
            low_battery: has("LB"),
            replace_battery: has("RB"),
            overload: has("OVER"),
            charging: has("CHRG"),
        }
    }
}

/// Gebeurtenissen bij de overgang `old` -> `new`.
fn transitions(old: &Flags, new: &Flags) -> Vec<&'static str> {
    let mut ev = Vec::new();
    if new.on_battery && !old.on_battery {
        ev.push("on_battery");
    }
    if new.online && !old.online {
        ev.push("online");
    }
    if new.low_battery && !old.low_battery {
        ev.push("low_battery");
    }
    if !new.low_battery && old.low_battery {
        ev.push("battery_ok");
    }
    if new.replace_battery && !old.replace_battery {
        ev.push("replace_battery");
    }
    if new.overload && !old.overload {
        ev.push("overload");
    }
    if !new.overload && old.overload {
        ev.push("overload_cleared");
    }
    ev
}

fn num(vars: &BTreeMap<String, String>, k: &str) -> Option<f64> {
    vars.get(k)?.parse().ok()
}

#[derive(Debug, Serialize)]
struct Status<'a> {
    node: &'a str,
    ups: &'a str,
    /// online / on_battery / low_battery / comm_lost
    state: &'static str,
    /// ruwe NUT-status, bijv. "OL CHRG"
    status: Option<&'a str>,
    online: bool,
    on_battery: bool,
    low_battery: bool,
    replace_battery: bool,
    overload: bool,
    charging: bool,
    battery_charge: Option<f64>,
    runtime_s: Option<f64>,
    load_pct: Option<f64>,
    /// geschat: ups.load × ups.realpower.nominal
    power_w: Option<f64>,
    input_voltage: Option<f64>,
    battery_voltage: Option<f64>,
    model: Option<&'a str>,
    serial: Option<&'a str>,
    test_result: Option<&'a str>,
    updated_at: String,
    /// alle NUT-variabelen (getallen als getal)
    vars: Map<String, Value>,
}

fn status_json(node: &str, spec: &Spec, vars: &BTreeMap<String, String>, comm_ok: bool) -> Value {
    let raw = vars.get("ups.status").map(String::as_str);
    let f = Flags::from_status(raw.unwrap_or(""));
    let state = if !comm_ok {
        "comm_lost"
    } else if f.low_battery {
        "low_battery"
    } else if f.on_battery {
        "on_battery"
    } else {
        "online"
    };
    let load = num(vars, "ups.load");
    let st = Status {
        node,
        ups: &spec.ups,
        state,
        status: raw,
        online: f.online,
        on_battery: f.on_battery,
        low_battery: f.low_battery,
        replace_battery: f.replace_battery,
        overload: f.overload,
        charging: f.charging,
        battery_charge: num(vars, "battery.charge"),
        runtime_s: num(vars, "battery.runtime"),
        load_pct: load,
        power_w: num(vars, "ups.realpower")
            .or_else(|| Some((load? * num(vars, "ups.realpower.nominal")? / 100.0).round())),
        input_voltage: num(vars, "input.voltage"),
        battery_voltage: num(vars, "battery.voltage"),
        model: vars.get("device.model").or(vars.get("ups.model")).map(String::as_str),
        serial: vars.get("device.serial").or(vars.get("ups.serial")).map(String::as_str),
        test_result: vars.get("ups.test.result").map(String::as_str),
        updated_at: Local::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, false),
        vars: vars
            .iter()
            .map(|(k, v)| {
                let val = v.parse::<f64>().ok().and_then(serde_json::Number::from_f64).map(Value::Number);
                (k.clone(), val.unwrap_or_else(|| Value::String(v.clone())))
            })
            .collect(),
    };
    serde_json::to_value(st).unwrap_or(Value::Null)
}

/// Waarden die bepalen of de status "veranderd" is (runtime fluctueert te veel).
fn fingerprint(v: &Value) -> String {
    format!(
        "{}|{}|{}|{}|{}",
        v["state"], v["status"], v["battery_charge"], v["load_pct"],
        v["input_voltage"].as_f64().map(|x| x.round()).unwrap_or(-1.0)
    )
}

pub fn ha_configs(node: &str, base: &str, ha_prefix: &str, vars: &BTreeMap<String, String>) -> Vec<Config> {
    let id = format!("ups_{}", node.replace(['-', '.'], "_"));
    let mut device = json!({
        "identifiers": [id],
        "name": format!("UPS {node}"),
        "manufacturer": vars.get("device.mfr").or(vars.get("ups.mfr")).map(String::as_str).unwrap_or("UPS"),
        "model": vars.get("device.model").or(vars.get("ups.model")).map(String::as_str).unwrap_or("onbekend"),
    });
    if let Some(fw) = vars.get("ups.firmware") {
        device["sw_version"] = json!(fw);
    }
    if let Some(sn) = vars.get("device.serial").or(vars.get("ups.serial")) {
        device["serial_number"] = json!(sn);
    }
    let st = format!("{base}/status");
    let ev = format!("{base}/event");
    // Status komt minimaal elke 30 s; na 90 s zonder update is de service/UPS weg.
    let exp = 90;
    let sensor = |name: &str, tpl: &str, extra: Value| {
        let mut c = json!({ "name": name, "state_topic": st, "value_template": tpl, "expire_after": exp });
        c.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        c
    };
    let entities: Vec<(&str, &str, Value)> = vec![
        ("sensor", "toestand", sensor("Toestand", "{{ value_json.state }}", json!({
            "device_class": "enum",
            "options": ["online", "on_battery", "low_battery", "comm_lost"],
            "icon": "mdi:power-plug-battery",
            "json_attributes_topic": st,
            "json_attributes_template": "{{ value_json.vars | to_json }}",
        }))),
        ("binary_sensor", "netstroom", sensor("Netstroom", "{{ 'ON' if value_json.online else 'OFF' }}",
            json!({ "device_class": "power" }))),
        ("binary_sensor", "accu_bijna_leeg", sensor("Accu bijna leeg", "{{ 'ON' if value_json.low_battery else 'OFF' }}",
            json!({ "device_class": "battery" }))),
        ("binary_sensor", "accu_vervangen", sensor("Accu vervangen", "{{ 'ON' if value_json.replace_battery else 'OFF' }}",
            json!({ "device_class": "problem", "entity_category": "diagnostic" }))),
        ("sensor", "accu", sensor("Accu", "{{ value_json.battery_charge }}",
            json!({ "device_class": "battery", "unit_of_measurement": "%", "state_class": "measurement" }))),
        ("sensor", "looptijd", sensor("Resterende looptijd", "{{ value_json.runtime_s }}",
            json!({ "device_class": "duration", "unit_of_measurement": "s", "state_class": "measurement",
                    "suggested_unit_of_measurement": "min" }))),
        ("sensor", "belasting", sensor("Belasting", "{{ value_json.load_pct }}",
            json!({ "icon": "mdi:gauge", "unit_of_measurement": "%", "state_class": "measurement" }))),
        ("sensor", "vermogen", sensor("Vermogen", "{{ value_json.power_w }}",
            json!({ "device_class": "power", "unit_of_measurement": "W", "state_class": "measurement" }))),
        ("sensor", "ingangsspanning", sensor("Ingangsspanning", "{{ value_json.input_voltage }}",
            json!({ "device_class": "voltage", "unit_of_measurement": "V", "state_class": "measurement" }))),
        ("sensor", "accuspanning", sensor("Accuspanning", "{{ value_json.battery_voltage }}",
            json!({ "device_class": "voltage", "unit_of_measurement": "V", "state_class": "measurement",
                    "entity_category": "diagnostic" }))),
        ("sensor", "zelftest", sensor("Zelftest", "{{ value_json.test_result }}",
            json!({ "icon": "mdi:clipboard-check", "entity_category": "diagnostic" }))),
        ("event", "gebeurtenis", json!({
            "name": "Gebeurtenis",
            "icon": "mdi:flash-alert",
            "state_topic": ev,
            "event_types": ["on_battery", "online", "low_battery", "battery_ok", "replace_battery",
                            "overload", "overload_cleared", "comm_lost", "comm_ok"],
            "value_template": "{{ {'event_type': value_json.event, 'status': value_json.status, \
                'battery_charge': value_json.battery_charge, 'runtime_s': value_json.runtime_s} | to_json }}",
        })),
    ];
    homeassistant::finish(&id, &device, entities, ha_prefix)
}

pub struct Options {
    pub node: String,
    pub base: String,
    pub ha_prefix: Option<String>,
    pub display: mpsc::Sender<DisplayEvent>,
}

pub async fn run(session: zenoh::Session, spec: Spec, opt: Options) {
    info!("UPS `{}` via upsd {}, keys onder `{}/**`", spec.ups, spec.addr, opt.base);
    let (cfg_tx, cfg_rx) = watch::channel::<Vec<Config>>(Vec::new());
    let (state_tx, state_rx) = watch::channel::<Vec<State>>(Vec::new());
    let mut ha_started = false;

    let mut last_vars = BTreeMap::new();
    let mut flags: Option<Flags> = None;
    let mut failures = 0u32;
    let mut comm_ok = true;
    let mut last_fp = String::new();
    let mut last_pub = Instant::now() - HEARTBEAT;
    let mut tick = tokio::time::interval(POLL);

    loop {
        tick.tick().await;
        let mut events: Vec<&'static str> = Vec::new();
        match list_vars(&spec).await {
            Ok(vars) => {
                failures = 0;
                if !comm_ok {
                    comm_ok = true;
                    events.push("comm_ok");
                }
                let new = Flags::from_status(vars.get("ups.status").map(String::as_str).unwrap_or(""));
                if let Some(old) = &flags {
                    events.extend(transitions(old, &new));
                }
                flags = Some(new);
                // HA-configs (her)bouwen zodra model/serienummer bekend of gewijzigd zijn
                if let Some(ha) = &opt.ha_prefix {
                    let cfgs = ha_configs(&opt.node, &opt.base, ha, &vars);
                    cfg_tx.send_if_modified(|c| if *c != cfgs { *c = cfgs; true } else { false });
                    if !ha_started {
                        ha_started = true;
                        tokio::spawn(homeassistant::run(session.clone(), ha.clone(), "ups", cfg_rx.clone(), state_rx.clone()));
                    }
                }
                last_vars = vars;
            }
            Err(e) => {
                failures += 1;
                if failures == 1 || failures == COMM_LOST_AFTER {
                    warn!("UPS uitlezen: {e:#}");
                }
                if failures == COMM_LOST_AFTER && comm_ok {
                    comm_ok = false;
                    events.push("comm_lost");
                    // Geen verouderde meetwaarden blijven tonen
                    last_vars.clear();
                }
                if comm_ok {
                    continue;
                }
            }
        }

        let st = status_json(&opt.node, &spec, &last_vars, comm_ok);
        let _ = opt.display.try_send(DisplayEvent::Ups(UpsInfo {
            state: st["state"].as_str().unwrap_or("comm_lost").to_string(),
            charge: st["battery_charge"].as_f64(),
            runtime_s: st["runtime_s"].as_f64(),
            power_w: st["power_w"].as_f64(),
            input_voltage: st["input_voltage"].as_f64(),
            replace_battery: st["replace_battery"].as_bool().unwrap_or(false),
            received: Local::now(),
        }));
        let fp = fingerprint(&st);
        if fp != last_fp || last_pub.elapsed() >= HEARTBEAT || !events.is_empty() {
            let payload = serde_json::to_vec(&st).unwrap_or_default();
            let key = format!("{}/status", opt.base);
            if let Err(e) = session.put(&key, payload.clone()).encoding(Encoding::APPLICATION_JSON).await {
                warn!("zenoh put {key}: {e}");
            }
            state_tx.send_replace(vec![(key, payload)]);
            last_fp = fp;
            last_pub = Instant::now();
        }
        for ev in events {
            info!("UPS-gebeurtenis: {ev} ({})", st["status"]);
            let payload = json!({
                "event": ev,
                "node": opt.node,
                "ups": spec.ups,
                "status": st["status"],
                "state": st["state"],
                "battery_charge": st["battery_charge"],
                "runtime_s": st["runtime_s"],
                "ts": st["updated_at"],
            });
            let key = format!("{}/event", opt.base);
            if let Err(e) = session
                .put(&key, serde_json::to_vec(&payload).unwrap_or_default())
                .encoding(Encoding::APPLICATION_JSON)
                .await
            {
                warn!("zenoh put {key}: {e}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn var_line() {
        assert_eq!(
            parse_var(r#"VAR apc device.model "Back-UPS BE850G2 ""#),
            Some(("device.model".into(), "Back-UPS BE850G2".into()))
        );
        assert_eq!(parse_var(r#"VAR apc x "a\"b""#), Some(("x".into(), "a\"b".into())));
    }

    #[test]
    fn spec() {
        let s: Spec = "apc@127.0.0.1:3493".parse().unwrap();
        assert_eq!((s.ups.as_str(), s.addr.as_str()), ("apc", "127.0.0.1:3493"));
        let s: Spec = "apc".parse().unwrap();
        assert_eq!(s.addr, "127.0.0.1:3493");
    }

    #[test]
    fn events() {
        let ol = Flags::from_status("OL CHRG");
        let ob = Flags::from_status("OB DISCHRG");
        let lb = Flags::from_status("OB DISCHRG LB");
        assert_eq!(transitions(&ol, &ob), vec!["on_battery"]);
        assert_eq!(transitions(&ob, &lb), vec!["low_battery"]);
        assert_eq!(transitions(&lb, &ol), vec!["online", "battery_ok"]);
    }

    #[test]
    fn status_fields() {
        let vars: BTreeMap<String, String> = [
            ("ups.status", "OL"), ("ups.load", "6"), ("ups.realpower.nominal", "520"),
            ("battery.charge", "100"), ("device.model", "Back-UPS BE850G2"),
        ].into_iter().map(|(k, v)| (k.to_string(), v.to_string())).collect();
        let spec: Spec = "apc".parse().unwrap();
        let v = status_json("core", &spec, &vars, true);
        assert_eq!(v["state"], "online");
        assert_eq!(v["power_w"], 31.0);
        assert_eq!(v["vars"]["battery.charge"], 100.0);
        assert_eq!(status_json("core", &spec, &vars, false)["state"], "comm_lost");
        assert_eq!(ha_configs("core", "ups/core", "homeassistant", &vars).len(), 12);
    }
}
