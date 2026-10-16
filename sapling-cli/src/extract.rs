use syn::spanned::Spanned;

use crate::SourceFile;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mark {
    Roots(Vec<String>),
    Breaks(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub name: String,
    pub mark: Mark,
    pub source: String,
    pub line: usize,
    pub text: String,
}

impl Found {
    pub fn roots(&self) -> &[String] {
        match &self.mark {
            Mark::Roots(on) => on,
            Mark::Breaks(_) => &[],
        }
    }

    pub fn breaks(&self) -> Option<&str> {
        match &self.mark {
            Mark::Breaks(claim) => Some(claim),
            Mark::Roots(_) => None,
        }
    }
}

pub fn find(files: &[SourceFile]) -> Result<Vec<Found>, String> {
    let mut out = Vec::new();
    for file in files {
        let parsed = match syn::parse_file(&file.text) {
            Ok(p) => p,
            Err(_) => continue,
        };
        let starts = line_starts(&file.text);
        walk(&parsed.items, file, &starts, &mut out)?;
    }
    out.sort_by(|a, b| (&a.source, a.line).cmp(&(&b.source, b.line)));
    Ok(out)
}

fn walk(
    items: &[syn::Item],
    file: &SourceFile,
    starts: &[usize],
    out: &mut Vec<Found>,
) -> Result<(), String> {
    for item in items {
        match item {
            syn::Item::Mod(m) => {
                if let Some((_, inner)) = &m.content {
                    walk(inner, file, starts, out)?;
                }
            }
            syn::Item::Fn(f) => {
                let Some(mark) = mark_of(&f.attrs)? else { continue };
                let span = item.span();
                out.push(Found {
                    name: f.sig.ident.to_string(),
                    mark,
                    source: file.module.clone(),
                    line: span.start().line,
                    text: slice(&file.text, starts, span),
                });
            }
            _ => {}
        }
    }
    Ok(())
}

fn mark_of(attrs: &[syn::Attribute]) -> Result<Option<Mark>, String> {
    for attr in attrs {
        let named: Vec<String> =
            attr.path().segments.iter().map(|s| s.ident.to_string()).collect();
        let which = match named.as_slice() {
            [one, two] if one == "sapling" => two.as_str(),
            _ => continue,
        };
        let listed = attr
            .parse_args_with(
                syn::punctuated::Punctuated::<syn::Path, syn::Token![,]>::parse_terminated,
            )
            .map_err(|e| format!("`#[sapling::{which}]` takes names, comma separated: {e}"))?;
        let names: Vec<String> = listed
            .iter()
            .map(|path| path.segments.iter().map(|s| s.ident.to_string()).collect::<Vec<_>>().join("::"))
            .collect();
        match which {
            "seed" => {
                if names.is_empty() {
                    return Err("`#[sapling::seed()]` names no seed to root on".to_string());
                }
                return Ok(Some(Mark::Roots(names)));
            }
            "breaks" => match names.as_slice() {
                [claim] => return Ok(Some(Mark::Breaks(claim.clone()))),
                _ => {
                    return Err(
                        "`#[sapling::breaks()]` names exactly one claim, the one it breaks"
                            .to_string(),
                    )
                }
            },
            _ => continue,
        }
    }
    Ok(None)
}

fn line_starts(text: &str) -> Vec<usize> {
    let mut starts = vec![0usize];
    for (at, b) in text.bytes().enumerate() {
        if b == b'\n' {
            starts.push(at + 1);
        }
    }
    starts
}

fn offset(starts: &[usize], line: usize, column: usize) -> usize {
    starts.get(line.saturating_sub(1)).copied().unwrap_or(0) + column
}

fn slice(text: &str, starts: &[usize], span: proc_macro2::Span) -> String {
    let from = offset(starts, span.start().line, span.start().column);
    let to = offset(starts, span.end().line, span.end().column);
    text.get(from..to).unwrap_or_default().to_string()
}
