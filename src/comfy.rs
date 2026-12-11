// ComfyUI client: builds the Qwen-Image graphs (ported from ~/.claude/skills/comfy-image/comfy.py), uploads a picture,
// queues a job, polls its history, fetches the result bytes and reads the queue length.
// HTTP is a small std `TcpStream` client (HTTP/1.1, `Connection: close`): the server is plain HTTP on the LAN (no TLS, no auth),
// so one extra crate (ureq/reqwest + their TLS stacks) would only add build time and binary size. Every call blocks:
// run them on a backend thread, never on the UI thread.
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::Path;
use std::time::{Duration, Instant};

pub const DEFAULT_URL: &str = "http://truenas:8188";
/// Where the server's output folder shows up on the LAN (results land in `<share>\<subfolder>\<filename>`).
pub const SHARE: &str = r"\\TRUENAS\storage\ComfyUI";
pub const DEFAULT_DENOISE: f64 = 0.55;
const MAX_BODY: usize = 128 << 20;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);

// ---------- settings ----------

/// `<data dir>/comfy.json`: `{"url": "http://host:8188"}`. Missing or unreadable file = the default.
pub fn settings_file() -> std::path::PathBuf { crate::util::data_dir().join("comfy.json") }

pub fn base_url() -> String {
    let url = crate::util::read_json(&settings_file()).and_then(|v| v.get("url").and_then(Value::as_str).map(str::to_string));
    url.map(|u| u.trim().trim_end_matches('/').to_string()).filter(|u| !u.is_empty()).unwrap_or_else(|| DEFAULT_URL.to_string())
}

// ---------- graphs (pure) ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Size { Square, Wide, Tall, Custom(u32, u32) }

impl Size {
    pub fn dims(self) -> (u32, u32) {
        match self { Size::Square => (1024, 1024), Size::Wide => (1664, 928), Size::Tall => (928, 1664), Size::Custom(w, h) => (w, h) }
    }
    /// "square" / "wide" / "tall" / "1280x720".
    pub fn parse(s: &str) -> Option<Size> {
        match s.trim().to_ascii_lowercase().as_str() {
            "square" => Some(Size::Square),
            "wide" => Some(Size::Wide),
            "tall" => Some(Size::Tall),
            t => {
                let (w, h) = t.split_once('x')?;
                let (w, h) = (w.trim().parse::<u32>().ok()?, h.trim().parse::<u32>().ok()?);
                if w == 0 || h == 0 { None } else { Some(Size::Custom(w, h)) }
            }
        }
    }
}

/// A seed in the same range as comfy.py (`random.randint(0, 2**32)`).
pub fn random_seed() -> u64 { (uuid::Uuid::new_v4().as_u128() % (1u128 << 32)) as u64 }

/// The shared part: model, LoRA, text encoders, sampler, decode, save. `latent` is the node reference feeding the sampler.
fn base_graph(prompt: &str, latent: Value, seed: u64, denoise: f64, prefix: &str) -> serde_json::Map<String, Value> {
    let v = json!({
        "1": {"class_type": "UnetLoaderGGUF", "inputs": {"unet_name": "qwen-image-2512-Q4_K_M.gguf"}},
        "2": {"class_type": "LoraLoaderModelOnly", "inputs": {"model": ["1", 0], "strength_model": 1.0,
              "lora_name": "Qwen-Image-2512-Lightning-4steps-V1.0-bf16.safetensors"}},
        "3": {"class_type": "ModelSamplingAuraFlow", "inputs": {"model": ["2", 0], "shift": 3.1}},
        "4": {"class_type": "CLIPLoader", "inputs": {"clip_name": "qwen_2.5_vl_7b_fp8_scaled.safetensors", "type": "qwen_image", "device": "default"}},
        "5": {"class_type": "CLIPTextEncode", "inputs": {"clip": ["4", 0], "text": prompt}},
        "6": {"class_type": "CLIPTextEncode", "inputs": {"clip": ["4", 0], "text": ""}},
        "9": {"class_type": "VAELoader", "inputs": {"vae_name": "qwen_image_vae.safetensors"}},
        "8": {"class_type": "KSampler", "inputs": {"model": ["3", 0], "positive": ["5", 0], "negative": ["6", 0], "latent_image": latent,
              "seed": seed, "steps": 4, "cfg": 1.0, "sampler_name": "euler", "scheduler": "simple", "denoise": denoise}},
        "10": {"class_type": "VAEDecode", "inputs": {"samples": ["8", 0], "vae": ["9", 0]}},
        "11": {"class_type": "SaveImage", "inputs": {"images": ["10", 0], "filename_prefix": prefix}},
    });
    match v { Value::Object(m) => m, _ => unreachable!() }
}

