// Prototype Rust du traducteur instantané (GTK3, PLaMo local, WordNet hors ligne).
use gtk::prelude::*;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fs::File;
use std::io::{BufRead, BufReader, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

const TIMEOUT_SECS: u64 = 180;

fn home() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/home".into()))
}

fn config_path() -> PathBuf {
    home().join(".config/translate-popup/config.json")
}

fn wl_bin(name: &str) -> PathBuf {
    home().join(".local/opt/wl-clipboard/bin").join(name)
}

// ------------------------------------------------------------ config
fn load_config() -> Value {
    let mut cfg = json!({
        "engine": "plamo",
        "plamo_url": "http://127.0.0.1:18130",
        "direction": "auto",
        "target": "fr",
        "fallback_google": false
    });
    if let Ok(text) = std::fs::read_to_string(config_path()) {
        if let Ok(v) = serde_json::from_str::<Value>(&text) {
            if let (Some(base), Some(extra)) = (cfg.as_object_mut(), v.as_object()) {
                for (k, val) in extra {
                    base.insert(k.clone(), val.clone());
                }
            }
        }
    }
    cfg
}

fn cfg_str(cfg: &Value, key: &str, default: &str) -> String {
    cfg.get(key)
        .and_then(|v| v.as_str())
        .unwrap_or(default)
        .to_string()
}

fn cfg_bool(cfg: &Value, key: &str, default: bool) -> bool {
    cfg.get(key).and_then(|v| v.as_bool()).unwrap_or(default)
}

// --------------------------------------------------------- presse-papier
fn run_output(cmd: &mut Command) -> Option<String> {
    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&out.stdout).to_string())
}

fn wl_paste(primary: bool) -> String {
    let exe = if wl_bin("wl-paste").exists() {
        wl_bin("wl-paste")
    } else {
        PathBuf::from("wl-paste")
    };
    let mut cmd = Command::new(exe);
    cmd.arg("--no-newline");
    if primary {
        cmd.arg("--primary");
    }
    run_output(&mut cmd).unwrap_or_default()
}

fn klipper_get() -> String {
    let mut cmd = Command::new("qdbus6");
    cmd.args([
        "org.kde.klipper",
        "/klipper",
        "getClipboardContents",
    ]);
    run_output(&mut cmd).map(|s| s.trim_end_matches('\n').to_string()).unwrap_or_default()
}

fn set_clipboard(text: &str) -> bool {
    let status = Command::new("qdbus6")
        .args(["org.kde.klipper", "/klipper", "setClipboardContents", text])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    if let Ok(s) = status {
        if s.success() {
            return true;
        }
    }
    let exe = if wl_bin("wl-copy").exists() {
        wl_bin("wl-copy")
    } else {
        PathBuf::from("wl-copy")
    };
    if let Ok(mut child) = Command::new(exe)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(text.as_bytes());
        }
        return true;
    }
    false
}

// ------------------------------------------------------- détection langue
const FR_WORDS: &[&str] = &[
    "le", "la", "les", "un", "une", "des", "du", "de", "et", "est", "sont",
    "que", "qui", "dans", "pour", "pas", "plus", "avec", "sur", "au", "aux",
    "ce", "cette", "ces", "il", "elle", "ils", "elles", "nous", "vous", "je",
    "tu", "on", "se", "son", "sa", "ses", "mon", "ma", "mes", "votre", "notre",
    "mais", "ou", "donc", "or", "ni", "car", "très", "bien", "tout", "tous",
    "comme", "aussi", "être", "avoir", "fait", "faire", "dit", "peut", "doit",
    "veut", "bonjour", "merci", "salut", "oui", "non", "aujourd", "hui",
    "moi", "toi", "lui", "leur", "leurs", "quel", "quelle", "quels",
    "quelles", "comment", "pourquoi", "parce", "alors", "encore", "déjà",
    "toujours", "jamais", "rien", "quelque", "chose", "fois", "jour",
];
const EN_WORDS: &[&str] = &[
    "the", "a", "an", "is", "are", "was", "were", "be", "been", "being", "to",
    "of", "and", "in", "on", "at", "for", "with", "that", "this", "these",
    "those", "it", "its", "you", "your", "we", "our", "they", "their", "he",
    "she", "his", "her", "i", "my", "me", "not", "no", "do", "does", "did",
    "have", "has", "had", "will", "would", "can", "could", "should", "may",
    "might", "must", "but", "or", "if", "then", "than", "so", "as", "from",
    "by", "about", "what", "which", "who", "when", "where", "why", "how",
    "there", "here", "just", "also", "very", "all", "more", "most", "some",
    "any", "such", "only", "same", "too", "hello", "thanks", "please",
];
const FR_ACCENTS: &[char] = &['é', 'è', 'ê', 'ë', 'à', 'â', 'ä', 'ç', 'ù',
                             'û', 'ü', 'î', 'ï', 'ô', 'ö', 'œ', 'æ'];

