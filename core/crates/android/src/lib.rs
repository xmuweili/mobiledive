//! Android driver: drives a phone or emulator through `adb`.
//!
//! - screen: `screencap -p`
//! - UI tree: `uiautomator dump`
//! - input: `input tap|swipe|text|keyevent`, apps via `monkey`
//!
//! Requires USB or wireless debugging enabled on the phone. Phase 0 uses only
//! stock tools on the device; a faster UIAutomator2 server comes later.

use std::path::PathBuf;
use std::process::Command;
use std::thread::sleep;
use std::time::Duration;

use anyhow::{anyhow, bail, Context, Result};
use md_device::{Action, Device, DeviceInfo, Element, Key, Platform, Rect, Snapshot};

pub struct AndroidDevice {
    adb: PathBuf,
    /// Screen size in the display's natural orientation (`wm size`).
    natural: (f64, f64),
    /// `width`/`height` follow the current orientation, updated on each snapshot.
    info: DeviceInfo,
}

/// Find the `adb` binary: `$ADB`, `$ANDROID_HOME`, the macOS SDK default, then `PATH`.
pub fn adb_path() -> PathBuf {
    if let Ok(p) = std::env::var("ADB") {
        return p.into();
    }
    let mut candidates = Vec::new();
    for var in ["ANDROID_HOME", "ANDROID_SDK_ROOT"] {
        if let Ok(home) = std::env::var(var) {
            candidates.push(PathBuf::from(home).join("platform-tools/adb"));
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        candidates.push(PathBuf::from(&home).join("Library/Android/sdk/platform-tools/adb"));
        candidates.push(PathBuf::from(home).join("Android/Sdk/platform-tools/adb"));
    }
    candidates
        .into_iter()
        .find(|p| p.exists())
        .unwrap_or_else(|| PathBuf::from("adb"))
}

/// Serials of devices in the `device` (authorized, online) state.
pub fn list_serials() -> Result<Vec<(String, String)>> {
    let out = Command::new(adb_path())
        .args(["devices", "-l"])
        .output()
        .context("running adb (is the Android SDK platform-tools installed?)")?;
    let text = String::from_utf8_lossy(&out.stdout);
    Ok(text
        .lines()
        .skip(1)
        .filter_map(|l| {
            let mut parts = l.split_whitespace();
            let serial = parts.next()?;
            let state = parts.next()?;
            Some((serial.to_string(), state.to_string()))
        })
        .collect())
}

impl AndroidDevice {
    /// Connect to `serial`, or to the only online device when `None`.
    pub fn connect(serial: Option<&str>) -> Result<Self> {
        let adb = adb_path();
        let serial = match serial {
            Some(s) => s.to_string(),
            None => {
                let online: Vec<_> = list_serials()?
                    .into_iter()
                    .filter(|(_, st)| st == "device")
                    .collect();
                match online.as_slice() {
                    [(s, _)] => s.clone(),
                    [] => bail!("no Android device online; check `adb devices` (unauthorized devices need the USB-debugging prompt accepted on the phone)"),
                    _ => bail!("several Android devices online; pick one with --device android:<serial>"),
                }
            }
        };
        let mut dev = AndroidDevice {
            adb,
            natural: (0.0, 0.0),
            info: DeviceInfo {
                platform: Platform::Android,
                id: serial.clone(),
                name: serial,
                width: 0.0,
                height: 0.0,
            },
        };
        let size = dev.shell("wm size")?;
        let (w, h) = parse_wm_size(&size).ok_or_else(|| anyhow!("cannot read screen size from `wm size`: {size}"))?;
        dev.natural = (w, h);
        dev.info.width = w;
        dev.info.height = h;
        let model = dev.shell("getprop ro.product.model").unwrap_or_default();
        if !model.trim().is_empty() {
            dev.info.name = format!("{} ({})", model.trim(), dev.info.id);
        }
        Ok(dev)
    }

    fn exec_out(&self, args: &[&str]) -> Result<Vec<u8>> {
        let out = Command::new(&self.adb)
            .arg("-s")
            .arg(&self.info.id)
            .arg("exec-out")
            .args(args)
            .output()
            .with_context(|| format!("adb exec-out {}", args.join(" ")))?;
        if !out.status.success() {
            bail!(
                "adb exec-out {} failed: {}",
                args.join(" "),
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(out.stdout)
    }

    fn shell(&self, cmd: &str) -> Result<String> {
        let out = Command::new(&self.adb)
            .arg("-s")
            .arg(&self.info.id)
            .arg("shell")
            .arg(cmd)
            .output()
            .with_context(|| format!("adb shell {cmd}"))?;
        let stdout = String::from_utf8_lossy(&out.stdout).to_string();
        if !out.status.success() {
            bail!("adb shell {cmd} failed: {}{}", stdout.trim(), String::from_utf8_lossy(&out.stderr).trim());
        }
        Ok(stdout)
    }

    /// Raw screencap (no PNG encoding on the phone, about twice as fast),
    /// falling back to PNG if the raw format is not RGBA.
    fn screenshot(&self) -> Result<md_device::DynamicImage> {
        let raw = self.exec_out(&["screencap"])?;
        if let Some(img) = decode_raw_screencap(&raw) {
            return Ok(img);
        }
        let png = self.exec_out(&["screencap", "-p"])?;
        md_device::image::load_from_memory(&png).context("decoding screencap PNG")
    }

    fn dump_ui(&self) -> Result<String> {
        let mut last = String::new();
        for attempt in 0..3 {
            let out = self.exec_out(&[
                "sh",
                "-c",
                "rm -f /sdcard/mobiledive-ui.xml; timeout 4 uiautomator dump /sdcard/mobiledive-ui.xml 2>&1 | grep -i error || [ -s /sdcard/mobiledive-ui.xml ] || echo 'ERROR: could not get idle state (timed out)'; cat /sdcard/mobiledive-ui.xml 2>/dev/null; rm -f /sdcard/mobiledive-ui.xml",
            ])?;
            let text = String::from_utf8_lossy(&out).to_string();
            if text.contains("<hierarchy") {
                return Ok(text);
            }
            last = text;
            if last.contains("idle state") {
                break;
            }
            sleep(Duration::from_millis(300 * (attempt + 1)));
        }
        bail!("uiautomator dump failed: {}", last.trim())
    }
}

impl Device for AndroidDevice {
    fn info(&self) -> &DeviceInfo {
        &self.info
    }

    fn snapshot(&mut self) -> Result<Snapshot> {
        // The phone may rotate at any time. The screenshot and the UI dump must
        // be taken in the same orientation, and taps use that orientation's
        // coordinates, so take the size from each screenshot and retry if the
        // phone turned between the two captures.
        for _ in 0..3 {
            // The screenshot and the UI dump run at the same time: the dump is
            // the slow half (it waits for the screen to settle).
            let (shot, dump) = std::thread::scope(|sc| {
                let dump = sc.spawn(|| self.dump_ui());
                let shot = self.screenshot();
                (shot, dump.join().unwrap_or_else(|_| Err(anyhow!("UI dump thread panicked"))))
            });
            let screenshot = shot?;
            // A screen that never settles (animations, live counters) makes
            // uiautomator refuse to dump it. Carry on with the screenshot alone:
            // the model can still act by pixel position.
            let xml = match dump {
                Ok(xml) => xml,
                Err(e) if e.to_string().contains("idle state") => {
                    eprintln!("note: the screen never settled, so it has no element list ({e})");
                    "<hierarchy></hierarchy>".to_string()
                }
                Err(e) => return Err(e),
            };
            let (w, h) = (screenshot.width() as f64, screenshot.height() as f64);
            let landscape_dump = dump_is_landscape(&xml, self.natural.0 > self.natural.1);
            if landscape_dump.is_some_and(|l| l != (w > h)) {
                sleep(Duration::from_millis(500));
                continue;
            }
            self.info.width = w;
            self.info.height = h;
            let (elements, mut app) = parse_hierarchy(&xml, w, h)?;
            if app.is_empty() {
                // The safety gate needs the foreground app even without a dump.
                app = self
                    .shell("dumpsys window | grep -E 'mCurrentFocus|mFocusedApp'")
                    .ok()
                    .and_then(|out| focused_package(&out))
                    .unwrap_or_default();
            }
            return Ok(Snapshot { screenshot, elements, app });
        }
        bail!("the phone kept rotating while reading the screen; hold it still or lock rotation")
    }

    fn perform(&mut self, action: &Action) -> Result<()> {
        match action {
            Action::Tap { x, y } => {
                self.shell(&format!("input tap {} {}", *x as i64, *y as i64))?;
            }
            Action::LongPress { x, y, ms } => {
                let (x, y) = (*x as i64, *y as i64);
                self.shell(&format!("input swipe {x} {y} {x} {y} {ms}"))?;
            }
            Action::Swipe { x1, y1, x2, y2, ms } => {
                self.shell(&format!(
                    "input swipe {} {} {} {} {ms}",
                    *x1 as i64, *y1 as i64, *x2 as i64, *y2 as i64
                ))?;
            }
            Action::Type { text } => {
                for (i, line) in text.split('\n').enumerate() {
                    if i > 0 {
                        self.shell("input keyevent 66")?;
                    }
                    if !line.is_empty() {
                        self.shell(&format!("input text {}", escape_input_text(line)?))?;
                    }
                }
            }
            Action::Key(key) => {
                let code = match key {
                    Key::Back => 4,
                    Key::Home => 3,
                    Key::Enter => 66,
                };
                self.shell(&format!("input keyevent {code}"))?;
            }
            Action::Launch { app } => {
                if !app.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_') {
                    bail!("not an Android package name: {app}");
                }
                let out = self.shell(&format!("monkey -p {app} -c android.intent.category.LAUNCHER 1"))?;
                if out.contains("No activities found") {
                    bail!("no launchable activity in package {app}");
                }
            }
        }
        Ok(())
    }

    fn apps(&mut self) -> Result<Vec<String>> {
        let out = self.shell(
            "cmd package query-activities --brief -a android.intent.action.MAIN -c android.intent.category.LAUNCHER",
        )?;
        let mut apps: Vec<String> = out
            .lines()
            .filter_map(|l| l.trim().split_once('/').map(|(p, _)| p.to_string()))
            .filter(|p| !p.is_empty() && !p.contains(' '))
            .collect();
        apps.sort();
        apps.dedup();
        Ok(apps)
    }
}

/// `input text` takes one shell word; spaces must be `%s`. Only ASCII is supported.
fn escape_input_text(text: &str) -> Result<String> {
    if !text.chars().all(|c| c.is_ascii_graphic() || c == ' ') {
        bail!("Android `input text` only supports printable ASCII; got {text:?}");
    }
    let spaced = text.replace(' ', "%s");
    Ok(format!("'{}'", spaced.replace('\'', r"'\''")))
}

fn parse_wm_size(out: &str) -> Option<(f64, f64)> {
    // Prefer "Override size" when present.
    let line = out
        .lines()
        .find(|l| l.contains("Override size"))
        .or_else(|| out.lines().find(|l| l.contains("Physical size")))?;
    let (w, h) = line.rsplit(' ').next()?.trim().split_once('x')?;
    Some((w.parse().ok()?, h.parse().ok()?))
}

/// Decode `screencap` raw output: little-endian width, height, format
/// (1 = RGBA_8888) and, on Android 9+, a colour space word, then pixels.
fn decode_raw_screencap(raw: &[u8]) -> Option<md_device::DynamicImage> {
    let word = |i: usize| raw.get(i * 4..i * 4 + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let (w, h, format) = (word(0)?, word(1)?, word(2)?);
    let pixels = (w as usize).checked_mul(h as usize)?.checked_mul(4)?;
    if format != 1 || w == 0 || h == 0 {
        return None;
    }
    let header = [16, 12].into_iter().find(|hdr| raw.len() == hdr + pixels)?;
    let img = md_device::image::RgbaImage::from_raw(w, h, raw[header..].to_vec())?;
    Some(md_device::DynamicImage::ImageRgba8(img))
}

/// The package of the focused window in `dumpsys window` output.
fn focused_package(out: &str) -> Option<String> {
    out.lines().find_map(|l| {
        let rest = l.split(" u0 ").nth(1).or_else(|| l.split(" u10 ").nth(1))?;
        let pkg = rest.split('/').next()?.trim();
        (!pkg.is_empty() && pkg.contains('.') && !pkg.contains(' ')).then(|| pkg.to_string())
    })
}

/// Whether the UI dump was taken in landscape, from its `rotation` attribute
/// (quarter turns from the display's natural orientation). `None` if absent.
fn dump_is_landscape(xml: &str, natural_landscape: bool) -> Option<bool> {
    let start = xml.find("<hierarchy")?;
    let tag = &xml[start..start + xml[start..].find('>')?];
    let r = tag.split("rotation=\"").nth(1)?.split('"').next()?;
    let quarter_turns: u32 = r.parse().ok()?;
    Some(natural_landscape != (quarter_turns % 2 == 1))
}

fn parse_bounds(b: &str) -> Option<Rect> {
    // "[x1,y1][x2,y2]"
    let nums: Vec<f64> = b
        .split(['[', ']', ','])
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse().ok())
        .collect();
    if nums.len() != 4 {
        return None;
    }
    Some(Rect { x: nums[0], y: nums[1], w: nums[2] - nums[0], h: nums[3] - nums[1] })
}

fn role_for(class: &str) -> String {
    let short = class.rsplit('.').next().unwrap_or(class);
    match short {
        "Button" | "ImageButton" | "MaterialButton" | "FloatingActionButton" => "Button",
        "EditText" | "AutoCompleteTextView" | "TextInputEditText" => "TextField",
        "Switch" | "SwitchCompat" | "SwitchMaterial" => "Switch",
        "CheckBox" | "MaterialCheckBox" => "CheckBox",
        "RadioButton" => "Radio",
        "TextView" => "Text",
        "ImageView" => "Image",
        "RecyclerView" | "ListView" | "ScrollView" | "HorizontalScrollView" | "NestedScrollView" => "List",
        "SeekBar" => "Slider",
        "" => "View",
        other => other,
    }
    .to_string()
}

/// Turn a uiautomator XML dump into the element list and foreground package.
///
/// Keeps elements a person could act on (clickable, editable, scrollable,
/// checkable) plus standalone text. Text inside a kept clickable element is
/// folded into that element's label instead of listed twice.
pub fn parse_hierarchy(xml: &str, width: f64, height: f64) -> Result<(Vec<Element>, String)> {
    let start = xml.find("<?xml").or_else(|| xml.find("<hierarchy")).unwrap_or(0);
    let end = xml.rfind("</hierarchy>").map(|i| i + "</hierarchy>".len()).unwrap_or(xml.len());
    let doc = roxmltree::Document::parse(&xml[start..end]).context("parsing uiautomator XML")?;
    let mut elements = Vec::new();
    let mut app = String::new();
    for node in doc.root_element().children().filter(|n| n.has_tag_name("node")) {
        if app.is_empty() {
            app = node.attribute("package").unwrap_or_default().to_string();
        }
        walk(node, false, width, height, &mut elements);
    }
    Ok((elements, app))
}

fn attr_true(n: roxmltree::Node, name: &str) -> bool {
    n.attribute(name) == Some("true")
}

fn descendant_text(n: roxmltree::Node) -> String {
    let mut parts: Vec<String> = Vec::new();
    for d in n.descendants().skip(1).filter(|d| d.has_tag_name("node")) {
        for a in ["text", "content-desc"] {
            if let Some(t) = d.attribute(a).map(str::trim).filter(|t| !t.is_empty()) {
                if !parts.iter().any(|p| p == t) {
                    parts.push(t.to_string());
                }
            }
        }
        if parts.len() >= 3 {
            break;
        }
    }
    parts.join(" · ")
}

fn walk(n: roxmltree::Node, inside_action: bool, width: f64, height: f64, out: &mut Vec<Element>) {
    let class = n.attribute("class").unwrap_or_default();
    let text = n.attribute("text").unwrap_or_default().trim().to_string();
    let desc = n.attribute("content-desc").unwrap_or_default().trim().to_string();
    let rect = n.attribute("bounds").and_then(parse_bounds).unwrap_or_default();
    let role = role_for(class);
    let editable = role == "TextField" || class.contains("EditText");
    let clickable = attr_true(n, "clickable") || attr_true(n, "long-clickable") || attr_true(n, "checkable");
    let scrollable = attr_true(n, "scrollable");
    let password = attr_true(n, "password");
    let actionable = clickable || editable || scrollable;
    let visible = rect.visible_in(width, height);

    let mut kept_action = false;
    if visible && (actionable || (!inside_action && (!text.is_empty() || !desc.is_empty()))) {
        let mut label = if !desc.is_empty() { desc.clone() } else if editable { String::new() } else { text.clone() };
        if label.is_empty() && clickable && !scrollable && !editable {
            label = descendant_text(n);
        }
        if editable && label.is_empty() {
            label = n.attribute("hint").unwrap_or_default().trim().to_string();
        }
        let value = if editable && !password && !text.is_empty() {
            Some(text.clone())
        } else if attr_true(n, "checkable") {
            Some(if attr_true(n, "checked") { "on" } else { "off" }.to_string())
        } else {
            None
        };
        let ident = n
            .attribute("resource-id")
            .filter(|s| !s.is_empty())
            .map(|s| s.rsplit('/').next().unwrap_or(s).to_string());
        // Skip anonymous full-screen scroll containers with nothing to say.
        if !(label.is_empty() && value.is_none() && ident.is_none() && !editable && !clickable) || scrollable {
            out.push(Element {
                role,
                label,
                value,
                ident,
                rect,
                enabled: n.attribute("enabled") != Some("false"),
                focused: attr_true(n, "focused"),
                password,
                editable,
                clickable,
                scrollable,
            });
            kept_action = clickable && !scrollable;
        }
    }
    for child in n.children().filter(|c| c.has_tag_name("node")) {
        walk(child, inside_action || kept_action, width, height, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DUMP: &str = r#"UI hierchary dumped to: /dev/tty<?xml version='1.0' encoding='UTF-8' standalone='yes' ?><hierarchy rotation="0">
<node index="0" text="" resource-id="" class="android.widget.FrameLayout" package="com.android.settings" content-desc="" checkable="false" checked="false" clickable="false" enabled="true" focusable="false" focused="false" scrollable="false" long-clickable="false" password="false" selected="false" bounds="[0,0][1080,2400]">
  <node index="0" text="" resource-id="com.android.settings:id/recycler_view" class="androidx.recyclerview.widget.RecyclerView" package="com.android.settings" content-desc="" checkable="false" checked="false" clickable="false" enabled="true" focusable="true" focused="false" scrollable="true" long-clickable="false" password="false" selected="false" bounds="[0,300][1080,2400]">
    <node index="0" text="" resource-id="" class="android.widget.LinearLayout" package="com.android.settings" content-desc="" checkable="false" checked="false" clickable="true" enabled="true" focusable="true" focused="false" scrollable="false" long-clickable="false" password="false" selected="false" bounds="[0,300][1080,500]">
      <node index="0" text="Network &amp; internet" resource-id="android:id/title" class="android.widget.TextView" package="com.android.settings" content-desc="" checkable="false" checked="false" clickable="false" enabled="true" focusable="false" focused="false" scrollable="false" long-clickable="false" password="false" selected="false" bounds="[200,320][900,400]"/>
      <node index="1" text="Wi-Fi, hotspot" resource-id="android:id/summary" class="android.widget.TextView" package="com.android.settings" content-desc="" checkable="false" checked="false" clickable="false" enabled="true" focusable="false" focused="false" scrollable="false" long-clickable="false" password="false" selected="false" bounds="[200,400][900,480]"/>
    </node>
    <node index="1" text="" resource-id="com.android.settings:id/switch_widget" class="android.widget.Switch" package="com.android.settings" content-desc="Dark theme" checkable="true" checked="false" clickable="true" enabled="true" focusable="true" focused="false" scrollable="false" long-clickable="false" password="false" selected="false" bounds="[900,520][1040,600]"/>
    <node index="2" text="hunter2" resource-id="" class="android.widget.EditText" package="com.android.settings" content-desc="" checkable="false" checked="false" clickable="true" enabled="true" focusable="true" focused="true" scrollable="false" long-clickable="false" password="true" selected="false" bounds="[0,700][1080,800]"/>
    <node index="3" text="Offscreen" resource-id="" class="android.widget.TextView" package="com.android.settings" content-desc="" checkable="false" checked="false" clickable="false" enabled="true" focusable="false" focused="false" scrollable="false" long-clickable="false" password="false" selected="false" bounds="[0,2500][1080,2600]"/>
  </node>
</node>
</hierarchy>"#;

    #[test]
    fn parses_settings_dump() {
        let (els, app) = parse_hierarchy(DUMP, 1080.0, 2400.0).unwrap();
        assert_eq!(app, "com.android.settings");
        let labels: Vec<_> = els.iter().map(|e| (e.role.as_str(), e.label.as_str())).collect();
        assert_eq!(
            labels,
            vec![
                ("List", ""),
                ("LinearLayout", "Network & internet · Wi-Fi, hotspot"),
                ("Switch", "Dark theme"),
                ("TextField", ""),
            ]
        );
        let sw = &els[2];
        assert_eq!(sw.value.as_deref(), Some("off"));
        assert_eq!(sw.ident.as_deref(), Some("switch_widget"));
        let pw = &els[3];
        assert!(pw.password && pw.focused);
        assert_eq!(pw.value, None, "password text must never be exposed");
    }

    #[test]
    fn decodes_raw_screencap() {
        let mut raw = Vec::new();
        for v in [2u32, 1, 1, 0] {
            raw.extend_from_slice(&v.to_le_bytes());
        }
        raw.extend_from_slice(&[255, 0, 0, 255, 0, 0, 255, 255]);
        let img = decode_raw_screencap(&raw).unwrap().to_rgba8();
        assert_eq!((img.width(), img.height()), (2, 1));
        assert_eq!(img.get_pixel(1, 0).0, [0, 0, 255, 255]);
        raw[8] = 5; // not RGBA_8888
        assert!(decode_raw_screencap(&raw).is_none());
    }

    #[test]
    fn reads_focused_package() {
        let out = "  mCurrentFocus=Window{766251a u0 com.android.settings/com.android.settings.SubSettings}\n  mFocusedApp=ActivityRecord{209031644 u0 com.android.settings/.SubSettings t919}";
        assert_eq!(focused_package(out).as_deref(), Some("com.android.settings"));
        assert_eq!(focused_package("  mCurrentFocus=null"), None);
    }

    #[test]
    fn detects_dump_orientation() {
        let portrait = r#"<?xml version='1.0'?><hierarchy rotation="0"><node/></hierarchy>"#;
        let turned = r#"<?xml version='1.0'?><hierarchy rotation="1"><node/></hierarchy>"#;
        assert_eq!(dump_is_landscape(portrait, false), Some(false));
        assert_eq!(dump_is_landscape(turned, false), Some(true));
        assert_eq!(dump_is_landscape(turned, true), Some(false));
        assert_eq!(dump_is_landscape("<hierarchy><node/></hierarchy>", false), None);
    }

    #[test]
    fn wm_size_prefers_override() {
        assert_eq!(parse_wm_size("Physical size: 1080x2400\n"), Some((1080.0, 2400.0)));
        assert_eq!(
            parse_wm_size("Physical size: 1440x3120\nOverride size: 1080x2340\n"),
            Some((1080.0, 2340.0))
        );
    }

    #[test]
    fn input_text_escaping() {
        assert_eq!(escape_input_text("hello world").unwrap(), "'hello%sworld'");
        assert_eq!(escape_input_text("it's").unwrap(), r"'it'\''s'");
        assert!(escape_input_text("café").is_err());
    }
}
