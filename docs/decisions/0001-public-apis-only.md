# 0001 — Documented public APIs and the user's own model access only

Status: proposed

## Context

An existing Android port of a Freefall-style agent works by using Shizuku/ADB shell
privileges, hidden Android APIs via reflection, and an undocumented model endpoint
reached while presenting itself as another company's official client.

## Decision

mobiledive uses only:

- documented platform APIs (Android `AccessibilityService`, MediaProjection;
  iOS ReplayKit, App Intents, WKWebView), and
- model APIs the user has their own access to (their API key, or a local model).

No hidden APIs, no client impersonation, no shell-privilege helpers in the default build.

## Consequences

- iOS is limited to guide mode outside our own app.
- Android needs an AccessibilityService with clear disclosure; Play approval is not guaranteed.
- The project stays distributable, auditable, and safe to recommend.
