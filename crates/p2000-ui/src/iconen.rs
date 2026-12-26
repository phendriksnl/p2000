//! Iconografie: één wit icoon per soort incident, op een pin in de kleur van de discipline.
//!
//! Bron: `crates/p2000-ui/iconen/*.svg` (24x24, wit, eigen ontwerp). `scripts/iconen.sh` zet ze om naar de atlas
//! `iconen.png` (8 per rij, 64 px per icoon, alfabetisch). Die wordt ingebakken, zodat web en Android hetzelfde tonen
//! zonder lettertypen of losse bestanden.

use egui::{pos2, vec2, Color32, Painter, Pos2, Rect, Shape, Stroke, TextureHandle};

/// Namen in de volgorde van de atlas (alfabetisch, zoals de bestandsnamen).
pub const ICONEN: [&str; 56] = [
    "alarm", "ambulance", "autovlam", "bliksem", "botsing", "brancard", "brug", "co", "contact", "dier", "druppel",
    "gebouw", "gevaar", "geweld", "golf", "grip", "hart", "heli", "herbezetting", "huisvlam", "kegel", "lift", "mast",
    "melder", "moersleutel", "nav-api", "nav-kaart", "nav-lopend", "nav-meldingen", "nav-query", "nav-stats",
    "nav-tabel", "oefening", "oog", "personen", "punt", "rook", "schild", "schip", "slot", "snel", "stank",
    "thema-donker", "thema-grijs", "thema-licht", "thema-systeem", "trein", "ui-deel", "ui-filter", "ui-kaartpin",
    "ui-regen", "ui-warmte", "ui-wind", "vergrootglas", "vlag", "vlam",
];
const PER_RIJ: usize = 8;
const ATLAS: &[u8] = include_bytes!("iconen.png");

/// Icoon bij een soort incident (`None` of onbekend: een stip).
pub fn naam_voor(soort: Option<&str>) -> &'static str {
    match soort.unwrap_or("") {
        "oefening" => "oefening",
        "traumaheli" => "heli",
        "reanimatie" => "hart",
        "woningbrand" => "huisvlam",
        "voertuigbrand" => "autovlam",
        "scheepsbrand" => "schip",
        "gebouwbrand" => "gebouw",
        "buitenbrand" | "brand" => "vlam",
        "brandmelding" => "melder",
        "brandgerucht" => "rook",
        "co" => "co",
        "gevaarlijke_stof" => "gevaar",
        "stank" => "stank",
        "dier" => "dier",
        "te_water" => "golf",
        "ongeval_spoor" => "trein",
        "ongeval_weg" | "ongeval" => "botsing",
        "verkeer" => "kegel",
        "geweld" => "geweld",
        "openbare_orde" => "schild",
        "alarm" => "alarm",
        "liftopsluiting" => "lift",
        "sluiting" => "slot",
        "wateroverlast" => "druppel",
        "nutsvoorziening" => "bliksem",
        "assistentie" => "personen",
        "nacontrole" => "vergrootglas",
        "dienstverlening" | "hulpverlening" => "moersleutel",
        "achtervolging" => "snel",
        "verdacht" => "oog",
        "opschaling" => "grip",
        "brug" => "brug",
        "herbezetting" => "herbezetting",
        "contact" => "contact",
        "besteld" => "brancard",
        "vws" => "vlag",
        "ambulancerit" => "ambulance",
        _ => "punt",
    }
}

/// Index in de atlas.
pub fn index(naam: &str) -> usize {
    ICONEN.binary_search(&naam).unwrap_or_else(|_| ICONEN.binary_search(&"punt").unwrap_or(0))
}

/// Index bij een soort incident.
pub fn voor(soort: Option<&str>) -> usize {
    index(naam_voor(soort))
}

fn uv(i: usize) -> Rect {
    let rijen = ICONEN.len().div_ceil(PER_RIJ);
    let (x, y) = ((i % PER_RIJ) as f32, (i / PER_RIJ) as f32);
    let (w, h) = (1.0 / PER_RIJ as f32, 1.0 / rijen as f32);
    Rect::from_min_size(pos2(x * w, y * h), vec2(w, h))
}

