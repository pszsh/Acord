mod arm64;
mod archive;
mod image;
mod library;
mod memory;
mod object;
mod tls;
mod unwind;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;

pub use image::Image;
pub use library::Library;

use image::Reach;
use object::{Object, Relocation, Section};

const UNSIGNED: u8 = 0;
const SUBTRACTOR: u8 = 1;
const BRANCH26: u8 = 2;
const PAGE21: u8 = 3;
const PAGEOFF12: u8 = 4;
const GOT_LOAD_PAGE21: u8 = 5;
const GOT_LOAD_PAGEOFF12: u8 = 6;
const POINTER_TO_GOT: u8 = 7;
const TLVP_LOAD_PAGE21: u8 = 8;
const TLVP_LOAD_PAGEOFF12: u8 = 9;
const ADDEND: u8 = 10;
const ENTRY: usize = 32;

pub struct Placed {
    pub functions: HashMap<String, usize>,
    pub replaced: usize,
    pub added: Vec<String>,
}

#[derive(Clone, PartialEq)]
enum Use {
    Code,
    Data,
    Writable,
    ThreadVariables,
    ThreadTemplate,
    Unwind,
    Skipped,
    Refused(String),
}

fn use_of(section: &Section, patch: bool) -> Use {
    let kind = section.kind();
    let named = format!("{},{}", section.segment, section.name);
    match section {
        s if s.flags & object::S_ATTR_DEBUG != 0 || s.segment == "__DWARF" || s.segment == "__LLVM" || s.size == 0 => Use::Skipped,
        s if s.is("__LD", "__compact_unwind") || s.is("__TEXT", "__eh_frame") => Use::Unwind,
        _ if (object::S_THREAD_LOCAL_REGULAR..=object::S_THREAD_LOCAL_INIT_FUNCTION_POINTERS).contains(&kind) && patch => {
            Use::Refused(format!("the patch holds {named}, a thread-local's storage, which only cargo's build places"))
        }
        _ if kind == object::S_THREAD_LOCAL_VARIABLES => Use::ThreadVariables,
        _ if kind == object::S_THREAD_LOCAL_REGULAR || kind == object::S_THREAD_LOCAL_ZEROFILL => Use::ThreadTemplate,
        _ if (object::S_THREAD_LOCAL_REGULAR..=object::S_THREAD_LOCAL_INIT_FUNCTION_POINTERS).contains(&kind) => {
            Use::Refused(format!("{named} holds thread-local storage spore does not place"))
        }
        _ if kind == object::S_MOD_INIT_FUNC_POINTERS => Use::Refused(format!("{named} runs code at load, which only cargo's build places")),
        s if kind == object::S_ZEROFILL || kind == object::S_GB_ZEROFILL || s.is("__DATA", "__data") || s.is("__DATA", "__bss") => match patch {
            true => Use::Refused(format!("the patch holds {named}, a static's storage, which only cargo's build places")),
            false => Use::Writable,
        },
        s if s.is_code() => Use::Code,
        _ => Use::Data,
    }
}

fn is_zerofill(section: &Section) -> bool {
    matches!(section.kind(), object::S_ZEROFILL | object::S_GB_ZEROFILL | object::S_THREAD_LOCAL_ZEROFILL)
}

struct Input<'a> {
    object: Object<'a>,
    relocations: Vec<Vec<Relocation>>,
    atoms: Vec<Vec<Range<u64>>>,
    uses: Vec<Use>,
    patch: bool,
}

