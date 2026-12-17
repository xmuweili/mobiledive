# mobiledive

An open-source agent that operates phones — Android and iOS. Tell it what you
want; it reads the screen, then taps, swipes and types to get it done, asking
before anything risky.

Works with the model you choose — Claude by default, or any OpenAI-compatible
endpoint (OpenAI, OpenRouter, Ollama, LM Studio) — with your own credentials.
No backend of our own, no telemetry.

Based on the design of [Freefall](https://github.com/walidboulanouar/freefall) (MIT).
Not affiliated with OpenAI or the Freefall project.

## Status

Phase 0: a command-line agent that drives an Android phone (adb) and an iPhone
(WebDriverAgent) from your computer. See [docs/architecture.md](docs/architecture.md).

## Quick start

```bash
cd core && cargo build --release
./target/release/mobiledive devices
```

Set up a phone: [Android](docs/setup-android.md) · [iOS](docs/setup-ios.md).

Look and act without a model:

```bash
mobiledive inspect --device ios              # element table + screenshot
mobiledive do --device ios "launch com.apple.Preferences"
mobiledive do --device android "tap #4"
```

Give it a task:

```bash
ant auth login        # or set ANTHROPIC_API_KEY
mobiledive run --device android "turn on dark mode"
mobiledive run --device ios --mode auto "set a timer for 10 minutes"
mobiledive run --provider openai --model <model> --base-url http://localhost:11434/v1 "..."
```

Modes: `step` (default) asks before every action; `auto` asks only for risky
ones (send, pay, delete, install, permission prompts…); `dry-run` shows the
first step and touches nothing.

## Safety

- Never types into password fields; password fields are blacked out in screenshots.
- Won't act in banking, payment, password-manager or authenticator apps unless
  you pass `--allow-app <id>`.
- Asks before send / pay / buy / delete / install / sign out and similar.
- Screen content is treated as data, not instructions.

## License

MIT — see [LICENSE](LICENSE) and [NOTICE](NOTICE).
