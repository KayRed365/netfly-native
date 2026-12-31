//! Lot 1.1 L1.3 — Matching STRICT du titre et de l'épisode.
//!
//! Règles absolues (mission Lot 1.1) :
//! 1. Ne JAMAIS retomber sur « n'importe quel fichier vidéo » si le titre ne
//!    correspond pas (l'ancien `candidates.clone()` en fallback était le bug).
//! 2. Distinguer les VARIANTES légitimes de titre (séparateurs `. _ -`, casse,
//!    accents, jetons qualité/source/year) des INCOMPATIBILITÉS réelles
//!    (« Vikings » ne doit pas matcher « Vikings Valhalla »).
//! 3. Détection SxxEyy / NxNN / « Season N … Episode M » conservée.
//! 4. Exclusions sample/trailer/proof/extras/bonus/featurette conservées.
//! 5. En cas de doute : Ambiguous (sélection utilisateur) ou NotFound —
//!    jamais un choix silencieux.

/// Extensions considérées comme vidéo (liste conservatrice volontaire).
pub const VIDEO_EXTS: &[&str] = &[
    "mkv", "mp4", "avi", "webm", "m4v", "mov", "ts", "m2ts", "mpg", "mpeg", "wmv", "flv", "ogv",
    "divx",
];

/// Jetons de TITRE tolérés (bruit de release, jamais discriminants) :
/// leur présence ou absence ne rend pas un fichier incompatible.
pub const NOISE_TOKENS: &[&str] = &[
    // résolutions / formats
    "480p",
    "576p",
    "720p",
    "1080p",
    "1440p",
    "2160p",
    "4k",
    "8k",
    "sd",
    "hd",
    // sources
    "web",
    "webdl",
    "webrip",
    "webrip",
    "bluray",
    "blu",
    "ray",
    "bdrip",
    "brrip",
    "dvdrip",
    "dvd",
    "hdtv",
    "hdrip",
    "cam",
    "hdcam",
    "ts",
    "tc",
    "screener",
    "remux",
    "uhd",
    // codecs / audio
    "x264",
    "x265",
    "h264",
    "h265",
    "h",
    "264",
    "265",
    "hevc",
    "avc",
    "av1",
    "aac",
    "ac3",
    "eac3",
    "ddp",
    "dd",
    "dts",
    "dtshd",
    "truehd",
    "atmos",
    "flac",
    "mp3",
    "opus",
    "aac2",
    "aac5",
    "5",
    "1",
    "7",
    "2",
    "0",
    "20",
    "51",
    "71",
    "10bit",
    "8bit",
    "hdr",
    "hdr10",
    "dv",
    "dolby",
    "vision",
    // groupes / plateformes / release tags
    "amzn",
    "nf",
    "netflix",
    "hmax",
    "hbo",
    "atvp",
    "dsnp",
    "pcok",
    "pmtp",
    "red",
    "itvx",
    "sky",
    "proper",
    "repack",
    "extended",
    "uncut",
    "remastered",
    "complete",
    "internal",
    "limited",
    "imax",
    "hybrid",
    "dual",
    "audio",
    "multiaudio",
    "multi",
    "sub",
    "subs",
    "subtitles",
    "fr",
    "vf",
    "vff",
    "vfi",
    "vo",
    "vost",
    "vostfr",
    "truefrench",
    "french",
    "english",
    // encodages de nom de fichier
    "xvid",
    "divx",
    "rarbg",
    "rarbgcom",
    "ettv",
    "ethd",
    "yts",
    "yify",
    "eztv",
    "tigole",
    "qxor",
    "psa",
    "galaxyrg",
    "wordwp",
    "nikt0",
    "d0ct0r",
    "m720p",
    "ign",
    "bts",
    "grp",
];

/// Jetons/années BRUIT uniquement si numériques plausibles (années 19xx-20xx).
fn is_year_token(tok: &str) -> bool {
    tok.len() == 4 && tok.chars().all(|c| c.is_ascii_digit()) && {
        let y: u32 = tok.parse().unwrap_or(0);
        (1900..=2100).contains(&y)
    }
}

