# Plugins: the store (marketplace)

Status: design decided 2026-12-20 (§16). M1 and M2 are built; §15 says what
each step delivers and what M2 left for later. It is phase P5 of
[design.md](design.md) §15 and follows its rule: **the marketplace adds a
source, not a format.** Manifest, content hash, consent fingerprint, access
growth, lockfile and the install pipeline stay as they are; this page adds a
catalog, a store, a review process and the services behind them. Open
decisions are listed in §16, with what is still open.

## 1. Goals

1. **One store, two places.** The same store opens inside SOCode (drawn
   by GPUI) and at `socode.dev/plugins`, both from one signed catalog, and
   shows new plugins, updates, counts, ratings and curation without a SOCode
   release.
2. **One click to install**, and a second click only when a plugin asks for
   more than colors: the access screen, in words a person reads.
3. **Declared or denied.** A plugin uses only what its manifest declares
   (Chrome's `permissions`, Android's manifest, iOS purpose strings). The
   store shows exactly that list, with the author's reason for each item.
4. **Two shelves, one review.** *Official* plugins (written by the SOCode
   team) and *Community* plugins (anyone, reviewed and approved before they
   are listed, like n8n's verified community nodes and Raycast's store), both
   public repositories in the `socodehq` GitHub organization.
5. **Still open.** A plugin can come from a local folder, a development
   folder or any Git URL, outside the store, labelled "Not reviewed".
6. **Visible cost.** Every plugin's memory, CPU, response times and missed
   deadlines are visible; any plugin can be turned off, per project or
   everywhere, or removed.
7. **Ready for paid plugins** without building them now (§14).
8. **Easy to write.** Docs, templates, an authoring skill for agents and one
   command to publish (§13).

## 2. Prior art

What each store does that matters here:

| Store | Takes from it | Avoids |
|---|---|---|
| Raycast Store | Monorepo of extension sources (`raycast/extensions`), `npm run publish` opens the PR, a review on every update, CI builds and publishes on merge, store page lists each command, install counts, contributors, a public JSON listing (`/api/v1/store_listings`) with `kill_listed_at`, private stores for teams | No ratings at all (counts only); no sandbox (all extensions share one Node process, trust rests on review); review takes days |
| n8n community nodes | Two levels: *verified* nodes install from the UI, unverified only by package name and only self-hosted; a scanner (`@n8n/scan-community-package`), no runtime dependencies, no environment or file access, publishing only from GitHub Actions with npm provenance (since May 2026) | npm as the delivery channel; review up to 4 weeks |
| Chrome Web Store | `permissions` in the manifest, warnings in plain words, an update that adds a warned permission disables the extension until the user accepts, `optional_permissions`, obfuscated code banned, "Featured" and "Established publisher" badges that cannot be bought | Warnings so generic ("read and change all your data") that people stop reading |
| VS Code Marketplace / Open VSX | Verified publisher badge (domain + 6 months), a trust prompt on the first install from a new publisher, malware scans and a sandboxed run on upload, Marketplace-signed packages, a block list that uninstalls automatically, "Running Extensions" with activation times and CPU profiles, extension bisect, Open VSX's pre-publish checks for name squatting and secrets (after its 2025 token leak) | Extensions in the app's own process; no permission model at all; long-lived publish tokens |
| Obsidian (2026) | Every release reviewed automatically (security, malware, vulnerable dependencies) in minutes, people review only popular, featured or flagged plugins; safety scorecards on the listing; price shown (free, optional payments, paid); no new closed-source plugins | Permission disclosures announced but not built |
| Figma | `networkAccess.allowedDomains` with a `reasoning` shown on the plugin page; "Unknown network access" when nothing is declared | Organization plugins are not reviewed |
| Zed | Extensions repository that pins each extension's own repository as a submodule; CI checks the licence and builds; one plugin per PR, at most 3 open | — |
| JetBrains Marketplace | Every version: automated checks, Plugin Verifier and a person; paid plugins with licences signed by the store and checked by the IDE; 15 % commission | — |
| iOS / Android | Declare in `Info.plist` or the manifest, an undeclared permission cannot be used, a purpose string per permission shown to the user | — |

SOCode already has what most of these lack: tiers with enforced
capabilities for `script`, a consent fingerprint, access growth, content
addressing and rollback. The store builds on them.

## 3. Shelves and trust

Every plugin in SOCode carries one source badge, shown on its card, its
store page and its consent screen:

| Badge | Comes from | Key | Reviewed | Updates |
|---|---|---|---|---|
| **Official** | `socodehq/official-plugins`, built and signed by SOCode | `socode.<id>` | by the team | catalog |
| **Verified** (community) | `socodehq/community-plugins`, author marked Verified by the reviewers (§6.5) | `<github-login>.<id>` | every release | catalog |
| **Community** | `socodehq/community-plugins` | `<github-login>.<id>` | every release | catalog |
| **Private catalog** | a catalog URL the user added (a company's own) | `<catalog publisher>.<id>` | by its owner | that catalog |
| **Git** | a Git URL the user typed | `<owner>.<id>` | not reviewed | the user, or the ref it follows |
| **Local** / **Development** | a folder | `local.<id>` | not reviewed | the folder |

- The publisher of a catalog plugin is the **author's GitHub login**, taken
  from the catalog entry the review approved, never from the manifest. This
  replaces "the catalog entry's repository owner" in manifest.md §2, which
  would make every monorepo plugin `socodehq`.
- `socode` stays reserved: only the official catalog and the app bundle give
  it.
- A key installed from one source is never replaced by another source
  (packaging.md §3 step 3). Installing `acme.foo` from the catalog when a Git
  `acme.foo` is installed asks the user to remove the Git one first.
- A tier risk badge sits beside the source badge (§7.2), so "Official, Full
  access" and "Community, No code" both read at a glance.

## 4. Repositories and data flow

```
socodehq/official-plugins       socodehq/community-plugins
  plugins/<id>/                   plugins/<login>/<id>/       sources, reviewed by PR
        │                               │
        └──────── GitHub Actions ───────┘
                  validate · lint · build from source · reproduce · scan
                  · headless check · AI review note
                        │ on merge to main
                        ▼
           publish job (separate environment, signing key)
            ├─ package  <key>/<contentHash>.tar.zst  ─┐
            ├─ images   (resized, WebP)               ├─► R2  socode-plugins
            ├─ catalog  index.json + plugins/<key>.json, signed
            └─ registry row                          ─► D1  socode-store
                        │
            plugins.socode.dev/v1  (Worker: catalog, packages, counts,
             │                       ratings)
             ├─ SOCode app: the native store, installs, updates, kill list
             └─ socode.dev/plugins: the same store on the web
```

### 4.1 Source repositories

Both are **monorepos of plugin sources**, Raycast style:

- `socodehq/official-plugins`: `plugins/<id>/`, CODEOWNERS = the SOCode
  team.
- `socodehq/community-plugins`: `plugins/<github-login>/<id>/`. CODEOWNERS
  lists the author for their folder (they are asked to review changes others
  propose to it) **and** `@socodehq/plugin-reviewers` for every path; merging
  needs a reviewer's approval. The author's login in the path is the
  publisher, so a PR may only add or change folders under its author's login
  (or a plugin that lists the PR author in `store.json` `maintainers`), which
  CI checks.

Why monorepos rather than pointers to authors' repositories (Zed,
Obsidian):

