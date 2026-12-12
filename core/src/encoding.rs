#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Order {
    Little,
    Big,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Utf16(Order),
    Utf32(Order),
    Legacy(&'static encoding_rs::Encoding),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Form {
    pub encoding: Encoding,
    pub bom: bool,
    pub crlf: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reading {
    Utf8,
    Utf16(Order),
    Latin1,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Base {
    Hex,
    Decimal,
    Octal,
    Binary,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct View {
    pub reading: Reading,
    pub base: Base,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    Text(Form),
    Bytes(View),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    ReadAs(Encoding),
    WriteAs(Encoding),
    Bytes(Option<Reading>),
    Base(Base),
}

pub const OPEN: char = '«';
pub const CLOSE: char = '»';
pub const BYTES_LANG: &str = "bytes";

const LEAST_TEXT: usize = 4;
const BYTES_A_LINE: usize = 16;

impl Default for Form {
    fn default() -> Form {
        Form { encoding: Encoding::Utf8, bom: false, crlf: false }
    }
}

impl Default for View {
    fn default() -> View {
        View { reading: Reading::Utf8, base: Base::Hex }
    }
}

impl Default for Layout {
    fn default() -> Layout {
        Layout::Text(Form::default())
    }
}

impl Encoding {
    pub fn name(self) -> &'static str {
        match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::Utf16(Order::Little) => "UTF-16LE",
            Encoding::Utf16(Order::Big) => "UTF-16BE",
            Encoding::Utf32(Order::Little) => "UTF-32LE",
            Encoding::Utf32(Order::Big) => "UTF-32BE",
            Encoding::Legacy(legacy) => legacy.name(),
        }
    }

    pub fn named(name: &str) -> Result<Encoding, String> {
        let squeezed: String = name.trim().to_ascii_lowercase().chars().filter(|c| !matches!(c, '-' | '_' | ' ')).collect();
        match squeezed.as_str() {
            "utf32le" => return Ok(Encoding::Utf32(Order::Little)),
            "utf32be" => return Ok(Encoding::Utf32(Order::Big)),
            _ => {}
        }
        let legacy = encoding_rs::Encoding::for_label(name.trim().as_bytes())
            .or_else(|| encoding_rs::Encoding::for_label(squeezed.as_bytes()))
            .ok_or_else(|| format!("Acord knows no encoding named {}.", name.trim()))?;
        Ok(match legacy {
            legacy if legacy == encoding_rs::UTF_8 => Encoding::Utf8,
            legacy if legacy == encoding_rs::UTF_16LE => Encoding::Utf16(Order::Little),
            legacy if legacy == encoding_rs::UTF_16BE => Encoding::Utf16(Order::Big),
            legacy if legacy == encoding_rs::REPLACEMENT => return Err(format!("{} is not an encoding text can be saved in.", name.trim())),
            legacy => Encoding::Legacy(legacy),
        })
    }

    fn bom(self) -> &'static [u8] {
        match self {
            Encoding::Utf8 => &[0xEF, 0xBB, 0xBF],
            Encoding::Utf16(Order::Little) => &[0xFF, 0xFE],
            Encoding::Utf16(Order::Big) => &[0xFE, 0xFF],
            Encoding::Utf32(Order::Little) => &[0xFF, 0xFE, 0x00, 0x00],
            Encoding::Utf32(Order::Big) => &[0x00, 0x00, 0xFE, 0xFF],
            Encoding::Legacy(_) => &[],
        }
    }

    fn written_with_bom(self) -> bool {
        matches!(self, Encoding::Utf16(_) | Encoding::Utf32(_))
    }

    fn decode(self, bytes: &[u8]) -> Result<String, String> {
        match self {
            Encoding::Utf8 => std::str::from_utf8(bytes).map(str::to_string).map_err(|e| {
                format!("the byte at offset {} is not UTF-8", e.valid_up_to())
            }),
            Encoding::Utf16(order) => {
                if bytes.len() % 2 != 0 {
                    return Err(String::from("UTF-16 needs an even number of bytes"));
                }
                let units = bytes.as_chunks::<2>().0.iter().map(|pair| unit16(*pair, order));
                char::decode_utf16(units)
                    .enumerate()
                    .map(|(at, ch)| ch.map_err(|_| format!("the unit at offset {} is an unpaired surrogate", at * 2)))
                    .collect()
            }
            Encoding::Utf32(order) => {
                if bytes.len() % 4 != 0 {
                    return Err(String::from("UTF-32 needs a multiple of four bytes"));
                }
                bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .enumerate()
                    .map(|(at, quad)| {
                        let value = match order {
                            Order::Little => u32::from_le_bytes(*quad),
                            Order::Big => u32::from_be_bytes(*quad),
                        };
                        char::from_u32(value).ok_or_else(|| format!("{value:#X} at offset {} is not a character", at * 4))
                    })
                    .collect()
            }
            Encoding::Legacy(legacy) => legacy
                .decode_without_bom_handling_and_without_replacement(bytes)
                .map(|text| text.into_owned())
                .ok_or_else(|| format!("some bytes are not {}", legacy.name())),
        }
    }

    fn encode(self, text: &str) -> Result<Vec<u8>, String> {
        match self {
            Encoding::Utf8 => Ok(text.as_bytes().to_vec()),
            Encoding::Utf16(order) => Ok(text.encode_utf16().flat_map(|unit| bytes16(unit, order)).collect()),
            Encoding::Utf32(order) => Ok(text
                .chars()
                .flat_map(|ch| match order {
                    Order::Little => (ch as u32).to_le_bytes(),
                    Order::Big => (ch as u32).to_be_bytes(),
                })
                .collect()),
            Encoding::Legacy(legacy) => {
                let (bytes, _, unmappable) = legacy.encode(text);
                match unmappable {
                    false => Ok(bytes.into_owned()),
                    true => Err(missing_character(text, legacy)),
                }
            }
        }
    }
}

