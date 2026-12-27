//! Tab "Builder": query's samenklikken (filters in EN/OF-groepen, kolommen, groeperen + tellen, sorteren),
//! uitvoeren via `POST /api/builder`, resultaat als tabel of grafiek, en dezelfde query exporteren als
//! API-, CSV- of RSS-link (`q=`, zie `p2000_model::vraag`) of als SurrealQL naar de SurrealQL-modus van dezelfde tab.

use std::sync::mpsc::Sender;

use egui::{Color32, RichText};
use p2000_model::vraag::{
    self, letterlijk, operatoren, waarde_als_tekst, waarde_uit_tekst, Aggregaat, Functie, Groep, Op, Regel, Soort, Sortering,
    Voorwaarde, Vraag, VELDEN,
};
use serde_json::Value;

use crate::app::Inbox;
use crate::geo;

/// Bewerkbare kopie van een voorwaarde: de waarde als tekst, zodat halve invoer ("13, ") niet verdwijnt.
#[derive(Clone)]
struct BRegel {
    veld: String,
    op: Op,
    tekst: String,
}

#[derive(Clone)]
enum BKnoop {
    Regel(BRegel),
    Groep(BGroep),
}

#[derive(Clone, Default)]
struct BGroep {
    of: bool,
    niet: bool,
    regels: Vec<BKnoop>,
}

impl BGroep {
    fn van(g: &Groep) -> Self {
        BGroep {
            of: g.of,
            niet: g.niet,
            regels: g
                .regels
                .iter()
                .map(|r| match r {
                    Regel::Voorwaarde(v) => BKnoop::Regel(BRegel { veld: v.veld.clone(), op: v.op, tekst: waarde_als_tekst(&v.waarde) }),
                    Regel::Groep(g) => BKnoop::Groep(BGroep::van(g)),
                })
                .collect(),
        }
    }

    fn naar(&self) -> Groep {
        Groep {
            of: self.of,
            niet: self.niet,
            regels: self
                .regels
                .iter()
                .map(|k| match k {
                    BKnoop::Regel(r) => {
                        let soort = vraag::veld(&r.veld).map_or(Soort::Tekst, |v| v.soort);
                        Regel::Voorwaarde(Voorwaarde { veld: r.veld.clone(), op: r.op, waarde: waarde_uit_tekst(soort, r.op, &r.tekst) })
                    }
                    BKnoop::Groep(g) => Regel::Groep(g.naar()),
                })
                .collect(),
        }
    }
}

/// Voorbeelden in het menu (naam, JSON).
const VOORBEELDEN: &[(&str, &str)] = &[
    (
        "MMT Uithoorn/Amstelveen of traumaheli Ouderkerk",
        r#"{"filter":{"regels":[{"veld":"tijd","op":"laatste_uren","waarde":168},{"of":true,"regels":[{"regels":[{"veld":"zoek","op":"zoek","waarde":"mmt"},{"veld":"woonplaats","op":"in","waarde":["uithoorn","amstelveen"]}]},{"regels":[{"veld":"eenheden","op":"bevat","waarde":"traumaheli"},{"veld":"tekst","op":"bevat","waarde":"ouderkerk"}]}]}]},"kolommen":["tijd","discipline","prio","tekst","woonplaats"]}"#,
    ),
    (
        "Meldingen per discipline (24 u)",
        r#"{"filter":{"regels":[{"veld":"tijd","op":"laatste_uren","waarde":24}]},"groepeer":["discipline"]}"#,
    ),
    (
        "Drukste uren deze week",
        r#"{"filter":{"regels":[{"veld":"tijd","op":"laatste_uren","waarde":168},{"veld":"test","op":"is","waarde":false}]},"groepeer":["uur"],"sorteer":[{"veld":"uur"}],"limit":24}"#,
    ),
    (
        "Top 20 gemeenten prio 1 (7 d)",
        r#"{"filter":{"regels":[{"veld":"tijd","op":"laatste_uren","waarde":168},{"veld":"prio","op":"is","waarde":"high"},{"veld":"gemeente","op":"niet_leeg"}]},"groepeer":["gemeente"],"limit":20}"#,
    ),
    (
        "Reanimaties met ziekenhuis",
        r#"{"filter":{"regels":[{"veld":"tijd","op":"laatste_uren","waarde":168},{"veld":"incident","op":"is","waarde":"reanimatie"},{"veld":"ziekenhuis","op":"niet_leeg"}]},"kolommen":["tijd","tekst","woonplaats","ziekenhuis"]}"#,
    ),
    (
        "Ontvangst (RSSI) per regio",
        r#"{"filter":{"regels":[{"veld":"tijd","op":"laatste_uren","waarde":24},{"veld":"rssi","op":"niet_leeg"}]},"groepeer":["regio"],"waarden":[{"functie":"aantal"},{"functie":"gemiddelde","veld":"rssi"},{"functie":"max","veld":"rssi"}]}"#,
    ),
    (
        "Meldingen per veiligheidsregio (7 d)",
        r#"{"filter":{"regels":[{"veld":"tijd","op":"laatste_uren","waarde":168},{"veld":"test","op":"is","waarde":false},{"veld":"regio","op":"niet_leeg"}]},"groepeer":["regio"],"limit":25}"#,
    ),
    (
        "Beschadigde meldingen (24 u)",
        r#"{"filter":{"regels":[{"veld":"tijd","op":"laatste_uren","waarde":24},{"veld":"beschadigd","op":"is","waarde":true}]},"kolommen":["tijd","discipline","tekst","nodes"],"limit":100}"#,
    ),
];

