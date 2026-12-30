# Karlsen Desktop v3

Karlsen Desktop runs a **rusty-karlsen full node automatically** and bundles the
**Karlsen Web Wallet**, in one native app for Windows and Linux.
It replaces the old NW.js Karlsen Desktop v2 (Go `karlsend` v2.2.0), which can
no longer sync with the current network.

Written from scratch: a Rust backend on Tauri 2 plus a React UI. No code from
Kaspa NG is used.

## Architecture

```
Karlsen Desktop (Tauri 2)
├─ src-tauri/  Rust backend
│   ├─ node.rs      karlsend sidecar: start, stop, restart with backoff, log capture
│   ├─ chain.rs     deletion of the chain data for a new sync, refused while a node uses it
│   ├─ parse.rs     sync progress, UPnP result and errors from karlsend's log
│   ├─ settings.rs  checked JSON settings → karlsend command line
│   ├─ links.rs     web pages which may be opened in the system browser
│   ├─ update.rs    notice about a newer release (nothing is installed)
│   └─ lib.rs       Tauri commands, tray icon, single instance, shutdown hook
├─ ui/         React frontend
│   ├─ Dashboard    node metrics over wRPC Borsh (127.0.0.1:43110) via the Karlsen WASM SDK
│   ├─ Wallet tab   embedded karlsen-web-wallet (git submodule, served at /wallet/)
│   ├─ Settings     data folder, ports, UPnP, UTXO index, tray, start at login, resync
│   └─ KARLSEND     live node log console
└─ wallet/     git submodule → karlsencoin/karlsen-web-wallet
               (the same code also runs on wallet.karlsencoin.org)
```

The node runs as a **child process**, not in-process, so a node crash never
takes down the UI and the node can be upgraded independently.

## Build

Requirements: Rust stable, Node 20+, Tauri 2 system deps
(Linux: `libwebkit2gtk-4.1-dev libayatana-appindicator3-dev librsvg2-dev`).

```bash
git clone --recursive https://github.com/karlsencoin/karlsen-desktop
cd karlsen-desktop
scripts/fetch-karlsend.sh /path/to/karlsend    # or KARLSEND_URL + KARLSEND_SHA256 of a rusty-karlsen release
scripts/fetch-vcruntime.sh                     # Windows only
KARLSEN_WASM_DIR=/path/to/karlsen-wasm scripts/build-wallet.sh   # SDK, see wallet/README.md
npm --prefix ui ci
cargo install tauri-cli --version "^2" --locked
cd src-tauri && cargo tauri dev                # or: cargo tauri build
```

Tests: `cargo test` in `src-tauri/`, `npm test` in `ui/` and `wallet/`.

The installers of a release are built by `.github/workflows/release.yml` from pinned inputs: the karlsend release
(SHA-256), the commit of the SDK and the commit of the wallet submodule.

## Default ports

| Service | Address |
|---|---|
| gRPC | 127.0.0.1:42110 |
| wRPC Borsh (dashboard + wallet) | 127.0.0.1:43110 |
| P2P | 0.0.0.0:42111 |

## Security notes

- RPC listens on this computer only, unless you change it and confirm that in a system dialog.
- The window can not open other web pages; links go to the system browser if they are on a fixed list.
- Report security issues privately to the Karlsen team rather than in public issues.

## License

ISC