fn missing_character(text: &str, legacy: &'static encoding_rs::Encoding) -> String {
    let mut line = 1;
    for ch in text.chars() {
        if ch == '\n' {
            line += 1;
        }
        if legacy.encode(ch.encode_utf8(&mut [0; 4])).2 {
            return format!("{} has no {ch:?} (line {line}).", legacy.name());
        }
    }
    format!("{} cannot hold this text.", legacy.name())
}

fn unit16(pair: [u8; 2], order: Order) -> u16 {
    match order {
        Order::Little => u16::from_le_bytes(pair),
        Order::Big => u16::from_be_bytes(pair),
    }
}

fn bytes16(unit: u16, order: Order) -> [u8; 2] {
    match order {
        Order::Little => unit.to_le_bytes(),
        Order::Big => unit.to_be_bytes(),
    }
}

fn is_plain(text: &str) -> bool {
    text.chars().all(|ch| !ch.is_control() || matches!(ch, '\t' | '\n' | '\x0C'))
}

fn ends_in_crlf(text: &str) -> bool {
    let newlines = text.matches('\n').count();
    newlines > 0 && text.matches("\r\n").count() == newlines
}

impl Form {
    fn decode(self, bytes: &[u8]) -> Result<String, String> {
        let bom = self.encoding.bom();
        let body = match self.bom {
            true => bytes.strip_prefix(bom).ok_or_else(|| format!("the bytes do not begin with a {} BOM", self.encoding.name()))?,
            false => bytes,
        };
        let text = self.encoding.decode(body)?;
        Ok(match self.crlf {
            true => text.replace("\r\n", "\n"),
            false => text,
        })
    }

    fn encode(self, text: &str) -> Result<Vec<u8>, String> {
        let body = match self.crlf {
            true => self.encoding.encode(&text.replace('\n', "\r\n"))?,
            false => self.encoding.encode(text)?,
        };
        Ok(match self.bom {
            true => [self.encoding.bom(), &body].concat(),
            false => body,
        })
    }

    fn read(bytes: &[u8], encoding: Encoding) -> Result<(String, Form), String> {
        let bom = !encoding.bom().is_empty() && bytes.starts_with(encoding.bom());
        let raw = Form { encoding, bom, crlf: false }.decode(bytes)?;
        let form = Form { encoding, bom, crlf: ends_in_crlf(&raw) };
        let text = form.decode(bytes)?;
        if !is_plain(&text) {
            return Err(String::from("they hold control characters, or lines that end in different ways"));
        }
        match form.encode(&text)? == bytes {
            true => Ok((text, form)),
            false => Err(String::from("writing the text again would change the bytes")),
        }
    }
}

fn mostly_latin(text: &str) -> bool {
    let latin = text.chars().filter(|ch| (*ch as u32) < 0x100).count();
    latin * 2 > text.chars().count()
}

