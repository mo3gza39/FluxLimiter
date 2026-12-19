# Contributing to FluxLimiter

Thanks for taking the time to help.

## Reporting a bug

Open an [issue](https://github.com/mo3gza39/FluxLimiter/issues/new/choose) with the bug form. Include:

- the FluxLimiter version (Options > About) and your Windows version,
- whether the app ran as administrator,
- what you did, what you expected, and what happened,
- a screenshot if the problem is visible.

Please remove personal details (user names in paths, network names) from screenshots and logs.

## Suggesting a feature

Use the feature form and describe the problem you want solved before the solution you have in mind.

## Pull requests

1. Fork the repository and branch from `main`.
2. Keep each pull request to one change.
3. Run the checks before you push:
   ```bat
   cargo clippy --release --all-targets -- -D warnings
   cargo test --release
   ```
   Match the style of the code around your change, and leave unrelated code as it is.
4. Add an entry under **Unreleased** in [CHANGELOG.md](CHANGELOG.md) for anything a user would notice.

### Ground rules

- **Measured values only.** The app never displays an estimate as if it were a measurement. If a number cannot be measured, the UI says so. (The idle background animation's numbers are the one exception: they are decoration, have no units, never sit next to real data, and Options › Appearance says so.)
- **Fail safe.** Anything that touches the network path must leave traffic flowing normally when it stops or crashes.
- **Windows first.** The app targets Windows 10 and 11. The library part (`src/lib.rs` and the modules it declares without `#[cfg(windows)]`) must still build and pass `cargo test --lib` on Linux and macOS, so keep Windows API calls behind `#[cfg(windows)]`. CI runs `cargo clippy -- -D warnings`, `cargo test` and `cargo build`, all with `--locked`, on Windows.

## License

By contributing, you agree that your contributions are licensed under the [MIT License](LICENSE).