#[derive(Clone, Copy, PartialEq)]
enum Weergave {
    Tabel,
    Grafiek,
}

pub struct Builder {
    filter: BGroep,
    pub vraag: Vraag,
    bezig: bool,
    uitkomst: Option<Result<Vec<Value>, String>>,
    /// Voor welke vraag de uitkomst is (om "verouderd" te tonen).
    uitkomst_van: Option<Vraag>,
    pub opgeslagen: Vec<(String, Vraag)>,
    naam: String,
    weergave: Weergave,
    /// Welke berekende waarde de staafgrafiek tekent (index in `waarden`).
    grafiek_waarde: usize,
    /// Bij het openen meteen uitvoeren (gedeelde `#builder=`-link).
    pub direct: bool,
}

impl Builder {
    pub fn new(vraag: Vraag, opgeslagen: Vec<(String, Vraag)>) -> Self {
        Self {
            filter: BGroep::van(&vraag.filter),
            vraag,
            bezig: false,
            uitkomst: None,
            uitkomst_van: None,
            opgeslagen,
            naam: String::new(),
            weergave: Weergave::Tabel,
            grafiek_waarde: 0,
            direct: false,
        }
    }

    pub fn laad(&mut self, v: Vraag) {
        self.filter = BGroep::van(&v.filter);
        self.vraag = v;
    }

    pub fn antwoord(&mut self, r: Result<Vec<Value>, String>) {
        self.bezig = false;
        self.uitkomst = Some(r);
    }

    fn uitvoeren(&mut self, basis: &str, tx: &Sender<Inbox>, ctx: &egui::Context) {
        self.bezig = true;
        self.uitkomst_van = Some(self.vraag.clone());
        let body = serde_json::to_vec(&self.vraag).unwrap_or_default();
        let mut req = ehttp::Request::post(format!("{basis}/api/builder"), body);
        req.headers.insert("Content-Type", "application/json");
        let (tx, ctx) = (tx.clone(), ctx.clone());
        ehttp::fetch(req, move |r| {
            let r = r.and_then(|r| {
                if r.ok {
                    r.json::<Vec<Value>>().map_err(|e| e.to_string())
                } else {
                    Err(format!("{} {}: {}", r.status, r.status_text, r.text().unwrap_or_default()))
                }
            });
            let _ = tx.send(Inbox::Builder(r));
            ctx.request_repaint();
        });
    }

