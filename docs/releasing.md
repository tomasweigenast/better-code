# Releasing better-code

A release is a tag `v<version>` on `main`. CI builds it, and the release is created as a **draft** on GitHub. Nothing is published until someone reviews the draft and clicks Publish.

The macOS app and the `bcode` command are built by `scripts/package.sh`. The same script runs on a laptop and in CI. Linux and Windows compile in CI but are not released.

## What a release contains

| File | What it is |
| --- | --- |
| `better-code-<version>-macos-universal.dmg` | The app, with a link to Applications. Opens on Apple silicon and Intel. |
| `bcode-<version>-macos-universal.tar.gz` | The `bcode` command alone, with LICENSE and the third-party notices. |
| `SHA256SUMS` | Checksums of the two files above. |

The release notes are the section of `CHANGELOG.md` for the version. If the build is not notarized, they also say how to open the app.

## The process

1. **Version.** Change `version` under `[workspace.package]` in `Cargo.toml`. It is the only place. `CFBundleShortVersionString` is that string; `CFBundleVersion` is its numeric part. A pre-release is `1.0.0-rc.1`.
2. **CHANGELOG.** Add the section `## [<version>] - <date>` (Keep a Changelog format). A pre-release with no section of its own uses the section of its final version, `## [1.0.0]`.
3. **Commit and merge** to `main` through a pull request. Wait for CI to be green.
4. **Checks on your machine**, from the commit that will be tagged:
   ```sh
   cargo fmt --all --check
   cargo clippy --workspace --all-targets --locked -- -D warnings
   scripts/test-isolated.sh
   scripts/package.sh                   # universal; takes a while
   ```
   Then open `target/package/better-code-<version>-macos-universal.dmg`, install the app, and run the checks of the next section with it.
5. **Tag** the commit on `main` and push the tag (an annotated tag):
   ```sh
   git tag -a v1.0.0-rc.1 -m "v1.0.0-rc.1"
   git push origin v1.0.0-rc.1
   ```
   The workflow `release` starts. It checks that the tag is `v` + the version of `Cargo.toml` and that the CHANGELOG has its section. Then it runs the checks of CI, builds and signs, and creates the draft.
6. **Review the draft** on GitHub (Releases). Download the `.dmg` and the archive, compare with `SHA256SUMS` (`shasum -a 256 -c SHA256SUMS`), and read the notes.
7. **Publish** the draft. A version with a suffix (`-rc.1`) is marked as a pre-release automatically.

**Always a release candidate first.** Tag `v1.0.0-rc.1`, install it, and use it for a few days. Then tag `v1.0.0` on the commit that was tested (or a later one, with its own checks). An rc is a normal release: it must pass the same checks.

### Checks before publishing

- The `release` workflow is green, including the checks of CI.
- The `.dmg` opens from Finder after a fresh install and the app starts. If it is not notarized, follow the notes to open it once.
- With the app: a project with two folders, a session, a delegation, a plan across two repositories, and a memory approved from the Inbox.
- `bcode --version` prints the version. `bcode core status` prints the version of the running core.
- The checksums match `SHA256SUMS`.

### If something is wrong

- **Before publishing:** delete the draft, delete the tag on the remote (`git push --delete origin v1.0.0-rc.1`) and locally (`git tag -d`), fix, and tag again. Or run the workflow again for the same tag (Actions, Re-run): the draft is refreshed in place.
- **After publishing:** a published release is never changed by the workflow. Publish a new version (`1.0.0-rc.2`, `1.0.1`).

## Signing and notarization

Without secrets, the build is signed **ad hoc** (`codesign -s -`). Apple's Gatekeeper blocks it the first time, and the release notes explain how to open it (System Settings, Privacy & Security, Open Anyway). Control-click, Open no longer works on macOS 15 and later.

With secrets, the build is signed with a **Developer ID Application** certificate, with the hardened runtime and a secure timestamp, notarized by Apple (`notarytool`), and stapled to the app and the `.dmg`. Then Gatekeeper opens it without warnings.

Signing is inside out: `bcode`, then `better-code`, then the bundle. Never `--deep`. Entitlements: none. The hardened runtime needs none of the exceptions for this app: Metal needs no JIT or unsigned memory, the app loads only system libraries (`verify-package.sh` checks that), it does not use the camera, microphone or Apple Events, and the `claude` and `git` processes it starts run with their own signatures. `scripts/package.sh` refuses a Developer ID signature without notarization, because Gatekeeper rejects it.

### Secrets

Set them in the repository (Settings, Secrets and variables, Actions). The workflow reads them in the `release` environment, so you may create that environment too (Settings, Environments, New, `release`) and add yourself as a required reviewer: then each release waits for your approval.

| Secret | What it is |
| --- | --- |
| `MACOS_CERTIFICATE_P12` | The Developer ID Application certificate and its private key, as a `.p12` file, encoded in base64. |
| `MACOS_CERTIFICATE_PASSWORD` | The password you chose when you exported the `.p12`. |
| `APP_STORE_CONNECT_KEY_P8` | The App Store Connect API key, the `.p8` file, encoded in base64. |
| `APP_STORE_CONNECT_KEY_ID` | The key ID: 10 characters, shown in the list of keys. |
| `APP_STORE_CONNECT_ISSUER_ID` | The issuer ID: a UUID, shown at the top of the keys page. |