/// Text to image: an empty latent of `size`, denoise 1.0. The result is the `"prompt"` value to POST.
pub fn gen_graph(prompt: &str, size: Size, seed: u64, prefix: &str) -> Value {
    let (w, h) = size.dims();
    let mut g = base_graph(prompt, json!(["7", 0]), seed, 1.0, prefix);
    g.insert("7".into(), json!({"class_type": "EmptySD3LatentImage", "inputs": {"width": w, "height": h, "batch_size": 1}}));
    Value::Object(g)
}

/// Picture to picture: `uploaded` is the name `/upload/image` returned. Scaled to 1.5 megapixels, encoded, sampled at `denoise`.
pub fn edit_graph(prompt: &str, uploaded: &str, seed: u64, denoise: f64, prefix: &str) -> Value {
    let mut g = base_graph(prompt, json!(["14", 0]), seed, denoise, prefix);
    g.insert("12".into(), json!({"class_type": "LoadImage", "inputs": {"image": uploaded}}));
    g.insert("13".into(), json!({"class_type": "ImageScaleToTotalPixels", "inputs": {"image": ["12", 0],
        "upscale_method": "lanczos", "megapixels": 1.5, "resolution_steps": 16}}));
    g.insert("14".into(), json!({"class_type": "VAEEncode", "inputs": {"pixels": ["13", 0], "vae": ["9", 0]}}));
    Value::Object(g)
}

// ---------- responses (pure) ----------

/// One saved result as ComfyUI reports it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImageRef { pub filename: String, pub subfolder: String, pub kind: String }

