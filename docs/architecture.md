# mobiledive architecture (draft v0.2)

mobiledive is an open-source agent that **operates phones — Android and iOS**. You
tell it what you want, by voice or text; it looks at the phone's screen and UI tree,
plans, and taps, swipes and types until the task is done, asking before anything risky.

It is derived from the design of [Freefall](https://github.com/walidboulanouar/freefall)
(MIT), the open-source desktop voice and screen agent, and reuses its protocol,
command grammar and safety gate.

Status: design only. Nothing here is built yet. Open questions are at the end.

---

## 1. The one hard constraint

**iOS does not let any app on the phone read or control other apps.** There is no
public API for it, and an app that tries will not ship. So an agent that operates an
iPhone must drive it **from outside the phone**, the way UI-testing tools do.

Apple's own documented way to do that is **XCUITest**. The open-source
[WebDriverAgent](https://github.com/appium/WebDriverAgent) (BSD-3, maintained by
Appium) runs as an XCUITest on a real iPhone and exposes an HTTP API for:
screenshot, accessibility tree, tap, swipe, type, press Home, launch an app by bundle id.

Android offers the same from outside via **ADB + UIAutomator2** (developer tools
the user enables), and additionally allows on-phone control via `AccessibilityService`.

That gives one design that treats both platforms the same:

> **The agent runs on a host (a computer), and drives one or more phones through a
> device driver.** Android can later also run the agent entirely on the phone.

| | Android | iOS |
|---|---|---|
| Driver from a host | ADB + UIAutomator2 server | WebDriverAgent (XCUITest) over USB or Wi-Fi |
| Screen | `screencap` / UIAutomator2 screenshot | WDA `/screenshot` |
| UI tree | UIAutomator2 hierarchy dump | WDA `/source` (XCUIElement tree) |
| Input | tap, swipe, text, keyevents, app start | tap, swipe, type, Home, app launch/activate |
| Phone setup | Developer options → USB / wireless debugging | Developer Mode on; WDA signed with the user's Apple developer account; trust the computer |
| Host needs | Any OS with `adb` | A Mac with Xcode to build and sign WDA (after that, other OSes can drive it) |
| On-phone only (no computer) | Possible later: `AccessibilityService` | **Not possible** |

---

## 2. What we reuse from Freefall

Freefall splits into a **brain** (Python; partial Rust port) and a **client** that
captures the screen and posts input, talking over one WebSocket with protocol v1.

| Freefall piece | Use in mobiledive |
|---|---|
| Protocol v1 (`protocol/freefall-protocol.v1.json`) | Keep, add `platform: android\|ios` and touch verbs |
| Command grammar (`clients/brain/lines`, Rust) | Keep, add `tap`, `long_press`, `swipe`, `back`, `home`, `launch` |
| Safety gate (`clients/brain/gate`, Rust) | Keep, add mobile risks (pay, send, install, permission dialogs) |
| Backend traits `Capture` / `Accessibility` / `Input` (`clients/core/src/backend.rs`) | Each phone driver implements these |
| Owner proof (HMAC over a shared token) | Keep for host ↔ companion-app links |
| Planner loop, providers, decider (Python `brain/`, `providers/`, `decide/`) | Port to Rust, or run the Freefall brain unchanged in Phase 0 |

We do **not** follow colonelpanic8/freefall's Android approach (hidden APIs via
Shizuku, an undocumented model endpoint reached by impersonating another client).
See [decision 0001](decisions/0001-public-apis-only.md).

---

## 3. System overview

```
┌──────────────────────────── host (Mac / Linux / Windows) ─────────────────────────┐
│                                                                                   │
│  mobiledive-core (Rust)                                                           │
│  ├─ planner loop ──► gate ──► dispatcher ─────────┬───────────────┐               │
│  ├─ providers (OpenAI, Anthropic, Gemini,         │               │               │
│  │   OpenRouter, local) — user's own key          ▼               ▼               │
│  ├─ decider (risk, step_done, target)      AndroidDriver      IosDriver           │
│  ├─ protocol v1 + lines grammar            (adb + UIA2)       (WDA HTTP)          │
│  └─ session / owner proof                         │               │               │
│                                                   │ USB / Wi-Fi   │ USB / Wi-Fi   │
│  Front ends: CLI · desktop UI · MCP server        │               │               │
└───────────────────────────────────────────────────┼───────────────┼───────────────┘
                                                    ▼               ▼
                                              ┌──────────┐    ┌──────────┐
                                              │ Android  │    │ iPhone   │
                                              │ + compa- │    │ + WDA    │
                                              │ nion app │    │ + compa- │
                                              └──────────┘    │ nion app │
                                                              └──────────┘
```

### 3.1 mobiledive-core (Rust)

Platform-neutral. Owns the agent loop, safety, providers, and the driver interface.
Built from Freefall's MIT Rust crates (credited in `NOTICE`) plus ports of the
Python planner, providers and decider. Exposed three ways:

- **CLI**: `mobiledive run --device <id> "book a table for two at 7"`.
- **MCP server** (`mobiledive mcp`, `core/crates/cli/src/mcp.rs`): newline-delimited JSON-RPC
  over stdio, written without an SDK. Tools: `phone_task` (runs the agent loop in auto mode),
  `phone_screen` and `phone_do` (the same command grammar the model uses). Gate confirmations
  go to the person through MCP elicitation; with no elicitation support they are declined.
  `phone_do` re-reads the screen and refuses an element number whose role, label or position
  changed since the caller's last `phone_screen`.