impl<'a> Input<'a> {
    fn read(bytes: &'a [u8], patch: bool) -> Result<Input<'a>, String> {
        let object = Object::read(bytes)?;
        let relocations = object.sections.iter().map(|section| object.relocations(section)).collect::<Result<Vec<_>, _>>()?;
        let uses: Vec<Use> = object.sections.iter().map(|section| use_of(section, patch)).collect();
        let atoms = object
            .sections
            .iter()
            .enumerate()
            .map(|(index, section)| {
                let whole = section.address..section.address + section.size;
                if patch {
                    return vec![whole];
                }
                let mut starts: Vec<u64> = object.symbols.iter().filter(|s| s.section == Some(index)).map(|s| s.value).collect();
                starts.push(section.address);
                starts.sort_unstable();
                starts.dedup();
                let ends = starts.iter().skip(1).copied().chain(std::iter::once(whole.end));
                starts.iter().copied().zip(ends).map(|(start, end)| start..end).collect()
            })
            .collect();
        Ok(Input { object, relocations, atoms, uses, patch })
    }

    fn atom_at(&self, section: usize, address: u64) -> Result<usize, String> {
        let atoms = &self.atoms[section];
        let at = atoms.partition_point(|atom| atom.end <= address);
        match atoms.get(at).filter(|atom| atom.contains(&address) || (atom.start == address && atom.is_empty())) {
            Some(_) => Ok(at),
            None => Err(format!("no part of {},{} holds the address {address:#x}", self.object.sections[section].segment, self.object.sections[section].name)),
        }
    }

    fn inplace(&self, section: usize, offset: usize, length: u8) -> Result<i64, String> {
        let contents = self.object.contents(&self.object.sections[section])?;
        let bytes = contents.get(offset..offset + if length == 3 { 8 } else { 4 }).ok_or("a relocation lies past its section's end")?;
        Ok(match length {
            3 => i64::from_le_bytes(bytes.try_into().expect("eight bytes")),
            _ => i64::from(i32::from_le_bytes(bytes.try_into().expect("four bytes"))),
        })
    }
}

type AtomId = (usize, usize, usize);

#[derive(Clone, Copy)]
enum Target {
    Absolute(usize),
    Placed(AtomId, u64),
}

struct Frame {
    function: Target,
    length: u64,
    personality: Option<Target>,
    lsda: Option<Target>,
    rules: unwind::Rules,
}

struct Dwarf {
    length: u64,
    personality: Option<Target>,
    lsda: Option<Target>,
    rules: unwind::Rules,
}

struct Linking<'a> {
    image: &'a Image,
    library: &'a Library,
    inputs: Vec<Input<'a>>,
    members: HashMap<usize, usize>,
    placed: BTreeSet<AtomId>,
    queue: Vec<AtomId>,
    resolved: HashMap<(usize, u32), Target>,
    frames: BTreeMap<(usize, usize), Frame>,
    problems: BTreeSet<String>,
}

fn is_rust_mangled(name: &str) -> bool {
    name.starts_with("__R")
}

const ALLOCATOR_CRATE: &str = "7___rustc";
const NO_ALLOCATOR_SHIM: &str = "___rust_no_alloc_shim_is_unstable";
extern "C" fn allocator_shim_marker() {}

fn allocator_names(name: &str) -> Vec<String> {
    let Some(at) = name.find(ALLOCATOR_CRATE) else { return Vec::new() };
    let (prefix, rest) = name.split_at(at + ALLOCATOR_CRATE.len());
    let digits = rest.chars().take_while(char::is_ascii_digit).count();
    let Some(function) = rest[digits..].strip_prefix("___rust_") else { return Vec::new() };
    let function = match function {
        "alloc_error_handler" => "oom",
        other => other,
    };
    ["__rg_", "__rdl_"]
        .iter()
        .map(|lead| {
            let identifier = format!("{lead}{function}");
            format!("{prefix}{}_{identifier}", identifier.len())
        })
        .collect()
}

fn sign_extended(value: u32, bits: u32) -> i64 {
    ((value << (32 - bits)) as i32 >> (32 - bits)) as i64
}

impl<'a> Linking<'a> {
    fn want(&mut self, atom: AtomId) -> Result<(), String> {
        let (input, section, _) = atom;
        match &self.inputs[input].uses[section] {
            Use::Code | Use::Data | Use::Writable | Use::ThreadVariables | Use::ThreadTemplate => {}
            Use::Refused(why) => return Err(why.clone()),
            Use::Unwind | Use::Skipped => {
                let s = &self.inputs[input].object.sections[section];
                return Err(format!("code refers into {},{}, which spore does not place", s.segment, s.name));
            }
        }
        if self.placed.insert(atom) {
            self.queue.push(atom);
        }
        Ok(())
    }

    fn at_address(&mut self, input: usize, section: usize, address: u64) -> Result<Target, String> {
        let atom = self.inputs[input].atom_at(section, address)?;
        let start = self.inputs[input].atoms[section][atom].start;
        self.want((input, section, atom))?;
        Ok(Target::Placed((input, section, atom), address - start))
    }

    fn input_of(&mut self, member: usize) -> Result<usize, String> {
        if let Some(input) = self.members.get(&member) {
            return Ok(*input);
        }
        let input = self.inputs.len();
        self.inputs.push(Input::read(self.library.member(member), false)?);
        self.members.insert(member, input);
        Ok(input)
    }

