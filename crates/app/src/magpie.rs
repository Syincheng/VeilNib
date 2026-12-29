//! Opt-in loopback adapter. No endpoint accepts an arbitrary URL. No connection
//! to a document service is made until the user explicitly selects this mode.
use aho_corasick::AhoCorasick;
use privacy_redaction::{
    Detection, DetectionMode, DetectionSource, EngineError as Error, MAX_BYTES, MAX_CANDIDATES,
    Observer, Progress, RedactionEngine, Result, RuleConfig, Rules, SensitiveKind as Kind,
    SensitiveSpan, fuse,
};
use reqwest::{
    blocking::{Client, RequestBuilder, Response},
    header::{CONTENT_TYPE, COOKIE, HeaderValue, LOCATION, ORIGIN, SET_COOKIE},
    redirect::Policy,
};
use serde::Deserialize;
use std::{collections::BTreeSet, io::Read, ops::Range, time::Duration};
use zeroize::{Zeroize, Zeroizing};

const LIMIT: usize = 48 * 1024;
const MAX_RESPONSE: u64 = 4 << 20;
const MODEL: &str = "/api/privacy-model";
const OCR: &str = "/api/image-reader";
const PREVIEW: &str = "/api/masking/preview";
pub const ADDRESS: &str = "127.0.0.1:3430";
pub const SERVICE: &str = "Privacy Studio Magpie";

#[derive(Deserialize)]
struct Preview {
    text: String,
    hits: Vec<Hit>,
    off: bool,
}
impl Drop for Preview {
    fn drop(&mut self) {
        self.text.zeroize()
    }
}
#[derive(Deserialize)]
struct Hit {
    kind: String,
    by: String,
    placeholder: String,
    #[serde(default)]
    head: String,
    #[serde(default)]
    action: String,
    len: usize,
}
impl Drop for Hit {
    fn drop(&mut self) {
        self.head.zeroize();
        self.placeholder.zeroize()
    }
}
#[derive(Deserialize)]
struct Model {
    model: String,
    on: bool,
    installed: bool,
    #[serde(default)]
    running: bool,
}
#[derive(Deserialize)]
struct ImageReader {
    reader: String,
    on: bool,
}

#[derive(Clone, Copy)]
pub struct Status {
    pub model: &'static str,
    pub running: bool,
    pub reader: &'static str,
}

pub struct Adapter {
    client: Client,
    origin: String,
    cookie: HeaderValue,
    pub status: Status,
    rules: Rules,
    disabled: Vec<Kind>,
}

fn require(ok: bool) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(Error::AdapterResponse)
    }
}

fn segment(text: &str) -> Vec<Range<usize>> {
    let mut windows = vec![];
    let mut a = 0;
    while a < text.len() {
        let mut b = text.floor_char_boundary((a + LIMIT).min(text.len()));
        // JSON escapes for control characters can multiply the wire size by six.
        if text[a..b].bytes().filter(|v| *v < 0x20).count() > LIMIT / 2 {
            b = text.floor_char_boundary((a + 40 * 1024).min(text.len()));
        }
        if b < text.len() {
            // Prefer a paragraph near the end of the window. Keep context on
            // both sides even for one long unbroken line.
            if let Some(pos) = text[a..b].rfind('\n')
                && pos >= LIMIT / 2
            {
                b = a + pos + 1
            }
        }
        windows.push(a..b);
        if b == text.len() {
            break;
        }
        a = text.ceil_char_boundary(b - 512);
    }
    windows
}

fn kind(value: &str) -> Result<Kind> {
    require(
        !value.is_empty()
            && value.len() <= 80
            && value
                .bytes()
                .all(|b| b.is_ascii_uppercase() || b == b'_' || b.is_ascii_digit()),
    )?;
    Ok(match value {
        "PERSON" | "NAME" => Kind::Person,
        "ORG" | "ORGANIZATION" => Kind::Org,
        "ADDRESS" | "LOCATION" => Kind::Address,
        "PHONE" | "MOBILE" => Kind::Phone,
        "EMAIL" => Kind::Email,
        "ID_CARD" => Kind::IdCard,
        "BANK_CARD" | "CARD" => Kind::Card,
        "IP" | "IP_ADDRESS" => Kind::Ip,
        "ACCOUNT" | "USERNAME" => Kind::Account,
        "SECRET" | "API_KEY" | "TOKEN" => Kind::Secret,
        "URL" => Kind::Url,
        "DATE" => Kind::Date,
        _ => Kind::Custom,
    })
}

