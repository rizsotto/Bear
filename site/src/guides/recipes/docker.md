<!-- Diataxis type: how-to -->

# Run Bear inside a Docker container

Run Bear inside the container, as part of the build it observes, the same
way you would on a bare host:

```dockerfile
RUN bear -- make -j4
```

or against an already-running container:

```sh
docker exec my-container sh -c "bear -- make -j4"
```

This is the working answer for the common case: a normal, dynamically
linked build toolchain, building for the container's own architecture.
One problem is specific to containers: the paths Bear records belong to
the container's filesystem, not the host's.

## Installing Bear in the image

Add Bear to the image the same way you would install it anywhere else:
your distribution's package if it carries a current-enough one, or a
source build otherwise. [Install Bear](../../installation.md) covers both;
a source build inside a `Dockerfile` follows the same three commands as
[`INSTALL.md`][install]:

```dockerfile
# Install the Rust toolchain, a C compiler, and lld or mold first
# (see INSTALL.md for the exact prerequisites for your base image).
COPY . /src
WORKDIR /src
RUN cargo build --release && ./scripts/install.sh
```

Build Bear in the same image (or one with the same libc) it will run in.
The preload library is a compiled shared object, so a copy built
elsewhere only works if that build's libc is no newer than the image's,
the same ABI constraint [Troubleshooting](../troubleshooting.md)
describes for cross-compilation.

## Why the build has to run inside the container

`bear -- docker exec ...` from the host does not work: `docker exec`
hands the command to the Docker daemon, which runs it in the container's
own process tree, one the host-side Bear process never sees, so it never
observes the compiler invocations. [Bear on Linux, WSL2, and
Docker](../../platforms/linux.md) explains this in full.

## What the container needs for preload interception

[Preload mode](../../reference/configuration.md#intercept) works inside
a container with no extra privileges: `LD_PRELOAD` is a plain
dynamic-linker feature, not a ptrace-based interception, so it needs no
`--privileged` flag and no added capabilities. It does need:

- a dynamic linker in the image. A `scratch` or fully static final image
  has none, so a build that runs in such an image cannot use preload
  mode there; build in a normal base image instead, or use wrapper mode
  (below).
- the container's libc to match what Bear's preload library was built
  against, per the ABI note above.
- a build tool that is itself dynamically linked. A statically linked
  build tool never loads the dynamic linker, so its own `exec()` calls
  are invisible to preload the same way they are on a bare host; this is
  not a Docker-specific limitation.

When Bear runs as root, as it does in most containers, it opens the
report socket to all users, so a build that drops to a build user is
still captured. Set
[`intercept.socket.access`](../../reference/configuration.md#intercept)
to `owner` to lock it down.

## When to fall back to wrapper mode

If the build tool inside the container is statically linked (a Go build
using cgo is the common case; see [How Bear
works](../../understanding/how-it-works.md)), set wrapper mode in
the configuration file the build reads:

```yaml
schema: 5
intercept:
  mode: wrapper
```

As on any platform, a "configure" step that discovers compilers before
the real build runs must itself run under Bear so it discovers the
wrapper; see [Bear produces an empty
compile_commands.json](empty-compilation-database.md#wrapper-mode-the-build-never-picks-up-the-wrapper).

## The path-mapping problem

By default Bear records `directory` and `file` exactly as the build used
them, with no transformation
([`entry.directory.path` and
`entry.file.path`](../../reference/configuration.md#entrydirectory-and-entryfile)). Inside
a container that path is almost always absolute under the container's
own filesystem root, for example `/src/main.c`. clangd, clang-tidy, and
similar tools normally run on the host, where `/src` does not exist; a
`compile_commands.json` copied out of the container as-is points at
files the host-side tool cannot find.

Three ways to deal with it, in order of how little they change:

- **Bind-mount the project at the same absolute path inside the
  container as on the host**, so the recorded paths are already correct
  on both sides:

  ```sh
  docker run -v "$(pwd):$(pwd)" -w "$(pwd)" myimage bear -- make
  ```

  This needs no post-processing and is the simplest fix when the host
  and container can agree on a path.
- **Remap the path prefix**, when the layouts cannot match (a different
  OS, or a host path the container cannot mount at the same location).
  See below.
- **Run the editor and language server inside the container too** (a
  dev-container setup), so nothing outside the container ever reads the
  database, and the mismatch does not arise.

## Remap the container path to the host path

Tell Bear which prefix to replace with
[`entry.paths.remap`](../../reference/configuration.md#entrypaths)
maps a `from` prefix to a `to` prefix. The reference says which paths
the rule changes and which it leaves alone, such as `-I`.

### Capture in the container, rewrite on the host

This is the recommended flow. The container records the database
untouched, and the host maps the paths. Give the rule on the host step
only, with `--set`, so a `bear.yml` that the container also reads does
not remap there:

```sh
# in the container
bear -o raw.json -- make
```

```sh
# on the host, in the project directory
bear --set 'entry.paths.remap=[{from: /src, to: .}]' rewrite --no-local-lookups -i raw.json
```

A relative `to` in `--set` starts from the directory Bear runs in, here
the project directory. `--no-local-lookups` tells Bear the input comes
from another machine, so it does not look up files or programs there
that are not on the host. The result is `compile_commands.json` in the
current directory. You can rewrite the same `raw.json` again with
another configuration, without running the build again.

### Remap in the container, in one step

When there is no host-side step, give the rule to the run in the
container (or keep it in a `bear.yml` the container reads). The `to` side is the host path, for example the path the
project is mounted at on the host:

```sh
bear --overwrite --set 'entry.paths.remap=[{from: /src, to: /home/me/proj}]' -- make
```

Use `--overwrite` on every such run. Appending, which is the default,
merges the new entries into the existing database, and the old entries
carry host paths that the container does not have. Bear rejects remap
with appending when the existing database is not empty and the run
reads this machine's files, as it does in the container. A run with
`--overwrite` replaces the file and reads nothing from it, so a rebuild
is not merged with the earlier result.

Related: [Bear on Linux, WSL2, and Docker](../../platforms/linux.md) for
the platform-level notes, [Troubleshooting](../troubleshooting.md) for a
database that comes out wrong, and the [Recipes](index.md) index for
other tasks.

  [install]: https://github.com/rizsotto/Bear/blob/master/INSTALL.md