    fn named(&mut self, name: &str) -> Result<Target, String> {
        if let Some(found) = self.image.symbol(name) {
            return match found.code && found.reach == Reach::Local {
                true => Err(format!("{name} is an internal function of its own part of the program, which only cargo's build may call")),
                false => Ok(Target::Absolute(found.address)),
            };
        }
        if !is_rust_mangled(name)
            && let Some(address) = image::exported(name)
        {
            return Ok(Target::Absolute(address));
        }
        if let Some((member, symbol)) = self.library.defining(name) {
            let input = self.input_of(member)?;
            return self.symbol(input, symbol as u32);
        }
        if name.contains(NO_ALLOCATOR_SHIM) {
            return Ok(Target::Absolute(allocator_shim_marker as *const () as usize));
        }
        for allocator in allocator_names(name) {
            if let Ok(target) = self.named(&allocator) {
                return Ok(target);
            }
        }
        Err(format!("{name} is in neither the running program nor its libraries"))
    }

    fn symbol(&mut self, input: usize, index: u32) -> Result<Target, String> {
        if let Some(target) = self.resolved.get(&(input, index)) {
            return Ok(*target);
        }
        let symbol = self.inputs[input].object.symbols.get(index as usize).ok_or_else(|| format!("a relocation names symbol {index}, which does not exist"))?;
        let (name, external, section, value) = (symbol.name.clone(), symbol.external, symbol.section, symbol.value);
        let target = match section {
            Some(section) => {
                let code = self.inputs[input].object.sections[section].is_code();
                let shared = match (self.inputs[input].patch, self.image.symbol(&name)) {
                    (false, Some(found)) if code && external && found.reach != Reach::Local => Some(found.address),
                    (false, Some(found)) if !code && name.starts_with('_') => Some(found.address),
                    _ => None,
                };
                match shared {
                    Some(address) => Target::Absolute(address),
                    None => self.at_address(input, section, value).map_err(|why| format!("{name}: {why}"))?,
                }
            }
            None => self.named(&name)?,
        };
        self.resolved.insert((input, index), target);
        Ok(target)
    }

    fn relocation_target(&mut self, input: usize, section: usize, relocation: &Relocation) -> Result<Target, String> {
        match relocation.external {
            true => self.symbol(input, relocation.symbol),
            false => {
                let value = self.inputs[input].inplace(section, relocation.address as usize, relocation.length)?;
                self.at_address(input, relocation.symbol as usize - 1, value as u64)
            }
        }
    }

    fn personality(&mut self, input: usize, section: usize, relocation: &Relocation) -> Result<Target, String> {
        let symbol = self.inputs[input].object.symbols.get(relocation.symbol as usize);
        match (relocation.external, symbol) {
            (true, Some(symbol)) if symbol.section.is_none() => match self.image.symbol(&symbol.name) {
                Some(found) => {
                    let target = Target::Absolute(found.address);
                    self.resolved.insert((input, relocation.symbol), target);
                    Ok(target)
                }
                None => self.relocation_target(input, section, relocation),
            },
            _ => self.relocation_target(input, section, relocation),
        }
    }

    fn atom_relocations(&self, (input, section, atom): AtomId) -> Vec<Relocation> {
        let base = self.inputs[input].object.sections[section].address;
        let range = &self.inputs[input].atoms[section][atom];
        let offsets = (range.start - base) as u32..(range.end - base) as u32;
        self.inputs[input].relocations[section].iter().filter(|r| offsets.contains(&r.address)).copied().collect()
    }

    fn drained(&mut self) {
        while let Some(atom) = self.queue.pop() {
            for relocation in self.atom_relocations(atom) {
                if relocation.kind == ADDEND {
                    continue;
                }
                if let Err(problem) = self.relocation_target(atom.0, atom.1, &relocation) {
                    self.problems.insert(problem);
                }
            }
        }
    }

    fn located(&self, input: usize, section: usize, relocation: &Relocation) -> Result<Option<AtomId>, String> {
        let (section, address) = match relocation.external {
            true => {
                let symbol = &self.inputs[input].object.symbols[relocation.symbol as usize];
                match symbol.section {
                    Some(defined) => (defined, symbol.value),
                    None => return Ok(None),
                }
            }
            false => (relocation.symbol as usize - 1, self.inputs[input].inplace(section, relocation.address as usize, relocation.length)? as u64),
        };
        let atom = self.inputs[input].atom_at(section, address)?;
        Ok(Some((input, section, atom)).filter(|id| self.placed.contains(id)))
    }

