//! Safety gate: every command is checked before it reaches the phone.
//!
//! Order, as in Freefall's gate (MIT): hard deny, then always-confirm, then allow.
//! Mobile rules:
//! - never type into password fields;
//! - never act inside sensitive apps (banking, payments, passwords,
//!   authenticators) unless the user allowed that app;
//! - confirm anything that sends, pays, deletes, installs or grants.

use md_device::Element;

use crate::lines::{Command, Target};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Allow,
    Confirm(String),
    Deny(String),
}

/// App id fragments treated as sensitive by default (matched case-insensitively).
pub const DEFAULT_SENSITIVE: &[&str] = &[
    "bank", "paypal", "venmo", "squareup.cash", "zelle", "wallet", "com.apple.passbook", "coinbase", "binance",
    "robinhood", "crypto", "1password", "bitwarden", "lastpass", "dashlane", "keepass", "com.apple.passwords",
    "authenticator", "authy", "okta", "duo",
];

/// Words on a target that make an action need confirmation.
const RISKY_WORDS: &[&str] = &[
    "send", "pay", "buy", "purchase", "order", "checkout", "delete", "remove", "erase", "reset", "uninstall",
    "install", "transfer", "post", "publish", "submit", "confirm", "allow", "subscribe", "sign out", "log out",
    "unpair", "forget", "block", "report", "call", "donate", "place order", "book", "reserve", "share",
];

const MESSAGING_HINTS: &[&str] = &["sms", "mms", "messag", "mail", "chat", "whatsapp", "telegram", "signal", "slack", "discord", "wechat"];

#[derive(Debug, Clone)]
pub struct Gate {
    pub sensitive: Vec<String>,
    pub allowed_apps: Vec<String>,
}

impl Default for Gate {
    fn default() -> Self {
        Gate { sensitive: DEFAULT_SENSITIVE.iter().map(|s| s.to_string()).collect(), allowed_apps: Vec::new() }
    }
}

/// What the gate needs to know about the current screen.
pub struct Context<'a> {
    pub app: &'a str,
    pub elements: &'a [Element],
    /// Element under a raw point target, if any (resolved by the caller).
    pub point_element: Option<&'a Element>,
}

impl Gate {
    pub fn is_sensitive(&self, app: &str) -> bool {
        let a = app.to_ascii_lowercase();
        if self.allowed_apps.iter().any(|x| x.eq_ignore_ascii_case(app)) {
            return false;
        }
        self.sensitive.iter().any(|s| contains_word(&a, s))
    }

    pub fn check(&self, cmd: &Command, ctx: &Context) -> Verdict {
        let element = |t: &Target| match t {
            Target::Element(n) => ctx.elements.get(n.wrapping_sub(1)),
            Target::Point(..) => ctx.point_element,
        };

        // Leaving or not touching the app is always fine.
        let touches_screen = !matches!(
            cmd,
            Command::Home | Command::Back | Command::Launch(_) | Command::Wait(_) | Command::Ask(_) | Command::Done(_)
        );

        // 1. Hard deny.
        if let Command::Launch(app) = cmd {
            if self.is_sensitive(app) {
                return Verdict::Deny(format!("{app} is a sensitive app; mobiledive will not open it unless you allow it with --allow-app {app}"));
            }
        }
        if touches_screen && self.is_sensitive(ctx.app) {
            return Verdict::Deny(format!(
                "{} is a sensitive app; mobiledive will not act in it unless you allow it with --allow-app {}",
                ctx.app, ctx.app
            ));
        }
        if let Command::Type { target, .. } = cmd {
            let field = match target {
                Some(t) => element(t),
                None => ctx.elements.iter().find(|e| e.focused && e.editable),
            };
            if field.is_some_and(|e| e.password) {
                return Verdict::Deny("mobiledive never types into password fields; enter it yourself".into());
            }
        }

        // 2. Always confirm.
        let target_el = match cmd {
            Command::Tap(t) | Command::LongPress(t) => element(t),
            Command::Type { target: Some(t), .. } => element(t),
            _ => None,
        };
        if let Some(e) = target_el {
            if let Some(word) = risky_word(e) {
                return Verdict::Confirm(format!("{cmd} on {} \"{}\" ({word})", e.role, e.label));
            }
        }
        let messaging = MESSAGING_HINTS.iter().any(|h| ctx.app.to_ascii_lowercase().contains(h));
        match cmd {
            Command::Type { text, .. } if text.contains('\n') => {
                return Verdict::Confirm(format!("typing a line break may send or submit: {text:?}"));
            }
            Command::Enter if messaging => {
                return Verdict::Confirm(format!("enter in {} may send a message", ctx.app));
            }
            _ => {}
        }
        Verdict::Allow
    }
}

