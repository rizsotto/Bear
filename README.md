[![Packaging status](https://repology.org/badge/tiny-repos/bear-clang.svg)](https://repology.org/project/bear-clang/versions)
[![GitHub release](https://img.shields.io/github/release/rizsotto/Bear)](https://github.com/rizsotto/Bear/releases)
[![GitHub Release Date](https://img.shields.io/github/release-date/rizsotto/Bear)](https://github.com/rizsotto/Bear/releases)
[![Continuous Integration](https://github.com/rizsotto/Bear/workflows/CI/badge.svg)](https://github.com/rizsotto/Bear/actions)
[![Contributors](https://img.shields.io/github/contributors/rizsotto/Bear)](https://github.com/rizsotto/Bear/graphs/contributors)

ʕ·ᴥ·ʔ Build EAR
===============

Bear gives you working code navigation, autocomplete, and diagnostics on
any C/C++ project, whatever the build system. Prefix your build command
with `bear --` and it produces the `compile_commands.json` file that
Clang tooling (clangd, clang-tidy, and friends) needs to understand your
code.

The [JSON compilation database][JSONCDB] describes how each translation unit
is compiled. Bear captures the compiler invocations while your build runs
and writes the database for you - no changes to your build system required.

  [JSONCDB]: http://clang.llvm.org/docs/JSONCompilationDatabase.html

When to use Bear
-----------------

Bear is the tool of choice when the build system cannot produce a
compilation database for you:

- Make, autotools, or custom script builds - most of the C world.
- A build you cannot or do not want to modify: a third-party project,
  a codebase you are just exploring, a CI job.
- Unusual toolchains: embedded (ARM, TI, Microchip, QNX), HPC (Cray,
  Intel, NVIDIA, MPI wrappers), CUDA, cross-compilers, and compiler
  launchers such as ccache, distcc, and icecc.
- A build you cannot run at all: Bear reads `make -n` dry-run output or a
  saved build log instead.
- A database you already have: Bear cleans it up, merges it with others,
  or checks it in CI.

If your project uses CMake or Meson, they can export a compilation database
themselves, and Bazel has an extractor. Use that when it is available.

How to install
--------------

Bear is [packaged][REPOLOGY] for many distributions. Check your
distribution's package manager first. Alternatively, you can
[build it](INSTALL.md) from source.

How to use
----------

### Run your build

    bear -- <your-build-command>

Bear writes `compile_commands.json` to the current working directory. Pass
Bear's own options before `--`; everything after that is the build command.
A later run merges into the file, so you can rebuild only what changed. Use
`--overwrite` to start from scratch.

To run the build once and try several configurations, save the events and
make the database from them:

    bear intercept -o events.json -- make
    bear rewrite --overwrite -i events.json

### Use a database you already have

`bear rewrite` applies Bear's filters and settings to a database from CMake,
Ninja, Meson, or Bear, without a build. It removes launchers, drops
duplicates, missing sources and unknown compilers, can add entries for
headers, and merges several databases into one:

    bear rewrite -i core/build/compile_commands.json \
                 -i plugins/build/compile_commands.json \
                 -o compile_commands.json

`bear check` writes nothing. It reports what a rewrite would change, and
fails if there is anything, so a CI job can use it:

    bear check -i compile_commands.json

### Read a log

From a dry run or a saved build log:

    make -n | bear parse sh

For a build that Bear cannot intercept, such as one with statically linked
tools, record it on Linux with `strace`. Then:

    bear parse strace -i build.log

### Find out why an entry is missing or wrong

`bear explain` shows how Bear reads each command, and which rule drops it.
It does not check for duplicates or missing sources:

    bear explain -i events.json
    bear explain -- gcc -c main.c

### Configure

Bear works without a configuration file. To filter sources, name a compiler
Bear does not know, or change how entries are written, start from a commented
file:

    bear config init > bear.yml

For more, run `bear --help` or read the man page. The
[documentation site][DOCS] has recipes for build systems, platforms and
toolchains, and the full configuration reference.

Limitations
-----------

Bear works on Linux, Android, macOS, FreeBSD, OpenBSD, NetBSD,
DragonFly BSD, and Windows.

Each operating system and build system imposes constraints on how Bear can
run and which interception method is available, and those affect the final
output. The [documentation site][DOCS] describes the available options and
each option's limitations.

Acknowledgments
---------------

Bear is kept going by people who chip in. Thank you.

- [@maflcko](https://github.com/maflcko) for past sponsorship.
- [Anthropic](https://claude.ai/) for a free Claude subscription, which
  supported development work.

Problem reports
---------------

Before opening a new problem report, please check the documentation to see if
your problem is a known issue with a documented workaround. It's also helpful
to look at older (possibly closed) [issues][ISSUES] before opening a new one.

If you decide to report a problem, please provide as much context as possible
to help reproduce the error. If you just have a question about usage, please
don't be shy; ask your question in an issue or in our [chat][CHAT].

If you've found a bug and have a fix for it, please share it by opening a pull
request.

Please follow the [contribution guide][GUIDE] when you do.

  [ISSUES]: https://github.com/rizsotto/Bear/issues
  [DOCS]: https://rizsotto.github.io/Bear/
  [CHAT]: https://gitter.im/rizsotto/Bear/discussions
  [GUIDE]: https://github.com/rizsotto/Bear/blob/master/CONTRIBUTING.md
  [REPOLOGY]: https://repology.org/project/bear-clang/versions