fn guessed_legacy(bytes: &[u8]) -> Encoding {
    let mut detector = chardetng::EncodingDetector::new();
    detector.feed(bytes, true);
    Encoding::Legacy(detector.guess(None, false))
}

fn text_form(bytes: &[u8]) -> Option<(String, Form)> {
    let marked = [
        Encoding::Utf32(Order::Little),
        Encoding::Utf32(Order::Big),
        Encoding::Utf8,
        Encoding::Utf16(Order::Little),
        Encoding::Utf16(Order::Big),
    ]
    .into_iter()
    .find(|encoding| bytes.starts_with(encoding.bom()));
    if let Some(encoding) = marked {
        return Form::read(bytes, encoding).ok();
    }
    if let Ok(read) = Form::read(bytes, Encoding::Utf8) {
        return Some(read);
    }
    let unmarked = [Encoding::Utf16(Order::Little), Encoding::Utf16(Order::Big)]
        .into_iter()
        .filter_map(|encoding| Form::read(bytes, encoding).ok())
        .find(|(text, _)| mostly_latin(text));
    unmarked.or_else(|| Form::read(bytes, guessed_legacy(bytes)).ok())
}

pub fn open(bytes: &[u8]) -> (String, Layout) {
    match text_form(bytes) {
        Some((text, form)) => (text, Layout::Text(form)),
        None => (render(bytes, View::default()), Layout::Bytes(View::default())),
    }
}

pub fn shown(bytes: &[u8], layout: Layout) -> String {
    layout.decode(bytes).unwrap_or_else(|_| render(bytes, View::default()))
}

impl Layout {
    pub fn decode(self, bytes: &[u8]) -> Result<String, String> {
        match self {
            Layout::Text(form) => form.decode(bytes),
            Layout::Bytes(view) => Ok(render(bytes, view)),
        }
    }

    pub fn encode(self, text: &str) -> Result<Vec<u8>, String> {
        match self {
            Layout::Text(form) => form.encode(text),
            Layout::Bytes(view) => numbered(text, view, None).map(|(bytes, _)| bytes),
        }
    }

    pub fn name(self) -> String {
        match self {
            Layout::Text(form) => {
                let bom = if form.bom { " with BOM" } else { "" };
                let crlf = if form.crlf { ", CRLF" } else { "" };
                format!("{}{bom}{crlf}", form.encoding.name())
            }
            Layout::Bytes(view) => format!("Bytes in {}, text read as {}", view.base.name(), view.reading.name()),
        }
    }

    pub fn is_plain(self) -> bool {
        self == Layout::default()
    }

    pub fn lang(self) -> Option<&'static str> {
        matches!(self, Layout::Bytes(_)).then_some(BYTES_LANG)
    }

    fn view(self) -> View {
        match self {
            Layout::Bytes(view) => view,
            Layout::Text(_) => View::default(),
        }
    }
}

pub fn change(text: &str, layout: Layout, change: Change) -> Result<(String, Layout), String> {
    if let Change::WriteAs(encoding) = change {
        let crlf = matches!(layout, Layout::Text(form) if form.crlf);
        let written = Layout::Text(Form { encoding, bom: encoding.written_with_bom(), crlf });
        written.encode(text)?;
        return Ok((text.to_string(), written));
    }
    let bytes = layout.encode(text)?;
    match change {
        Change::ReadAs(encoding) => {
            let (text, form) = Form::read(&bytes, encoding).map_err(|why| format!("These bytes are not {} text: {why}.", encoding.name()))?;
            Ok((text, Layout::Text(form)))
        }
        Change::Bytes(reading) => {
            let view = View { reading: reading.unwrap_or(layout.view().reading), ..layout.view() };
            Ok((render(&bytes, view), Layout::Bytes(view)))
        }
        Change::Base(base) => {
            let view = View { base, ..layout.view() };
            Ok((render(&bytes, view), Layout::Bytes(view)))
        }
        Change::WriteAs(_) => unreachable!("writing in another encoding keeps the text"),
    }
}

