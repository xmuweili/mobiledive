//! iOS driver: drives an iPhone or simulator through WebDriverAgent.
//!
//! WebDriverAgent (BSD-3, maintained by Appium) runs as an XCUITest on the
//! device and serves HTTP on port 8100. On a simulator it is reachable at
//! `http://127.0.0.1:8100`; on a real iPhone use the phone's Wi-Fi address
//! printed by WebDriverAgent, or a USB port forward.
//!
//! Input space is iOS *points*; screenshots come back in pixels (points x scale).

use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use base64::Engine;
use md_device::{Action, Device, DeviceInfo, Element, Key, Platform, Rect, Snapshot};
use serde_json::{json, Value};

pub const DEFAULT_WDA_URL: &str = "http://127.0.0.1:8100";

pub struct IosDevice {
    base: String,
    agent: ureq::Agent,
    session: Option<String>,
    info: DeviceInfo,
}

impl IosDevice {
    pub fn connect(url: Option<&str>) -> Result<Self> {
        let base = url.unwrap_or(DEFAULT_WDA_URL).trim_end_matches('/').to_string();
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(5))
            .timeout(Duration::from_secs(90))
            .build();
        let mut dev = IosDevice {
            base: base.clone(),
            agent,
            session: None,
            info: DeviceInfo { platform: Platform::Ios, id: base, name: "iPhone".into(), width: 0.0, height: 0.0 },
        };
        let status = dev
            .get("/status")
            .with_context(|| format!("WebDriverAgent is not reachable at {}; is it running?", dev.base))?;
        let os = &status["os"];
        if let Some(v) = os["version"].as_str() {
            let model = status["device"].as_str().unwrap_or("iphone");
            dev.info.name = format!("{model} iOS {v} ({})", dev.base);
        }
        let size = dev.get("/window/size")?;
        dev.info.width = size["width"].as_f64().ok_or_else(|| anyhow!("bad /window/size: {size}"))?;
        dev.info.height = size["height"].as_f64().ok_or_else(|| anyhow!("bad /window/size: {size}"))?;
        Ok(dev)
    }

    fn url(&self, path: &str) -> String {
        format!("{}{}", self.base, path)
    }

    fn get(&self, path: &str) -> Result<Value> {
        unwrap_value(self.agent.get(&self.url(path)).call(), path)
    }

    fn post(&self, path: &str, body: Value) -> Result<Value> {
        unwrap_value(self.agent.post(&self.url(path)).send_json(body), path)
    }

    fn session_id(&mut self) -> Result<String> {
        if let Some(s) = &self.session {
            return Ok(s.clone());
        }
        let resp = self
            .agent
            .post(&self.url("/session"))
            .send_json(json!({ "capabilities": { "alwaysMatch": {} } }));
        let body: Value = match resp {
            Ok(r) => r.into_json()?,
            Err(e) => bail!("creating WebDriverAgent session: {}", describe(e)),
        };
        let sid = body["sessionId"]
            .as_str()
            .or_else(|| body["value"]["sessionId"].as_str())
            .ok_or_else(|| anyhow!("no sessionId in {body}"))?
            .to_string();
        self.session = Some(sid.clone());
        Ok(sid)
    }

    /// POST to a session-scoped route, recreating the session once if it expired.
    fn session_post(&mut self, path: &str, body: Value) -> Result<Value> {
        let sid = self.session_id()?;
        match self.post(&format!("/session/{sid}{path}"), body.clone()) {
            Ok(v) => Ok(v),
            Err(e) if e.to_string().contains("invalid session id") => {
                self.session = None;
                let sid = self.session_id()?;
                self.post(&format!("/session/{sid}{path}"), body)
            }
            Err(e) => Err(e),
        }
    }
}

fn describe(e: ureq::Error) -> String {
    match e {
        ureq::Error::Status(code, resp) => {
            let body = resp.into_string().unwrap_or_default();
            let msg = serde_json::from_str::<Value>(&body)
                .ok()
                .and_then(|v| {
                    let val = &v["value"];
                    let err = val["error"].as_str().unwrap_or_default();
                    let m = val["message"].as_str().unwrap_or_default();
                    (!err.is_empty() || !m.is_empty()).then(|| format!("{err}: {m}"))
                })
                .unwrap_or(body);
            format!("HTTP {code}: {}", msg.chars().take(400).collect::<String>())
        }
        other => other.to_string(),
    }
}

fn unwrap_value(resp: Result<ureq::Response, ureq::Error>, path: &str) -> Result<Value> {
    match resp {
        Ok(r) => {
            let v: Value = r.into_json().with_context(|| format!("reading {path}"))?;
            Ok(v.get("value").cloned().unwrap_or(Value::Null))
        }
        Err(e) => bail!("WebDriverAgent {path}: {}", describe(e)),
    }
}

