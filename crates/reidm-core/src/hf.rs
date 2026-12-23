//! AI models from Hugging Face, by name or link.
//!
//! `TheBloke/Llama-2-7B-GGUF`, or its page's address, lists the model's files through the Hub's
//! API; reIDM then picks the ones a person would — **one** GGUF quantization (Q4_K_M first),
//! or the weights in one format (safetensors before `.bin` or `.pt`) with the configuration and
//! tokenizer beside them — unless told which with patterns. Each file is an ordinary download,
//! over many connections, into a folder named after the model, and checked against the SHA-256
//! the Hub publishes for it.
//!
//! A gated or private model needs the user's token (`HF_TOKEN`); a mirror (hf-mirror.com) is an
//! endpoint like the Hub's. LM Studio's model folder is `~/.lmstudio/models/<publisher>/<model>`.

use super::*;

pub const HUB: &str = "https://huggingface.co";

/// One file of a model.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HfFile {
    /// Its path in the model, `subdir/name.ext`.
    pub path: String,
    pub size: u64,
    /// The SHA-256 the Hub publishes (large files only).
    pub sha256: Option<String>,
}

/// A model asked for: `org/name`, and a file when the link was to one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelRef {
    pub repo: String,
    pub revision: String,
    pub file: Option<String>,
}

/// `org/name`, `https://huggingface.co/org/name`, `…/tree/<rev>`, `…/blob/<rev>/<file>` or
/// `…/resolve/<rev>/<file>`.
pub fn parse(s: &str) -> Result<ModelRef> {
    let s = s.trim().trim_end_matches('/');
    let path = match s.find("://") {
        Some(i) => {
            let rest = &s[i + 3..];
            rest.split_once('/').map(|(_, p)| p).context("not a model's address")?
        }
        None => s,
    };
    let path = path.split(['?', '#']).next().unwrap_or("");
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    // `datasets/` and `spaces/` are not models.
    if parts.len() < 2 || ["datasets", "spaces"].contains(&parts[0]) {
        bail!("a model is named organisation/name, such as TheBloke/Llama-2-7B-GGUF");
    }
    let ok = |p: &str| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || "-_.".contains(c)) && p != "." && p != "..";
    if !ok(parts[0]) || !ok(parts[1]) {
        bail!("not a model's name: {}/{}", parts[0], parts[1]);
    }
    let repo = format!("{}/{}", parts[0], parts[1]);
    let (revision, file) = match parts.get(2).copied() {
        Some("tree") => (parts.get(3).copied().unwrap_or("main").to_string(), None),
        Some("blob" | "resolve") => {
            let rev = parts.get(3).copied().context("the address names no revision")?.to_string();
            let file = parts[4..].join("/");
            (rev, (!file.is_empty()).then_some(file))
        }
        _ => ("main".to_string(), None),
    };
    if !ok(&revision) {
        bail!("not a revision: {revision}");
    }
    Ok(ModelRef { repo, revision, file })
}

/// Does `name` match the shell-style `pattern` (`*`, `?`), ignoring case?
pub fn glob(pattern: &str, name: &str) -> bool {
    let chars = |s: &str| s.chars().flat_map(char::to_lowercase).collect::<Vec<char>>();
    let (p, n) = (chars(pattern), chars(name));
    // Only the last `*` met is ever tried again, a character further on: names come from servers,
    // and trying them all would take for ever on one made for it.
    let (mut i, mut j, mut star) = (0, 0, None);
    while j < n.len() {
        match p.get(i) {
            Some('*') => {
                star = Some((i, j));
                i += 1;
            }
            Some(c) if *c == '?' || *c == n[j] => (i, j) = (i + 1, j + 1),
            _ => match &mut star {
                Some((s, from)) => {
                    *from += 1;
                    (i, j) = (*s + 1, *from);
                }
                None => return false,
            },
        }
    }
    p[i..].iter().all(|c| *c == '*')
}

fn ext(p: &str) -> String {
    p.rsplit('.').next().unwrap_or("").to_ascii_lowercase()
}

/// The quantization preferred among GGUF files, best first: a good balance of size and quality,
/// as most people pick.
const GGUF_PREFERENCE: [&str; 8] = ["Q4_K_M", "Q4_K_S", "Q5_K_M", "Q4_0", "Q5_K_S", "Q6_K", "Q8_0", "Q3_K_M"];
const WEIGHTS: [&str; 7] = ["safetensors", "bin", "pt", "pth", "h5", "msgpack", "onnx"];

