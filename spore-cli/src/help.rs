use crate::call::Call;
use crate::style::Style;

pub const PAGE: &str = include_str!("help_page.txt");
pub const TERMS: &str = include_str!("help_terms.txt");

pub fn show(command: Option<&str>, info: bool, term: Option<&str>, call: &Call) -> Result<u8, String> {
    let style = call.style();
    let text = match (info, term, command) {
        (true, Some(term), _) => term_page(term)?,
        (true, None, _) => listing(),
        (_, None, None) => PAGE.to_string(),
        (flag, term, None) => unreachable!("the arms above cover every combination but this one: {flag} {term:?}"),
        (_, _, Some(command)) => entry(command, &style)?,
    };
    call.print(&text);
    Ok(0)
}

fn entry(command: &str, style: &Style) -> Result<String, String> {
    let header = format!("`spore` ***{command}***");
    let own = PAGE
        .match_indices(&header)
        .map(|(at, _)| at)
        .next()
        .ok_or_else(|| format!("`spore help` has no entry for `{command}`"))?;
    let start = PAGE[..own].rfind("Usage: spore ").map(|at| PAGE[..at].rfind('\n').map_or(0, |nl| nl + 1)).unwrap_or(own);
    let block = PAGE[start..].split("\n\n").next().unwrap_or_default();
    let block = block.replace("***", "");
    Ok(when_the_page_is_not_so_own_the_command_owns_naming(style, &block))
}

fn term_page(term: &str) -> Result<String, String> {
    let needle = format!("\n## {term}\n");
    let at = TERMS.find(&needle).ok_or_else(|| NOTHING_PUBLISHED.to_string())?;
    let rest = &TERMS[at + needle.len()..];
    let page = rest.split("\n## ").next().unwrap_or_default();
    Ok(format!("{page}\n"))
}

fn listing() -> String {
    let mut out = String::from("Every term `spore info` can tell you about:\n");
    for line in TERMS.lines() {
        if let Some(term) = line.strip_prefix("## ") {
            out.push_str(&format!("  `{term}`\n"));
        }
    }
    out
}

const NOTHING_PUBLISHED: &str = "nothing published for that term yet";

fn when_the_page_is_not_so_own_the_command_owns_naming(_style: &Style, block: &str) -> String {
    format!("{block}\n")
}

#[cfg(test)]
mod checks {
    use super::*;

    #[test]
    fn the_page_names_every_command_under_their_usage() {
        for command in ["run", "build", "check", "clean", "add", "remove", "metadata", "code-generator", "learn", "help"] {
            assert!(PAGE.contains(&format!("Usage: spore {command}")), "no usage block for {command}");
        }
    }

    #[test]
    fn the_learn_entry_is_on_the_page_its_teaching() {
        assert!(PAGE.contains("`spore` ***learn***:"));
        assert!(PAGE.contains("spore learn"));
    }

    #[test]
    fn an_entry_holds_its_own_usage() {
        let entry = entry("build", &Style::new(false)).expect("build has an entry");
        assert!(entry.contains("Usage: spore build"));
        assert!(!entry.contains("Usage: spore run"));
    }

    #[test]
    fn a_command_with_no_entry_is_named_so() {
        assert_eq!(entry("frobnicate", &Style::new(false)), Err("`spore help` has no entry for `frobnicate`".to_string()));
    }

    #[test]
    fn a_ticked_term_reads_its_page() {
        let page = term_page("sapling").expect("sapling has a page");
        assert!(page.contains("sapling"), "the sapling page should carry the word sapling");
    }

    #[test]
    fn an_unwritten_term_is_named_so() {
        assert_eq!(term_page("regex"), Err("nothing published for that term yet".to_string()));
    }

    #[test]
    fn the_listing_names_every_term() {
        let listed = listing();
        assert!(listed.contains("`sapling`"));
        assert!(listed.contains("`for`"));
    }
}
