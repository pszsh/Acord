pub fn put_u32(output: &mut Vec<u8>, value: u32) {
    output.extend_from_slice(&value.to_le_bytes());
}

pub fn put_text(output: &mut Vec<u8>, text: &str) {
    put_u32(output, text.len() as u32);
    output.extend_from_slice(text.as_bytes());
}

pub fn put_texts<'a>(output: &mut Vec<u8>, texts: impl ExactSizeIterator<Item = &'a str>) {
    put_u32(output, texts.len() as u32);
    for text in texts {
        put_text(output, text);
    }
}

pub fn read_u32(input: &mut impl std::io::Read) -> Result<u32, String> {
    let mut bytes = [0; 4];
    input.read_exact(&mut bytes).map_err(|e| format!("it ends early: {e}"))?;
    Ok(u32::from_le_bytes(bytes))
}

pub fn read_text(input: &mut impl std::io::Read) -> Result<String, String> {
    let mut bytes = vec![0; read_u32(input)? as usize];
    input.read_exact(&mut bytes).map_err(|e| format!("it ends early: {e}"))?;
    String::from_utf8(bytes).map_err(|_| "it holds text that is not UTF-8".to_string())
}

pub fn read_texts(input: &mut impl std::io::Read) -> Result<Vec<String>, String> {
    (0..read_u32(input)?).map(|_| read_text(input)).collect()
}
