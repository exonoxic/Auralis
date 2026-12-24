# Windows via WSL2 — feasibility and implementation plan

Status: planning only. This document is meant to be handed to an agent running on
the Windows machine so it can execute the feasibility spike and, if successful,
build a Windows-side launcher/installer around the existing Linux Auralis.

## Goal

Run **Auralis 1.1.0** on Windows without rewriting the Linux engine, by running
the existing Linux runtime inside **WSL2 Ubuntu** with **WSLg**:

```text
Windows desktop
  └─ WSL2 Ubuntu 24.04 (systemd enabled, WSLg available)
       ├─ Nightcap 0.7.0 (Android x86_64 Roblox client 2.749.1427)
       └─ Auralis 1.1.0 (ptrace engine + GTK4/WebKitGTK UI)
            └─ optionally accessed from a Windows browser over localhost
```

Success means:

1. Nightcap runs Roblox inside WSL2 with usable graphics/input.
2. Auralis launches and attaches to the Nightcap process from inside WSL2.
3. Running a simple Luau script works end to end (`print("AURALIS_WSL_OK")`).
4. A Windows-side launcher starts WSL, Nightcap/Auralis as needed, and opens the
   UI, with no Linux knowledge required from the user.

A native Windows build targeting Roblox's Windows desktop client is **out of
scope** — it is a separate, much larger project with different injection and
anti-cheat constraints.

## Hard constraints

- **Keep Nightcap pinned to 0.7.0** and target **Roblox Android x86_64
  2.749.1427**. Newer Nightcap (0.7.1+) blocks/changes external injection, and
  newer Roblox builds use offsets incompatible with Auralis 1.1.0.
- Do **not** modify or relicense Auralis away from GPL-3.0-or-later. Preserve the
  upstream Luaria MIT notice (`LICENSES/Luaria-MIT.txt`) and
  `THIRD_PARTY_NOTICES.md`.
- Never commit `.env`, tokens, Roblox credentials, or local logs.
- Use a **throwaway Roblox account** for testing.
- Auralis repo: <https://github.com/exonoxic/Auralis>
- Nightcap repo: <https://github.com/CoderDayton/nightcap>

## Phase 0 — Windows/WSL2 prerequisites

Run from an elevated PowerShell on Windows 11 (WSLg is included with WSL2 on
Windows 11):

1. Check WSL:
   ```powershell
   wsl --version
   wsl --status
   ```
   If WSL/Ubuntu is missing:
   ```powershell
   wsl --install -d Ubuntu-24.04
   ```
   Reboot if Windows asks. Do not skip WSL updates if `wsl --version` is old.
2. Make sure the Ubuntu distro boots with systemd. Inside WSL (`/etc/wsl.conf`):
   ```ini
   [boot]
   systemd=true
   ```
   Then from Windows: `wsl --shutdown` and reopen Ubuntu.
3. Verify GUI and GPU inside WSL:
   ```bash
   echo "$WAYLAND_DISPLAY $DISPLAY"
   sudo apt update
   sudo apt install -y mesa-utils vulkan-tools
   glxinfo -B | head -20
   vulkaninfo --summary | head -40
   ```
   Confirm `/dev/dri` exists and WSLg can render. Record GPU/renderer names and
   whether Vulkan/OpenGL are hardware-accelerated or software (`llvmpipe`).
4. Verify a trivial Linux GUI app appears on Windows through WSLg (for example
   install `gtk-4-examples` or run any available GTK demo). If WSLg does not show
   windows, document that blocker before continuing.

## Phase 1 — Nightcap 0.7.0 + pinned Roblox client

1. Download the **v0.7.0** release assets deliberately (latest Nightcap is
   newer; do not take `latest`):
   `https://github.com/CoderDayton/nightcap/releases/tag/v0.7.0`
2. Prefer the **DEB** on Ubuntu if it installs cleanly (`sudo apt install
   ./nightcap_0.7.0_amd64.deb`), otherwise use the AppImage
   (`chmod +x Nightcap-x86_64.AppImage`, and if FUSE is unavailable run with
   `APPIMAGE_EXTRACT_AND_RUN=1`). Avoid Flatpak for the first test unless needed.
3. Install runtime libraries Nightcap needs (SDL3/Vulkan/OpenGL/audio). Read the
   v0.7.0 release notes/package deps; install missing packages reported by the
   binary.