fn align(input: &str, output: &Preview, base: usize) -> Result<Vec<SensitiveSpan>> {
    if output.off {
        return Err(Error::AdapterOff);
    }
    if output.hits.is_empty() {
        require(output.text == input)?;
        return Ok(Vec::new());
    }
    require(output.hits.len() <= input.chars().count() && output.hits.len() <= MAX_CANDIDATES)?;
    let mut tokens = BTreeSet::new();
    for hit in &output.hits {
        require(
            matches!(hit.action.as_str(), "" | "mask")
                && matches!(
                    hit.by.as_str(),
                    "model" | "rule" | "word" | "known" | "yours" | "plugin"
                )
                && !hit.placeholder.is_empty()
                && hit.placeholder.len() <= 512
                && hit.len > 0,
        )?;
        tokens.insert(hit.placeholder.as_str());
    }
    let machine = AhoCorasick::new(tokens).map_err(|_| Error::AdapterResponse)?;
    require(!machine.is_match(input))?;
    let mut matches = machine.find_overlapping_iter(&output.text);
    let mut a = 0;
    let mut b = 0;
    let mut spans = Vec::with_capacity(output.hits.len());
    for hit in &output.hits {
        let m = matches.next().ok_or(Error::AdapterResponse)?;
        let keep = output
            .text
            .get(b..m.start())
            .ok_or(Error::AdapterResponse)?;
        require(
            output.text.get(m.start()..m.end()) == Some(hit.placeholder.as_str())
                && input[a..].starts_with(keep),
        )?;
        let left = a + keep.len();
        let mut chars = input[left..].chars();
        require(chars.nth(hit.len - 1).is_some())?;
        a = input.len() - chars.as_str().len();
        require(input[left..a].starts_with(&hit.head))?;
        spans.push(SensitiveSpan {
            start: base + left,
            end: base + a,
            kind: kind(&hit.kind)?,
            source: DetectionSource::Magpie,
            confidence: None,
        });
        b = m.end();
    }
    require(matches.next().is_none() && input[a..] == output.text[b..])?;
    Ok(spans)
}

fn key() -> Result<Zeroizing<Vec<u8>>> {
    security_framework::passwords::get_generic_password(SERVICE, ADDRESS)
        .map(Zeroizing::new)
        .map_err(|_| Error::AdapterAuth)
}
fn decode<T: serde::de::DeserializeOwned>(response: Response) -> Result<T> {
    if matches!(response.status().as_u16(), 401 | 403) {
        return Err(Error::AdapterAuth);
    }
    require(
        response.status().as_u16() == 200
            && response
                .headers()
                .get(CONTENT_TYPE)
                .and_then(|v| v.to_str().ok())
                .is_some_and(|v| v.split(';').next() == Some("application/json")),
    )?;
    let mut buffer = Zeroizing::new(Vec::new());
    response
        .take(MAX_RESPONSE + 1)
        .read_to_end(&mut buffer)
        .map_err(|_| Error::AdapterOffline)?;
    require(buffer.len() as u64 <= MAX_RESPONSE)?;
    serde_json::from_slice(&buffer).map_err(|_| Error::AdapterResponse)
}

