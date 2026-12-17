//! `mobiledive`: an agent that operates Android and iOS phones.

use std::io::{self, BufRead, IsTerminal, Write};
use std::process::Command as Proc;
use std::time::Duration;

mod mcp;

use anyhow::{bail, Context, Result};
use clap::{Parser, Subcommand, ValueEnum};
use md_agent::gate::{Gate, Verdict};
use md_agent::observe::Observation;
use md_agent::provider::{Anthropic, Model, OpenAiCompatible, STANDARD_LIMITS};
use md_agent::{Agent, Config, Mode, Outcome, Ui};
use md_device::Device;

#[derive(Parser)]
#[command(name = "mobiledive", version, about = "An open-source agent that operates Android and iOS phones")]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// List phones mobiledive can reach.
    Devices,
    /// Manage the on-phone Android helper that makes screen reads ~10x faster.
    Helper {
        #[arg(value_enum)]
        action: HelperAction,
        /// Android serial (default: the only connected Android device).
        #[arg(short, long)]
        device: Option<String>,
        /// Helper APK to install (default: $MOBILEDIVE_HELPER_APK, then android/helper/build/mobiledive-helper.apk).
        #[arg(long)]
        apk: Option<std::path::PathBuf>,
    },
    /// Print the element table and save the screenshot the model would see.
    Inspect {
        #[arg(short, long, default_value = "auto")]
        device: String,
        /// Where to save the screenshot (JPEG).
        #[arg(short, long, default_value = "mobiledive-screen.jpg")]
        out: String,
    },
    /// Run one command line on the phone, without a model (e.g. "tap #3", "launch com.apple.Preferences").
    Do {
        #[arg(short, long, default_value = "auto")]
        device: String,
        line: String,
    },
    /// Give the agent a task.
    Run {
        #[arg(short, long, default_value = "auto")]
        device: String,
        #[command(flatten)]
        model: ModelArgs,
        /// step: ask before every action. auto: ask only for risky ones. dry-run: show the first step only.
        #[arg(long, value_enum, default_value_t = ModeArg::Step)]
        mode: ModeArg,
        #[arg(long, default_value_t = 30)]
        max_steps: usize,
        /// Allow acting in an app the safety gate treats as sensitive (repeatable).
        #[arg(long = "allow-app")]
        allow_apps: Vec<String>,
        /// What you want done.
        task: Vec<String>,
    },
    /// Serve the phone to other agents over MCP (stdio), for Claude Desktop, Claude Code and other MCP clients.
    Mcp {
        #[arg(short, long, default_value = "auto")]
        device: String,
        #[command(flatten)]
        model: ModelArgs,
        /// Default step limit for phone_task.
        #[arg(long, default_value_t = 20)]
        max_steps: usize,
        /// Allow acting in an app the safety gate treats as sensitive (repeatable).
        #[arg(long = "allow-app")]
        allow_apps: Vec<String>,
    },
}

#[derive(clap::Args, Clone)]
struct ModelArgs {
    /// Model provider.
    #[arg(long, value_enum, default_value_t = ProviderKind::Anthropic)]
    provider: ProviderKind,
    /// Model id (anthropic default: claude-haiku-5-5; e.g. claude-opus-5-5 for hard tasks; required for openai).
    #[arg(long, env = "MOBILEDIVE_MODEL")]
    model: Option<String>,
    /// API base URL (OpenAI-compatible servers, proxies).
    #[arg(long)]
    base_url: Option<String>,
    /// Claude effort: low, medium, high, xhigh, max.
    #[arg(long, default_value = "medium")]
    effort: String,
    /// Claude fast mode: faster output at a higher price (with --model claude-opus-5-5).
    #[arg(long)]
    fast: bool,
}