impl Reading {
    pub fn name(self) -> &'static str {
        match self {
            Reading::Utf8 => "UTF-8",
            Reading::Utf16(Order::Little) => "UTF-16LE",
            Reading::Utf16(Order::Big) => "UTF-16BE",
            Reading::Latin1 => "Latin-1",
        }
    }

    pub fn named(name: &str) -> Result<Reading, String> {
        let squeezed: String = name.trim().to_ascii_lowercase().chars().filter(|c| !matches!(c, '-' | '_' | ' ')).collect();
        match squeezed.as_str() {
            "utf8" => Ok(Reading::Utf8),
            "utf16le" | "utf16" => Ok(Reading::Utf16(Order::Little)),
            "utf16be" => Ok(Reading::Utf16(Order::Big)),
            "latin1" | "iso88591" => Ok(Reading::Latin1),
            _ => Err(format!("The bytes view reads text as UTF-8, UTF-16LE, UTF-16BE or Latin-1, not {}.", name.trim())),
        }
    }

    fn char_at(self, bytes: &[u8]) -> Option<(char, usize)> {
        match self {
            Reading::Latin1 => bytes.first().map(|byte| (*byte as char, 1)),
            Reading::Utf8 => {
                let width = match *bytes.first()? {
                    0x00..=0x7F => 1,
                    0xC2..=0xDF => 2,
                    0xE0..=0xEF => 3,
                    0xF0..=0xF4 => 4,
                    _ => return None,
                };
                let ch = std::str::from_utf8(bytes.get(..width)?).ok()?.chars().next()?;
                Some((ch, width))
            }
            Reading::Utf16(order) => {
                let first = unit16([*bytes.first()?, *bytes.get(1)?], order);
                let units = match (0xD800..0xDC00).contains(&first) {
                    true => vec![first, unit16([*bytes.get(2)?, *bytes.get(3)?], order)],
                    false => vec![first],
                };
                let ch = char::decode_utf16(units.iter().copied()).next()?.ok()?;
                Some((ch, units.len() * 2))
            }
        }
    }

    fn readable(self, ch: char) -> bool {
        let shown = ch != OPEN && ch != CLOSE && (matches!(ch, '\n' | '\t') || !ch.is_control());
        match self {
            Reading::Utf16(_) => shown && (ch as u32) < 0x800,
            Reading::Utf8 | Reading::Latin1 => shown,
        }
    }

    fn encode(self, ch: char, line: usize, into: &mut Vec<u8>) -> Result<(), String> {
        match self {
            Reading::Utf8 => into.extend_from_slice(ch.encode_utf8(&mut [0; 4]).as_bytes()),
            Reading::Utf16(order) => {
                for unit in ch.encode_utf16(&mut [0; 2]) {
                    into.extend_from_slice(&bytes16(*unit, order));
                }
            }
            Reading::Latin1 => match u8::try_from(ch as u32) {
                Ok(byte) => into.push(byte),
                Err(_) => return Err(format!("Latin-1 has no {ch:?} (line {line}).")),
            },
        }
        Ok(())
    }
}

impl Base {
    pub fn name(self) -> &'static str {
        match self {
            Base::Hex => "hex",
            Base::Decimal => "decimal",
            Base::Octal => "octal",
            Base::Binary => "binary",
        }
    }

    pub fn named(name: &str) -> Result<Base, String> {
        match name.trim().to_ascii_lowercase().as_str() {
            "hex" | "16" => Ok(Base::Hex),
            "dec" | "decimal" | "10" => Ok(Base::Decimal),
            "oct" | "octal" | "8" => Ok(Base::Octal),
            "bin" | "binary" | "2" => Ok(Base::Binary),
            _ => Err(format!("The bytes view writes numbers in hex, dec, oct or bin, not {}.", name.trim())),
        }
    }

    fn radix(self) -> u32 {
        match self {
            Base::Hex => 16,
            Base::Decimal => 10,
            Base::Octal => 8,
            Base::Binary => 2,
        }
    }

    fn write(self, byte: u8) -> String {
        match self {
            Base::Hex => format!("{byte:02X}"),
            Base::Decimal => format!("{byte}"),
            Base::Octal => format!("{byte:03o}"),
            Base::Binary => format!("{byte:08b}"),
        }
    }
}

fn text_run(bytes: &[u8], reading: Reading) -> (String, usize, usize) {
    let mut run = String::new();
    let mut taken = 0;
    let mut graphic = 0;
    while let Some((ch, width)) = reading.char_at(&bytes[taken..]) {
        if !reading.readable(ch) {
            break;
        }
        run.push(ch);
        taken += width;
        graphic += usize::from(!ch.is_whitespace());
    }
    (run, taken, graphic)
}

