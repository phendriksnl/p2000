//! Veelgebruikte afkortingen in Nederlandse P2000-meldingen, voor uitleg bij hover in de UI.
//!
//! De lijst is compact en in eigen bewoordingen opgesteld (regionale afwijkingen zijn mogelijk).
//! Compileert zonder extra afhankelijkheden en werkt ook op `wasm32-unknown-unknown`.

/// Eén bekende P2000-afkorting met uitleg.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Afkorting {
    pub code: &'static str,
    pub naam: &'static str,
    pub categorie: &'static str,
    pub uitleg: &'static str,
}

const LIJST: &[Afkorting] = &[
    // Prioriteiten
    Afkorting { code: "A0", naam: "Prioriteit A0", categorie: "Ambulance", uitleg: "Hoogste spoed bij levensbedreigende situaties, zoals een reanimatie." },
    Afkorting { code: "A1", naam: "Prioriteit A1", categorie: "Ambulance", uitleg: "Spoedrit met optische en geluidssignalen (zwaailicht en sirene)." },
    Afkorting { code: "A2", naam: "Prioriteit A2", categorie: "Ambulance", uitleg: "Dringende ambulance-inzet zonder zwaailicht en sirene." },
    Afkorting { code: "B1", naam: "Besteld vervoer B1", categorie: "Ambulance", uitleg: "Geplande ambulance-rit op afspraak." },
    Afkorting { code: "B2", naam: "Besteld vervoer B2", categorie: "Ambulance", uitleg: "Geplande of overige ambulance-rit zonder spoed." },
    Afkorting { code: "P1", naam: "Prioriteit 1", categorie: "Brandweer / Politie", uitleg: "Hoogste urgentie, met zwaailicht en sirene." },
    Afkorting { code: "P2", naam: "Prioriteit 2", categorie: "Brandweer / Politie", uitleg: "Spoed zonder zwaailicht en sirene." },
    Afkorting { code: "P3", naam: "Prioriteit 3", categorie: "Brandweer / Politie", uitleg: "Geen spoed, bijvoorbeeld nazorg of ondersteuning." },
    // Brandweer
    Afkorting { code: "BRW", naam: "Brandweer", categorie: "Brandweer", uitleg: "Algemene aanduiding voor de brandweer." },
    Afkorting { code: "BR", naam: "Brand", categorie: "Brandweer", uitleg: "Brandmelding (bijvoorbeeld BR woning of BR buiten)." },
    Afkorting { code: "TS", naam: "Tankautospuit", categorie: "Brandweer", uitleg: "Standaard blusvoertuig voor eerste uitruk en basishulpverlening." },
    Afkorting { code: "AL", naam: "Autoladder", categorie: "Brandweer", uitleg: "Ladderwagen voor redding en blussing op hoogte." },
    Afkorting { code: "HW", naam: "Hoogwerker", categorie: "Brandweer", uitleg: "Redvoertuig met werkkooi op een knik-/telescooparm." },
    Afkorting { code: "RV", naam: "Redvoertuig", categorie: "Brandweer", uitleg: "Verzamelnaam voor autoladder of hoogwerker." },
    Afkorting { code: "HV", naam: "Hulpverleningsvoertuig", categorie: "Brandweer", uitleg: "Voertuig voor zwaardere technische hulpverlening en bevrijding." },
    Afkorting { code: "THV", naam: "Technische Hulpverlening", categorie: "Brandweer", uitleg: "Inzet voor bevrijding, stabilisatie of andere technische hulp." },
    Afkorting { code: "SIV", naam: "Snel Interventievoertuig", categorie: "Brandweer", uitleg: "Compact voertuig voor snelle eerste inzet." },
    Afkorting { code: "WTS", naam: "Watertransportsysteem", categorie: "Brandweer", uitleg: "Systeem om grote hoeveelheden bluswater over afstand aan te voeren." },
    Afkorting { code: "WO", naam: "Waterongevallenvoertuig", categorie: "Brandweer", uitleg: "Voertuig met duik- en reddingsmateriaal voor waterongevallen." },
    Afkorting { code: "DA", naam: "Dienstauto", categorie: "Brandweer", uitleg: "Personenauto voor leidinggevenden of ondersteuning." },
    Afkorting { code: "DB", naam: "Dienstbus", categorie: "Brandweer", uitleg: "Busje voor manschappen of materieel." },
    Afkorting { code: "PM", naam: "Personeel/Materieelwagen", categorie: "Brandweer", uitleg: "Voertuig voor vervoer van extra manschappen en uitrusting." },
    Afkorting { code: "HA", naam: "Haakarmvoertuig", categorie: "Brandweer", uitleg: "Vrachtwagen die wisselbare containers (haakarmbakken) vervoert." },
    Afkorting { code: "COH", naam: "Commandohaakarmbak", categorie: "Brandweer", uitleg: "Mobiele commandopost in containervorm voor grotere incidenten." },
    Afkorting { code: "IBGS", naam: "Incidentbestrijding Gevaarlijke Stoffen", categorie: "Brandweer", uitleg: "Inzetstructuur en specialismen bij gevaarlijke stoffen." },
    Afkorting { code: "OMS", naam: "Openbaar Meldsysteem", categorie: "Brandweer", uitleg: "Automatisch brandmeldsysteem dat direct doormeldt naar de brandweer." },
    // Ambulance & medisch
    Afkorting { code: "AMBU", naam: "Ambulance", categorie: "Ambulance", uitleg: "Ambulancevoertuig of -team." },
    Afkorting { code: "MKA", naam: "Meldkamer Ambulancezorg", categorie: "Ambulance", uitleg: "Meldkamer die ambulance-inzetten uitgeeft en coördineert." },
    Afkorting { code: "CPA", naam: "Centrale Post Ambulancevervoer", categorie: "Ambulance", uitleg: "Oudere naam voor de ambulancemeldkamer." },
    Afkorting { code: "RAV", naam: "Regionale Ambulancevoorziening", categorie: "Ambulance", uitleg: "Regionale organisatie die de ambulancezorg verzorgt." },
    Afkorting { code: "DIA", naam: "Directe Inzet Ambulance", categorie: "Ambulance", uitleg: "Geeft aan dat een ambulance direct met spoed wordt ingezet." },
    Afkorting { code: "ALS", naam: "Advanced Life Support", categorie: "Ambulance", uitleg: "Uitgebreide acute medische zorg op de ambulance." },
    Afkorting { code: "BLS", naam: "Basic Life Support", categorie: "Ambulance", uitleg: "Basis levensondersteunende zorg." },
    Afkorting { code: "SEH", naam: "Spoedeisende Hulp", categorie: "Ambulance", uitleg: "Afdeling van een ziekenhuis voor acute zorg." },
    Afkorting { code: "MMT", naam: "Mobiel Medisch Team", categorie: "Ambulance", uitleg: "Gespecialiseerd traumateam (traumahelikopter of speciaal voertuig)." },
    Afkorting { code: "AED", naam: "Automatische Externe Defibrillator", categorie: "Ambulance", uitleg: "Apparaat dat bij een hartstilstand een schok kan geven." },
    Afkorting { code: "VWS", naam: "Verpleegkundige / Voorwaarschuwing", categorie: "Ambulance", uitleg: "Standplaats-, herpositionerings- of waarschuwingsbericht (geen incident)." },
    // Incidentcoördinatie & algemeen
    Afkorting { code: "OVD", naam: "Officier van Dienst", categorie: "Coördinatie", uitleg: "Leidinggevende die ter plaatse de inzet van een dienst aanstuurt." },
    Afkorting { code: "OVD-G", naam: "Officier van Dienst Geneeskundig", categorie: "Coördinatie", uitleg: "Medisch leidinggevende die de geneeskundige inzet coördineert." },
    Afkorting { code: "OVD-B", naam: "Officier van Dienst Brandweer", categorie: "Coördinatie", uitleg: "Leidinggevende van de brandweer bij een incident." },
    Afkorting { code: "OVD-P", naam: "Officier van Dienst Politie", categorie: "Coördinatie", uitleg: "Leidinggevende van de politie bij een incident." },
    Afkorting { code: "HOVD", naam: "Hoofdofficier van Dienst", categorie: "Coördinatie", uitleg: "Hogere leidinggevende bij grotere of opgeschaalde incidenten." },
    Afkorting { code: "AGS", naam: "Adviseur Gevaarlijke Stoffen", categorie: "Coördinatie", uitleg: "Specialist die adviseert bij incidenten met gevaarlijke stoffen." },
    Afkorting { code: "GRIP", naam: "Gecoördineerde Regionale Incidentbestrijdingsprocedure", categorie: "Coördinatie", uitleg: "Opschalingsmodel voor grotere incidenten met meerdere diensten." },
    Afkorting { code: "OGS", naam: "Optische en Geluidssignalen", categorie: "Algemeen", uitleg: "Zwaailicht en sirene bij rijden met voorrang." },
    Afkorting { code: "MKB", naam: "Meldkamer Brandweer", categorie: "Brandweer", uitleg: "Meldkamer die brandweereenheden alarmeert en coördineert." },
    Afkorting { code: "PAC", naam: "Particuliere Alarmcentrale", categorie: "Algemeen", uitleg: "Commerciële meldkamer die alarmmeldingen doorzet naar hulpdiensten." },
    Afkorting { code: "GMS", naam: "Geïntegreerd Meldkamersysteem", categorie: "Algemeen", uitleg: "Systeem dat de meldkamers gebruiken voor alarmering en afhandeling." },
    Afkorting { code: "AC", naam: "Alarmcentrale", categorie: "Algemeen", uitleg: "Meldkamer vanwaar eenheden worden gealarmeerd." },
    Afkorting { code: "OC", naam: "Operationeel Centrum", categorie: "Algemeen", uitleg: "Centrale aansturing of meldkamer." },
    Afkorting { code: "C2000", naam: "Communicatie 2000", categorie: "Algemeen", uitleg: "Beveiligd landelijk radionetwerk voor de Nederlandse hulpdiensten." },
    Afkorting { code: "BM", naam: "Brandmelding", categorie: "Brandweer", uitleg: "Korte aanduiding voor een brandmelding." },
    Afkorting { code: "RIT", naam: "Ritnummer", categorie: "Ambulance", uitleg: "Uniek nummer waarmee de meldkamer een ambulance-rit bijhoudt." },
    Afkorting { code: "BON", naam: "Ritbonnummer", categorie: "Ambulance", uitleg: "Referentienummer van de ambulancerit in het meldkamersysteem." },
];

