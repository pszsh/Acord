use std::hash::Hasher;
use std::io::Read;
use std::path::{Path, PathBuf};

pub const FILE: &str = ".acord-setup";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Choices {
    pub spore: bool,
    pub sapling: bool,
    pub command: bool,
    pub fonts: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub build: String,
    pub choices: Choices,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Asking {
    Nothing,
    Everything,
    AllButNotes,
}

pub fn asking(record: Option<&Record>, build: &str) -> Asking {
    match record {
        None => Asking::Everything,
        Some(record) if record.build == build => Asking::Nothing,
        Some(_) => Asking::AllButNotes,
    }
}

pub fn build_of(exe: &Path) -> Result<String, String> {
    let mut file = std::fs::File::open(exe).map_err(|why| format!("{}: {why}", exe.display()))?;
    let mut hasher = std::hash::DefaultHasher::new();
    let mut chunk = vec![0u8; 1 << 20];
    loop {
        let read = file.read(&mut chunk).map_err(|why| format!("{}: {why}", exe.display()))?;
        if read == 0 {
            return Ok(format!("{:016x}", hasher.finish()));
        }
        hasher.write(&chunk[..read]);
    }
}

pub fn path_in(notes: &Path) -> PathBuf {
    notes.join(FILE)
}

pub fn written(record: &Record) -> String {
    let Choices { spore, sapling, command, fonts } = record.choices;
    format!("build={}\nspore={spore}\nsapling={sapling}\ncommand={command}\nfonts={fonts}\n", record.build)
}

pub fn parsed(text: &str) -> Result<Record, String> {
    let mut build = None;
    let mut choices = Choices::default();
    for line in text.lines().filter(|line| !line.trim().is_empty()) {
        let (key, value) = line.split_once('=').ok_or_else(|| format!("`{line}` is not a key=value line"))?;
        let flag = || match value {
            "true" => Ok(true),
            "false" => Ok(false),
            other => Err(format!("`{key}` is `{other}`; it takes true or false")),
        };
        match key {
            "build" => build = Some(value.to_string()),
            "spore" => choices.spore = flag()?,
            "sapling" => choices.sapling = flag()?,
            "command" => choices.command = flag()?,
            "fonts" => choices.fonts = flag()?,
            other => return Err(format!("`{other}` is not a setup choice")),
        }
    }
    Ok(Record { build: build.ok_or("the setup record names no build")?, choices })
}

pub fn read(notes: &Path) -> Result<Option<Record>, String> {
    let path = path_in(notes);
    match std::fs::read_to_string(&path) {
        Ok(text) => parsed(&text).map(Some).map_err(|why| format!("{}: {why}", path.display())),
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(why) => Err(format!("{}: {why}", path.display())),
    }
}

pub fn write(notes: &Path, record: &Record) -> Result<(), String> {
    let path = path_in(notes);
    std::fs::create_dir_all(notes).map_err(|why| format!("{}: {why}", notes.display()))?;
    std::fs::write(&path, written(record)).map_err(|why| format!("{}: {why}", path.display()))
}

pub fn notes_dir_from(setting: Option<&str>) -> PathBuf {
    match setting.map(|dir| PathBuf::from(dir.trim())) {
        Some(dir) if dir.is_dir() => dir,
        _ => crate::acord_dir().join("notes"),
    }
}

pub const NOTES_SETTING: &str = "autoSaveDirectory";

pub fn notes_dir() -> Result<PathBuf, String> {
    let config = crate::acord_dir().join("config.json");
    let settings: std::collections::BTreeMap<String, String> = match std::fs::read_to_string(&config) {
        Ok(text) => serde_json::from_str(&text).map_err(|why| format!("{}: {why}", config.display()))?,
        Err(why) if why.kind() == std::io::ErrorKind::NotFound => Default::default(),
        Err(why) => return Err(format!("{}: {why}", config.display())),
    };
    Ok(notes_dir_from(settings.get(NOTES_SETTING).map(String::as_str)))
}

fn is<T: PartialEq + std::fmt::Debug>(got: T, wanted: T, what: &str) -> Result<(), String> {
    if got == wanted { Ok(()) } else { Err(format!("{what}: got {got:?}, wanted {wanted:?}")) }
}

fn recorded(build: &str) -> Record {
    Record { build: build.to_string(), choices: Choices { spore: true, sapling: false, command: true, fonts: true } }
}

#[sapling::seed(asking)]
fn a_build_other_than_the_one_set_up_asks_everything_but_the_notes_folder() -> Result<(), String> {
    is(asking(Some(&recorded("aaaa")), "bbbb"), Asking::AllButNotes, "a record of build aaaa, opened by build bbbb")
}

#[sapling::breaks(a_build_other_than_the_one_set_up_asks_everything_but_the_notes_folder)]
fn the_build_that_was_set_up_asks_nothing() -> Result<(), String> {
    is(asking(Some(&recorded("aaaa")), "aaaa"), Asking::AllButNotes, "a record of build aaaa, opened by build aaaa")
}

#[sapling::seed(parsed)]
fn a_written_record_reads_back_as_the_same_choices() -> Result<(), String> {
    is(parsed(&written(&recorded("aaaa"))), Ok(recorded("aaaa")), "a record written and read back")
}

#[sapling::breaks(a_written_record_reads_back_as_the_same_choices)]
fn a_record_with_a_choice_spelled_wrong_is_refused() -> Result<(), String> {
    is(parsed(&written(&recorded("aaaa")).replace("spore=", "spores=")), Ok(recorded("aaaa")), "a record whose spore line says spores")
}
