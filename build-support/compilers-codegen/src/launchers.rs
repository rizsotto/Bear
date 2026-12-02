// SPDX-License-Identifier: GPL-3.0-or-later

use crate::yaml_types::{Count, LauncherTable};

/// Generate `LAUNCHER_NAMES` (every launcher's recognized executables,
/// flattened and sorted for deterministic output) and `LAUNCHER_OPTIONS`
/// (per-executable argv options to skip before the real compiler, emitted
/// only for launchers that declare any -- today, distcc).
///
/// `launcher_tables` is `(yaml_file, LauncherTable)` pairs, sorted by file
/// name by the caller; launcher tables carry no identity block, so "launcher
/// name" here means an executable listed under `recognize[].executables`.
pub fn generate_launchers(launcher_tables: &[(String, LauncherTable)]) -> String {
    let mut names: Vec<&str> = launcher_tables
        .iter()
        .flat_map(|(_, table)| table.recognize.iter())
        .flat_map(|entry| entry.executables.iter())
        .map(|s| s.as_str())
        .collect();
    names.sort();

    let mut out = String::new();
    out.push_str("// Generated from compilers/*.yaml -- DO NOT EDIT\n");
    out.push_str(&format!(
        "pub(super) static LAUNCHER_NAMES: &[&str] = &[{}];\n",
        names.iter().map(|n| format!("\"{}\"", n)).collect::<Vec<_>>().join(", ")
    ));

    out.push_str("// (name, &[(option, arity)]) -- arity = following argv tokens consumed\n");
    out.push_str("pub(super) static LAUNCHER_OPTIONS: &[(&str, &[(&str, u32)])] = &[\n");
    for (_, table) in launcher_tables {
        if table.options.is_empty() {
            continue;
        }
        let opts: Vec<String> = table
            .options
            .iter()
            .map(|opt| {
                let arity = match opt.match_.count {
                    Some(Count::Fixed(n)) => n,
                    _ => 0,
                };
                format!("(\"{}\", {})", opt.match_.pattern, arity)
            })
            .collect();
        for entry in &table.recognize {
            for exe in &entry.executables {
                out.push_str(&format!("    (\"{}\", &[{}]),\n", exe, opts.join(", ")));
            }
        }
    }
    out.push_str("];\n");

    out
}