/// Normalise un fragment de chemin de fichier pour comparaison :
/// minuscule, accents repliés, séparateurs `. _ -` → espace, chiffres
/// isolés conservés. Les jetons sont ensuite séparables par espaces.
pub fn normalize(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.to_lowercase().chars() {
        let mapped = match ch {
            'à' | 'â' | 'ä' | 'á' | 'ã' | 'å' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'ö' | 'õ' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            'ñ' => 'n',
            'ý' | 'ÿ' => 'y',
            'æ' => 'a', // simplification volontaire
            'œ' => 'o', // simplification volontaire
            'ª' | 'º' | '°' | '·' | '’' | '‘' | '´' | '`' | '\'' | '"' | '(' | ')' | '[' | ']'
            | '{' | '}' | ',' | ';' | '!' | '?' | '&' | '+' | '|' | '/' | '\\' | '@' | '#'
            | '$' | '%' | '^' | '*' | '=' | '<' | '>' | '~' => ' ',
            c => c,
        };
        if mapped == '-' || mapped == '.' || mapped == '_' {
            out.push(' ');
        } else {
            out.push(mapped);
        }
    }
    // collapse whitespace
    let mut collapsed = String::with_capacity(out.len());
    let mut prev_space = false;
    for ch in out.chars() {
        if ch.is_whitespace() {
            if !prev_space {
                collapsed.push(' ');
            }
            prev_space = true;
        } else {
            collapsed.push(ch);
            prev_space = false;
        }
    }
    collapsed.trim().to_string()
}

pub fn tokens_of(normalized: &str) -> Vec<&str> {
    normalized.split_whitespace().collect()
}

/// Vrai si le chemin désigne un fichier vidéo (extension en fin de chemin).
pub fn is_video(path: &str) -> bool {
    let base = path.rsplit(['/', '\\']).next().unwrap_or(path);
    match base.rsplit_once('.') {
        Some((_, ext)) => VIDEO_EXTS.contains(&ext.to_ascii_lowercase().as_str()),
        None => false,
    }
}

/// Fichiers ANNEXES exclus des candidats : sample, trailer, proof, extras,
/// bonus, featurette, nfo, readme, dumps d'index de tracker, images de promo.
pub fn is_junk(path: &str) -> bool {
    let n = normalize(path);
    let toks = tokens_of(&n);
    const JUNK: &[&str] = &[
        "sample",
        "trailer",
        "proof",
        "extras",
        "extra",
        "bonus",
        "featurette",
        "nfo",
        "readme",
        "rarbg",
        "do",
        "not",
        "download",
        "requests",
        "www",
        "com",
        "domain",
    ];
    // « do not download » est un marqueur scène classique : 3 jetons seuls ne
    // suffisent pas — exiger le triplet consécutif.
    if toks.windows(3).any(|w| w == ["do", "not", "download"]) {
        return true;
    }
    // « rarbg.com.mp4 » etc. : « rarbg » suffit (match de jeton EXACT —
    // « community » ne matche jamais « com »).
    toks.iter()
        .any(|t| JUNK.contains(t) && *t != "do" && *t != "not" && *t != "download")
}

/// Episode détecté dans le chemin : (saison, épisode).
/// Formats supportés : S01E01, 1x05, « season 1 episode 5 » (variantes
/// séparateurs gérées par normalize). Un jeton de résolution « 1920x1080 »
/// ne matche PAS (4 chiffres ≠ saison 1-2 chiffres exigée + garde).
pub fn extract_episode(path: &str) -> (Option<u32>, Option<u32>) {
    let norm = normalize(path);
    let toks = tokens_of(&norm);
    // SxxEyy — jeton isolé « s01e05 » ou collé au titre « vikings01e05 » ?
    // On accepte le jeton exact ET le suffixe de jeton, mais jamais un nombre
    // de >2 chiffres pour la saison.
    for t in &toks {
        if let Some(se) = parse_se_token(t) {
            return se;
        }
    }
    // Forme SÉPARÉE : « s01 » puis « e02 » (Vikings-S01-E02, S01.E02).
    for i in 0..toks.len() {
        if is_season_token(toks[i]) {
            if let Some(e) = toks.get(i + 1).and_then(|t| ep_token_value(t)) {
                if let Ok(s) = toks[i][1..].parse::<u32>() {
                    if s > 0 && e > 0 {
                        return (Some(s), Some(e));
                    }
                }
            }
        }
    }
    // NxNN — jeton « 1x05 » (saison ≤ 2 chiffres pour éviter 1920x1080).
    for t in &toks {
        if let Some((a, b)) = t.split_once('x') {
            let parse_ok = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
            if a.len() <= 2 && b.len() <= 3 && parse_ok(a) && parse_ok(b) {
                if let (Ok(s), Ok(e)) = (a.parse::<u32>(), b.parse::<u32>()) {
                    if s > 0 && e > 0 {
                        return (Some(s), Some(e));
                    }
                }
            }
        }
    }
    // Season N … Episode M — phrase explicite.
    if let Some(i) = toks.iter().position(|t| *t == "season") {
        if let Some(s) = toks.get(i + 1).and_then(|t| t.parse::<u32>().ok()) {
            // episode immédiatement après, ou avec des mots intercalés (jusqu'à 2 jetons)
            for k in 1..=3 {
                if let Some(m) = toks.get(i + 1 + k) {
                    if *m == "episode" {
                        if let Some(e) = toks.get(i + 2 + k).and_then(|t| t.parse::<u32>().ok()) {
                            return (Some(s), Some(e));
                        }
                    }
                    if let Some(e) = parse_ep_prefix(m) {
                        return (Some(s), Some(e));
                    }
                }
            }
            // « season 1 » seul → saison connue, épisode inconnu.
            return (Some(s), None);
        }
    }
    (None, None)
}

