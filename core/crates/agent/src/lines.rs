//! The command grammar the model writes, one command per line.
//!
//! ```text
//! tap #4                 tap element 4 from the element table
//! tap 312 655            tap a point, in screenshot pixels
//! long_press #4          (or X Y)
//! type "hello"           type into the focused field
//! type #7 "hello"        tap field 7, then type
//! scroll down [#N]       reveal content below (also up/left/right)
//! swipe X1 Y1 X2 Y2      raw swipe in screenshot pixels
//! back | home | enter
//! launch com.apple.Preferences
//! wait 2
//! ask "Which account?"   stop and ask the user
//! done "Dark mode is on" finish the task
//! # note                 a short note shown to the user; not a command
//! ```
//!
//! Derived from the line grammar of Freefall (MIT), adapted to touch screens.

use std::fmt;

#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    Element(usize),
    /// Screenshot pixels, as the model saw the image.
    Point(f64, f64),
}

impl fmt::Display for Target {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Target::Element(n) => write!(f, "#{n}"),
            Target::Point(x, y) => write!(f, "{} {}", *x as i64, *y as i64),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    Up,
    Down,
    Left,
    Right,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    Tap(Target),
    LongPress(Target),
    Type { target: Option<Target>, text: String },
    Scroll { dir: Dir, within: Option<usize> },
    Swipe { from: (f64, f64), to: (f64, f64) },
    Back,
    Home,
    Enter,
    Launch(String),
    Wait(f64),
    Ask(String),
    Done(String),
}

impl fmt::Display for Command {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Command::Tap(t) => write!(f, "tap {t}"),
            Command::LongPress(t) => write!(f, "long_press {t}"),
            Command::Type { target: Some(t), text } => write!(f, "type {t} {text:?}"),
            Command::Type { target: None, text } => write!(f, "type {text:?}"),
            Command::Scroll { dir, within } => {
                write!(f, "scroll {}", format!("{dir:?}").to_lowercase())?;
                if let Some(n) = within {
                    write!(f, " #{n}")?;
                }
                Ok(())
            }
            Command::Swipe { from, to } => {
                write!(f, "swipe {} {} {} {}", from.0 as i64, from.1 as i64, to.0 as i64, to.1 as i64)
            }
            Command::Back => f.write_str("back"),
            Command::Home => f.write_str("home"),
            Command::Enter => f.write_str("enter"),
            Command::Launch(a) => write!(f, "launch {a}"),
            Command::Wait(s) => write!(f, "wait {s}"),
            Command::Ask(q) => write!(f, "ask {q:?}"),
            Command::Done(s) => write!(f, "done {s:?}"),
        }
    }
}

/// One parsed line of model output.
#[derive(Debug, Clone, PartialEq)]
pub enum Line {
    Note(String),
    Command(Command),
}

/// Parse a whole reply. Blank lines and code fences are skipped; a line that is
/// neither a note nor a valid command is an error the model is told about.
pub fn parse_reply(reply: &str) -> Vec<Result<Line, String>> {
    reply
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with("```"))
        .map(|l| {
            if let Some(note) = l.strip_prefix('#').filter(|r| !r.starts_with(|c: char| c.is_ascii_digit())) {
                Ok(Line::Note(note.trim().to_string()))
            } else {
                parse_command(l).map(Line::Command).map_err(|e| format!("{l:?}: {e}"))
            }
        })
        .collect()
}

pub fn parse_command(line: &str) -> Result<Command, String> {
    let line = line.trim().trim_start_matches(['-', '*', '>']).trim();
    let (verb, rest) = match line.split_once(char::is_whitespace) {
        Some((v, r)) => (v, r.trim()),
        None => (line, ""),
    };
    let verb = verb.to_ascii_lowercase();
    let mut cur = Cursor { s: rest };
    let cmd = match verb.as_str() {
        "tap" | "click" => Command::Tap(cur.target()?),
        "long_press" | "longpress" | "hold" => Command::LongPress(cur.target()?),
        "type" => {
            let target = if cur.peek_is('#') { Some(cur.target()?) } else { None };
            Command::Type { target, text: cur.quoted()? }
        }
        "scroll" => {
            let dir = match cur.word()?.to_ascii_lowercase().as_str() {
                "up" => Dir::Up,
                "down" => Dir::Down,
                "left" => Dir::Left,
                "right" => Dir::Right,
                other => return Err(format!("unknown scroll direction {other:?}")),
            };
            let within = if cur.peek_is('#') {
                match cur.target()? {
                    Target::Element(n) => Some(n),
                    Target::Point(..) => None,
                }
            } else {
                None
            };
            Command::Scroll { dir, within }
        }
        "swipe" => {
            let a = cur.number()?;
            let b = cur.number()?;
            let c = cur.number()?;
            let d = cur.number()?;
            Command::Swipe { from: (a, b), to: (c, d) }
        }
        "back" => Command::Back,
        "home" => Command::Home,
        "enter" | "return" => Command::Enter,
        "launch" | "open" => {
            let app = if cur.peek_is('"') { cur.quoted()? } else { cur.word()?.to_string() };
            if app.is_empty() {
                return Err("launch needs an app id".into());
            }
            Command::Launch(app)
        }
        "wait" => Command::Wait(if cur.s.is_empty() { 1.0 } else { cur.number()?.clamp(0.0, 10.0) }),
        "ask" => Command::Ask(cur.rest_text()),
        "done" | "finish" => Command::Done(cur.rest_text()),
        other => return Err(format!("unknown command {other:?}")),
    };
    if !cur.s.trim().is_empty() && !matches!(cmd, Command::Ask(_) | Command::Done(_)) {
        return Err(format!("unexpected text after command: {:?}", cur.s.trim()));
    }
    Ok(cmd)
}