    /// Geeft `Some(sql)` als de gebruiker de SurrealQL in de SurrealQL-modus wil bewerken.
    pub fn ui(&mut self, ui: &mut egui::Ui, basis: &str, tx: &Sender<Inbox>) -> Option<String> {
        let mut naar_query = None;
        let mut uitvoeren = std::mem::take(&mut self.direct);
        let p = crate::stijl::Palet::van(ui);
        let verouderd = self.uitkomst_van.as_ref().is_some_and(|v| v != &self.vraag);
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    !self.bezig,
                    egui::Button::new(RichText::new("▶ Uitvoeren").strong().color(p.accent))
                        .fill(p.accent_bg)
                        .stroke(egui::Stroke::new(1.0, p.accent)),
                )
                .on_hover_text("Ctrl+Enter")
                .clicked()
            {
                uitvoeren = true;
            }
            if self.bezig {
                ui.spinner();
            } else if verouderd {
                crate::stijl::badge(ui, "gewijzigd", p.geel, p.vlak2);
            }
            ui.menu_button("Alle voorbeelden ⏷", |ui| {
                for (naam, j) in VOORBEELDEN {
                    if ui.button(*naam).clicked() {
                        if let Ok(v) = serde_json::from_str(j) {
                            self.laad(v);
                            uitvoeren = true;
                        }
                        ui.close();
                    }
                }
            });
            ui.menu_button(format!("Opgeslagen ({})", self.opgeslagen.len()), |ui| {
                if self.opgeslagen.is_empty() {
                    ui.label(RichText::new("Nog niets opgeslagen").weak());
                }
                let mut weg = None;
                for (i, (naam, v)) in self.opgeslagen.iter().enumerate() {
                    ui.horizontal(|ui| {
                        if ui.button(naam).clicked() {
                            self.naam = naam.clone();
                            self.filter = BGroep::van(&v.filter);
                            self.vraag = v.clone();
                            uitvoeren = true;
                            ui.close();
                        }
                        if ui.small_button("🗑").on_hover_text("verwijderen").clicked() {
                            weg = Some(i);
                        }
                    });
                }
                if let Some(i) = weg {
                    self.opgeslagen.remove(i);
                }
            });
            ui.add(egui::TextEdit::singleline(&mut self.naam).hint_text("naam…").desired_width(130.0));
            if ui.add_enabled(!self.naam.trim().is_empty(), egui::Button::new("💾 Opslaan")).on_hover_text("in deze browser").clicked() {
                let naam = self.naam.trim().to_string();
                self.opgeslagen.retain(|(n, _)| *n != naam);
                self.opgeslagen.push((naam, self.vraag.clone()));
            }
            if ui.button("↺ Leeg").on_hover_text("opnieuw beginnen").clicked() {
                self.laad(Vraag::default());
                self.naam.clear();
            }
        });
        // Directe 1-klik snelvoorbeelden zodat je meteen ziet wat de Query Builder kan.
        ui.add_space(3.0);
        egui::ScrollArea::horizontal()
            .id_salt("builder_snel")
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Snelstart:").small().color(p.zacht));
                    for &(idx, kort) in &[(1usize, "Per discipline (24u)"), (3, "Top gemeenten P1"), (4, "Reanimaties"), (2, "Drukste uren"), (6, "Per regio (7d)")] {
                        if ui
                            .add(
                                egui::Button::new(RichText::new(kort).small().color(p.tekst))
                                    .fill(p.vlak)
                                    .stroke(egui::Stroke::new(1.0, p.rand))
                                    .corner_radius(12.0),
                            )
                            .clicked()
                        {
                            if let Ok(v) = serde_json::from_str(VOORBEELDEN[idx].1) {
                                self.laad(v);
                                uitvoeren = true;
                            }
                        }
                    }
                });
            });
        if ui.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND, egui::Key::Enter)) {
            uitvoeren = true;
        }
        ui.separator();

        egui::ScrollArea::vertical().id_salt("builder").auto_shrink(false).show(ui, |ui| {
            let p = crate::stijl::Palet::van(ui);
            let kaart = |ui: &mut egui::Ui, titel: &str, open: bool, inhoud: &mut dyn FnMut(&mut egui::Ui)| {
                egui::Frame::new()
                    .fill(p.vlak)
                    .stroke(egui::Stroke::new(1.0, p.rand))
                    .corner_radius(10.0)
                    .inner_margin(10)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        egui::CollapsingHeader::new(RichText::new(titel).strong()).default_open(open).show(ui, inhoud);
                    });
                ui.add_space(6.0);
            };
            kaart(ui, "Filter", true, &mut |ui| {
                groep_ui(ui, &mut self.filter, 0, &mut 0);
            });
            self.vraag.filter = self.filter.naar();

            kaart(ui, "Resultaat", true, &mut |ui| {
                self.resultaat_instellingen(ui);
            });

            let sql = self.vraag.sql(&mut |w| letterlijk(&w));
            kaart(ui, "Exporteren (API · CSV · RSS · curl · SurrealQL)", false, &mut |ui| {
                naar_query = self.export(ui, basis, &sql);
            });

            match &sql {
                Err(e) => {
                    ui.colored_label(ui.visuals().error_fg_color, format!("⚠ {e}"));
                }
                Ok(_) => {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        crate::app::stip(ui, p.groen);
                        ui.label(RichText::new("Geldige query").small().color(p.groen));
                    });
                    if uitvoeren && !self.bezig {
                        self.uitvoeren(basis, tx, ui.ctx());
                    }
                }
            }
            ui.add_space(4.0);
            self.uitkomst_ui(ui);
        });
        naar_query
    }

    fn resultaat_instellingen(&mut self, ui: &mut egui::Ui) {
        let mut groeperen = self.vraag.gegroepeerd();
        ui.horizontal(|ui| {
            if ui.radio_value(&mut groeperen, false, "Lijst van meldingen").changed() {
                self.vraag.groepeer.clear();
                self.vraag.waarden.clear();
                self.vraag.sorteer.clear();
            }
            if ui.radio_value(&mut groeperen, true, "Groeperen en tellen").changed() {
                self.vraag.groepeer = vec!["discipline".into()];
                self.vraag.waarden = vec![Aggregaat { functie: Functie::Aantal, veld: None }];
                self.vraag.sorteer.clear();
            }
        });
        if groeperen {
            ui.label("Groeperen op:");
            ui.horizontal_wrapped(|ui| {
                for v in VELDEN.iter().filter(|v| !matches!(v.soort, Soort::Zoek | Soort::Lijst) && v.naam != "tekst" && v.naam != "id") {
                    let mut aan = self.vraag.groepeer.iter().any(|g| g == v.naam);
                    if ui.toggle_value(&mut aan, v.label).changed() {
                        self.vraag.groepeer.retain(|g| g != v.naam);
                        if aan {
                            self.vraag.groepeer.push(v.naam.into());
                        }
                        self.vraag.sorteer.retain(|s| s.veld != v.naam);
                    }
                }
            });
            ui.label("Waarden per groep:");
            let mut weg = None;
            for (i, a) in self.vraag.waarden.iter_mut().enumerate() {
                ui.horizontal(|ui| {
                    egui::ComboBox::from_id_salt(("bw-f", i)).selected_text(a.functie.label()).show_ui(ui, |ui| {
                        for f in Functie::ALLE {
                            ui.selectable_value(&mut a.functie, f, f.label());
                        }
                    });
                    if a.functie == Functie::Aantal {
                        a.veld = None;
                    } else {
                        let tijd_mag = matches!(a.functie, Functie::Min | Functie::Max);
                        let kan: Vec<_> =
                            VELDEN.iter().filter(|v| v.soort == Soort::Getal || (tijd_mag && v.soort == Soort::Tijd)).collect();
                        if !a.veld.as_deref().is_some_and(|n| kan.iter().any(|v| v.naam == n)) {
                            a.veld = kan.first().map(|v| v.naam.to_string());
                        }
                        let huidig = a.veld.as_deref().and_then(vraag::veld).map_or("", |v| v.label);
                        egui::ComboBox::from_id_salt(("bw-v", i)).selected_text(huidig).show_ui(ui, |ui| {
                            for v in kan {
                                ui.selectable_value(&mut a.veld, Some(v.naam.to_string()), v.label);
                            }
                        });
                    }
                    ui.label(RichText::new(format!("= {}", a.alias())).weak().small());
                    if ui.small_button("✖").clicked() {
                        weg = Some(i);
                    }
                });
            }
            if let Some(i) = weg {
                self.vraag.waarden.remove(i);
            }
            if ui.small_button("+ waarde").clicked() {
                self.vraag.waarden.push(Aggregaat { functie: Functie::Gemiddelde, veld: Some("rssi".into()) });
            }
        } else {
            ui.label("Kolommen:");
            if self.vraag.kolommen.is_empty() {
                self.vraag.kolommen = vraag::STANDAARD_KOLOMMEN.iter().map(|s| s.to_string()).collect();
            }
            ui.horizontal_wrapped(|ui| {
                for v in VELDEN.iter().filter(|v| v.soort != Soort::Zoek) {
                    let mut aan = self.vraag.kolommen.iter().any(|k| k == v.naam);
                    if ui.toggle_value(&mut aan, v.label).changed() {
                        self.vraag.kolommen.retain(|k| k != v.naam);
                        if aan {
                            self.vraag.kolommen.push(v.naam.into());
                        }
                    }
                }
            });
        }

        // Sorteren: bij groeperen alleen op groepvelden en waarden
        let opties: Vec<(String, String)> = if groeperen {
            self.vraag
                .groepeer
                .iter()
                .map(|g| (g.clone(), vraag::veld(g).map_or(g.clone(), |v| v.label.to_string())))
                .chain(self.vraag.waarden.iter().map(|a| (a.alias(), a.alias())))
                .collect()
        } else {
            VELDEN.iter().filter(|v| v.soort != Soort::Zoek).map(|v| (v.naam.to_string(), v.label.to_string())).collect()
        };
        ui.horizontal_wrapped(|ui| {
            ui.label("Sorteren:");
            if self.vraag.sorteer.is_empty() {
                ui.label(RichText::new(if groeperen { "standaard (eerste waarde, hoog naar laag)" } else { "standaard (nieuwste eerst)" }).weak());
            }
            let mut weg = None;
            for (i, s) in self.vraag.sorteer.iter_mut().enumerate() {
                let huidig = opties.iter().find(|(n, _)| *n == s.veld).map_or(s.veld.clone(), |o| o.1.clone());
                egui::ComboBox::from_id_salt(("bs", i)).selected_text(huidig).show_ui(ui, |ui| {
                    for (n, l) in &opties {
                        ui.selectable_value(&mut s.veld, n.clone(), l);
                    }
                });
                if ui.small_button(if s.af { "aflopend" } else { "oplopend" }).clicked() {
                    s.af = !s.af;
                }
                if ui.small_button("✖").clicked() {
                    weg = Some(i);
                }
            }
            if let Some(i) = weg {
                self.vraag.sorteer.remove(i);
            }
            if let Some((n, _)) = opties.first() {
                if ui.small_button("+").on_hover_text("sortering toevoegen").clicked() {
                    self.vraag.sorteer.push(Sortering { veld: n.clone(), af: true });
                }
            }
        });
        // Sorteringen op velden die er niet meer zijn (groep uitgezet) weghalen
        if groeperen {
            self.vraag.sorteer.retain(|s| opties.iter().any(|(n, _)| *n == s.veld));
        }
        ui.horizontal(|ui| {
            ui.label("Maximaal");
            let mut l = self.vraag.limit.unwrap_or(100);
            if ui.add(egui::DragValue::new(&mut l).range(1..=vraag::MAX_LIMIT)).changed() {
                self.vraag.limit = Some(l);
            }
            ui.label("rijen");
        });
    }

    fn export(&self, ui: &mut egui::Ui, basis: &str, sql: &Result<String, String>) -> Option<String> {
        let mut naar_query = None;
        let q = self.vraag.naar_url();
        let link = |ui: &mut egui::Ui, titel: &str, url: String, uitleg: &str| {
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(titel).strong());
                if ui.small_button("📋").on_hover_text("kopiëren").clicked() {
                    ui.ctx().copy_text(url.clone());
                }
                ui.hyperlink_to(RichText::new(&url).monospace().small(), &url);
            });
            ui.label(RichText::new(uitleg).weak().small());
            ui.add_space(4.0);
        };
        link(ui, "JSON", format!("{basis}/api/builder?q={q}"), "Het resultaat zoals hierboven, als JSON (ook POST /api/builder met de vraag als JSON-body).");
        link(ui, "CSV", format!("{basis}/api/builder?q={q}&formaat=csv"), "Zelfde resultaat als CSV (Excel, Google Sheets: =IMPORTDATA(\"…\")).");
        link(
            ui,
            "RSS",
            format!("{basis}/api/rss?q={q}"),
            "Alleen het filter: nieuwste meldingen (max. 200, zonder testoproepen) als RSS-feed. Combineerbaar met &titel=kort en de gewone parameters.",
        );
        link(ui, "Meldingen-API", format!("{basis}/api/meldingen?q={q}"), "Alleen het filter, als volledige meldingen (zoals /api/meldingen).");
        link(ui, "Open in de app", format!("{basis}/#builder={q}"), "Deelbare link die deze Builder-query opent.");
        let json_body = serde_json::to_string(&self.vraag).unwrap_or_default();
        let curl = format!("curl -s -X POST '{basis}/api/builder' -H 'Content-Type: application/json' --data '{json_body}'");
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new("curl").strong());
            if ui.small_button("📋").on_hover_text("curl-opdracht kopiëren").clicked() {
                ui.ctx().copy_text(curl.clone());
            }
            ui.label(RichText::new("POST /api/builder met de query als JSON-body").weak().small());
        });
        ui.separator();
        ui.horizontal(|ui| {
            ui.label(RichText::new("SurrealQL").strong());
            if let Ok(s) = sql {
                if ui.small_button("📋").clicked() {
                    ui.ctx().copy_text(s.clone() + ";");
                }
                if ui.small_button("bewerk als SurrealQL").on_hover_text("verder bewerken als vrije SurrealQL").clicked() {
                    naar_query = Some(s.clone() + ";");
                }
            }
        });
        let tekst = match sql {
            Ok(s) => s.clone(),
            Err(e) => format!("-- {e}"),
        };
        egui::Frame::new().fill(ui.visuals().extreme_bg_color).corner_radius(4.0).inner_margin(6).show(ui, |ui| {
            ui.add(egui::Label::new(RichText::new(tekst).monospace().small()).wrap());
        });
        ui.horizontal(|ui| {
            ui.label(RichText::new("Vraag als JSON").strong());
            let json = serde_json::to_string(&self.vraag).unwrap_or_default();
            if ui.small_button("📋").clicked() {
                ui.ctx().copy_text(json.clone());
            }
            ui.label(RichText::new(format!("q= mag ook gewone (URL-gecodeerde) JSON zijn · {}", geo::urlencode(&json).len())).weak().small());
        });
        naar_query
    }

    fn uitkomst_ui(&mut self, ui: &mut egui::Ui) {
        let rijen = match &self.uitkomst {
            None => {
                ui.label(RichText::new("Kies een filter en druk op ▶ Uitvoeren (of kies een voorbeeld).").weak());
                return;
            }
            Some(Err(e)) => {
                ui.colored_label(ui.visuals().error_fg_color, e);
                return;
            }
            Some(Ok(r)) => r,
        };
        let verouderd = self.uitkomst_van.as_ref() != Some(&self.vraag);
        let groep = self.uitkomst_van.as_ref().is_some_and(Vraag::gegroepeerd);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(format!("{} rijen", rijen.len())).strong());
            if verouderd {
                ui.label(RichText::new("(query gewijzigd: opnieuw uitvoeren)").weak().italics());
            }
            if ui.small_button("📋 JSON").on_hover_text("resultaat als JSON kopiëren").clicked() {
                if let Ok(s) = serde_json::to_string_pretty(rijen) {
                    ui.ctx().copy_text(s);
                }
            }
            if groep {
                ui.selectable_value(&mut self.weergave, Weergave::Tabel, "Tabel");
                ui.selectable_value(&mut self.weergave, Weergave::Grafiek, "Grafiek");
                if self.weergave == Weergave::Grafiek {
                    if let Some(v) = &self.uitkomst_van {
                        if v.waarden.len() > 1 {
                            if self.grafiek_waarde >= v.waarden.len() {
                                self.grafiek_waarde = 0;
                            }
                            let label = v.waarden[self.grafiek_waarde].alias();
                            egui::ComboBox::from_id_salt("builder-grafiek-waarde").selected_text(label).show_ui(ui, |ui| {
                                for (i, a) in v.waarden.iter().enumerate() {
                                    ui.selectable_value(&mut self.grafiek_waarde, i, a.alias());
                                }
                            });
                        }
                    }
                }
            }
        });
        if groep && self.weergave == Weergave::Grafiek {
            if let Some(v) = &self.uitkomst_van {
                grafiek(ui, v, rijen, self.grafiek_waarde);
            }
        } else {
            let volgorde = self.uitkomst_van.as_ref().map(Vraag::kolomnamen).unwrap_or_default();
            crate::tabel::resultaat_in_volgorde(ui, 0, &Value::Array(rijen.clone()), &volgorde);
        }
    }
}