- **Library** via uniffi: embedded in the Android app for on-phone mode (Phase 3).

### 3.2 Device driver interface

```rust
trait Device {
    fn info(&self) -> DeviceInfo;                 // platform, model, screen size, scale
    fn screenshot(&self) -> Frame;                // JPEG, long edge ≤ 1280 px
    fn ui_tree(&self) -> Vec<Element>;            // → protocol `ax.elements`
    fn act(&self, cmd: &Command) -> ActResult;    // tap/long_press/swipe/type/key/launch
    fn foreground_app(&self) -> AppId;            // for allow/deny lists
}
```

- **AndroidDriver**: talks to `adb`. When installed, it uses mobiledive's own
  on-phone helper (`android/helper`): a long-running instrumentation built on the
  public `UiAutomation` API that serves screenshots, the accessibility tree and
  input on a localhost port reached through `adb forward` (about 0.2 s per screen
  read, against about 3 s for `screencap` + `uiautomator dump`). It falls back to
  `adb shell screencap` / `uiautomator dump` / `input` when the helper is absent
  or stops answering. The helper's tree walker is the seed of the Phase 3
  on-device driver.
- **IosDriver**: talks to WebDriverAgent over HTTP; uses USB port forwarding
  (e.g. `iproxy` / go-ios) or the phone's Wi-Fi address. Maps XCUIElement types to
  the element table, and converts points ↔ pixels with the device scale.
- **AndroidOnDeviceDriver** (Phase 3): the same trait backed by an
  `AccessibilityService` inside the companion app; no computer needed.
- **Fake/sandbox driver**: synthetic screens for tests (as Freefall `sandbox` does).

Elements are referenced as `#N`, as in Freefall: the model says `tap #4`, the driver
taps the element's centre. Raw coordinates are **pixels in the screenshot the model
was sent**: the agent resizes the screenshot itself to a size the model will not
resize again, so model coordinates map back exactly (models locate absolute pixels
more reliably than a normalized 0–1000 grid). Re-checking an element before acting
(`stale_target`) comes in Phase 1.

### 3.3 Companion apps (optional, both platforms)

Small apps on the phone, linked to the host over the local network (`wss` + owner proof):

- talk button and mic streaming, spoken replies (TTS);
- a **stop button** always available (Android: overlay + notification; iOS: Live Activity);
- confirmation prompts shown on the phone ("Send this message to Dana? Allow / Deny");
- Android only: draw pointer ink over other apps.

The agent works without them (CLI/MCP from the host); the apps make it feel native.

---

## 4. Agent loop (per turn)

1. Request arrives (voice from the companion app, text from CLI, or an MCP call).
2. Instant commands ("go home", "scroll down") run without a model.
3. Driver returns a fresh screenshot + UI tree; the planner gets those + history and
   streams command lines (`launch "Maps"`, `tap #3`, `type #5 "coffee"`, `swipe up`).
4. Each line → **gate** (allow / confirm / deny) → driver `act`.
5. Result is recorded; the loop waits for the UI to settle and a new frame.
6. The decider checks `step_done`; the loop ends with `finish` or asks the user.

---

## 5. Safety and privacy

- **Default is dry-run** for a new device: the agent shows what it would tap.
- **Always confirm**: send, post, pay, buy, delete, install/uninstall, grant a
  permission, change system settings, anything on a system dialog.
- **App denylist** on by default: banking, payment, password managers,
  authenticators — the agent will not act in them unless the user opts that app in.
- **Never** handles Face ID / Touch ID / passcode prompts or types passwords; it
  stops and hands the phone back. Secure text fields are blacked out in frames.
- **Stop**: host hotkey, companion-app button, and any user touch during a run pauses it.
- **Keys** in the OS keychain/keystore; scrubbed from logs (port of Freefall `redact`).
- **No telemetry, no backend of ours.** Frames and UI text go only to the model
  provider the user configured; a "what leaves your phone" page lists it.

---

## 6. Repository layout (proposed)

```
core/              Rust workspace
  protocol/        Freefall protocol v1 + mobile additions
  lines/           command grammar
  gate/            safety gate
  agent/           planner loop, decider
  providers/       model adapters
  drivers/android/ adb + UIAutomator2
  drivers/ios/     WebDriverAgent client
  cli/  mcp/       front ends
apps/android/      Kotlin companion app (later: on-device driver)
apps/ios/          SwiftUI companion app
docs/              architecture, decisions, privacy, device setup guides
```

---

## 7. Roadmap

| Phase | Outcome |
|---|---|
| **0 — Drive both phones** | Rust CLI with AndroidDriver and IosDriver; screenshot + UI tree + tap/swipe/type; one provider (OpenAI-compatible); gate with confirm in the terminal. Demo: same task ("open Settings and turn on dark mode") on an Android phone and an iPhone. |
| **1 — Agent quality** | Port planner loop, decider and more providers from Freefall; element re-check; settle detection; benchmark task set on both platforms. |
| **2 — Companion apps + voice** | Android and iOS apps: talk, stop, confirm on the phone. MCP server. |
| **3 — Android without a computer** | AccessibilityService driver inside the Android app running mobiledive-core on-device. |

---

## 8. Open questions

1. **iOS signing**: free Apple ID (WDA must be re-signed every 7 days) or require a
   paid developer account; document both.
2. **Cloud devices**: support device farms (real phones in the cloud) as another driver?
3. **Upstream**: depend on Freefall's crates and upstream our mobile additions, or vendor them.
4. **Name and positioning**: avoid OpenAI's or Freefall's names/branding in ways
   that suggest affiliation.
