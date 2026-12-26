//! Windy-geïnspireerde wind- en neerslaglaag op basis van Open-Meteo (gratis, zonder API-sleutel).
//!
//! Haalt één 7×7-rooster over Nederland op in één HTTP-request, interpoleert bilineair over `(u, v)`-componenten
//! en tekent op **elke zoomlaag** (ook diep ingezoomd op straatniveau) vloeiende stroomlijnen in Windy-kleuren
//! plus een lichte neerslagwaas waar het regent. Werkt identiek op web en Android.

use egui::{Color32, Pos2, Stroke};
use serde::Deserialize;
use walkers::{lon_lat, MapMemory, Plugin, Projector};

const LAT_N: usize = 7;
const LON_N: usize = 7;
const LAT_MIN: f64 = 50.70;
const LAT_MAX: f64 = 53.55;
const LON_MIN: f64 = 3.35;
const LON_MAX: f64 = 7.15;

#[derive(Debug, Clone, Copy)]
pub struct WindPunt {
    /// Windsnelheid op 10 m (km/u).
    pub kmh: f32,
    /// Richting waar de wind vandaan komt (graden, 0 = N, 90 = O, 180 = Z, 270 = W).
    pub dir_deg: f32,
    /// Windstoten (km/u).
    pub stoten: f32,
    /// Neerslag (mm).
    pub neerslag: f32,
}

impl WindPunt {
    /// Vector `(u, v)` in scherm/kaartrichting (waar de wind **heen** waait): +u = oost, +v = noord.
    pub fn uv(self) -> (f32, f32) {
        let rad = self.dir_deg.to_radians();
        (-self.kmh * rad.sin(), -self.kmh * rad.cos())
    }
}

#[derive(Debug, Clone)]
pub struct WindVeld {
    /// Row-major `LAT_N × LON_N` (`lat` oplopend, `lon` oplopend).
    pub cellen: Vec<WindPunt>,
}

#[derive(Debug, Deserialize)]
struct OmPunt {
    #[serde(default)]
    current: OmCurrent,
}

#[derive(Debug, Default, Deserialize)]
struct OmCurrent {
    #[serde(default)]
    wind_speed_10m: f32,
    #[serde(default)]
    wind_direction_10m: f32,
    #[serde(default)]
    wind_gusts_10m: f32,
    #[serde(default)]
    precipitation: f32,
}

/// Bouwt de enkele batch-URL voor het 7×7-rooster over Nederland.
pub fn url() -> String {
    let mut lats = Vec::with_capacity(LAT_N * LON_N);
    let mut lons = Vec::with_capacity(LAT_N * LON_N);
    for r in 0..LAT_N {
        let lat = LAT_MIN + (LAT_MAX - LAT_MIN) * r as f64 / (LAT_N - 1) as f64;
        for c in 0..LON_N {
            let lon = LON_MIN + (LON_MAX - LON_MIN) * c as f64 / (LON_N - 1) as f64;
            lats.push(format!("{lat:.2}"));
            lons.push(format!("{lon:.2}"));
        }
    }
    format!(
        "https://api.open-meteo.com/v1/forecast?latitude={}&longitude={}&current=wind_speed_10m,wind_direction_10m,wind_gusts_10m,precipitation&wind_speed_unit=kmh",
        lats.join(","),
        lons.join(",")
    )
}

/// Leest het JSON-antwoord van Open-Meteo in een `WindVeld`.
pub fn parse(body: &[u8]) -> Result<WindVeld, String> {
    let rijen: Vec<OmPunt> = serde_json::from_slice(body).map_err(|e| format!("wind JSON: {e}"))?;
    if rijen.len() != LAT_N * LON_N {
        return Err(format!("verwacht {} windpunten, kreeg {}", LAT_N * LON_N, rijen.len()));
    }
    let cellen = rijen
        .into_iter()
        .map(|p| WindPunt {
            kmh: p.current.wind_speed_10m,
            dir_deg: p.current.wind_direction_10m,
            stoten: p.current.wind_gusts_10m,
            neerslag: p.current.precipitation,
        })
        .collect();
    Ok(WindVeld { cellen })
}

