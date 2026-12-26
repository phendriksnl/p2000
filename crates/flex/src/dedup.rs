//! Ontdubbelen van berichten uit meerdere ontvangers.
//!
//! Uit de gesprekken: dedupliceren gebeurt bij de *consument* met een kort tijdvenster
//! (10-60 s), op een sleutel van gesorteerde capcodes + tekst. Dat is dezelfde sleutel
//! die spil gebruikt (`sha256(msg|capcodes)`), zodat beide hetzelfde als "dubbel" zien.
//! Deze crate levert de genormaliseerde sleutel; hashen doet de aanroeper.

use crate::Bericht;
use std::collections::VecDeque;
use std::time::{Duration, Instant};

/// Genormaliseerde sleutel: `tekst|capcode,capcode,...` (capcodes oplopend, zonder nullen).
/// Gelijk aan wat spil hasht in `spil_news::p2000_item`.
pub fn sleutel(b: &Bericht) -> String {
    let mut caps: Vec<u32> = b.capcodes.iter().map(|c| c.0).collect();
    caps.sort_unstable();
    caps.dedup();
    let caps: Vec<String> = caps.iter().map(u32::to_string).collect();
    format!("{}|{}", b.tekst.trim(), caps.join(","))
}

/// Eenvoudig venster: onthoudt sleutels `venster` lang.
pub struct Ontdubbelaar {
    venster: Duration,
    gezien: VecDeque<(Instant, String)>,
}

impl Ontdubbelaar {
    pub fn new(venster: Duration) -> Self {
        Self {
            venster,
            gezien: VecDeque::new(),
        }
    }

    /// `true` als het bericht nieuw is (en dus door moet).
    pub fn is_nieuw(&mut self, b: &Bericht, nu: Instant) -> bool {
        while let Some((t, _)) = self.gezien.front() {
            if nu.duration_since(*t) > self.venster {
                self.gezien.pop_front();
            } else {
                break;
            }
        }
        let s = sleutel(b);
        if self.gezien.iter().any(|(_, k)| *k == s) {
            return false;
        }
        self.gezien.push_back((nu, s));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::multimon::parse_regel;

    #[test]
    fn zelfde_melding_van_twee_ontvangers_is_dubbel() {
        let a = parse_regel(
            "FLEX|2025-12-14 17:32:01|1600/2/K/A|08.010|000120399 002029592|ALN|A2 Teststad",
        )
        .unwrap();
        let b = parse_regel(
            "FLEX|2025-12-14 17:32:02|1600/2/K/A|08.010|002029592 000120399|ALN|A2 Teststad ",
        )
        .unwrap();
        assert_eq!(sleutel(&a), "A2 Teststad|120399,2029592");
        let mut o = Ontdubbelaar::new(Duration::from_secs(30));
        let t = Instant::now();
        assert!(o.is_nieuw(&a, t));
        assert!(!o.is_nieuw(&b, t + Duration::from_secs(1)));
        assert!(o.is_nieuw(&b, t + Duration::from_secs(31)));
    }
}