4. Launch Nightcap and check Roblox:
   ```bash
   mocktail --version 2>/dev/null || true
   # or: ./Nightcap-x86_64.AppImage
   ```
   - Confirm the Roblox client version is **2.749.1427**.
   - Inspect the Nightcap payload store (commonly under
     `~/.local/share/mocktail` or `~/.var/app/io.github.CoderDayton.nightcap/...`)
     and its `current.json` to confirm the active version.
   - Disable automatic Roblox/Nightcap updates if an option exists. If Nightcap
     0.7.0 immediately pulls a newer Roblox build and cannot pin 2.749.1427,
     stop and report this as a blocker with logs/screenshots — do not silently
     upgrade Nightcap.
5. Sign in with a throwaway account, join an experience (not the home/menu
   screen), verify rendering, mouse/keyboard input, audio, and performance.

## Phase 2 — Auralis inside WSL2

1. Install runtime/build packages in Ubuntu:
   ```bash
   sudo apt install -y curl tar coreutils git build-essential \
     libgtk-4-1 libwebkitgtk-6.0-4 xz-utils
   ```
   Package names can differ slightly by Ubuntu update; install the equivalent
   GTK4 + WebKitGTK 6.0 runtime packages.
2. Install Auralis 1.1.0 using the release archive (same layout as the
   `#guides` tutorial):
   ```bash
   mkdir -p ~/Downloads/auralis && cd ~/Downloads/auralis
   curl -fLO https://github.com/exonoxic/Auralis/releases/download/v1.1.0/auralis-linux-x86_64.tar.gz
   curl -fLO https://github.com/exonoxic/Auralis/releases/download/v1.1.0/SHA256SUMS
   sha256sum -c SHA256SUMS
   tar -xzf auralis-linux-x86_64.tar.gz
   mkdir -p ~/.local/bin ~/.local/share/applications
   for b in luaria luaria-cli luaria-mcp luaria-gtk; do
     [ -f "auralis/bin/$b" ] && install -m 0755 "auralis/bin/$b" "$HOME/.local/bin/$b"
   done
   for size in 48 64 128 256 512; do
     d="$HOME/.local/share/icons/hicolor/${size}x${size}/apps"
     mkdir -p "$d"
     install -m 0644 "auralis/icons/$size.png" "$d/luaria.png"
   done
   mkdir -p ~/.local/share/icons/hicolor/scalable/apps
   install -m 0644 auralis/luaria.svg ~/.local/share/icons/hicolor/scalable/apps/luaria.svg
   ```
3. Build `luau-compile` once:
   ```bash
   git clone https://github.com/exonoxic/Auralis.git ~/Auralis
   ~/Auralis/tools/luau.sh
   ls -l ~/.cache/luaria/luau-compile
   ```
4. Check ptrace settings inside WSL:
   ```bash
   cat /proc/sys/kernel/yama/ptrace_scope 2>/dev/null || echo "no yama"
   ```
   If attach fails with permission errors, test with `sudo sysctl -w
   kernel.yama.ptrace_scope=0` or a temporary `/etc/sysctl.d/` drop-in, and note
   what was required. The final installer must make this persistent if needed.

## Phase 3 — End-to-end feasibility tests

Run through this checklist and save logs/results:

| Test | Expected | Notes |
| --- | --- | --- |
| Nightcap starts Roblox 2.749.1427 in WSLg | Visible window, logged in, joined an experience | Record GPU renderer/FPS |
| `~/.local/bin/luaria` opens UI | GTK window appears through WSLg | If WebKitGTK fails under WSLg, try browser fallback |
| Attach to Nightcap process | Top-right shows connected + PID; Settings → Client shows diagnostics | Capture `luaria` stderr/logs |
| Execute `print("AURALIS_WSL_OK")` | Output appears in console, client stays alive | Test both UI Run and `luaria-cli exec` |
| `writefile("wsl_test.txt", "ok")` | File appears under `~/.config/luaria/Workspace/` | Tests host bridge/shared memory |
| Settings/themes persist | `~/.config/luaria/ui.json` updates | |
| Auto-update check | Settings → Updates shows current version/status | Release mode; no crash if offline |
| Client reconnect | Closing/reopening game allows reattach | |

If the GTK/WebKitGTK window does not work in WSLg, test whether the local HTTP
server is reachable from Windows:
- The UI server binds `127.0.0.1:<random port>` inside WSL; WSL2 localhost
  forwarding may expose it on Windows `http://localhost:<port>`.