fn parse_se_token(t: &str) -> Option<(Option<u32>, Option<u32>)> {
    // cherche le motif s\d{1,2}e\d{1,3} n'importe où dans le jeton
    let bytes = t.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b's' {
            // lire 1-2 chiffres
            let mut j = i + 1;
            let start = j;
            while j < bytes.len() && bytes[j].is_ascii_digit() && j - start <= 2 {
                j += 1;
            }
            let digits = &t[start..j];
            if !digits.is_empty() && digits.len() <= 2 && j < bytes.len() && bytes[j] == b'e' {
                let mut k = j + 1;
                let estart = k;
                while k < bytes.len() && bytes[k].is_ascii_digit() && k - estart <= 3 {
                    k += 1;
                }
                let ed = &t[estart..k];
                if !ed.is_empty() && ed.len() <= 3 {
                    // le jeton doit se TERMINER là (pas « s01e05x265 »)
                    let rest_is_noise = t[k..]
                        .chars()
                        .all(|c| c == 'p' || c.is_ascii_digit() || c == 'i');
                    if rest_is_noise || k == t.len() {
                        if let (Ok(s), Ok(e)) = (digits.parse::<u32>(), ed.parse::<u32>()) {
                            if s > 0 && e > 0 {
                                return Some((Some(s), Some(e)));
                            }
                        }
                    }
                }
            }
        }
        i += 1;
    }
    None
}

/// Jeton saison isolé « s01 » (S01-E02).
fn is_season_token(t: &str) -> bool {
    t.len() <= 3
        && t.starts_with('s')
        && t[1..].chars().all(|c| c.is_ascii_digit())
        && t[1..].len() == 2
}

/// Valeur d'un jeton épisode isolé « e02 » / « ep02 » / « episode02 ».
fn ep_token_value(t: &str) -> Option<u32> {
    let v = t
        .strip_prefix("episode")
        .or_else(|| t.strip_prefix("ep"))
        .or_else(|| {
            if t.starts_with('e') && t[1..].chars().all(|c| c.is_ascii_digit()) && t.len() > 1 {
                Some(&t[1..])
            } else {
                None
            }
        })?;
    if v.is_empty() || v.len() > 3 || !v.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    v.parse().ok().filter(|e| *e > 0)
}

fn parse_ep_prefix(t: &str) -> Option<u32> {
    // « ep5 » / « episode5 »
    let t = t.strip_prefix("episode").or_else(|| t.strip_prefix("ep"))?;
    if !t.is_empty() && t.len() <= 3 && t.chars().all(|c| c.is_ascii_digit()) {
        t.parse().ok().filter(|e| *e > 0)
    } else {
        None
    }
}

