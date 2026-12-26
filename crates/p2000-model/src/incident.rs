//! Soort incident en bestemming (ziekenhuis) uit de P2000-tekst. Heuristiek op de vaste omschrijvingen van de
//! meldkamers (`BR woning`, `OMS brandmelding`, `Liftopsluiting`, `(MMT)`, ...); volgorde = voorrang.

/// (code, weergave, zoekwoorden in kleine letters). Specifiek vóór algemeen; oefening gaat vóór alles.
const SOORTEN: &[(&str, &str, &[&str])] = &[
    ("oefening", "Oefening / proefalarm", &["oefening", "proefalarm", "testmelding"]),
    ("traumaheli", "Traumaheli (MMT)", &["(mmt)", " mmt ", "lifeliner", "traumaheli", "heli inzet"]),
    ("reanimatie", "Reanimatie", &["reanimatie", "(aed)", " aed ", "reanim"]),
    ("woningbrand", "Woningbrand", &["br woning", "woningbrand", "brand woning", "woning/woongebouw"]),
    ("voertuigbrand", "Voertuigbrand", &["br wegvervoer", "brand wegvervoer", "voertuigbrand", "autobrand"]),
    ("scheepsbrand", "Scheepsbrand", &["br scheepvaart", "scheepsbrand"]),
    ("gebouwbrand", "Gebouwbrand", &[
        "gebouwbrand", "br bedrijf", "br bijgebouw", "br gebouw", "br industrie", "middel br", "grote brand",
        "zeer grote brand", "br bijeenkomst", "br gezondheidszorg", "br winkel", "br onderwijs", "br agrarisch",
        "br kantoor", "br logies", "br sport", "br cel", "br detailhandel", "br opslag",
    ]),
    ("buitenbrand", "Buitenbrand", &[
        "br buiten", "br afval", "br container", "natuurbrand", "bermbrand", "br berm", "br natuur", "buitenbrand",
    ]),
    ("brandmelding", "Automatische brandmelding", &[
        "oms ", "oms brandmelding", "brandmelding", "handmelder", "beheerssysteem", "brandalarm",
    ]),
    ("brandgerucht", "Brandgerucht / rook", &["brandgerucht", "rookmelder", "rookontwikkeling", "rook "]),
    ("co", "CO-melder", &["co-melder", "co melder", "koolmonoxide"]),
    ("gevaarlijke_stof", "Gevaarlijke stof / gas", &[
        "gev stof", "gev. stof", "gevaarlijke stof", "ibgs", "bodemverontreiniging", "gaslekkage", "gaslucht",
        "verontr. opp", "verontreiniging",
    ]),
    ("stank", "Stank / hinderlijke lucht", &["stank", "hind lucht", "hinderlijke lucht"]),
    ("dier", "Dier in nood / loslopend", &[
        "dier in", "dier te", "dierenhulp", "dier op", "loslopende dieren", "loslopend dier", "loslopend vee",
        "zieke/dode dieren",
    ]),
    ("te_water", "Te water / ongeval op water", &[
        "te water", "in het water", "waterongeval", "ongeval op water", "ongeval water", "schip/watersp",
        "schip in nood", "man overboord", "vaartuig overdue", "vaartuig in nood",
    ]),
    ("ongeval_spoor", "Ongeval spoor", &[
        "ongeval spoor", "spoorongeval", "aanrijding trein", "aanrijding persoon/trein", "spoor incident",
        "spoorwegongeval",
    ]),
    ("ongeval_weg", "Ongeval wegvervoer", &[
        "ongeval wegvervoer", "wegvervoer letsel", "ongeval/wegvervoer", "aanrijding", "ongeval letsel",
        "verkeersongeval", "wegvervoer/letsel", "ongeval materieel",
    ]),
    ("verkeer", "Wegverkeer / stremming", &[
        "verkeersstremming", "wegverkeer", "pechgeval", "afgevallen lading", "vervuild wegdek", "dv wegvervoer",
        "bijzondere verkeerszaken", "spookrijder",
    ]),
    ("geweld", "Geweld / schiet- of steekpartij", &[
        "schietpartij", "steekpartij", "geweld", "explosief", "vechtpartij", "overval ", "steekincident",
    ]),
    ("openbare_orde", "Openbare orde / demonstratie", &[
        "demonstratie", "openbare orde", "ordeverstoring", "overlast jeugd", "jeugdoverlast",
    ]),
    ("alarm", "Inbraak-/luid-optisch alarm", &["luid/optisch", "inbraakalarm", "overvalalarm"]),
    ("liftopsluiting", "Liftopsluiting", &["liftopsluiting"]),
    ("sluiting", "Buiten- / binnensluiting", &[
        "buitensluiting", "binnensluiting", "deur openen", "dienstverlening deur",
    ]),
    ("wateroverlast", "Wateroverlast / storm", &["wateroverlast", "stormschade", "storm ", "weeralarm"]),
    ("nutsvoorziening", "Uitval nutsvoorziening", &["uitval nuts", "stroomstoring", "stroomuitval"]),
    ("assistentie", "Assistentie (ambu/politie)", &[
        "ass ambu", "ass. ambu", "ass. pol", "ass pol", "assistentie", "afhijsen",
    ]),
    ("nacontrole", "Nacontrole", &["nacontrole"]),
    ("dienstverlening", "Dienstverlening / meting", &["dienstverlening"]),
    ("achtervolging", "Achtervolging", &["achtervolging"]),
    ("verdacht", "Verdacht persoon / situatie", &[
        "verdacht persoon", "verdachte situatie", "verdacht voertuig", "verdacht voer", "verdacht vaartuig",
    ]),
    ("opschaling", "GRIP-opschaling", &["(grip", "grip 1", "grip 2", "grip 3", "grip 4"]),
    ("brug", "Brug vrijhouden", &["vrijhouden voor hulpdiensten", "brug vrijhouden", "hefbrug", "brug vrij"]),
];