impl ImageRef {
    /// Where the file is on the storage share.
    pub fn share_path(&self) -> String {
        let sub = self.subfolder.replace('/', "\\");
        if sub.is_empty() { format!("{SHARE}\\{}", self.filename) } else { format!("{SHARE}\\{sub}\\{}", self.filename) }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum JobState { Pending, Done(Vec<ImageRef>), Failed(String) }

/// Read `/history/<id>`: not there yet or no images yet = Pending; an execution error or a finished run without an image = Failed.
pub fn parse_history(v: &Value, id: &str) -> JobState {
    let Some(job) = v.get(id) else { return JobState::Pending };
    let status = job.get("status");
    let status_str = status.and_then(|s| s.get("status_str")).and_then(Value::as_str).unwrap_or("");
    if status_str == "error" {
        let msgs: Vec<&Value> = status.and_then(|s| s.get("messages")).and_then(Value::as_array)
            .map(|a| a.iter().filter(|m| m.get(0).and_then(Value::as_str) == Some("execution_error")).collect()).unwrap_or_default();
        let s = serde_json::to_string(&msgs).unwrap_or_default();
        return JobState::Failed(format!("ComfyUI error: {}", s.chars().take(1500).collect::<String>()));
    }
    let mut out = Vec::new();
    if let Some(outputs) = job.get("outputs").and_then(Value::as_object) {
        for node in outputs.values() {
            for im in node.get("images").and_then(Value::as_array).into_iter().flatten() {
                let s = |k: &str| im.get(k).and_then(Value::as_str).unwrap_or("").to_string();
                let filename = s("filename");
                if filename.is_empty() { continue; }
                out.push(ImageRef { filename, subfolder: s("subfolder"), kind: if s("type").is_empty() { "output".into() } else { s("type") } });
            }
        }
    }
    if !out.is_empty() { return JobState::Done(out); }
    let completed = status.and_then(|s| s.get("completed")).and_then(Value::as_bool).unwrap_or(false);
    if completed || status_str == "success" { JobState::Failed("ComfyUI finished without an image".into()) } else { JobState::Pending }
}

/// Jobs in front of a new one: running + pending, from `/queue`.
pub fn parse_queue_len(v: &Value) -> usize {
    let n = |k: &str| v.get(k).and_then(Value::as_array).map_or(0, |a| a.len());
    n("queue_running") + n("queue_pending")
}

/// `/upload/image` answer -> the name to put in `LoadImage` (`subfolder/name` when there is a subfolder).
pub fn parse_upload(v: &Value) -> Result<String, String> {
    let name = v.get("name").and_then(Value::as_str).ok_or("upload answer has no name")?;
    let sub = v.get("subfolder").and_then(Value::as_str).unwrap_or("");
    Ok(if sub.is_empty() { name.to_string() } else { format!("{sub}/{name}") })
}

/// multipart/form-data body for `/upload/image`: the file as `image` plus `overwrite=true`.
pub fn multipart_body(boundary: &str, filename: &str, ctype: &str, data: &[u8]) -> Vec<u8> {
    let filename = filename.replace(['"', '\r', '\n'], "_");
    let mut b = format!("--{boundary}\r\nContent-Disposition: form-data; name=\"image\"; filename=\"{filename}\"\r\nContent-Type: {ctype}\r\n\r\n").into_bytes();
    b.extend_from_slice(data);
    b.extend_from_slice(format!("\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"overwrite\"\r\n\r\ntrue\r\n--{boundary}--\r\n").as_bytes());
    b
}

fn ctype_for(ext: &str) -> &'static str {
    match ext { "png" => "image/png", "jpg" | "jpeg" => "image/jpeg", "webp" => "image/webp", "gif" => "image/gif", "bmp" => "image/bmp", _ => "application/octet-stream" }
}

fn pct_encode(s: &str) -> String {
    let mut o = String::new();
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') { o.push(b as char) } else { o.push_str(&format!("%{b:02X}")) }
    }
    o
}

/// The `/view` path for a result.
pub fn view_path(im: &ImageRef) -> String {
    format!("/view?filename={}&subfolder={}&type={}", pct_encode(&im.filename), pct_encode(&im.subfolder), pct_encode(&im.kind))
}

// ---------- HTTP (std) ----------

/// `http://host[:port][/path]` -> (host, port). Only plain http.
pub fn parse_base(url: &str) -> Result<(String, u16), String> {
    let rest = url.trim().strip_prefix("http://").ok_or_else(|| format!("ComfyUI address must start with http:// ({url})"))?;
    let hostport = rest.split('/').next().unwrap_or("");
    if hostport.is_empty() { return Err(format!("ComfyUI address has no host ({url})")); }
    match hostport.rsplit_once(':') {
        Some((h, p)) if !h.is_empty() => Ok((h.to_string(), p.parse::<u16>().map_err(|_| format!("bad port in {url}"))?)),
        _ => Ok((hostport.to_string(), 80)),
    }
}

/// Decode a `Transfer-Encoding: chunked` body.
fn dechunk(mut b: &[u8]) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    loop {
        let eol = b.windows(2).position(|w| w == b"\r\n").ok_or("bad chunked body")?;
        let size_s = std::str::from_utf8(&b[..eol]).map_err(|_| "bad chunk size")?;
        let size = usize::from_str_radix(size_s.split(';').next().unwrap_or("").trim(), 16).map_err(|_| "bad chunk size")?;
        b = &b[eol + 2..];
        if size == 0 { return Ok(out); }
        if b.len() < size { return Err("chunked body cut short".into()); }
        out.extend_from_slice(&b[..size]);
        b = b.get(size + 2..).ok_or("chunked body cut short")?;
    }
}

