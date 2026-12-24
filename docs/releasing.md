# Releasing better-code

[release-please](https://github.com/googleapis/release-please) keeps a pull request open with the next release. **Merging that pull request publishes the release**: CI makes the tag, builds the packages and publishes them on GitHub.

The macOS app and the `bcode` command are built by `scripts/package.sh`. The same script runs on a laptop and in CI. Linux and Windows compile in CI but are not released.

## What a release contains

| File | What it is |
| --- | --- |
| `better-code-<version>-macos-universal.dmg` | The app, with a link to Applications. Opens on Apple silicon and Intel. |
| `bcode-<version>-macos-universal.tar.gz` | The `bcode` command alone, with LICENSE and the third-party notices. |
| `SHA256SUMS` | Checksums of the two files above. |

The release notes are the section of `CHANGELOG.md` for the version, which release-please writes from the commits. If the build is not notarized, they also say how to open the app.

## The process

1. **Work reaches `main`** through pull requests, with Conventional Commits. `feat` makes a minor version, `fix` and `perf` a patch, and a `!` or a `BREAKING CHANGE:` footer a major one. The other types neither make a release nor are in its notes.
2. **The release pull request**, `chore(main): release <version>`, is opened or updated by each push to `main`. It changes the version in `Cargo.toml` and `Cargo.lock`, and adds the section to `CHANGELOG.md`. Nobody changes the version by hand. To write the notes better, edit `CHANGELOG.md` in the branch of the pull request just before merging it: a later push to `main` writes it again.
3. **Try it.** The job **macOS package (unsigned)** of the pull request keeps the `.dmg` and the archive for 3 days. Install that one and do the checks of the next section.
4. **Merge it** when CI is green. The workflow `release` runs the checks again, makes the tag and a draft, builds and signs, uploads the files, and publishes. The release is a draft until its files are there, so the app never offers one that cannot be downloaded.

To choose the version, put a footer `Release-As: 2.0.0` in a commit that reaches `main`.

### The token

release-please needs a token of its own: the checks of a pull request that is opened with the token of a workflow do not run. Without it, `release` says so in a warning and opens nothing.

1. On GitHub: Settings, Developer settings, Personal access tokens, **Fine-grained tokens**, Generate new token. Only this repository, with **Contents**, **Issues** and **Pull requests** as Read and write.
2. `gh secret set RELEASE_PLEASE_TOKEN` asks for the value, so it is not in the shell history.
3. Run the last `release` of `main` again, or push something.

It is read in the environment `release-please`. Put the date on which it expires in your calendar.

### Checks before merging

- CI is green in the pull request.
- The `.dmg` opens from Finder after a fresh install and the app starts. If it is not notarized, open it once as the README says.
- With the app: a project with two folders, a session, a delegation, a plan across two repositories, and a memory approved from the Inbox.
- `bcode --version` prints the version. `bcode core status` prints the version of the running core.
- The checksums match (`shasum -a 256 -c SHA256SUMS`).

### If something is wrong

- **The checks fail after the merge:** there is no tag yet. Fix it in `main`. The next push makes the tag and the draft but does not build them: run it for the tag, as below.
- **It fails after the tag:** the draft waits without its files. Run the failed jobs again, or `gh workflow run release.yml --ref v1.2.3`, which builds what the tag has.
- **After publishing:** a published release is never changed by the workflow. Fix it and publish a new version.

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

- `ci.yml` runs on pushes to `main` and on pull requests. Job names (the required checks): **Workflow files** (actionlint, zizmor, shellcheck), **macOS lint** (fmt, clippy), **macOS tests** (the isolated tests), **Linux compile**, **Windows compile**, **Dependencies (cargo-deny)**, **macOS package (unsigned)**. The package job keeps its `.dmg` and archive for 3 days, so a pull request can be tried. In a pull request it is built for Apple silicon only, except in the one of a release.
- `release.yml` runs on pushes to `main`. It opens or updates the release pull request. For the commit of a release, it also calls `ci.yml`, makes the tag and the draft, packages, signs if the secrets are set, and publishes. By hand, it runs for a tag that exists.
- `release-please-config.json` says which files have the version and which commits are in the notes. `.release-please-manifest.json` has the last version: release-please writes it.
- `dependabot.yml` opens update pull requests for the actions (weekly) and for the crates (monthly). `gpui*` is ignored: it is pinned on purpose.

Caches: Swatinem/rust-cache, shared keys per job, saved on `main` only. Incremental compilation is off. Each cache is a few gigabytes at most, well below GitHub's 10 GB per repository.