/// Jetons de TITRE d'un fichier : NOM DE FICHIER (sans dossier — « TV.Pack/ »
/// etc. ne doit pas rendre un fichier incompatible) sans extension, coupé
/// avant le premier marqueur d'épisode (S01E01 / 1x05 / season N), bruit retiré.
pub fn title_tokens(path: &str) -> Vec<String> {
    // 1. nom de fichier sans extension
    let base = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let no_ext = match base.rsplit_once('.') {
        // l'extension « .mkv » est retirée ; un point final sans extension
        // connue est conservé (il fait partie du titre)
        Some((stem, ext)) if VIDEO_EXTS.contains(&ext.to_ascii_lowercase().as_str()) => stem,
        _ => base,
    };
    // 2. normalisation
    let norm = normalize(no_ext);
    // 3. couper au premier marqueur d'épisode
    let mut title_part = norm.as_str();
    if let Some(cut) = first_marker_cut(&norm) {
        title_part = &norm[..cut];
    }
    // 4. jetons sans bruit ni résidus de marqueur
    tokens_of(title_part)
        .into_iter()
        .filter(|t| !NOISE_TOKENS.contains(t))
        .filter(|t| !is_year_token(t))
        .filter(|t| !matches!(*t, "season" | "episode" | "ep" | "saison"))
        .filter(|t| !is_marker_residue(t))
        .map(String::from)
        .collect()
}

/// Offset du PREMIER marqueur d'épisode dans la chaîne normalisée :
/// « sNNEmm », le mot « season », ou un jeton NxNN (garde anti-résolution :
/// la saison fait au plus 2 chiffres).
/// Résidus de marqueurs d'épisode dans le titre (« s01 », « e02 ») et
/// résolutions (« 1920x1080 ») — bruit, jamais discriminant.
fn is_marker_residue(t: &str) -> bool {
    if is_season_token(t) || ep_token_value(t).is_some() {
        return true;
    }
    if let Some((a, b)) = t.split_once('x') {
        let ok = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
        if a.len() >= 3 && b.len() >= 3 && ok(a) && ok(b) {
            return true; // 1920x1080, 1280x720…
        }
    }
    false
}

fn first_marker_cut(norm: &str) -> Option<usize> {
    let mut earliest: Option<usize> = None;
    // « sNNEmm »
    let bytes = norm.as_bytes();
    for i in 0..bytes.len() {
        if bytes[i] == b's' {
            let mut j = i + 1;
            while j < bytes.len() && bytes[j].is_ascii_digit() && j - i <= 3 {
                j += 1;
            }
            if j > i + 1 && j < bytes.len() && bytes[j] == b'e' {
                let mut k = j + 1;
                while k < bytes.len() && bytes[k].is_ascii_digit() {
                    k += 1;
                }
                if k > j + 1 {
                    earliest = Some(i);
                    break;
                }
            }
        }
    }
    // jeton « s01 » isolé (forme séparée S01-E02)
    let mut off = 0usize;
    for tok in norm.split(' ') {
        if is_season_token(tok) {
            earliest = Some(earliest.map_or(off, |e: usize| e.min(off)));
            break;
        }
        off += tok.len() + 1;
    }
    // mot « season »
    if let Some(pos) = norm.find("season") {
        earliest = Some(earliest.map_or(pos, |e: usize| e.min(pos)));
    }
    // jeton « 1x05 »
    let mut offset = 0usize;
    for tok in norm.split(' ') {
        let is_nxnn = tok
            .split_once('x')
            .and_then(|(a, b)| {
                let ok = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_digit());
                if a.len() <= 2 && b.len() <= 3 && ok(a) && ok(b) {
                    a.parse::<u32>().ok().zip(b.parse::<u32>().ok())
                } else {
                    None
                }
            })
            .is_some_and(|(s, e)| s > 0 && e > 0);
        if is_nxnn {
            earliest = Some(earliest.map_or(offset, |e: usize| e.min(offset)));
            break;
        }
        offset += tok.len() + 1;
    }
    earliest
}

/// Jetons du titre demandé (normalisés, sans bruit ni résidus de marqueur —
/// « Vikings S01 » demandé « Vikings » est la même identité).
pub fn request_tokens(title: &str) -> Vec<String> {
    tokens_of(&normalize(title))
        .into_iter()
        .filter(|t| !NOISE_TOKENS.contains(t))
        .filter(|t| !is_year_token(t))
        .filter(|t| !matches!(*t, "season" | "episode" | "ep" | "saison"))
        .filter(|t| !is_marker_residue(t))
        .map(String::from)
        .collect()
}