- Find the port inside WSL with `ss -ltnp`.
- If browser access works but WSLg does not, a good enhancement is a headless
  server mode (e.g. `luaria --server` / `AURALIS_NO_WINDOW=1`) so Windows Edge
  can run the UI while the Linux engine runs in WSL background. Treat this as a
  follow-up code change, not a blocker for the first spike.

## Phase 4 — Windows packaging (only after Phase 3 passes)

Deliver these in a new `windows/` directory in the Auralis repo:

1. `windows/install.ps1` (or `.cmd`):
   - Checks WSL2 + WSLg, offers to install Ubuntu 24.04 if missing, tells the
     user when a reboot is required.
   - Copies/runs the Linux bootstrap inside WSL via `wsl -d Ubuntu-24.04 -- ...`
     (Ubuntu WSL default user is usually root/passwordless sudo).
2. `windows/setup-wsl.sh`:
   - Idempotently installs apt runtime packages, Nightcap 0.7.0 (pinned asset
     URL), Roblox version check/pin behavior, Auralis release archive (verified
     with SHA256SUMS), `luau-compile`, desktop entries, and any required sysctl
     setting.
   - Never writes secrets; uses public GitHub releases.
3. `windows/Auralis.cmd` / `Auralis.ps1` launcher (and optional desktop
   shortcut):
   - Starts the WSL distro if stopped, starts Nightcap if not already running,
     launches Auralis (or headless server + opens Windows browser if that path
     was needed), and optionally waits/restarts.
4. `windows/README.md`:
   - Exact requirements, Nightcap/Roblox version warning, uninstall/update
     notes, and troubleshooting.
5. Add a short section to `README.md` / `README.pt-BR.md` linking the Windows
   guide, and include everything under GPL-3.0-or-later with the existing
   Luaria MIT notice preserved.

Keep all scripts idempotent and easy to debug. Log commands/output under
`%LOCALAPPDATA%\Auralis\` (or similar) rather than hiding failures.

## Phase 5 — Stop conditions / fallback

Stop and report back with logs if any of these block the WSL path:

- Nightcap 0.7.0 cannot run on WSL2 (GPU/Wayland/loader failure).
- Nightcap 0.7.0 cannot pin Roblox to 2.749.1427.
- Roblox runs but Auralis cannot attach (`ptrace` restriction, process
  detection, shared-memory bridge failure) even with ptrace_scope=0.
- Auralis launches but crashes before the UI or before execution; include the
  full Rust log and what failed.

Do not fall back to native Windows Roblox injection or upgrading Nightcap without a
separate decision.

## Useful facts

- Auralis binaries still use internal `luaria` names/paths (`~/.local/bin/luaria`,
  `~/.config/luaria`, `~/.local/share/luaria`, `~/.cache/luaria`).
- Config/workspace paths: `~/.config/luaria/ui.json`,
  `~/.config/luaria/Workspace/`.
- Release auto-updates use `exonoxic/Auralis` GitHub Releases; source checkouts
  with `origin` + Cargo auto-detect source mode.
- Auralis UI is local HTTP + WebKitGTK; server validates `Host: localhost|127.0.0.1`.
- The pinned versions are non-negotiable for the initial spike because the
  payload offsets are measured for Nightcap 0.7.0 / Roblox 2.749.1427.

## What to report back

- Windows version + WSL version + Ubuntu version
- GPU/Vulkan/OpenGL renderer inside WSL
- Nightcap version and exact Roblox client version achieved
- Phase 3 checklist results with logs/errors
- Whether ptrace/Yama changes were needed
- Any code/config changes made (commit hashes) and remaining blockers

## Ready-to-paste task prompt for the Windows agent

```text
We want to run Auralis on Windows via WSL2/WSLg. Read docs/windows-wsl-plan.md
from https://github.com/exonoxic/Auralis first and execute Phase 0 through
Phase 3 in that document. Keep Nightcap pinned to 0.7.0 and Roblox 2.749.1427,
use a throwaway Roblox account, and do not modify Auralis licensing. Do not
attempt a native Windows Roblox client port or upgrade Nightcap if the WSL path
fails — stop and report logs/blockers. If Phase 3 passes, implement the Phase 4
Windows installer/launcher scripts in a windows/ directory and update the
READMEs. Report the checklist results, versions, commands needed, any code
committed, and remaining issues.
```