impl ModelArgs {
    fn build(&self) -> Result<Box<dyn Model>> {
        Ok(match self.provider {
            ProviderKind::Anthropic => {
                Box::new(Anthropic::from_env(self.model.as_deref(), &self.effort, self.base_url.as_deref())?.fast(self.fast)?)
            }
            ProviderKind::Openai => {
                let m = self.model.as_deref().context("--model is required with --provider openai")?;
                Box::new(OpenAiCompatible::from_env(m, self.base_url.as_deref())?)
            }
        })
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum ProviderKind {
    Anthropic,
    Openai,
}

#[derive(Clone, Copy, ValueEnum)]
enum ModeArg {
    Step,
    Auto,
    DryRun,
}

/// `android`, `android:<serial>`, `ios`, `ios:<WebDriverAgent URL>`, or `auto`.
#[derive(Clone, Copy, clap::ValueEnum)]
enum HelperAction {
    /// Install or update the helper on the phone, then start it.
    Install,
    Start,
    Stop,
    Status,
}

fn open_android(serial: Option<&str>) -> Result<md_android::AndroidDevice> {
    let dev = md_android::AndroidDevice::connect(serial)?;
    if !dev.helper_active() && !dev.helper_installed() {
        eprintln!("tip: `mobiledive helper install` makes reading this phone's screen about 10x faster");
    }
    Ok(dev)
}

/// The helper APK: --apk, $MOBILEDIVE_HELPER_APK, or the build output found
/// from the current directory or the binary's location upward.
fn helper_apk(arg: Option<std::path::PathBuf>) -> Result<std::path::PathBuf> {
    if let Some(p) = arg.or_else(|| std::env::var_os("MOBILEDIVE_HELPER_APK").map(Into::into)) {
        return Ok(p);
    }
    let rel = std::path::Path::new("android/helper/build/mobiledive-helper.apk");
    let mut starts = vec![std::env::current_dir()?];
    if let Ok(exe) = std::env::current_exe() {
        starts.push(exe);
    }
    for start in starts {
        for dir in start.ancestors() {
            let p = dir.join(rel);
            if p.is_file() {
                return Ok(p);
            }
        }
    }
    bail!("helper APK not found; build it with android/helper/build.sh or pass --apk")
}

fn helper_cmd(action: HelperAction, device: Option<String>, apk: Option<std::path::PathBuf>) -> Result<()> {
    std::env::set_var("MOBILEDIVE_HELPER", "off"); // manage it explicitly below
    let mut dev = md_android::AndroidDevice::connect(device.as_deref())?;
    let name = dev.info().name.clone();
    match action {
        HelperAction::Install => {
            let apk = helper_apk(apk)?;
            println!("installing {} on {name}", apk.display());
            dev.install_helper(&apk)?;
            dev.start_helper()?;
            println!("helper installed and running");
        }
        HelperAction::Start => {
            dev.start_helper()?;
            println!("helper running on {name}");
        }
        HelperAction::Stop => {
            dev.stop_helper();
            println!("helper stopped on {name}");
        }
        HelperAction::Status => {
            if !dev.helper_installed() {
                println!("helper not installed on {name}");
            } else if dev.helper_running() {
                println!("helper installed and running on {name}");
            } else {
                println!("helper installed on {name}, not running (it starts on the next run, or `mobiledive helper start`)");
            }
        }
    }
    Ok(())
}

fn open_device(spec: &str) -> Result<Box<dyn Device>> {
    let (kind, arg) = match spec.split_once(':') {
        Some((k, a)) if k == "android" || k == "ios" => (k, Some(a)),
        _ => (spec, None),
    };
    match kind {
        "android" => Ok(Box::new(open_android(arg)?)),
        "ios" => Ok(Box::new(md_ios::IosDevice::connect(arg)?)),
        "auto" => {
            let android: Vec<_> = md_android::list_serials()
                .unwrap_or_default()
                .into_iter()
                .filter(|(_, s)| s == "device")
                .collect();
            let ios = md_ios::IosDevice::connect(None).ok();
            match (android.len(), ios) {
                (1, None) => Ok(Box::new(open_android(None)?)),
                (0, Some(d)) => Ok(Box::new(d)),
                (0, None) => bail!("no phone found: connect an Android device (adb) or start WebDriverAgent; see `mobiledive devices`"),
                _ => bail!("several phones found; choose one with --device (see `mobiledive devices`)"),
            }
        }
        other => bail!("unknown device {other:?}; use android[:serial] or ios[:url]"),
    }
}

fn list_devices() -> Result<()> {
    println!("Android (adb):");
    match md_android::list_serials() {
        Ok(list) if list.is_empty() => println!("  none"),
        Ok(list) => {
            for (serial, state) in list {
                let note = match state.as_str() {
                    "device" => "ready".to_string(),
                    "unauthorized" => "unauthorized: accept the USB-debugging prompt on the phone".into(),
                    other => other.to_string(),
                };
                println!("  --device android:{serial}   {note}");
            }
        }
        Err(e) => println!("  adb not available: {e:#}"),
    }
    println!("\niOS (WebDriverAgent):");
    match md_ios::IosDevice::connect(None) {
        Ok(d) => println!("  --device ios                {}", d.info().name),
        Err(_) => println!("  nothing at {} (start WebDriverAgent; see docs/setup-ios.md)", md_ios::DEFAULT_WDA_URL),
    }
    if let Ok(out) = Proc::new("xcrun").args(["devicectl", "list", "devices"]).output() {
        let text = String::from_utf8_lossy(&out.stdout);
        let phones: Vec<String> = text.lines().filter_map(paired_phone).collect();
        if !phones.is_empty() {
            println!("  paired iPhones (need WebDriverAgent running to be driven):");
            for p in phones {
                println!("    {p}");
            }
        }
    }
    Ok(())
}

/// One row of `xcrun devicectl list devices` for a physical, reachable iPhone,
/// as "name  udid  (state)".
fn paired_phone(line: &str) -> Option<String> {
    if !line.trim_end().ends_with("physical") {
        return None;
    }
    let words: Vec<&str> = line.split_whitespace().collect();
    let i = words.iter().position(|w| *w == "(UDID)")?;
    let udid = words.get(i.checked_sub(1)?)?;
    let state = words.get(i + 1)?;
    if !matches!(*state, "available" | "connected") {
        return None;
    }
    let name = line[..line.find(udid)?].trim();
    Some(format!("{name}  {udid}  ({state})"))
}

struct TermUi {
    interactive: bool,
}

impl TermUi {
    fn read_line(&self) -> Option<String> {
        let mut s = String::new();
        io::stdin().lock().read_line(&mut s).ok()?;
        Some(s.trim().to_string())
    }
}

impl Ui for TermUi {
    fn status(&mut self, text: &str) {
        eprintln!("\x1b[2m… {text}\x1b[0m");
    }
    fn note(&mut self, text: &str) {
        println!("  {text}");
    }
    fn proposed(&mut self, cmd: &str, verdict: &Verdict) {
        match verdict {
            Verdict::Allow => println!("→ {cmd}"),
            Verdict::Confirm(why) => println!("→ {cmd}   \x1b[33m[needs OK: {why}]\x1b[0m"),
            Verdict::Deny(why) => println!("✗ {cmd}   \x1b[31m[blocked: {why}]\x1b[0m"),
        }
    }
    fn confirm(&mut self, prompt: &str) -> bool {
        if !self.interactive {
            println!("  (no terminal to confirm; declining) {prompt}");
            return false;
        }
        print!("  {prompt} [y/N] ");
        let _ = io::stdout().flush();
        matches!(self.read_line().as_deref(), Some("y" | "Y" | "yes"))
    }
    fn ask(&mut self, question: &str) -> Option<String> {
        if !self.interactive {
            return None;
        }
        print!("  ? {question}\n  > ");
        let _ = io::stdout().flush();
        self.read_line().filter(|a| !a.is_empty())
    }
}

fn main() -> Result<()> {
    let cli = Cli::parse();
    match cli.cmd {
        Cmd::Devices => list_devices(),
        Cmd::Helper { action, device, apk } => helper_cmd(action, device, apk),
        Cmd::Inspect { device, out } => {
            let mut dev = open_device(&device)?;
            let snap = dev.snapshot()?;
            let obs = Observation::new(snap, dev.info(), STANDARD_LIMITS)?;
            std::fs::write(&out, &obs.jpeg).with_context(|| format!("writing {out}"))?;
            println!("{} — app {}", dev.info().name, if obs.app.is_empty() { "?" } else { &obs.app });
            println!("screenshot {}x{} saved to {out}\n", obs.width, obs.height);
            print!("{}", obs.element_table());
            Ok(())
        }
        Cmd::Do { device, line } => {
            let mut dev = open_device(&device)?;
            let done = md_agent::run_line(dev.as_mut(), &line, &Gate::default(), STANDARD_LIMITS)?;
            println!("ok: {done}");
            Ok(())
        }
        Cmd::Mcp { device, model, max_steps, allow_apps } => mcp::serve(mcp::Options {
            max_steps,
            gate: Gate { allowed_apps: allow_apps, ..Gate::default() },
            open_device: Box::new(move || open_device(&device)),
            make_model: Box::new(move || model.build()),
        }),
        Cmd::Run { device, model, mode, max_steps, allow_apps, task } => {
            let task = task.join(" ");
            if task.trim().is_empty() {
                bail!("say what you want done, e.g. mobiledive run \"turn on dark mode\"");
            }
            let model = model.build()?;
            let mut dev = open_device(&device)?;
            println!("phone: {}\nmodel: {}\ntask:  {task}\n", dev.info().name, model.describe());
            let config = Config {
                mode: match mode {
                    ModeArg::Step => Mode::Step,
                    ModeArg::Auto => Mode::Auto,
                    ModeArg::DryRun => Mode::DryRun,
                },
                max_steps,
                gate: Gate { allowed_apps: allow_apps, ..Gate::default() },
                settle: Duration::from_millis(150),
            };
            let mut ui = TermUi { interactive: io::stdin().is_terminal() };
            let outcome = Agent::new(dev.as_mut(), model.as_ref(), config).run(&task, &mut ui)?;
            match outcome {
                Outcome::Done(s) => println!("\n✓ done: {s}"),
                Outcome::Stopped(s) => println!("\n■ stopped: {s}"),
                Outcome::DryRun => println!("\n(dry run: nothing was touched)"),
                Outcome::OutOfSteps => println!("\n■ stopped after {max_steps} steps without finishing"),
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::paired_phone;

    #[test]
    fn lists_reachable_physical_iphones() {
        let row = "iPhone                        00008000-0000000000000001 (UDID)              connected     iPhone (iPhone00,0)              physical ";
        assert_eq!(paired_phone(row).unwrap(), "iPhone  00008000-0000000000000001  (connected)");
        let off = "Old phone                     00008000-0000000000000002 (UDID)              unavailable   iPhone00,1                                ";
        assert!(paired_phone(off).is_none());
        let sim = "iPhone Simulator              00000000-0000-0000-0000-000000000003 (UDID)   connected     iPhone (iPhone00,2)              simulated";
        assert!(paired_phone(sim).is_none());
    }
}
