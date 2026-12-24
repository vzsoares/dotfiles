# Wiki Index

## Architecture
- [[overview]] — Project purpose, repo layout, linking model, key components
- [[release-tooling]] — zen-release design: orchestrator phases, config tiers, resumable state
- [[decision-inbox]] — zen-inbox (Rust): SQLite decision inbox, batched delivery, watch panel with tmux talk
- [[agent-telemetry]] — zen-telemetry: Go hook logging agent tool calls to zen-flow.db, transcript import, weekly time-sink report
- [[harness-routing]] — provider-neutral routing, Nanduti dispatch and weekly model review
- [[agent-roles]] — zen-role: per-role Claude Code config (roles.json, role-<name> env profiles, the claude shim), overlay mode, reverting a cut
- [[pi-vim-mode]] — vim NORMAL/INSERT modes in pi's prompt editor: pure core, controller, public-API-only Editor adapter
- [[agent-rotation]] — zen-rotate: chief and the orchestrator restart in place every 6 h from their own handoff note; the cycle, guards, live probe
- [[limit-switch]] — `resume.limit_switch` (off): move a session a Claude limit stopped to Codex with `zen-resume-watch switch`, never both switched and resumed
- [[zen-rust-rest]] — phase 7 of the Rust port: zen wrapup, doc, env, ytdl, pgp, cava, cockpit as opt-in subcommands over the same helpers; zen-env through the aws CLI
- [[zen-report-oneshots]] — zen-report at/list/cancel: dated one-shot messages to a session stored on disk, delivered by the per-minute launchd tick (late, expiry, chief fallback); recurring jobs spawn routine sessions with a one-use note grant
- [[night-shift]] — agents work the board until the morning: zen-night, the skill, the rounds and the night report
- [[npm-registry-guard]] — aws wrapper scoping CodeArtifact npm logins to @approva, the npmrc cleaner, per-server NPM_CONFIG_REGISTRY for agent npx

## Manjaro i3
- [[fresh-install]] — Step-by-step bring-up on a new Manjaro i3 machine
- [[audio-pipewire-spotify]] — PipeWire/WirePlumber audio backend fix (Spotify "can't play this right now")
- [[chrome-portal-file-picker-hidpi]] — Oversized/blank Chrome file picker fix (portal HiDPI scaling via environment.d)
- [[dark-mode-gtk-apps]] — Enable dark mode for GTK/GNOME apps on i3 via gsettings color-scheme
- [[color-emoji-fonts]] — Color emoji in Notion/browsers via noto-fonts-emoji + fontconfig vendor-name aliases