impl Device for IosDevice {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }

    fn snapshot(&mut self) -> Result<Snapshot> {
        // Screenshot, accessibility tree and foreground app are independent
        // requests; fetch them at the same time.
        let (shot, tree, app) = std::thread::scope(|sc| {
            let tree = sc.spawn(|| self.get("/source?format=json"));
            let app = sc.spawn(|| self.get("/wda/activeAppInfo"));
            let shot = self.get("/screenshot");
            (shot, tree.join(), app.join())
        });
        let b64 = shot?;
        let png = base64::engine::general_purpose::STANDARD
            .decode(b64.as_str().ok_or_else(|| anyhow!("screenshot is not a string"))?)
            .context("decoding screenshot base64")?;
        let screenshot = md_device::image::load_from_memory(&png).context("decoding screenshot PNG")?;
        let tree = tree.map_err(|_| anyhow!("source request panicked"))??;
        let elements = parse_tree(&tree, self.info.width, self.info.height);
        let app = app
            .ok()
            .and_then(|r| r.ok())
            .and_then(|v| v["bundleId"].as_str().map(str::to_string))
            .unwrap_or_default();
        Ok(Snapshot { screenshot, elements, app })
    }

    fn perform(&mut self, action: &Action) -> Result<()> {
        match action {
            Action::Tap { x, y } => {
                self.session_post("/wda/tap", json!({ "x": x, "y": y }))?;
            }
            Action::LongPress { x, y, ms } => {
                self.session_post("/wda/touchAndHold", json!({ "x": x, "y": y, "duration": *ms as f64 / 1000.0 }))?;
            }
            Action::Swipe { x1, y1, x2, y2, ms } => {
                // Short press before the drag so it reads as a swipe, not a long press.
                let _ = ms;
                self.session_post(
                    "/wda/dragfromtoforduration",
                    json!({ "fromX": x1, "fromY": y1, "toX": x2, "toY": y2, "duration": 0.05 }),
                )?;
            }
            Action::Type { text } => {
                self.session_post("/wda/keys", json!({ "value": [text] }))?;
            }
            Action::Key(Key::Enter) => {
                self.session_post("/wda/keys", json!({ "value": ["\n"] }))?;
            }
            Action::Key(Key::Home) => {
                self.post("/wda/homescreen", json!({}))?;
            }
            Action::Key(Key::Back) => {
                // iOS has no system Back. Use the navigation bar's back button
                // when there is one, else the left-edge swipe.
                let found = self.session_post("/elements", json!({ "using": "accessibility id", "value": "BackButton" }))?;
                if let Some(id) = found.as_array().and_then(|a| a.first()).and_then(|e| e["ELEMENT"].as_str()) {
                    let id = id.to_string();
                    self.session_post(&format!("/element/{id}/click"), json!({}))?;
                    return Ok(());
                }
                let (w, h) = (self.info.width, self.info.height);
                self.session_post(
                    "/wda/dragfromtoforduration",
                    json!({ "fromX": 1.0, "fromY": h * 0.5, "toX": w * 0.7, "toY": h * 0.5, "duration": 0.05 }),
                )?;
            }
            Action::Launch { app } => {
                self.session_post("/wda/apps/activate", json!({ "bundleId": app }))?;
            }
        }
        Ok(())
    }
}

const ACTION_TYPES: &[&str] = &[
    "Button", "Cell", "Link", "Icon", "Switch", "Toggle", "TextField", "SecureTextField", "SearchField",
    "TextView", "Slider", "Tab", "MenuItem", "SegmentedControl", "PickerWheel", "Stepper", "PageIndicator",
];
const SCROLL_TYPES: &[&str] = &["ScrollView", "Table", "CollectionView", "WebView"];
const KEEP_KEYS: &[&str] = &["return", "search", "go", "done", "next", "send", "join"];

/// Flatten WebDriverAgent's JSON source tree into the element list.
pub fn parse_tree(tree: &Value, width: f64, height: f64) -> Vec<Element> {
    let mut out: Vec<Element> = Vec::new();
    walk(tree, false, width, height, &mut out);
    // XCUITest sometimes reports the same control twice (same role, label and frame).
    let mut unique: Vec<Element> = Vec::with_capacity(out.len());
    for e in out {
        if !unique.iter().any(|u| u.role == e.role && u.label == e.label && u.rect == e.rect) {
            unique.push(e);
        }
    }
    unique
}

fn has_actionable_descendant(n: &Value) -> bool {
    n["children"].as_array().is_some_and(|cs| {
        cs.iter().any(|c| {
            let ty = c["type"].as_str().unwrap_or_default();
            (ACTION_TYPES.contains(&ty) && ty != "Cell") || has_actionable_descendant(c)
        })
    })
}

fn s(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or_default().trim().to_string()
}

fn flag(v: &Value, k: &str, default: bool) -> bool {
    match &v[k] {
        Value::String(s) => s == "1" || s == "true",
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_i64() == Some(1),
        _ => default,
    }
}

