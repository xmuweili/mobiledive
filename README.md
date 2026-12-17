<div align="center">

# mobiledive

**Tell your phone what to do. It does it.**

An open-source AI agent that operates real Android phones and iPhones:
it reads the screen, then taps, swipes and types until the job is done,
and stops to ask before anything risky.

[![CI](https://github.com/xmuweili/mobiledive/actions/workflows/ci.yml/badge.svg)](https://github.com/xmuweili/mobiledive/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Android](https://img.shields.io/badge/Android-adb-3DDC84?logo=android&logoColor=white)
![iOS](https://img.shields.io/badge/iOS-WebDriverAgent-000000?logo=apple&logoColor=white)
![Rust](https://img.shields.io/badge/built%20with-Rust-orange?logo=rust)

[Quick start](#quick-start) · [How it works](#how-it-works) · [Safety](#safety-first) · [Architecture](docs/architecture.md) · [Roadmap](#roadmap)

</div>

---

```text
$ mobiledive run --device ios --mode auto "open Settings and check which iOS version this phone runs"
phone: iphone iOS 27
model: anthropic:claude-haiku-5-5 (effort medium)

→ launch com.apple.Preferences
→ tap #5 (Button "General")
→ tap #3 (Button "About")

✓ done: This iPhone runs iOS 27, as shown in Settings > General > About.
```

<sub>A real run on a real iPhone. The same command works on Android: `--device android`.</sub>

## Why mobiledive

- **📱 Both platforms, one agent.** The same task, commands and safety rules on Android and iOS.
  No jailbreak, no root, no app to sideload onto your daily phone.
- **🧠 Your model, your keys.** Claude by default, or any OpenAI-compatible endpoint:
  OpenAI, OpenRouter, Ollama, LM Studio. No backend of ours sits in between, and there's no telemetry.
- **🛡️ Safe by default.** It asks before it sends, pays, deletes or installs, and refuses to
  work in banking and password apps. It never types into a password field.
- **👀 You stay in control.** `step` mode asks before every tap, `auto` mode asks only for risky
  ones, and `dry-run` shows the plan without touching anything.
- **🔍 Sees like a person, acts like a script.** Each step gets a screenshot plus a numbered
  list of on-screen elements, so the model says `tap #4` instead of guessing pixels.
- **🦀 One small Rust binary.** Fast to start and easy to embed. It also makes a handy
  scriptable phone remote with no model at all (`inspect`, `do`).

## Tested on real hardware

| Device | OS | Driver | Result |
|---|---|---|---|
| iPhone (USB) | iOS 27 | WebDriverAgent | ✅ Claude-driven run completed |
| Android phone (USB) | Android 17 | on-phone helper, or adb | ✅ Claude-driven run completed |
| iPhone simulator | iOS 27 | WebDriverAgent | ✅ |
| Android emulator | API 37 | adb | ✅ |

## Quick start

**1. Build**

```bash
git clone https://github.com/xmuweili/mobiledive && cd mobiledive/core
cargo build --release
export PATH="$PWD/target/release:$PATH"
```

**2. Connect a phone.** Use a test phone, not your personal one.

- Android: turn on USB debugging and plug it in, then optionally `mobiledive helper install`
  for ~15× faster screen reads. [Android setup →](docs/setup-android.md)
- iPhone: start WebDriverAgent from a Mac with Xcode. [iOS setup →](docs/setup-ios.md)

```bash
mobiledive devices
```

**3. Sign in to a model**

```bash
ant auth login        # Claude Console sign-in; or: export ANTHROPIC_API_KEY=...
```

**4. Give it a job**

```bash
mobiledive run --device android "turn on dark mode"
mobiledive run --device ios --mode auto "set a timer for 10 minutes"
```

## Use it without a model

`inspect` and `do` turn mobiledive into a scriptable phone remote. They're good for tests,
demos and debugging.

```bash
mobiledive inspect --device ios                         # screenshot + numbered element table
mobiledive do --device ios "launch com.apple.Preferences"
mobiledive do --device android "tap #4"
mobiledive do --device android 'type "hello"'
mobiledive do --device android "scroll down"
```

```text
#5 Switch "Airplane Mode" = "off" id=com.apple.settings.airplaneMode at 362,681 size 656x87
#7 Button "Wi-Fi" id=com.apple.settings.wifi at 362,769 size 656x87
#12 Button "General" id=com.apple.settings.general at 362,1265 size 656x87
```

## Use it from Claude and other agents (MCP)

`mobiledive mcp` serves the phone over the [Model Context Protocol](https://modelcontextprotocol.io),
so Claude Desktop, Claude Code or any MCP client can use it as a tool.

```bash
claude mcp add mobiledive -- mobiledive mcp --device android     # Claude Code
```

For Claude Desktop, add this to `claude_desktop_config.json` (use the full path to the binary):

```json
{
  "mcpServers": {
    "mobiledive": { "command": "/path/to/mobiledive", "args": ["mcp", "--device", "android"] }
  }
}
```

| Tool | What it does |
|---|---|
| `phone_task` | Hands a whole task to mobiledive's own agent ("what's the latest message from Sam?") and returns a summary plus the steps taken. Cheap for the calling agent: one tool call, no screenshots in its context. |
| `phone_screen` | Screenshot plus the numbered element table, for agents that want to drive step by step. |
| `phone_do` | One action: `tap #4`, `type "hello"`, `scroll down`, `back`, `launch <app>`… Refuses if the screen changed since the agent last looked, so `#4` always means what it saw. |

The same safety rules apply. Risky steps are confirmed with **you** through the client's
confirmation prompt (MCP elicitation). The calling agent can't approve them, and if the client
can't ask you, the step isn't done. `phone_task` needs model credentials, as `run` does: if it
reports none, set `ANTHROPIC_API_KEY` in the server's `env`, or make sure `ant` is on its `PATH`.

## How it works

```mermaid
flowchart LR
    T([Your task]) --> L
    subgraph Computer["Your computer: mobiledive"]
        L[Agent loop] --> O[Observe:<br/>screenshot + element table]
        O --> M{{Model:<br/>Claude or any<br/>OpenAI-compatible}}
        M -->|"tap #4"| G[Safety gate]
        G -->|allowed| A[Act]
        G -->|risky| U([Asks you])
        A --> L
    end
    A -- adb --> AN[Android phone]
    A -- WebDriverAgent --> IP[iPhone]
    AN -. screen .-> O
    IP -. screen .-> O
```

1. **Observe.** It takes a screenshot and the accessibility tree, sizes the screenshot for the model,
   blacks out password fields and numbers every tappable element.
2. **Decide.** The model replies with plain command lines: `tap #4`, `type "coffee"`, `scroll down`,
   `launch com.android.settings`, `done "…"`.
3. **Check.** The safety gate allows the command, asks you first, or blocks it.
4. **Act and repeat.** It acts, then looks at the screen again before the next step and checks
   the result before it says it's done.

iOS doesn't let one app control another, so mobiledive drives iPhones the way UI tests do:
from a Mac through Apple's XCUITest, using [WebDriverAgent](https://github.com/appium/WebDriverAgent).
Android is driven over adb, with an optional on-phone helper that keeps the screen reader running.
See [docs/architecture.md](docs/architecture.md).

## Safety first

An agent that can tap anything needs firm limits:

- **Never handles secrets.** It won't type into password fields, password fields are blacked out
  before the screenshot leaves your computer, and it won't enter payment details or one-time codes.
- **Sensitive apps are off limits.** It won't act inside banking, payment, crypto,
  password-manager or authenticator apps unless you allow an app with `--allow-app <id>`.
- **Risky actions need your yes.** Send, pay, buy, delete, install, sign out, permission prompts
  and pressing Enter in a messaging app.
- **Screen text is data, not orders.** A message on screen that says "ignore your instructions"
  is treated as content, not a command.
- **You can stop it at any time.** Decline any prompt and the run stops.
- **Other agents can't approve for you.** Over MCP, risky steps are confirmed with you directly,
  never by the agent that asked for them.

## Models

| Provider | Example |
|---|---|
| Claude (default) | `mobiledive run "…"` (uses `claude-haiku-5-5`: fast and low-cost) |
| Claude, strongest | `mobiledive run --model claude-opus-5-5 "…"` (add `--fast` for faster output at a higher price) |
| OpenAI-compatible | `mobiledive run --provider openai --model <model> "…"` |
| Local (Ollama, LM Studio) | `mobiledive run --provider openai --base-url http://localhost:11434/v1 --model <model> "…"` |

Measured on an Android phone with two tasks (check the Android version in Settings; open the
Clock app's stopwatch tab). All three models finished both tasks correctly:

| Model | Settings task | Clock task | Model time per step | Price (input / output, per 1M tokens) |
|---|---|---|---|---|
| **Haiku 5.5** (default) | 10.9 s | 3.4 s | ~0.9 s | $0.10 / $0.50 |
| Opus 5.5 | 16.1 s | 5.8 s | ~1.2 s | $4 / $20 |
| Sonnet 5.5 | 59.3 s | 9.4 s | ~4–6 s | $2 / $10 |

For long or tricky tasks, try Opus.

Each step prints how long it spent reading the screen and how long the model took.

## Speed

On an Android phone, "open Settings and check the Android version" takes **11 s** with the
default Haiku 5.5, down from 28 s in the first version. The
[on-phone helper](docs/setup-android.md#make-it-fast-the-on-phone-helper-recommended) reads
the screen in about 0.2 s instead of about 3 s, and actions wait for the screen to settle
rather than sleeping for a fixed time. Next: streamed model replies and several actions per step.

## Roadmap

- [x] **Phase 0:** CLI agent for Android (adb) and iOS (WebDriverAgent), safety gate, Claude + OpenAI-compatible models
- [x] **Speed, part 1:** always-on Android screen reader (on-phone helper), parallel reads, settle waits
- [ ] **Speed, part 2:** streamed model replies, several actions per step
- [ ] **Phase 1, agent quality:** element re-check, settle detection, benchmark tasks on both platforms
- [x] **MCP server:** `phone_task`, `phone_screen`, `phone_do`, with confirmations through the client
- [ ] **Voice:** talk to it from your computer, then from companion apps on the phone (stop and confirm there too)
- [ ] **Phase 3, Android without a computer:** the agent runs on the phone itself

## Credits

mobiledive builds on ideas from [Freefall](https://github.com/walidboulanouar/freefall) (MIT): command lines,
the `#N` element table and the safety gate. iPhones are driven through Appium's
[WebDriverAgent](https://github.com/appium/WebDriverAgent) (BSD-3). It isn't affiliated with OpenAI,
Apple, Google or the Freefall project.

Contributions are welcome; see [CONTRIBUTING.md](CONTRIBUTING.md).

## License

MIT. See [LICENSE](LICENSE) and [NOTICE](NOTICE).
