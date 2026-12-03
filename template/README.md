# Alpaca Music Source Plugin Template

A minimal, working Rust plugin for [Alpaca](https://github.com/mattijsf/alpaca) that passes the full [`alpaca-sources-conformance`](../conformance) suite.

## Quick start

1. Copy this `template/` folder into a new repository.
2. In `Cargo.toml`, point `alpaca-sources` and `alpaca-sources-conformance` to `https://github.com/mattijsf/alpaca-sources` (see the comments in `Cargo.toml`), and rename the package.
3. In `src/lib.rs`, change `ID` and `NAME` and replace the sample catalog with calls to your music service:
   - Return `Sound::Stream(StreamAddress { url, headers, extension, sought })` if your service serves audio over HTTP (Alpaca handles decoding and HTTP `Range` seeking).
   - Return `Sound::Pcm(Box<dyn Read + Send>)` if your source decodes stereo 16-bit 44.1 kHz PCM itself.
   - Implement `account`, `sign_in_fields` + `sign_in_with` (for server/user/password forms) or `sign_in` (for browser / device-code flows), and `sign_out` if your service requires authentication.
4. Run the conformance suite:

```sh
cargo test --release
```

## Installing in Alpaca

Build the release binary and place it beside `source.txt` in a subfolder of Alpaca's `Sources` directory:

- **macOS**: `~/Library/Application Support/Alpaca/Sources/<your-source>/`
- **Windows**: `%APPDATA%\Alpaca\Sources\<your-source>\`
- **Linux**: `~/.local/share/Alpaca/Sources/<your-source>/`

`source.txt` uses tab-separated fields:

```text
name	Example Source
kind	plugin
api	1.2
run	alpaca-source-template
```

Restart Alpaca (or open Preferences → Sources) and your source will appear automatically.