/// The files to download: those matching `include` (any of them) when given; else the ones a
/// person would take.
pub fn pick<'a>(files: &'a [HfFile], include: &[String]) -> Vec<&'a HfFile> {
    if !include.is_empty() {
        return files.iter().filter(|f| include.iter().any(|p| glob(p, &f.path) || glob(p, f.path.rsplit('/').next().unwrap_or("")))).collect();
    }
    let gguf: Vec<&HfFile> = files.iter().filter(|f| ext(&f.path) == "gguf").collect();
    if !gguf.is_empty() {
        // One quantization; a model split into parts (`-00001-of-00003.gguf`) comes whole.
        let upper = |f: &HfFile| f.path.to_ascii_uppercase();
        for q in GGUF_PREFERENCE {
            let chosen: Vec<&HfFile> = gguf.iter().copied().filter(|f| upper(f).contains(q)).collect();
            if !chosen.is_empty() {
                return chosen;
            }
        }
        return gguf.into_iter().min_by_key(|f| f.size).into_iter().collect();
    }
    // Weights in one format: the first of these the model has. Everything that isn't weights
    // (configuration, tokenizer, the model card) comes along.
    let format = WEIGHTS.iter().find(|w| files.iter().any(|f| ext(&f.path) == **w));
    files
        .iter()
        .filter(|f| {
            let e = ext(&f.path);
            match format {
                Some(w) if WEIGHTS.contains(&e.as_str()) => e == *w,
                _ => true,
            }
        })
        // Git's own files are no part of a model.
        .filter(|f| !f.path.starts_with(".git"))
        .collect()
}

/// The address a file is downloaded from.
pub fn file_url(endpoint: &str, m: &ModelRef, path: &str) -> String {
    // RFC 3986's unreserved characters stay as they are.
    const SEGMENT: &percent_encoding::AsciiSet = &percent_encoding::NON_ALPHANUMERIC.remove(b'-').remove(b'.').remove(b'_').remove(b'~');
    let enc: String = path.split('/').map(|p| percent_encoding::utf8_percent_encode(p, SEGMENT).to_string()).collect::<Vec<_>>().join("/");
    format!("{}/{}/resolve/{}/{enc}", endpoint.trim_end_matches('/'), m.repo, m.revision)
}

/// LM Studio's model folder, where it finds models by publisher and name.
pub fn lm_studio_dir() -> Option<PathBuf> {
    directories::BaseDirs::new().map(|b| b.home_dir().join(".lmstudio").join("models"))
}

impl Manager {
    /// A model's files, as the Hub lists them (every page of the list).
    pub async fn hf_files(&self, endpoint: &str, m: &ModelRef, token: Option<&str>) -> Result<Vec<HfFile>> {
        let mut url = format!("{}/api/models/{}/tree/{}?recursive=true", endpoint.trim_end_matches('/'), m.repo, m.revision);
        let mut out = Vec::new();
        for _ in 0..100 {
            let mut rq = self.http().get(&url).header(header::ACCEPT, "application/json");
            if let Some(t) = token.filter(|t| !t.is_empty()) {
                rq = rq.bearer_auth(t);
            }
            let r = rq.send().await.map_err(reqwest::Error::without_url).context("cannot reach the model hub")?;
            match r.status().as_u16() {
                401 | 403 => bail!("{} is gated or private: accept its terms on its page, and give your Hugging Face token (HF_TOKEN)", m.repo),
                404 => bail!("there is no model {} (revision {})", m.repo, m.revision),
                _ => {}
            }
            let next = r.headers().get(header::LINK).and_then(|l| l.to_str().ok()).and_then(|l| {
                l.split(',').find(|p| p.contains("rel=\"next\"")).and_then(|p| p.split_once('<')).and_then(|(_, r)| r.split_once('>')).map(|(u, _)| u.to_string())
            });
            let entries: Vec<serde_json::Value> = serde_json::from_slice(&crate::torrent::read_capped(r.error_for_status().map_err(reqwest::Error::without_url)?, 32 << 20, Duration::from_secs(30), "the list of files").await?).context("the hub's answer was not a list of files")?;
            for e in entries {
                if e["type"] != "file" {
                    continue;
                }
                let Some(path) = e["path"].as_str() else { continue };
                let sha256 = e["lfs"]["oid"].as_str().filter(|o| o.len() == 64 && o.chars().all(|c| c.is_ascii_hexdigit())).map(str::to_string);
                out.push(HfFile { path: path.to_string(), size: e["size"].as_u64().unwrap_or(0), sha256 });
            }
            match next {
                Some(n) => url = n,
                None => return Ok(out),
            }
        }
        bail!("the hub's list of files never ended")
    }