/// Staafgrafiek: per groep (labels uit de groepvelden) de gekozen waarde (index `idx`).
fn grafiek(ui: &mut egui::Ui, v: &Vraag, rijen: &[Value], idx: usize) {
    let waarde = v.waarden.get(idx).or_else(|| v.waarden.first()).map_or("aantal".to_string(), Aggregaat::alias);
    let labels: Vec<String> = rijen
        .iter()
        .map(|r| v.groepeer.iter().map(|g| waarde_als_tekst(&r[g.as_str()])).collect::<Vec<_>>().join(" · "))
        .collect();
    let bars: Vec<egui_plot::Bar> = rijen
        .iter()
        .enumerate()
        .map(|(i, r)| egui_plot::Bar::new(i as f64, r[waarde.as_str()].as_f64().unwrap_or(0.0)).name(&labels[i]).width(0.8))
        .collect();
    let kleur = if ui.visuals().dark_mode { Color32::from_rgb(90, 140, 230) } else { Color32::from_rgb(40, 90, 190) };
    let l2 = labels.clone();
    egui_plot::Plot::new("builder-grafiek")
        .height(320.0)
        .allow_scroll(false)
        .x_axis_formatter(move |m, _| {
            let i = m.value.round();
            if (m.value - i).abs() < 0.01 && i >= 0.0 { l2.get(i as usize).cloned().unwrap_or_default() } else { String::new() }
        })
        .show(ui, |p| p.bar_chart(egui_plot::BarChart::new(waarde.clone(), bars).color(kleur)));
}

