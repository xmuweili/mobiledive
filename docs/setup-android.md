# Android setup

mobiledive drives Android through `adb`, the standard Android developer tool.

1. Install the Android SDK platform-tools (`adb`). mobiledive looks in `$ADB`,
   `$ANDROID_HOME/platform-tools`, `~/Library/Android/sdk/platform-tools`, then `PATH`.
2. On the phone: **Settings → About phone → tap Build number 7 times**, then
   **Settings → System → Developer options → USB debugging** (or **Wireless debugging**).
3. Connect by USB (or `adb pair` / `adb connect` for wireless) and accept the
   **Allow USB debugging?** prompt on the phone.
4. Check: `mobiledive devices` should list `android:<serial>   ready`.

An Android emulator works the same way.

## Make it fast: the on-phone helper (recommended)

Without help, every screen read starts `screencap` and `uiautomator dump` on the
phone, which takes about 3 s. The mobiledive helper is a small test app
(`android/helper`, 16 KB, no permissions beyond localhost networking) that stays
running and answers in about 0.2 s. It also types any language and injects taps
without starting a new process each time.

```bash
android/helper/build.sh                         # needs the Android SDK and a JDK; no Gradle
mobiledive helper install --device <serial>     # installs and starts it
mobiledive helper status --device <serial>
mobiledive helper stop --device <serial>
```

After that, mobiledive uses it automatically, and falls back to adb if it stops
answering. Set `MOBILEDIVE_HELPER=off` to never use it.

How it works: the helper is an Android *instrumentation* using `UiAutomation`,
the documented testing API behind `uiautomator` and Espresso. It needs no root,
no Shizuku and no accessibility-service toggle. It listens only on the phone's
`127.0.0.1`, which your computer reaches through `adb forward`. Because it reads
the screen and injects input, **Google Play Protect may flag it as harmful**
when you install it. It is meant for your own test phones; read
[`Server.java`](../android/helper/src/dev/mobiledive/helper/Server.java) before
installing it. Remove it with `adb uninstall dev.mobiledive.helper`.

Measured on an Android phone (release build), a 5-step task went from 28 s to 11 s:

| | adb only | with the helper |
|---|---|---|
| Read the screen | 2.8–4.7 s | 0.1–0.8 s (waits for the screen to settle) |
| Tap / key | ~0.3 s (starts `input`) | ~0.05 s |
| Typing | ASCII only | any language |

## Limits in this version

- Without the helper, typing supports printable ASCII only (`adb shell input text`).
- Screens that never stop animating (live counters, video) have no element list
  without the helper; the model then works from the screenshot.
