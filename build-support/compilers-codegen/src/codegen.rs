// SPDX-License-Identifier: GPL-3.0-or-later

use anyhow::{Result, bail};

use crate::yaml_types::Count;

/// Parse a pattern string into a FlagPattern Rust expression.
///
/// `count: rest` only makes sense for an exact token, so any other pattern
/// form ignores it. `FlagMatch::validate` rejects that combination.
pub fn pattern_to_rust(pattern: &str, count: Option<Count>) -> String {
    let rest = count == Some(Count::Rest);
    let count = match count {
        Some(Count::Fixed(n)) => Some(n),
        _ => None,
    };
    if let Some(flag) = pattern.strip_suffix("{ }*") {
        format!("FlagPattern::ExactlyWithGluedOrSep(\"{}\")", flag)
    } else if let Some(flag) = pattern.strip_suffix("{=}*") {
        format!("FlagPattern::ExactlyWithEqOrSep(\"{}\")", flag)
    } else if let Some(flag) = pattern.strip_suffix("{:}*") {
        format!("FlagPattern::ExactlyWithColonOrSep(\"{}\")", flag)
    } else if let Some(flag) = pattern.strip_suffix(":*") {
        format!("FlagPattern::ExactlyWithColon(\"{}\")", flag)
    } else if let Some(flag) = pattern.strip_suffix("=*") {
        if let Some(n) = count {
            format!("FlagPattern::Prefix(\"{}=\", {})", flag, n)
        } else {
            format!("FlagPattern::ExactlyWithEq(\"{}\")", flag)
        }
    } else if let Some(flag) = pattern.strip_suffix('*') {
        format!("FlagPattern::Prefix(\"{}\", {})", flag, count.unwrap_or(0))
    } else if rest {
        format!("FlagPattern::Rest(\"{}\")", pattern)
    } else {
        format!("FlagPattern::Exactly(\"{}\", {})", pattern, count.unwrap_or(0))
    }
}

/// Map a pass-effect string to its Rust `PassEffect` expression.
fn effect_to_rust(effect: &str) -> Result<&'static str> {
    match effect {
        "configures_preprocessing" => Ok("PassEffect::Configures(CompilerPass::Preprocessing)"),
        "configures_compiling" => Ok("PassEffect::Configures(CompilerPass::Compiling)"),
        "configures_assembling" => Ok("PassEffect::Configures(CompilerPass::Assembling)"),
        "configures_linking" => Ok("PassEffect::Configures(CompilerPass::Linking)"),
        "stops_at_preprocessing" => Ok("PassEffect::StopsAt(CompilerPass::Preprocessing)"),
        "stops_at_compiling" => Ok("PassEffect::StopsAt(CompilerPass::Compiling)"),
        "stops_at_assembling" => Ok("PassEffect::StopsAt(CompilerPass::Assembling)"),
        "info_and_exit" => Ok("PassEffect::InfoAndExit"),
        "driver_option" => Ok("PassEffect::DriverOption"),
        "none" => Ok("PassEffect::None"),
        other => bail!("unknown result value '{}'", other),
    }
}

/// Map a pass name to its Rust `CompilerPass` expression. `FlagEntry::validate`
/// has already rejected any other name.
fn pass_to_rust(pass: &str) -> &'static str {
    match pass {
        "compiling" => "CompilerPass::Compiling",
        "linking" => "CompilerPass::Linking",
        // FlagEntry::validate allows only these two passes.
        other => unreachable!("validate rejects pass '{other}'"),
    }
}

/// Map a flag result string to its Rust `RuleKind` expression. `pass` names
/// the pass that writes the file of an `output` rule. `language` is the
/// language an `input` rule forces, or the one a `sets_language_of_call`
/// rule sets. The input must have passed `FlagEntry::validate`.
pub fn rule_to_rust(result: &str, pass: Option<&str>, language: Option<&str>) -> Result<String> {
    match (result, pass, language) {
        ("output", Some(pass), _) => Ok(format!("RuleKind::Output(Some({}))", pass_to_rust(pass))),
        ("input", None, None) => Ok("RuleKind::Input(None)".to_string()),
        ("input", None, Some(language)) => Ok(format!("RuleKind::Input(Some(\"{}\"))", language)),
        ("sets_language_of_call", None, Some(language)) => {
            Ok(format!("RuleKind::SetsCallLanguage(\"{}\")", language))
        }
        // FlagEntry::validate requires a language for this result.
        ("sets_language_of_call", None, None) => unreachable!("validate requires a language here"),
        ("sets_language", None, None) => Ok("RuleKind::SetsLanguage".to_string()),
        ("output", None, None) => Ok("RuleKind::Output(None)".to_string()),
        (other, None, None) => Ok(format!("RuleKind::Effect({})", effect_to_rust(other)?)),
        // FlagEntry::validate allows a pass only on output, a language only on input.
        _ => unreachable!("validate rejects a pass or language on result '{result}'"),
    }
}
