# Alpaca sources

Music sources for [Alpaca](https://github.com/mattijsf/alpaca): the contract a source answers to, and the checks every source passes.

A source lists what it has, a page at a time, and hands over a track's sound. The player owns the queue, the playlist and the Media Library; a source only answers what it is asked.

## Crates

| Crate | Folder | What it is |
|---|---|---|
| `alpaca-sources` | `contract/` | The contract: the questions (`Question`), the answers (`Answer`, `Track`, `Group`), accounts, settings, what the player needs of a source (`MusicSource`), and the frames a source that stays running is asked in (`wire`). With the `program` feature, the desktop's transports: a plugin (`plugin`) and a program started for each question (`program`). |
| `alpaca-sources-conformance` | `conformance/` | The checks every source passes, run from its own tests: lists end, ids are asked back, the stamp is stable, sound starts where asked, a signed-out source lists nothing. |
| `alpaca-sources-plugin-tests` | `plugin-tests/` | A plugin made for tests, asked as the player asks it. Not for use elsewhere. |
| `alpaca-source-subsonic` | `subsonic/` | Subsonic and OpenSubsonic music source using token authentication and HTTP stream addresses. |
| `alpaca-source-jellyfin` | `jellyfin/` | Jellyfin music source using `MediaBrowser` token authentication and HTTP stream addresses. |
| `alpaca-source-plex` | `plex/` | Plex music source using plex.tv PIN linking, server discovery, and HTTP stream addresses. |
| `alpaca-sources-builtin` | `builtin/` | Feature-gated catalog of sources built into Alpaca so player code stays party-agnostic. |
| `alpaca-source-template` | `template/` | Starter template for writing a third-party Alpaca music source plugin in Rust. |

## A source on the desktop

On the desktop a source is a program in a folder of Alpaca's `Sources` folder, with a `source.txt` beside it:

```text
name	What it is called
kind	plugin
api	1.1
run	the-program	any	arguments
```

With `kind plugin` the program is a plugin: Alpaca starts it the first time it is asked anything and keeps it running, asking in frames over its standard input and output. A plugin written in Rust hands its `MusicSource` to `alpaca_sources::plugin::serve` in its `main`; `contract/src/wire.rs` describes the frames for any other language. A question to a plugin costs tens of microseconds; starting a program costs milliseconds before it does anything.

The program in `run` is looked for in the source's folder first, also with `.exe` after it on Windows, so the same `source.txt` serves every system.

Without `kind plugin` the program is started for each question, as `contract/src/program.rs` describes, and `contract/examples/tones` is such a source in one Python file.

## Using it

Alpaca and every source depend on this repository by tag or revision:

```toml
[dependencies]
alpaca-sources = { git = "https://github.com/mattijsf/alpaca-sources", tag = "v0.1.0" }

[dev-dependencies]
alpaca-sources-conformance = { git = "https://github.com/mattijsf/alpaca-sources", tag = "v0.1.0" }
```

The contract has a version (`VERSION`): a source of another major version is not asked at all, and a newer minor version only adds what an older side may leave out. A source answers a question it does not know with `unknown`.

## Checks

`tools/gate.sh` runs formatting, lints, docs and tests.

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).