The signing identity is read from the certificate; it is not a secret.

Set all five or none. With only the certificate, the workflow fails on purpose: the app would be signed and still blocked.

#### Getting the Developer ID certificate (once)

You need a paid Apple Developer Program membership, and the Account Holder or an Admin role.

1. On your Mac, open **Keychain Access**. Menu: Keychain Access, Certificate Assistant, Request a Certificate From a Certificate Authority. Enter your email and name, choose "Saved to disk", and save `CertificateSigningRequest.certSigningRequest`. Keep it only until step 3.
2. Go to developer.apple.com, Account, Certificates, Identifiers & Profiles, Certificates, `+`. Choose **Developer ID Application** (not "Developer ID Installer", not "Apple Development"). Upload the request and download the `.cer`. Double-click it to add it to your login keychain.
3. In Keychain Access, category **My Certificates**, find "Developer ID Application: <your name> (<team>)". Expand it to see its private key. Select the certificate (with the key), right-click, **Export**, format Personal Information Exchange (.p12), and choose a password. Store the password in your password manager.
4. Check it: `security find-identity -v -p codesigning` must list the `Developer ID Application` identity.

The certificate is valid for five years. Put the expiry date in your calendar.

#### Getting the App Store Connect API key (once)

We use an API key and not an app-specific password: it is not tied to a person's Apple ID or its two-factor code, it can be revoked without changing the password of the account, and it can only do what its role allows.

1. In App Store Connect, go to **Users and Access**, then the **Integrations** tab, then **App Store Connect API**, then **Team Keys**. (Some accounts show it as **Keys**.)
2. Press `+`, give it a name such as `better-code release`, and choose the role **Developer**. Notarization needs no more than that.
3. Note the **Issuer ID** at the top of the page and the **Key ID** in the new row. Download the `.p8` file. Apple lets you download it only once: keep it in your password manager.

#### Setting the secrets without the shell history

Never paste a secret into a command line: it stays in the shell history. `gh secret set` reads the value from a file or a prompt:

```sh
# The .p12 and the .p8 as base64 files, made next to the originals.
base64 -i developer-id.p12 -o developer-id.p12.b64
base64 -i AuthKey_ABC123DEFG.p8 -o AuthKey.p8.b64

gh secret set MACOS_CERTIFICATE_P12 < developer-id.p12.b64
gh secret set MACOS_CERTIFICATE_PASSWORD        # asks for the value, no echo
gh secret set APP_STORE_CONNECT_KEY_P8 < AuthKey.p8.b64
gh secret set APP_STORE_CONNECT_KEY_ID          # asks for the value
gh secret set APP_STORE_CONNECT_ISSUER_ID       # asks for the value

# Then remove the files: they are copies of the secrets.
rm -P developer-id.p12 developer-id.p12.b64 AuthKey.p8.b64 AuthKey_ABC123DEFG.p8
gh secret list
```

To sign a build on your Mac, export the same values in a shell that you do not keep: `BC_SIGN_IDENTITY="Developer ID Application: ..." APP_STORE_CONNECT_KEY_P8="$(base64 -i AuthKey.p8)" APP_STORE_CONNECT_KEY_ID=... APP_STORE_CONNECT_ISSUER_ID=... scripts/package.sh`. Better: run the command with the values read from your password manager.

`scripts/signing-keychain.sh` puts the certificate in a temporary keychain and deletes it at the end of the job. The password is passed to `security import` as an argument for a moment, which is visible to other users of the same machine; the runner is only ours.

## Build details

- `MACOSX_DEPLOYMENT_TARGET=13.0`, the same as `LSMinimumSystemVersion`. `verify-package.sh` checks it with `vtool`.
- `RUSTFLAGS` remaps the paths of the build machine, so the binaries do not contain the home folder. `verify-package.sh` checks that.
- The `driver` feature (the scripted UI) is never in a release.
- `Info.plist` (`assets/macos/Info.plist`): the usage descriptions are for Desktop, Documents, Downloads and external drives, where the projects live and the Claude sessions work; macOS shows them the first time. No camera, microphone or Apple Events text is needed.
- Third-party notices: `about.toml` and `about.hbs` (cargo-about), for the crates compiled for macOS, plus the Lucide icons and SQLite, which are not crates. They are in the app (`Contents/Resources`) and in the archive.
- The icon is `assets/icon/AppIcon.icns`. Another icon for a test build: `BC_ICON=/path/AppIcon.icns scripts/package.sh`.

## The workflows

- `ci.yml` runs on pushes to `main` and `native` and on pull requests. Job names (the required checks): **Workflow files** (actionlint, zizmor, shellcheck), **macOS tests** (fmt, clippy, the isolated tests), **Linux compile**, **Windows compile**, **Dependencies (cargo-deny)**, **macOS package (unsigned)**. The package job keeps its `.dmg` and archive for 3 days, so a pull request can be tried.
- `release.yml` runs on tags `v*`. It calls `ci.yml`, then packages, signs if the secrets are set, and creates the draft. Running it again for the same tag refreshes the draft; a published release is not touched.
- `dependabot.yml` opens update pull requests for the actions (weekly) and for the crates (monthly). `gpui*` is ignored: it is pinned on purpose.

Caches: Swatinem/rust-cache, shared keys per job, saved on `main` only. Incremental compilation is off. Each cache is a few gigabytes at most, well below GitHub's 10 GB per repository.
