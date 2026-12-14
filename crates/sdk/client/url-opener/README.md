# url-opener

Hand a URL to the system's default handler: the browser for `http(s)`, the
mail client for `mailto:`, the app registered for a custom scheme.

This is the OS service behind `open_url`. Every native backend and every
GPU shell installs `url_opener::open` as its opener, so all of them open
URLs the same way on a given OS. **Apps call `open_url` /
`open_url_in_place`**, which also honour a test's capture of external
opens; this crate does not.

| Target | Mechanism |
| --- | --- |
| macOS | `NSWorkspace openURL:` |
| iOS, tvOS | `UIApplication openURL:options:completionHandler:` |
| Android | an `ACTION_VIEW` intent on the `ndk-context` Context |
| Windows | `ShellExecuteW` with the `open` verb |
| Linux | `xdg-open` |
| web | `window.open(url, "_blank", "noopener")` |
| anything else | nothing; `is_supported()` is false |

`open` is fire-and-forget: there is no success signal, since not every
platform gives one. A URL nothing handles is logged as a warning where the
platform reports it.
