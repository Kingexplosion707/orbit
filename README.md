# Orbit

Links your Android phones and iPhones to a Windows PC over your own network. No account, no cloud.

- `pc`: the Windows app, in Rust
- `android`: the Android app, Kotlin over a Rust core
- `ios`: the iPhone app, Swift over the same core
- `link`, `phone`: the protocol and the phone's side of it

## iPhone

Every push builds an unsigned `Orbit.ipa` on the `build` branch. Install it with Sideloadly or AltStore, which sign it with your Apple account.

iOS sets some limits. Apps can't read Messages, so texts come over Bluetooth, or through a Shortcuts automation. A PC can't control an iPhone, so its screen is view only. Calls and messages started from the PC need a tap on the phone when Bluetooth can't do them.
