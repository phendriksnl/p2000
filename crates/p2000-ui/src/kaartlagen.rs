//! Kaartlaag met veiligheidsregio's of provincies: gekleurde vlakken, grenzen en namen (aan/uit op de kaart).
//! Grenzen uit [`crate::grenzen_data`] (scripts/grenzen.py).

use std::sync::OnceLock;

use egui::{Align2, Color32, FontId, Mesh, Pos2, Shape, Stroke};
use p2000_model::regio;
use serde::{Deserialize, Serialize};
use walkers::{lon_lat, MapMemory, Plugin, Projector};

use p2000_model::grenzen::{Gebied, PROVINCIES, REGIOS};

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Laag {
    #[default]
    Uit,
    Regios,
    Provincies,
}

impl Laag {
    pub const ALLE: [(Laag, &'static str); 3] = [(Laag::Uit, "geen"), (Laag::Regios, "regio's"), (Laag::Provincies, "provincies")];
}

/// Per gebied, per vlak: driehoeken als indices in de ringen achter elkaar (buitengrens, dan de gaten).
type Driehoeken = Vec<Vec<Vec<u32>>>;

fn driehoeken(gebieden: &[Gebied]) -> Driehoeken {
    gebieden.iter().map(|g| g.vlakken.iter().map(|v| earcut(v)).collect()).collect()
}

/// Triangulatie met gaten (Mapbox earcut); ook goed bij grenzen die zichzelf raken (Noord-Holland).
fn earcut(vlak: &[&[[f64; 2]]]) -> Vec<u32> {
    let mut data = Vec::new();
    let mut gaten = Vec::new();
    for (i, ring) in vlak.iter().enumerate() {
        if i > 0 {
            gaten.push(data.len() / 2);
        }
        for p in *ring {
            data.extend_from_slice(p);
        }
    }
    earcutr::earcut(&data, &gaten, 2).unwrap_or_default().into_iter().map(|i| i as u32).collect()
}

/// Goed van elkaar te onderscheiden kleuren (gulden-snedestappen over het kleurenwiel).
pub fn kleur(i: usize) -> Color32 {
    let h = (i as f32 * 0.618_034).fract();
    egui::ecolor::Hsva::new(h, 0.7, 0.85, 1.0).into()
}

pub struct Grenzen {
    pub laag: Laag,
    /// Regio's uit het filter: sterker kleuren, de rest vager.
    pub nadruk: Vec<u8>,
}

impl Plugin for Grenzen {
    fn run(self: Box<Self>, ui: &mut egui::Ui, _: &egui::Response, projector: &Projector, memory: &MapMemory) {
        static R: OnceLock<Driehoeken> = OnceLock::new();
        static P: OnceLock<Driehoeken> = OnceLock::new();
        let (gebieden, tri) = match self.laag {
            Laag::Uit => return,
            Laag::Regios => (REGIOS, R.get_or_init(|| driehoeken(REGIOS))),
            Laag::Provincies => (PROVINCIES, P.get_or_init(|| driehoeken(PROVINCIES))),
        };
        let nadruk = if self.laag == Laag::Regios { self.nadruk.as_slice() } else { &[] };
        let painter = ui.painter();
        let punt = |p: &[f64; 2]| projector.project(lon_lat(p[0], p[1])).to_pos2();
        for (i, (g, tri)) in gebieden.iter().zip(tri).enumerate() {
            let k = kleur(i);
            let sterk = nadruk.contains(&g.nummer);
            let vulling = match (nadruk.is_empty(), sterk) {
                (true, _) => 45,
                (false, true) => 95,
                (false, false) => 12,
            };
            for (vlak, tri) in g.vlakken.iter().zip(tri) {
                let mut mesh = Mesh::default();
                for p in vlak.iter().flat_map(|r| r.iter()) {
                    mesh.colored_vertex(punt(p), Color32::from_rgba_unmultiplied(k.r(), k.g(), k.b(), vulling));
                }
                mesh.indices.clone_from(tri);
                painter.add(Shape::mesh(mesh));
                for ring in *vlak {
                    let lijn: Vec<Pos2> = ring.iter().map(punt).collect();
                    painter.add(Shape::closed_line(lijn, Stroke::new(if sterk { 2.5 } else { 1.2 }, k.gamma_multiply(0.9))));
                }
            }
        }
        // Namen vanaf provincieniveau; bij regio's iets later (ze liggen dichter op elkaar)
        if memory.zoom() >= if self.laag == Laag::Regios { 7.5 } else { 6.5 } {
            for g in gebieden {
                let naam = if self.laag == Laag::Regios { regio::naam(g.nummer) } else { g.naam };
                let p = punt(&g.label);
                let font = FontId::proportional(12.0);
                painter.text(p + egui::vec2(1.0, 1.0), Align2::CENTER_CENTER, naam, font.clone(), Color32::from_black_alpha(200));
                painter.text(p, Align2::CENTER_CENTER, naam, font, Color32::WHITE);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Oppervlak van de driehoeken = oppervlak van het vlak (buitengrens min gaten), voor alle gebieden.
    #[test]
    fn vullen_klopt() {
        let kruis = |a: [f64; 2], b: [f64; 2], c: [f64; 2]| (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        let ring = |r: &[[f64; 2]]| (0..r.len()).map(|i| kruis([0.0, 0.0], r[i], r[(i + 1) % r.len()])).sum::<f64>().abs() / 2.0;
        for gebieden in [REGIOS, PROVINCIES] {
            for (g, tri) in gebieden.iter().zip(driehoeken(gebieden)) {
                for (v, t) in g.vlakken.iter().zip(tri) {
                    let p: Vec<[f64; 2]> = v.iter().flat_map(|r| r.iter().copied()).collect();
                    let som: f64 = t.chunks(3).map(|c| kruis(p[c[0] as usize], p[c[1] as usize], p[c[2] as usize]).abs() / 2.0).sum();
                    let netto = ring(v[0]) - v[1..].iter().map(|r| ring(r)).sum::<f64>();
                    assert!(netto < 1e-6 || (som - netto).abs() / netto < 0.01, "{}: {netto} vs {som}", g.naam);
                }
            }
        }
    }
}
