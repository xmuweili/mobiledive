//! Client for the on-phone helper (`android/helper`): a test instrumentation
//! that stays running and serves the screen, the accessibility tree and input
//! over a localhost port reached through `adb forward`. Reading the screen
//! this way takes about 0.2 s instead of about 3 s with `screencap` plus
//! `uiautomator dump`, and taps skip starting `input` for every action.

use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};

pub const PACKAGE: &str = "dev.mobiledive.helper";
pub const INSTRUMENTATION: &str = "dev.mobiledive.helper/.Server";
/// Port the helper listens on, on the phone.
pub const DEVICE_PORT: u16 = 7911;
/// The protocol version this driver speaks.
pub const VERSION: u64 = 1;

pub struct Helper {
    base: String,
    http: ureq::Agent,
}

/// What `/text` reported when it could not type.
pub enum TextResult {
    Typed,
    /// No focused editable field, or the field refused the text.
    NotAccepted(String),
    /// The helper will not type here (a password field). Never retry another way.
    Refused(String),
}

impl Helper {
    pub fn new(local_port: u16) -> Self {
        Helper {
            base: format!("http://127.0.0.1:{local_port}"),
            http: ureq::AgentBuilder::new()
                .timeout_connect(Duration::from_millis(800))
                .timeout(Duration::from_secs(15))
                .build(),
        }
    }

    /// True if a helper speaking our protocol answers.
    pub fn alive(&self) -> bool {
        let r = self
            .http
            .get(&format!("{}/status", self.base))
            .timeout(Duration::from_millis(1500))
            .call();
        match r.ok().and_then(|r| r.into_json::<Value>().ok()) {
            Some(v) => v["ok"] == true && v["version"].as_u64() == Some(VERSION),
            None => false,
        }
    }

    pub fn screenshot(&self) -> Result<Vec<u8>> {
        let resp = self.http.get(&format!("{}/screenshot", self.base)).call().map_err(err("screenshot"))?;
        let mut buf = Vec::with_capacity(256 * 1024);
        resp.into_reader().read_to_end(&mut buf).context("reading helper screenshot")?;
        Ok(buf)
    }

    /// uiautomator-style XML, after waiting up to `idle` for the UI to settle.
    pub fn hierarchy(&self, idle: Duration) -> Result<String> {
        self.http
            .get(&format!("{}/hierarchy?idle={}", self.base, idle.as_millis()))
            .call()
            .map_err(err("hierarchy"))?
            .into_string()
            .context("reading helper hierarchy")
    }

    pub fn tap(&self, x: f64, y: f64) -> Result<()> {
        self.post("/tap", json!({ "x": x, "y": y }))
    }

    pub fn long_press(&self, x: f64, y: f64, ms: u64) -> Result<()> {
        self.post("/longpress", json!({ "x": x, "y": y, "ms": ms }))
    }

    pub fn swipe(&self, x1: f64, y1: f64, x2: f64, y2: f64, ms: u64) -> Result<()> {
        self.post("/swipe", json!({ "x1": x1, "y1": y1, "x2": x2, "y2": y2, "ms": ms }))
    }

    pub fn key(&self, code: i32) -> Result<()> {
        self.post("/key", json!({ "code": code }))
    }

    pub fn text(&self, text: &str) -> Result<TextResult> {
        match self.http.post(&format!("{}/text", self.base)).send_json(json!({ "text": text })) {
            Ok(_) => Ok(TextResult::Typed),
            Err(ureq::Error::Status(409, r)) => {
                let v: Value = r.into_json().unwrap_or_default();
                Ok(TextResult::NotAccepted(v["error"].as_str().unwrap_or("not accepted").to_string()))
            }
            Err(ureq::Error::Status(403, r)) => {
                let v: Value = r.into_json().unwrap_or_default();
                Ok(TextResult::Refused(v["error"].as_str().unwrap_or("refused").to_string()))
            }
            Err(e) => Err(err("text")(e)),
        }
    }

    pub fn quit(&self) -> Result<()> {
        self.post("/quit", json!({}))
    }

    fn post(&self, path: &str, body: Value) -> Result<()> {
        self.http
            .post(&format!("{}{path}", self.base))
            .send_json(body)
            .map_err(err(path))?;
        Ok(())
    }
}

fn err(what: &str) -> impl Fn(ureq::Error) -> anyhow::Error + '_ {
    move |e| match e {
        ureq::Error::Status(code, r) => {
            let body = r.into_string().unwrap_or_default();
            let msg = serde_json::from_str::<Value>(&body)
                .ok()
                .and_then(|v| v["error"].as_str().map(str::to_string))
                .unwrap_or(body);
            anyhow!("helper {what} failed ({code}): {msg}")
        }
        other => anyhow!("helper {what} failed: {other}"),
    }
}

/// Parse the port printed by `adb forward tcp:0 ...`.
pub fn parse_forward_port(out: &str) -> Result<u16> {
    out.trim().parse().map_err(|_| anyhow!("unexpected `adb forward` output: {out:?}"))
}

/// Refuse anything but a plain APK path before passing it to adb.
pub fn check_apk(path: &std::path::Path) -> Result<()> {
    if path.extension().and_then(|e| e.to_str()) != Some("apk") || !path.is_file() {
        bail!("not an APK file: {}", path.display());
    }
    Ok(())
}
