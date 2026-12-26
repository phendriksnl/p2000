//! Extra kaartlagen voor P2000:
//! - **OpenSeaMap** (`seamark`-overlay: vaargeulen, boeien, havens — handig bij `te_water`/`scheepsbrand`).
//! - **Luchtkwaliteit** (Open-Meteo Air Quality, 6×6-rooster over NL: European AQI, PM2.5, PM10, NO₂).
//! - **Steunpunten** (de 4 Nederlandse Lifeliner/MMT-bases met `H`-markering + unieke eenheidsposten uit de meldingen).

use egui::{Color32, Stroke};
use serde::Deserialize;
use walkers::sources::{Attribution, TileSource};
use walkers::{lon_lat, MapMemory, Plugin, Position, Projector, TileId};

/// OpenSeaMap transparante zeekaart-/vaargeul-overlay (geen sleutel).
pub struct OpenSeaMap;

impl TileSource for OpenSeaMap {
    fn tile_url(&self, t: TileId) -> String {
        format!("https://tiles.openseamap.org/seamark/{}/{}/{}.png", t.zoom, t.x, t.y)
    }

    fn attribution(&self) -> Attribution {
        Attribution {
            text: "OpenSeaMap (CC BY-SA)",
            url: "https://www.openseamap.org",
            logo_light: None,
            logo_dark: None,
        }
    }

    fn max_zoom(&self) -> u8 {
        18
    }
}

/// De 4 Nederlandse MMT-/Lifeliner-bases (publiek bekende standplaatsen).
pub const MMT_BASES: [(&str, f64, f64); 4] = [
    ("Lifeliner 1 · Amsterdam UMC", 52.2939, 4.9565),
    ("Lifeliner 2 · Rotterdam Airport", 51.9569, 4.4372),
    ("Lifeliner 3 · Volkel", 51.6564, 5.7086),
    ("Lifeliner 4 · Groningen Airport Eelde", 53.1197, 6.5794),
];

/// Steunpuntenlaag: tekent de 4 Lifeliner-bases (`H`) en de unieke brandweer-/ambulanceposten uit de meldingen.
pub struct Steunpunten {
    pub posten: Vec<(String, Position)>,
}

impl Plugin for Steunpunten {
    fn run(self: Box<Self>, ui: &mut egui::Ui, response: &egui::Response, projector: &Projector, memory: &MapMemory) {
        let painter = ui.painter().with_clip_rect(response.rect);
        let muis = response.hover_pos();
        let zoom = memory.zoom();

        // Posten uit de meldingen (kleine donkere vierkantjes, pas label bij hover of diepe zoom)
        for (naam, pos) in &self.posten {
            let p = projector.project(*pos).to_pos2();
            if !response.rect.expand(16.0).contains(p) {
                continue;
            }
            let r = egui::Rect::from_center_size(p, egui::vec2(7.0, 7.0));
            painter.rect(r, 1.5, Color32::from_rgb(45, 70, 100), Stroke::new(1.0, Color32::WHITE), egui::StrokeKind::Inside);
            if zoom >= 12.5 || muis.is_some_and(|mu| mu.distance(p) < 8.0) {
                let g = painter.layout_no_wrap(format!("Post {naam}"), egui::FontId::proportional(10.5), Color32::WHITE);
                let lp = p + egui::vec2(7.0, -7.0);
                painter.rect_filled(egui::Rect::from_min_size(lp, g.size()).expand(2.0), 3.0, Color32::from_black_alpha(180));
                painter.galley(lp, g, Color32::WHITE);
            }
        }

        // MMT-/Lifeliner-bases als opvallende H-markering
        for (naam, lat, lon) in MMT_BASES {
            let p = projector.project(lon_lat(lon, lat)).to_pos2();
            if !response.rect.expand(24.0).contains(p) {
                continue;
            }
            let r = 10.5;
            painter.circle(p, r, Color32::from_rgb(20, 90, 170), Stroke::new(2.0, Color32::WHITE));
            painter.text(p, egui::Align2::CENTER_CENTER, "H", egui::FontId::proportional(12.5), Color32::WHITE);
            if zoom >= 9.5 || muis.is_some_and(|mu| mu.distance(p) < r + 4.0) {
                let g = painter.layout_no_wrap(naam.to_string(), egui::FontId::proportional(11.0), Color32::WHITE);
                let lp = p + egui::vec2(r + 4.0, -7.0);
                painter.rect_filled(egui::Rect::from_min_size(lp, g.size()).expand(2.0), 3.0, Color32::from_black_alpha(185));
                painter.galley(lp, g, Color32::WHITE);
            }
        }
    }
}

