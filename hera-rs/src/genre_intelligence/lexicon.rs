//! Curated Latin / Open-Format artist lexicon, remix/edit overrides, and leaf-folder keywords.

use super::taxonomy::{normalize_ascii_lower, BoothGenreFamily};

pub fn classify_explicit_remix_or_edit(title_norm: &str) -> Option<(BoothGenreFamily, f32)> {
    const RULES: &[(&str, BoothGenreFamily, f32)] = &[
        (
            "afro version|afro mix|afro house|afrohouse|afrobeat",
            BoothGenreFamily::AfroHouse,
            0.94,
        ),
        (
            "guaracha|aleteo|house brasilero|tech house",
            BoothGenreFamily::GuarachaAleteoTech,
            0.92,
        ),
        (
            "merengueton|el merengue|si antes te hubiera conocido|menos el cora|priti|no tiene sentido",
            BoothGenreFamily::MerenguetonModerno,
            0.93,
        ),
        (
            "salsa baul|salsa romantica|version salsa",
            BoothGenreFamily::SalsaBaulRomantica,
            0.93,
        ),
        (
            "salsa choque|salsa brava",
            BoothGenreFamily::SalsaBravaChoque,
            0.92,
        ),
        (
            "bachata version|bachata remix|version bachata",
            BoothGenreFamily::Bachata,
            0.92,
        ),
        (
            "dembow remix|reparto remix",
            BoothGenreFamily::DembowReparto,
            0.90,
        ),
    ];
    for (pat, fam, conf) in RULES {
        if pat.split('|').any(|kw| title_norm.contains(kw)) {
            return Some((*fam, *conf));
        }
    }
    None
}

fn primary_artist_norm(artist_raw: &str) -> String {
    let raw_cut = artist_raw.split([',', ';']).next().unwrap_or(artist_raw);
    let norm = normalize_ascii_lower(raw_cut);
    for sep in [" feat ", " ft ", " vs ", " x ", " & "] {
        if let Some(idx) = norm.find(sep) {
            return norm[..idx].trim().to_string();
        }
    }
    norm
}

pub fn classify_by_curated_lexicon(
    artist_raw_or_norm: &str,
    title_norm: &str,
) -> Option<(BoothGenreFamily, u16, f32)> {
    let primary = primary_artist_norm(artist_raw_or_norm);
    let artist_norm = normalize_ascii_lower(artist_raw_or_norm);
    let primary_padded = format!(" {primary} ");
    let joined = format!(" {artist_norm} {title_norm} ");
    const RULES: &[(&str, BoothGenreFamily, u16, f32)] = &[
        ("alleh|yorghaki|merengueton", BoothGenreFamily::MerenguetonModerno, 2025, 0.95),
        ("sandy papo|sandy & papo|proyecto uno|proyecto 1|ilegales|fulanito|diveana|miguel moly|roberto antonio|fantasmas del caribe|zona rica|natusha|karolina|la makina|los excelentes|calle ciega|grupo karu|karu", BoothGenreFamily::Tecnomerengue, 1996, 0.94),
        ("wilfrido vargas|sergio vargas|eddy herrera|elvis crespo|olga tanon|milly quezada|tono rosario|hermanos rosario|rubby perez|grupo mania|kinito mendez|bonny cepeda", BoothGenreFamily::MerengueClasico, 1994, 0.92),
        ("tony vega|grupo niche|los titanes|frankie ruiz|eddie santiago|jerry rivera|gilberto santa rosa|maelo ruiz|willie gonzalez|luis enrique|rey ruiz|tito rojas|lalo rodriguez|paquito guzman|guayacan|adolescentes|salserin|marc anthony|mickey taveras|antonio cartagena|banny kosta|miles pena|manolo lezcano|victor manuelle|hildemaro|nino segarra|pedro conga|tito nieves|david pabon", BoothGenreFamily::SalsaBaulRomantica, 1994, 0.94),
        ("hector lavoe|willie colon|fania|oscar d leon|oscar d'leon|dimension latina|gran combo|joe arroyo|celia cruz|sonora poncena|richie ray|ruben blades|chiquito team|cheo feliciano|ismael miranda", BoothGenreFamily::SalsaBravaChoque, 1984, 0.92),
        ("romeo santos|aventura|prince royce|prince roys|zacarias ferreira|frank reyes|anthony santos|raulin rodriguez|hector acosta|monchy|toby love|xtreme|grupo extra|elvis martinez|joe veras|luis vargas", BoothGenreFamily::Bachata, 2012, 0.92),
        ("daddy yankee|don omar|wisin|yandel|tego calderon|ivy queen|plan b|zion lennox|hector el father|hector y tito|alexis fido|trebol clan|rkm|jowell|randy|arcangel|de la ghetto|nicky jam|farruko|baby rasta|cosculluela|j alvarez|mishelle master|la factoria|el chombo", BoothGenreFamily::ReggaetonOldSchool, 2006, 0.93),
        ("feid|bad bunny|karol g|rauw alejandro|myke towers|ryan castro|blessd|quevedo|dei v|floyymenor|cris mj|ozuna|j balvin|maluma|j quiles|justin quiles|omar courtz|danny ocean|sech|anuel|casper|nio garcia|jhay cortez|jhayco|jerry di|bellakath|dani flow|guaynaa|becky g|beele|manuel turizo|eladio carrion|mora|lenny tavarez|darell|young miko|kapo", BoothGenreFamily::ReggaetonActualPerreo, 2023, 0.93),
        ("el alfa|rochy rd|chimbala|tokischa|bebeshito|bulin 47|kiko el crazy|yailin|kevin wai", BoothGenreFamily::DembowReparto, 2023, 0.92),
        ("keinemusik|black coffee|adam port|rampa|hugel|caiiro|da capo|enoo napa|&me", BoothGenreFamily::AfroHouse, 2023, 0.93),
        ("fumaratto|victor cardenas|daniel parranda|marcela reyes|deorro|gordo|davidj", BoothGenreFamily::GuarachaAleteoTech, 2023, 0.91),
        ("carlos vives|diomedes diaz|binomio de oro|silvestre dangond|angeles azules|sonora dinamita|pastor lopez|rodolfo aicardi|los diablitos|los inquietos|jorge celedon|jean carlos centeno|kaleth morales|nelson velasquez|combinacion vallenata|sentir vallenato|renovacion vallenata", BoothGenreFamily::CumbiaVallenato, 2004, 0.91),
        ("guaco|maracaibo 15|cardenales del exito|gran coquivacoa|billo", BoothGenreFamily::HoraLocaGaitas, 1998, 0.91),
        ("reynaldo armas|luis silva|jorge guerrero|vitico castillo|yeison jimenez|jessi uribe|paola jara|dario gomez|carin leon|christian nodal|grupo frontera|ana gabriel|vicente fernandez|marco antonio solis", BoothGenreFamily::LlaneraDespecho, 2015, 0.91),
    ];
    if !primary.is_empty() {
        for (pat, fam, year, conf) in RULES {
            if pat
                .split('|')
                .any(|tok| primary_padded.contains(&format!(" {tok} ")) || primary == tok)
            {
                return Some((*fam, *year, *conf));
            }
        }
    }
    for (pat, fam, year, conf) in RULES {
        if pat
            .split('|')
            .any(|tok| joined.contains(&format!(" {tok} ")))
        {
            return Some((*fam, *year, *conf));
        }
    }
    None
}

