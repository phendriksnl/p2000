//! Replay op de kaart: alle meldingen van één dag (met de filters van de lijst) in de tijd afspelen.
//! Laden gebeurt in `App` (pagina's van 1000 via `/api/meldingen?na=&voor=`); hier de toestand en bediening.

use chrono::{DateTime, Datelike, Duration, Local, NaiveDate, TimeZone, Utc};
use egui::RichText;
use p2000_model::api::Melding;

/// Maximaal per verzoek (`/api/meldingen` staat 1000 toe).
pub const PAGINA: u32 = 1000;
/// Meldingen worden 90 dagen bewaard.
const DAGEN_TERUG: i64 = 90;
const DAG_S: f64 = 86_400.0;

const SNELHEDEN: [(f64, &str); 5] = [(60.0, "1 min/s"), (300.0, "5 min/s"), (900.0, "15 min/s"), (1800.0, "30 min/s"), (3600.0, "1 uur/s")];
const VENSTERS: [(f64, &str); 4] = [(900.0, "15 min"), (1800.0, "30 min"), (3600.0, "1 uur"), (DAG_S, "hele dag")];

pub struct Replay {
    pub aan: bool,
    pub datum: NaiveDate,
    /// Meldingen van de dag, oplopend in tijd (na het laden), met seconden sinds 00:00 lokale tijd.
    pub meldingen: Vec<(f64, Melding)>,
    pub laden: bool,
    pub generatie: u64,
    pub fout: Option<String>,
    /// Opnieuw laden bij de volgende frame (andere datum of filter).
    pub herladen: bool,
    /// Afspeeltijd in seconden sinds 00:00.
    pub t: f64,
    pub speelt: bool,
    snelheid: f64,
    /// Zo lang blijft een melding zichtbaar (vervagend), in seconden.
    venster: f64,
}

impl Default for Replay {
    fn default() -> Self {
        Self {
            aan: false,
            datum: Local::now().date_naive() - Duration::days(1),
            meldingen: Vec::new(),
            laden: false,
            generatie: 0,
            fout: None,
            herladen: true,
            t: 0.0,
            speelt: false,
            snelheid: 900.0,
            venster: 1800.0,
        }
    }
}

/// Begin van een dag in lokale tijd, als UTC.
fn begin(d: NaiveDate) -> DateTime<Utc> {
    let middernacht = d.and_hms_opt(0, 0, 0).unwrap_or_default();
    Local.from_local_datetime(&middernacht).earliest().map_or_else(|| middernacht.and_utc(), |t| t.with_timezone(&Utc))
}

fn dagnaam(d: NaiveDate) -> String {
    const DAGEN: [&str; 7] = ["ma", "di", "wo", "do", "vr", "za", "zo"];
    const MAANDEN: [&str; 12] = ["jan", "feb", "mrt", "apr", "mei", "jun", "jul", "aug", "sep", "okt", "nov", "dec"];
    let vandaag = Local::now().date_naive();
    let rel = match (vandaag - d).num_days() {
        0 => " (vandaag)",
        1 => " (gisteren)",
        _ => "",
    };
    format!("{} {} {} {}{rel}", DAGEN[d.weekday().num_days_from_monday() as usize], d.day(), MAANDEN[d.month0() as usize], d.year())
}

fn klok(t: f64) -> String {
    let m = (t / 60.0) as u32;
    format!("{:02}:{:02}", (m / 60).min(24), m % 60)
}

impl Replay {
    /// `na` en `voor` (RFC 3339, UTC) van de gekozen dag.
    pub fn periode(&self) -> (String, String) {
        (begin(self.datum).to_rfc3339(), begin(self.datum + Duration::days(1)).to_rfc3339())
    }

    pub fn begin_laden(&mut self) -> u64 {
        self.generatie += 1;
        self.meldingen.clear();
        self.laden = true;
        self.herladen = false;
        self.fout = None;
        self.generatie
    }

    /// Een pagina erbij (nieuwste eerst, zoals de API ze geeft). `true` als er nog een pagina moet komen.
    pub fn pagina(&mut self, v: Vec<Melding>) -> bool {
        let vol = v.len() >= PAGINA as usize;
        let b = begin(self.datum);
        for m in v {
            let s = DateTime::parse_from_rfc3339(&m.tijd).map_or(0.0, |t| (t.with_timezone(&Utc) - b).num_milliseconds() as f64 / 1000.0);
            self.meldingen.push((s, m));
        }
        if !vol {
            self.meldingen.sort_by(|a, b| a.0.total_cmp(&b.0));
            self.laden = false;
        }
        vol
    }

    /// Laatste melding van de pagina (om de volgende op te halen).
    pub fn laatste_tijd(&self) -> Option<String> {
        self.meldingen.last().map(|m| m.1.tijd.clone())
    }

    /// Zichtbaar op tijdstip `t`: melding met hoe vers hij is (1 = net, 0 = bijna weg).
    pub fn zichtbaar(&self) -> impl Iterator<Item = (&Melding, f32)> {
        let (t, venster) = (self.t, self.venster);
        let tot = self.meldingen.partition_point(|m| m.0 <= t);
        self.meldingen[..tot]
            .iter()
            .rev()
            .take_while(move |m| t - m.0 < venster)
            .map(move |(s, m)| (m, (1.0 - (t - s) / venster) as f32))
    }