fn tokens(text: &str) -> Vec<String> {
    text.to_lowercase()
        .split(|c: char| !(c.is_alphanumeric() || c == '\'' || c == '’'))
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .collect()
}

fn detect_language(text: &str) -> &'static str {
    let lower = text.to_lowercase();
    let words = tokens(text);
    let mut fr = words.iter().filter(|w| FR_WORDS.contains(&w.as_str())).count() as f64;
    let en = words.iter().filter(|w| EN_WORDS.contains(&w.as_str())).count() as f64;
    fr += lower.chars().filter(|c| FR_ACCENTS.contains(c)).count() as f64 * 0.5;
    for pat in ["l'", "d'", "j'", "n'", "s'", "c'", "qu'", "l’", "d’", "j’"] {
        if lower.contains(pat) {
            fr += 2.0;
            break;
        }
    }
    if fr > en {
        "fr"
    } else if en > fr {
        "en"
    } else {
        ""
    }
}

fn choose_target(text: &str, cfg: &Value, forced: Option<&str>) -> (String, String) {
    let direction = match forced {
        Some(f) => format!("to-{}", f),
        None => cfg_str(cfg, "direction", "auto"),
    };
    let src = detect_language(text).to_string();
    match direction.as_str() {
        "to-fr" => (src, "fr".into()),
        "to-en" => (src, "en".into()),
        _ => match src.as_str() {
            "fr" => ("fr".into(), "en".into()),
            "en" => ("en".into(), "fr".into()),
            _ => (String::new(), cfg_str(cfg, "target", "fr")),
        },
    }
}

fn is_single_word(text: &str) -> bool {
    let t = text.trim().trim_matches(|c: char| ".,;:!?«»\"'()[]".contains(c));
    !t.is_empty()
        && t.len() >= 2
        && t.chars().all(|c| c.is_alphabetic() || c == '\'' || c == '’' || c == '-')
        && !t.contains(char::is_whitespace)
}

// ------------------------------------------------------------- PLaMo
fn plamo_health(url: &str) -> bool {
    match ureq::get(&format!("{}/health", url.trim_end_matches('/')))
        .timeout(Duration::from_secs(2))
        .call()
    {
        Ok(resp) => resp
            .into_string()
            .map(|s| s.contains("\"status\":\"ok\""))
            .unwrap_or(false),
        Err(_) => false,
    }
}

fn ensure_server(cfg: &Value) -> bool {
    let url = cfg_str(cfg, "plamo_url", "http://127.0.0.1:18130");
    if plamo_health(&url) {
        return true;
    }
    let exe = home().join(".local/bin/plamo-server");
    let _ = Command::new(exe)
        .arg("start")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn();
    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline {
        thread::sleep(Duration::from_millis(500));
        if plamo_health(&url) {
            return true;
        }
    }
    false
}

fn translate_plamo(text: &str, target: &str, cfg: &Value) -> Result<String, String> {
    let url = cfg_str(cfg, "plamo_url", "http://127.0.0.1:18130");
    if !ensure_server(cfg) {
        return Err("serveur PLaMo indisponible".into());
    }
    let payload = json!({
        "messages": [
            {"role": "system", "content": format!("[plamo-translate]\ntarget_lang={}\n---", target)},
            {"role": "user", "content": text}
        ],
        "temperature": 0.1,
        "max_tokens": 2048,
        "stream": false
    });
    let resp = ureq::post(&format!("{}/v1/chat/completions", url.trim_end_matches('/')))
        .set("Content-Type", "application/json")
        .timeout(Duration::from_secs(TIMEOUT_SECS))
        .send_string(&payload.to_string())
        .map_err(|e| format!("requête : {}", e))?;
    let body = resp.into_string().map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_str(&body).map_err(|e| e.to_string())?;
    let content = v["choices"][0]["message"]["content"]
        .as_str()
        .unwrap_or("")
        .trim()
        .to_string();
    if content.is_empty() {
        return Err("réponse vide de PLaMo".into());
    }
    Ok(content)
}


