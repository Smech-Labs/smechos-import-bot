# smechos-import-bot

Imports Fedora dist-git recipes, unmodified, into
[smechos-rpm-recipes-upstream-rebuild](https://github.com/Smech-Labs/smechos-rpm-recipes-upstream-rebuild),
and pushes as a GitHub App. Rust, no crates; it calls `git`, `curl` and `openssl`.

```
smechos-import-bot import --target ~/work/smechos-rpm-recipes-upstream-rebuild --push bash kate
smechos-import-bot import --list packages.txt --push
smechos-import-bot token          # checks the App login, prints the expiry, never the token
```

For each package it shallow-clones `src.fedoraproject.org/rpms/<name>` (branch `rawhide`), copies every tracked
file into `<name>/`, writes `FEDORA-COMMIT`, and makes one commit for that package. A package whose Fedora
commit is already recorded is skipped, so repeated runs change nothing. A package Fedora no longer has fails
loudly and leaves the repository alone.

## GitHub App authentication

The bot holds one long-lived secret, the App's private key. Everything else is short-lived:

1. It signs a JWT (RS256, valid 9 minutes) with the key, using `openssl`.
2. It exchanges the JWT for an installation token (valid 1 hour).
3. It caches the token with its expiry (file mode 0600) and mints a new one when fewer than 10 minutes remain,
   so a long run never meets an expired token.
4. `git push` gets the token through this program as a git credential helper. The token is never put on a
   command line, never printed and never written to a log.

Setup: create a GitHub App on the Smech-Labs organization with repository permissions Contents (read and
write), Metadata (read) and Workflows (read and write), install it on the two recipe repositories, generate a
private key, store it outside every repository with mode 600, and set:

```
SMECHBOT_APP_ID=<numeric App ID>
SMECHBOT_KEY=/path/to/app-private-key.pem
SMECHBOT_INSTALLATION_ID=<optional; looked up from the organization if unset>
```

Key rotation: GitHub allows several keys per App. Add the new key, switch `SMECHBOT_KEY`, run
`smechos-import-bot token`, then delete the old key in the App settings.

## Test

`cargo test --release` (needs `git` and `openssl`). The tests build fake Fedora repositories and import from
them, and check the JWT's claims and signature against the key's public half.

## Deployment (CX33, as a container)

The bot runs on the Hetzner CX33 as a Docker container started by a systemd timer; nothing is installed on the
host except the unit files and an unprivileged `smechbot` user that owns the state and the key.

- `Dockerfile`: `ubuntu:24.04` plus git, curl, openssl and the prebuilt binary. The binary must be built against
  glibc 2.39 or older (Debian 13 or Ubuntu 24.04), not a newer distribution's.
- The container runs as the `smechbot` uid with a read-only root filesystem, no capabilities, no new privileges,
  and limits of 1 GB memory, 1 CPU and 256 processes.
- Mounted in, not baked in: `/var/lib/smechos-import` (checkout and token cache), the App key
  (`/etc/smechos-import/app-key.pem`, read-only, mode 600) and `packages.txt` (read-only).
- `deploy/install.sh` builds the image and installs the unit; the timer stays disabled until you enable it.
- With nothing listed in `packages.txt` a run exits successfully without contacting anyone.

The CX33's root disk is small and shared (Authentik's Postgres lives on it), so the bot stops when the disk has
less than 6 GB free (`--min-free-gb`), and the runner refuses to start under the same limit.
