# 0002 — Shared Rust core across Android and iOS

Status: proposed

## Context

Freefall's brain is Python, which cannot be spawned on iOS and is heavy on Android.
Freefall already has pure-Rust crates for the protocol, session/owner proof, the
command grammar (`lines`) and the safety gate (`gate`), kept in parity with Python by tests.

## Decision

Build `mobiledive-core` in Rust, starting from those MIT crates, extended with a
planner loop and provider adapters, and expose it to Kotlin and Swift via uniffi.

## Consequences

- One implementation of the safety gate and grammar on both platforms.
- We must port the planner loop and providers from Python ourselves.
- Phase 0 can skip this by talking to an unmodified Freefall brain over the LAN.
