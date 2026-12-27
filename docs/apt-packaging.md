# Installing and Publishing `pyro` with `apt`

This guide covers installing, updating, and upgrading `pyro` (and `pyro-interp`) on Debian/Ubuntu with `sudo apt`, as well as building `.deb` packages and publishing a signed APT repository.

## Quickest Way: One-Command Install

```bash
curl -fsSL https://raw.githubusercontent.com/Tushar-CodeSpace/pyro/main/install.sh | bash
```

`install.sh` automatically chooses the best available path:

1. Signed APT repository (`sudo apt-get install -y pyro`) when published.
2. Latest GitHub Release `.deb` matching your architecture.
3. Source build into `~/.local/share/pyro` symlinked to `~/.local/bin` (force with `PYRO_FROM_SRC=1`).

## Option A: Install and Upgrade from a Local `.deb`

Works immediately with no remote APT repo required:

```bash
# Build dist/pyro_<version>_<arch>.deb (defaults to latest git tag)
bash scripts/build-deb.sh

# Install (or pass an explicit version: bash scripts/build-deb.sh 0.3.0)
bash scripts/install-apt.sh --local dist/pyro_*.deb
```

Both binaries are installed into `/usr/bin/`:

- `/usr/bin/pyro` (Stage-1 `.py` static native compiler)
- `/usr/bin/pyro-interp` (bundled dynamic Python 3 subset bytecode interpreter)

To upgrade later from a newer `.deb`:

```bash
bash scripts/install-apt.sh --local dist/pyro_<new_version>_<arch>.deb
```

To uninstall:

```bash
sudo apt remove pyro
```

## Option B: Install and Upgrade from the Signed APT Repository

Once the repository's `gh-pages` APT feed is published (see Maintainer Setup below):

### One-Time Setup and Install

Using the helper script:

```bash
bash scripts/install-apt.sh
```

Or manually:

```bash
sudo mkdir -p /etc/apt/keyrings
curl -fsSL https://tushar-codespace.github.io/pyro/apt/pyro.gpg \
  | sudo tee /etc/apt/keyrings/pyro.gpg >/dev/null
echo "deb [signed-by=/etc/apt/keyrings/pyro.gpg] https://tushar-codespace.github.io/pyro/apt stable main" \
  | sudo tee /etc/apt/sources.list.d/pyro.list >/dev/null

sudo apt update
sudo apt install pyro
```

### Update and Upgrade

```bash
sudo apt update && sudo apt upgrade pyro
```

Or with the helper script:

```bash
bash scripts/install-apt.sh --upgrade
```

### Rust Toolchain Prerequisite

The `.deb` package declares `Depends: libc6` and `Recommends: rustc`. This avoids forcing `rustup` users onto a conflicting distro `rustc` package. Make sure `rustc` is on your `PATH` (via `rustup` or `sudo apt install rustc`) before running `pyro build` or `pyro run`.

## Scripts Reference

| Script | Purpose |
| :--- | :--- |
| `scripts/build-deb.sh [version]` | Builds `pyro` and `pyro-interp` in `--release` mode and packages `dist/pyro_<version>_<arch>.deb` (includes `LICENSE` as `/usr/share/doc/pyro/copyright`). |
| `scripts/install-apt.sh` | Configures `/etc/apt/keyrings/pyro.gpg` and `/etc/apt/sources.list.d/pyro.list`, then installs `pyro` via `apt`. |
| `scripts/install-apt.sh --upgrade` | Runs `sudo apt update` and `sudo apt install --only-upgrade -y pyro`. |
| `scripts/install-apt.sh --local <file.deb>` | Installs or upgrades `pyro` from a local `.deb` file via `apt`. |
| `scripts/build-apt-repo.sh <deb_dir> <apt_out_dir>` | Builds `pool/`, `Packages`, `Packages.gz`, `Release`, `Release.gpg`, `InRelease`, and `pyro.gpg` using `dpkg-scanpackages`, `apt-ftparchive`, and `gpg`. |

Environment overrides:

- `ARCH`: Override target Debian architecture in `scripts/build-deb.sh` (defaults to `dpkg --print-architecture`).
- `OUT_DIR`: Override output directory in `scripts/build-deb.sh` (defaults to `dist/`).
- `PYRO_APT_URL`: Override APT repository base URL in `scripts/install-apt.sh`.
- `APT_GPG_KEY_ID` / `APT_GPG_PASSPHRASE`: Select the signing key and optional passphrase in `scripts/build-apt-repo.sh`.

## Maintainer Setup (One-Time GitHub Pages APT Hosting)

The workflow `.github/workflows/apt-release.yml` runs automatically on every `v*` tag push (and via manual `workflow_dispatch`):

1. Builds `dist/pyro_<version>_<arch>.deb` and uploads it as a workflow artifact.
2. Attaches the `.deb` to the matching GitHub Release on tag pushes.
3. If `APT_GPG_PRIVATE_KEY` is set, merges previous `.deb` versions from `gh-pages`, regenerates the signed APT repository with `scripts/build-apt-repo.sh`, and pushes it to `gh-pages`.

To enable step 3:

1. Generate a dedicated GPG signing key:
   ```bash
   gpg --full-generate-key
   gpg --armor --export-secret-keys <KEY_ID>
   ```
2. Add repository secrets under **Settings -> Secrets and variables -> Actions**:
   - `APT_GPG_PRIVATE_KEY` (required): ASCII-armored private key from above.
   - `APT_GPG_KEY_ID` (optional): Key fingerprint/ID if more than one secret key is imported.
   - `APT_GPG_PASSPHRASE` (optional): Passphrase if the key is encrypted.
3. Enable GitHub Pages under **Settings -> Pages** with source set to the `gh-pages` branch (root `/`).
4. Push a `v*` tag (or trigger **APT Release** manually via `workflow_dispatch`).