struct TransResult {
    text: String,
    note: Option<String>,
}

fn urlencode(s: &str) -> String {
    let mut out = String::new();
    for b in s.bytes() {
        let c = b as char;
        if c.is_ascii_alphanumeric() || "-_.~".contains(c) {
            out.push(c);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

fn translate_google(text: &str, target: &str) -> Result<String, String> {
    let body = format!(
        "client=gtx&sl=auto&tl={}&dt=t&q={}",
        urlencode(target),
        urlencode(text)
    );
    let resp = ureq::post("https://translate.googleapis.com/translate_a/single")
        .set("Content-Type", "application/x-www-form-urlencoded")
        .set("User-Agent", "Mozilla/5.0 (X11; Linux x86_64)")
        .timeout(Duration::from_secs(25))
        .send_string(&body)
        .map_err(|e| format!("google : {}", e))?;
    let raw = resp.into_string().map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
    let mut out = String::new();
    if let Some(segs) = v.get(0).and_then(|x| x.as_array()) {
        for seg in segs {
            if let Some(t) = seg.get(0).and_then(|x| x.as_str()) {
                out.push_str(t);
            }
        }
    }
    if out.is_empty() {
        return Err("réponse google vide".into());
    }
    Ok(out)
}

fn translate_ollama(text: &str, target: &str, cfg: &Value) -> Result<String, String> {
    let host = cfg_str(cfg, "ollama_host", "http://127.0.0.1:11434");
    let model = cfg_str(cfg, "ollama_model", "qwen3.5:4b");
    let lang = match target {
        "fr" => "French",
        "en" => "English",
        other => other,
    };
    let payload = json!({
        "model": model,
        "stream": false,
        "think": false,
        "keep_alive": "30m",
        "options": {"temperature": 0.1},
        "messages": [
            {"role": "system", "content": format!(
                "You are a professional translator. Translate the user's text into {}. Preserve meaning, tone and formatting. Output only the translation, without quotes, notes or explanations.", lang)},
            {"role": "user", "content": text}
        ]
    });
    let resp = ureq::post(&format!("{}/api/chat", host.trim_end_matches('/')))
        .set("Content-Type", "application/json")
        .timeout(Duration::from_secs(TIMEOUT_SECS))
        .send_string(&payload.to_string())
        .map_err(|e| format!("ollama : {}", e))?;
    let raw = resp.into_string().map_err(|e| e.to_string())?;
    let v: Value = serde_json::from_str(&raw).map_err(|e| e.to_string())?;
    let content = v["message"]["content"].as_str().unwrap_or("").trim().to_string();
    if content.is_empty() {
        return Err("réponse ollama vide".into());
    }
    Ok(content)
}

fn translate(text: &str, target: &str, cfg: &Value) -> Result<TransResult, String> {
    let engine = cfg_str(cfg, "engine", "plamo");
    let mut order: Vec<String> = Vec::new();
    if engine != "google" {
        order.push(engine.clone());
    }
    if engine != "ollama" && cfg_bool(cfg, "fallback_ollama", false) {
        order.push("ollama".into());
    }
    if cfg_bool(cfg, "fallback_google", true) {
        order.push("google".into());
    }
    let mut errors: Vec<String> = Vec::new();
    for name in order {
        let result = match name.as_str() {
            "plamo" => translate_plamo(text, target, cfg),
            "ollama" => translate_ollama(text, target, cfg),
            "google" => translate_google(text, target),
            _ => Err(format!("moteur inconnu: {}", name)),
        };
        match result {
            Ok(t) => {
                let note = if errors.is_empty() {
                    None
                } else {
                    Some(format!("repli ({}): {}", name, errors.last().unwrap()))
                };
                return Ok(TransResult { text: t, note });
            }
            Err(e) => errors.push(format!("{} ({})", name, e)),
        }
    }
    Err(errors.join("; "))
}

// ------------------------------------------------------------ WordNet
#[derive(Clone)]
struct DefEntry {
    definition: String,
    example: String,
    synonyms: Vec<String>,
}

#[derive(Clone)]
struct Meaning {
    pos: String,
    definitions: Vec<DefEntry>,
}

#[derive(Clone)]
struct DefData {
    word: String,
    phonetic: String,
    meanings: Vec<Meaning>,
}

fn wordnet_dir() -> PathBuf {
    home().join(".local/share/wordnet/dict")
}

fn load_index() -> HashMap<String, HashMap<String, Vec<u64>>> {
    let mut index: HashMap<String, HashMap<String, Vec<u64>>> = HashMap::new();
    for (pos, name) in [("n", "noun"), ("v", "verb"), ("a", "adj"), ("r", "adv")] {
        let mut map: HashMap<String, Vec<u64>> = HashMap::new();
        let path = wordnet_dir().join(format!("index.{}", name));
        if let Ok(f) = File::open(&path) {
            for line in BufReader::new(f).lines().flatten() {
                if line.starts_with(' ') || line.trim().is_empty() {
                    continue;
                }
                let parts: Vec<&str> = line.split_whitespace().collect();
                if parts.len() < 8 {
                    continue;
                }
                let lemma = parts[0].replace('_', " ");
                let p_cnt: usize = match parts[3].parse() {
                    Ok(v) => v,
                    Err(_) => continue,
                };
                let off_idx = 6 + p_cnt;
                if off_idx >= parts.len() {
                    continue;
                }
                if let Ok(offset) = parts[off_idx].parse::<u64>() {
                    map.entry(lemma).or_default().push(offset);
                }
            }
        }
        index.insert(pos.to_string(), map);
    }
    index
}

fn read_synset(pos: &str, offset: u64) -> Option<(String, DefEntry)> {
    let name = match pos {
        "n" => "noun",
        "v" => "verb",
        "a" => "adj",
        "r" => "adv",
        _ => return None,
    };
    let path = wordnet_dir().join(format!("data.{}", name));
    let mut f = File::open(path).ok()?;
    f.seek(SeekFrom::Start(offset)).ok()?;
    let mut line = String::new();
    BufReader::new(f).read_line(&mut line).ok()?;
    let (head, gloss) = line.split_once('|')?;
    let toks: Vec<&str> = head.split_whitespace().collect();
    if toks.len() < 5 {
        return None;
    }
    let w_cnt = usize::from_str_radix(toks[3], 16).ok()?;
    let mut words = Vec::new();
    for i in 0..w_cnt {
        let idx = 4 + 2 * i;
        if idx < toks.len() {
            words.push(toks[idx].replace('_', " "));
        }
    }
    let gloss = gloss.trim();
    let (definition, examples) = if let Some(first) = gloss.find('"') {
        let def = gloss[..first].trim().trim_end_matches(';').trim().to_string();
        let mut ex = Vec::new();
        let mut rest = &gloss[first..];
        while let Some(start) = rest.find('"') {
            let after = &rest[start + 1..];
            if let Some(end) = after.find('"') {
                ex.push(after[..end].to_string());
                rest = &after[end + 1..];
            } else {
                break;
            }
        }
        (def, ex)
    } else {
        (gloss.to_string(), Vec::new())
    };
    let pos_label = match pos {
        "n" => "noun",
        "v" => "verb",
        "a" => "adjective",
        "r" => "adverb",
        _ => pos,
    };
    let synonyms: Vec<String> = words
        .iter()
        .filter(|w| !w.eq_ignore_ascii_case(definition.as_str()))
        .take(4)
        .cloned()
        .collect();
    Some((
        pos_label.to_string(),
        DefEntry {
            definition,
            example: examples.first().cloned().unwrap_or_default(),
            synonyms,
        },
    ))
}

fn wordnet_lookup(word: &str) -> Option<DefData> {
    let index = load_index();
    let w = word.trim().to_lowercase();
    if !index.values().any(|m| m.contains_key(&w)) {
        return None;
    }
    let mut meanings = Vec::new();
    for pos in ["n", "v", "a", "r"] {
        if let Some(offsets) = index.get(pos).and_then(|m| m.get(&w)) {
            let mut defs = Vec::new();
            for off in offsets.iter().take(3) {
                if let Some((_, mut entry)) = read_synset(pos, *off) {
                    entry.synonyms.retain(|x| !x.eq_ignore_ascii_case(&w));
                    defs.push(entry);
                }
            }
            if !defs.is_empty() {
                let label = match pos {
                    "n" => "noun",
                    "v" => "verb",
                    "a" => "adjective",
                    _ => "adverb",
                };
                meanings.push(Meaning {
                    pos: label.to_string(),
                    definitions: defs,
                });
            }
        }
        if meanings.len() >= 3 {
            break;
        }
    }
    if meanings.is_empty() {
        return None;
    }
    Some(DefData {
        word: w,
        phonetic: String::new(),
        meanings,
    })
}


fn fetch_definition_online(word: &str) -> Option<DefData> {
    let url = format!(
        "https://api.dictionaryapi.dev/api/v2/entries/en/{}",
        urlencode(&word.trim().to_lowercase())
    );
    let resp = ureq::get(&url)
        .set("User-Agent", "Mozilla/5.0")
        .timeout(Duration::from_secs(12))
        .call()
        .ok()?;
    let raw = resp.into_string().ok()?;
    let v: Value = serde_json::from_str(&raw).ok()?;
    let entry = v.get(0)?;
    let mut phonetic = entry
        .get("phonetic")
        .and_then(|p| p.as_str())
        .unwrap_or("")
        .to_string();
    if phonetic.is_empty() {
        if let Some(arr) = entry.get("phonetics").and_then(|p| p.as_array()) {
            for ph in arr {
                if let Some(t) = ph.get("text").and_then(|x| x.as_str()) {
                    phonetic = t.to_string();
                    break;
                }
            }
        }
    }
    let mut meanings = Vec::new();
    for m in entry.get("meanings").and_then(|x| x.as_array()).into_iter().flatten().take(3) {
        let pos = m.get("partOfSpeech").and_then(|x| x.as_str()).unwrap_or("—").to_string();
        let mut defs = Vec::new();
        for d in m.get("definitions").and_then(|x| x.as_array()).into_iter().flatten().take(3) {
            defs.push(DefEntry {
                definition: d.get("definition").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                example: d.get("example").and_then(|x| x.as_str()).unwrap_or("").to_string(),
                synonyms: d.get("synonyms").and_then(|x| x.as_array())
                    .map(|a| a.iter().filter_map(|s| s.as_str().map(|x| x.to_string())).take(4).collect())
                    .unwrap_or_default(),
            });
        }
        meanings.push(Meaning { pos, definitions: defs });
    }
    Some(DefData { word: word.to_lowercase(), phonetic, meanings })
}

fn format_definitions(d: &DefData) -> String {
    let mut out = String::new();
    out.push_str(&d.word);
    if !d.phonetic.is_empty() {
        out.push_str("  ");
        out.push_str(&d.phonetic);
    }
    out.push_str("\n\n");
    for m in &d.meanings {
        out.push_str(&format!("{} :\n", capitalize(&m.pos)));
        for (i, e) in m.definitions.iter().enumerate() {
            out.push_str(&format!("  {}. {}\n", i + 1, e.definition));
            if !e.example.is_empty() {
                out.push_str(&format!("     ex. {}\n", e.example));
            }
            if !e.synonyms.is_empty() {
                out.push_str(&format!("     syn. {}\n", e.synonyms.join(", ")));
            }
        }
        out.push('\n');
    }
    out.trim_end().to_string()
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

// ------------------------------------------------------------------ TTS
fn speak_english(text: &str) {
    let piper = home().join(".local/opt/piper/piper");
    let voice = home().join(".local/share/piper-voices/en_US-lessac-medium.onnx");
    if piper.exists() && voice.exists() {
        let wav = std::env::temp_dir().join(format!(
            "tts-{}.wav",
            std::process::id()
        ));
        if let Ok(mut child) = Command::new(&piper)
            .arg("-m")
            .arg(&voice)
            .arg("-f")
            .arg(&wav)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            if let Some(mut stdin) = child.stdin.take() {
                let _ = stdin.write_all(text.as_bytes());
            }
            if child.wait().map(|s| s.success()).unwrap_or(false) && wav.exists() {
                let _ = Command::new("pw-play").arg(&wav).status();
                let _ = std::fs::remove_file(&wav);
                return;
            }
        }
    }
    let _ = Command::new("espeak-ng")
        .args(["-v", "en-us", "-s", "165", text])
        .status();
}

// -------------------------------------------------------------- fenêtre
fn show_window(
    source_text: &str,
    translated: &str,
    src_lang: &str,
    target: &str,
    note: Option<&str>,
    def_data: Option<&DefData>,
) {
    let names = |code: &str| match code {
        "en" => "anglais".to_string(),
        "fr" => "français".to_string(),
        _ => "détecté automatiquement".to_string(),
    };
    let src_name = names(src_lang);
    let title = format!("Traduction {} → {}", src_name, names(target));

    gtk::init().expect("GTK");
    let window = gtk::Window::new(gtk::WindowType::Toplevel);
    window.set_title(&title);
    window.set_default_size(820, if def_data.is_some() { 620 } else { 520 });
    window.set_position(gtk::WindowPosition::Center);
    window.set_border_width(0);

    let vbox = gtk::Box::new(gtk::Orientation::Vertical, 8);
    vbox.set_border_width(12);
    window.add(&vbox);

    if let Some(note_text) = note {
        let lbl_n = gtk::Label::new(None);
        lbl_n.set_markup(&format!("<i>{}</i>", glib_escape(note_text)));
        lbl_n.set_halign(gtk::Align::Start);
        lbl_n.set_line_wrap(true);
        vbox.pack_start(&lbl_n, false, false, 0);
    }

    let lbl_t = gtk::Label::new(None);
    lbl_t.set_markup("<b>Traduction</b>");
    lbl_t.set_halign(gtk::Align::Start);
    vbox.pack_start(&lbl_t, false, false, 0);

    let tv = gtk::TextView::new();
    tv.set_editable(false);
    tv.set_cursor_visible(false);
    tv.set_wrap_mode(gtk::WrapMode::WordChar);
    tv.buffer().unwrap().set_text(translated);
    let sw = gtk::ScrolledWindow::new(None::<&gtk::Adjustment>, None::<&gtk::Adjustment>);
    sw.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);
    sw.set_size_request(-1, if def_data.is_some() { 110 } else { 230 });
    sw.add(&tv);
    vbox.pack_start(&sw, true, true, 0);

    if let Some(defs) = def_data {
        let lbl_d = gtk::Label::new(None);
        lbl_d.set_markup("<b>Définition (anglais)</b>");
        lbl_d.set_halign(gtk::Align::Start);
        vbox.pack_start(&lbl_d, false, false, 0);

        let dv = gtk::TextView::new();
        dv.set_editable(false);
        dv.set_cursor_visible(false);
        dv.set_wrap_mode(gtk::WrapMode::WordChar);
        dv.buffer().unwrap().set_text(&format_definitions(defs));
        let sd = gtk::ScrolledWindow::new(None::<&gtk::Adjustment>, None::<&gtk::Adjustment>);
        sd.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);
        sd.set_size_request(-1, 240);
        sd.add(&dv);
        vbox.pack_start(&sd, false, false, 0);
    }

    let lbl_s = gtk::Label::new(None);
    lbl_s.set_markup(&format!("<small>Texte source ({})</small>", src_name));
    lbl_s.set_halign(gtk::Align::Start);
    vbox.pack_start(&lbl_s, false, false, 0);

    let sv = gtk::TextView::new();
    sv.set_editable(false);
    sv.set_cursor_visible(false);
    sv.set_wrap_mode(gtk::WrapMode::WordChar);
    sv.buffer().unwrap().set_text(source_text);
    let ss = gtk::ScrolledWindow::new(None::<&gtk::Adjustment>, None::<&gtk::Adjustment>);
    ss.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Automatic);
    ss.set_size_request(-1, if def_data.is_some() { 80 } else { 120 });
    ss.add(&sv);
    vbox.pack_start(&ss, false, false, 0);

    let buttons = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    buttons.set_halign(gtk::Align::End);
    vbox.pack_start(&buttons, false, false, 0);

    let english = if target == "en" {
        translated.to_string()
    } else if src_lang == "en" {
        source_text.to_string()
    } else {
        translated.to_string()
    };

    let btn_listen = gtk::Button::with_label("🔊 Écouter (anglais)");
    {
        let english = english.clone();
        btn_listen.connect_clicked(move |_| {
            let text = english.clone();
            thread::spawn(move || speak_english(&text));
        });
    }
    let btn_copy = gtk::Button::with_label("📋 Copier");
    {
        let translated = translated.to_string();
        btn_copy.connect_clicked(move |_| {
            set_clipboard(&translated);
        });
    }
    let btn_close = gtk::Button::with_label("Fermer");
    {
        let w = window.clone();
        btn_close.connect_clicked(move |_| w.close());
    }
    buttons.pack_start(&btn_listen, false, false, 0);
    buttons.pack_start(&btn_copy, false, false, 0);
    buttons.pack_start(&btn_close, false, false, 0);

    {
        let w = window.clone();
        window.connect_key_press_event(move |_, ev| {
            if ev.keyval() == gtk::gdk::keys::constants::Escape {
                w.close();
            }
            gtk::glib::Propagation::Proceed
        });
    }

    window.show_all();
    window.present();
    gtk::main();
}