/// De atlas als textuur (één keer geladen, daarna uit het geheugen van egui).
pub fn textuur(ctx: &egui::Context) -> TextureHandle {
    let id = egui::Id::unique("p2000-iconen");
    if let Some(t) = ctx.data(|d| d.get_temp::<TextureHandle>(id)) {
        return t;
    }
    let beeld = match image::load_from_memory(ATLAS) {
        Ok(b) => b.to_rgba8(),
        Err(_) => image::RgbaImage::new(PER_RIJ as u32, 1),
    };
    let size = [beeld.width() as usize, beeld.height() as usize];
    let kleur = egui::ColorImage::from_rgba_unmultiplied(size, beeld.as_raw());
    let opties = egui::TextureOptions { mipmap_mode: Some(egui::TextureFilter::Linear), ..egui::TextureOptions::LINEAR };
    let t = ctx.load_texture("p2000-iconen", kleur, opties);
    ctx.data_mut(|d| d.insert_temp(id, t.clone()));
    t
}

/// Lichte achtergrond (ambulancegeel) krijgt een donker icoon, de rest een wit.
pub fn icoon_kleur(achtergrond: Color32) -> Color32 {
    let l = 0.299 * achtergrond.r() as f32 + 0.587 * achtergrond.g() as f32 + 0.114 * achtergrond.b() as f32;
    if l > 165.0 { Color32::from_rgb(30, 30, 30) } else { Color32::WHITE }
}

/// Icoon in een vierkant `rect`.
pub fn teken(painter: &Painter, tex: &TextureHandle, i: usize, rect: Rect, kleur: Color32) {
    painter.image(tex.id(), rect, uv(i), kleur);
}

/// Hoe een pin eruitziet.
pub struct Pin {
    pub kleur: Color32,
    pub icoon: usize,
    /// 0..1: hoe vers (gloed); 0 = geen gloed.
    pub vers: f32,
    pub geselecteerd: bool,
    /// 0..1: dekking (replay laat oude meldingen vervagen).
    pub dekking: f32,
}

/// Straal van de kop van een pin.
pub fn straal(geselecteerd: bool) -> f32 {
    if geselecteerd { 16.0 } else { 12.5 }
}

/// Midden van de kop van een pin waarvan de punt op `p` staat.
pub fn kop(p: Pos2, geselecteerd: bool) -> Pos2 {
    let r = straal(geselecteerd);
    p - vec2(0.0, r * 1.45)
}

/// Druppelvormige pin met de punt op `p`. De gloed staat stil (geen animatie: die liet de hele UI 20x per seconde
/// opnieuw tekenen, op een telefoon zonde van de accu); hij neemt af met de leeftijd.
pub fn pin(painter: &Painter, tex: &TextureHandle, p: Pos2, pin: &Pin) {
    let r = straal(pin.geselecteerd);
    let c = kop(p, pin.geselecteerd);
    let a = pin.dekking.clamp(0.0, 1.0);
    if pin.vers > 0.0 {
        let g = pin.vers * 0.6 * a;
        painter.circle_filled(c, r + 7.0, pin.kleur.gamma_multiply(g * 0.5));
        painter.circle_filled(c, r + 3.0, pin.kleur.gamma_multiply(g));
    }
    // Schaduw bij de punt
    painter.add(Shape::ellipse_filled(p + vec2(0.0, 1.0), vec2(r * 0.5, r * 0.18), Color32::from_black_alpha((70.0 * a) as u8)));
    // Druppel: boog over de bovenkant en twee raaklijnen naar de punt
    let d = c.distance(p);
    let hoek = (r / d).acos(); // hoek tussen as en raakpunt, vanuit het midden
    let mut punten = Vec::with_capacity(34);
    let begin = std::f32::consts::FRAC_PI_2 + hoek; // rechts-onder, met de klok tegen (y omlaag)
    let eind = std::f32::consts::FRAC_PI_2 - hoek + std::f32::consts::TAU;
    for k in 0..=32 {
        let t = begin + (eind - begin) * k as f32 / 32.0;
        punten.push(c + vec2(t.cos(), t.sin()) * r);
    }
    punten.push(p);
    // Donkere rand (leesbaar op de lichte kaart), geselecteerd: dikke witte rand met een donkere omlijning
    if pin.geselecteerd {
        painter.add(Shape::convex_polygon(punten.clone(), Color32::TRANSPARENT, Stroke::new(5.0, Color32::from_black_alpha(160))));
    }
    let rand = if pin.geselecteerd { Stroke::new(3.0, Color32::WHITE) } else { Stroke::new(1.3, Color32::from_black_alpha((170.0 * a) as u8)) };
    painter.add(Shape::convex_polygon(punten, pin.kleur.gamma_multiply(a), rand));
    let s = r * 1.25;
    teken(painter, tex, pin.icoon, Rect::from_center_size(c, vec2(s, s)), icoon_kleur(pin.kleur).gamma_multiply(a));
}

