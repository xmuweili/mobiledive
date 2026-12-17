# iOS setup

iOS lets no app on the phone control other apps, so mobiledive drives an iPhone
from a Mac through Apple's UI-testing framework (XCUITest), using
[WebDriverAgent](https://github.com/appium/WebDriverAgent) (BSD-3, maintained by Appium).

## Simulator (quickest)

```bash
git clone --depth 1 https://github.com/appium/WebDriverAgent.git .cache/WebDriverAgent
cd .cache/WebDriverAgent
xcodebuild -project WebDriverAgent.xcodeproj -scheme WebDriverAgentRunner \
  -destination 'platform=iOS Simulator,name=iPhone 18 Pro' test
```

Leave it running; it serves on `http://127.0.0.1:8100`, which is mobiledive's default
(`--device ios`).

## Real iPhone

You need a Mac with Xcode and an Apple developer account (a free Apple ID works,
but the app must be reinstalled every 7 days; a paid account lasts a year).
First sign in to that account in **Xcode → Settings → Accounts**, so Xcode can create the
signing profile (otherwise the build fails with "No Accounts"). Keep the iPhone unlocked
while WebDriverAgent installs and starts.

1. On the iPhone: **Settings → Privacy & Security → Developer Mode → On**, restart.
2. Connect it by USB and trust the computer.
3. Build and run WebDriverAgent signed with your team, with a bundle id of your own:

   ```bash
   xcodebuild -project WebDriverAgent.xcodeproj -scheme WebDriverAgentRunner \
     -destination 'id=<iPhone UDID from `xcrun devicectl list devices`>' \
     -allowProvisioningUpdates DEVELOPMENT_TEAM=<your team id> \
     PRODUCT_BUNDLE_IDENTIFIER=<your.reverse.domain>.WebDriverAgentRunner test
   ```

4. The first run asks you to trust the developer on the phone:
   **Settings → General → VPN & Device Management**.
5. The log prints `ServerURLHere->http://<phone-ip>:8100<-ServerURLHere`. With the Mac on
   the same Wi-Fi, use `--device ios:http://<phone-ip>:8100`.

mobiledive never handles Face ID, Touch ID or the passcode; unlock the phone yourself.

## Limits in this version

- iOS has no system Back; `back` taps the navigation bar's back button, else swipes from the left edge.
- Some system UI (Control Center, the lock screen) is out of reach of XCUITest.
