# Releasing NEONCAP

## Cut a release
1. Bump `version` in `package.json`, `src-tauri/Cargo.toml` and `src-tauri/tauri.conf.json`.
2. Commit and push.
3. Run `git tag vX.Y.Z` and then `git push origin vX.Y.Z`.

The **Release** workflow then:
- creates the GitHub Release;
- builds the **Windows** installer (`NEONCAP_X.Y.Z_x64-setup.exe`) and the **macOS** disk image (`NEONCAP_X.Y.Z_aarch64.dmg`, Apple Silicon);
- attaches both to the release.

To test the builds without releasing, run the workflow manually (*Actions › Release › Run workflow*) with the tag field empty. The installers then appear as downloadable workflow artifacts.

## macOS signing and notarization (one-time setup)
Without these secrets the DMG is **ad-hoc signed**. It still works, but on first launch users must right-click the app › **Open**, or on macOS 15+ use System Settings › Privacy & Security › **Open Anyway**.

To ship a signed, notarized DMG that opens normally, add these **repository secrets** (*Settings › Secrets and variables › Actions › New repository secret*):

| Secret | What it is | How to get it |
|---|---|---|
| `APPLE_CERTIFICATE` | Your **Developer ID Application** certificate as a base64 `.p12` file | In Keychain Access, right-click the certificate › Export › `.p12`, then run `base64 -i cert.p12 \| pbcopy` |
| `APPLE_CERTIFICATE_PASSWORD` | The password you set when exporting the `.p12` | |
| `APPLE_SIGNING_IDENTITY` | The certificate's full name, e.g. `Developer ID Application: Your Name (TEAMID1234)` | `security find-identity -v -p codesigning` |
| `APPLE_ID` | Your Apple ID email | |
| `APPLE_PASSWORD` | An **app-specific password** (not your Apple ID password) | appleid.apple.com › Sign-In and Security › App-Specific Passwords |
| `APPLE_TEAM_ID` | Your 10-character Team ID | developer.apple.com › Account › Membership details |

No Developer ID certificate yet? Create one at developer.apple.com › Certificates › **+** › *Developer ID Application*, using a certificate signing request from Keychain Access (Certificate Assistant › Request a Certificate From a Certificate Authority).

After adding the secrets, re-run the workflow for an existing tag (*Run workflow*, enter the tag) and it will replace that release's DMG with a signed, notarized one.