- Reviewers read the diff of exactly what will ship.
- CI builds every binary and bundle from the reviewed source, so what users
  run matches what was read. No prebuilt binaries are accepted in a PR,
  and a community plugin's manifest may not name `artifacts` (binaries
  downloaded from elsewhere): their SHA-256 pins a file, not its source.
- Takedown, a forced fix or adopting an abandoned plugin needs no one
  else's repository.
- The cost is review load; §6.4 keeps it bounded.

A plugin may keep its development in its own repository and send releases
to the monorepo by PR; `plugin publish` (§13.2) does exactly that.

### 4.2 Plugin folder in a store repository

```
plugins/acme/linear-issues/
  socode-plugin.json        the manifest (manifest.md), unchanged format
  store.json                store-only data (§4.3)
  README.md                 the store page's long description
  CHANGELOG.md              "## 1.2.0 – 2026-12-20" sections, newest first
  images/icon.png           512×512 PNG (SVG accepted)
  images/screenshot-1.png   ≥1280×800, up to 6
  src/ …                    sources
  package.json + lockfile   script plugins: built with npm ci --ignore-scripts
  go.mod / Cargo.toml       native plugins: built by CI per target
```

`socode-plugin.json` stays the single manifest, in JSON. YAML was
considered (Chrome uses JSON, Android XML, Raycast `package.json`): JSON
already has the strict schema, `$schema` completion in every editor and the
Rust parser that is ground truth; a second syntax would add YAML's type
surprises and a second parser for no new expressiveness. Decided: JSON
only.

### 4.3 `store.json`

Data that matters to the store but not to the running plugin. It is left out
of the package, so editing it needs no new version, never changes the content
hash and never asks for consent again:

```json
{
  "$schema": "https://socode.dev/schemas/socode-store-1.json",
  "tagline": "Your Linear issues beside the code.",
  "maintainers": ["acme", "jdoe"],
  "build": { "kind": "npm", "node": "22", "script": "build" },
  "files": ["dist", "images"],
  "video": { "path": "images/demo.mp4", "poster": "images/demo.png" },
  "support": "https://github.com/acme/linear-issues/issues",
  "pricing": { "model": "free" }
}
```

- Categories and keywords stay in the manifest (manifest.md §13 extras);
  `store.json` does not repeat them.
- `build.kind`: `none` (shipped as written), `npm` (`web` or `script`
  bundles: `npm ci --ignore-scripts`, then `npm run <script>`, default
  `build`), `go`, `rust`, `zig` (`native` only), each with its pinned
  toolchain version (`"node": "22"`, `"go": "1.23"`). CI images exist only
  for these; anything else asks for a reviewer.
- `files` lists what ships beside the manifest, README, CHANGELOG, licence
  and NOTICE. Required with a build (sources and `node_modules` do not ship);
  without a build, leaving it out ships the whole folder.
- `maintainers` are GitHub logins; `support` is an `https` URL or a
  `mailto:` address; `video` is MP4 or WebM up to 20 MiB with a poster.
- Unknown fields are errors (the file is the author's, checked by
  `socode_plugins::store`).
- `pricing` is reserved (§14); only `free` is accepted now.

### 4.4 Capability reasons (manifest addition)

Every capability may carry a `reason`, shown under its line on the store
page and the consent screen, like an iOS purpose string:

```json
"capabilities": [
  { "kind": "net", "hosts": ["api.linear.app"], "reason": "Reads and updates your Linear issues." },
  { "kind": "secrets:own", "reason": "Keeps your Linear API key in the keychain." }
]
```

- `reason` is 1–160 characters, English, optional for folders and Git,
  **required** for catalog submissions (store lint).
- It is not part of the consent fingerprint: rewording a reason never asks
  again.
- `since` = the SOCode version that ships it (`capabilities::REASON_SINCE`).
  Older apps refuse a manifest with it, which never matters for the store:
  apps older than the store cannot install from the catalog at all, and the
  floor check (§12.1) makes every store plugin declare at least that
  version. It may ship in the same release as the store. The value assumes
  the next tag after v0.1.21 is the one that ships it; if this lands in a
  later release, raise `REASON_SINCE` (and `NEXT_RELEASE` in the `compat`
  tests) to that version before tagging.

## 5. Catalog

The app and the website read the same catalog from
`https://plugins.socode.dev/v1/`. It is data, so new plugins, new versions,
counts and curation reach every SOCode without a release.

| Path | What | Cache |
|---|---|---|
| `index.json` | every listed plugin's summary (below), signed | ETag, 10 min |
| `plugins/<key>.json` | one plugin's full entry: all releases, contributions, capabilities with reasons, README and CHANGELOG as Markdown, image URLs | ETag, 10 min |
| `featured.json` | curated collections ("Agents", "Themes we like", "New this week"), signed | 1 h |
| `killlist.json` | keys and content hashes to stop, signed, small | 1 h, also fetched before every automatic install |
| `capabilities.json` | every capability kind with its consent line, risk group and help text, generated from `Kind::consent_text()` | per app version |
| `packages/<key>/<contentHash>.tar.zst` | the plugin tree, without native binaries: those are release assets the manifest pins by SHA-256 (packaging.md §7) | immutable |
| `root.json`, `roots/<serial>.json` | the current root and the whole chain (§5.1) | 10 min |
| `images/<key>/<hash>-<size>.webp` | icon and screenshots, resized | immutable |

Summary in `index.json` (about 400 bytes per plugin, so 2 000 plugins are
under 1 MiB compressed and searchable offline):

```json
{
  "key": "acme.linear-issues",
  "name": "Linear Issues",
  "tagline": "Your Linear issues beside the code.",
  "publisher": { "login": "acme", "name": "Acme Inc.", "verified": true },
  "shelf": "community",
  "version": "1.2.0",
  "updatedAt": "2026-12-20T10:00:00Z",
  "execution": "script",
  "risk": "network",
  "categories": ["productivity"],
  "keywords": ["linear", "issues"],
  "targets": ["any"],
  "minimumSocode": "0.2.0",
  "size": { "download": 184320, "installed": 612352 },
  "installs": 12408,
  "installs7d": 911,
  "rating": { "average": 4.6, "count": 213 },
  "icon": "images/acme.linear-issues/9f2c-128.webp",
  "contributes": { "commands": 4, "panels": 1, "agentTools": 2 },
  "pricing": "free"
}
```