/// Cluster: donkere schijf met het aantal en een ring die per discipline verdeeld is (`aandelen`: kleur, aantal).
pub fn cluster(painter: &Painter, c: Pos2, aandelen: &[(Color32, usize)], vers: f32) {
    let n: usize = aandelen.iter().map(|a| a.1).sum();
    let r = 13.0 + (n as f32).ln().max(0.0) * 3.0;
    if vers > 0.0 {
        let kleur = aandelen.iter().max_by_key(|a| a.1).map_or(Color32::WHITE, |a| a.0);
        painter.circle_filled(c, r + 6.0, kleur.gamma_multiply(vers * 0.35));
    }
    painter.circle_filled(c, r, Color32::from_rgb(24, 24, 28));
    // Ring in stukken, beginnend bovenaan
    let mut hoek = -std::f32::consts::FRAC_PI_2;
    for (kleur, aantal) in aandelen {
        let stuk = std::f32::consts::TAU * *aantal as f32 / n.max(1) as f32;
        let stappen = ((stuk / 0.15).ceil() as usize).max(2);
        let boog: Vec<Pos2> = (0..=stappen)
            .map(|k| {
                let t = hoek + stuk * k as f32 / stappen as f32;
                c + vec2(t.cos(), t.sin()) * (r - 2.0)
            })
            .collect();
        painter.add(Shape::line(boog, Stroke::new(4.0, *kleur)));
        hoek += stuk;
    }
    let tekst = if n > 999 { format!("{}k", n / 1000) } else { n.to_string() };
    painter.text(c, egui::Align2::CENTER_CENTER, tekst, egui::FontId::proportional(if n > 99 { 11.0 } else { 13.0 }), Color32::WHITE);
}

/// Klein rond icoon in de tekstregel (lijst, legenda).
pub fn klein(ui: &mut egui::Ui, soort: Option<&str>, kleur: Color32, maat: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(maat, maat), egui::Sense::hover());
    let tex = textuur(ui.ctx());
    let painter = ui.painter();
    painter.circle_filled(rect.center(), maat / 2.0, kleur);
    teken(painter, &tex, voor(soort), rect.shrink(maat * 0.18), icoon_kleur(kleur));
    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atlas_klopt_met_bronnen() {
        let mut gesorteerd = ICONEN;
        gesorteerd.sort();
        assert_eq!(gesorteerd, ICONEN, "ICONEN moet alfabetisch zijn (volgorde van de atlas)");
        let map = concat!(env!("CARGO_MANIFEST_DIR"), "/iconen");
        let mut bestanden: Vec<String> = std::fs::read_dir(map)
            .unwrap()
            .filter_map(|e| e.ok()?.file_name().to_str()?.strip_suffix(".svg").map(str::to_string))
            .collect();
        bestanden.sort();
        assert_eq!(bestanden, ICONEN, "iconen/*.svg en ICONEN lopen uiteen; draai scripts/iconen.sh");
        let beeld = image::load_from_memory(ATLAS).unwrap();
        assert_eq!(beeld.width(), 64 * PER_RIJ as u32);
        assert_eq!(beeld.height(), 64 * ICONEN.len().div_ceil(PER_RIJ) as u32);
    }

    #[test]
    fn elke_soort_een_eigen_icoon() {
        for (code, _) in p2000_model::incident::soorten() {
            assert_ne!(naam_voor(Some(code)), "punt", "{code} heeft geen icoon");
        }
        assert_eq!(naam_voor(None), "punt");
        assert_eq!(index("vlam"), ICONEN.len() - 1);
        // Elk icoon in de atlas wordt gebruikt (behalve de stip, mast en UI-iconen voor navigatie/thema/knoppen)
        for i in ICONEN {
            let ui_icoon = i == "punt" || i == "mast" || i.starts_with("nav-") || i.starts_with("thema-") || i.starts_with("ui-");
            assert!(ui_icoon || p2000_model::incident::soorten().any(|(c, _)| naam_voor(Some(c)) == i), "{i} ongebruikt");
        }
    }
}
