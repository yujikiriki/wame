# Contract: GitHub Actions workflows

All jobs: `runs-on: macos-15`; every `uses:` pinned to a 40-hex commit SHA with a `# vX.Y.Z` comment;
every job declares `permissions`; `actions/checkout` with `persist-credentials: false` where nothing is
pushed.

## `ci.yml`

- `on: push` (all branches) and `pull_request`.
- `permissions: contents: read`.
- Steps: checkout; stable toolchain (rustup, preinstalled); install `cargo-deny` at a pinned version;
  `scripts/gate.sh`; `rustup toolchain install 1.89 --profile minimal`; `cargo +1.89 build -p wame
  --locked`.

## `release.yml`

- `on: push: tags: ['v*']`.
- `permissions: contents: write`.
- Steps:
  1. checkout.
  2. Version check: `${GITHUB_REF_NAME#v}` equals the workspace version from `cargo metadata`; else fail
     with both values.
  3. Fail with `MACOS_CERT_P12 secret missing; not publishing` when the secret is empty (FR-021).
  4. `scripts/gate.sh`.
  5. `rustup target add aarch64-apple-darwin x86_64-apple-darwin`.
  6. Temporary keychain: `security create-keychain -p <random>`; `import` the decoded `MACOS_CERT_P12`
     with `MACOS_CERT_PASSWORD` and `-T /usr/bin/codesign`; `set-key-partition-list`; add it to the
     search list.
  7. `scripts/package.sh` (with `DEVELOPER_ID=1`, `INSTALLER_IDENTITY`, `NOTARY_PROFILE` set only when the
     secrets `DEVELOPER_ID_APP_P12`, `DEVELOPER_ID_INSTALLER_P12`, `NOTARY_*` exist; then the Developer ID
     identity is used instead).
  8. `lipo -archs` on both binaries prints `x86_64 arm64` (order-insensitive).
  9. `(cd dist && shasum -a 256 Wame.pkg Wame-<v>.pkg > SHA256SUMS)`.
  10. `gh release create "$GITHUB_REF_NAME" dist/Wame.pkg dist/Wame-<v>.pkg dist/SHA256SUMS --title "Wame <v>" --generate-notes` with `GH_TOKEN: ${{ github.token }}`.
  11. `if: always()`: delete the temporary keychain.

## `pages.yml`

- `on: push` to `master` with `paths: ['site/**']`, and `workflow_dispatch`.
- `permissions: pages: write, id-token: write, contents: read`; `concurrency: pages`.
- Steps: checkout; `actions/configure-pages`; `actions/upload-pages-artifact` with `path: site`;
  `actions/deploy-pages` in an `environment: github-pages` job.

## Secrets (owner sets once)

| Secret | Content |
|---|---|
| `MACOS_CERT_P12` | base64 of the exported `wame Local Signing` identity |
| `MACOS_CERT_PASSWORD` | its export password |
| optional `DEVELOPER_ID_APP_P12`, `DEVELOPER_ID_INSTALLER_P12`, `DEVELOPER_ID_PASSWORD`, `NOTARY_APPLE_ID`, `NOTARY_TEAM_ID`, `NOTARY_PASSWORD` | Developer ID path |

## Fixed download link

`https://github.com/yujikiriki/wame/releases/latest/download/Wame.pkg`