Per release in `plugins/<key>.json`: `version`, `contentHash`,
`execution`, `capabilities` (with scopes and reasons), the consent
fingerprint the app will compute, `artifacts` per target (URL, SHA-256,
size), `minimumSocode`, `pluginApi`, `requires`, `publishedAt`, the source
commit in the monorepo, the reviewer, and `accessChange` against the
release before it (the lines that were added), so every page can show "This
update can now connect to api.linear.app".

### 5.1 Signatures

A TUF-style chain, small enough to do by hand:

- A **root key** (Ed25519, kept offline, two holders) is pinned in the app.
  It signs `root.json`, which names the **catalog key** and its expiry
  (90 days).
- The publish job signs `index.json`, `featured.json`, `killlist.json` and
  every `plugins/<key>.json` with the catalog key. Each signed file has a
  monotonically growing `serial` and an `expires` (7 days, refreshed daily
  by a cron), so a mirror cannot serve an old catalog (rollback) or keep
  serving one forever (freeze). The app refuses a serial lower than the one
  it last saw.
- Packages need no signature of their own: the signed entry names their
  content hash, and the install pipeline already refuses bytes with a
  different hash.
- Losing the catalog key means rotating it with the root key; losing the root
  key means a SOCode release.

Wire format (`socode_plugins::catalog::{signed, trust}`):

- Every signed file is an envelope `{ "payload": "<base64 of the JSON
  payload>", "signatures": [{ "keyId", "sig" }] }` (at most 8 MiB and 8
  signatures). Signing the payload's exact bytes means no JSON
  canonicalization is needed.
- A signature covers `socode-catalog-v1\0<type>\0<payload>`, where
  `<type>` is the payload's `type` (`root`, `index`, `plugin`, `featured`,
  `killlist`), so a signed file of one kind cannot pass for another.
- Keys are 32-byte Ed25519 public keys in base64; a `keyId` is the first 16
  hex characters of SHA-256 over the key bytes. It only picks which key to
  try; verification always uses the full key.
- `root` payload: `serial`, `expires`, `threshold`, `rootKeys`, and
  `catalogKeys` each with its own `expires`. A new root needs `threshold`
  signatures from the current root's keys **and** from its own, and a
  higher serial. A fresh app starts from the pinned keys and walks every
  root up to the current one, so the catalog serves them all as
  `roots/<serial>.json`. Root expiry is checked when a file is verified, not
  while walking, so an old app can still catch up.
- The app remembers, per file (`index`, `plugin:<key>`, …), the last serial
  and the SHA-256 of its payload: a lower serial is a rollback, and the
  same serial with different bytes is refused too.
- The shelf decides which publisher a key may have: `official` gives
  `socode` (and is honored only from the built-in official catalog),
  `community` the author's folded GitHub login, `private` any publisher that
  is not reserved. An entry that breaks this is skipped.
- Catalog payloads ignore unknown fields (they are signed and only grow);
  a release with a capability kind this SOCode does not know is skipped,
  since it could not be enforced; artifacts for unknown targets are dropped;
  pricing other than `free` skips the entry.

### 5.2 How the app uses it

- `socode_core::plugin_catalog` keeps the last good, verified catalog in
  `<data>/Plugins/catalog/`. While the app runs it fetches the kill list
  every hour and the rest every 6 hours, off the main thread, the kill list
  first so a broken index cannot hold it back. With no network the cache
  answers, and a stopped plugin stays stopped.
- The app trusts the root keys built into it (`PINNED_ROOT_KEYS`). A
  development build can use a catalog on this Mac:
  `SOCODE_PLUGIN_CATALOG_URL` and `SOCODE_PLUGIN_CATALOG_ROOT_KEYS`
  (base64, comma-separated); release builds ignore both.
- Install from the catalog = the existing pipeline with a new fetch step:
  fetch the plugin's entry and the kill list again, download
  `packages/<key>/<hash>.tar.zst`, unpack with the same limits (2 000 files,
  50 MiB, no symlinks, no absolute or `..` paths), refuse a hash, execution
  or capability list different from the signed release, then download this
  Mac's native binary and check it against the SHA-256 the manifest pins.
- Approval: a new content-only plugin is turned on by the install click.
  Code waits for the user's review. An update that asks for nothing new
  keeps the approval it had; one that asks for more waits for a review. A
  plugin the user turned off stays off through updates.
- Lockfile: `source.kind: "catalog"` with `{ "catalog": "<url>", "serial",
  "publisher" }`; its identity for the access-growth rule is
  `catalog:<url>#<publisher>` (the serial is left out, so an update from the
  same catalog is not a moved source).
- Icons and screenshots come from the catalog's immutable addresses, named
  by their hash and checked against it, into
  `<data>/Plugins/catalog/images/` (at most 200 MiB, the least recently used
  go first). Plugin pages that were opened are kept in
  `<data>/Plugins/catalog/plugins/` and shown when there is no network.
