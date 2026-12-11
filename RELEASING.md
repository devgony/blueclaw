# Releasing blueclaw

A release takes two actions: start the **Prepare release** workflow, then merge
the pull request it opens. The rest is automated.

```mermaid
flowchart LR
  A[Run Prepare release<br>major / minor / patch] --> B[Pull request<br>Release vX.Y.Z]
  B --> C[Write the notes<br>in the pull request]
  C --> D[Merge]
  D --> E[GitHub release<br>macOS + Windows builds]
  E --> F[Homebrew cask]
  E --> G[winget manifest]
  E --> H[Nix flake at the tag]
```

## Cutting a release

1. Open **Actions → Prepare release → Run workflow** and choose the part of the
   version to raise: `major`, `minor` (the default) or `patch`. From 0.3.1 they
   give 1.0.0, 0.4.0 and 0.3.2. From a terminal:

   ```sh
   gh workflow run prepare-release.yml -f bump=minor
   ```

2. The workflow opens a pull request named **Release vX.Y.Z**. It raises the
   version in `Cargo.toml` and `Cargo.lock` and adds
   `release-notes/vX.Y.Z.md`: a template, ending with the commits since the
   previous release as raw material.

3. Write the notes in that file, on the pull request's branch; the pull request
   links to the editor. HTML comments are dropped when the notes are published,
   and so is a section left empty.

4. Merge the pull request. The **Release** workflow then

   - builds `blueclaw-X.Y.Z-macos-universal.zip` and
     `blueclaw-X.Y.Z-windows-x64-setup.exe`;
   - tags `vX.Y.Z` and publishes a GitHub release with both files and your
     notes;
   - pushes the new cask to
     [devgony/homebrew-tap](https://github.com/devgony/homebrew-tap);
   - opens a pull request with the new manifest at
     [microsoft/winget-pkgs](https://github.com/microsoft/winget-pkgs);
   - builds the Nix flake at the new tag, the way `nix run
     github:devgony/blueclaw/vX.Y.Z` does.

To call a release off, close the pull request and delete its branch.

## When something goes wrong

The Release workflow runs when a `release-notes/v*.md` file changes on `main`,
and publishes the version in `Cargo.toml` if that version has notes and no tag
yet.

- **The notes were merged unedited.** The run fails in its first job, before
  anything is built or published. Write the notes on `main`; that push starts
  the release again.
- **A later job failed**, for example the push to the tap. Use **Re-run failed
  jobs** on the run. The jobs that succeeded, the GitHub release among them,
  are not repeated.
- **A channel was skipped.** A missing secret does not fail the release: the
  job prints a warning, shown on the run's summary page, and the other channels
  go on.
- **The notes of a published version need a correction.** Edit the release on
  GitHub. Changing the file has no effect once the tag exists.
- **A `vX.Y.Z` tag was pushed by hand.** Do not: the workflow tags the commit
  it built, and a tag that already exists counts as that version being
  released. Delete the tag and push the notes again.

## Rehearsal

**Actions → Release → Run workflow** builds what a release would build, both
archives, the cask and the flake, and publishes nothing. The archives and the
rendered cask are attached to the run.

The archives of a release are installed and started on the runners before
anything is published: the cask from a local tap, the Windows installer
silently. CI does the same on pushes to `main` and on pull requests.

## Channels

| Channel        | Users run                                   | Updated by                                                                                       | Needs                                                    |
| -------------- | ------------------------------------------- | ------------------------------------------------------------------------------------------------ | -------------------------------------------------------- |
| GitHub release | a download                                  | `gh release create` with the notes                                                               | nothing                                                  |
| Homebrew       | `brew install --cask devgony/tap/blueclaw`  | `packaging/cask.sh` fills `packaging/homebrew/blueclaw.rb`; the result is pushed to the tap       | the `HOMEBREW_TAP_DEPLOY_KEY` secret                     |
| winget         | `winget install devgony.blueclaw`           | [winget-releaser](https://github.com/vedantmgoyal9/winget-releaser) opens a pull request upstream | the `WINGET_TOKEN` secret, a fork, a first manual version |
| Nix            | `nix run github:devgony/blueclaw`           | `flake.nix` in this repository; the tag is the release                                           | nothing                                                  |

A winget version becomes installable once Microsoft's validation has passed and
a moderator has merged the pull request, which is outside this repository's
control.

The builds carry no developer signature: the macOS app is signed ad hoc and is
not notarized, the Windows installer is not signed. On macOS the cask clears
the quarantine flag and the README tells people who download the archive how
to; on Windows
SmartScreen asks for confirmation. Signing needs an Apple Developer ID and a
Windows code-signing certificate, and `packaging/dist.sh` is where it would go.

## One-time setup

### Repository

**Settings → Actions → General → Workflow permissions → Allow GitHub Actions to
create and approve pull requests** has to be on, or Prepare release cannot open
its pull request:

```sh
gh api -X PUT repos/devgony/blueclaw/actions/permissions/workflow \
  -f default_workflow_permissions=read -F can_approve_pull_request_reviews=true
```

### Homebrew tap

The release pushes to `devgony/homebrew-tap` with a deploy key: its public half
is a deploy key with write access on the tap, its private half the
`HOMEBREW_TAP_DEPLOY_KEY` secret here. To replace it:

```sh
ssh-keygen -t ed25519 -N "" -C "blueclaw release" -f tap-key
gh repo deploy-key add tap-key.pub --repo devgony/homebrew-tap --allow-write --title "blueclaw release"
gh secret set HOMEBREW_TAP_DEPLOY_KEY --repo devgony/blueclaw < tap-key
rm tap-key tap-key.pub
```

Then delete the old deploy key in the tap's settings.

### winget

winget-releaser updates a package that is already in winget; it cannot add one.
Until the steps below are done, the winget job of a release only prints a
warning.

1. Fork [microsoft/winget-pkgs](https://github.com/microsoft/winget-pkgs) to
   the `devgony` account:

   ```sh
   gh repo fork microsoft/winget-pkgs --clone=false
   ```

2. Create a classic personal access token with the `public_repo` scope and
   store it as the `WINGET_TOKEN` secret:

   ```sh
   gh secret set WINGET_TOKEN --repo devgony/blueclaw
   ```

3. After the first GitHub release, submit its manifest by hand with
   [komac](https://github.com/russellbanks/Komac), which asks for the package's
   description and opens the pull request:

   ```sh
   komac new devgony.blueclaw --version X.Y.Z \
     --urls https://github.com/devgony/blueclaw/releases/download/vX.Y.Z/blueclaw-X.Y.Z-windows-x64-setup.exe
   ```

Once that pull request is merged, later releases are submitted automatically.

## Where it lives

| File                                    | Role                                                             |
| --------------------------------------- | ---------------------------------------------------------------- |
| `.github/workflows/prepare-release.yml` | Opens the release pull request                                   |
| `.github/workflows/release.yml`         | Publishes when the notes land on `main`; rehearses when run by hand |
| `.github/workflows/package.yml`         | Builds the archives, for CI and for a release                    |
| `packaging/prepare-release.sh`          | Raises the version and drafts the notes                          |
| `packaging/release-notes.sh`            | Turns the notes file into what is published                      |
| `packaging/dist.sh`                     | Builds the archive of the platform it runs on                    |
| `packaging/cask.sh`                     | Renders the Homebrew cask of a version                           |
| `release-notes/TEMPLATE.md`             | What a release's notes start from                                |