const AQ_N: usize = 6;
const AQ_LAT_MIN: f64 = 50.85;
const AQ_LAT_MAX: f64 = 53.45;
const AQ_LON_MIN: f64 = 3.45;
const AQ_LON_MAX: f64 = 7.05;

#[derive(Debug, Clone, Copy)]
pub struct LuchtPunt {
    pub lat: f64,
    pub lon: f64,
    pub eaqi: f32,
    pub pm25: f32,
    pub pm10: f32,
    pub no2: f32,
}

#[derive(Debug, Clone)]
pub struct LuchtVeld {
    pub punten: Vec<LuchtPunt>,
}

#[derive(Debug, Deserialize)]
struct AqItem {
    #[serde(default)]
    current: AqCurrent,
}

#[derive(Debug, Default, Deserialize)]
struct AqCurrent {
    #[serde(default)]
    european_aqi: f32,
    #[serde(default)]
    pm2_5: f32,
    #[serde(default)]
    pm10: f32,
    #[serde(default)]
    nitrogen_dioxide: f32,
}

pub fn aq_url() -> String {
    let mut lats = Vec::with_capacity(AQ_N * AQ_N);
    let mut lons = Vec::with_capacity(AQ_N * AQ_N);
    for r in 0..AQ_N {
        let lat = AQ_LAT_MIN + (AQ_LAT_MAX - AQ_LAT_MIN) * r as f64 / (AQ_N - 1) as f64;
        for c in 0..AQ_N {
            let lon = AQ_LON_MIN + (AQ_LON_MAX - AQ_LON_MIN) * c as f64 / (AQ_N - 1) as f64;
            lats.push(format!("{lat:.2}"));
            lons.push(format!("{lon:.2}"));
        }
    }
    format!(
        "https://air-quality-api.open-meteo.com/v1/air-quality?latitude={}&longitude={}&current=pm2_5,pm10,nitrogen_dioxide,european_aqi",
        lats.join(","),
        lons.join(",")
    )
}

pub fn parse_aq(body: &[u8]) -> Result<LuchtVeld, String> {
    let items: Vec<AqItem> = serde_json::from_slice(body).map_err(|e| format!("luchtkwaliteit JSON: {e}"))?;
    if items.len() != AQ_N * AQ_N {
        return Err(format!("verwacht {} AQ-punten, kreeg {}", AQ_N * AQ_N, items.len()));
    }
    let mut punten = Vec::with_capacity(items.len());
    for (i, it) in items.into_iter().enumerate() {
        let r = i / AQ_N;
        let c = i % AQ_N;
        let lat = AQ_LAT_MIN + (AQ_LAT_MAX - AQ_LAT_MIN) * r as f64 / (AQ_N - 1) as f64;
        let lon = AQ_LON_MIN + (AQ_LON_MAX - AQ_LON_MIN) * c as f64 / (AQ_N - 1) as f64;
        punten.push(LuchtPunt {
            lat,
            lon,
            eaqi: it.current.european_aqi,
            pm25: it.current.pm2_5,
            pm10: it.current.pm10,
            no2: it.current.nitrogen_dioxide,
        });
    }
    Ok(LuchtVeld { punten })
}

pub fn eaqi_kleur(eaqi: f32) -> Color32 {
    if eaqi <= 20.0 {
        Color32::from_rgb(60, 195, 130)
    } else if eaqi <= 40.0 {
        Color32::from_rgb(135, 205, 85)
    } else if eaqi <= 60.0 {
        Color32::from_rgb(240, 205, 50)
    } else if eaqi <= 80.0 {
        Color32::from_rgb(240, 120, 45)
    } else {
        Color32::from_rgb(215, 45, 70)
    }
}