    /// Meldingen vanaf de afspeeltijd (eerst wat komt), voor het opzoeken van adressen.
    pub fn komend(&self) -> impl Iterator<Item = &Melding> {
        let i = self.meldingen.partition_point(|m| m.0 < self.t - self.venster);
        self.meldingen[i..].iter().chain(&self.meldingen[..i]).map(|m| &m.1)
    }

    /// Tijd vooruit tijdens afspelen.
    pub fn stap(&mut self, dt: f64) {
        if self.speelt {
            self.t += dt * self.snelheid;
            if self.t >= DAG_S {
                self.t = DAG_S;
                self.speelt = false;
            }
        }
    }

    /// Bedieningsbalk: datum, afspelen, snelheid, zichtbaarheid en tijdlijn.
    pub fn bediening(&mut self, ui: &mut egui::Ui, zonder_adres: usize) {
        let vandaag = Local::now().date_naive();
        ui.horizontal_wrapped(|ui| {
            let oud = self.datum;
            if ui.small_button("◀").on_hover_text("dag eerder").clicked() && (vandaag - self.datum).num_days() < DAGEN_TERUG {
                self.datum -= Duration::days(1);
            }
            egui::ComboBox::from_id_salt("replay-datum").selected_text(dagnaam(self.datum)).height(320.0).show_ui(ui, |ui| {
                for n in 0..=DAGEN_TERUG {
                    let d = vandaag - Duration::days(n);
                    ui.selectable_value(&mut self.datum, d, dagnaam(d));
                }
            });
            if ui.small_button("▶").on_hover_text("dag later").clicked() && self.datum < vandaag {
                self.datum += Duration::days(1);
            }
            if self.datum != oud {
                self.herladen = true;
                self.t = 0.0;
            }
            ui.separator();
            if ui.button(if self.speelt { "⏸" } else { "▶ afspelen" }).clicked() {
                if !self.speelt && self.t >= DAG_S {
                    self.t = 0.0;
                }
                self.speelt = !self.speelt;
            }
            egui::ComboBox::from_id_salt("replay-snelheid")
                .selected_text(SNELHEDEN.iter().find(|s| s.0 == self.snelheid).map_or("", |s| s.1))
                .show_ui(ui, |ui| {
                    for (s, naam) in SNELHEDEN {
                        ui.selectable_value(&mut self.snelheid, s, naam);
                    }
                })
                .response
                .on_hover_text("afspeelsnelheid");
            ui.label("zichtbaar:");
            egui::ComboBox::from_id_salt("replay-venster")
                .selected_text(VENSTERS.iter().find(|v| v.0 == self.venster).map_or("", |v| v.1))
                .show_ui(ui, |ui| {
                    for (v, naam) in VENSTERS {
                        ui.selectable_value(&mut self.venster, v, naam);
                    }
                })
                .response
                .on_hover_text("hoe lang een melding op de kaart blijft (vervagend)");
        });
        ui.horizontal(|ui| {
            ui.label(RichText::new(klok(self.t)).monospace().size(20.0).strong());
            ui.spacing_mut().slider_width = (ui.available_width() - 12.0).max(120.0);
            let r = ui.add(egui::Slider::new(&mut self.t, 0.0..=DAG_S).show_value(false).custom_formatter(|v, _| klok(v)));
            if r.dragged() {
                self.speelt = false;
            }
        });
        let nu = self.zichtbaar().count();
        let tekst = if self.laden {
            format!("laden… {} meldingen", self.meldingen.len())
        } else if let Some(f) = &self.fout {
            format!("fout: {f}")
        } else {
            format!("{nu} op dit moment · {} deze dag (met de filters) · {zonder_adres} zonder adres", self.meldingen.len())
        };
        ui.horizontal(|ui| {
            if self.laden {
                ui.spinner();
            }
            ui.label(RichText::new(tekst).small().weak());
        });
    }

    /// Lopende lijst: de laatste meldingen rond de afspeeltijd.
    pub fn ticker(&self, ui: &mut egui::Ui, kleur: impl Fn(&str) -> egui::Color32) {
        for (m, vers) in self.zichtbaar().take(6) {
            let tijd = DateTime::parse_from_rfc3339(&m.tijd).map_or(String::new(), |t| t.with_timezone(&Local).format("%H:%M").to_string());
            let tekst: String = m.tekst.chars().take(70).collect();
            let k = crate::app::leesbaar(ui, kleur(&m.discipline)).gamma_multiply(0.4 + 0.6 * vers);
            ui.label(RichText::new(format!("{tijd}  {tekst}")).small().color(k));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn klok_en_dag() {
        assert_eq!(klok(0.0), "00:00");
        assert_eq!(klok(3_661.0), "01:01");
        assert_eq!(klok(DAG_S), "24:00");
        let d = NaiveDate::from_ymd_opt(2026, 11, 3).unwrap();
        assert!(dagnaam(d).starts_with("di 3 nov 2026"));
    }
}
