use std::path::Path;

use object::{Object, ObjectSection, ObjectSymbol, SectionKind};

pub struct Assembled {
    pub functions: Vec<AssembledFunction>,
}

pub struct AssembledFunction {
    pub name: String,
    pub code: Vec<u8>,
    pub align: u64,
    pub refers_elsewhere: bool,
}

impl Assembled {
    pub fn read(path: &Path) -> Result<Assembled, String> {
        let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let file = object::File::parse(&*bytes).map_err(|e| format!("{}: {e}", path.display()))?;
        let macho = file.format() == object::BinaryFormat::MachO;
        let mut functions = Vec::new();
        for section in file.sections().filter(|section| section.kind() == SectionKind::Text) {
            let data = section.data().map_err(|e| format!("{}: {e}", path.display()))?;
            let start = section.address();
            let mut defined: Vec<(u64, String)> = file
                .symbols()
                .filter(|symbol| symbol.section_index() == Some(section.index()) && symbol.is_definition())
                .filter_map(|symbol| Some((symbol.address(), symbol.name().ok()?.to_string())))
                .collect();
            defined.sort();
            let relocated: Vec<u64> = section.relocations().map(|(offset, _)| offset).collect();
            for (address, name) in &defined {
                let end = defined.iter().map(|(next, _)| *next).find(|next| next > address).unwrap_or(start + data.len() as u64);
                let (from, to) = ((address - start) as usize, (end - start) as usize);
                let name = match macho {
                    true => name.strip_prefix('_').unwrap_or(name).to_string(),
                    false => name.clone(),
                };
                functions.push(AssembledFunction {
                    name,
                    code: data[from..to].to_vec(),
                    align: section.align().max(1),
                    refers_elsewhere: relocated.iter().any(|&offset| offset >= from as u64 && offset < to as u64),
                });
            }
        }
        Ok(Assembled { functions })
    }
}
