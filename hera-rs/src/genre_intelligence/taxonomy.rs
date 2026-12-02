//! 14 Booth Genre Families (`Genre × Era`) & Curated Latin / Open-Format Lexicon.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum BoothGenreFamily {
    Unknown = 0,
    Tecnomerengue = 1,
    MerenguetonModerno = 2,
    MerengueClasico = 3,
    SalsaBaulRomantica = 4,
    SalsaBravaChoque = 5,
    ReggaetonOldSchool = 6,
    ReggaetonActualPerreo = 7,
    DembowReparto = 8,
    AfroHouse = 9,
    GuarachaAleteoTech = 10,
    Bachata = 11,
    CumbiaVallenato = 12,
    HoraLocaGaitas = 13,
    LlaneraDespecho = 14,
}

const NAMES: [&str; 15] = [
    "Unknown",
    "Tecnomerengue",
    "MerenguetonModerno",
    "MerengueClasico",
    "SalsaBaulRomantica",
    "SalsaBravaChoque",
    "ReggaetonOldSchool",
    "ReggaetonActualPerreo",
    "DembowReparto",
    "AfroHouse",
    "GuarachaAleteoTech",
    "Bachata",
    "CumbiaVallenato",
    "HoraLocaGaitas",
    "LlaneraDespecho",
];

const LABELS_ES: [&str; 15] = [
    "Sin Clasificar",
    "Tecnomerengue / Euro-Merengue",
    "Merenguetón Moderno",
    "Merengue Clásico",
    "Salsa Baúl / Romántica",
    "Salsa Brava / Choque",
    "Reggaetón Old School",
    "Reggaetón Actual / Perreo",
    "Dembow / Reparto",
    "Afro House / Melodic",
    "Guaracha / Aleteo / Tech",
    "Bachata",
    "Cumbia / Vallenato",
    "Hora Loca / Gaitas",
    "Llanera / Despecho",
];

const ERA_WINDOWS: [(u16, u16); 15] = [
    (2015, 2025),
    (1990, 1999),
    (2022, 2026),
    (1986, 2002),
    (1988, 2002),
    (1974, 2010),
    (2001, 2012),
    (2018, 2026),
    (2018, 2026),
    (2018, 2026),
    (2017, 2026),
    (2004, 2024),
    (1992, 2022),
    (1985, 2015),
    (2005, 2025),
];

impl BoothGenreFamily {
    pub const fn code(self) -> u8 {
        self as u8
    }

    pub const fn from_code(code: u8) -> Self {
        match code {
            1 => Self::Tecnomerengue,
            2 => Self::MerenguetonModerno,
            3 => Self::MerengueClasico,
            4 => Self::SalsaBaulRomantica,
            5 => Self::SalsaBravaChoque,
            6 => Self::ReggaetonOldSchool,
            7 => Self::ReggaetonActualPerreo,
            8 => Self::DembowReparto,
            9 => Self::AfroHouse,
            10 => Self::GuarachaAleteoTech,
            11 => Self::Bachata,
            12 => Self::CumbiaVallenato,
            13 => Self::HoraLocaGaitas,
            14 => Self::LlaneraDespecho,
            _ => Self::Unknown,
        }
    }

    pub const fn as_str(self) -> &'static str {
        NAMES[self as usize]
    }
    pub const fn display_label_es(self) -> &'static str {
        LABELS_ES[self as usize]
    }
    pub const fn default_era_window(self) -> (u16, u16) {
        ERA_WINDOWS[self as usize]
    }

    pub const fn default_era_midpoint(self) -> u16 {
        let (a, b) = self.default_era_window();
        (a + b) / 2
    }

    pub const fn is_salsa(self) -> bool {
        matches!(self, Self::SalsaBaulRomantica | Self::SalsaBravaChoque)
    }

    pub const fn is_perreo_urbano(self) -> bool {
        matches!(
            self,
            Self::ReggaetonOldSchool | Self::ReggaetonActualPerreo | Self::DembowReparto
        )
    }

    /// Coarse booth macro-genre block ID used to keep Crossover/Variado sets grouped in
    /// contiguous pure blocks (never interleaving Salsa -> Reggaeton -> Salsa song-by-song).
    pub const fn macro_block_key(self) -> u8 {
        match self {
            Self::Unknown => 0,
            Self::SalsaBaulRomantica | Self::SalsaBravaChoque => 1,
            Self::ReggaetonOldSchool | Self::ReggaetonActualPerreo => 2,
            Self::DembowReparto => 3,
            Self::Bachata => 4,
            Self::MerengueClasico | Self::Tecnomerengue => 5,
            Self::MerenguetonModerno => 6,
            Self::AfroHouse | Self::GuarachaAleteoTech => 7,
            Self::CumbiaVallenato => 8,
            Self::HoraLocaGaitas => 9,
            Self::LlaneraDespecho => 10,
        }
    }

    pub fn from_str_name(raw: &str) -> Option<Self> {
        let norm = normalize_ascii_lower(raw);
        if norm.is_empty() {
            return None;
        }
        if let Ok(code) = norm.parse::<u8>() {
            let fam = Self::from_code(code);
            return (fam != Self::Unknown).then_some(fam);
        }
        for c in 1..=14_u8 {
            let fam = Self::from_code(c);
            if normalize_ascii_lower(fam.as_str()) == norm
                || norm.replace(' ', "") == fam.as_str().to_ascii_lowercase()
            {
                return Some(fam);
            }
        }
        classify_by_tags_or_folder(&[raw.to_string()], "", &norm).map(|(f, _)| f)
    }
}

pub fn normalize_ascii_lower(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut prev_space = true;
    for ch in input.chars() {
        let mapped = match ch {
            'á' | 'à' | 'ä' | 'â' | 'Á' | 'À' | 'Ä' | 'Â' => 'a',
            'é' | 'è' | 'ë' | 'ê' | 'É' | 'È' | 'Ë' | 'Ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' | 'Í' | 'Ì' | 'Ï' | 'Î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' | 'Ó' | 'Ò' | 'Ö' | 'Ô' => 'o',
            'ú' | 'ù' | 'ü' | 'û' | 'Ú' | 'Ù' | 'Ü' | 'Û' => 'u',
            'ñ' | 'Ñ' => 'n',
            '_' | '-' | '/' | '\\' | '.' | ',' | '(' | ')' | '[' | ']' => ' ',
            c => c.to_ascii_lowercase(),
        };
        if mapped.is_ascii_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
        } else {
            out.push(mapped);
            prev_space = false;
        }
    }
    out.trim().to_string()
}

pub use super::lexicon::{
    classify_by_curated_lexicon, classify_by_tags_or_folder, classify_explicit_remix_or_edit,
};
