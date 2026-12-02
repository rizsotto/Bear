// SPDX-License-Identifier: GPL-3.0-or-later

//! Renders the compilers Bear recognizes as a human-readable list, for
//! `bear semantic --print-compilers`.
//!
//! Pure formatting over the generated [`RECOGNITION_PATTERNS`] table: no
//! I/O, no config lookup. Rows whose `description` is `None` are internal
//! helper executables (e.g. `cc1`, `swift-frontend`) that exist only so the
//! recognizer can route them to the right interpreter for ignoring; they
//! are not user-facing compilers and are skipped here. Compiler launcher
//! rows arrive in the same table as every compiler row, with the
//! literal type column `"launcher"` and a blank displayed alias (see
//! `build_rows`).

use super::compiler_recognition::RECOGNITION_PATTERNS;

/// Maximum output line width in columns. The executables column wraps on
/// `, ` boundaries to keep every line within this budget.
const WIDTH: usize = 100;

/// One renderable row: a human description, the config `as:` alias, and
/// the executable basenames that recognize it.
struct Row {
    description: &'static str,
    alias: String,
    executables: &'static [&'static str],
}

impl Row {
    /// The literal `as <alias>` label rendered in the second column. A
    /// blank alias (launcher rows, which carry no identity) renders as an
    /// empty string -- no `"as "` prefix at all.
    fn alias_column(&self) -> String {
        if self.alias.is_empty() { String::new() } else { format!("as {}", self.alias) }
    }
}

/// Renders the entry lines only -- no header, no version banner, no
/// trailing caveat; the caller (the CLI dispatcher) adds those. Ends with
/// a trailing newline.
pub fn print_compilers() -> String {
    let rows = build_rows();

    let col1_width = rows.iter().map(|r| r.description.len()).max().unwrap_or(0) + 2;
    let col2_width = rows.iter().map(|r| r.alias_column().len()).max().unwrap_or(0) + 2;

    let mut out = String::new();
    for row in &rows {
        render_row(row, col1_width, col2_width, &mut out);
    }
    out
}

/// Builds the row list from [`RECOGNITION_PATTERNS`], preserving its
/// order (compiler rows first, then launcher rows -- generation appends
/// them in that order) and skipping internal-only (`description: None`)
/// rows. The alias column shows the id verbatim, no cosmetic rewriting.
/// Launcher rows (`type_str == "launcher"`) render with a blank alias:
/// they carry no identity and no config `as:` spelling of their own.
fn build_rows() -> Vec<Row> {
    RECOGNITION_PATTERNS
        .iter()
        .filter_map(|&(type_str, executables, _cross_compilation, _versioned, description)| {
            description.map(|desc| {
                let alias = if type_str == "launcher" { String::new() } else { type_str.to_string() };
                Row { description: desc, alias, executables }
            })
        })
        .collect()
}

/// Appends one row's rendered lines to `out`: the first line carries the
/// description and alias columns, continuation lines (when the
/// executables list wraps) are blank in those columns, indented with
/// spaces to where the executables column begins.
fn render_row(row: &Row, col1_width: usize, col2_width: usize, out: &mut String) {
    let indent = col1_width + col2_width;
    let avail = WIDTH.saturating_sub(indent);
    let wrapped = wrap_executables(row.executables, avail);

    for (i, line) in wrapped.iter().enumerate() {
        if i == 0 {
            out.push_str(&format!(
                "{:col1_width$}{:col2_width$}{}\n",
                row.description,
                row.alias_column(),
                line
            ));
        } else {
            out.push_str(&format!("{:indent$}{}\n", "", line));
        }
    }
}

/// Greedily wraps `executables` (joined with `, `) into lines no longer
/// than `avail` columns, breaking only on `, ` boundaries. Mirrors plain
/// text wrapping: a line always holds at least one executable, even if
/// that single name alone exceeds `avail`.
fn wrap_executables(executables: &[&str], avail: usize) -> Vec<String> {
    let mut lines = Vec::new();
    let mut current = String::new();

    for (i, exe) in executables.iter().enumerate() {
        let is_last = i + 1 == executables.len();
        let piece = if is_last { (*exe).to_string() } else { format!("{}, ", exe) };
        let tentative = format!("{current}{piece}");

        if !current.is_empty() && tentative.trim_end().len() > avail {
            lines.push(current.trim_end().to_string());
            current = piece;
        } else {
            current = tentative;
        }
    }

    if !current.is_empty() {
        lines.push(current.trim_end().to_string());
    }

    lines
}

