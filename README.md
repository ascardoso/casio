# CZ-101 Studio

A librarian and patch editor for the **Casio CZ-101** (and, with luck, other CZ-series synths),
built with [Tauri 2](https://tauri.app) (Rust backend, plain HTML/JS frontend) and
[midir](https://crates.io/crates/midir) for MIDI.

- Request tone dumps from the synth (presets, internal memory, cartridge, temp area)
- Dump a whole bank of 16 into a local library
- Edit patches with CZ-specific controls (line select, octave, detune, vibrato, waveforms,
  modulation, key follow, and the DCA/DCW/DCO envelopes with end and sustain steps)
- Send patches back to the synth (temp area, internal, or cartridge slots)
- Import tones from `.syx` files (single dumps, whole banks, or files made for sending)
- Library groups (Preset / Internal / Cartridge / others) collapse to save space
- Upload a bank of up to 16 patches into the synth's Internal or Cartridge slots, with read-back verification
- Library auto-saves to disk; backup and import as JSON

> Not affiliated with or endorsed by Casio. "Casio" and "CZ" belong to their owners.

## Status: what has and hasn't been verified

Developed and tested on **macOS** with a **Turtle Beach USB MIDI 1x1** interface and a real CZ-101.

| Area | Status |
|---|---|
| Dump requests, reply capture, SysEx reassembly | Verified on hardware |
| Nibble packing, line blocks, envelope end steps, key follow, vibrato tables | Verified (all 16 presets, repeat dumps identical) |
| Ring modulation, two-wave settings | Verified by ear and by data |
| Noise modulation, detune interpretation | Decoded from the spec; not yet confirmed by ear |
| Encoder: unedited patches re-encode byte-for-byte | Verified (all 16 presets) |
| Edited values accepted by the synth | Tested in software only; check on your own unit first |
| Cartridge reads/writes with a real cartridge | Tested (check connection if it doesn't answer) |
| Second waveform slot with resonance waves 6-8 | Not supported (the bit layout isn't known) |
| Windows / Linux | Untested |

## Safety

Reading from the synth is harmless. **Sending can overwrite stored patches.**

- Sending to the **temp area** stores nothing and is the safe way to audition a sound.
- **Internal** and **Cartridge** targets overwrite the stored patch and ask for confirmation.
- **Presets** are ROM and cannot be written, and the app refuses to try.
- Back up your library (**Backup library...**) before experimenting. Use at your own risk.
- "Verify by reading back" (on by default) re-reads the slot after a send and tells you
  whether it matches.

## Build it

### Prerequisites (macOS)

1. **Xcode Command Line Tools**: `xcode-select --install`
2. **Rust 1.85 or newer** (the project uses the 2024 edition): install from <https://rustup.rs>,
   then `rustup update`
3. **Node.js 18+** and npm

Windows and Linux need the platform packages listed in the
[Tauri prerequisites](https://tauri.app/start/prerequisites/). On Linux, midir also needs the ALSA
development headers (for example `libasound2-dev` on Debian/Ubuntu). Both platforms are untested.

### Run in development

```bash
git clone <your-repo-url> cz101-studio
cd cz101-studio
npm install
npm run tauri dev
```

The first build compiles all the Rust dependencies, so give it a few minutes. Use the window
that opens, not the dev URL in a browser: the page needs the Tauri backend, and in a plain
browser it shows "MIDI unavailable".

### Starting from scratch (no repo to clone)

`npm run tauri dev` only builds and runs an existing project. It does not create one. To make
the project folder yourself, use the Tauri scaffolding tool and then drop in this project's files:

1. Scaffold a project (choose npm and the plain JavaScript / vanilla template when asked):

   ```bash
   npm create tauri-app@latest
   cd <your-project-name>
   npm install
   ```

2. Replace `index.html` with this project's `index.html`, and replace `src-tauri/src/lib.rs`
   with this project's `lib.rs`. The template's `src/` folder (its own `main.js` and styles)
   isn't used by this `index.html`, so you can delete it.
3. Edit `src-tauri/Cargo.toml`: add `tauri-plugin-dialog = "2"` and `midir = "0.11"` to
   `[dependencies]`. This project was built with `edition = "2024"`; if you see build errors
   with the template's edition, set it to match and run `rustup update`.
4. Edit `src-tauri/tauri.conf.json`: set `"withGlobalTauri": true` under `app`.
5. Edit `src-tauri/capabilities/default.json`: add `"dialog:default"` to `permissions`
   (see "Configuration that matters" below).
6. Run `npm run tauri dev`.

What the commands create: `npm install` makes `node_modules/`, and the first `tauri dev` makes
`src-tauri/target/`, `src-tauri/gen/schemas/`, and `Cargo.lock` if it isn't already there.

### Build a macOS app

```bash
npm run tauri build
```

Output (under `src-tauri/target/release/bundle/`):

- `macos/<productName>.app`
- `dmg/<productName>_<version>_<arch>.dmg`

For an Intel + Apple Silicon universal build:

```bash
rustup target add aarch64-apple-darwin x86_64-apple-darwin
npm run tauri build -- --target universal-apple-darwin
```

### Sharing the built app

An unsigned app downloaded from the internet is blocked by Gatekeeper. Recipients can
right-click the app and choose **Open**, or run:

```bash
xattr -dr com.apple.quarantine "/Applications/<productName>.app"
```

For a smooth install you need an Apple Developer ID certificate and notarization. See
[Tauri's macOS signing guide](https://tauri.app/distribute/sign/macos/).

## What to commit

```
index.html                      the whole frontend (single file)
package.json, package-lock.json
vite.config.js (or .ts)         as generated by create-tauri-app
src-tauri/
  Cargo.toml, Cargo.lock
  build.rs
  tauri.conf.json
  capabilities/default.json
  icons/
  src/main.rs
  src/lib.rs
```

Do **not** commit `node_modules/`, `dist/`, or `src-tauri/target/` (see `.gitignore`).

## Configuration that matters

These are easy to lose if someone rebuilds the project from a fresh template.

**`src-tauri/tauri.conf.json`**: the frontend calls the backend through `window.__TAURI__`, so
this must be set:

```json
"app": { "withGlobalTauri": true }
```

**`src-tauri/Cargo.toml`** needs the dialog plugin next to the others:

```toml
tauri-plugin-opener = "2"
tauri-plugin-dialog = "2"
midir = "0.11"
serde = { version = "1", features = ["derive"] }
serde_json = "1"
```

**`src-tauri/capabilities/default.json`** needs `dialog:default`, or the file dialogs are denied:

```json
{
  "$schema": "../gen/schemas/desktop-schema.json",
  "identifier": "default",
  "description": "Capability for the main window",
  "windows": ["main"],
  "permissions": ["core:default", "opener:default", "dialog:default"]
}
```

**App identifier.** `identifier` in `tauri.conf.json` (currently `com.local.casio-cz101-studio`)
decides where the library file lives. Change it to your own reverse-domain name before you
publish. If you change it later, copy `library.json` from the old folder into the new one, or use
Backup and Import. (On first launch after the rename from the old `casio-cz1-studio` name, this
app copies the library over from the old folder automatically.)

## Using it

1. Connect the synth: **CZ MIDI OUT to the interface IN**, **CZ MIDI IN to the interface OUT**.
2. In the app, pick the interface in both dropdowns, **Refresh ports**, then **Connect output**
   and **Connect input**.
3. Pick a program and press **Request tone**, then **Add to library**, or use **Dump bank** to
   pull all 16 slots at once.
4. Edit in the library, then use **Send to** with a destination.

To write a whole bank to the synth, use **Transfer banks > Upload a bank**: pick a library group and a
target (Internal or Cartridge). Groups named Preset, Internal or Cartridge keep their slot numbers.

Already have `.syx` files from other tools? **Import SysEx...** adds every valid CZ tone it finds.

Where things are stored:

- The library is auto-saved as `library.json` in the app data folder (on macOS:
  `~/Library/Application Support/<identifier>/`), with one previous copy as `library.json.bak`.
- **Backup library...** and **Import JSON...** use normal file dialogs.

## Troubleshooting

- **No ports listed:** you're probably looking at the page in a browser, not the Tauri window.
- **No reply from the synth:** check the cable from the CZ's MIDI OUT first (a loose one looks
  exactly like a broken synth). Play a key: if no note shows in the monitor, the input path is
  down. If notes do show, power-cycle the synth in case a transfer got stuck.
- **A second app plays sounds from the synth:** other programs, including Chrome via Web MIDI,
  can listen to the same interface. Close them, or manage Chrome's MIDI permissions at
  `chrome://settings/content/midiDevices`. The editor itself makes no sound.
- **"Command ... not found":** the Rust backend is stale. Stop and restart `npm run tauri dev`.
- **Build error about the 2024 edition:** update Rust (`rustup update`).

## Credits

SysEx layout notes come from community CZ documentation (notably the `docs/sysex.md` in
[ajwills72/cz101](https://github.com/ajwills72/cz101) and the CZ pages on kasploosh.com), checked
against dumps captured from a real CZ-101.

## License

MIT
