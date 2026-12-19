//! Soort incident en bestemming (ziekenhuis) uit de P2000-tekst. Heuristiek op de vaste omschrijvingen van de
//! meldkamers (`BR woning`, `OMS brandmelding`, `Liftopsluiting`, `(MMT)`, ...); volgorde = voorrang.

/// (code, weergave, zoekwoorden in kleine letters). Specifiek vóór algemeen.
const SOORTEN: &[(&str, &str, &[&str])] = &[
    ("traumaheli", "Traumaheli (MMT)", &["(mmt)", " mmt ", "lifeliner", "traumaheli"]),
    ("reanimatie", "Reanimatie", &["reanimatie", "(aed)", " aed ", "reanim"]),
    ("woningbrand", "Woningbrand", &["br woning", "woningbrand", "brand woning"]),
    ("voertuigbrand", "Voertuigbrand", &["br wegvervoer", "brand wegvervoer", "voertuigbrand", "autobrand"]),
    ("gebouwbrand", "Gebouwbrand", &["gebouwbrand", "br bedrijf", "br bijgebouw", "br gebouw", "br industrie", "middel br", "grote brand", "zeer grote brand"]),
    ("buitenbrand", "Buitenbrand", &["br buiten", "br afval", "br container", "natuurbrand", "bermbrand", "br berm", "br natuur", "buitenbrand"]),
    ("brandmelding", "Automatische brandmelding", &["oms ", "oms brandmelding", "brandmelding", "handmelder", "beheerssysteem", "brandalarm"]),
    ("brandgerucht", "Brandgerucht / rook", &["brandgerucht", "rookmelder", "rookontwikkeling", "rook "]),
    ("co", "CO-melder", &["co-melder", "co melder", "koolmonoxide"]),
    ("gevaarlijke_stof", "Gevaarlijke stof / gas", &["gev stof", "gev. stof", "gevaarlijke stof", "ibgs", "bodemverontreiniging", "gaslekkage", "gaslucht"]),
    ("stank", "Stank / hinderlijke lucht", &["stank", "hind lucht", "hinderlijke lucht"]),
    ("ongeval_weg", "Ongeval wegvervoer", &["ongeval wegvervoer", "wegvervoer letsel", "ongeval/wegvervoer", "aanrijding", "ongeval letsel", "verkeersongeval", "wegvervoer/letsel"]),
    ("verkeer", "Wegverkeer / stremming", &["verkeersstremming", "wegverkeer", "pechgeval"]),
    ("dier", "Dier in nood", &["dier in", "dier te", "dierenhulp", "dier op"]),
    ("te_water", "Persoon / voertuig te water", &["te water", "in het water", "waterongeval"]),
    ("liftopsluiting", "Liftopsluiting", &["liftopsluiting"]),
    ("sluiting", "Buiten- / binnensluiting", &["buitensluiting", "binnensluiting", "deur openen", "dienstverlening deur"]),
    ("wateroverlast", "Wateroverlast / storm", &["wateroverlast", "stormschade", "storm "]),
    ("assistentie", "Assistentie (ambu/politie)", &["ass ambu", "ass. ambu", "ass. pol", "ass pol", "assistentie", "afhijsen"]),
    ("oefening", "Oefening / proefalarm", &["oefening", "proefalarm"]),
    ("nacontrole", "Nacontrole", &["nacontrole"]),
    ("dienstverlening", "Dienstverlening / meting", &["dienstverlening"]),
    ("achtervolging", "Achtervolging", &["achtervolging"]),
    ("verdacht", "Verdacht persoon / situatie", &["verdacht persoon", "verdachte situatie", "verdacht voertuig"]),
];

/// Alle soorten (code, weergave), voor filters.
pub fn soorten() -> impl Iterator<Item = (&'static str, &'static str)> {
    SOORTEN.iter().map(|s| (s.0, s.1)).chain([("besteld", "Besteld vervoer (B)"), ("vws", "Vooruitgeschoven post (VWS)")])
}

/// Weergave bij een soortcode.
pub fn soort_naam(code: &str) -> &'static str {
    soorten().find(|s| s.0 == code).map_or("", |s| s.1)
}

