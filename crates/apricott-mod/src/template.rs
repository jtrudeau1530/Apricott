//! LCD text templates (`"{wave} {freq}"`) and param value formatting.

use crate::manifest::{Param, ParamKind};

/// Characters the 5x7 LCD has glyphs for (text is upper-cased first).
pub const LCD_GLYPHS: &str = " !#&'()*+,-./0123456789:<=>?ABCDEFGHIJKLMNOPQRSTUVWXYZ[]_";

/// A piece of a template.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Piece<'a> {
    Text(&'a str),
    Field(&'a str),
}

/// Split a template into text and `{field}` pieces.
pub fn parse(t: &str) -> Result<Vec<Piece<'_>>, String> {
    let mut out = Vec::new();
    let mut rest = t;
    while !rest.is_empty() {
        match (rest.find('{'), rest.find('}')) {
            (Some(o), Some(c)) if o < c => {
                if o > 0 {
                    out.push(Piece::Text(&rest[..o]));
                }
                let field = rest[o + 1..c].trim();
                if field.is_empty() || field.contains('{') {
                    return Err(format!("empty or broken field in \"{t}\""));
                }
                out.push(Piece::Field(field));
                rest = &rest[c + 1..];
            }
            (None, None) => {
                out.push(Piece::Text(rest));
                break;
            }
            _ => return Err(format!("unmatched brace in \"{t}\"")),
        }
    }
    Ok(out)
}

/// Fill a template; fields `lookup` doesn't know stay as `{field}`.
pub fn render(t: &str, lookup: impl Fn(&str) -> Option<String>) -> String {
    let Ok(pieces) = parse(t) else { return t.to_string() };
    pieces
        .into_iter()
        .map(|p| match p {
            Piece::Text(s) => s.to_string(),
            Piece::Field(f) => lookup(f).unwrap_or_else(|| format!("{{{f}}}")),
        })
        .collect()
}

/// Characters of `t`'s literal text the LCD can't draw.
pub fn missing_glyphs(t: &str) -> Vec<char> {
    let mut out = Vec::new();
    for p in parse(t).unwrap_or_default() {
        if let Piece::Text(s) = p {
            for c in s.to_uppercase().chars() {
                if !LCD_GLYPHS.contains(c) && !out.contains(&c) {
                    out.push(c);
                }
            }
        }
    }
    out
}

/// A param value as shown on an LCD or in hover text ("440 HZ", "SINE", "-INF").
pub fn format_value(p: &Param, v: f64) -> String {
    match p.kind() {
        ParamKind::Enum => {
            let choices = p.choices.as_deref().unwrap_or_default();
            choices.get(v.round().max(0.0) as usize).cloned().unwrap_or_default()
        }
        ParamKind::Toggle => if v >= 0.5 { "ON" } else { "OFF" }.into(),
        ParamKind::Setting(_) => String::new(),
        ParamKind::Number => {
            let digits = p.digits.unwrap_or(0).min(3) as usize;
            let n = if v == f64::NEG_INFINITY { "-INF".to_string() } else { format!("{v:.digits$}") };
            match p.unit.as_deref().filter(|u| !u.is_empty()) {
                Some(u) => format!("{n} {u}"),
                None => n,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_and_renders() {
        let t = "{wave} {freq}";
        assert_eq!(parse(t).unwrap(), vec![Piece::Field("wave"), Piece::Text(" "), Piece::Field("freq")]);
        let s = render(t, |f| (f == "wave").then(|| "SINE".to_string()));
        assert_eq!(s, "SINE {freq}");
        assert!(parse("{a").is_err());
        assert!(parse("a}").is_err());
        assert!(parse("{}").is_err());
        assert_eq!(missing_glyphs("ok {x} é~"), vec!['É', '~']);
    }
}
