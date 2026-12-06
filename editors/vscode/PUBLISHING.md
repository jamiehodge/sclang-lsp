# Publishing the extension

Pushing a `v*` tag runs `.github/workflows/release.yml`. It builds the server
and one extension package per platform, puts them on a GitHub release with
signed provenance, and then publishes the packages to the
[VS Code Marketplace](https://marketplace.visualstudio.com) and
[Open VSX](https://open-vsx.org), the registry VSCodium, Cursor and other
editors use.

Neither store gets a stored token. Both use *trusted publishing*: the store
trusts one workflow file in this repository, running in one GitHub
environment, and swaps GitHub's short-lived OIDC token for a credential that
expires in minutes. A leaked repository secret cannot publish a release,
because there is no such secret.

Before publishing, each store job checks every package's provenance with
`gh attestation verify`. It must have been built by `release.yml` in this
repository, from the tag being released and its exact commit, on a
GitHub-hosted runner.

The two publish jobs are off until their repository variables are set. Set
each one up once, as below.

## The VS Code Marketplace

1. **Create the publisher.** Sign in at
   [marketplace.visualstudio.com/manage](https://marketplace.visualstudio.com/manage)
   and create the publisher `jamiehodge`, the `publisher` in `package.json`.
   Turn on two-factor authentication for the Microsoft account.
2. **Register the trusted publisher.** On the publisher's page, open
   **Trusted Publishing** and create a policy:

   | | |
   |---|---|
   | Repository owner | `jamiehodge` |
   | Repository | `sclang-lsp` |
   | Workflow | `release.yml` |
   | Environment | `marketplace` |

3. **Protect the environment.** In this repository, under **Settings →
   Environments**, create `marketplace`. Add yourself as a required reviewer.
   Under **Deployment branches and tags**, allow only the tag pattern `v*`.
4. **Switch the job on.** Under **Settings → Secrets and variables →
   Actions → Variables**, add `PUBLISH_MARKETPLACE` with the value `true`.

The next tagged release waits for your approval, then publishes all five
platform packages.

## Open VSX

Open VSX accepts trusted publishing only for an extension that already exists
there, so the first version goes up by hand.

1. **Sign in and claim the namespace.** Sign in at [open-vsx.org](https://open-vsx.org)
   with GitHub and sign the Publisher Agreement. Create an access token, then
   create the namespace:

   ```bash
   pnpm exec ovsx create-namespace jamiehodge -p <token>
   ```

   Claim ownership of it by opening an issue at
   [EclipseFdn/open-vsx.org](https://github.com/EclipseFdn/open-vsx.org/issues),
   so its extensions show as verified.
2. **Publish the first version.** Download the five `.vsix` files from the
   latest GitHub release. Check each one, then publish them together:

   ```bash
   gh attestation verify sclang-lsp-linux-x64.vsix --repo jamiehodge/sclang-lsp
   pnpm exec ovsx publish --packagePath sclang-lsp-*.vsix -p <token>
   ```

   Then **delete the token** in your Open VSX settings. Trusted publishing
   needs none, and a token that still exists can still publish.
3. **Register the trusted publisher.** Under **Settings → Trusted
   Publishers**:

   | | |
   |---|---|
   | Namespace | `jamiehodge` |
   | Provider | GitHub Actions |
   | Organization or user | `jamiehodge` |
   | Repository | `sclang-lsp` |
   | Workflow filename | `release.yml` |
   | Environment | `open-vsx` |

4. **Protect the environment.** Create the GitHub environment `open-vsx`, set
   up as in step 3 for the Marketplace.
5. **Switch the job on.** Add the repository variable `PUBLISH_OPEN_VSX` with
   the value `true`.

## Why the environments matter

Both registrations trust a workflow *file*, not a branch. Anything that can run
`release.yml` in this repository can ask to publish. The environment is the
check on that: a required reviewer means nothing ships without you, and the
`v*` tag rule means a branch can't ship even with your approval.

Turn on **immutable releases** too (**Settings → General → Releases**). The
workflow creates each release as a draft, attaches every file, and then
publishes it. With immutability on, publishing locks the files and the tag,
and GitHub signs the release itself, which `gh release verify` checks.

## Checking a release

```bash
gh release verify v0.14.0 --repo jamiehodge/sclang-lsp
gh attestation verify sclang-lsp-darwin-arm64.vsix --repo jamiehodge/sclang-lsp
```

The server binary inside each archive and each `.vsix` also carries its exact
dependency list, recorded at build time by
[cargo-auditable](https://github.com/rust-secure-code/cargo-auditable). To check
an installed copy against current advisories:

```bash
cargo audit bin "$(command -v sclang-lsp)"
```
