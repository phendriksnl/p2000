//! Grenzen van veiligheidsregio's en provincies (CBS/PDOK, `scripts/grenzen.py`) en "in welk gebied ligt dit punt".

pub use crate::grenzen_data::{Gebied, PROVINCIES, REGIOS};

/// Ligt [lon, lat] in deze ring (even-odd, ray casting)?
fn in_ring(p: [f64; 2], ring: &[[f64; 2]]) -> bool {
    let mut binnen = false;
    let mut j = ring.len().wrapping_sub(1);
    for i in 0..ring.len() {
        let (a, b) = (ring[i], ring[j]);
        if (a[1] > p[1]) != (b[1] > p[1]) && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0] {
            binnen = !binnen;
        }
        j = i;
    }
    binnen
}

/// Ligt het punt in dit gebied (een van de vlakken, niet in een gat)?
pub fn bevat(g: &Gebied, lat: f64, lon: f64) -> bool {
    g.vlakken.iter().any(|v| in_ring([lon, lat], v[0]) && !v[1..].iter().any(|gat| in_ring([lon, lat], gat)))
}

/// Veiligheidsregio (1-25) waarin het punt ligt; `None` buiten Nederland (of in zee/op een grens door vereenvoudiging).
pub fn regio_op(lat: f64, lon: f64) -> Option<u8> {
    REGIOS.iter().find(|g| bevat(g, lat, lon)).map(|g| g.nummer)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn punten() {
        assert_eq!(regio_op(53.0333, 5.6583), Some(2)); // Sneek
        assert_eq!(regio_op(52.3731, 4.8922), Some(13)); // Amsterdam Dam
        assert_eq!(regio_op(51.9451, 4.4645), Some(17)); // Kleiweg Rotterdam
        assert_eq!(regio_op(52.5298, 5.5286), Some(25)); // Balls & Arrows, Lelystad
        assert_eq!(regio_op(52.4398, 4.8259), Some(11)); // Zaandam
        assert_eq!(regio_op(50.8514, 5.6910), Some(24)); // Maastricht
        assert_eq!(regio_op(52.5, 3.0), None); // Noordzee
    }
}