    fn framed(&mut self) -> Result<(), String> {
        for input in 0..self.inputs.len() {
            let Some(section) = self.inputs[input].object.sections.iter().position(|s| s.is("__LD", "__compact_unwind")) else { continue };
            let relocations = self.inputs[input].relocations[section].clone();
            let contents = self.inputs[input].object.contents(&self.inputs[input].object.sections[section])?;
            for entry in 0..contents.len() / ENTRY {
                if self.frames.contains_key(&(input, entry)) {
                    continue;
                }
                let at = |offset: usize| relocations.iter().find(|r| r.address as usize == entry * ENTRY + offset).copied();
                let Some(start) = at(0) else { continue };
                let Some(function) = self.located(input, section, &start)? else { continue };
                let word = |offset: usize| u32::from_le_bytes(contents[entry * ENTRY + offset..entry * ENTRY + offset + 4].try_into().expect("four bytes"));
                let (length, encoding) = (word(8), word(12));
                if encoding == 0 {
                    continue;
                }
                let inplace = self.inputs[input].inplace(section, start.address as usize, start.length)? as u64;
                let start_address = match start.external {
                    true => self.inputs[input].object.symbols[start.symbol as usize].value.wrapping_add(inplace),
                    false => inplace,
                };
                let start_offset = start_address - self.inputs[input].atoms[function.1][function.2].start;
                let frame = match unwind::compact(encoding) {
                    Some(rules) => Frame {
                        function: Target::Placed(function, start_offset),
                        length: u64::from(length),
                        personality: at(16).map(|r| self.personality(input, section, &r)).transpose()?,
                        lsda: at(24).map(|r| self.relocation_target(input, section, &r)).transpose()?,
                        rules,
                    },
                    None if unwind::is_dwarf(encoding) => {
                        let dwarf = self.dwarf(input, function.1, start_address)?;
                        Frame { function: Target::Placed(function, start_offset), length: dwarf.length, personality: dwarf.personality, lsda: dwarf.lsda, rules: dwarf.rules }
                    }
                    None => return Err(format!("a function's unwind encoding {encoding:#x} is not one spore reads")),
                };
                self.frames.insert((input, entry), frame);
            }
        }
        Ok(())
    }

    fn paired(&self, input: usize, section: usize, relocations: &[Relocation], at: usize) -> Result<Option<(usize, u64)>, String> {
        let Some(unsigned) = relocations.iter().find(|r| r.address as usize == at && r.kind == UNSIGNED) else { return Ok(None) };
        if unsigned.external {
            let symbol = &self.inputs[input].object.symbols[unsigned.symbol as usize];
            return Ok(symbol.section.map(|defined| (defined, symbol.value)));
        }
        let subtrahend = match relocations.iter().find(|r| r.address as usize == at && r.kind == SUBTRACTOR) {
            Some(r) if r.external => self.inputs[input].object.symbols[r.symbol as usize].value,
            Some(_) => return Err("an unwind record subtracts an address spore cannot name".to_string()),
            None => 0,
        };
        let inplace = self.inputs[input].inplace(section, at, unsigned.length)? as u64;
        Ok(Some((unsigned.symbol as usize - 1, inplace.wrapping_add(subtrahend))))
    }

    fn dwarf(&mut self, input: usize, function_section: usize, function_address: u64) -> Result<Dwarf, String> {
        let section = self.inputs[input]
            .object
            .sections
            .iter()
            .position(|s| s.is("__TEXT", "__eh_frame"))
            .ok_or("a function's unwinding is described in DWARF, and its object has no __eh_frame")?;
        let relocations = self.inputs[input].relocations[section].clone();
        let bytes = self.inputs[input].object.contents(&self.inputs[input].object.sections[section])?;
        let mut at = 0;
        while at + 8 <= bytes.len() {
            let mut reader = unwind::Reader { bytes, at };
            let length = reader.u32()? as usize;
            if length == 0 {
                break;
            }
            let id = reader.u32()? as usize;
            let next = at + 4 + length;
            let found = match id {
                0 => None,
                _ => self.paired(input, section, &relocations, at + 8)?,
            };
            if found == Some((function_section, function_address)) {
                return self.dwarf_record(input, section, &relocations, at + 4 - id, at, next);
            }
            at = next;
        }
        Err("a function's DWARF unwind record is not in its object's __eh_frame".to_string())
    }

