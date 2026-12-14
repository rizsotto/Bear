---
title: Effective configuration
status: implemented
---

## Intent

A user who wonders what a run would do wants to see the configuration
Bear would use, with the file it came from, what the file left out, and
what a one-off override changed. The same request tells a user whether a
file is usable, in CI or by hand, without a build. Bear prints the
configuration and nothing else, so it can be read, kept, or checked.

## Acceptance criteria

- **Given** a usable configuration, **when** the user asks for the
  effective configuration, **then** standard output holds the
  configuration Bear would use for a run, as YAML that Bear reads back as
  the same configuration. Bear exits `0` and writes nothing to standard
  error.
- **Given** a request for the effective configuration, **when** Bear
  prints it, **then** the output starts with a comment naming the file
  used and how it was found: named on the command line, in the current
  directory, in a parent directory, or in the user configuration
  directory. With no file, the comment says the built-in defaults apply.
- **Given** a setting that the file leaves out, **when** Bear prints the
  effective configuration, **then** the setting shows its value marked as
  the default. For the interception mechanism that is this platform's
  default.
- **Given** a setting changed by a one-off override, **when** Bear prints
  the effective configuration, **then** the setting is marked as changed
  by the override.
- **Given** a list of rules that is off, **when** Bear prints the
  effective configuration, **then** it shows as one comment line.
- **Given** a file with relative paths in its rules, **when** Bear prints
  the effective configuration, **then** the paths show as Bear uses them,
  and a comment names the directory they start from.
- **Given** a file Bear cannot use, **when** the user asks for the
  effective configuration, **then** Bear exits non-zero, standard output
  is empty, and the diagnostic is the one every run mode prints for that
  file, compiler-spelling and launcher errors included.
- **Given** a request for the effective configuration, **when** Bear
  runs, **then** it reads no file other than the configuration file,
  writes no file, and runs no build.

Which file is used, and how a file is found, is owned by
[`cli-configuration-file`](cli-configuration-file.md). The diagnostic is
owned by [`cli-diagnostic-format`](cli-diagnostic-format.md).

## Rationale

- [One home per setting](../rationale/cli-and-config-design.md)
