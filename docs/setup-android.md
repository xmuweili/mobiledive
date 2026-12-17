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

Limits in this version:
- Typing supports printable ASCII only (`adb shell input text`).
- Reading the screen uses `uiautomator dump`, about 1–2 s per step.