fn match_kw_rules(hay: &str) -> Option<(BoothGenreFamily, f32)> {
    const KW_RULES: &[(&str, BoothGenreFamily, f32)] = &[
        ("merengueton", BoothGenreFamily::MerenguetonModerno, 0.88),
        (
            "tecnomerengue|euro merengue|merengue house",
            BoothGenreFamily::Tecnomerengue,
            0.88,
        ),
        (
            "salsa baul|salsa romantica|salsa casino",
            BoothGenreFamily::SalsaBaulRomantica,
            0.88,
        ),
        (
            "salsa brava|salsa choque",
            BoothGenreFamily::SalsaBravaChoque,
            0.84,
        ),
        (
            "reggaeton old school|old school perreo|clasico reggaeton",
            BoothGenreFamily::ReggaetonOldSchool,
            0.88,
        ),
        (
            "afro house|melodic afro|afrohouse|afrobeat|melodic house|deep house|progressive",
            BoothGenreFamily::AfroHouse,
            0.86,
        ),
        (
            "guaracha|aleteo|latin tech|tech house|tribal|house brasilero",
            BoothGenreFamily::GuarachaAleteoTech,
            0.84,
        ),
        ("bachata", BoothGenreFamily::Bachata, 0.86),
        ("dembow|reparto", BoothGenreFamily::DembowReparto, 0.85),
        (
            "perreo|reggaeton|urbano",
            BoothGenreFamily::ReggaetonActualPerreo,
            0.84,
        ),
        ("merengue", BoothGenreFamily::MerengueClasico, 0.82),
        ("salsa", BoothGenreFamily::SalsaBaulRomantica, 0.80),
        ("cumbia|vallenato", BoothGenreFamily::CumbiaVallenato, 0.85),
        (
            "hora loca|gaita|tambor|calipso|carnaval",
            BoothGenreFamily::HoraLocaGaitas,
            0.85,
        ),
        (
            "llanera|despecho|popular|joropo|ranchera",
            BoothGenreFamily::LlaneraDespecho,
            0.85,
        ),
    ];
    for (pat, fam, conf) in KW_RULES {
        if pat.split('|').any(|kw| hay.contains(kw)) {
            return Some((*fam, *conf));
        }
    }
    None
}

pub fn classify_by_tags_or_folder(
    tags_genre: &[String],
    folder: &str,
    title_norm: &str,
) -> Option<(BoothGenreFamily, f32)> {
    // 1. Leaf-folder-first path scan so `05_Salsa_y_Bachata/Bachata/song.mp3` resolves as Bachata
    let mut segs: Vec<&str> = folder
        .split(['/', '\\'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if segs.last().is_some_and(|s| {
        let lo = s.to_ascii_lowercase();
        [
            ".mp3", ".mp4", ".wav", ".flac", ".m4a", ".webm", ".mkv", ".mov", ".ogg", ".aac",
        ]
        .iter()
        .any(|ext| lo.ends_with(ext))
    }) {
        segs.pop();
    }
    for seg in segs.into_iter().rev() {
        let seg_norm = normalize_ascii_lower(seg);
        if let Some(hit) = match_kw_rules(&seg_norm) {
            return Some(hit);
        }
    }
    // 2. Explicit ID3 / tag genres, then title keywords
    let mut hay = String::new();
    for t in tags_genre {
        hay.push(' ');
        hay.push_str(&normalize_ascii_lower(t));
    }
    hay.push(' ');
    hay.push_str(title_norm);
    match_kw_rules(&hay)
}
