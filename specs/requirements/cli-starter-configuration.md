---
title: Starter configuration file
status: implemented
---

## Intent

A user who wants a configuration file needs a place to start. Bear
prints a starter file that lists every key it knows, so the user sees
what can be set without opening the manual. The starter changes nothing
until the user edits it: saved as is, it means the built-in defaults.
Bear prints it and nothing else, so the user decides the file name and
where it goes.

## Acceptance criteria

- **Given** a request for the starter configuration, **when** Bear runs,
  **then** standard output holds the starter file, Bear exits `0`, and
  no file is written.
- **Given** the starter file saved as the configuration file, **when**
  Bear reads it, **then** the configuration is the same as the built-in
  defaults.
- **Given** the starter file, **when** the user reads it, **then** only
  the schema version is live. Every key Bear knows appears commented
  out: a setting at its default, and a list of rules as an example.
- **Given** a request for the starter configuration, **when** the
  command line names a configuration file or gives a one-off override,
  **then** the command line is malformed, and Bear prints no starter
  file.
- **Given** a request for the starter configuration, **when** Bear
  runs, **then** no configuration file is read, so a broken file in
  the search path does not matter.

The key names and the meaning of each key are owned by
[`cli-configuration-file`](cli-configuration-file.md) and the man page.

## Rationale

- [One home per setting](../rationale/cli-and-config-design.md)