    /// Download a model: its picked files (or `include`'s), each checked against the Hub's
    /// SHA-256, into `<folder>/<org>/<name>/…`.
    pub async fn add_hf_model(&self, model: &str, include: &[String], folder: Option<PathBuf>, endpoint: Option<&str>, token: Option<&str>, later: bool) -> Result<Vec<(String, Result<AddOutcome>)>> {
        let m = parse(model)?;
        let endpoint = endpoint.unwrap_or(HUB);
        let files = self.hf_files(endpoint, &m, token).await?;
        let include: Vec<String> = match (&m.file, include.is_empty()) {
            (Some(f), true) => vec![f.clone()],
            _ => include.to_vec(),
        };
        let picked = pick(&files, &include);
        if picked.is_empty() {
            bail!("{} has no files to download{}", m.repo, if include.is_empty() { String::new() } else { format!(" matching {}", include.join(", ")) });
        }
        let base = folder.unwrap_or_else(|| self.settings().default_dir.join("Models")).join(&m.repo);
        let mut refused = Vec::new();
        let reqs: Vec<Request> = picked
            .iter()
            .filter_map(|f| {
                // The names are the server's, which may be a mirror: none leads out of the folder, and
                // a full path, which no hub has, isn't put into it either.
                let Some((dir, name)) = crate::extract::safe_path(&base, &f.path).filter(|_| !f.path.starts_with(['/', '\\'])).and_then(|p| Some((p.parent()?.to_path_buf(), p.file_name()?.to_string_lossy().into_owned()))) else {
                    refused.push((file_url(endpoint, &m, &f.path), Err(anyhow!("the file name {:?} leads outside the model's folder; it was not added", f.path))));
                    return None;
                };
                Some(Request {
                    url: file_url(endpoint, &m, &f.path),
                    filename: Some(name),
                    dir: Some(dir),
                    authorization: token.filter(|t| !t.is_empty()).map(|t| format!("Bearer {t}")),
                    checksum: f.sha256.as_ref().map(|h| Checksum { algo: checksum::Algo::Sha256, value: h.to_ascii_lowercase() }),
                    ..Default::default()
                })
            })
            .collect();
        let me = self.clone();
        let mut out = tokio::task::spawn_blocking(move || me.add_many_with(reqs, AddOptions { later, ..Default::default() })).await?;
        out.append(&mut refused);
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn f(path: &str, size: u64) -> HfFile {
        HfFile { path: path.into(), size, sha256: None }
    }

    #[test]
    fn names_and_links_give_the_model() {
        let m = parse("TheBloke/Llama-2-7B-GGUF").unwrap();
        assert_eq!((m.repo.as_str(), m.revision.as_str(), m.file), ("TheBloke/Llama-2-7B-GGUF", "main", None));
        let m = parse("https://huggingface.co/TheBloke/Llama-2-7B-GGUF/blob/main/llama-2-7b.Q4_K_M.gguf").unwrap();
        assert_eq!(m.file.as_deref(), Some("llama-2-7b.Q4_K_M.gguf"));
        let m = parse("https://hf-mirror.com/org/model/tree/v1.0/").unwrap();
        assert_eq!((m.repo.as_str(), m.revision.as_str()), ("org/model", "v1.0"));
        assert!(parse("https://huggingface.co/datasets/org/data").is_err());
        assert!(parse("just-one-part").is_err());
        assert!(parse("org/../x").is_err());
    }

    #[test]
    fn one_gguf_quantization_or_one_weight_format_is_picked() {
        let gguf = [f("m.Q2_K.gguf", 1), f("m.Q4_K_M.gguf", 4), f("m.Q8_0.gguf", 8), f("README.md", 1)];
        let p: Vec<&str> = pick(&gguf, &[]).iter().map(|f| f.path.as_str()).collect();
        assert_eq!(p, ["m.Q4_K_M.gguf"]);
        let split = [f("m-Q4_K_M-00001-of-00002.gguf", 4), f("m-Q4_K_M-00002-of-00002.gguf", 4), f("m-Q8_0.gguf", 8)];
        assert_eq!(pick(&split, &[]).len(), 2, "a split model comes whole");
        let odd = [f("m.IQ1_S.gguf", 3), f("m.F16.gguf", 16)];
        assert_eq!(pick(&odd, &[])[0].path, "m.IQ1_S.gguf", "none preferred: the smallest");
        let st = [f("model-00001.safetensors", 5), f("pytorch_model.bin", 5), f("config.json", 1), f("tokenizer.json", 1), f(".gitattributes", 1), f("onnx/model.onnx", 5)];
        let p: Vec<&str> = pick(&st, &[]).iter().map(|f| f.path.as_str()).collect();
        assert_eq!(p, ["model-00001.safetensors", "config.json", "tokenizer.json"]);
        let p: Vec<&str> = pick(&st, &["*.onnx".into()]).iter().map(|f| f.path.as_str()).collect();
        assert_eq!(p, ["onnx/model.onnx"], "patterns match the name in a folder too");
        assert!(glob("*q4_k_m*", "Model.Q4_K_M.gguf") && !glob("*.bin", "x.bins"));
    }

    #[test]
    fn a_files_address_is_encoded_piece_by_piece() {
        let m = parse("org/model").unwrap();
        assert_eq!(file_url("https://huggingface.co/", &m, "sub dir/a+b.json"), "https://huggingface.co/org/model/resolve/main/sub%20dir/a%2Bb.json");
    }
}
