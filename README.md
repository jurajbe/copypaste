# CopyPaste

Clipboard history for macOS 13 and later. The last 20 texts and images, one shortcut away.

## Install

Needs [Rust](https://rustup.rs) and Apple's command line tools (`xcode-select --install`).

```bash
./build.sh --install
```

Pasting for you needs a permission. If macOS doesn't ask, choose **Allow Pasting…** from the menu bar
icon to open the right page of System Settings → Privacy & Security, and add CopyPaste with **+**:

- **Before macOS 27.3**, under Accessibility.
- **macOS 27.3 and later**, under System & App Protection Override. *Choose Apps* limits it to the apps
  you pick, and macOS may ask again for each of them. *Override System Protections* works everywhere,
  but also lets CopyPaste do far more than press ⌘V.

Without it, picking an entry still copies it, and you press ⌘V yourself.

Unless you sign with your own certificate (`CODESIGN_IDENTITY`), a rebuild counts as a new app: remove
the old entry from the list and add it again.

On recent macOS versions, also choose to always allow it if you're asked about pasting from other apps.

## Use

| Key | Action |
| --- | --- |
| ⌃⌘V | Open or close the history |
| ↑ ↓ then ↩, or a click | Paste an entry |
| 1–9 | Paste that entry (⌘1–9 while searching) |
| Typing | Search |
| ⌘⌫ | Delete the selected entry |
| esc | Close |

Change the shortcut, start at login, or clear the history from the menu bar icon.

## What is kept

- Text (without formatting) and images, up to 200 MB in total. Copied files are ignored.
- Only in memory. Quitting, logging out or restarting erases it. The only thing saved is the shortcut.

## Passwords

A password shows as dots, and 30 seconds after you copied it, it is removed from the history and
from the clipboard. A copy counts as a password if any of these is true:

1. The password manager tagged it as secret. Most desktop apps do this; browser extensions usually can't.
2. It came from the Proton Pass popup in Chrome, Brave or another Chromium browser.
3. It looks like one: random characters, API keys, tokens, private keys.

Separately, when a password manager blanks the clipboard, the entry it was clearing is forgotten too.
Proton Pass does this after 15 seconds, 1 minute or 2 minutes, set in the extension's settings.

A simple password such as `sunshine`, copied from somewhere that doesn't tag it, can't be recognised
and stays like any other text. Delete it with ⌘⌫.

## Development

`src/lib.rs` and its modules hold all the rules and run anywhere: `cargo test`. `src/mac` is the app
itself. From another system, `cargo check --target aarch64-apple-darwin` type-checks it.