pub struct LuchtkwaliteitLaag {
    pub veld: Option<LuchtVeld>,
}

impl Plugin for LuchtkwaliteitLaag {
    fn run(self: Box<Self>, ui: &mut egui::Ui, response: &egui::Response, projector: &Projector, _memory: &MapMemory) {
        let Some(veld) = self.veld else { return };
        let painter = ui.painter().with_clip_rect(response.rect);
        let muis = response.hover_pos();
        let mut beste: Option<(f32, &LuchtPunt)> = None;
        for pt in &veld.punten {
            let p = projector.project(lon_lat(pt.lon, pt.lat)).to_pos2();
            if !response.rect.expand(80.0).contains(p) {
                continue;
            }
            let naast = projector.project(lon_lat(pt.lon + 0.36, pt.lat)).to_pos2();
            let rad = p.distance(naast).clamp(16.0, 220.0);
            let k = eaqi_kleur(pt.eaqi);
            painter.circle_filled(p, rad, Color32::from_rgba_unmultiplied(k.r(), k.g(), k.b(), 60));
            if let Some(mu) = muis {
                let d = mu.distance(p);
                if d < rad && beste.is_none_or(|(bd, _)| d < bd) {
                    beste = Some((d, pt));
                }
            }
        }
        if let Some((_, pt)) = beste {
            let tekst = format!("AQI {:.0} · PM2.5 {:.1} · PM10 {:.1} · NO₂ {:.1} µg/m³ (Open-Meteo)", pt.eaqi, pt.pm25, pt.pm10, pt.no2);
            let g = painter.layout_no_wrap(tekst, egui::FontId::proportional(11.0), Color32::WHITE);
            let pos = response.rect.left_bottom() + egui::vec2(8.0, -(g.size().y + 14.0));
            painter.rect_filled(egui::Rect::from_min_size(pos, g.size()).expand(5.0), 5.0, Color32::from_black_alpha(185));
            painter.galley(pos, g, Color32::WHITE);
        }
    }
}

/// Verkeerspunt uit `/api/verkeer` (ANWB publieke feed, gecachet op de server).
#[derive(Debug, Clone, Deserialize)]
pub struct VerkeerPunt {
    pub weg: String,
    pub categorie: String,
    #[serde(default)]
    pub van: String,
    #[serde(default)]
    pub naar: String,
    #[serde(default)]
    pub afstand_m: u64,
    #[serde(default)]
    pub vertraging_s: u64,
    #[serde(default)]
    pub reden: String,
    pub lat: f64,
    pub lon: f64,
    #[serde(default)]
    pub tot_lat: Option<f64>,
    #[serde(default)]
    pub tot_lon: Option<f64>,
    #[serde(default)]
    pub punten: Vec<[f64; 2]>,
}

/// Verkeerslaag: files (rood/oranje lijn langs de weg-polyline) en wegwerkzaamheden (amber stip) met hover-tooltip.
pub struct VerkeerLaag {
    pub punten: Vec<VerkeerPunt>,
}

impl Plugin for VerkeerLaag {
    fn run(self: Box<Self>, ui: &mut egui::Ui, response: &egui::Response, projector: &Projector, _memory: &MapMemory) {
        if self.punten.is_empty() {
            return;
        }
        let painter = ui.painter().with_clip_rect(response.rect);
        let muis = response.hover_pos();
        let mut tip: Option<String> = None;
        for v in &self.punten {
            let p1 = projector.project(lon_lat(v.lon, v.lat)).to_pos2();
            if !response.rect.expand(80.0).contains(p1) && v.punten.is_empty() {
                continue;
            }
            let is_jam = v.categorie == "jams";
            let kleur = if is_jam {
                if v.vertraging_s >= 600 { Color32::from_rgb(220, 45, 50) } else { Color32::from_rgb(245, 130, 35) }
            } else {
                Color32::from_rgb(235, 185, 40)
            };
            let dikte = if is_jam { 4.0 } else { 2.5 };
            if v.punten.len() >= 2 {
                let lijn: Vec<egui::Pos2> = v.punten.iter().map(|&[lat, lon]| projector.project(lon_lat(lon, lat)).to_pos2()).collect();
                painter.add(egui::Shape::line(lijn, Stroke::new(dikte, kleur)));
            } else if let (Some(tl), Some(to)) = (v.tot_lat, v.tot_lon) {
                let p2 = projector.project(lon_lat(to, tl)).to_pos2();
                painter.line_segment([p1, p2], Stroke::new(dikte, kleur));
            }
            painter.circle(p1, if is_jam { 4.5 } else { 3.5 }, kleur, Stroke::new(1.0, Color32::from_black_alpha(180)));
            if tip.is_none() && muis.is_some_and(|mu| mu.distance(p1) < 10.0) {
                let km = v.afstand_m as f32 / 1000.0;
                let min = (v.vertraging_s as f32 / 60.0).round() as u32;
                let soort = if is_jam { "file" } else { "werkzaamheden" };
                tip = Some(format!("{} ({soort}) {} → {}\n{km:.1} km · +{min} min — {}", v.weg, v.van, v.naar, v.reden));
            }
        }
        if let Some(t) = tip {
            response.clone().on_hover_text_at_pointer(t);
        }
    }
}