fn walk(n: &Value, inside_action: bool, width: f64, height: f64, out: &mut Vec<Element>) {
    let ty = s(n, "type");
    let r = &n["rect"];
    let rect = Rect {
        x: r["x"].as_f64().unwrap_or(0.0),
        y: r["y"].as_f64().unwrap_or(0.0),
        w: r["width"].as_f64().unwrap_or(0.0),
        h: r["height"].as_f64().unwrap_or(0.0),
    };
    let label = s(n, "label");
    let name = s(n, "name");
    let visible = flag(n, "isVisible", true) && rect.visible_in(width, height);
    let is_key = ty == "Key";
    let editable = matches!(ty.as_str(), "TextField" | "SecureTextField" | "SearchField" | "TextView");
    let password = ty == "SecureTextField";
    let actionable = ACTION_TYPES.contains(&ty.as_str())
        || (is_key && KEEP_KEYS.contains(&label.to_lowercase().as_str()));
    let scrollable = SCROLL_TYPES.contains(&ty.as_str());
    let text_like = matches!(ty.as_str(), "StaticText" | "Image" | "Other" | "NavigationBar" | "Alert")
        && flag(n, "isAccessible", false)
        && !label.is_empty();

    // A bare container (e.g. a Cell) around a labelled button adds nothing: list the button.
    let wrapper = actionable
        && label.is_empty()
        && name.is_empty()
        && s(n, "value").is_empty()
        && has_actionable_descendant(n);

    let mut kept_action = false;
    if visible && !wrapper && !(is_key && !actionable) && (actionable || scrollable || (!inside_action && text_like)) {
        let mut lbl = if !label.is_empty() { label.clone() } else { name.clone() };
        let raw_value = s(n, "value");
        let value = if password || raw_value.is_empty() {
            None
        } else if matches!(ty.as_str(), "Switch" | "Toggle") {
            Some(if raw_value == "1" { "on".into() } else { "off".into() })
        } else if raw_value != lbl {
            Some(raw_value)
        } else {
            None
        };
        if editable && lbl.is_empty() {
            lbl = s(n, "placeholderValue");
        }
        let ident = n["rawIdentifier"].as_str().filter(|s| !s.is_empty()).map(str::to_string);
        out.push(Element {
            role: ty.clone(),
            label: lbl,
            value,
            ident,
            rect,
            enabled: flag(n, "isEnabled", true),
            focused: flag(n, "isFocused", false),
            password,
            editable,
            clickable: actionable,
            scrollable,
        });
        kept_action = actionable;
    }
    if let Some(children) = n["children"].as_array() {
        for c in children {
            walk(c, inside_action || kept_action, width, height, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_wda_tree() {
        let tree = json!({
            "type": "Application", "label": "Settings", "rect": {"x":0,"y":0,"width":402,"height":874},
            "isVisible": "1", "isEnabled": "1",
            "children": [
                {"type": "NavigationBar", "label": "Settings", "isAccessible": "0", "rect": {"x":0,"y":50,"width":402,"height":90},
                 "children": [{"type": "StaticText", "label": "Settings", "isAccessible": "1", "isVisible": "1", "rect": {"x":16,"y":90,"width":120,"height":40}}]},
                {"type": "Table", "rect": {"x":0,"y":140,"width":402,"height":734}, "isVisible": "1", "children": [
                    {"type": "Cell", "label": "Display & Brightness", "rawIdentifier": "DISPLAY", "isVisible": "1", "isEnabled": "1",
                     "rect": {"x":0,"y":200,"width":402,"height":52},
                     "children": [{"type": "StaticText", "label": "Display & Brightness", "isAccessible": "1", "rect": {"x":60,"y":210,"width":200,"height":30}}]},
                    {"type": "Switch", "label": "Airplane Mode", "value": "0", "isVisible": "1", "rect": {"x":330,"y":260,"width":51,"height":31}},
                    {"type": "SecureTextField", "label": "", "placeholderValue": "Password", "value": "••••", "isVisible": "1", "rect": {"x":0,"y":320,"width":402,"height":44}},
                    {"type": "Cell", "label": "Below", "isVisible": "0", "rect": {"x":0,"y":900,"width":402,"height":52}}
                ]},
                {"type": "Cell", "isVisible": "1", "rect": {"x":0,"y":400,"width":402,"height":52}, "children": [
                    {"type": "Button", "label": "General", "isVisible": "1", "rect": {"x":0,"y":400,"width":402,"height":52}}]},
                {"type": "Button", "label": "General", "isVisible": "1", "rect": {"x":0,"y":400,"width":402,"height":52}},
                {"type": "Key", "label": "q", "isVisible": "1", "rect": {"x":0,"y":700,"width":30,"height":40}},
                {"type": "Key", "label": "return", "isVisible": "1", "rect": {"x":300,"y":800,"width":90,"height":40}}
            ]
        });
        let els = parse_tree(&tree, 402.0, 874.0);
        let got: Vec<_> = els.iter().map(|e| (e.role.as_str(), e.label.as_str(), e.value.as_deref())).collect();
        assert_eq!(
            got,
            vec![
                ("StaticText", "Settings", None),
                ("Table", "", None),
                ("Cell", "Display & Brightness", None),
                ("Switch", "Airplane Mode", Some("off")),
                ("SecureTextField", "Password", None),
                ("Button", "General", None),
                ("Key", "return", None),
            ]
        );
        assert!(els[4].password && els[4].editable);
        assert_eq!(els[2].ident.as_deref(), Some("DISPLAY"));
    }
}