    fn dwarf_record(&mut self, input: usize, section: usize, relocations: &[Relocation], cie: usize, fde: usize, end: usize) -> Result<Dwarf, String> {
        let bytes = self.inputs[input].object.contents(&self.inputs[input].object.sections[section])?;
        let mut reader = unwind::Reader { bytes, at: cie };
        let cie_end = cie + 4 + reader.u32()? as usize;
        reader.skip(4);
        let version = reader.byte()?;
        let mut augmentation = Vec::new();
        loop {
            match reader.byte()? {
                0 => break,
                letter => augmentation.push(letter),
            }
        }
        let code_align = reader.uleb()?;
        let data_align = reader.sleb()?;
        let return_register = match version {
            1 => u64::from(reader.byte()?),
            _ => reader.uleb()?,
        };
        let (mut personality, mut lsda_encoding, mut pointer_encoding) = (None, None, 0x00);
        if augmentation.first() == Some(&b'z') {
            let length = reader.uleb()? as usize;
            let data_end = reader.at + length;
            for letter in &augmentation[1..] {
                match letter {
                    b'P' => {
                        let encoding = reader.byte()?;
                        let at = reader.at;
                        reader.skip(unwind::pointer_size(encoding)?);
                        if let Some(r) = relocations.iter().find(|r| r.address as usize == at).copied() {
                            personality = Some(self.personality(input, section, &r)?);
                        }
                    }
                    b'L' => lsda_encoding = Some(reader.byte()?),
                    b'R' => pointer_encoding = reader.byte()?,
                    _ => {}
                }
            }
            reader.at = data_end;
        }
        let initial = bytes[reader.at..cie_end].to_vec();
        let mut reader = unwind::Reader { bytes, at: fde + 8 };
        let size = unwind::pointer_size(pointer_encoding)?;
        reader.skip(size);
        let range = &bytes[reader.at..reader.at + size];
        let length = match size {
            8 => u64::from_le_bytes(range.try_into().expect("eight bytes")),
            4 => u64::from(u32::from_le_bytes(range.try_into().expect("four bytes"))),
            _ => u64::from(u16::from_le_bytes(range.try_into().expect("two bytes"))),
        };
        reader.skip(size);
        let mut lsda = None;
        if augmentation.first() == Some(&b'z') {
            let length = reader.uleb()? as usize;
            let data_end = reader.at + length;
            if lsda_encoding.is_some() && length > 0
                && let Some((defined, address)) = self.paired(input, section, relocations, reader.at)?
            {
                lsda = Some(self.at_address(input, defined, address)?);
            }
            reader.at = data_end;
        }
        let instructions = bytes[reader.at..end].to_vec();
        Ok(Dwarf { length, personality, lsda, rules: unwind::Rules { code_align, data_align, return_register, initial, instructions } })
    }

    fn closed(&mut self) -> Result<(), String> {
        loop {
            self.drained();
            let placed = self.placed.len();
            self.framed()?;
            if self.queue.is_empty() && self.placed.len() == placed {
                break;
            }
        }
        match self.problems.is_empty() {
            true => Ok(()),
            false => Err(std::mem::take(&mut self.problems).into_iter().collect::<Vec<_>>().join("\n")),
        }
    }
}

struct Layout {
    offsets: HashMap<AtomId, usize>,
    template: HashMap<AtomId, usize>,
    template_size: usize,
    islands: usize,
    code: usize,
    constant: usize,
    slots: HashMap<(usize, u32), usize>,
    size: usize,
}

fn aligned(offset: usize, align: u32) -> usize {
    offset.next_multiple_of(1 << align)
}