/// KNMI weerwaarschuwing uit `/api/waarschuwingen` (polygonen code geel/oranje/rood).
#[derive(Debug, Clone, Deserialize)]
pub struct Waarschuwing {
    pub kleur: String,
    pub fenomeen: String,
    pub gebied: String,
    #[serde(default)]
    pub tekst: String,
    pub ringen: Vec<Vec<[f64; 2]>>,
}

pub struct WaarschuwingenLaag {
    pub lijst: Vec<Waarschuwing>,
}

impl Plugin for WaarschuwingenLaag {
    fn run(self: Box<Self>, ui: &mut egui::Ui, response: &egui::Response, projector: &Projector, _memory: &MapMemory) {
        if self.lijst.is_empty() {
            return;
        }
        let painter = ui.painter().with_clip_rect(response.rect);
        for w in &self.lijst {
            let (fill, rand) = match w.kleur.as_str() {
                "red" => (Color32::from_rgba_unmultiplied(220, 40, 40, 55), Color32::from_rgba_unmultiplied(220, 40, 40, 180)),
                "orange" => (Color32::from_rgba_unmultiplied(245, 135, 30, 50), Color32::from_rgba_unmultiplied(245, 135, 30, 175)),
                _ => (Color32::from_rgba_unmultiplied(245, 210, 40, 45), Color32::from_rgba_unmultiplied(215, 175, 20, 165)),
            };
            for ring in &w.ringen {
                let pts: Vec<egui::Pos2> = ring.iter().map(|&[lat, lon]| projector.project(lon_lat(lon, lat)).to_pos2()).collect();
                if pts.len() >= 3 {
                    painter.add(egui::Shape::convex_polygon(pts, fill, Stroke::new(1.5, rand)));
                }
            }
        }
        // Compacte samenvatting linksonder
        let samenv = self
            .lijst
            .iter()
            .take(3)
            .map(|w| format!("Code {} · {} ({})", w.kleur, w.fenomeen, w.gebied))
            .collect::<Vec<_>>()
            .join("\n");
        let g = painter.layout(samenv, egui::FontId::proportional(11.0), Color32::WHITE, 340.0);
        let pos = response.rect.left_bottom() + egui::vec2(8.0, -(g.size().y + 14.0));
        painter.rect_filled(egui::Rect::from_min_size(pos, g.size()).expand(5.0), 5.0, Color32::from_black_alpha(185));
        painter.galley(pos, g, Color32::WHITE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn aq_url_heeft_36_punten() {
        let u = aq_url();
        assert!(u.starts_with("https://air-quality-api.open-meteo.com/v1/air-quality?"));
        let lat_part = u.split("latitude=").nth(1).unwrap().split('&').next().unwrap();
        assert_eq!(lat_part.split(',').count(), AQ_N * AQ_N);
    }

    #[test]
    fn mmt_bases_in_nl() {
        assert_eq!(MMT_BASES.len(), 4);
        for (_, lat, lon) in MMT_BASES {
            assert!((50.7..=53.6).contains(&lat) && (3.3..=7.2).contains(&lon));
        }
    }
}