- Several catalogs: the official one is built in; `plugins.catalogs` lists
  others as `{ url, rootKey }` (a company's private store, §10.3).

### 5.3 Publishing

`crates/socode-catalog` is the publishing side: a small program that needs no
GPUI or Chromium, so a store repository's CI builds it quickly.

```
socode-catalog keygen --out <file>
socode-catalog root   --catalog <dir> --sign <key file> --root-key <public> --catalog-key <public>
socode-catalog lint   <plugins dir> --shelf official|community
socode-catalog build  <plugins dir> --shelf … --catalog <dir> --previous <dir> --out <dir> --commit <sha>
```

- `build` writes the folder the server serves. It packs every plugin, adds a
  release for each new version, signs everything again with a new serial and
  a 7-day expiry, and then reads its own output the way the app does; a
  catalog the app would refuse, or an entry it would skip, fails the build.
- It refuses changed files under a version that is already listed, and a
  version older than the listed one.
- Release history comes from the catalog published before (`--previous`),
  and only from entries a catalog key signed.
- A plugin whose folder is removed leaves the list; its file stays on the
  server for copies already installed.
- The catalog key comes from `SOCODE_CATALOG_KEY` (a secret of the publish
  environment). Root keys never go to CI: their holders run `root` on their
  own Macs and commit the signed `roots/<serial>.json`.
- `catalog/featured.json` and `catalog/killlist.json` in the repository are
  the unsigned sources of the signed files;
  `catalog/verified-publishers.json` lists the Verified logins.
- **One publisher for both shelves.** `socodehq/official-plugins` publishes
  the community shelf too (`--community <plugins dir> --community-commit
  <sha>`), from a checkout of `community-plugins`' main branch. Two
  repositories publishing on their own could overwrite each other's catalog
  and list again what the other unlisted, and the signing key would have to
  sit beside strangers' code.
- A community plugin that fails to pack keeps its listed release and is
  reported under `failed`; it never stops the daily signing. A broken
  official plugin still fails the build.

## 6. Submission and review

### 6.1 Author flow

1. `socode-gpui plugin create` (or ask an agent: the authoring skill).
2. Develop with `plugin dev load`, `dev watch`, `plugin check`.
3. `socode-gpui plugin validate --store` runs the store lint locally (§6.2).
4. `socode-gpui plugin publish` forks or updates
   `socodehq/community-plugins` with the user's `gh` login, copies the
   plugin to `plugins/<login>/<id>/` (sources only, no build output), opens
   or updates the PR with a filled template, and prints its URL. Like
   Raycast's `npm run publish`, the author never touches the monorepo by
   hand.
5. CI comments on the PR (§6.2); a reviewer reviews (§6.3); merge publishes
   (§6.6).

### 6.2 Automatic checks (CI)

All must pass before a human looks:

- **Manifest**: `plugin validate` with the host schema of the newest SOCode;
  key unique in all catalogs; name not confusable with an existing one
  (case, digits for letters, "official", "socode", other plugins' names
  within edit distance 2).
- **Store lint**: icon 512×512, at least one screenshot for plugins with
  views, README with a usage section, CHANGELOG entry for the version,
  version greater than the listed one, `reason` on every capability,
  tagline ≤ 80 characters, English only, OSI licence.
- **Least access**: for `script` plugins, a static pass over the bundle lists
  host methods used; a declared capability no method uses is flagged
  ("`clipboard:read` is declared but never used"), a used method not
  declared is flagged too (the text scan can be wrong, and the call would
  fail at runtime anyway).
- **Build from source** in a hermetic job (no network after dependency
  fetch, `npm ci --ignore-scripts`, `go build -trimpath`, `cargo build
  --locked`), twice; the two content hashes must match (reproducible).
  Minified or obfuscated code committed as source fails.
- **Dependencies**: licences, known advisories (OSV), install scripts,
  a size budget; native plugins list their linked libraries.
- **Scan**: secrets in the tree, `eval`/`new Function` in script bundles,
  hard-coded hosts outside the declared `net` list, shell invocations in
  native code (flagged, not refused).
- **Runtime smoke test**: load the plugin in a headless SOCode on macOS
  runners (`plugin dev load`, `plugin check` on every view, `plugin test`),
  measure start time, memory and the slowest response, and attach the
  numbers; budgets from design.md §4 are hard failures.
- **Access diff**: a PR comment with the consent screen as it will look and,
  for an update, the lines that are new.
- **AI review note**: an agent reads the diff, the README and the declared
  access and writes a review note (does the code do what the page says; is
  any access unexplained; anything sent to a host the README does not
  mention). It advises; it never approves.

### 6.3 Human review

- Reviewers are `@socodehq/plugin-reviewers`: the project lead and the
  owners of the `socodehq` organization. Every PR first gets the AI review
  note (§6.2) as a pre-review; the approval that merges is always a
  person's. A public checklist lives in the docs (§13), so authors know
  what is rejected before they submit.
- **First release**: full review of code and listing. Target: first answer
  within 3 working days.
- **Updates**: every release is reviewed (Raycast), but the depth depends on
  what changed: an update with no access growth gets a code diff review; one
  that grows access, raises the tier or touches hooks gets a full review.
- One human approval merges, whatever the tier. For `native` plugins and
  anything with `agent:hooks`, `agent:launch`, `agent:transcripts`,
  `db:write` or `browser:control` it is always a full review.
- A serious finding in the AI note blocks the PR until a reviewer writes why
  it is fine.
- GitHub lets nobody approve their own PR. The project lead merges their own
  plugins with an administrator's bypass once every check and the AI note are
  clean; nobody else has this exception.
- Labels: `new-plugin`, `update`, `access-growth`, `needs-changes`,
  `approved`, `published`. A PR in `needs-changes` for 30 days is closed.

### 6.4 Keeping review bounded

- CI does everything mechanical; reviewers read code and the listing.
- **Fast lane (decided)**: an update by a *Verified* author merges by
  itself when all of these hold: no access growth (the fingerprint's
  capability and authority lines are unchanged), tier `data`, `web` or
  `script` (never `native`), every CI check green, the AI note raises
  nothing, and the PR has been open 48 hours with no reviewer objection
  (a reviewer's "hold" label stops it). Anything else waits for a person.
  Auto-merged releases are still listed in the reviewers' weekly digest and
  can be pulled with the kill list like any other.
- Official plugins follow the same CI, reviewed by the team.

### 6.5 Verified authors

Approval of a plugin does **not** make its author Verified. Approval says
"this release was reviewed" and gives the *Community* badge. *Verified* is
given to an author (a GitHub user or organization), not to a plugin, and
unlocks the fast lane (§6.4).

- **Who decides**: only the `@socodehq/plugin-reviewers` team, at its own
  judgment. There is no list of requirements and no application form.
- **Record**: a grant or removal is a PR to `verified-publishers.json` in
  `socodehq/community-plugins`, so every decision is public and dated.
- **Removal**: the team can remove the badge at any time the same way.
- The badge shows on every plugin of that author, on their author page and
  on the consent sheet ("Verified author: Acme Inc.").
- *Official* is separate: only plugins in `socodehq/official-plugins`.

### 6.6 Publish

Authors hold no publish token of any kind: the only way into the catalog
is a merged PR, so a stolen author account can open PRs and nothing more
(the lesson of Open VSX's 2025 token leak). On merge, a job in a protected
GitHub environment (required reviewers, signing key only there) builds
again, uploads packages and images to R2,
writes the plugin's entry, signs the catalog files and writes the release
row to D1. A failed publish leaves the old catalog in place. The plugin is
visible in every SOCode within about 10 minutes.

### 6.7 After listing

- **Report** button on every store page (malware, broken, misleading,
  copyright, other). The app opens the same form on the plugin's web page
  (`?report=<version>`), which needs no sign-in. Reports land in D1
  (`POST /v1/reports/<key>`); reviewers read them with `npm run moderate --
  reports` in the socode.dev repository and delete each with `resolve`.
- **States**: `listed`, `unlisted` (installs keep working, not searchable),
  `deprecated` (with a replacement key), `removed` (on the kill list).
- **Takedown**: a malicious release goes on the kill list; every SOCode stops
  and turns off the plugin within an hour and shows why. Ownership moves
  (adoption of an abandoned plugin, a company renaming) are a reviewed PR
  that changes `maintainers`; the key never changes.

## 7. Permissions on screen

### 7.1 Declared or denied

This holds today and the store makes it visible:

- `data` and `web` plugins can only do what their tier allows (no network
  for `web`, a sealed page).
- `script` plugins reach nothing outside QuickJS except through host
  methods, and every method checks the declared capability and its scope.
  An undeclared capability is `capability_denied`, always.
- `native` plugins are the exception: capabilities gate only host methods;
  the process itself has the user's access. The store says **Full access**
  in red, the review is stricter (§6.3), and a later Seatbelt profile built
  from the declared capabilities (security.md §13) would make "declared or
  denied" true for them as well. Decided: community `native` plugins are
  accepted from any author before that, with a full human review, built by
  CI from reviewed source, never in the fast lane.

### 7.2 Risk level

One line summary computed from the release, the same in the app and on the
web:

| Level | When | Badge |
|---|---|---|
| No code (`colors-only` in the catalog) | `data` with themes, keybindings, aliases, templates | grey |
| Sealed | `web` (no network) | grey |
| Limited | `script` with none of the below | blue |
| Network | `script` with `net` | amber |
| Sensitive | runs programs, changes files, steers agents, reads transcripts, writes to databases, controls the browser, `agent:hooks` | orange |
| Full access | `native`, `mcpServers`, `languageServers` | red |

### 7.3 Access section of a store page

Grouped by risk as security.md §3 orders the consent screen, each line in
plain words from `capabilities.json`, its scope listed under it (hosts,
folders, programs) and the author's `reason` in italics. Then what the
plugin adds that carries authority (hooks with what they can block, agent
tools with whether they ask, file types it opens by default, keybindings
with their keys). Then the history: "1.2.0 added: Connect to
api.linear.app". The in-app consent sheet draws the same lines in host
chrome; the website only shows them.

## 8. Accounts, ratings and counts

### 8.1 Accounts

Sign in with GitHub, in the app, by GitHub's device flow. An account is
needed only to rate or report a review; browsing and installing never need
one.

- The store's Worker (`plugins/` in `socodehq/socode.dev`) runs the flow with
  an OAuth app that asks for **no scope**. GitHub's token is used once, for
  the public profile, and forgotten; it never reaches the app.
- The app gets a session of its own: a random token in the keychain
  (`dev.socode.desktop.plugins`, `store-session@<host>/<data folder>`), of
  which the server keeps only the SHA-256. An account has at most 3 sessions
  and each ends after a year.
- The server keeps the GitHub id, login, the account's age and its public
  organizations (for "cannot rate your own"). Deleting the account in the app
  (Plugins → Installed) deletes all of it with the ratings; a rating the
  reviewers removed leaves its bare number, or deleting the account would be
  the way around them.

### 8.2 Ratings

Decided: 1–5 stars with an optional review.

- One rating per account per plugin, editable, with an optional review
  (≤ 1 000 characters), tied to the version it was written for.
- Shown as average, count and the five-bar distribution, live from
  `GET /v1/ratings/<key>` when somebody opens the Ratings tab; lists and
  cards use the average in the signed index. "Top rated" sorts as if ten more
  people had given three stars, so one 5-star rating does not top the list.
- Reviews can be reported; reviewers hide the text or remove the rating
  (`npm run moderate` in the site repository).
- Ratings are written only in the app. The website shows them and offers
  "Rate in SOCode" (a deep link, §9.5).

**Who can rate.** A signed-in GitHub account with an **install receipt** for
the plugin:

- A package download that names its `reason` answers with a receipt in the
  header `x-socode-receipt`: the plugin and the time, signed (HMAC) with a
  key only the Worker has. Everybody gets one, signed in or not, so the
  server never learns which plugins an account has installed, and somebody
  who signs in later can rate at once.
- The app keeps the first receipt of an install (`plugins.receipt.<key>` in
  its database) until the plugin is uninstalled.
- A new rating shows a receipt; it can be given right after the install (the
  24 hour wait was dropped on 2026-12-26). The server keeps the receipt's
  hash, so one receipt makes one rating.

**Abuse.** Ratings are cheap to fake, so the rules make each fake cost a
real, aged GitHub account and a real install, and look for bursts:

| Rule | Stops |
|---|---|
| GitHub account at least 30 days old | fresh throwaway accounts |
| Receipt used once, from a real package download | rating without installing |
| The publisher, the maintainers and members of the publishing GitHub organization (public memberships) cannot rate a plugin | self-rating |
| At most 10 new ratings per account per day; Cloudflare rate limits per address and account (in memory, never stored) | scripts |
| New ratings are `pending` and count after 48 h | bursts landing before anyone looks |
| More new ratings of a plugin in a day than 10 or 25 % of its installs in the last 7 days, whichever is larger, are held for a reviewer | rating rings |
| Ratings from accounts later found in a ring are removed and the accounts blocked; the plugin's author, if involved, loses Verified and may be delisted | paid or traded ratings |
| Offering anything in return for a rating, or asking for one inside the plugin more than once, breaks the store rules | incentivized ratings |

The page shows how many ratings are pending or were removed, so a sudden
change is explained.

Not built: an author's answer to a review (comes with the community shelf),
the local "Save for later" list, GitHub's spam flag, and finding rings by
the accounts that rated the same plugins.

### 8.3 Install counts

Within what [privacy.md](../privacy.md) promises:

- **Downloads**: the package endpoint counts each fetch of a release,
  with `reason=install|update|repair` in the query, per plugin per day in D1.
  No IP address, install id or user agent is stored. "Installs" on the store
  is the sum of `install`.
- **Active installs**, a second number (built 2026-12-26): while "Share
  anonymous usage counts" is on, the installed app posts the keys of the
  **catalog** plugins that are on (never folder or Git ones, never those that
  are off) to `/v1/active` once per UTC day, without the install id
  (`socode_core::plugin_active`). The Worker counts a key once per plugin,
  day and address, the same way as a download, ignores keys nobody installed
  from the store, and publishes the best day of the last seven as `active`,
  never more than the installs. Macs behind one address count as one.
  privacy.md describes it.
- Shown rounded ("12.4k"), with `installs7d` for "Trending".
- **Inflated counts**: a script fetching a package a thousand times must not
  make a plugin "popular". A download counts once per plugin per day per
  `sha256(daily salt ‖ address)`; the salt lives only in the Worker's memory
  and a Durable Object for that day and is deleted at midnight UTC, so the
  address cannot be recovered and nothing that names a person is kept
  (privacy.md must describe this). Downloads without the app's normal
  sequence (catalog entry fetched, then the package) and bursts far above a
  plugin's usual rate are counted apart and left out of "Installs" and
  "Trending" until a reviewer clears them.
- As built (2026-12-24): an IPv6 address counts as its /64 network; a burst
  is more than 100 downloads an hour that are also more than 10 times the
  plugin's usual hour; the check of the app's normal sequence is not built.
  The Worker publishes the sums at `/v1/counts.json`; the publish job signs
  them into the index (`socode-catalog build --counts`), and apps and the
  website read them only there. Apps send `reason` since 0.1.22, so older
  ones are not counted.

## 9. The store screen

### 9.1 One UI, two places

Decided: **the store in SOCode is native, drawn by GPUI**, and the website
at `socode.dev/plugins` is a React page (socode.dev repository) with the
same sections and fields. Both read only the signed catalog, so:

- New plugins, versions, counts, ratings and curation reach the app without
  a release. Curation is data: `featured.json` lists collections (title,
  description, plugin keys, an optional banner image), and the app draws
  whatever collections it gets, in order.
- What needs a release is only a new *kind* of section or field. To keep
  that rare, the catalog's per-plugin entry is a superset from the start
  (§5), and the app ignores fields it does not know.
- One screen in the app covers discovery and management (Discover,
  Installed, Updates), so installed plugins, their performance (§11) and
  the store are one place, and all of it works offline from the cache.
- The website has no install bridge: its buttons are deep links (§9.5) into
  this screen.

"The same screen" means the same order of sections, the same field names,
the same badges and the same access text (from `capabilities.json`). A
visual check in CI renders one fixture plugin in both (`plugin shot` for the
app, a headless browser for the site) and a reviewer compares them on
changes to either.

### 9.2 List

- Search across name, tagline, keywords, publisher, command and tool titles
  (client side over `index.json`, typo tolerant).
- Featured (the first collection of `featured.json`) comes first, then two
  shelves that never mix: **Official**, SOCode's own plugins on a panel with
  the light of socode.dev's first screen, and **Community**, everyone
  else's. Search, a category and an author's list use the same two shelves.
- While nothing is searched or filtered, the official shelf is divided into
  the other collections of `featured.json`, in their order (decided
  2027-01-02). A collection is one panel of rows; its only plugin is a wide
  card with a picture; `themes` is tiles with pictures, two rows until "See
  all". These cards leave out the author, which the shelf's head tells, and
  the themes' "for SOCode". The chosen order applies inside each collection.
  A plugin no collection names is under "More" at the end, a theme under
  `themes`. Without those collections the shelf is one grid of cards.
- Categories: themes, editors, languages, agents, cloud, data, productivity,
  other.
- Sort: popular (installs), trending (7 days), top rated, newest,
  recently updated.
- Card: icon, name, author, tagline, installs, rating, and one button whose
  state is `Install`, `Installed`, `Update`, `Review update`,
  `Needs SOCode x.y`, `Not for this Mac`. Cards do not tell the access
  (decided 2026-12-24): the plugin's page does, and the sheet before
  installing always does.
- Lists tell the author in words: "Author: SOCode" with a yellow check, or
  "Author: Acme". SOCode's card on a plugin's page has its bare mark, the
  check and the same light. Only the official shelf gets
  them, never a name: a community author
  who calls themselves "SOCode" is drawn like anyone else.

### 9.3 Plugin page

Header: icon, name, tagline, publisher (avatar, name, verified badge, "more
from"), shelf and risk badges, rating with count, installs, version and
date, and the install button (with a menu: install a specific version,
install disabled).

Body, in tabs or sections:

- **Overview**: screenshot carousel and video, README.
- **What it adds**: each contribution by name, like Raycast's command list:
  modes, panels, commands with their keybindings, agent tools (read-only or
  asks), hooks, themes with swatches, editors with file types, buttons and
  where they appear, MCP and language servers, services and `requires`
  (with install buttons for missing plugins).
- **Access** (§7.3).
- **Ratings & reviews**.
- **Changelog**: CHANGELOG.md per version, each with its access change.
- **Author** (side column, first): picture, name, official, verified or
  community, how many plugins and installs they have, their pages and "All
  plugins by" them.
- **Details** (side column, under it): version, updated, first published, download
  size and installed size for this Mac's target, tier, platforms, minimum
  SOCode, licence, source (the folder in the monorepo at the release's
  commit), homepage, support link, maintainers, categories, keywords, key.
  Price slot ("Free") for §14.
- **Report**.

### 9.4 Where it lives in SOCode

A title tab named **Plugins** (`plugin_store` in `socode-gpui`), opened from
the command palette and Everywhere ("Open Plugins"), the View menu, the
footer ("Plugins", whose menu lists status items and the installed plugins
and leads to the screen; a right click takes the button off the footer and
Settings → Plugins brings it back),
Settings → Plugins (which only leads here) and deep links. It is not
restored after a restart. Three tabs, in a bar that stays over every page (a
plugin's page has its way back there):

- **Discover**: §9.2 and §9.3.
- **Installed**: every plugin from every source with its badges, switches
  and the monitor (§11).
- **Updates**: pending updates, "Review update" sheets, "Update all".

Waiting updates are told in one place outside the screen: the footer's
updates chip, together with SOCode's and the harnesses'. It installs them,
sends those that ask for more access to their review, and Dismiss hides a
plugin's update until a newer version is out or SOCode restarts.

Its look was approved as a mockup on 2026-12-24: artwork behind the title in
SOCode's own neutral theme, and the theme's own colors without artwork in
any other. A plugin's pictures stand on a backdrop chosen by what it
contributes. The top row is the first collection of `featured.json`, or up
to three official plugins when there is none.

README pictures are not loaded: a README must not make the app contact
another server. Their text stays.

Images (icons, screenshots) are fetched from the catalog's immutable URLs
into a disk cache (`<data>/Plugins/catalog/images/`, at most 200 MiB, least
recently used dropped); README and CHANGELOG are drawn with the app's
Markdown view, links opening in the browser, raw HTML not rendered.

### 9.5 Deep links

The website's button reads "Install in SOCode" and opens
`socode://plugins/<publisher>/<id>[@version]`. SOCode registers the
`socode` scheme with macOS. The in-app browser's internal `socode://` pages
must not be reachable from outside, so the handler accepts only the
`plugins/` path and `socode://prompt` (docs/native/modes.md).
A link always opens the plugin page in the Plugins tab; installing still
takes the user's click on the consent sheet. Without SOCode installed, the
button falls back to the download page. `socode://plugins/<publisher>/<id>/
rate` opens the plugin's ratings (§8.2).

## 10. Other sources

### 10.1 Local folder and development folder

Unchanged (packaging.md §6). The store's Installed list shows them with
"Local" or "Development" and "Not reviewed".

### 10.2 Git URL

Unchanged install (packaging.md §6), plus:

- The consent sheet starts with a "Not reviewed by SOCode" banner and the
  resolved commit.
- Updates: a Git plugin that follows a branch is checked with `git
  ls-remote` every 6 hours; one pinned to a tag or commit shows newer tags.
  Same access-growth rule. Auto-update is off for Git plugins by default.
- A Git plugin that is also listed in the catalog under another key gets a
  "Also in the store" hint, never a silent switch.

### 10.3 Private catalogs

A company runs the same publish job against its own repository and bucket
and gives its people `{ url, rootKey }` (one click from a link, or managed
settings). Its plugins show the catalog's name as the shelf. This is the
home for internal plugins such as the Launchpad GUI.

## 11. Installed plugins: state, performance, control

Plugins → Installed is the place for everything installed. It
grows into:

### 11.1 Each plugin

- State: running, idle, stopped, waiting for `requires`, needs review,
  errored (with the reason), disabled, killed.
- Switches: on/off everywhere, on/off for this project, its agent tools
  included (`plugins.projectDisabled.<project>`, packaging.md §5),
  auto-update (inherits `plugins.updatePolicy`).
- Actions: open, settings, view access, view logs, restart, roll back to
  the previous version, update, report, uninstall (with "keep data").

### 11.2 Plugin monitor

A table like Chrome's task manager and VS Code's "Running Extensions", one
row per plugin, sortable:

| Column | Source |
|---|---|
| Memory | process RSS for `native`; QuickJS heap for `script`; Chromium renderer for open web editors and panels |
| CPU | average over the last minute, from the 2 s samples design.md §4 already takes |
| Start time | worker spawn to `ready` |
| Calls | count, average and p95 response, slowest with its method |
| Hook deadlines missed | `plugin_hooks::on_missed` |
| Restarts and crashes | last 24 h |
| Rate limited | count |
| Disk | install folder and plugin data |

With a stop button per row and a sparkline per plugin. Numbers stay on the
Mac; they are never sent anywhere.

As built (2026-12-26): Plugins → Monitor (`plugin_store/monitor.rs`,
`socode_core::plugin_stats`). It samples every 2 s only while it is on
screen. A script plugin's CPU is its own thread's time in the shared plugin
host, asked with `host.usage`, which its code does not see. Response times
are over the last 256 calls. "Stop" ends the worker without
turning the plugin off; using the plugin starts it again.

### 11.3 When a plugin hurts

- A plugin that misses hook deadlines 5 times in 10 minutes, crash-loops, or
  is stopped for memory gets a notice naming it with "Turn off" and
  "Details".
- **Safe start**: holding ⌥⇧ at launch, or `socode-gpui --no-plugins`,
  starts with every plugin off for that run, without changing settings.
- **Find the culprit**: turns off half of the active plugins, asks "Is it
  fixed?", and halves again (VS Code's extension bisect), then offers to
  keep the culprit off and to report it.
- As built (2026-12-26): plugins kept off by a safe start or the search are
  "held" (`socode_core::plugin_hold`): for this run only, never stored, so a
  restart always gives them back. The search holds a plugin together with
  those that require it. The questions and notices are a card in the notice
  stack (`plugin_control.rs`).

## 12. Updates

- Catalog plugins check every 6 hours (packaging.md §11). An update that
  does not grow access installs quietly when the plugin is idle; one that
  grows access waits as "Review update" with only the new lines on its
  sheet (Chrome holds such updates the same way).
- `plugins.updatePolicy`: `manual` (the default in the first release) or
  `auto`; `plugins.updatePolicy.<key>` overrides it for one plugin.
- The store's Updates tab and a badge on the Plugins tab show pending
  updates; "Update all" updates those that do not grow access.
- An app too old for a plugin's newest release keeps the newest release it
  can run and says "Version x needs SOCode y" (§12.1).
- The kill list is checked on every refresh and before every automatic
  install; a killed plugin is stopped at once.

### 12.1 Minimum SOCode version

Every plugin says which SOCode it needs, and a SOCode that is too old never
installs or loads it.

- **Declared.** `engines.socode` (`>=x.y.z`) is already required in every
  manifest (manifest.md §3). Each release in the catalog carries it as
  `minimumSocode`.
- **Checked against what the plugin really uses.** Every manifest field,
  capability, contribution point, host method, event, hook and UI component
  has a `since` version in the crate's tables. CI computes the highest
  `since` the plugin uses and **fails the PR** if `engines.socode` is lower
  ("uses host method `agents.usage`, added in SOCode 0.1.16; set
  engines.socode to \">=0.1.16\"").
  `plugin validate --store` prints the same locally. For `script` plugins
  the host methods come from the bundle's static pass (§6.2); for `native`
  ones from the smoke test's recorded calls. A plugin therefore cannot claim
  an older SOCode than it works on.
- **Host API major.** `pluginApi` names the host API major version. If a
  SOCode release ever drops an API major, plugins on it show "Needs an
  update from its author" and stay off.
- **In the store**, for a plugin whose newest release needs a newer SOCode:
  - the card's button reads `Needs SOCode 0.3.0` and is disabled;
  - the page shows a callout: "This version needs SOCode 0.3.0 or later.
    You have 0.2.4." with **Update SOCode** (Sparkle's update check) and,
    when an older release of the plugin still supports this SOCode,
    **Install 1.1.0** ("the last version for your SOCode");
  - the "works on this Mac" filter hides plugins with no compatible release.
- **Everywhere else** the same check holds: deep links, `plugin install`
  from the CLI or MCP, Git and folder installs (inspect refuses with the
  same text), rollbacks, and loading at start (an installed plugin whose
  range is no longer met, for example after a downgrade, is listed with
  "Needs SOCode x.y.z or later" and not loaded).
- **Updates** never move a plugin to a release this SOCode cannot run; the
  Updates tab lists such releases as "Available after you update SOCode".

## 13. Documentation and tooling for authors

### 13.1 Docs

Served at `socode.dev/docs/plugins`, built from this folder plus generated
reference pages, so docs and the app never disagree:

- **Start**: what a plugin can be (tiers in one picture), first theme in 5
  minutes, first command plugin in 15, first mode with a table, first native
  plugin in Go.
- **Guides** per contribution point, each with a runnable example from
  `examples/plugins/`.
- **Reference**: manifest, `store.json`, capabilities with their exact
  consent lines and risk level, host API (generated from
  `socode_plugins::host_api`), events, hooks, UI components (generated from
  `ui::catalog`, each with a picture from `plugin shot`), protocol, CLI,
  error codes.
- **Store**: guidelines (what is rejected and why), the review checklist,
  how to publish, how to update, verified authors, takedown policy,
  branding rules for names and icons.
- **Compatibility**: `pluginApi` versioning, deprecation policy (a method
  is deprecated for at least two minor releases before removal), the
  plugin API changelog.
- **For agents**: `llms.txt` and `llms-full.txt`, and the
  `socode-plugin-authoring` skill the app serves for its own version.

### 13.2 Tools

- `plugin validate --store`: the CI's store lint, locally.
- `plugin publish`: §6.1.
- `plugin shot`: offscreen PNGs of every view, used for screenshots and the
  component gallery (design.md §14 follow-up).
- `socode-catalog lint` and `build`: what the CI runs (§5.3).
- Templates for every tier (exist) plus "store-ready" files (`store.json`,
  README skeleton, CHANGELOG, icon placeholder).
- A `socode_plugins` MCP tool `plugin_publish` that prepares the PR but
  leaves opening it to the user.

## 14. Later: paid plugins

Not built now. What the design keeps open:

- `store.json` `pricing` and the catalog's `pricing` field (only `free`
  accepted).
- Accounts already exist (§8.1); a purchase would attach an entitlement to
  the GitHub account.
- Packages of a paid plugin would come from an authenticated endpoint
  (signed R2 URLs) instead of the public path, so the package URL scheme
  must not assume public access (`packages/<key>/<hash>` behind the Worker,
  never a public bucket URL).
- A licence check would be an offline-verifiable token signed by the catalog
  key (`plugins/licenses/<key>.jwt` in the plugin's data), read by the host
  and exposed to the plugin as `license.status()`, so plugins never handle
  payment.
- Paid plugins whose source is private need a review path that does not
  publish source (`distribution: "reviewed-private"`), still built by
  SOCode's CI.
- Payouts through Stripe Connect; refunds revoke the entitlement.

## 15. Phases

| Step | Delivers | Proven by |
|---|---|---|
| M1 Catalog | `socode-plugins` (done 2026-12-20): catalog and kill list types, signature chain, release selection, risk level, `reason`, `store.json` and the store lint, real `since` tables and the SOCode floor check (`compat`). Done 2026-12-23: packages and pinned native binaries, the client (`plugin_catalog`) with kill list, `plugin search`, `plugin install <publisher.id>`, `plugin validate --store`, and the publishing tool (`socode-catalog`, §5.3). 2026-12-24: the first root key, `socodehq/official-plugins`, the Worker at `plugins.socode.dev` and the first publish | Dracula, Excalidraw and agent-guard installed from the catalog in a release build |
| M2 Store | built 2026-12-24 for the release after 0.1.22: the native store (§9), the website at `socode.dev/plugins`, deep links, download counts, update checks and auto-update (off by default). Left for later: search over command and tool titles, video, "more from" an author, install disabled, install buttons for `requires`, updates that wait for a newer SOCode in the Updates tab | install from the website button |
| M3 Community | in progress since 2026-12-25 (written, not yet published): `socodehq/community-plugins`, store lint, reproducible builds, smoke test runner, AI review note, `plugin publish`, reviewer guide, report button, kill list in use | a first outside author's plugin, reviewed and listed |
| M4 Accounts | GitHub sign-in, ratings and reviews (built 2026-12-24, §8.2), the author page with installs by day at `socode.dev/plugins/authors/<login>` (live 2026-12-25; `authors` can therefore never be a publisher's login), the Verified badge (shown wherever the catalog marks an author; nobody is marked yet) | — |
| M5 Control | per-project switches (built 2026-12-24); plugin monitor, safe start, culprit finder and active install counts (built 2026-12-26, §8.3, §11.2, §11.3; ships with the next release) | — |
| Later | private catalogs, Seatbelt for native, paid plugins | — |

## 16. Decisions

Decided 2026-12-20:

| Question | Decision |
|---|---|
| Store in the app | native, drawn by GPUI; the website mirrors it (§9.1) |
| What a star is | 1–5 ratings with reviews (§8.2) |
| Community `native` plugins | accepted from any author, one human approval (two until 2026-12-25), built by CI, never auto-merged (§7.1) |
| Auto-merge | yes, for Verified authors' updates without access growth, never `native` (§6.4) |
| Manifest format | JSON only, `socode-plugin.json` (§4.2) |
| Repositories | two: `socodehq/official-plugins`, `socodehq/community-plugins` (§4.1) |
| Web addresses | the store at `socode.dev/plugins` (author pages at `socode.dev/plugins/authors/<login>`), the docs at `socode.dev/docs/plugins`, the catalog and API at `plugins.socode.dev/v1/` (a stable address the app pins, apart from the site) |
| Who may rate | only accounts linked to an install that has the plugin, with the abuse rules of §8.2 |
| Verified authors | granted and removed by the reviewers team at its judgment, no written requirements, public record, never by approval alone (§6.5) |
| Reviewers | the project lead and the `socodehq` organization owners; the AI note pre-reviews every PR, a person always approves (§6.3) |
| Minimum SOCode | required, checked by CI against what the plugin uses, refused below it everywhere (§12.1) |
| Names | **plugin** for the item, **Plugins** for the place (the tab, "SOCode Plugins"); "extension" is left to the browser's Chrome extensions, "store" stays inside the code, "marketplace" waits for paid plugins |
| Official plugins at launch | Dracula, Excalidraw and agent-guard |
| Order | M1–M5 as in §15; private catalogs later |

Decided 2026-12-24:

| Question | Decision |
|---|---|
| Look of the store | the approved mockup (§9.4) |
| Automatic updates | off by default in the first release; an update that asks for more access always waits for a review (§12) |
| Settings → Plugins | everything moved to the Plugins screen; settings keep a link |

Decided 2026-12-25, for the community shelf:

| Question | Decision |
|---|---|
| Scope | all of M3 before the release; the repository, its CI and the Worker may go live earlier |
| Who may submit | everyone, as soon as the repository is public; by a pull request made by hand until `plugin publish` ships |
| Approvals | one person, for every tier (§6.3) |
| AI review note | on every PR by itself, with the project lead's Claude account and no spending limit; a serious finding blocks until a reviewer explains; a repository variable turns it off |
| Fast lane | built, but off until there are Verified authors and the checks have proven themselves |
| Reports | no sign-in; a copyright report needs contact details; a report never hides a plugin by itself |
| Refused | malware, broken plugins, copyright violations, obfuscated code, code downloaded and run after the review, undisclosed data collection, advertising, copies of a listed plugin; usefulness is not judged |
| Plugins for paid services | accepted when their page says so; selling inside a plugin is not |
| Brand names | allowed, except "SOCode" and "official" |
| Abandoned plugins | stay listed as long as they work |