fn laid_out(linking: &Linking) -> Layout {
    let mut offsets = HashMap::new();
    let mut offset = 0;
    let mut place = |offset: &mut usize, wanted: fn(&Use) -> bool| {
        for &(input, section, atom) in &linking.placed {
            if !wanted(&linking.inputs[input].uses[section]) {
                continue;
            }
            let range = &linking.inputs[input].atoms[section][atom];
            *offset = aligned(*offset, linking.inputs[input].object.sections[section].align);
            offsets.insert((input, section, atom), *offset);
            *offset += (range.end - range.start) as usize;
        }
    };
    place(&mut offset, |u| *u == Use::Code);
    let islands = aligned(offset, 3);
    let branches = linking.placed.iter().map(|atom| linking.atom_relocations(*atom).iter().filter(|r| r.kind == BRANCH26).count()).sum::<usize>();
    let code = memory::page_rounded(islands + branches * arm64::ISLAND);
    offset = code;
    place(&mut offset, |u| *u == Use::Data);
    offset = aligned(offset, 3);
    let mut slots = HashMap::new();
    for &atom in &linking.placed {
        for relocation in linking.atom_relocations(atom) {
            if matches!(relocation.kind, GOT_LOAD_PAGE21 | GOT_LOAD_PAGEOFF12 | POINTER_TO_GOT | TLVP_LOAD_PAGE21 | TLVP_LOAD_PAGEOFF12) {
                slots.entry((atom.0, relocation.symbol)).or_insert_with(|| {
                    offset += 8;
                    offset - 8
                });
            }
        }
    }
    let constant = memory::page_rounded(offset);
    offset = constant;
    place(&mut offset, |u| matches!(u, Use::Writable | Use::ThreadVariables));
    let size = offset.max(constant);
    let mut template = HashMap::new();
    let mut template_size = 0;
    for &(input, section, atom) in &linking.placed {
        if linking.inputs[input].uses[section] == Use::ThreadTemplate {
            let range = &linking.inputs[input].atoms[section][atom];
            template_size = aligned(template_size, linking.inputs[input].object.sections[section].align);
            template.insert((input, section, atom), template_size);
            template_size += (range.end - range.start) as usize;
        }
    }
    Layout { offsets, template, template_size, islands, code, constant, slots, size }
}

struct Writing<'l, 'a> {
    linking: &'l Linking<'a>,
    layout: &'l Layout,
    base: usize,
    next_island: usize,
}

impl Writing<'_, '_> {
    fn address(&self, target: Target) -> usize {
        match target {
            Target::Absolute(address) => address,
            Target::Placed(atom, offset) => self.base + self.layout.offsets[&atom] + offset as usize,
        }
    }

    fn target(&self, input: usize, section: usize, relocation: &Relocation) -> Result<usize, String> {
        match relocation.external {
            true => Ok(self.address(self.linking.resolved[&(input, relocation.symbol)])),
            false => {
                let value = self.linking.inputs[input].inplace(section, relocation.address as usize, relocation.length)? as u64;
                let target_section = relocation.symbol as usize - 1;
                let atom = self.linking.inputs[input].atom_at(target_section, value)?;
                let start = self.linking.inputs[input].atoms[target_section][atom].start;
                Ok(self.address(Target::Placed((input, target_section, atom), value - start)))
            }
        }
    }

    fn slot(&self, input: usize, symbol: u32) -> usize {
        self.base + self.layout.slots[&(input, symbol)]
    }

    fn island(&mut self, to: usize) -> usize {
        let at = self.base + self.layout.islands + self.next_island * arm64::ISLAND;
        self.next_island += 1;
        unsafe { std::ptr::copy_nonoverlapping(arm64::island(to).as_ptr(), at as *mut u8, arm64::ISLAND) };
        at
    }

    fn templated(&self, atom: AtomId, template: &mut [u8]) -> Result<(), String> {
        let (input, section, index) = atom;
        if !self.linking.atom_relocations(atom).is_empty() {
            return Err("a thread-local's first value holds addresses, which spore does not place".to_string());
        }
        let section_header = &self.linking.inputs[input].object.sections[section];
        if is_zerofill(section_header) {
            return Ok(());
        }
        let range = &self.linking.inputs[input].atoms[section][index];
        let contents = self.linking.inputs[input].object.contents(section_header)?;
        let bytes = &contents[(range.start - section_header.address) as usize..(range.end - section_header.address) as usize];
        let at = self.layout.template[&atom];
        template[at..at + bytes.len()].copy_from_slice(bytes);
        Ok(())
    }

