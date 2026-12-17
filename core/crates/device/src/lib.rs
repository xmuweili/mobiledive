//! The interface every mobiledive phone driver implements.
//!
//! Drivers work in the device's own *input space*: pixels on Android, points on
//! iOS. Element rectangles and actions use that space. The screenshot may have a
//! different resolution (iOS screenshots are points x scale); the agent maps
//! between the two with [`DeviceInfo::width`] / [`DeviceInfo::height`].

use std::fmt;

pub use image;
pub use image::DynamicImage;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Platform {
    Android,
    Ios,
}

impl fmt::Display for Platform {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Platform::Android => "android",
            Platform::Ios => "ios",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub fn center(&self) -> (f64, f64) {
        (self.x + self.w / 2.0, self.y + self.h / 2.0)
    }
    pub fn area(&self) -> f64 {
        self.w.max(0.0) * self.h.max(0.0)
    }
    /// True when the rectangle has a visible area inside a `width` x `height` screen.
    pub fn visible_in(&self, width: f64, height: f64) -> bool {
        self.w > 1.0
            && self.h > 1.0
            && self.x < width
            && self.y < height
            && self.x + self.w > 0.0
            && self.y + self.h > 0.0
    }
}

#[derive(Debug, Clone)]
pub struct DeviceInfo {
    pub platform: Platform,
    /// adb serial or WebDriverAgent URL.
    pub id: String,
    pub name: String,
    /// Screen size in input space.
    pub width: f64,
    pub height: f64,
}

/// One on-screen UI element, as reported by the platform's accessibility tree.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Element {
    /// Short role, e.g. "Button", "TextField", "Switch", "Cell".
    pub role: String,
    pub label: String,
    pub value: Option<String>,
    /// Developer identifier (Android resource-id, iOS accessibility identifier).
    pub ident: Option<String>,
    pub rect: Rect,
    pub enabled: bool,
    pub focused: bool,
    /// Secure text entry. Its content is never sent to a model.
    pub password: bool,
    pub editable: bool,
    pub clickable: bool,
    pub scrollable: bool,
}

/// What the agent sees in one turn.
pub struct Snapshot {
    pub screenshot: DynamicImage,
    pub elements: Vec<Element>,
    /// Foreground app: Android package or iOS bundle id.
    pub app: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Back,
    Home,
    Enter,
}

/// A primitive action in input space.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    Tap { x: f64, y: f64 },
    LongPress { x: f64, y: f64, ms: u64 },
    Swipe { x1: f64, y1: f64, x2: f64, y2: f64, ms: u64 },
    /// Type into the focused field.
    Type { text: String },
    Key(Key),
    /// Launch or bring to front an app by package (Android) or bundle id (iOS).
    Launch { app: String },
}

pub trait Device {
    fn info(&self) -> &DeviceInfo;
    fn snapshot(&mut self) -> anyhow::Result<Snapshot>;
    fn perform(&mut self, action: &Action) -> anyhow::Result<()>;
    /// Launchable app ids, when the platform can list them cheaply.
    fn apps(&mut self) -> anyhow::Result<Vec<String>> {
        Ok(Vec::new())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rect_center_and_visibility() {
        let r = Rect { x: 10.0, y: 20.0, w: 100.0, h: 40.0 };
        assert_eq!(r.center(), (60.0, 40.0));
        assert!(r.visible_in(1080.0, 2400.0));
        assert!(!Rect { x: 2000.0, ..r }.visible_in(1080.0, 2400.0));
        assert!(!Rect { w: 0.0, ..r }.visible_in(1080.0, 2400.0));
    }
}
