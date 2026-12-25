//! Van [`flex::Bericht`] naar de JSON-payload van `p2000/<node>/msg`.
//!
//! Sluit aan op wat er al loopt (meterkast-decoder, p2000-web, spil):
//! `{ v, node, received_at, msg, capcodes, type, frag, cycle, frame, ... }`.
//! spil leest `msg`, `capcodes`, `received_at`, `discipline` en `prio`.
//! `discipline` en `prio` laten we leeg: die classificatie gebeurt nu stroomafwaarts
//! (zie docs/ONTWERP.md, open vraag "waar classificeren").

use flex::Bericht;
use serde_json::{Value, json};
use std::time::{SystemTime, UNIX_EPOCH};

pub fn payload(b: &Bericht, node: &str, ontvangen: SystemTime) -> Value {
    let caps: Vec<u64> = b.capcodes.iter().map(|c| u64::from(c.0)).collect();
    json!({
        "v": 1,
        "node": node,
        "received_at": rfc3339_utc(ontvangen),
        "source_time": b.bron_tijd,
        "msg": b.tekst,
        "capcodes": caps,
        "type": b.soort.code(),
        "frag": b.fragment.letter().to_string(),
        "cycle": b.cyclus,
        "frame": b.frame,
        "bps": b.snelheid.bps(),
        "decoder": "flex-decoder",
    })
}

/// `YYYY-MM-DDTHH:MM:SSZ` zonder extra crates (civil-from-days, H. Hinnant).
pub fn rfc3339_utc(t: SystemTime) -> String {
    let secs = t.duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) as i64;
    let (dagen, rest) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    let z = dagen + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", rest / 3600, rest % 3600 / 60, rest % 60)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn tijd_in_utc() {
        assert_eq!(rfc3339_utc(UNIX_EPOCH), "1970-01-01T00:00:00Z");
        let t = UNIX_EPOCH + Duration::from_secs(1_765_729_735); // 2025-12-14 16:28:55 UTC
        assert_eq!(rfc3339_utc(t), "2025-12-14T16:28:55Z");
    }

    #[test]
    fn payload_past_bij_spil() {
        let b = flex::multimon::parse_regel(
            "FLEX|2025-12-14 17:32:01|1600/2/K/A|08.010|002029592 000120112|ALN|A2 Teststad 654321",
        )
        .unwrap();
        let p = payload(&b, "sdr-test", UNIX_EPOCH);
        assert_eq!(p["msg"], "A2 Teststad 654321");
        assert_eq!(p["capcodes"], json!([2029592, 120112]));
        assert_eq!(p["node"], "sdr-test");
        assert_eq!(p["type"], "ALN");
        assert_eq!(p["frag"], "K");
        assert_eq!((p["cycle"].as_u64(), p["frame"].as_u64()), (Some(8), Some(10)));
        assert!(p["received_at"].is_string());
    }
}