    fn thread_locals(&self, key: usize) -> Result<(), String> {
        const DESCRIPTOR: u32 = 24;
        const INITIAL: u32 = 16;
        for &atom in self.linking.placed.iter().filter(|atom| self.linking.inputs[atom.0].uses[atom.1] == Use::ThreadVariables) {
            let (input, section, index) = atom;
            let section_base = self.linking.inputs[input].object.sections[section].address;
            let atom_offset = (self.linking.inputs[input].atoms[section][index].start - section_base) as u32;
            for relocation in self.linking.atom_relocations(atom).iter().filter(|r| (r.address - atom_offset) % DESCRIPTOR == INITIAL) {
                let initial = match relocation.external {
                    true => self.linking.resolved[&(input, relocation.symbol)],
                    false => return Err("a thread-local names its first value without a symbol".to_string()),
                };
                let Target::Placed(template_atom, offset) = initial else {
                    return Err("a thread-local's first value lies outside the patch".to_string());
                };
                let at = self.base + self.layout.offsets[&atom] + (relocation.address - atom_offset - INITIAL) as usize;
                let descriptor = tls::Descriptor { thunk: tls::thunk as *const () as usize, key, offset: self.layout.template[&template_atom] + offset as usize };
                unsafe { (at as *mut tls::Descriptor).write_unaligned(descriptor) };
            }
        }
        Ok(())
    }

    fn copied(&self, atom: AtomId) -> Result<(), String> {
        let (input, section, index) = atom;
        let section_header = &self.linking.inputs[input].object.sections[section];
        if is_zerofill(section_header) {
            return Ok(());
        }
        let range = &self.linking.inputs[input].atoms[section][index];
        let contents = self.linking.inputs[input].object.contents(section_header)?;
        let bytes = &contents[(range.start - section_header.address) as usize..(range.end - section_header.address) as usize];
        unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), (self.base + self.layout.offsets[&atom]) as *mut u8, bytes.len()) };
        Ok(())
    }

    fn relocated(&mut self, atom: AtomId) -> Result<(), String> {
        let (input, section, index) = atom;
        let section_base = self.linking.inputs[input].object.sections[section].address;
        let atom_offset = self.linking.inputs[input].atoms[section][index].start - section_base;
        let placed = self.base + self.layout.offsets[&atom];
        let mut addend = 0i64;
        let mut subtrahend = None;
        for relocation in self.linking.atom_relocations(atom) {
            let at = placed + (relocation.address as u64 - atom_offset) as usize;
            let read32 = || unsafe { (at as *const u32).read_unaligned() };
            let write32 = |value: u32| unsafe { (at as *mut u32).write_unaligned(value) };
            let unencodable = || format!("relocation kind {} at {at:#x} does not reach its target", relocation.kind);
            match relocation.kind {
                ADDEND => {
                    addend = sign_extended(relocation.symbol, 24);
                    continue;
                }
                SUBTRACTOR => {
                    subtrahend = Some(self.target(input, section, &relocation)?);
                    continue;
                }
                UNSIGNED => {
                    let value = match relocation.external {
                        true => self.target(input, section, &relocation)? as i64 + self.linking.inputs[input].inplace(section, relocation.address as usize, relocation.length)?,
                        false => self.target(input, section, &relocation)? as i64,
                    };
                    let value = value - subtrahend.take().map_or(0, |minus| minus as i64);
                    match relocation.length {
                        3 => unsafe { (at as *mut i64).write_unaligned(value) },
                        _ => unsafe { (at as *mut i32).write_unaligned(value as i32) },
                    }
                }
                BRANCH26 => {
                    let to = (self.target(input, section, &relocation)? as i64 + addend) as usize;
                    let instruction = read32();
                    let patched = match arm64::branch_patched(instruction, at, to) {
                        Some(patched) => patched,
                        None => {
                            let island = self.island(to);
                            arm64::branch_patched(instruction, at, island).ok_or_else(unencodable)?
                        }
                    };
                    write32(patched);
                }
                PAGE21 => {
                    let to = (self.target(input, section, &relocation)? as i64 + addend) as usize;
                    write32(arm64::page_patched(read32(), at, to).ok_or_else(unencodable)?);
                }
                PAGEOFF12 => {
                    let to = (self.target(input, section, &relocation)? as i64 + addend) as usize;
                    write32(arm64::page_offset_patched(read32(), to).ok_or_else(unencodable)?);
                }
                GOT_LOAD_PAGE21 | TLVP_LOAD_PAGE21 => write32(arm64::page_patched(read32(), at, self.slot(input, relocation.symbol)).ok_or_else(unencodable)?),
                GOT_LOAD_PAGEOFF12 | TLVP_LOAD_PAGEOFF12 => write32(arm64::page_offset_patched(read32(), self.slot(input, relocation.symbol)).ok_or_else(unencodable)?),
                POINTER_TO_GOT => match relocation.pc_relative {
                    true => write32((self.slot(input, relocation.symbol) as i64 - at as i64) as u32),
                    false => unsafe { (at as *mut u64).write_unaligned(self.slot(input, relocation.symbol) as u64) },
                },
                other => return Err(format!("the patch holds relocation kind {other}, which spore does not place")),
            }
            addend = 0;
        }
        Ok(())
    }

    fn frames_registered(&self) {
        for frame in self.linking.frames.values() {
            let entry = unwind::Entry {
                start: self.address(frame.function),
                length: frame.length,
                personality: frame.personality.map_or(0, |t| self.address(t)),
                lsda: frame.lsda.map(|t| self.address(t)),
                rules: &frame.rules,
            };
            let (records, fde) = unwind::records(&entry);
            let records: &'static [u8] = Box::leak(records.into_boxed_slice());
            unwind::registered(records.as_ptr() as usize + fde);
        }
    }
}

