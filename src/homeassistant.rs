//! Home Assistant MQTT-discovery.
//!
//! De MQTT-plugin van zenohd kent geen retained messages. Daarom worden de discovery-configs
//! opnieuw gepubliceerd zodra Home Assistant online komt (birth-bericht `<ha_prefix>/status` = `online`),
//! met daarna meteen de laatste states. Elke 5 minuten volgt nog een herhaling als vangnet.
//! Events (P2000-meldingen, UPS-gebeurtenissen) worden bewust niet opnieuw gestuurd: dat zou de
//! event-entiteiten (en automatiseringen) nogmaals laten afgaan.

use std::time::Duration;

use serde_json::{json, Value};
use tokio::sync::watch;
use tracing::{debug, info, warn};
use zenoh::bytes::Encoding;

/// Discovery-config: (key expression, payload).
pub type Config = (String, Value);
/// Op te sturen state na een HA-birth: (key expression, payload).
pub type State = (String, Vec<u8>);

/// Discovery-configs voor de P2000-decoder van deze node.
pub fn p2000_configs(node: &str, base: &str, ha_prefix: &str) -> Vec<Config> {
    let id = format!("p2000_{}", node.replace(['-', '.'], "_"));
    let device = json!({
        "identifiers": [id],
        "name": format!("P2000 {node}"),
        "manufacturer": "LilyGO / M5Stack",
        "model": "P2000 T-Echo + CoreMP135",
        "sw_version": env!("CARGO_PKG_VERSION"),
    });
    let msg = format!("{base}/msg");
    let status = format!("{base}/status");

    let entities: Vec<(&str, &str, Value)> = vec![
        ("sensor", "laatste_melding", json!({
            "name": "Laatste melding",
            "icon": "mdi:alarm-light",
            "state_topic": msg,
            // HA-state is max. 255 tekens; de volledige tekst staat in de attributen
            "value_template": "{{ value_json.msg[:255] }}",
            "json_attributes_topic": msg,
        })),
        ("event", "melding", json!({
            "name": "Melding",
            "icon": "mdi:ambulance",
            "state_topic": msg,
            "event_types": ["high", "medium", "low", "unknown"],
            "value_template": "{{ {'event_type': value_json.prio, 'msg': value_json.msg, \
                'discipline': value_json.discipline, 'capcodes': value_json.capcodes, \
                'node': value_json.node, 'ts': value_json.ts, 'rssi': value_json.rssi} | to_json }}",
        })),
        ("sensor", "berichten", json!({
            "name": "Berichten",
            "icon": "mdi:counter",
            "state_topic": status,
            "value_template": "{{ value_json.messages_total }}",
            "state_class": "total_increasing",
            "expire_after": 120,
        })),
        ("binary_sensor", "decoder_verbonden", json!({
            "name": "Decoder verbonden",
            "device_class": "connectivity",
            "entity_category": "diagnostic",
            "state_topic": status,
            "value_template": "{{ 'ON' if value_json.serial_connected else 'OFF' }}",
            "expire_after": 120,
        })),
        ("sensor", "decoder_accu", json!({
            "name": "Decoder accu",
            "device_class": "voltage",
            "unit_of_measurement": "V",
            "state_class": "measurement",
            "entity_category": "diagnostic",
            "state_topic": status,
            "value_template": "{{ value_json.decoder.vbat if value_json.decoder else none }}",
            "expire_after": 120,
        })),
        ("sensor", "rssi", json!({
            "name": "RSSI",
            "device_class": "signal_strength",
            "unit_of_measurement": "dBm",
            "state_class": "measurement",
            "entity_category": "diagnostic",
            "state_topic": status,
            "value_template": "{{ value_json.last_sync.rssi if value_json.last_sync else none }}",
            "expire_after": 120,
        })),
        ("sensor", "pages", json!({
            "name": "Ontvangen pages",
            "icon": "mdi:message-processing",
            "state_class": "total_increasing",
            "entity_category": "diagnostic",
            "state_topic": status,
            "value_template": "{{ value_json.decoder.pages if value_json.decoder else none }}",
            "expire_after": 120,
        })),
        ("sensor", "zenoh_peers", json!({
            "name": "Zenoh peers",
            "icon": "mdi:lan-connect",
            "state_class": "measurement",
            "entity_category": "diagnostic",
            "state_topic": status,
            "value_template": "{{ value_json.zenoh_peers }}",
            "expire_after": 120,
        })),
    ];

    finish(&id, &device, entities, ha_prefix)
}