#[cfg(test)]
mod tests {
    use super::super::identity::CompilerType;
    use super::*;

    #[test]
    fn lists_a_known_compiler_with_its_alias_and_executables() {
        let result = print_compilers();

        assert!(result.contains("GCC"), "missing GCC description:\n{result}");
        assert!(result.contains("as gcc"), "missing gcc alias:\n{result}");
        assert!(result.contains("gcc, g++"), "missing gcc executables:\n{result}");
    }

    #[test]
    fn lists_the_launcher_rows_last_with_no_alias_text() {
        let result = print_compilers();

        assert!(result.contains("Compiler cache"), "missing compiler-cache description:\n{result}");
        assert!(
            result.contains("Distributed compiler"),
            "missing distributed-compiler description:\n{result}"
        );
        assert!(result.contains("ccache"), "missing launcher executable:\n{result}");

        // Still "last" as a group: every launcher description's byte offset
        // comes after a known compiler description's.
        let gcc_offset = result.find("GCC").expect("GCC row present");
        let cache_offset = result.find("Compiler cache").expect("Compiler cache row present");
        let distributed_offset =
            result.find("Distributed compiler").expect("Distributed compiler row present");
        assert!(cache_offset > gcc_offset, "launcher rows must come after compiler rows:\n{result}");
        assert!(distributed_offset > gcc_offset, "launcher rows must come after compiler rows:\n{result}");

        // No "as " text anywhere on a launcher row: check line-by-line so
        // column-alignment padding elsewhere in the table cannot false-positive.
        for line in result.lines().filter(|line| line.contains("ccache") || line.contains("distcc")) {
            assert!(!line.contains("as "), "launcher row must not render an alias column: {line:?}");
        }
    }

    #[test]
    fn omits_internal_helper_executables_and_ambiguous_bare_names() {
        let result = print_compilers();

        // Internal-only rows (description: None) must not surface.
        assert!(!result.contains("swift-frontend"), "internal swift helper leaked:\n{result}");
        assert!(!result.contains("cc1"), "internal gcc helper leaked:\n{result}");

        // The probed ambiguous basenames (cc, c++, CC) have no regex entry
        // at all, so they can never appear as a standalone executable-list
        // entry; a bare "cc" would only ever show up as part of another
        // token (e.g. "gcc"), never as its own comma-delimited entry.
        assert!(!result.contains(" cc,"), "bare 'cc' must not be listed:\n{result}");
        assert!(!result.contains(" c++,"), "bare 'c++' must not be listed:\n{result}");
    }

    #[test]
    fn every_line_fits_within_the_configured_width() {
        let result = print_compilers();

        for line in result.lines() {
            assert!(line.len() <= WIDTH, "line exceeds {WIDTH} columns ({} chars): {line:?}", line.len());
        }
    }

    /// Round-trip guard: every alias this renderer displays (`as <alias>`)
    /// must be a value the config `as:` field actually accepts. If a new
    /// compiler family's `type:` string in YAML and its `CompilerType`
    /// spelling ever drift apart, this test -- not a confused user
    /// copy-pasting a broken config -- catches it.
    #[test]
    fn every_displayed_alias_deserializes_as_a_compiler_type() {
        let aliases: Vec<String> = RECOGNITION_PATTERNS
            .iter()
            .filter_map(|&(type_str, _, _, _, description)| {
                description.map(|_| if type_str == "launcher" { String::new() } else { type_str.to_string() })
            })
            .filter(|alias| !alias.is_empty())
            .collect();

        for alias in aliases {
            let result = alias.parse::<CompilerType>();
            assert!(result.is_ok(), "alias '{alias}' does not resolve to a CompilerType: {result:?}");
        }
    }

    /// Launcher rows show no alias because a launcher is not a valid `as:`
    /// value: every launcher executable listed must be rejected as a family.
    #[test]
    fn no_launcher_executable_is_a_valid_compiler_type() {
        let executables: Vec<&str> = RECOGNITION_PATTERNS
            .iter()
            .filter(|&&(type_str, _, _, _, _)| type_str == "launcher")
            .flat_map(|&(_, executables, _, _, _)| executables.iter().copied())
            .collect();
        assert!(!executables.is_empty(), "expected at least one launcher row in RECOGNITION_PATTERNS");

        for name in executables {
            let result = name.parse::<CompilerType>();
            assert!(result.is_err(), "launcher executable '{name}' must not resolve to a CompilerType");
        }
    }
}