fn contains_word(haystack: &str, needle: &str) -> bool {
    // Short fragments ("duo", "line") must match a whole dot/word segment.
    if needle.len() <= 4 {
        haystack.split(|c: char| !c.is_ascii_alphanumeric()).any(|w| w == needle)
    } else {
        haystack.contains(needle)
    }
}

fn risky_word(e: &Element) -> Option<&'static str> {
    let text = format!("{} {}", e.label, e.ident.as_deref().unwrap_or_default()).to_lowercase();
    let words: Vec<&str> = text.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    RISKY_WORDS.iter().copied().find(|risky| {
        let parts: Vec<&str> = risky.split(' ').collect();
        words.windows(parts.len()).any(|w| w == parts.as_slice())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn el(role: &str, label: &str) -> Element {
        Element { role: role.into(), label: label.into(), enabled: true, clickable: true, ..Default::default() }
    }

    #[test]
    fn denies_sensitive_apps() {
        let g = Gate::default();
        let els = [el("Button", "OK")];
        let ctx = Context { app: "com.chase.sig.android", elements: &els, point_element: None };
        assert!(matches!(g.check(&Command::Tap(Target::Element(1)), &ctx), Verdict::Allow));
        let ctx = Context { app: "com.chase.bank", elements: &els, point_element: None };
        assert!(matches!(g.check(&Command::Tap(Target::Element(1)), &ctx), Verdict::Deny(_)));
        assert_eq!(g.check(&Command::Home, &ctx), Verdict::Allow, "leaving is always allowed");
        assert!(matches!(g.check(&Command::Launch("com.paypal.android.p2pmobile".into()), &ctx), Verdict::Deny(_)));
        let g2 = Gate { allowed_apps: vec!["com.chase.bank".into()], ..Gate::default() };
        assert_eq!(g2.check(&Command::Tap(Target::Element(1)), &ctx), Verdict::Allow);
    }

    #[test]
    fn short_fragments_match_whole_segments() {
        let g = Gate::default();
        assert!(g.is_sensitive("com.duosecurity.duo"));
        assert!(!g.is_sensitive("com.duolingo"));
        assert!(!g.is_sensitive("com.android.settings"));
    }

    #[test]
    fn denies_password_typing() {
        let g = Gate::default();
        let mut pw = el("SecureTextField", "Password");
        pw.password = true;
        pw.editable = true;
        pw.focused = true;
        let els = [pw];
        let ctx = Context { app: "com.example", elements: &els, point_element: None };
        let typed = Command::Type { target: None, text: "x".into() };
        assert!(matches!(g.check(&typed, &ctx), Verdict::Deny(_)));
    }

    #[test]
    fn confirms_risky_targets() {
        let g = Gate::default();
        let els = [el("Button", "Send"), el("Button", "Sender info"), el("Cell", "Sign out")];
        let ctx = Context { app: "com.example", elements: &els, point_element: None };
        assert!(matches!(g.check(&Command::Tap(Target::Element(1)), &ctx), Verdict::Confirm(_)));
        assert_eq!(g.check(&Command::Tap(Target::Element(2)), &ctx), Verdict::Allow);
        assert!(matches!(g.check(&Command::Tap(Target::Element(3)), &ctx), Verdict::Confirm(_)));
        let ctx = Context { app: "com.apple.MobileSMS", elements: &els, point_element: None };
        assert!(matches!(g.check(&Command::Enter, &ctx), Verdict::Confirm(_)));
    }
}
