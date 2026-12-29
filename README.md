<p align="center">
  <a href="https://github.com/Raflyf/transparentbar">
    <img src="https://raw.githubusercontent.com/Raflyf/transparentbar/main/assets/transparentbar.png" width="88" height="88" alt="TransparentBar logo">
  </a>
</p>

<h1 align="center">TransparentBar</h1>

<p align="center">Native taskbar transparency for Windows. Built with Rust.</p>

<p align="center">
  <a href="https://github.com/Raflyf/transparentbar/actions/workflows/build.yml"><img src="https://github.com/Raflyf/transparentbar/actions/workflows/build.yml/badge.svg" alt="Windows build status"></a>
  <a href="https://github.com/Raflyf/transparentbar/releases/latest"><img src="https://img.shields.io/github/v/release/Raflyf/transparentbar?color=D9541E" alt="Latest release"></a>
  <a href="https://github.com/Raflyf/transparentbar/blob/main/LICENSE.md"><img src="https://img.shields.io/github/license/Raflyf/transparentbar" alt="MIT license"></a>
  <a href="https://yapp.ink/raflyf"><img src="https://img.shields.io/badge/Buy%20Me%20a%20Coffee-Yapp-FFDD00?logo=buymeacoffee&logoColor=black" alt="Buy Me a Coffee"></a>
</p>

<p align="center">
  <a href="#download">Download</a> ·
  <a href="#preview">Preview</a> ·
  <a href="#resource-use">Resource use</a> ·
  <a href="#getting-started">Getting started</a> ·
  <a href="#compatibility">Compatibility</a> ·
  <a href="#building-from-source">Build</a> ·
  <a href="#code-signing-policy">Code signing policy</a> ·
  <a href="#privacy-policy">Privacy policy</a> ·
  <a href="#support">Support</a>
</p>

TransparentBar removes the taskbar background, or replaces it with optional native Blur/Acrylic glass, while keeping your Windows icons and controls in place. It runs in the system tray, with optional startup at sign-in and a native menu for the settings you need.

## Preview

Your wallpaper stays visible behind pinned apps and system controls. This framed preview uses a real Windows 11 desktop screenshot, with the taskbar detail enlarged from the same capture.