impl WindVeld {
    /// Bilineaire interpolatie op `(lat, lon)` over `(u, v)`-componenten, zodat 355° en 5° netjes naar 0° gaan.
    pub fn op(&self, lat: f64, lon: f64) -> Option<WindPunt> {
        if self.cellen.len() != LAT_N * LON_N {
            return None;
        }
        if !(LAT_MIN - 0.8..=LAT_MAX + 0.8).contains(&lat) || !(LON_MIN - 0.8..=LON_MAX + 0.8).contains(&lon) {
            return None;
        }
        let fy = ((lat - LAT_MIN) / (LAT_MAX - LAT_MIN) * (LAT_N - 1) as f64).clamp(0.0, (LAT_N - 1) as f64);
        let fx = ((lon - LON_MIN) / (LON_MAX - LON_MIN) * (LON_N - 1) as f64).clamp(0.0, (LON_N - 1) as f64);
        let r0 = (fy.floor() as usize).min(LAT_N - 2);
        let c0 = (fx.floor() as usize).min(LON_N - 2);
        let ty = (fy - r0 as f64) as f32;
        let tx = (fx - c0 as f64) as f32;
        let p00 = self.cellen[r0 * LON_N + c0];
        let p10 = self.cellen[r0 * LON_N + c0 + 1];
        let p01 = self.cellen[(r0 + 1) * LON_N + c0];
        let p11 = self.cellen[(r0 + 1) * LON_N + c0 + 1];
        let lerp = |a: f32, b: f32, c: f32, d: f32| (a * (1.0 - tx) + b * tx) * (1.0 - ty) + (c * (1.0 - tx) + d * tx) * ty;
        let (u00, v00) = p00.uv();
        let (u10, v10) = p10.uv();
        let (u01, v01) = p01.uv();
        let (u11, v11) = p11.uv();
        let u = lerp(u00, u10, u01, u11);
        let v = lerp(v00, v10, v01, v11);
        let kmh = (u * u + v * v).sqrt();
        // Terug naar meteorologische "komt vandaan"-richting
        let dir_deg = ((-u).atan2(-v).to_degrees() + 360.0) % 360.0;
        let stoten = lerp(p00.stoten, p10.stoten, p01.stoten, p11.stoten);
        let neerslag = lerp(p00.neerslag, p10.neerslag, p01.neerslag, p11.neerslag);
        Some(WindPunt { kmh, dir_deg, stoten, neerslag })
    }
}

/// Windy-stijl kleur op basis van windsnelheid (km/u).
pub fn kleur(kmh: f32) -> Color32 {
    let stops: &[(f32, (u8, u8, u8))] = &[
        (0.0, (70, 130, 230)),
        (12.0, (55, 195, 220)),
        (24.0, (65, 200, 120)),
        (38.0, (240, 210, 50)),
        (55.0, (245, 130, 35)),
        (75.0, (220, 45, 65)),
    ];
    if kmh <= stops[0].0 {
        let (r, g, b) = stops[0].1;
        return Color32::from_rgb(r, g, b);
    }
    for w in stops.windows(2) {
        let (a, ca) = w[0];
        let (b, cb) = w[1];
        if kmh <= b {
            let t = (kmh - a) / (b - a);
            let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
            return Color32::from_rgb(m(ca.0, cb.0), m(ca.1, cb.1), m(ca.2, cb.2));
        }
    }
    let (r, g, b) = stops.last().unwrap().1;
    Color32::from_rgb(r, g, b)
}

/// Nederlandse windstreek (N, NO, O, ...).
pub fn streek(deg: f32) -> &'static str {
    const N: [&str; 8] = ["N", "NO", "O", "ZO", "Z", "ZW", "W", "NW"];
    let i = (((deg % 360.0) + 360.0) % 360.0 / 45.0).round() as usize % 8;
    N[i]
}

/// Walkers-plugin: tekent vloeiende windstroomlijnen (en lichte neerslagwaas) over **elke zoomlaag**.
pub struct WindLaag {
    pub veld: Option<WindVeld>,
}