fn function_name(name: &str) -> bool {
    name.starts_with('_')
}

pub fn place(bytes: &[u8], image: &Image, library: &Library) -> Result<Placed, String> {
    let patch = Input::read(bytes, true)?;
    let mut linking = Linking {
        image,
        library,
        inputs: vec![patch],
        members: HashMap::new(),
        placed: BTreeSet::new(),
        queue: Vec::new(),
        resolved: HashMap::new(),
        frames: BTreeMap::new(),
        problems: BTreeSet::new(),
    };
    let sections: Vec<usize> = (0..linking.inputs[0].object.sections.len())
        .filter(|section| !matches!(linking.inputs[0].uses[*section], Use::Unwind | Use::Skipped))
        .collect();
    for section in sections {
        linking.want((0, section, 0))?;
    }
    linking.closed()?;
    let layout = laid_out(&linking);
    let region = memory::near(image.start, image.end, layout.size)?;
    let mut writing = Writing { linking: &linking, layout: &layout, base: region.base, next_island: 0 };
    let mut template = vec![0u8; layout.template_size];
    for &atom in &linking.placed {
        match linking.inputs[atom.0].uses[atom.1] {
            Use::ThreadTemplate => writing.templated(atom, &mut template)?,
            _ => writing.copied(atom)?,
        }
    }
    for &atom in &linking.placed {
        if !matches!(linking.inputs[atom.0].uses[atom.1], Use::ThreadTemplate | Use::ThreadVariables) {
            writing.relocated(atom)?;
        }
    }
    if !layout.template.is_empty() {
        writing.thread_locals(tls::keyed(template)?)?;
    }
    for (&(input, symbol), &slot) in &layout.slots {
        let address = writing.address(linking.resolved[&(input, symbol)]);
        unsafe { ((region.base + slot) as *mut u64).write(address as u64) };
    }
    region.sealed(layout.code, layout.constant)?;
    writing.frames_registered();
    let patch = &linking.inputs[0];
    let taken: BTreeSet<u32> = patch
        .relocations
        .iter()
        .zip(&patch.uses)
        .filter(|(_, use_)| matches!(use_, Use::Code | Use::Data))
        .flat_map(|(relocations, _)| relocations.iter())
        .filter(|r| r.external && !matches!(r.kind, BRANCH26 | ADDEND | SUBTRACTOR))
        .map(|r| r.symbol)
        .collect();
    let mut functions = HashMap::new();
    let mut writes = Vec::new();
    let mut added = Vec::new();
    for (index, symbol) in patch.object.symbols.iter().enumerate() {
        let Some(section) = symbol.section else { continue };
        if patch.uses[section] != Use::Code || !function_name(&symbol.name) {
            continue;
        }
        let new = writing.address(Target::Placed((0, section, 0), symbol.value - patch.object.sections[section].address));
        functions.insert(symbol.name.clone(), new);
        let replaces = symbol.external || taken.contains(&(index as u32));
        match image.symbol(&symbol.name).filter(|old| old.code && replaces) {
            Some(old) => {
                let branch = arm64::branch(old.address, new).ok_or_else(|| format!("{} was placed beyond a branch's reach of its old code", symbol.name))?;
                writes.push((old.address, branch));
            }
            None if symbol.external => added.push(symbol.name.strip_prefix('_').unwrap_or(&symbol.name).to_owned()),
            None => {}
        }
    }
    memory::instructions_written(&writes)?;
    Ok(Placed { functions, replaced: writes.len(), added })
}
