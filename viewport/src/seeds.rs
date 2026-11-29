use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Standing {
    Absent,
    Passing,
    NotPassing,
}

impl Standing {
    fn read(word: &str) -> Option<Standing> {
        match word {
            "absent" => Some(Standing::Absent),
            "passing" => Some(Standing::Passing),
            "not-passing" => Some(Standing::NotPassing),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeedMark {
    pub line: usize,
    pub function: String,
    pub seed: Standing,
    pub breaking: Standing,
    pub test: PathBuf,
    pub test_line: usize,
    pub test_end: usize,
}

pub fn read(said: &str) -> Vec<SeedMark> {
    said.lines()
        .filter_map(|row| {
            let mut columns = row.split('\t');
            let line: usize = columns.next()?.parse().ok()?;
            let function = columns.next()?.to_string();
            let seed = Standing::read(columns.next()?)?;
            let breaking = Standing::read(columns.next()?)?;
            let test = PathBuf::from(columns.next()?);
            let test_line = columns.next()?.parse().ok()?;
            let test_end = columns.next()?.parse().ok()?;
            Some(SeedMark { line: line.checked_sub(1)?, function, seed, breaking, test, test_line, test_end })
        })
        .collect()
}
