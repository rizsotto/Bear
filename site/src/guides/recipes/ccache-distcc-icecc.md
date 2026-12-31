<!-- Diataxis type: how-to -->

# Use Bear with ccache, distcc, or icecc

In the common case Bear needs no configuration for a launcher in front of
a compiler. Run the build exactly as you already do, launcher and all:

```sh
bear -- ccache gcc -c main.c -o main.o
```

produces this entry in `compile_commands.json`:

```json
[
  {
    "file": "main.c",
    "arguments": ["gcc", "-c", "main.c", "-o", "main.o"],
    "directory": "/path/to/project",
    "output": "main.o"
  }
]
```

The `ccache` token is gone, and the compiler name stays as the build
wrote it: `gcc`, `cc` or `/usr/bin/gcc`. distcc, icecc and sccache are
dropped the same way, in preload and in wrapper mode.

## The ccache masquerade case

Some distributions (Fedora, Arch, Gentoo) put a directory of symlinks to
ccache ahead of the real compilers on `PATH`, so a plain `cc` or `gcc`
runs ccache although the build never names it. You need to configure
nothing for this. What Bear records depends on the interception mode
([`intercept.mode`](../../reference/configuration.md#intercept)).

With preload, on a host where `/usr/lib64/ccache/cc` is a symlink to
`ccache`:

```sh
bear -- cc -c main.c -o main.o
```

records `"cc"` as the compiler, not resolved past the symlink. Bear probes
`--version` to pick the flag rules for `cc` (see [Supported
compilers](../../reference/supported-compilers.md#ambiguous-names)).

With the wrapper mechanism, when `PATH` or `CC` leads to the masquerade
directory, Bear records the absolute path of the real compiler behind it.
ccache does not run for the wrapped compilers, so a build under Bear gets
no caching from the masquerade.

## What does not work

- **A launcher wrapping another launcher** (`ccache distcc gcc -c
  main.c`) produces no entry. The compiler may still be recorded when the
  inner launcher runs it.
- **A launcher whose argument is not a recognized compiler** (`ccache
  make all`), or with no argument at all, produces no entry.
- **`icerun`**, from icecream, runs arbitrary commands on the cluster and
  is not treated as a launcher.

## A launcher under another name

Bear recognizes a launcher by its own name only: `ccache`, `distcc`,
`sccache`, or `icecc`. A renamed launcher gets no entry of its own, and
the configuration cannot teach Bear its name. Bear refuses a `recognize`
item that sets `as` to a launcher, and an item that gives the renamed
launcher a compiler family records it as if it were the compiler.

With the preload mechanism, the compiler that the renamed launcher runs
is still recorded, as an entry of its own. Do not list the renamed
launcher in `recognize`. See [Configure
Bear](../../reference/configuration.md#recognize).

See also [Supported compilers](../../reference/supported-compilers.md) for
the recognized names, [Troubleshooting](../troubleshooting.md), and the
[Recipes](index.md) index.