fn write_numbers(numbers: &mut Vec<u8>, base: Base, into: &mut String) {
    if numbers.is_empty() {
        return;
    }
    let lines: Vec<String> = numbers
        .chunks(BYTES_A_LINE)
        .map(|line| line.iter().map(|byte| base.write(*byte)).collect::<Vec<_>>().join(" "))
        .collect();
    into.push(OPEN);
    into.push_str(&lines.join("\n"));
    into.push(CLOSE);
    numbers.clear();
}

pub fn render(bytes: &[u8], view: View) -> String {
    let mut out = String::new();
    let mut numbers = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        let (run, taken, graphic) = text_run(&bytes[at..], view.reading);
        match graphic >= LEAST_TEXT {
            true => {
                write_numbers(&mut numbers, view.base, &mut out);
                out.push_str(&run);
                at += taken;
            }
            false => {
                let taken = taken.max(1);
                numbers.extend_from_slice(&bytes[at..at + taken]);
                at += taken;
            }
        }
    }
    write_numbers(&mut numbers, view.base, &mut out);
    out
}

fn number(token: &str, base: Base, line: usize) -> Result<u8, String> {
    u8::from_str_radix(token, base.radix()).map_err(|_| format!("{token} is not a byte in {} (line {line}).", base.name()))
}

fn numbered(text: &str, view: View, mark: Option<usize>) -> Result<(Vec<u8>, Option<usize>), String> {
    let mut out = Vec::new();
    let mut marked = None;
    let mut line = 1;
    let mut token = String::new();
    let mut inside = false;
    for (at, ch) in text.char_indices() {
        if mark == Some(at) {
            marked = Some(out.len());
        }
        let ends_token = inside && (ch.is_whitespace() || ch == CLOSE);
        if ends_token && !token.is_empty() {
            out.push(number(&token, view.base, line)?);
            token.clear();
        }
        match (inside, ch) {
            (false, OPEN) => inside = true,
            (false, CLOSE) => return Err(format!("A {CLOSE} has no {OPEN} before it (line {line}).")),
            (false, ch) => view.reading.encode(ch, line, &mut out)?,
            (true, OPEN) => return Err(format!("A {OPEN} opens inside another (line {line}).")),
            (true, CLOSE) => inside = false,
            (true, ch) if ch.is_whitespace() => {}
            (true, ch) => token.push(ch),
        }
        if ch == '\n' {
            line += 1;
        }
    }
    if inside {
        return Err(format!("A {OPEN} has no {CLOSE} after it (line {line})."));
    }
    if mark == Some(text.len()) {
        marked = Some(out.len());
    }
    Ok((out, marked))
}

pub fn spot(text: &str, view: View, at: usize) -> Result<(usize, Vec<u8>), String> {
    let (bytes, offset) = numbered(text, view, Some(at))?;
    let offset = offset.unwrap_or(bytes.len());
    let following = bytes[offset..].iter().take(8).copied().collect();
    Ok((offset, following))
}

pub fn readings(bytes: &[u8], order: Order) -> Vec<(&'static str, String)> {
    let mut shown = Vec::new();
    let take = |width: usize| -> Option<[u8; 8]> {
        let mut wide = [0u8; 8];
        let slice = bytes.get(..width)?;
        match order {
            Order::Little => wide[..width].copy_from_slice(slice),
            Order::Big => wide[8 - width..].copy_from_slice(slice),
        }
        Some(wide)
    };
    let le = |wide: [u8; 8]| u64::from_le_bytes(wide);
    let be = |wide: [u8; 8]| u64::from_be_bytes(wide);
    let value = |wide: [u8; 8]| match order {
        Order::Little => le(wide),
        Order::Big => be(wide),
    };
    if let Some(wide) = take(1) {
        let v = value(wide) as u8;
        shown.push(("u8", v.to_string()));
        shown.push(("i8", (v as i8).to_string()));
    }
    if let Some(wide) = take(2) {
        let v = value(wide) as u16;
        shown.push(("u16", v.to_string()));
        shown.push(("i16", (v as i16).to_string()));
    }
    if let Some(wide) = take(4) {
        let v = value(wide) as u32;
        shown.push(("u32", v.to_string()));
        shown.push(("i32", (v as i32).to_string()));
        shown.push(("f32", f32::from_bits(v).to_string()));
    }
    if let Some(wide) = take(8) {
        let v = value(wide);
        shown.push(("u64", v.to_string()));
        shown.push(("i64", (v as i64).to_string()));
        shown.push(("f64", f64::from_bits(v).to_string()));
    }
    shown
}