/// Vangnet: brede zoekwoorden (`BR`, `Ongeval`, `contact`, ...), pas na besteld vervoer en VWS; volgorde = voorrang.
const VANGNET: &[(&str, &str, &[&str])] = &[
    ("herbezetting", "Herbezetting / dienstzaken", &[
        "herbezet", "kazerneren", "geplande actie", "intrekken alarm", "aflossing", "retour", "komt te vervallen",
        "aflos", "dienst overgenomen",
    ]),
    ("hulpverlening", "Technische hulpverlening", &[
        "(lichte thv)", "(middel thv)", "(zware thv)", "ongeval (binnen)", "ongeval (buiten)", "ongeval (boom)",
    ]),
    ("brand", "Brand (overig)", &[" br ", "(grote br)", "(kleine br)", "(zeer gr. br)"]),
    ("ongeval", "Ongeval / letsel (overig)", &[" ongeval", " letsel ", "lvo "]),
    ("contact", "Contactverzoek / bericht", &[
        " contact", " bel oc", "bel mk", "graag bellen", "bellen met", "oc bellen", "kontakt", "tel.contact",
        "diensttelefoon", "inlezen gms", "sms/app", "gaarne bellen", "mka bellen", "mkb bellen", "contakt",
    ]),
];

/// Alle soorten (code, weergave), voor filters.
pub fn soorten() -> impl Iterator<Item = (&'static str, &'static str)> {
    SOORTEN
        .iter()
        .map(|s| (s.0, s.1))
        .chain([("besteld", "Besteld vervoer (B)"), ("vws", "Vooruitgeschoven post / posten")])
        .chain(VANGNET.iter().map(|s| (s.0, s.1)))
        .chain([("ambulancerit", "Ambulancerit (A0/A1/A2)")])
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
    if l.contains(" vws ") || l.contains(" posten ") {
        return Some("vws");
    }
    if let Some(s) = VANGNET.iter().find(|s| s.2.iter().any(|w| l.contains(w))) {
        return Some(s.0);
    }
    // Spoedrit zonder omschrijving (de meldkamer zet de klacht er niet in): wel herkenbaar als rit
    matches!(eerste, "A0" | "A1" | "A2").then_some("ambulancerit")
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
            ("Graag posten Ergens svp", "vws"),
            ("P 1 BXX-01 (Grote BR) BR agrarisch (stal) Dorpsweg Ergens", "gebouwbrand"),
            ("P 1 BXX-02 (Middel BR) BR scheepvaart (binnenvaartschip) Kade Ergens", "scheepsbrand"),
            ("P 2 BXX-03 (Kleine BR) Nacontrole (schoorsteen) Kerkstraat Ergens", "nacontrole"),
            ("P 2 BXX-04 (Kleine BR) Hoofdstraat Ergens", "brand"),
            ("P 1 BXX-05 (Oefening) BR woning Voorstraat Ergens", "oefening"),
            ("P 1 123456 Letsel A16 Li 47,0 Ergens", "ongeval"),
            ("Ongeval Materieel Dorpsstraat Ergens", "ongeval_weg"),
            ("Ongeval/Wegvervoer/Voertuig te water prio 1 Ergens Kanaalweg", "te_water"),
            ("P 2 BXX-06 Dier te water Singel Ergens", "dier"),
            ("2 Loslopende dieren Polderweg Ergens ICnum 123456", "dier"),
            ("P 1 BXX-07 Ongeval spoor (passagierstrein) Station Ergens", "ongeval_spoor"),
            ("P 1 BXX-08 Ongeval (Lichte THV) Parkweg Ergens", "hulpverlening"),
            ("P 1 BXX-09 Ongeval (deur openen) Parkweg Ergens", "sluiting"),
            ("1 Schietpartij Marktplein Ergens ICnum 123456", "geweld"),
            ("2 Demonstratie Plein Ergens ICnum 123456", "openbare_orde"),
            ("P 2 BXX-10 Uitval nutsvoorz. (elektriciteit) Dorpsweg Ergens", "nutsvoorziening"),
            ("Brug Ergens vrijhouden voor hulpdiensten", "brug"),
            ("P 2 BXX-11 Herbezet./kazerneren (herbezetting) Kazerne Ergens", "herbezetting"),
            ("Graag contact OC 123456", "contact"),
            ("B1 Ergens (Graag contact MKA)", "besteld"),
            ("Spoorwegongeval (persoon) Ow Spoorweg 1.2 Ergens", "ongeval_spoor"),
            ("P 1 01 Woning/Woongebouw Dorpsstraat Ergens", "woningbrand"),
            ("Prio 4 A12 Li 3,5 ERGENS Zieke/dode dieren", "dier"),
            ("Prio 2 A20 Re 45,8 ERGENS Verdacht voer-/vaartuig", "verdacht"),
            ("Prio 2 A44 Li 14,0 ERGENS Bijzondere verkeerszaken", "verkeer"),
            ("Prio 1: Vaartuig man overboord / XX1", "te_water"),
            ("HELI INZET", "traumaheli"),
            ("P 2 Gaarne bellen MKB", "contact"),
            ("A2 Ambu 01234 VWS Dieren Rit 123456", "vws"),
        ] {
            assert_eq!(soort(t), Some(s), "{t}");
        }
        assert_eq!(soort("A1 13162 Van Ostadestraat 1072 Amsterdam"), Some("ambulancerit"));
        assert_eq!(soort("A2 Ergens rit: 123456 (Directe inzet: ja)"), Some("ambulancerit"));
        assert_eq!(soort("A0 (DIA: ja) AMBU 01234 Dorpsstraat Ergens"), Some("ambulancerit"));
        assert_eq!(soort("A12 Ergens"), None);
        assert_eq!(soort("Passage Ergens"), None);
        assert_eq!(soort_naam("ambulancerit"), "Ambulancerit (A0/A1/A2)");
        assert_eq!(soort_naam("co"), "CO-melder");
        assert_eq!(ziekenhuis("B2 AZLDP (88) SEH Simon Smitweg LEIDDP : 16175"), Some("Alrijne, Leiderdorp"));
        assert_eq!(ziekenhuis("B2 LUMC (J9-P) Thorax Chirurgie"), Some("LUMC, Leiden"));
        assert_eq!(ziekenhuis("A1 Kerkstraat Delft"), None);
    }
}