/// Soort incident, of `None` als de tekst niets herkenbaars bevat.
pub fn soort(tekst: &str) -> Option<&'static str> {
    let l = format!(" {} ", tekst.to_lowercase());
    if let Some(s) = SOORTEN.iter().find(|s| s.2.iter().any(|w| l.contains(w))) {
        return Some(s.0);
    }
    let eerste = tekst.split_whitespace().next().unwrap_or("");
    if matches!(eerste, "B" | "B1" | "B2") {
        return Some("besteld");
    }
    if l.contains(" vws ") {
        return Some("vws");
    }
    None
}

/// Ziekenhuiscodes zoals de meldkamers ze gebruiken (alleen codes waarvan het ziekenhuis zeker is).
const ZIEKENHUIZEN: &[(&str, &str)] = &[
    ("LUMC", "LUMC, Leiden"),
    ("RDGG", "Reinier de Graaf, Delft"),
    ("AZLDP", "Alrijne, Leiderdorp"),
    ("HMCW", "HMC Westeinde, Den Haag"),
    ("HMCA", "HMC Antoniushove, Leidschendam"),
    ("HMCB", "HMC Bronovo, Den Haag"),
    ("HZD", "HagaZiekenhuis, Den Haag"),
    ("HZZ", "HagaZiekenhuis, Zoetermeer"),
    ("JKZ", "Juliana Kinderziekenhuis, Den Haag"),
    ("GHZ", "Groene Hart Ziekenhuis, Gouda"),
    ("EMC", "Erasmus MC, Rotterdam"),
    ("AMC", "Amsterdam UMC (AMC)"),
    ("VUMC", "Amsterdam UMC (VUmc)"),
    ("OLVG", "OLVG, Amsterdam"),
    ("UMCG", "UMCG, Groningen"),
    ("UMCU", "UMC Utrecht"),
    ("MCL", "MCL, Leeuwarden"),
    ("MST", "Medisch Spectrum Twente, Enschede"),
    ("MUMC", "Maastricht UMC+"),
];

/// Ziekenhuis waar een rit heen gaat (code als los woord, bijv. `B2 AZLDP (88) SEH ...`).
pub fn ziekenhuis(tekst: &str) -> Option<&'static str> {
    tekst
        .split_whitespace()
        .map(|w| w.trim_matches(|c: char| !c.is_alphanumeric()))
        .find_map(|w| ZIEKENHUIZEN.iter().find(|z| z.0 == w).map(|z| z.1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn soorten_herkennen() {
        for (t, s) in [
            ("P 1 BDH-01 BR woning Kerkstraat Delft", "woningbrand"),
            ("P 2 BNH-05 BR container Amsterdamseweg Velsen-Zuid", "buitenbrand"),
            ("P 1 BON-01 BR wegvervoer (Auto) Voor de Kijkuit Tiel", "voertuigbrand"),
            ("P 2 BDH-03 OMS brandmelding Laan van NOI Den Haag", "brandmelding"),
            ("P 2 BDH-02 CO-melder (meting) Winterdijk Gouda", "co"),
            ("P 2 BNN-01 Liftopsluiting Stephensonstraat Groningen", "liftopsluiting"),
            ("P 1 BAD-01 Ass. Ambu (afhijsen) Pracanalaan Amsterdam", "assistentie"),
            ("A0 (MMT) 13991 Rooseveltlaan 3527 Utrecht", "traumaheli"),
            ("A1 AMBU 08993 Reanimatie Koudhoornseweg Garderen", "reanimatie"),
            ("Prio 1 Hoge Rijndijk LEIDEN Ongeval wegvervoer letsel (meervoudig)", "ongeval_weg"),
            ("Prio 3 A12 Li 7,8 SGRAVH Wegverkeer verkeersstremming", "verkeer"),
            ("P 2 BDH-02 Dier te water Singel Leiden", "dier"),
            ("B2 13212 Meibergdreef 1105 Amsterdam", "besteld"),
            ("A2 Ambu 06188 VWS Nunspeet Rit 339305", "vws"),
        ] {
            assert_eq!(soort(t), Some(s), "{t}");
        }
        assert_eq!(soort("A1 13162 Van Ostadestraat 1072 Amsterdam"), None);
        assert_eq!(soort_naam("co"), "CO-melder");
        assert_eq!(ziekenhuis("B2 AZLDP (88) SEH Simon Smitweg LEIDDP : 16175"), Some("Alrijne, Leiderdorp"));
        assert_eq!(ziekenhuis("B2 LUMC (J9-P) Thorax Chirurgie"), Some("LUMC, Leiden"));
        assert_eq!(ziekenhuis("A1 Kerkstraat Delft"), None);
    }
}
