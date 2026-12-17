# mobiledive architecture (draft v0.1)

mobiledive is an open-source voice and screen agent for phones: you talk, it looks
at the screen and helps — by pointing, explaining, or (where the OS allows) tapping
and typing for you. It is derived from the design of
[Freefall](https://github.com/walidboulanouar/freefall) (MIT), the open-source
desktop agent, and aims to stay wire-compatible with its protocol.

Status: design only. Nothing here is built yet. Open questions are at the end.

---

## 1. What we learned from Freefall

Freefall (v0.3.0) splits into two halves that talk over one WebSocket:

| Half | Freefall today | Role |
|---|---|---|
| **Brain** | Python, `src/freefall/` (~30k lines); partial Rust port in `clients/brain/{gate,lines}` | Speech-to-text, planner model loop, fast "decider" model, command grammar, safety gate, provider adapters (OpenAI, Anthropic, Gemini, OpenRouter, local) |
| **Client** | Swift (macOS), Rust (Windows, Linux) on a shared Rust `clients/core` | Screen capture, accessibility tree, input injection, mic, overlay, confirmations |

Key properties worth keeping:

- **Protocol v1** (`protocol/freefall-protocol.v1.json`): JSON envelopes
  `{type, id, session, ts, data}` plus binary frames (JPEG screen, PCM16 24 kHz audio).
  Commands are text lines: `click 640 360`, `press #2`, `type #7 "hi"`, where `#N`
  refers to the numbered accessibility element table.
- **Gate before every action**: hard-deny → always-confirm (send/delete/pay) →
  model risk score → risky-label floor. Malformed answers ask instead of acting.
- **Modes**: `dry-run` (default), `guide`, `background`, `drive`.
- **Privacy**: password fields blacked out before encoding; keys never on disk;
  no telemetry; disclosure before the first frame.
- **Owner proof**: brain and client share a 32-byte token and prove it with
  HMAC-SHA256, so a stray local process can't hijack the session.

What does **not** carry to phones: Esc-twice kill switch, keyboard chords,
CGEvent/SendInput, spawning the brain as a subprocess (impossible on iOS), and
`platform` ∈ `macos|windows|linux`.

We also studied [colonelpanic8/freefall](https://github.com/colonelpanic8/freefall),
which has a working Android app. We learn from its mechanics (WebRTC media, overlay,
virtual display) but **do not follow its approach**: it relies on Shizuku/ADB and
hidden Android APIs, and it talks to an undocumented OpenAI endpoint while presenting
itself as the official macOS client. mobiledive only uses documented, public APIs and
the user's own API keys or local models.

---

## 2. Platform reality

| Capability | Android | iOS |
|---|---|---|
| See the screen | MediaProjection, or `AccessibilityService.takeScreenshot()` (API 30+) | Only a user-started ReplayKit broadcast extension (≈50 MB memory cap) |
| Read other apps' UI tree | `AccessibilityService` → `AccessibilityNodeInfo` (maps well to `ax.elements`) | Not possible |
| Act in other apps | `AccessibilityService`: `performAction`, `dispatchGesture` | Not possible |
| Overlay over other apps | `TYPE_ACCESSIBILITY_OVERLAY` (no extra permission when we are an AccessibilityService) | Not possible; Live Activity / Dynamic Island for status only |
| Mic + on-device STT | `SpeechRecognizer`, or Whisper/Parakeet via ONNX | `SFSpeechRecognizer` (on-device), or Whisper via Core ML |
| Kill switch | Notification "Stop", overlay stop button, volume-down ×2 (key filtering) | Stop button in app, Live Activity, end broadcast |

So the product is two different shapes:

- **Android — full agent**: guide, background (act through accessibility actions) and
  drive (gestures) modes.
- **iOS — guide agent**: share your screen, ask by voice, get spoken answers and
  pointers drawn on the next frame in-app; act only inside surfaces we own (an
  in-app browser, App Intents / Shortcuts, URL schemes).

---

## 3. System overview

```
┌──────────────────────────── phone ─────────────────────────────┐
│  Android app (Kotlin/Compose)        iOS app (SwiftUI)         │
│  ├─ AgentAccessibilityService        ├─ Broadcast extension    │
│  ├─ Overlay (ink + HUD + stop)       ├─ Live Activity          │
│  ├─ Mic / VAD                        ├─ Mic / VAD              │
│  └─ Platform adapters ──┐            └─ Platform adapters ─┐   │
│                         ▼                                  ▼   │
│              ┌──────── mobiledive-core (Rust, uniffi) ───────┐ │
│              │ protocol v1 types · owner proof · session     │ │
│              │ command grammar (lines) · safety gate         │ │
│              │ planner loop · provider adapters (HTTPS)      │ │
│              └───────────────┬───────────────────────────────┘ │
└──────────────────────────────┼─────────────────────────────────┘
                               │ HTTPS, user's own key
           ┌───────────────────┴──────────────────┐
           ▼                                      ▼
   Model APIs (OpenAI, Anthropic,        Optional: Freefall brain on the
   Gemini, OpenRouter, local LAN)        user's own computer (wss + owner proof)
```

### 3.1 mobiledive-core (Rust, shared)

One Rust library compiled for Android (`.so` via JNI) and iOS (`.xcframework`), with
bindings generated by [uniffi](https://github.com/mozilla/uniffi-rs). Starts from
Freefall's pure-Rust crates (MIT, credited in `NOTICE`):

| Module | Source | Work needed |
|---|---|---|
| `protocol` | Freefall `clients/protocol` | Add `platform: android\|ios`, touch verbs, mobile capabilities |
| `lines` (command grammar) | Freefall `clients/brain/lines` | Add `tap`, `long_press`, `swipe`, `back`, `home`, `recents`, `notifications` |
| `gate` (safety) | Freefall `clients/brain/gate` | Mobile risky actions (pay, send, install, permission grant dialogs) |
| `session`, `owner` | Freefall `clients/core` | Replace loopback-only transport with in-process + optional `wss` |
| `planner` | Port of Freefall `brain/loop.py` | Streaming line parse → gate → dispatch; wait for fresh frame between turns |
| `providers` | Port of Freefall `providers/` | OpenAI, Anthropic, Gemini, OpenRouter, OpenAI-compatible local |
| `decider` | Port of Freefall `decide/` | `risk`, `step_done`, `target`, `addressed_to_agent` |

The platform side implements three traits taken from Freefall
`clients/core/src/backend.rs`: `Capture`, `Accessibility`, `Input`. iOS implements
only `Capture` (and `Input` for in-app surfaces).

### 3.2 Android app

- **`AgentAccessibilityService`**: element tree (`AccessibilityNodeInfo` →
  `ax.elements`), actions (`ACTION_CLICK`, `ACTION_SET_TEXT`, `ACTION_SCROLL_*`),
  gestures (`dispatchGesture`), global actions (back/home/recents/notifications),
  screenshots on API 30+, key filtering for the volume kill switch.
- **Capture**: `takeScreenshot()` by default; MediaProjection fallback for API < 30.
  Frames scaled to ≤ 1280 px long edge, JPEG q≈0.7, sent only on change.
- **Overlay**: click-through ink layer + small HUD with a permanent stop button.
- **Foreground service** (`microphone` type) while a session is live.
- **Distribution**: GitHub Releases + F-Droid first. Google Play only once our
  accessibility use and disclosure meet Play's AccessibilityService policy.

### 3.3 iOS app

- **Broadcast upload extension** captures frames; it only downsamples and hands
  them to the app over an App Group shared container (memory cap is too tight for
  the model loop in the extension).
- **Main app** runs mobiledive-core, mic, STT, TTS; shows answers and pointer hints;
  Live Activity shows status and a stop control.
- **In-app browser** (`WKWebView`) where the agent can fully act — the one place
  iOS allows "drive" mode.
- **App Intents** so the agent can trigger Shortcuts and system actions the user
  has explicitly allowed.

---

## 4. Agent loop (per turn)

1. User holds the talk button (or the assistant gesture on Android); audio → STT.
2. Instant commands ("scroll down", "go back") run without a model.
3. Planner gets the newest frame + element table + history, streams command lines.
4. Each complete line → **gate** (allow / confirm / deny) → platform `Input`.
5. Client reports `computer.command.results`; the loop waits for a fresh frame.
6. Replies are spoken (TTS) and drawn as ink on the overlay.

---

## 5. Safety and privacy (mobile additions)

- **Default mode is `guide`**: point and explain; acting must be switched on per session.
- **Password fields** (`AccessibilityNodeInfo.isPassword`) are blacked out before
  encoding; `FLAG_SECURE` screens arrive black and we never try to bypass that.
- **Sensitive-app denylist** on by default: banking, payment, password managers,
  authenticator apps — the agent may look only if the user opts that app in, and never acts.
- **Always confirm**: send, pay, buy, delete, install, uninstall, grant permission,
  change system settings.
- **Kill switch** always one tap away; any user touch during drive mode pauses the agent.
- **Keys** live in Android Keystore / iOS Keychain; never logged (port Freefall `redact`).
- **No telemetry. No backend of our own.** Frames and audio go only to the model
  providers the user configured, listed on a "what leaves your phone" screen before
  the first frame.

---

## 6. Repository layout (proposed)

```
core/            Rust workspace: protocol, lines, gate, planner, providers, ffi (uniffi)
android/         Kotlin app (Gradle)
ios/             SwiftUI app + broadcast extension (Xcode / SwiftPM)
protocol/        mobiledive additions to Freefall protocol v1 (JSON Schema)
docs/            architecture, decisions (ADRs), privacy
```

---

## 7. Roadmap

| Phase | Outcome |
|---|---|
| **0 — Spike** | Android app with AccessibilityService that captures frames + element tree and draws an overlay; talks protocol v1 to an unmodified Freefall brain on the user's computer over LAN. Proves the client side with zero brain work. |
| **1 — Core** | `mobiledive-core` with protocol, lines, gate, one provider (OpenAI-compatible), planner loop; Android runs fully on-device with the user's key. Guide + background modes. |
| **2 — iOS guide** | Broadcast extension + guide mode on the same core. |
| **3 — Breadth** | More providers, decider model, on-device STT, drive mode on Android, in-app browser agent on iOS. |

---

## 8. Open questions

1. **Brain placement for v1**: on-device Rust port (recommended, no server) vs
   requiring the user's computer to run the Freefall brain.
2. **Upstream relationship**: fork Freefall as a monorepo, or depend on its crates
   and send our mobile additions (platform enum, touch verbs) upstream as PRs.
3. **Store strategy**: F-Droid/GitHub only at first, or design for Play and App
   Store review from day one.
4. **Name and positioning**: mobiledive must not use OpenAI's or Freefall's names or
   branding in a way that suggests affiliation.