![TransparentBar on a Windows 11 desktop, shown in a presentation frame with an enlarged taskbar detail](<https://raw.githubusercontent.com/Raflyf/TransparentBar/main/assets/desktop-preview.png>)

## Features

- **Transparent taskbar.** The default clear background without blur or color effects.
- **Blur and Acrylic backgrounds.** Optional frosted-glass taskbar modes that keep native icons and controls untouched. **Blur** is pure untinted blur: both `TintOpacity` and `TintLuminosityOpacity` are pinned to `0`, so it stays bright and uncolored. **Acrylic** adds the theme-aware tint (`#202020` dark / `#f2f2f2` light) plus Windows' automatic Acrylic luminosity layer, with four adjustable tint-opacity presets (20%, 40%, 60%, 80%; default 60%). At 20% the dark/light tint is intentionally subtle; 60-80% gives the strongest separation from Blur. The **Acrylic opacity** item only changes Acrylic; Transparent and Blur ignore it. On Windows 11 both modes use the native XAML `AcrylicBrush` (Backdrop source) applied only to `BackgroundFill`; on legacy Windows 10 taskbars they use native accent blur/acrylic states. **Blur and Acrylic require Windows transparency effects to be enabled** (`Settings > Personalization > Colors > Transparency effects`); when that setting is off, Windows falls back to a solid, non-blurred taskbar surface. Fully transparent mode remains the default and works independently of that setting, and the connector strip pauses automatically while Blur or Acrylic is active.
- **Solid on maximized window.** Optional mode (off by default) that automatically restores the normal solid Windows taskbar on each monitor that currently has a maximized application window, keeping other monitors transparent and restoring transparency when minimized, unmaximized, or closed. Hides the connector strip on solid monitors.
- **Pause transparency.** Temporarily return the taskbar to solid Windows appearance and stop connector polling/hooks without exiting.
- **Maximized-window connector.** An optional soft gradient strip follows the visible bottom edge of a maximized window, preserving different colors across its width and updating as content scrolls. Toggle it on or off from the tray menu. Fullscreen windows hide the strip.
- **Native Rust.** No webview, browser engine, or bundled UI framework.
- **Conditional refresh.** Taskbar transparency responds to Windows events. The connector samples a four-pixel-high edge at 16 ms while active, relaxing to 64 ms when settled and 250 ms when static, with cross-faded colors, raw-frame change skipping, and automatic pause during display sleep or session lock. Foreground and location events wake the fast timer so the strip hides promptly when a window closes, restores, or loses focus. While inactive, an enabled connector checks window eligibility once per second without capturing pixels or allocating its overlay window; disabling it stops that timer and releases overlay resources.
- **Optional startup.** Enable or disable launch at sign-in from the tray menu. Off by default.
- **Release update check.** Checks GitHub Releases for a newer version and notifies you from the system tray, offering a choice to download and launch the MSI installer directly from the tray or open the GitHub Releases page in your browser.
- **Installer or portable.** Install for your account, or extract a ZIP and run it.
- **No accounts or telemetry.** Runs locally with no user accounts or analytics. The app uses the network only to check GitHub Releases for updates; the optional support page opens in your browser only when you choose it.

## Resource use

The latest user-shared Task Manager crop on `v0.2.7` shows **0.2 MB of memory** for the TransparentBar host process. The image below preserves the supplied screenshot without changing its values.

| Memory | CPU | Disk | Network |
| --- | --- | --- | --- |
| **0.2 MB** | **0%** | **0 MB/s** | **0 Mbps** |

![Task Manager crop showing TransparentBar: 0.2 MB memory, 0 percent CPU, 0 MB per second disk, and 0 Mbps network at capture time](<https://raw.githubusercontent.com/Raflyf/TransparentBar/main/assets/resource-usage.png>)

These are displayed values at capture time, not a benchmark or an upper limit. CPU is rounded by Task Manager. Usage varies with Windows version and activity; this row covers only the host process, not the bridge loaded inside Explorer.

## Download

| Package | Best for |
| --- | --- |
| [Windows installer](https://github.com/Raflyf/transparentbar/releases/latest/download/TransparentBar-setup-v0.3.0.msi) | Start Menu integration and a standard uninstall entry |
| [Portable ZIP](https://github.com/Raflyf/transparentbar/releases/latest/download/TransparentBar-windows-x64-v0.3.0.zip) | Running without installation |

**Requires Windows 10 or Windows 11 on an x64 PC.** No administrator access is required for normal use. ARM64 is not supported. **Blur and Acrylic also require `Settings > Personalization > Colors > Transparency effects` to be turned on**; without it Windows renders a solid, non-blurred taskbar (including when Battery saver turns off transparency effects). Transparent mode does not require this setting.

Browse [all releases](https://github.com/Raflyf/transparentbar/releases) for earlier versions and release notes. Development builds are available in [GitHub Actions](https://github.com/Raflyf/transparentbar/actions). See [Code signing policy](#code-signing-policy) and [Privacy policy](#privacy-policy) for release verification and network behavior details.

## Getting started

1. Download the installer or extract the entire portable ZIP to a permanent folder. The installer closes the running instance automatically (restoring the saved appearance first), then starts the new version when finished.
2. Close any other taskbar customization tools, then open TransparentBar.
3. Click its icon in the system tray near the clock. If hidden, open the tray overflow menu.

| Tray option | Action |
| --- | --- |
| **Pause transparency** | Temporarily restore the solid Windows taskbar and pause connector polling/hooks |
| **Solid on maximized window** | Automatically return the taskbar to solid Windows appearance on each monitor that has a maximized window |
| **Taskbar connector** | Toggle the maximized-window gradient connector strip |
| **Transparent background** | Clear taskbar background without blur or tint (default) |
| **Blur background** | Pure untinted blurred-glass taskbar background |
| **Acrylic background** | Theme-tinted frosted-glass taskbar background at the selected Acrylic opacity |
| **Acrylic opacity** | Cycle the Acrylic tint opacity through 20%, 40%, 60%, and 80% (default 60%; Transparent and Blur ignore it) |
| **Run at sign-in** | Toggle startup at Windows sign-in |
| **Check updates at launch** | Toggle the automatic startup check against GitHub Releases |
| **Check for updates** / **Update available** | Check GitHub Releases for a newer version, then choose to download and run the installer directly from the tray or open GitHub in your browser |
| **About / license** | View version, license information, and the support URL |
| **Buy me a coffee** | Open the optional support page in your default browser |
| **Exit** | Restore the saved appearance and exit |

Hover any tray item to see a short popup description of what it does. Popup descriptions follow the Windows dark or light theme and stay inside the active monitor work area, flipping to the left of the menu near a screen edge instead of being clipped. The **Blur background** and **Acrylic background** descriptions also remind you that Windows **Transparency effects** must be enabled in `Settings > Personalization > Colors`.

The tray menu uses English labels, supports keyboard navigation, and adapts to the Windows system dark or light theme. Opening the application again opens the existing instance's menu.

For portable use, keep the executable and its build-specific bridge DLL together. If you move the folder after enabling startup, disable and re-enable startup from the new location.

The connector currently supports the primary and secondary bottom-docked taskbars independently across multi-monitor setups with auto-hide off, sitting directly behind each transparent taskbar so icons stay crisp on top. It samples a thin visible screen band above its own overlay, weights four rows toward the visible edge, and smooths nearby columns to reduce text noise. It is a softened approximation of that edge, not a capture of the entire application. Pixels stay in memory and are never saved or uploaded.
The connector sizes itself from the monitor DPI of each taskbar, caps its height at 55% of a thin taskbar, and supports monitors up to 8192 px wide; the process runs per-monitor DPI aware, so its geometry and screen sampling stay in the same device pixels at any display scaling.
Unsupported taskbar placements, Show Desktop, and per-monitor fullscreen windows hide the connector on that monitor.

## Compatibility

TransparentBar detects the taskbar implementation rather than relying on a fixed Windows build number. It includes separate paths for legacy and XAML taskbars, with UI-thread handling for XAML windows.

Blur and Acrylic use the native backdrop effect rendered by Windows Explorer and DWM, so the host process does not add a render thread or graphics pipeline. Stock Windows XAML provides a single native frosted backdrop brush (no independent blur-radius control); Blur switches off both the tint layer (`TintOpacity = 0`) and the luminosity layer (`TintLuminosityOpacity = 0`) for a pure blurred backdrop, while Acrylic keeps the theme-aware tint and Windows' automatic luminosity layer scaled by the selected opacity preset. On Windows 11 the bridge swaps only the `BackgroundFill` brush and restores the original brush on mode change, pause, solid-on-maximize, and exit; the one-time `IAcrylicBrush2::TintLuminosityOpacity` write only happens while creating that brush, with no extra threads, timers, or GPU surfaces. **Blur and Acrylic require `Settings > Personalization > Colors > Transparency effects` to be enabled.** When transparency effects are off (or Battery saver disables them) or the session has no DWM composition, Windows' XAML `AcrylicBrush` falls back to a solid, non-blurred color; use **Transparent background** if you want the clear taskbar in that environment. The legacy Windows 10 path maps Blur and Acrylic to native accent policies.

This is an **early release**. Windows updates can change taskbar behavior; compatibility with every Windows build or third-party shell is not guaranteed. Multi-monitor behavior needs validation on the Windows version you use. If a taskbar update breaks transparency, please [report the issue](https://github.com/Raflyf/transparentbar/issues/new).

<details>
<summary><strong>Windows security warnings</strong></summary>

Releases published prior to SignPath CI integration (including `v0.2.4`) are unsigned. Windows may show an unknown-publisher or SmartScreen warning. Download only from this repository's Releases page, and follow your organization's security policy. Do not disable antivirus or Windows protection to run the application.

See [Code signing policy](#code-signing-policy) for planned release signing via SignPath Foundation. A self-signed certificate does not establish public trust.

</details>

<details>
<summary><strong>Taskbar restoration and updates</strong></summary>

Choose **Exit** to restore the saved taskbar appearance before closing. The XAML bridge also watches for the host process to exit. If Windows rejects restoration, the application reports an error rather than discarding the saved state.

Windows keeps the XAML bridge loaded in Explorer for the remainder of that Explorer session. Each build ships a uniquely named, build-specific bridge DLL (version plus short Git commit ID), so installing or extracting a newer build never overwrites the bridge image Explorer already has mapped; stale bridge files are removed on the next launch. TransparentBar does not replace Windows system files.

</details>

## Troubleshooting

If transparency does not activate, include the following in an [issue](https://github.com/Raflyf/transparentbar/issues/new):

- For Blur or Acrylic, confirm `Settings > Personalization > Colors > Transparency effects` is turned on. When it is off (or Battery saver disables transparency effects), Windows falls back to a solid, non-blurred taskbar even when a glass mode is selected; **Transparent background** still works.
- TransparentBar version and whether you used the installer or portable package.
- Windows version and build number from `winver`.
- The complete error message or a screenshot.
- Monitor count and any taskbar customization tools in use.

Startup diagnostics are saved to `%LOCALAPPDATA%\TransparentBar\startup.log`. Review the file before sharing it. For a diagnostic run that inspects XAML elements without changing their opacity, run from the application folder:

```powershell
.\transparentbar.exe --diagnose
```

## Building from source

Use Rust stable with the **x86_64-pc-windows-msvc** toolchain, Visual Studio C++ build tools, and the Windows SDK. The SDK resource compiler embeds the application icon and version information.

```powershell
git clone https://github.com/Raflyf/transparentbar.git
cd transparentbar
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
cargo build --release --locked
.\build.ps1 -SkipBuild
```

The portable package is created in `dist\TransparentBar-windows-x64-v<version>.zip`. To build the MSI installer locally, install WiX v5 (`dotnet tool install --global wix --version 5.0.2` plus the UI and Util extensions) and run `.\build-msi.ps1` after `build.ps1`; it derives the build-specific bridge filename and component GUID from the current Git commit and compiles [setup.wxs](https://github.com/Raflyf/transparentbar/blob/main/setup.wxs). GitHub Actions builds both release packages; version tags publish them to Releases.

GNU toolchain builds are available for development, but the release pipeline uses MSVC to embed Windows executable resources.

## Contributing

Bug reports, compatibility results, and focused pull requests are welcome. Check [existing issues](https://github.com/Raflyf/transparentbar/issues) before opening a new one, keep changes scoped, and run formatting, Clippy, and tests before submitting a pull request.

The project focuses on taskbar transparency and low background overhead. Discuss new features in an issue before adding UI frameworks or runtime dependencies.

### Release policy

New features and bug fixes receive a new release version. Bug-fix releases increment the patch version. Design-only updates, documentation, and other maintenance keep the current version; the commit SHA and CI run identify each build. Portable packages include `BUILD.txt` with the version and source commit. Each release displays its changelog directly; the source notes are maintained in [release-notes](https://github.com/Raflyf/TransparentBar/tree/main/release-notes).

## Support

If TransparentBar helps you enjoy your desktop, you can [buy me a coffee](https://yapp.ink/raflyf). Donations are optional; the app and its features remain free and open source.

The repository **Sponsor** button and tray menu link to **Buy me a coffee**, which opens in your browser only when selected. The app does not handle payments.

## Code signing policy

Free code signing provided by [SignPath.io](https://signpath.io/), certificate by [SignPath Foundation](https://signpath.org/).

Releases published prior to SignPath CI integration (including `v0.2.4`) remain unsigned until release signing is enabled in [Build Windows EXE](.github/workflows/build.yml). Signed releases are built automatically from public repository source on GitHub Actions.

- **Authors / Committers:** [Rafly Firmansyah (`@Raflyf`)](https://github.com/Raflyf)
- **Reviewers:** [Rafly Firmansyah (`@Raflyf`)](https://github.com/Raflyf) (all pull requests require maintainer review before merge)
- **Approvers:** [Rafly Firmansyah (`@Raflyf`)](https://github.com/Raflyf) (reviews release tags and approves signing requests)
- **Privacy policy:** See [Privacy policy](#privacy-policy).

## Privacy policy

TransparentBar does not collect, store, or transmit personal information, telemetry, analytics, screen captures, or user preferences to developer servers or third parties.

- **Local settings and diagnostics:** Tray preferences (`TaskbarConnector`, `SolidOnMaximize`, `PauseTransparency`, `BackgroundEffect`, `BackgroundOpacity`, `CheckUpdatesAtStartup`) are stored locally under `HKCU\Software\TransparentBar`, and optional startup at sign-in writes only to `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`. Startup diagnostics are saved locally to `%LOCALAPPDATA%\TransparentBar\startup.log` and automatically trimmed on launch when oversized.
- **Maximized-window connector:** Screen edge samples are processed solely in memory to match the connector gradient and are never saved to disk or transmitted over the network.
- **Update check:** On startup and when triggered manually from **Check for updates**, TransparentBar sends read-only HTTPS requests (`HEAD https://github.com/Raflyf/TransparentBar/releases/latest` with redirects disabled, falling back to `GET https://api.github.com/repos/Raflyf/TransparentBar/releases/latest`) with `User-Agent: TransparentBar` to compare release tags. No personal identifiers, local paths, or screen data are sent, and release pages open in your browser only when you choose to open them.
- **External links:** Selecting **Buy me a coffee** or repository links opens external websites in your default browser under their own privacy policies.

## License

[MIT](https://github.com/Raflyf/transparentbar/blob/main/LICENSE.md) © Rafly Firmansyah.
