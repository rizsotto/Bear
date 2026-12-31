<!-- Diataxis type: how-to -->

# Install Bear

Install Bear with your platform's package manager:

```sh
# Debian / Ubuntu
sudo apt install bear

# Fedora
sudo dnf install bear

# openSUSE
sudo zypper install Bear

# Arch Linux
sudo pacman -S bear

# macOS (Homebrew)
brew install bear

# FreeBSD
pkg install bear
```

Then confirm it is on your `PATH`:

```sh
bear --version
```

Distribution packages often lag several releases behind. Compare that
version with the [latest release][latest-release], and build the current
release from source before reporting a bug. The [Repology
page][repology] shows which distributions package Bear and at which
version. Bear is not published on crates.io, so `cargo install bear`
will not find it.

## Build from source

Follow [`INSTALL.md`][install] in the repository for prerequisites (the
Rust toolchain and a C compiler) and the full steps. The short version:

```sh
cargo build --release
./scripts/install.sh
```

`scripts/install.sh` installs to `/usr/local` when run as root, and to
`$HOME/.local` otherwise, so no `sudo` is needed. Set `PREFIX` to change
that:

```sh
sudo PREFIX=/usr ./scripts/install.sh
```

## `DESTDIR` for packaging, separately from `PREFIX`

`PREFIX` is the final, on-system path. The installed `bear` script embeds
the driver path under it, so `PREFIX` must match where the package runs,
not where it is built. `DESTDIR` is a staging root put in front of every
install path, for building a package without touching the real system.
It must be an absolute path. A distribution package sets both:

```sh
DESTDIR=/tmp/pkgroot PREFIX=/usr ./scripts/install.sh
```

## `LIBEXECDIR` for distributions without `libexec`

By default the helper binaries and the preload library go into
`$PREFIX/libexec/bear/`. Distributions without a `libexec` directory set
`LIBEXECDIR` to the directory that should hold `bear/` instead. It is an
on-system path too, and `DESTDIR` still goes on top:

```sh
DESTDIR=/tmp/pkgroot PREFIX=/usr LIBEXECDIR=/usr/lib ./scripts/install.sh
```

It needs no matching build-time setting: `bear-driver` finds its
siblings relative to its own location.

## `INTERCEPT_LIBDIR` must match between build and install

On systems that use `lib64` or another non-default library directory
name, set `INTERCEPT_LIBDIR` for both the build and the install step,
so `bear-driver` finds the preload library where it actually ends up:

```sh
INTERCEPT_LIBDIR=lib64 cargo build --release
INTERCEPT_LIBDIR=lib64 ./scripts/install.sh
```

If the two differ, Bear still installs without complaint, but preload
interception silently fails: the database comes out empty or short, and
Bear exits `0` (see [Exit status](reference/exit-status.md#notes)).
[Bear on
Linux](platforms/linux.md#installing-the-preload-library-to-a-non-standard-lib-directory)
has the commands for the common `lib64` case.

## Platform-specific notes

Some platforms limit how Bear intercepts a build:

- [Bear on Linux, WSL2, and Docker](platforms/linux.md)
- [Bear on macOS](platforms/macos.md)
- [Bear on Windows](platforms/windows.md)
- [Bear on BSD](platforms/bsd.md)

## Next steps

Once `bear --version` works, follow
[Getting started with Bear](tutorials/getting-started.md) for the first real run,
or jump straight to a [recipe](guides/recipes/index.md) for your build system.

  [repology]: https://repology.org/project/bear-clang/versions
  [install]: https://github.com/rizsotto/Bear/blob/master/INSTALL.md
  [latest-release]: https://github.com/rizsotto/Bear/releases/latest