impl Adapter {
    pub fn connect(config: RuleConfig, disabled: &[Kind]) -> Result<Self> {
        let port = 3430u16;
        let origin = format!("http://127.0.0.1:{port}");
        let client = Client::builder()
            .no_proxy()
            .redirect(Policy::none())
            .connect_timeout(Duration::from_secs(3))
            .timeout(Duration::from_secs(45))
            .build()
            .map_err(|_| Error::AdapterOffline)?;
        let test = client
            .get(format!("{origin}{MODEL}"))
            .header(ORIGIN, &origin)
            .send()
            .map_err(|_| Error::AdapterOffline)?;
        require(test.status().as_u16() == 401)?;
        drop(test);
        let bytes = key()?;
        let secret = std::str::from_utf8(&bytes).map_err(|_| Error::AdapterAuth)?;
        if secret.is_empty()
            || secret.len() > 1024
            || !secret
                .bytes()
                .all(|b| b.is_ascii_graphic() && !matches!(b, b';' | b',' | b'"' | b'\\'))
        {
            return Err(Error::AdapterAuth);
        }
        // The pinned build supports an HTML-form exchange. Keep the web key out of URLs.
        let signed = client
            .post(format!("{origin}/_magpie/sign-in"))
            .header(ORIGIN, &origin)
            .form(&[("key", secret), ("back", "/")])
            .send()
            .map_err(|_| Error::AdapterOffline)?;
        if signed.status().as_u16() != 303 {
            return Err(Error::AdapterAuth);
        }
        require(signed.headers().get(LOCATION).is_some_and(|v| v == "/"))?;
        let token = signed
            .headers()
            .get(SET_COOKIE)
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.split(';').next())
            .ok_or(Error::AdapterAuth)?;
        let (name, value) = token.split_once('=').ok_or(Error::AdapterAuth)?;
        if name != format!("magpie_web_{port}") || value != secret {
            return Err(Error::AdapterAuth);
        }
        let mut cookie = HeaderValue::from_str(token).map_err(|_| Error::AdapterAuth)?;
        cookie.set_sensitive(true);
        let mut adapter = Self {
            client,
            origin,
            cookie,
            status: Status {
                model: "未连接",
                running: false,
                reader: "未连接",
            },
            rules: Rules::new(config)?,
            disabled: disabled.to_vec(),
        };
        adapter.status = adapter.query()?;
        Ok(adapter)
    }
    fn send(&self, req: RequestBuilder) -> Result<Response> {
        req.header(ORIGIN, &self.origin)
            .header(COOKIE, self.cookie.clone())
            .send()
            .map_err(|_| Error::AdapterOffline)
    }
    fn query(&self) -> Result<Status> {
        let model: Model = decode(self.send(self.client.get(format!("{}{MODEL}", self.origin)))?)?;
        let ocr: ImageReader =
            decode(self.send(self.client.get(format!("{}{OCR}", self.origin)))?)?;
        if !model.on || !model.installed {
            return Err(Error::AdapterOff);
        }
        let name = match model.model.as_str() {
            "astrlink-guard" => "AstrLink Guard",
            "privacy-filter" => "Privacy Filter",
            _ => return Err(Error::AdapterResponse),
        };
        let reader = match (ocr.reader.as_str(), ocr.on) {
            ("", _) => "不可用",
            ("PP-OCRv6", true) => "PP-OCRv6",
            ("Vision" | "Apple Vision", _) => "Vision",
            _ => "其他本地 OCR",
        };
        Ok(Status {
            model: name,
            reader,
            running: model.running,
        })
    }
    fn preview(&self, text: &str) -> Result<Preview> {
        #[derive(serde::Serialize)]
        struct Payload<'a> {
            text: &'a str,
        }
        require(text.len() <= LIMIT)?;
        let body = serde_json::to_vec(&Payload { text }).map_err(|_| Error::AdapterResponse)?;
        require(body.len() <= 256 * 1024)?;
        decode(
            self.send(
                self.client
                    .post(format!("{}{PREVIEW}", self.origin))
                    .header(CONTENT_TYPE, "application/json")
                    .body(body),
            )?,
        )
    }
}

impl RedactionEngine for Adapter {
    fn detect_with(&mut self, text: &str, observe: &mut Observer<'_>) -> Result<Detection> {
        if text.len() > MAX_BYTES {
            return Err(Error::TextLimit);
        }
        if !observe(Progress::Rules) {
            return Err(Error::Cancelled);
        }
        let mut candidates = self.rules.detect(text)?;
        let pieces = segment(text);
        for (completed, range) in pieces.iter().enumerate() {
            if !observe(Progress::Windows {
                completed,
                total: pieces.len(),
            }) {
                return Err(Error::Cancelled);
            }
            let source = &text[range.clone()];
            let answer = self.preview(source)?;
            let spans = align(source, &answer, range.start)?;
            if candidates.len() + spans.len() > MAX_CANDIDATES {
                return Err(Error::CandidateLimit);
            }
            candidates.extend(spans);
        }
        if !observe(Progress::Windows {
            completed: pieces.len(),
            total: pieces.len(),
        }) {
            return Err(Error::Cancelled);
        }
        candidates.retain(|s| !self.disabled.contains(&s.kind));
        let regions = fuse(text, &candidates)?;
        if !observe(Progress::Complete) {
            return Err(Error::Cancelled);
        }
        Ok(Detection {
            mode: DetectionMode::Magpie,
            candidates,
            regions,
            model: None,
            below_threshold: vec![],
        })
    }
}