fn glib_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn error_dialog(msg: &str) {
    let _ = gtk::init();
    let dialog = gtk::MessageDialog::new(
        None::<&gtk::Window>,
        gtk::DialogFlags::MODAL,
        gtk::MessageType::Error,
        gtk::ButtonsType::Ok,
        msg,
    );
    dialog.run();
    unsafe { dialog.destroy() };
}

// ----------------------------------------------------------------- main
fn main() {
    let mut forced: Option<String> = None;
    let mut text_arg: Option<String> = None;
    let mut no_window = false;
    let mut debug = false;
    let mut args = std::env::args().skip(1).peekable();
    while let Some(a) = args.next() {
        match a.as_str() {
            "--to" => forced = args.next(),
            "--text" => text_arg = args.next(),
            "--no-window" => no_window = true,
            "--debug" => debug = true,
            other if !other.starts_with('-') && forced.is_none() => {
                forced = Some(other.to_string())
            }
            _ => {}
        }
    }

    let cfg = load_config();
    let text = match text_arg {
        Some(t) => t,
        None => {
            let mut t = wl_paste(true);
            if t.trim().is_empty() {
                t = klipper_get();
            }
            if t.trim().is_empty() {
                t = wl_paste(false);
            }
            t
        }
    };
    let text = text.trim().to_string();
    if text.is_empty() {
        error_dialog("Aucun texte sélectionné ou copié.\nSélectionnez du texte puis appuyez sur Shift+Ctrl+C.");
        std::process::exit(1);
    }

    let word = is_single_word(&text);
    let (mut src, mut target) = choose_target(&text, &cfg, forced.as_deref());

    let result = if word && forced.is_none() && src.is_empty() {
        match translate(&text, "fr", &cfg) {
            Ok(trial) => {
                if trial.text.trim().eq_ignore_ascii_case(&text) {
                    src = "fr".into();
                    target = "en".into();
                    translate(&text, "en", &cfg)
                } else {
                    src = "en".into();
                    target = "fr".into();
                    Ok(trial)
                }
            }
            Err(e) => Err(e),
        }
    } else {
        translate(&text, &target, &cfg)
    };

    let result = match result {
        Ok(r) => r,
        Err(e) => {
            error_dialog(&format!("Échec de la traduction :\n{}", e));
            std::process::exit(1);
        }
    };
    let translated = result.text;
    let note = result.note;

    let def_data = if word {
        let candidate = translated.trim().trim_matches(|c: char| ".,;:!?«»\"'".contains(c));
        if target == "en" && is_single_word(candidate) {
            wordnet_lookup(candidate).or_else(|| fetch_definition_online(candidate))
        } else if target == "fr" {
            wordnet_lookup(&text).or_else(|| fetch_definition_online(&text))
        } else {
            None
        }
    } else {
        None
    };

    if debug {
        let payload = json!({
            "src": src,
            "target": target,
            "translated": translated,
            "note": note,
            "def": def_data.as_ref().map(|d| format_definitions(d)),
        });
        eprintln!("{}", payload);
    }

    set_clipboard(&translated);
    if !no_window {
        show_window(&text, &translated, &src, &target, note.as_deref(),
                    def_data.as_ref());
    } else {
        println!("{}", translated);
    }
}