/// Recursieve editor voor een EN/OF-groep. `teller` geeft elk widget een uniek id.
fn groep_ui(ui: &mut egui::Ui, g: &mut BGroep, diepte: usize, teller: &mut usize) {
    *teller += 1;
    let id = *teller;
    ui.horizontal(|ui| {
        ui.checkbox(&mut g.niet, "niet");
        egui::ComboBox::from_id_salt(("bg-of", id))
            .selected_text(if g.of { "één van deze (OF)" } else { "alle (EN)" })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut g.of, false, "alle (EN)");
                ui.selectable_value(&mut g.of, true, "één van deze (OF)");
            });
        ui.label(RichText::new(if g.regels.is_empty() { "— geen voorwaarden: alles" } else { "moet gelden:" }).weak());
    });
    let mut weg = None;
    for (i, k) in g.regels.iter_mut().enumerate() {
        match k {
            BKnoop::Regel(r) => {
                ui.horizontal_wrapped(|ui| {
                    ui.add_space(12.0);
                    *teller += 1;
                    regel_ui(ui, r, *teller);
                    if ui.small_button("✖").clicked() {
                        weg = Some(i);
                    }
                });
            }
            BKnoop::Groep(sub) => {
                let rand = ui.visuals().widgets.noninteractive.bg_stroke;
                egui::Frame::new().stroke(rand).corner_radius(6.0).inner_margin(6).outer_margin(egui::Margin { left: 12, ..Default::default() }).show(ui, |ui| {
                    groep_ui(ui, sub, diepte + 1, teller);
                    if ui.small_button("✖ groep weg").clicked() {
                        weg = Some(i);
                    }
                });
            }
        }
    }
    if let Some(i) = weg {
        g.regels.remove(i);
    }
    ui.horizontal(|ui| {
        ui.add_space(12.0);
        if ui.small_button("+ voorwaarde").clicked() {
            g.regels.push(BKnoop::Regel(BRegel { veld: "zoek".into(), op: Op::Zoek, tekst: String::new() }));
        }
        if diepte < 4 && ui.small_button("+ groep").on_hover_text("geneste EN/OF-groep").clicked() {
            g.regels.push(BKnoop::Groep(BGroep { of: !g.of, ..Default::default() }));
        }
    });
}

