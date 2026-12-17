# 0003 — Drive phones from a host through device drivers

Status: proposed

## Context

The goal is an agent that operates both Android and iOS. iOS gives no app on the
phone any way to read or control other apps. Apple's documented route for
automating any app on a real iPhone is XCUITest, which WebDriverAgent wraps in an
HTTP API. Android supports the same model through ADB and UIAutomator2, and also
supports on-phone control through AccessibilityService.

## Decision

The agent (mobiledive-core) runs on a host computer and controls phones through a
`Device` driver interface, with an AndroidDriver (ADB + UIAutomator2) and an
IosDriver (WebDriverAgent). Companion phone apps are optional front ends for voice,
stop and confirmations. An Android on-device driver comes later behind the same interface.

## Consequences

- Both platforms get full operation (read screen, tap, type) with one agent loop.
- iOS needs a Mac with Xcode once to build and sign WebDriverAgent, Developer Mode
  on the phone, and the phone on USB or the same network.
- Phone-only use without a computer is Android-only.