impl Plugin for WindLaag {
    fn run(self: Box<Self>, ui: &mut egui::Ui, response: &egui::Response, projector: &Projector, _memory: &MapMemory) {
        let Some(veld) = self.veld else { return };
        let painter = ui.painter().with_clip_rect(response.rect);
        let rect = response.rect;

        // 1. Lichte neerslagwaas op de roosterpunten waar het regent (> 0,05 mm)
        for r in 0..LAT_N {
            let lat = LAT_MIN + (LAT_MAX - LAT_MIN) * r as f64 / (LAT_N - 1) as f64;
            for c in 0..LON_N {
                let lon = LON_MIN + (LON_MAX - LON_MIN) * c as f64 / (LON_N - 1) as f64;
                let wp = veld.cellen[r * LON_N + c];
                if wp.neerslag > 0.05 {
                    let p = projector.project(lon_lat(lon, lat)).to_pos2();
                    let next = projector.project(lon_lat(lon + 0.35, lat)).to_pos2();
                    let rad = (p.distance(next)).clamp(16.0, 220.0);
                    let a = ((wp.neerslag / 3.0).clamp(0.12, 0.42) * 255.0) as u8;
                    painter.circle_filled(p, rad, Color32::from_rgba_unmultiplied(45, 130, 245, a));
                }
            }
        }

        // 2. Scherm-vullend stroomlijnenraster: op smalle (telefoon)schermen grover en korter voor lagere CPU/accubelasting.
        let smal = rect.width() < 640.0;
        let stap_px = if smal { 76.0 } else { 54.0 };
        let stappen = if smal { 4 } else { 6 };
        let cols = (rect.width() / stap_px).ceil() as i32;
        let rows = (rect.height() / stap_px).ceil() as i32;
        for row in 0..=rows {
            for col in 0..=cols {
                let sx = rect.left() + col as f32 * stap_px + if row % 2 == 0 { 0.0 } else { stap_px * 0.5 };
                let sy = rect.top() + row as f32 * stap_px;
                let start = Pos2::new(sx, sy);
                if !rect.contains(start) {
                    continue;
                }
                let gpos = projector.unproject(start.to_vec2());
                let Some(wp) = veld.op(gpos.y(), gpos.x()) else { continue };
                if wp.kmh < 1.0 {
                    continue;
                }
                let k = kleur(wp.kmh);
                let lijn_kleur = Color32::from_rgba_unmultiplied(k.r(), k.g(), k.b(), 190);
                // Korte gebogen stroomlijn in de schermruimte
                let lengte_per_stap = (2.8 + wp.kmh * 0.085).clamp(3.0, 9.0);
                let mut punten = Vec::with_capacity(stappen + 1);
                let mut cur = start;
                punten.push(cur);
                let mut laatste_dir = egui::vec2(1.0, 0.0);
                for _ in 0..stappen {
                    let gp = projector.unproject(cur.to_vec2());
                    let Some(w) = veld.op(gp.y(), gp.x()) else { break };
                    let (u, v) = w.uv();
                    // Scherm-y loopt omlaag, kaart-v loopt omhoog
                    let d = egui::vec2(u, -v);
                    let len = d.length();
                    if len < 0.1 {
                        break;
                    }
                    let dn = d / len;
                    laatste_dir = dn;
                    cur += dn * lengte_per_stap;
                    punten.push(cur);
                }
                if punten.len() >= 2 {
                    painter.add(egui::Shape::line(punten.clone(), Stroke::new(1.8, lijn_kleur)));
                    // Klein pijlpuntje aan het uiteinde
                    let eind = *punten.last().unwrap();
                    let perp = egui::vec2(-laatste_dir.y, laatste_dir.x);
                    let p1 = eind - laatste_dir * 4.5 + perp * 2.8;
                    let p2 = eind - laatste_dir * 4.5 - perp * 2.8;
                    painter.line_segment([eind, p1], Stroke::new(1.6, lijn_kleur));
                    painter.line_segment([eind, p2], Stroke::new(1.6, lijn_kleur));
                }
            }
        }

        // 3. Compacte info rechtsonder over wind op de muispositie (zoals Windy)
        if let Some(muis) = response.hover_pos() {
            let gp = projector.unproject(muis.to_vec2());
            if let Some(wp) = veld.op(gp.y(), gp.x()) {
                let tekst = if wp.neerslag > 0.05 {
                    format!("Wind {:.0} km/u {} · stoten {:.0} · regen {:.1} mm (Open-Meteo)", wp.kmh, streek(wp.dir_deg), wp.stoten, wp.neerslag)
                } else {
                    format!("Wind {:.0} km/u {} · stoten {:.0} (Open-Meteo)", wp.kmh, streek(wp.dir_deg), wp.stoten)
                };
                let g = painter.layout_no_wrap(tekst, egui::FontId::proportional(11.0), Color32::WHITE);
                let pos = rect.right_bottom() - egui::vec2(g.size().x + 16.0, g.size().y + 14.0);
                painter.rect_filled(egui::Rect::from_min_size(pos, g.size()).expand(5.0), 5.0, Color32::from_black_alpha(185));
                painter.galley(pos, g, Color32::WHITE);
            }
        }
    }
}

/// Rookpluim-/gaswolk-kegel bij een geselecteerde brand-/stank-/gevaarlijke-stofmelding:
/// tekent twee zachte windafwaartse sectoren in de richting waar de wind **heen** waait (`dir_deg + 180°`).
pub struct Rookpluim {
    pub oorsprong: walkers::Position,
    /// Richting waar de wind vandaan komt (graden, 0 = N, 90 = O, 180 = Z, 270 = W).
    pub wind_van_deg: f32,
    pub kmh: f32,
    pub stoten: f32,
}

