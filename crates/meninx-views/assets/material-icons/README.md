# Material Icon Theme

File and folder icons of the explorer, changes list and detail views (`src/icons.rs`).

- Source: npm package `material-icon-theme` 5.41.0 (github.com/material-extensions/vscode-material-icon-theme), MIT (`LICENSE`).
- `icons/`: the package's `icons/*.svg`, unmodified. `material-icons.json`: the package's `dist/material-icons.json`, unmodified.
- `build.rs` turns the manifest into lookup tables; only the dark-theme maps are used (no `light` / `highContrast`).

Update: `npm pack material-icon-theme`, unpack, replace `icons/` and `material-icons.json` (and `LICENSE`), bump the version here.
