# Changelog

## Unreleased

- Re-enabled and live-tested all remaining native helpers on Roblox 2.749.1427: `setrawmetatable`, `setreadonly`, `getconstant`, `getupvalue`, `getgc`, `setconstant` and `setupvalue` (measured Closure/Proto/GC/LuaTable offsets for payload 24086).

## 1.1.0

- Relicensed Auralis under the GNU General Public License v3.0 or later (GPL-3.0-or-later). The original Luaria MIT notice is preserved in `LICENSES/Luaria-MIT.txt`; Auralis 1.0.0 remains available under MIT.
- Release archives now include the license and third-party notices.

## 1.0.0

First public Auralis release.

- Auralis branding: new logo, luminous dark-glass UI, refreshed syntax palette and aurora backdrop.
- Automatic updates: GitHub Releases with SHA-256 verification, plus git pull + rebuild mode for source checkouts.
- Rebuilt engine compatibility for Nightcap 0.7.0 / Roblox 2.749.1427: stack-reallocation-safe `luaD_call`, fixed native bridge offsets, selective native helpers.
- Staff application auto-role, role picker, tickets, verification and community bot integration (separate repository/project).

- Luau executor for the Roblox Android x86_64 client in Mocktail: ptrace injection, bytecode translation, calls into the client's real `luau_load` and `luaD_call`.
- Webview UI (editor, scripts library, settings and themes), GTK4 fallback UI and `luaria-cli`.
- Executor API prelude: files, crypt, `request` through a host-to-game channel, metatables, `getgc`, `debug.*` introspection. UNC 58/83.
- Experimental: `debug.setconstant` and `debug.setupvalue` (natives with a GC write barrier, validated offline only).
- Own sUNC suite written from the public contract (`scripts/sunc_own.lua`, 79 tests).
- English documentation with pt-BR translations, issue and PR templates, CI.