/// Split a raw HTTP response into (status, body).
fn parse_response(raw: &[u8]) -> Result<(u16, Vec<u8>), String> {
    let end = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or("no HTTP answer")?;
    let head = String::from_utf8_lossy(&raw[..end]).into_owned();
    let mut lines = head.lines();
    let status = lines.next().and_then(|l| l.split_whitespace().nth(1)).and_then(|c| c.parse::<u16>().ok()).ok_or("bad HTTP status line")?;
    let mut chunked = false;
    let mut len: Option<usize> = None;
    for l in lines {
        let Some((k, v)) = l.split_once(':') else { continue };
        let (k, v) = (k.trim().to_ascii_lowercase(), v.trim());
        if k == "transfer-encoding" && v.to_ascii_lowercase().contains("chunked") { chunked = true; }
        if k == "content-length" { len = v.parse().ok(); }
    }
    let body = &raw[end + 4..];
    let body = if chunked { dechunk(body)? } else if let Some(n) = len { body[..n.min(body.len())].to_vec() } else { body.to_vec() };
    Ok((status, body))
}

/// One request, whole answer. 2xx = Ok(body); anything else = Err with the status and the start of the body.
pub fn http(base: &str, method: &str, path: &str, ctype: Option<&str>, body: &[u8], timeout: Duration) -> Result<Vec<u8>, String> {
    let (host, port) = parse_base(base)?;
    let addr = (host.as_str(), port).to_socket_addrs().map_err(|e| format!("can't find {host}: {e}"))?
        .next().ok_or_else(|| format!("can't find {host}"))?;
    let mut s = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT).map_err(|e| format!("can't reach ComfyUI at {host}:{port}: {e}"))?;
    let _ = s.set_read_timeout(Some(timeout));
    let _ = s.set_write_timeout(Some(timeout));
    let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {host}:{port}\r\nConnection: close\r\nAccept: */*\r\nUser-Agent: catz-code\r\n");
    if let Some(c) = ctype { req.push_str(&format!("Content-Type: {c}\r\n")); }
    if method != "GET" || !body.is_empty() { req.push_str(&format!("Content-Length: {}\r\n", body.len())); }
    req.push_str("\r\n");
    s.write_all(req.as_bytes()).and_then(|_| s.write_all(body)).map_err(|e| format!("sending to ComfyUI failed: {e}"))?;
    let mut raw = Vec::new();
    let mut buf = [0u8; 16384];
    loop {
        match s.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => { raw.extend_from_slice(&buf[..n]); if raw.len() > MAX_BODY { return Err("ComfyUI answer too large".into()); } }
            Err(e) if matches!(e.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock) => return Err("ComfyUI did not answer in time".into()),
            // Connection: close servers may reset after the last byte; keep what arrived if it holds a whole head.
            Err(e) => { if raw.windows(4).any(|w| w == b"\r\n\r\n") { break } else { return Err(format!("reading from ComfyUI failed: {e}")) } }
        }
    }
    let (status, body) = parse_response(&raw)?;
    if (200..300).contains(&status) { Ok(body) } else {
        let text = String::from_utf8_lossy(&body);
        Err(format!("ComfyUI answered {status}: {}", text.chars().take(1500).collect::<String>()))
    }
}

fn get_json(base: &str, path: &str) -> Result<Value, String> {
    let b = http(base, "GET", path, None, &[], Duration::from_secs(30))?;
    serde_json::from_slice(&b).map_err(|e| format!("ComfyUI sent bad JSON: {e}"))
}

// ---------- calls ----------

/// Upload a picture; returns the name for `edit_graph`. The server file name is random so two chats never overwrite each other.
pub fn upload_image(base: &str, path: &Path) -> Result<String, String> {
    let data = std::fs::read(path).map_err(|e| format!("can't read {}: {e}", path.display()))?;
    let ext = path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).filter(|e| !e.is_empty()).unwrap_or_else(|| "png".into());
    let name = format!("catz_{}.{ext}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
    let boundary = uuid::Uuid::new_v4().simple().to_string();
    let body = multipart_body(&boundary, &name, ctype_for(&ext), &data);
    let ans = http(base, "POST", "/upload/image", Some(&format!("multipart/form-data; boundary={boundary}")), &body, Duration::from_secs(60))?;
    let v: Value = serde_json::from_slice(&ans).map_err(|e| format!("ComfyUI sent bad JSON: {e}"))?;
    parse_upload(&v)
}

/// Queue a graph; returns its prompt id.
pub fn queue(base: &str, graph: &Value) -> Result<String, String> {
    let body = serde_json::to_vec(&json!({ "prompt": graph })).map_err(|e| e.to_string())?;
    let ans = http(base, "POST", "/prompt", Some("application/json"), &body, Duration::from_secs(30))
        .map_err(|e| e.replacen("ComfyUI answered", "ComfyUI rejected the job:", 1))?;
    let v: Value = serde_json::from_slice(&ans).map_err(|e| format!("ComfyUI sent bad JSON: {e}"))?;
    v.get("prompt_id").and_then(Value::as_str).map(str::to_string).ok_or_else(|| "ComfyUI gave no prompt_id".into())
}

pub fn job_state(base: &str, id: &str) -> Result<JobState, String> {
    Ok(parse_history(&get_json(base, &format!("/history/{}", pct_encode(id)))?, id))
}

pub fn queue_len(base: &str) -> Result<usize, String> { Ok(parse_queue_len(&get_json(base, "/queue")?)) }

/// The bytes of a result picture (PNG).
pub fn fetch_image(base: &str, im: &ImageRef) -> Result<Vec<u8>, String> {
    http(base, "GET", &view_path(im), None, &[], Duration::from_secs(60))
}

/// Poll every `every` until the job is done, failed, or `keep_going(elapsed)` returns false (cancel / timeout).
/// A failed poll (server busy) is retried until the deadline; the last error is reported on timeout.
pub fn wait_for(base: &str, id: &str, every: Duration, limit: Duration, mut keep_going: impl FnMut(Duration) -> bool) -> Result<Vec<ImageRef>, String> {
    let t0 = Instant::now();
    let mut last_err = None;
    loop {
        match job_state(base, id) {
            Ok(JobState::Done(v)) => return Ok(v),
            Ok(JobState::Failed(e)) => return Err(e),
            Ok(JobState::Pending) => last_err = None,
            Err(e) => last_err = Some(e),
        }
        let el = t0.elapsed();
        if el >= limit { return Err(last_err.unwrap_or_else(|| "timed out waiting for ComfyUI (check its queue)".into())); }
        if !keep_going(el) { return Err("cancelled".into()); }
        std::thread::sleep(every);
    }
}

/// Everything for one text-to-image job, start to finish (blocks up to `limit`). Returns the seed used and the saved results.
pub fn generate(base: &str, prompt: &str, size: Size, seed: Option<u64>, prefix: &str, limit: Duration, keep_going: impl FnMut(Duration) -> bool) -> Result<(u64, Vec<ImageRef>), String> {
    let seed = seed.unwrap_or_else(random_seed);
    let id = queue(base, &gen_graph(prompt, size, seed, prefix))?;
    Ok((seed, wait_for(base, &id, Duration::from_secs(3), limit, keep_going)?))
}

/// Everything for one picture-to-picture job.
pub fn edit(base: &str, prompt: &str, image: &Path, denoise: f64, seed: Option<u64>, prefix: &str, limit: Duration, keep_going: impl FnMut(Duration) -> bool) -> Result<(u64, Vec<ImageRef>), String> {
    let seed = seed.unwrap_or_else(random_seed);
    let up = upload_image(base, image)?;
    let id = queue(base, &edit_graph(prompt, &up, seed, denoise, prefix))?;
    Ok((seed, wait_for(base, &id, Duration::from_secs(3), limit, keep_going)?))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn gen_graph_sizes_seed_and_denoise() {
        for (size, w, h) in [(Size::Square, 1024, 1024), (Size::Wide, 1664, 928), (Size::Tall, 928, 1664), (Size::Custom(640, 480), 640, 480)] {
            let g = gen_graph("a cat", size, 42, "chat/gen");
            assert_eq!(g["7"]["class_type"], "EmptySD3LatentImage");
            assert_eq!(g["7"]["inputs"]["width"], w);
            assert_eq!(g["7"]["inputs"]["height"], h);
            assert_eq!(g["7"]["inputs"]["batch_size"], 1);
            assert_eq!(g["8"]["inputs"]["latent_image"], json!(["7", 0]));
            assert_eq!(g["8"]["inputs"]["seed"], 42);
            assert_eq!(g["8"]["inputs"]["denoise"], 1.0);
            assert_eq!(g["8"]["inputs"]["steps"], 4);
            assert_eq!(g["5"]["inputs"]["text"], "a cat");
            assert_eq!(g["6"]["inputs"]["text"], "");
            assert_eq!(g["11"]["inputs"]["filename_prefix"], "chat/gen");
            assert!(g.get("12").is_none() && g.get("14").is_none());
        }
    }

    #[test]
    fn edit_graph_loads_scales_encodes_and_uses_denoise() {
        let g = edit_graph("make it night", "sub/catz_ab.png", 7, 0.55, "chat/edit");
        assert_eq!(g["12"]["class_type"], "LoadImage");
        assert_eq!(g["12"]["inputs"]["image"], "sub/catz_ab.png");
        assert_eq!(g["13"]["inputs"]["image"], json!(["12", 0]));
        assert_eq!(g["13"]["inputs"]["megapixels"], 1.5);
        assert_eq!(g["14"]["class_type"], "VAEEncode");
        assert_eq!(g["14"]["inputs"]["vae"], json!(["9", 0]));
        assert_eq!(g["8"]["inputs"]["latent_image"], json!(["14", 0]));
        assert_eq!(g["8"]["inputs"]["denoise"], 0.55);
        assert_eq!(g["8"]["inputs"]["seed"], 7);
        assert!(g.get("7").is_none());
        assert_eq!(g["11"]["inputs"]["filename_prefix"], "chat/edit");
    }

    #[test]
    fn every_node_reference_points_at_a_node() {
        for g in [gen_graph("p", Size::Square, 1, "x"), edit_graph("p", "i.png", 1, 0.5, "x")] {
            let nodes = g.as_object().unwrap();
            for n in nodes.values() {
                for v in n["inputs"].as_object().unwrap().values() {
                    if let Some([id, _]) = v.as_array().map(|a| a.as_slice()) { assert!(nodes.contains_key(id.as_str().unwrap()), "dangling {id}"); }
                }
            }
        }
    }

    #[test]
    fn size_parse() {
        assert_eq!(Size::parse("Square"), Some(Size::Square));
        assert_eq!(Size::parse(" wide "), Some(Size::Wide));
        assert_eq!(Size::parse("tall"), Some(Size::Tall));
        assert_eq!(Size::parse("1280X720"), Some(Size::Custom(1280, 720)));
        assert_eq!(Size::parse("0x5"), None);
        assert_eq!(Size::parse("huge"), None);
    }

    #[test]
    fn seed_in_range() { for _ in 0..50 { assert!(random_seed() < (1 << 32)); } }

    #[test]
    fn history_states() {
        let id = "abc";
        assert_eq!(parse_history(&json!({}), id), JobState::Pending);
        assert_eq!(parse_history(&json!({"abc": {"status": {"status_str": "running"}, "outputs": {}}}), id), JobState::Pending);
        let done = json!({"abc": {"status": {"status_str": "success", "completed": true},
            "outputs": {"11": {"images": [{"filename": "gen_00001_.png", "subfolder": "chat", "type": "output"}]}}}});
        let JobState::Done(v) = parse_history(&done, id) else { panic!() };
        assert_eq!(v[0].share_path(), r"\\TRUENAS\storage\ComfyUI\chat\gen_00001_.png");
        assert_eq!(view_path(&v[0]), "/view?filename=gen_00001_.png&subfolder=chat&type=output");
        let err = json!({"abc": {"status": {"status_str": "error", "messages": [["execution_start", {}], ["execution_error", {"exception_message": "OOM"}]]}, "outputs": {}}});
        match parse_history(&err, id) { JobState::Failed(m) => assert!(m.contains("OOM") && !m.contains("execution_start")), s => panic!("{s:?}") }
        let empty = json!({"abc": {"status": {"status_str": "success", "completed": true}, "outputs": {}}});
        assert!(matches!(parse_history(&empty, id), JobState::Failed(_)));
    }

    #[test]
    fn queue_and_upload_parsing() {
        assert_eq!(parse_queue_len(&json!({"queue_running": [[0]], "queue_pending": [[1], [2]]})), 3);
        assert_eq!(parse_queue_len(&json!({})), 0);
        assert_eq!(parse_upload(&json!({"name": "a.png", "subfolder": "", "type": "input"})).unwrap(), "a.png");
        assert_eq!(parse_upload(&json!({"name": "a.png", "subfolder": "s"})).unwrap(), "s/a.png");
        assert!(parse_upload(&json!({})).is_err());
    }

    #[test]
    fn multipart_shape() {
        let b = multipart_body("BND", "x\".png", "image/png", &[1, 2, 3]);
        let s = String::from_utf8_lossy(&b);
        assert!(s.starts_with("--BND\r\nContent-Disposition: form-data; name=\"image\"; filename=\"x_.png\"\r\nContent-Type: image/png\r\n\r\n"));
        assert!(s.contains("name=\"overwrite\"\r\n\r\ntrue\r\n--BND--\r\n"));
        let at = b.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
        assert_eq!(&b[at..at + 3], &[1, 2, 3]);
    }

    /// By hand against the real server (`cargo test comfy_live -- --ignored --nocapture`): one square gen, then fetch the PNG.
    #[test]
    #[ignore]
    fn comfy_live_gen() {
        let base = base_url();
        println!("server {base}, queue before: {:?}", queue_len(&base));
        let (seed, res) = generate(&base, "a small orange cat sitting on a windowsill, soft light", Size::Square, None, "chat/gen", Duration::from_secs(600), |_| true).unwrap();
        println!("seed {seed}: {}", res[0].share_path());
        let png = fetch_image(&base, &res[0]).unwrap();
        assert_eq!(&png[1..4], b"PNG");
        println!("fetched {} bytes", png.len());
    }

    #[test]
    fn base_url_parsing() {
        assert_eq!(parse_base("http://truenas:8188").unwrap(), ("truenas".into(), 8188));
        assert_eq!(parse_base("http://10.0.0.5/").unwrap(), ("10.0.0.5".into(), 80));
        assert!(parse_base("https://x").is_err());
        assert!(parse_base("http://").is_err());
        assert!(parse_base("http://h:99999").is_err());
    }

    #[test]
    fn response_parsing() {
        let r = b"HTTP/1.1 200 OK\r\nContent-Length: 3\r\n\r\nabcEXTRA";
        assert_eq!(parse_response(r).unwrap(), (200, b"abc".to_vec()));
        let c = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n2;x=1\r\nde\r\n0\r\n\r\n";
        assert_eq!(parse_response(c).unwrap(), (200, b"abcde".to_vec()));
        assert!(parse_response(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nab").is_err());
        assert!(parse_response(b"junk").is_err());
    }

    /// A one-shot fake ComfyUI on a loopback port: answers each request with `reply(request_text)` and records it.
    fn fake(replies: Vec<Vec<u8>>) -> (String, std::thread::JoinHandle<Vec<Vec<u8>>>) {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
        let h = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for r in replies {
                let (mut s, _) = l.accept().unwrap();
                let mut got = Vec::new();
                let mut buf = [0u8; 8192];
                loop {
                    let n = s.read(&mut buf).unwrap();
                    got.extend_from_slice(&buf[..n]);
                    if let Some(e) = got.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&got[..e]).to_ascii_lowercase();
                        let want = head.lines().find_map(|l| l.strip_prefix("content-length:").and_then(|v| v.trim().parse::<usize>().ok())).unwrap_or(0);
                        if got.len() >= e + 4 + want { break; }
                    }
                    if n == 0 { break; }
                }
                seen.push(got);
                s.write_all(&r).unwrap();
            }
            seen
        });
        (url, h)
    }

    fn ok(body: &str) -> Vec<u8> { format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len()).into_bytes() }

    #[test]
    fn full_edit_job_against_a_fake_server() {
        let png = vec![0x89, b'P', b'N', b'G', 1, 2, 3];
        let mut view = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n", png.len()).into_bytes();
        view.extend_from_slice(&png);
        let hist = r#"{"pid1": {"status": {"status_str": "success", "completed": true}, "outputs": {"11": {"images": [{"filename": "e_1_.png", "subfolder": "chat", "type": "output"}]}}}}"#;
        let (url, h) = fake(vec![
            ok(r#"{"name": "catz.png", "subfolder": "", "type": "input"}"#),
            ok(r#"{"prompt_id": "pid1", "number": 1}"#),
            ok("{}"),
            ok(hist),
            view,
            ok(r#"{"queue_running": [], "queue_pending": [[1]]}"#),
        ]);
        let dir = std::env::temp_dir().join(format!("comfy-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let img = dir.join("in.png");
        std::fs::write(&img, [9u8, 9, 9]).unwrap();
        let (seed, res) = edit(&url, "night", &img, 0.6, Some(5), "chat/edit", Duration::from_secs(20), |_| true).unwrap();
        assert_eq!(seed, 5);
        assert_eq!(res.len(), 1);
        assert_eq!(fetch_image(&url, &res[0]).unwrap(), png);
        assert_eq!(queue_len(&url).unwrap(), 1);
        let seen = h.join().unwrap();
        let text = |i: usize| String::from_utf8_lossy(&seen[i]).into_owned();
        assert!(text(0).starts_with("POST /upload/image HTTP/1.1") && text(0).contains("multipart/form-data; boundary="));
        assert!(text(1).starts_with("POST /prompt HTTP/1.1"));
        let body = &text(1)[text(1).find("\r\n\r\n").unwrap() + 4..];
        let sent: Value = serde_json::from_str(body).unwrap();
        assert_eq!(sent["prompt"]["12"]["inputs"]["image"], "catz.png");
        assert_eq!(sent["prompt"]["8"]["inputs"]["denoise"], 0.6);
        assert!(text(2).starts_with("GET /history/pid1 HTTP/1.1"));
        assert!(text(4).starts_with("GET /view?filename=e_1_.png&subfolder=chat&type=output HTTP/1.1"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejected_job_and_unreachable_server_are_errors() {
        let body = r#"{"error": "bad graph"}"#;
        let (url, h) = fake(vec![format!("HTTP/1.1 400 Bad Request\r\nContent-Length: {}\r\n\r\n{body}", body.len()).into_bytes()]);
        let e = queue(&url, &gen_graph("p", Size::Square, 1, "x")).unwrap_err();
        assert!(e.contains("rejected the job") && e.contains("400") && e.contains("bad graph"), "{e}");
        h.join().unwrap();
        // nothing listens on this port any more
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let dead = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
        drop(l);
        assert!(queue_len(&dead).unwrap_err().contains("can't reach"));
    }

    #[test]
    fn wait_for_can_be_cancelled() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
        drop(l);
        let r = wait_for(&url, "x", Duration::from_millis(1), Duration::from_secs(5), |_| false);
        assert_eq!(r.unwrap_err(), "cancelled");
    }
}
