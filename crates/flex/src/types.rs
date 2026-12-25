use std::fmt;

/// Capcode: het adres van een pager (of groep pagers).
///
/// Conventioneel geschreven als 7 cijfers met voorloopnullen (`0120901`);
/// multimon-ng schrijft 9 cijfers (`000120901`). Intern gewoon een getal, zodat het
/// past bij de `capcodes: [u64]` in de bestaande `p2000/<node>/msg`-payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Capcode(pub u32);

impl Capcode {
    /// Capcode uit een FLEX "short address" (één adreswoord).
    ///
    /// Te verifiëren tegen echte frames: volgens de publieke multimon-ng-implementatie is
    /// capcode = adres - 0x8000 voor korte adressen. Lange adressen (twee woorden) zijn
    /// nog niet uitgewerkt (BOUWPLAN fase 3).
    pub fn uit_kort_adres(adres: u32) -> Option<Self> {
        adres.checked_sub(0x8000).map(Capcode)
    }
}

impl fmt::Display for Capcode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:07}", self.0)
    }
}

/// Snelheid en aantal FSK-niveaus. P2000 gebruikt in de praktijk 1600 bps 2-FSK.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Snelheid {
    B1600F2,
    B1600F4,
    B3200F2,
    B3200F4,
    B6400F4,
}

impl Snelheid {
    /// Uit de `bps/niveaus`-notatie van multimon-ng (`1600/2`).
    pub fn uit_bps_niveaus(bps: u32, niveaus: u32) -> Option<Self> {
        Some(match (bps, niveaus) {
            (1600, 2) => Self::B1600F2,
            (1600, 4) => Self::B1600F4,
            (3200, 2) => Self::B3200F2,
            (3200, 4) => Self::B3200F4,
            (6400, 4) => Self::B6400F4,
            _ => return None,
        })
    }

    pub fn bps(self) -> u32 {
        match self {
            Self::B1600F2 | Self::B1600F4 => 1600,
            Self::B3200F2 | Self::B3200F4 => 3200,
            Self::B6400F4 => 6400,
        }
    }
}

/// FLEX-fase (A t/m D). Bij 1600/2 is er alleen fase A.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fase {
    A,
    B,
    C,
    D,
}

/// Fragmentvlag zoals multimon-ng en de T-Echo-decoder die tonen (`K` gezien).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fragment {
    /// `K`: compleet bericht.
    Compleet,
    /// `F`: eerste fragment, er volgt meer.
    Fragment,
    /// `C`: vervolg van een eerder fragment.
    Vervolg,
    /// Andere letter: bewaren, niet weggooien (te onderzoeken).
    Anders(char),
}

impl Fragment {
    pub fn uit_letter(c: char) -> Self {
        match c {
            'K' => Self::Compleet,
            'F' => Self::Fragment,
            'C' => Self::Vervolg,
            c => Self::Anders(c),
        }
    }

    pub fn letter(self) -> char {
        match self {
            Self::Compleet => 'K',
            Self::Fragment => 'F',
            Self::Vervolg => 'C',
            Self::Anders(c) => c,
        }
    }
}

/// Soort bericht. Let op: `ALN` betekent *alfanumeriek*, niet "ambulance".
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BerichtType {
    Alfanumeriek,
    Numeriek,
    Toon,
    Onbekend(String),
}

impl BerichtType {
    pub fn uit_code(code: &str) -> Self {
        match code {
            "ALN" => Self::Alfanumeriek,
            "NUM" => Self::Numeriek,
            "TON" => Self::Toon,
            other => Self::Onbekend(other.to_owned()),
        }
    }

    /// Code zoals in de bestaande payloads (`"type": "ALN"`).
    pub fn code(&self) -> &str {
        match self {
            Self::Alfanumeriek => "ALN",
            Self::Numeriek => "NUM",
            Self::Toon => "TON",
            Self::Onbekend(s) => s,
        }
    }
}

/// Eén gedecodeerd FLEX-bericht, onafhankelijk van de bron (eigen decoder of multimon-ng).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bericht {
    /// Tijd volgens de bron, als tekst (multimon-ng: lokale tijd `YYYY-MM-DD HH:MM:SS`).
    pub bron_tijd: Option<String>,
    pub snelheid: Snelheid,
    pub fase: Fase,
    pub fragment: Fragment,
    /// FLEX-cyclus 0..=14.
    pub cyclus: u8,
    /// FLEX-frame 0..=127.
    pub frame: u8,
    pub capcodes: Vec<Capcode>,
    pub soort: BerichtType,
    pub tekst: String,
}