fn regel_ui(ui: &mut egui::Ui, r: &mut BRegel, id: usize) {
    let veld = vraag::veld(&r.veld).unwrap_or(&VELDEN[0]);
    egui::ComboBox::from_id_salt(("br-v", id)).selected_text(veld.label).height(400.0).show_ui(ui, |ui| {
        for v in VELDEN {
            ui.selectable_value(&mut r.veld, v.naam.to_string(), v.label);
        }
    });
    let veld = vraag::veld(&r.veld).unwrap_or(&VELDEN[0]);
    let ops = operatoren(veld.soort);
    if !ops.contains(&r.op) {
        r.op = ops[0];
        if veld.soort == Soort::Tijd {
            r.tekst = "24".into();
        }
    }
    if ops.len() > 1 {
        egui::ComboBox::from_id_salt(("br-o", id)).selected_text(r.op.label(veld.soort)).show_ui(ui, |ui| {
            for o in ops {
                ui.selectable_value(&mut r.op, *o, o.label(veld.soort));
            }
        });
    } else if veld.soort != Soort::Zoek {
        ui.label(r.op.label(veld.soort));
    }
    if !r.op.met_waarde() {
        return;
    }
    match veld.soort {
        Soort::Bool => {
            let mut b = !matches!(r.tekst.as_str(), "nee" | "false" | "0");
            let label = if b { "ja" } else { "nee" };
            if ui.checkbox(&mut b, label).changed() || r.tekst.is_empty() {
                r.tekst = if b { "ja" } else { "nee" }.into();
            }
        }
        _ => {
            let hint = match (veld.soort, r.op) {
                (Soort::Zoek, _) => "mmt (uithoorn | amstelveen) !test",
                (Soort::Tijd, Op::LaatsteUren) => "uren",
                (Soort::Tijd, _) => "2026-11-19 of 2026-11-19T08:00:00Z",
                (_, Op::In | Op::NietIn) => "komma-gescheiden",
                _ => "",
            };
            let max_b: f32 = if veld.soort == Soort::Zoek { 320.0 } else { 160.0 };
            let breed = max_b.min((ui.available_width() - 42.0).max(110.0));
            ui.add(egui::TextEdit::singleline(&mut r.tekst).hint_text(hint).desired_width(breed));
            if !veld.keuzes.is_empty() {
                ui.menu_button("⏷", |ui| {
                    for k in veld.keuzes {
                        if ui.button(*k).clicked() {
                            if matches!(r.op, Op::In | Op::NietIn) && !r.tekst.trim().is_empty() {
                                r.tekst = format!("{}, {k}", r.tekst.trim().trim_end_matches(','));
                            } else {
                                r.tekst = k.to_string();
                            }
                            ui.close();
                        }
                    }
                });
            }
            if veld.naam == "incident" {
                ui.menu_button("⏷", |ui| {
                    egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                        for (code, naam) in p2000_model::incident::soorten() {
                            if ui.button(format!("{naam} ({code})")).clicked() {
                                if matches!(r.op, Op::In | Op::NietIn) && !r.tekst.trim().is_empty() {
                                    r.tekst = format!("{}, {code}", r.tekst.trim().trim_end_matches(','));
                                } else {
                                    r.tekst = code.to_string();
                                }
                                ui.close();
                            }
                        }
                    });
                });
            }
            if veld.naam == "regio" {
                ui.menu_button("⏷", |ui| {
                    egui::ScrollArea::vertical().max_height(300.0).show(ui, |ui| {
                        for (nr, naam) in p2000_model::regio::alle() {
                            if ui.button(format!("{nr} — {naam}")).clicked() {
                                if matches!(r.op, Op::In | Op::NietIn) && !r.tekst.trim().is_empty() {
                                    r.tekst = format!("{}, {nr}", r.tekst.trim().trim_end_matches(','));
                                } else {
                                    r.tekst = nr.to_string();
                                }
                                ui.close();
                            }
                        }
                    });
                });
            }
        }
    }
}
