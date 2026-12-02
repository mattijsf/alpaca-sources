# Alpaca sources

Music sources for [Alpaca](https://github.com/mattijsf/alpaca): the contract a source answers to, and the checks every source passes.

A source lists what it has, a page at a time, and hands over a track's sound. The player owns the queue, the playlist and the Media Library; a source only answers what it is asked.

## Crates

| Crate | Folder | What it is |
|---|---|---|
| `alpaca-sources` | `contract/` | The contract: the questions (`Question`), the answers (`Answer`, `Track`, `Group`), accounts, settings, and what the player needs of a source (`MusicSource`). With the `program` feature, the desktop's transport: a source that is a program. |

## A source as a program

On the desktop a source can be a program in a folder of Alpaca's `Sources` folder, with a `source.txt` beside it. `contract/src/program.rs` describes the commands it answers, and `contract/examples/tones` is a whole source in one Python file.

## Using it

Alpaca and every source depend on this repository by tag or revision:

```toml
alpaca-sources = { git = "https://github.com/mattijsf/alpaca-sources", tag = "v0.1.0" }
```

## Checks

`tools/gate.sh` runs formatting, lints, docs and tests.

## License

GPL-3.0-or-later. See [LICENSE](LICENSE).
