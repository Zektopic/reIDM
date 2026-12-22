# Contributing to reIDM

Bug reports, translations, documentation and code are all welcome.

**Found a security problem?** Don't open an issue. Report it privately: [SECURITY.md](SECURITY.md).

## Reporting a bug

1. Look in [Troubleshooting](docs/TROUBLESHOOTING.md) and the [common questions](docs/FAQ.md).
2. Check that you have the newest version: *Help › Check for updates*.
3. Open an [issue](https://github.com/Zektopic/reIDM/issues/new/choose) and fill in the form.

Say what you did, what you expected and what happened. The best report is one we can repeat: an address
anyone can download from is worth more than a long description. **Never attach** `downloads.json`,
`settings.json` or `api-token`: they hold cookies, passwords and keys.

## Asking for a feature

Say what you are trying to do, not only the button you want. The
[comparison with other download managers](docs/reviews/2026-12/other-download-managers.md) says why some
things aren't there yet.

## Translations

The window's texts are in `crates/reidm-gui/i18n/<language>.json`: the English text on the left, the
translation on the right. You can edit the file on GitHub, without building anything.

- Keep `{name}` and other words in braces as they are.
- Keep `…` at the end when the English has one. It means that a dialog follows.
- Keep the same number of `\n`.
- Short beats exact: these are menus and buttons.

A new language also needs a line in `LANGUAGES` and in `catalog()`, both in `crates/reidm-gui/src/i18n.rs`.
`cargo test -p reidm-gui i18n` says what is missing. Languages written from right to left can't be offered
yet: the window can't be laid out that way.

## Documentation

The guides are in `docs/`. Short sentences, plain words, no marketing. Use the names that are on the
screen. If you change what the program does, change the guide in the same pull request.

## Code

[docs/BUILDING.md](docs/BUILDING.md) has what to install, and
[docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) how the parts fit together.

```sh
cargo test --workspace --locked
cargo clippy --workspace --all-targets --locked -- -D warnings
```

Both must pass; they run again on Linux, Windows and macOS for each pull request. Depending on what you
change, run more:

| You changed | Also run |
|---|---|
| the browser extension, or how it hands downloads over | `xvfb-run -a node tools/capture-test.mjs` |
| the Firefox build | `node tools/build-firefox-extension.mjs --self-test` |
| the API or the command line | `node tools/api-test.mjs` (Linux), and update docs/API.md or docs/CLI.md |
| the guides | `node tools/check-docs.mjs` |
| how files are downloaded or saved | `node tools/profile-test.mjs` (Linux) |

Four rules matter more than the rest:

1. **Never lose a download.** Resume rather than restart. Refuse rather than join two different files. A
   change to the engine comes with a test that shows this.
2. **Somebody always downloads the file.** If reIDM can't take it, the browser keeps it.
3. **Simple first.** A new option goes under *Advanced* unless most people need it.
4. **Say what to do.** An error message says what happened, and what the user can do about it.

[AGENTS.md](AGENTS.md) has the rest: the layout, every test tool and the traps already met.

## Pull requests

- One change per pull request. For anything large, open an issue first, so no work is wasted.
- Say what you changed, why, and how you tried it. For the window, add a picture.
- Add a line to `CHANGELOG.md` if a user would notice the change, and an entry in `docs/DEVLOG.md` if you
  had to choose between ways of doing it.

## Licence

reIDM is under the [MIT license](LICENSE), and so is what you contribute. Don't copy code from programs
under the GPL, Mister Download Manager among them. Describing what such a program does is fine.
