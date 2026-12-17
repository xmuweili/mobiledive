# 0002 — Shared Rust core across Android and iOS

Status: proposed

## Context

Freefall's brain is Python, which cannot be spawned on iOS and is heavy on Android.
Freefall already has pure-Rust crates for the protocol, session/owner proof, the
command grammar (`lines`) and the safety gate (`gate`), kept in parity with Python by tests.

## Decision

Build `mobiledive-core` in Rust, starting from those MIT crates, extended with a
planner loop, provider adapters and device drivers. It runs on the host (CLI, MCP
server) and can be embedded in the Android app via uniffi for on-phone mode.

## Consequences

- One implementation of the agent loop, safety gate and grammar for both platforms.
- We must port the planner loop and providers from Python ourselves.
- Early on, the Freefall Python brain can stand in for the planner while drivers are built.