impl Plugin for Rookpluim {
    fn run(self: Box<Self>, ui: &mut egui::Ui, response: &egui::Response, projector: &Projector, _memory: &MapMemory) {
        let painter = ui.painter().with_clip_rect(response.rect);
        let lat = self.oorsprong.y();
        let lon = self.oorsprong.x();
        let o = projector.project(self.oorsprong).to_pos2();
        // Richting waar de wind HEEN waait (meteorologische "komt vandaan" + 180°)
        let naar_deg = (self.wind_van_deg + 180.0) % 360.0;
        let lat_f = 111_320.0_f64;
        let lon_f = 111_320.0_f64 * lat.to_radians().cos().max(0.2);

        let naar_punt = |afstand_m: f64, hoek_deg: f32| -> Pos2 {
            let r = (hoek_deg as f64).to_radians();
            let dlat = (afstand_m * r.cos()) / lat_f;
            let dlon = (afstand_m * r.sin()) / lon_f;
            projector.project(lon_lat(lon + dlon, lat + dlat)).to_pos2()
        };

        // Buitenste sector (2,5 km, ±20°) en kernsector (900 m, ±16°)
        for (afstand, halve_hoek, fill, rand) in [
            (2500.0, 20.0_f32, Color32::from_rgba_unmultiplied(120, 120, 130, 58), Color32::from_rgba_unmultiplied(90, 90, 100, 110)),
            (900.0, 16.0_f32, Color32::from_rgba_unmultiplied(230, 95, 50, 72), Color32::from_rgba_unmultiplied(230, 95, 50, 150)),
        ] {
            let mut poly = Vec::with_capacity(14);
            poly.push(o);
            for i in 0..=10 {
                let h = naar_deg - halve_hoek + (2.0 * halve_hoek) * (i as f32 / 10.0);
                poly.push(naar_punt(afstand, h));
            }
            painter.add(egui::Shape::convex_polygon(poly, fill, Stroke::new(1.0, rand)));
        }
        let eind = naar_punt(2500.0, naar_deg);
        painter.add(egui::Shape::dashed_line(&[o, eind], Stroke::new(1.5, Color32::from_rgba_unmultiplied(245, 160, 60, 200)), 6.0, 4.0));
        let lbl = format!("pluim → {} ({:.0} km/u, stoten {:.0})", streek(naar_deg), self.kmh, self.stoten);
        let g = painter.layout_no_wrap(lbl, egui::FontId::proportional(11.0), Color32::WHITE);
        let lp = eind + egui::vec2(6.0, -7.0);
        painter.rect_filled(egui::Rect::from_min_size(lp, g.size()).expand(3.0), 4.0, Color32::from_black_alpha(185));
        painter.galley(lp, g, Color32::WHITE);
    }
}

/// Bepaalt of een soort incident gebaat is bij een rookpluim-/gaswolk-kegel.
pub fn heeft_pluim(soort: Option<&str>) -> bool {
    matches!(
        soort,
        Some(
            "brand" | "woningbrand" | "gebouwbrand" | "voertuigbrand" | "buitenbrand" | "scheepsbrand"
                | "brandgerucht" | "gevaarlijke_stof" | "stank" | "co"
        )
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interpolatie_rond_noord_klopt() {
        let mut cellen = vec![WindPunt { kmh: 20.0, dir_deg: 355.0, stoten: 30.0, neerslag: 0.0 }; LAT_N * LON_N];
        for c in 0..LON_N {
            if c >= 3 {
                for r in 0..LAT_N {
                    cellen[r * LON_N + c].dir_deg = 5.0;
                }
            }
        }
        let veld = WindVeld { cellen };
        let mid = veld.op((LAT_MIN + LAT_MAX) / 2.0, LON_MIN + (LON_MAX - LON_MIN) * 2.5 / (LON_N - 1) as f64).unwrap();
        assert!(mid.dir_deg < 2.0 || mid.dir_deg > 358.0, "verwacht ~0°, kreeg {}", mid.dir_deg);
        assert!((mid.kmh - 20.0).abs() < 0.5);
    }

    #[test]
    fn url_bevat_alle_49_punten() {
        let u = url();
        assert!(u.starts_with("https://api.open-meteo.com/v1/forecast?"));
        let lat_part = u.split("latitude=").nth(1).unwrap().split('&').next().unwrap();
        assert_eq!(lat_part.split(',').count(), LAT_N * LON_N);
    }
}