/// Zoek een afkorting (hoofdletterongevoelig).
pub fn zoek(woord: &str) -> Option<&'static Afkorting> {
    let w = woord.trim();
    if w.is_empty() || w.len() > 6 {
        return None;
    }
    LIJST.iter().find(|a| a.code.eq_ignore_ascii_case(w))
}

/// Eén stuk van een opgesplitste meldingstekst.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stuk<'a> {
    pub tekst: &'a str,
    pub afkorting: Option<&'static Afkorting>,
}

fn is_woordteken(c: char) -> bool {
    c.is_alphanumeric() || c == '-'
}

/// Deel `tekst` op in stukken zodat bekende afkortingen als losse tokens te tekenen zijn
/// (met hover-uitleg). De concatenatie van alle `tekst`-velden is exact gelijk aan de invoer.
pub fn splits(tekst: &str) -> Vec<Stuk<'_>> {
    let mut uit = Vec::new();
    let mut begin = 0;
    let mut in_woord = false;
    for (i, c) in tekst.char_indices() {
        let w = is_woordteken(c);
        if i == 0 {
            in_woord = w;
            continue;
        }
        if w != in_woord {
            let s = &tekst[begin..i];
            uit.push(Stuk { tekst: s, afkorting: if in_woord { zoek(s) } else { None } });
            begin = i;
            in_woord = w;
        }
    }
    if begin < tekst.len() {
        let s = &tekst[begin..];
        uit.push(Stuk { tekst: s, afkorting: if in_woord { zoek(s) } else { None } });
    }
    uit
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vindt_afkortingen_met_en_zonder_koppelteken() {
        assert_eq!(zoek("THV").map(|a| a.naam), Some("Technische Hulpverlening"));
        assert_eq!(zoek("ovd-g").map(|a| a.code), Some("OVD-G"));
        assert_eq!(zoek("onbekend"), None);
    }

    #[test]
    fn splits_behoudt_exacte_tekst() {
        let t = "A1 (DIA: ja) THV met OVD-G, OMS!";
        let stukken = splits(t);
        let weer: String = stukken.iter().map(|s| s.tekst).collect();
        assert_eq!(weer, t);
        let codes: Vec<_> = stukken.iter().filter_map(|s| s.afkorting.map(|a| a.code)).collect();
        assert_eq!(codes, ["A1", "DIA", "THV", "OVD-G", "OMS"]);
    }
}