/// Vult `unique_id`, `device` en `origin` aan en bepaalt de discovery-key per entiteit.
pub fn finish(id: &str, device: &Value, entities: Vec<(&str, &str, Value)>, ha_prefix: &str) -> Vec<Config> {
    let origin = json!({ "name": "p2000coremp135", "sw_version": env!("CARGO_PKG_VERSION") });
    entities
        .into_iter()
        .map(|(component, object, mut cfg)| {
            let o = cfg.as_object_mut().unwrap();
            o.insert("unique_id".into(), json!(format!("{id}_{object}")));
            o.insert("device".into(), device.clone());
            o.insert("origin".into(), origin.clone());
            (format!("{ha_prefix}/{component}/{id}/{object}/config"), cfg)
        })
        .collect()
}

async fn publish_configs(s: &zenoh::Session, cfgs: &[Config]) {
    for (key, cfg) in cfgs {
        if let Err(e) = s
            .put(key, serde_json::to_vec(cfg).unwrap_or_default())
            .encoding(Encoding::APPLICATION_JSON)
            .await
        {
            warn!("HA discovery {key}: {e}");
        }
    }
    debug!("HA discovery: {} configs gepubliceerd", cfgs.len());
}

/// Publiceert `configs` (bij HA-birth, bij wijziging en elke 5 min) en stuurt na een HA-birth
/// de laatst bekende `states` opnieuw. Draait zolang de sessie bestaat.
pub async fn run(
    session: zenoh::Session,
    ha_prefix: String,
    label: &'static str,
    mut configs: watch::Receiver<Vec<Config>>,
    states: watch::Receiver<Vec<State>>,
) {
    let birth = match session.declare_subscriber(format!("{ha_prefix}/status")).await {
        Ok(s) => Some(s),
        Err(e) => {
            warn!("HA birth-subscriber: {e}");
            None
        }
    };
    info!("Home Assistant discovery ({label}) onder `{ha_prefix}/`, {} entiteiten", configs.borrow().len());

    let mut tick = tokio::time::interval(Duration::from_secs(300));
    let mut configs_open = true;
    loop {
        let republish_state = tokio::select! {
            _ = tick.tick() => false,
            r = configs.changed(), if configs_open => {
                if r.is_err() {
                    // Zender weg: configs liggen vast, alleen nog tick/birth
                    configs_open = false;
                    continue;
                }
                info!("HA discovery ({label}): configs gewijzigd");
                false
            }
            s = async { birth.as_ref().unwrap().recv_async().await }, if birth.is_some() => match s {
                Ok(s) if s.payload().try_to_string().map(|p| p.trim() == "online").unwrap_or(false) => {
                    info!("Home Assistant online: discovery ({label}) opnieuw publiceren");
                    true
                }
                Ok(_) => continue,
                Err(_) => return,
            },
        };
        let cfgs = configs.borrow_and_update().clone();
        publish_configs(&session, &cfgs).await;
        if republish_state {
            // HA de tijd geven de entiteiten aan te maken voordat de states komen
            tokio::time::sleep(Duration::from_secs(2)).await;
            let sts = states.borrow().clone();
            for (key, payload) in sts {
                let _ = session.put(key, payload).encoding(Encoding::APPLICATION_JSON).await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovery_keys() {
        let c = p2000_configs("core", "p2000/core", "homeassistant");
        assert!(c.iter().any(|(k, _)| k == "homeassistant/sensor/p2000_core/laatste_melding/config"));
        assert!(c.iter().any(|(k, _)| k == "homeassistant/event/p2000_core/melding/config"));
        for (_, v) in &c {
            assert!(v["unique_id"].as_str().unwrap().starts_with("p2000_core_"));
            assert_eq!(v["device"]["identifiers"][0], "p2000_core");
        }
    }
}