struct Cursor<'a> {
    s: &'a str,
}

impl<'a> Cursor<'a> {
    fn skip_ws(&mut self) {
        self.s = self.s.trim_start();
    }
    fn peek_is(&mut self, c: char) -> bool {
        self.skip_ws();
        self.s.starts_with(c)
    }
    fn word(&mut self) -> Result<&'a str, String> {
        self.skip_ws();
        if self.s.is_empty() {
            return Err("missing argument".into());
        }
        let end = self.s.find(char::is_whitespace).unwrap_or(self.s.len());
        let (w, rest) = self.s.split_at(end);
        self.s = rest;
        Ok(w)
    }
    fn number(&mut self) -> Result<f64, String> {
        let w = self.word()?;
        w.trim_end_matches(',').parse::<f64>().map_err(|_| format!("expected a number, got {w:?}"))
    }
    fn target(&mut self) -> Result<Target, String> {
        self.skip_ws();
        if let Some(rest) = self.s.strip_prefix('#') {
            self.s = rest;
            let w = self.word()?;
            let n = w.parse::<usize>().map_err(|_| format!("bad element number #{w}"))?;
            Ok(Target::Element(n))
        } else {
            let x = self.number()?;
            let y = self.number()?;
            Ok(Target::Point(x, y))
        }
    }
    fn quoted(&mut self) -> Result<String, String> {
        self.skip_ws();
        let mut chars = self.s.char_indices();
        match chars.next() {
            Some((_, '"')) => {}
            _ => return Err("expected a quoted string".into()),
        }
        let mut out = String::new();
        let mut escaped = false;
        for (i, c) in chars {
            if escaped {
                out.push(match c {
                    'n' => '\n',
                    't' => '\t',
                    other => other,
                });
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                self.s = &self.s[i + 1..];
                return Ok(out);
            } else {
                out.push(c);
            }
        }
        Err("unterminated string".into())
    }
    /// Quoted string if present, else the rest of the line.
    fn rest_text(&mut self) -> String {
        if self.peek_is('"') {
            if let Ok(s) = self.quoted() {
                return s;
            }
        }
        let t = self.s.trim().to_string();
        self.s = "";
        t
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_commands() {
        assert_eq!(parse_command("tap #4").unwrap(), Command::Tap(Target::Element(4)));
        assert_eq!(parse_command("tap 312 655").unwrap(), Command::Tap(Target::Point(312.0, 655.0)));
        assert_eq!(
            parse_command(r#"type #7 "say \"hi\"\n""#).unwrap(),
            Command::Type { target: Some(Target::Element(7)), text: "say \"hi\"\n".into() }
        );
        assert_eq!(parse_command(r#"type "coffee""#).unwrap(), Command::Type { target: None, text: "coffee".into() });
        assert_eq!(parse_command("scroll down #2").unwrap(), Command::Scroll { dir: Dir::Down, within: Some(2) });
        assert_eq!(parse_command("launch com.apple.Preferences").unwrap(), Command::Launch("com.apple.Preferences".into()));
        assert_eq!(parse_command(r#"done "Dark mode is on""#).unwrap(), Command::Done("Dark mode is on".into()));
        assert_eq!(parse_command("done all set").unwrap(), Command::Done("all set".into()));
        assert_eq!(parse_command("- home").unwrap(), Command::Home);
        assert_eq!(parse_command("wait 99").unwrap(), Command::Wait(10.0));
    }

    #[test]
    fn rejects_bad_lines() {
        assert!(parse_command("tap").is_err());
        assert!(parse_command("tap #x").is_err());
        assert!(parse_command("type hello").is_err());
        assert!(parse_command("tap #3 please").is_err());
        assert!(parse_command("fly away").is_err());
    }

    #[test]
    fn parses_reply_with_notes_and_fences() {
        let r = parse_reply("# Open settings\n```\nlaunch com.android.settings\n```\nbogus\n");
        assert_eq!(r.len(), 3);
        assert_eq!(r[0], Ok(Line::Note("Open settings".into())));
        assert_eq!(r[1], Ok(Line::Command(Command::Launch("com.android.settings".into()))));
        assert!(r[2].is_err());
    }

    #[test]
    fn display_round_trips() {
        for l in ["tap #4", "tap 10 20", "type #2 \"a b\"", "scroll up #3", "swipe 1 2 3 4", "launch x.y", "back"] {
            let c = parse_command(l).unwrap();
            assert_eq!(parse_command(&c.to_string()).unwrap(), c, "{l}");
        }
    }
}