/// Compatibilité STRICTE : les jetons de titre du fichier doivent être
/// EXACTEMENT l'ensemble des jetons demandés (après retrait du bruit).
/// - variante légitime (« the.last.of.us » vs « The Last of Us ») → vrai ;
/// - incompatibilité (« Vikings Valhalla » demandé « Vikings ») → faux.
pub fn title_compatible(path: &str, requested: &[String]) -> bool {
    if requested.is_empty() {
        return false;
    }
    let mut file_tokens = title_tokens(path);
    file_tokens.sort();
    file_tokens.dedup();
    let mut req: Vec<String> = requested.to_vec();
    req.sort();
    req.dedup();
    file_tokens == req
}

/// Résultat de la sélection stricte d'un épisode.
#[derive(Debug, Clone, PartialEq)]
pub enum Pick {
    /// Un seul fichier correspond : index sûr.
    Single(usize),
    /// Plusieurs fichiers correspondent au S/E demandé : AMBIGUÏTÉ —
    /// sélection utilisateur obligatoire, jamais de choix silencieux.
    Ambiguous(Vec<usize>),
    /// Aucun fichier dont le titre correspond au titre demandé : les
    /// fichiers vidéo non-annexes sont renvoyés pour sélection manuelle.
    NotFound,
}

#[derive(Debug, Clone)]
pub struct EpisodeRef<'a> {
    pub title: &'a str,
    pub season: Option<u32>,
    pub episode: Option<u32>,
}

/// Sélection STRICTE parmi les fichiers du torrent.
/// `files` : chemins relatifs indexés par position (métadonnées librqbit —
/// pour un torrent multi-fichiers, relative_filename NE contient PAS le nom
/// du torrent). `torrent_name` : nom du torrent, utilisé UNIQUEMENT comme
/// identité de secours : un fichier au nom générique (« S01E02.mkv »,
/// « episode-2.bin ») n'est accepté que si LE NOM DU TORRENT correspond au
/// titre demandé ET que le fichier porte le marqueur S/E demandé. Jamais
/// un choix par défaut silencieux.
pub fn pick_episode_file(files: &[&str], ep: &EpisodeRef, torrent_name: Option<&str>) -> Pick {
    let req = request_tokens(ep.title);
    let name_matches = torrent_name
        .map(|n| !request_tokens(n).is_empty() && request_tokens(n) == req)
        .unwrap_or(false);
    let mut matched: Vec<usize> = Vec::new();
    let mut video_non_junk: Vec<usize> = Vec::new();
    for (i, path) in files.iter().enumerate() {
        if !is_video(path) || is_junk(path) {
            continue;
        }
        video_non_junk.push(i);
        // Compatible si : (a) le TITRE DU FICHIER correspond exactement, ou
        // (b) fallback strict : nom du torrent compatible ET le fichier n'a
        // AUCUN titre propre (nom générique « S01E02.mkv ») — un fichier au
        // nom d'une autre série reste rejeté même si le nom du torrent matche.
        if !title_compatible(path, &req) && !(name_matches && title_tokens(path).is_empty()) {
            continue;
        }
        let (fs, fe) = extract_episode(path);
        let season_ok = match (ep.season, fs) {
            (Some(want), Some(got)) => want == got,
            (Some(_), None) => false, // saison demandée : le fichier doit l'annoncer
            (None, _) => true,
        };
        let ep_ok = match (ep.episode, fe) {
            (Some(want), Some(got)) => want == got,
            (Some(_), None) => false,
            (None, _) => true,
        };
        if season_ok && ep_ok {
            matched.push(i);
        }
    }
    match matched.len() {
        1 => Pick::Single(matched[0]),
        0 => Pick::NotFound,
        _ => Pick::Ambiguous(matched),
    }
}

/// Garde de sélection MANUELLE (L1.2) : l'index choisi par l'utilisateur doit
/// désigner un vrai fichier vidéo non-annexe, dans les bornes.
pub fn validate_manual_index(files: &[&str], index: usize) -> Result<(), String> {
    let Some(path) = files.get(index) else {
        return Err(format!(
            "PLAY_ERROR_INVALID_FILE_INDEX: index {} hors bornes (0-{})",
            index,
            files.len().saturating_sub(1)
        ));
    };
    if !is_video(path) {
        return Err(format!(
            "PLAY_ERROR_NOT_VIDEO: le fichier « {path} » n'est pas une vidéo"
        ));
    }
    if is_junk(path) {
        return Err(format!(
            "PLAY_ERROR_NOT_VIDEO: « {path} » est un fichier annexe (sample/trailer/extras)"
        ));
    }
    Ok(())
}

/* ------------------------------------------------------------------ */
/* Tests unitaires L1.3 — titres similaires, alias, saisons            */
/* différentes, torrents multi-séries.                                 */
/* ------------------------------------------------------------------ */
#[cfg(test)]
mod tests {
    use super::*;

    fn files<'a>(v: &[&'a str]) -> Vec<&'a str> {
        v.to_vec()
    }

    #[test]
    fn vikings_s01e01_basique() {
        let f = files(&[
            "Vikings.S01E01.720p.WEB-DL.x264-GRP.mkv",
            "Vikings.S01E02.720p.mkv",
        ]);
        let pick = pick_episode_file(
            &f,
            &EpisodeRef {
                title: "Vikings",
                season: Some(1),
                episode: Some(1),
            },
            None,
        );
        assert_eq!(pick, Pick::Single(0));
    }

    #[test]
    fn variantes_separateurs_point_espace_tiret() {
        let f = files(&[
            "vikings s01e01 720p.mkv",
            "Vikings-S01-E02.mkv",
            "vikings_s01e03.webm",
        ]);
        assert_eq!(
            pick_episode_file(
                &f,
                &EpisodeRef {
                    title: "VIKINGS",
                    season: Some(1),
                    episode: Some(2)
                },
                None
            ),
            Pick::Single(1)
        );
        assert_eq!(
            pick_episode_file(
                &f,
                &EpisodeRef {
                    title: "vikings",
                    season: Some(1),
                    episode: Some(3)
                },
                None
            ),
            Pick::Single(2)
        );
    }

    #[test]
    fn format_saison_phrase() {
        let f = files(&["Vikings Season 1 Episode 1.mkv"]);
        assert_eq!(
            pick_episode_file(
                &f,
                &EpisodeRef {
                    title: "Vikings",
                    season: Some(1),
                    episode: Some(1)
                },
                None
            ),
            Pick::Single(0)
        );
    }

    #[test]
    fn format_nxnn() {
        let f = files(&["Vikings 1x05.mkv", "Vikings 2x05.mkv"]);
        assert_eq!(
            pick_episode_file(
                &f,
                &EpisodeRef {
                    title: "Vikings",
                    season: Some(2),
                    episode: Some(5)
                },
                None
            ),
            Pick::Single(1)
        );
    }

    #[test]
    fn resolution_pas_un_episode() {
        let f = files(&["Show.Pack.1920x1080.mkv"]);
        // pas de S/E détecté → demande S1E1 → NotFound (jamais un pick sauvage)
        assert_eq!(
            pick_episode_file(
                &f,
                &EpisodeRef {
                    title: "Show Pack",
                    season: Some(1),
                    episode: Some(1)
                },
                None
            ),
            Pick::NotFound
        );
        // sans saison/épisode demandé → le seul fichier titre-compatible matche
        assert_eq!(
            pick_episode_file(
                &f,
                &EpisodeRef {
                    title: "Show Pack",
                    season: None,
                    episode: None
                },
                None
            ),
            Pick::Single(0)
        );
    }

    #[test]
    fn titre_similaire_incompatible_pas_de_fallback() {
        // L1.3 : « Vikings » demandé, « Vikings Valhalla » disponible —
        // le seul candidat vidéo ne doit JAMAIS être choisi silencieusement.
        let f = files(&["Vikings.Valhalla.S01E01.mkv"]);
        assert_eq!(
            pick_episode_file(
                &f,
                &EpisodeRef {
                    title: "Vikings",
                    season: Some(1),
                    episode: Some(1)
                },
                None
            ),
            Pick::NotFound
        );
        // et inversement, la demande explicite « Vikings Valhalla » matche.
        assert_eq!(
            pick_episode_file(
                &f,
                &EpisodeRef {
                    title: "Vikings Valhalla",
                    season: Some(1),
                    episode: Some(1)
                },
                None
            ),
            Pick::Single(0)
        );
    }

    #[test]
    fn alias_normalisation_accent_et_artheque() {
        let f = files(&["Le.Comte.de.Monte.Cristo.2024.1080p.FRENCH.mkv"]);
        assert_eq!(
            pick_episode_file(
                &f,
                &EpisodeRef {
                    title: "Le Comte de Monte Cristo",
                    season: None,
                    episode: None
                },
                None
            ),
            Pick::Single(0)
        );
    }

    #[test]
    fn saison_differentes_refusee() {
        let f = files(&["Vikings.S01E01.mkv", "Vikings.S02E01.mkv"]);
        assert_eq!(
            pick_episode_file(
                &f,
                &EpisodeRef {
                    title: "Vikings",
                    season: Some(3),
                    episode: Some(1)
                },
                None
            ),
            Pick::NotFound
        );
        assert_eq!(
            pick_episode_file(
                &f,
                &EpisodeRef {
                    title: "Vikings",
                    season: Some(2),
                    episode: Some(1)
                },
                None
            ),
            Pick::Single(1)
        );
    }

    #[test]
    fn pack_multi_series_ne_melange_pas() {
        let f = files(&[
            "TV.Pack/Vikings.S01E01.mkv",
            "TV.Pack/Breaking.Bad.S01E01.mkv",
            "TV.Pack/The.Last.of.Us.S01E01.mkv",
        ]);
        assert_eq!(
            pick_episode_file(
                &f,
                &EpisodeRef {
                    title: "Breaking Bad",
                    season: Some(1),
                    episode: Some(1)
                },
                None
            ),
            Pick::Single(1)
        );
        assert_eq!(
            pick_episode_file(
                &f,
                &EpisodeRef {
                    title: "The Last of Us",
                    season: Some(1),
                    episode: Some(1)
                },
                None
            ),
            Pick::Single(2)
        );
    }

    #[test]
    fn exclusions_sample_trailer_extras() {
        let f = files(&[
            "Vikings.S01E01.Sample.mkv",
            "Extras/Vikings.Trailer.mkv",
            "Vikings.Proof.rarbg.com.mp4",
            "Vikings.S01E01.REAL.mkv",
        ]);
        assert_eq!(
            pick_episode_file(
                &f,
                &EpisodeRef {
                    title: "Vikings",
                    season: Some(1),
                    episode: Some(1)
                },
                None
            ),
            Pick::Single(3)
        );
        // uniquement des annexes → NotFound, aucune vidéo annexe proposée
        let f2 = files(&["Vikings.S01E01.Sample.mkv", "Extras/trailer.mp4"]);
        let pick2 = pick_episode_file(
            &f2,
            &EpisodeRef {
                title: "Vikings",
                season: Some(1),
                episode: Some(1),
            },
            None,
        );
        assert_eq!(pick2, Pick::NotFound);
    }

    #[test]
    fn deux_releases_meme_episode_ambigu() {
        let f = files(&[
            "Vikings.S01E01.720p.GRP-A.mkv",
            "Vikings.S01E01.1080p.GRP-B.mkv",
        ]);
        let pick = pick_episode_file(
            &f,
            &EpisodeRef {
                title: "Vikings",
                season: Some(1),
                episode: Some(1),
            },
            None,
        );
        assert_eq!(pick, Pick::Ambiguous(vec![0, 1]));
    }

    #[test]
    fn fichiers_non_video_ignores() {
        let f = files(&[
            "Vikings.S01E01.nfo",
            "Vikings.S01E01.srt",
            "cover.jpg",
            "Vikings.S01E01.mkv",
        ]);
        assert_eq!(
            pick_episode_file(
                &f,
                &EpisodeRef {
                    title: "Vikings",
                    season: Some(1),
                    episode: Some(1)
                },
                None
            ),
            Pick::Single(3)
        );
    }

    #[test]
    fn validation_index_manuel() {
        let f = files(&["Vikings.S01E01.mkv", "sample.mkv", "notes.nfo"]);
        assert!(validate_manual_index(&f, 0).is_ok());
        assert!(validate_manual_index(&f, 1).is_err()); // sample → annexe
        assert!(validate_manual_index(&f, 2).is_err()); // pas une vidéo
        assert!(validate_manual_index(&f, 3).is_err()); // hors bornes
        assert!(validate_manual_index(&f, 99).is_err());
    }

    #[test]
    fn jetons_bruit_ne_rendent_pas_incompatible() {
        let f = files(&["Vikings.S01E01.1080p.WEB-DL.DDP5.1.H.264-Nikt0-2024.mkv"]);
        assert!(title_compatible(
            "Vikings.S01E01.1080p.WEB-DL.DDP5.1.H.264-Nikt0-2024.mkv",
            &request_tokens("Vikings")
        ));
        assert_eq!(
            pick_episode_file(
                &f,
                &EpisodeRef {
                    title: "Vikings",
                    season: Some(1),
                    episode: Some(1)
                },
                None
            ),
            Pick::Single(0)
        );
    }

    #[test]
    fn fallback_nom_de_torrent_strict() {
        // Fichiers génériques dans un pack : seule l'identité du NOM DU
        // TORRENT + un marqueur S/E explicite autorisent le match.
        let f = files(&["S01E02.mkv", "S01E03.mkv"]);
        assert_eq!(
            pick_episode_file(
                &f,
                &EpisodeRef {
                    title: "Show Pack",
                    season: Some(1),
                    episode: Some(2)
                },
                Some("Show Pack S01")
            ),
            Pick::Single(0)
        );
        // nom de torrent incompatible → jamais de match
        assert_eq!(
            pick_episode_file(
                &f,
                &EpisodeRef {
                    title: "Other Show",
                    season: Some(1),
                    episode: Some(2)
                },
                Some("Show Pack S01")
            ),
            Pick::NotFound
        );
        // nom compatible mais S/E absent du fichier → pas de match
        let f2 = files(&["episode-2.mkv"]);
        assert_eq!(
            pick_episode_file(
                &f2,
                &EpisodeRef {
                    title: "Show Pack",
                    season: Some(1),
                    episode: Some(2)
                },
                Some("Show Pack S01")
            ),
            Pick::NotFound
        );
        // fichiers au nom de série incompatible même quand le nom du torrent matche
        let f3 = files(&["Other.Show.S01E02.mkv"]);
        assert_eq!(
            pick_episode_file(
                &f3,
                &EpisodeRef {
                    title: "Show Pack",
                    season: Some(1),
                    episode: Some(2)
                },
                Some("Show Pack S01")
            ),
            Pick::NotFound
        );
    }

    #[test]
    fn normalize_separateurs() {
        assert_eq!(normalize("The.Last.of.Us"), "the last of us");
        assert_eq!(normalize("the_last-of__us"), "the last of us");
        assert_eq!(normalize("Épisode.Été"), "episode ete");
    }
}


#[cfg(test)]
mod netfly_acceptance_tests {
    use super::{pick_episode_file, EpisodeRef, Pick};

    #[test]
    fn harry_potter_series_s01e01_ne_match_pas_le_film() {
        let files = [
            "Harry.Potter.S01E01.1080p.WEB.mkv",
            "Harry.Potter.and.the.Philosophers.Stone.2001.1080p.BluRay.mkv",
        ];
        assert_eq!(
            pick_episode_file(
                &files,
                &EpisodeRef { title: "Harry Potter", season: Some(1), episode: Some(1) },
                None,
            ),
            Pick::Single(0),
        );
    }

    #[test]
    fn vikings_s01e01_ne_peut_pas_selectionner_s05e01() {
        let files = ["Vikings.S01E01.mkv", "Vikings.S05E01.mkv"];
        assert_eq!(
            pick_episode_file(
                &files,
                &EpisodeRef { title: "Vikings", season: Some(1), episode: Some(1) },
                None,
            ),
            Pick::Single(0),
        );
        assert_eq!(
            pick_episode_file(
                &files,
                &EpisodeRef { title: "Vikings", season: Some(5), episode: Some(1) },
                None,
            ),
            Pick::Single(1),
        );
    }

    #[test]
    fn pack_de_saison_ne_selectionne_quun_seul_episode() {
        let files = [
            "Vikings.S01E01.mkv",
            "Vikings.S01E02.mkv",
            "Vikings.S01E03.mkv",
            "Vikings.S05E01.mkv",
        ];
        assert_eq!(
            pick_episode_file(
                &files,
                &EpisodeRef { title: "Vikings", season: Some(1), episode: Some(1) },
                None,
            ),
            Pick::Single(0),
        );
    }

    #[test]
    fn deux_releases_du_meme_episode_exigent_un_choix() {
        let files = [
            "Vikings.S01E01.720p.WEB.mkv",
            "Vikings.S01E01.1080p.BluRay.mkv",
        ];
        assert_eq!(
            pick_episode_file(
                &files,
                &EpisodeRef { title: "Vikings", season: Some(1), episode: Some(1) },
                None,
            ),
            Pick::Ambiguous(vec![0, 1]),
        );
    }
}
